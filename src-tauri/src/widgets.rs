mod drag;
mod metrics;
mod surface;
use metrics::{Reading, Sampler};
use parking_lot::RwLock;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::Emitter;
use win_shell_core::{
    config::{BarConfig, Config, Overflow},
    module::{Module, ModuleContext},
};
use windows::core::{w, Result};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Com::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

static EDITOR: parking_lot::Mutex<Option<(tauri::WebviewWindow, BarConfig)>> =
    parking_lot::Mutex::new(None);

pub fn end_edit() {
    let active = EDITOR.lock().take();
    if let Some((window, _)) = active {
        let _ = window.emit("widget-edit-ended", ());
    }
}

#[tauri::command]
pub fn edit_widgets(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<crate::windowing::SharedState>>,
    layout: Option<BarConfig>,
) -> std::result::Result<(), String> {
    if window.label() != "settings" {
        return Err("Откройте настройки".into());
    }
    if let Some(layout) = layout {
        if !state.config.read().is_module_enabled("bar", false) {
            return Err("Сначала сохраните включение виджетов".into());
        }
        *EDITOR.lock() = Some((window, layout));
    } else {
        end_edit();
    }
    Ok(())
}

unsafe fn controls(auto: &IUIAutomation, taskbar: HWND) -> Result<Vec<RECT>> {
    let root = auto.ElementFromHandle(taskbar)?;
    let cache = auto.CreateCacheRequest()?;
    for prop in [UIA_BoundingRectanglePropertyId, UIA_ControlTypePropertyId] {
        cache.AddProperty(prop)?;
    }
    let all =
        root.FindAllBuildCache(TreeScope_Descendants, &auto.CreateTrueCondition()?, &cache)?;
    let mut rects = vec![];
    for i in 0..all.Length()? {
        let el = all.GetElement(i)?;
        let r = el.CachedBoundingRectangle()?;
        let kind = el.CachedControlType()?;
        if kind != UIA_PaneControlTypeId
            && kind != UIA_WindowControlTypeId
            && r.right > r.left
            && r.bottom > r.top
        {
            rects.push(r)
        }
    }
    Ok(rects)
}
#[test]
#[ignore = "Requires an interactive Windows taskbar"]
fn taskbar_geometry() {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
        let auto: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).unwrap();
        let bar = FindWindowW(w!("Shell_TrayWnd"), None).unwrap();
        assert!(!controls(&auto, bar).unwrap().is_empty());
        drop(auto);
        CoUninitialize();
    }
}

pub struct Widgets {
    config: Arc<RwLock<Config>>,
    running: Option<Arc<AtomicBool>>,
}
impl Widgets {
    pub fn new(config: Arc<RwLock<Config>>) -> Self {
        Self {
            config,
            running: None,
        }
    }
}
impl Module for Widgets {
    fn id(&self) -> &'static str {
        "bar"
    }
    fn name(&self) -> &'static str {
        "Виджеты панели задач"
    }
    fn description(&self) -> &'static str {
        "Загрузка CPU, GPU и памяти, температуры и поведение при нехватке места."
    }
    fn enabled_by_default(&self) -> bool {
        false
    }
    fn start(&mut self, _: &ModuleContext) -> anyhow::Result<()> {
        let running = Arc::new(AtomicBool::new(true));
        let flag = running.clone();
        let config = self.config.clone();
        thread::Builder::new()
            .name("taskbar-widgets".into())
            .spawn(move || {
                if let Err(e) = run(config, &flag) {
                    log::error!("Виджеты: {e}");
                }
                flag.store(false, Ordering::Release);
            })?;
        self.running = Some(running);
        Ok(())
    }
    fn stop(&mut self) -> anyhow::Result<()> {
        end_edit();
        if let Some(flag) = self.running.take() {
            flag.store(false, Ordering::Release);
        }
        Ok(())
    }
}
impl Drop for Widgets {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Slot {
    x: i32,
    width: i32,
    compact: bool,
}

// Each half is independent. A left-aligned Start button may precede the first gap.
fn slot(bar: RECT, buttons: &[RECT], dpi: i32, count: i32, cfg: &BarConfig) -> Option<Slot> {
    if count == 0
        || buttons.is_empty()
        || bar.right <= bar.left
        || bar.bottom - bar.top < 28 * dpi / 96
    {
        return None;
    }
    let pad = 10 * dpi / 96;
    let mid = bar.left + (bar.right - bar.left) / 2;
    let mut occupied: Vec<_> = buttons
        .iter()
        .filter(|b| {
            b.bottom > bar.top && b.top < bar.bottom && b.right > bar.left && b.left < bar.right
        })
        .map(|b| (b.left, b.right))
        .collect();
    if occupied.is_empty() {
        return None;
    }
    occupied.sort_unstable();
    let mut gaps = Vec::new();
    let mut start = bar.left;
    for (x, end) in occupied.into_iter().chain([(bar.right, bar.right)]) {
        if x - start > 2 * pad {
            gaps.push((start + pad, x - pad));
        }
        start = start.max(end);
    }
    let find = |right: bool, compact: bool| {
        let width = (if compact { 42 } else { 72 }) * dpi / 96 * count;
        let offset = (cfg.offset.min(100_000) as i32 * dpi + 48) / 96;
        let target = if right {
            bar.right - width - offset
        } else {
            bar.left + offset
        };
        gaps.iter()
            .filter_map(|&(a, b)| {
                let (lo, hi) = if right {
                    (a.max(mid), b - width)
                } else {
                    (a, b.min(mid) - width)
                };
                (lo <= hi).then(|| Slot {
                    x: target.clamp(lo, hi),
                    width,
                    compact,
                })
            })
            .min_by_key(|s| s.x.abs_diff(target))
    };
    find(cfg.right, false).or_else(|| match cfg.overflow {
        Overflow::Compact => find(cfg.right, true),
        Overflow::Move => find(!cfg.right, false)
            .or_else(|| find(cfg.right, true))
            .or_else(|| find(!cfg.right, true)),
        Overflow::Hide => None,
    })
}

#[derive(Clone, Debug, PartialEq)]
struct Placement {
    bar: isize,
    rect: RECT,
    dpi: i32,
    slot: Slot,
    buttons: Vec<RECT>,
}
unsafe fn scan(auto: &IUIAutomation, cfg: &BarConfig, count: i32) -> Vec<Placement> {
    let mut primary = true;
    let mut prev = HWND::default();
    let mut found = Vec::new();
    loop {
        let bar = if primary {
            FindWindowW(w!("Shell_TrayWnd"), None)
        } else {
            FindWindowExW(HWND::default(), prev, w!("Shell_SecondaryTrayWnd"), None)
        };
        let Ok(bar) = bar else { break };
        if bar.0.is_null() || bar == prev {
            break;
        }
        let mut rect = RECT::default();
        let dpi = GetDpiForWindow(bar).max(96) as i32;
        if IsWindowVisible(bar).as_bool() && GetWindowRect(bar, &mut rect).is_ok() {
            if let Ok(buttons) = controls(auto, bar) {
                if let Some(slot) = slot(rect, &buttons, dpi, count, cfg) {
                    found.push(Placement {
                        bar: bar.0 as isize,
                        rect,
                        dpi,
                        slot,
                        buttons,
                    });
                }
            }
        }
        if !cfg.all_monitors {
            break;
        }
        if !primary {
            prev = bar;
        }
        primary = false;
    }
    found
}

fn run(config: Arc<RwLock<Config>>, running: &Arc<AtomicBool>) -> anyhow::Result<()> {
    let samples = Arc::new(RwLock::new(Vec::<Reading>::new()));
    let output = samples.clone();
    let cfg = config.clone();
    let flag = running.clone();
    thread::Builder::new()
        .name("taskbar-sensors".into())
        .spawn(move || {
            let mut sampler = Sampler::default();
            while flag.load(Ordering::Acquire) {
                let settings = cfg.read().bar.clone();
                let rows = sampler.sample(&settings);
                *output.write() = rows;
                for _ in 0..settings.interval.clamp(1, 10) * 5 {
                    thread::sleep(Duration::from_millis(200));
                    if !flag.load(Ordering::Acquire) || cfg.read().bar != settings {
                        break;
                    }
                }
            }
        })?;
    let frames = Arc::new(RwLock::new(None));
    let input = frames.clone();
    let flag = running.clone();
    // Keep UI Automation and slower providers away from the window and input threads.
    thread::Builder::new()
        .name("taskbar-layout".into())
        .spawn(move || unsafe {
            if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
                return;
            }
            while flag.load(Ordering::Acquire) {
                let Ok(auto) = CoCreateInstance::<_, IUIAutomation>(
                    &CUIAutomation,
                    None,
                    CLSCTX_INPROC_SERVER,
                ) else {
                    thread::sleep(Duration::from_secs(2));
                    continue;
                };
                while flag.load(Ordering::Acquire) {
                    let mut cfg = config.read().bar.clone();
                    if let Some((_, edit)) = EDITOR.lock().as_ref() {
                        cfg.right = edit.right;
                        cfg.offset = edit.offset;
                    }
                    let rows = samples.read().clone();
                    let places = if rows.is_empty() {
                        vec![]
                    } else {
                        scan(&auto, &cfg, rows.len() as i32)
                    };
                    *input.write() = Some((Instant::now(), places, rows, cfg));
                    thread::sleep(Duration::from_millis(400));
                }
            }
            CoUninitialize();
        })?;
    let mut layers = Vec::<surface::Layer>::new();
    let mut drag = None;
    while running.load(Ordering::Acquire) {
        let edit = EDITOR.lock().as_ref().map(|(_, cfg)| cfg.clone());
        if edit.is_none() {
            drag = None;
        }
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_LBUTTONDOWN && edit.is_some() {
                    drag = layers.iter().find_map(|l| l.begin_drag(msg.hwnd, msg.pt));
                    continue;
                }
                let _ = DispatchMessageW(&msg);
            }
        }
        let mut n = 0;
        if let Some((at, places, rows, cfg)) = frames.read().as_ref() {
            if at.elapsed() < Duration::from_secs(2) {
                let mut layout = edit.clone().unwrap_or_else(|| cfg.clone());
                if let Some(active) = drag.as_ref() {
                    if !active.tick(places, rows, &mut layout) {
                        drag = None;
                    }
                }
                let mut ordered = rows.clone();
                drag::sort(&mut ordered, &layout.order);
                for original in places {
                    let mut place = original.clone();
                    if edit.is_some() {
                        let Some(next) = slot(
                            place.rect,
                            &place.buttons,
                            place.dpi,
                            rows.len() as i32,
                            &layout,
                        ) else {
                            continue;
                        };
                        place.slot = next;
                    }
                    if layers.len() == n {
                        layers.push(surface::Layer::new()?);
                    }
                    layers[n].editable(edit.is_some());
                    layers[n].update(&place, &ordered);
                    n += 1;
                }
            }
        }
        layers.truncate(n);
        thread::sleep(Duration::from_millis(if edit.is_some() { 16 } else { 80 }));
    }
    Ok(())
}

#[test]
fn overflow() {
    let bar = RECT {
        left: -1000,
        right: 0,
        top: 0,
        bottom: 48,
    };
    let icons = [
        RECT {
            left: -820,
            right: -400,
            ..bar
        },
        RECT {
            left: -100,
            right: 0,
            ..bar
        },
    ];
    let mut cfg = BarConfig::default();
    assert_eq!(
        slot(bar, &icons, 96, 3, &cfg),
        Some(Slot {
            x: -990,
            width: 126,
            compact: true
        })
    );
    cfg.overflow = Overflow::Move;
    assert_eq!(
        slot(bar, &icons, 96, 3, &cfg),
        Some(Slot {
            x: -326,
            width: 216,
            compact: false
        })
    );
    cfg.overflow = Overflow::Hide;
    assert_eq!(slot(bar, &icons, 96, 3, &cfg), None);
    assert_eq!(slot(bar, &[], 96, 3, &cfg), None);
    cfg.right = true;
    assert!(slot(bar, &icons, 96, 3, &cfg).is_some());
    assert!(slot(bar, &icons, 144, 3, &cfg).is_none());
    assert!(slot(bar, &[bar], 96, 3, &cfg).is_none());
}

#[test]
#[ignore = "Shows a temporary widget on a visible Windows taskbar with free space"]
fn taskbar_smoke() {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
        let auto: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).unwrap();
        let mut sampler = Sampler::default();
        let cfg = BarConfig::default();
        sampler.sample(&cfg);
        thread::sleep(Duration::from_secs(1));
        let rows = sampler.sample(&cfg);
        println!("{rows:?}");
        assert_ne!(rows[0].value, "—");
        assert_ne!(rows[2].value, "—");
        let p = scan(&auto, &cfg, 3)
            .into_iter()
            .next()
            .expect("no free space");
        println!("{p:?}");
        let mut layer = surface::Layer::new().unwrap();
        let fg = GetForegroundWindow();
        layer.update(&p, &rows);
        assert!(layer.shown());
        assert_eq!(fg, GetForegroundWindow());
        thread::sleep(Duration::from_millis(300));
        layer.update(&p, &rows);
        assert!(layer.shown());
        assert!(!layer.hit(&p));
        layer.editable(true);
        layer.update(&p, &rows);
        thread::sleep(Duration::from_millis(100));
        assert!(layer.hit(&p));
        layer.editable(false);
        layer.update(&p, &rows);
        thread::sleep(Duration::from_millis(100));
        assert!(!layer.hit(&p));
        drop(layer);
        drop(auto);
        CoUninitialize();
    }
}

#[test]
#[ignore = "Requires a visible taskbar with space and no other widget instance"]
fn taskbar_lifecycle() {
    use win_shell_core::module::EventBus;
    let ctx = ModuleContext {
        events: Arc::new(EventBus::new()),
    };
    let config = Arc::new(RwLock::new(Config::default()));
    let mut widgets = Widgets::new(config.clone());
    let bounds = || unsafe {
        let hwnd = FindWindowW(w!("STATIC"), w!("win-shell widgets")).ok()?;
        let mut r = RECT::default();
        GetWindowRect(hwnd, &mut r).ok()?;
        IsWindowVisible(hwnd).as_bool().then_some(r)
    };
    assert!(bounds().is_none());
    widgets.start(&ctx).unwrap();
    let wait = |check: &dyn Fn() -> bool| {
        for _ in 0..50 {
            if check() {
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
        panic!("widget transition timed out");
    };
    wait(&|| bounds().is_some());
    let first = bounds().unwrap();
    config.write().bar.right = true;
    wait(&|| bounds().is_some_and(|r| r.left > first.right));
    widgets.stop().unwrap();
    wait(&|| bounds().is_none());
}
