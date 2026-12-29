use crate::config::GeneralConfig;
use crate::guard;
use anyhow::Result;
use once_cell::sync::OnceCell;
use parking_lot::{Mutex, RwLock};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::core::{BSTR, PCWSTR, PWSTR, VARIANT};
use windows::Win32::Foundation::{CloseHandle, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, SetWinEventHook, TreeScope_Descendants,
    UIA_AutomationIdPropertyId, UnhookWinEvent, HWINEVENTHOOK,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, SendInput, UnregisterHotKey, HOT_KEY_MODIFIERS, INPUT, INPUT_0, INPUT_KEYBOARD,
    KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MOD_ALT, MOD_CONTROL,
    MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, VIRTUAL_KEY, VK_ESCAPE, VK_LWIN, VK_RETURN, VK_RWIN,
    VK_SPACE, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowExW, FindWindowW,
    GetAncestor, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, IsWindowVisible,
    PostMessageW, RegisterClassW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
    EVENT_SYSTEM_FOREGROUND, GA_ROOT, HHOOK, HWND_MESSAGE, KBDLLHOOKSTRUCT, LLKHF_EXTENDED,
    LLKHF_INJECTED, MSG, MSLLHOOKSTRUCT, WH_KEYBOARD_LL, WH_MOUSE_LL, WINEVENT_OUTOFCONTEXT,
    WM_APP, WM_HOTKEY, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_QUIT, WM_SYSKEYDOWN,
    WM_SYSKEYUP, WNDCLASSW,
};

const HOTKEY_ID: i32 = 1;
const WM_RECONFIGURE: u32 = WM_APP + 10;
const WM_SHUTDOWN_HOOK: u32 = WM_APP + 11;
const WM_WIN_TAP: u32 = WM_APP + 12;
const WM_START_BTN_CLICK: u32 = WM_APP + 13;
const WM_HIDE_LAUNCHER: u32 = WM_APP + 14;

// Неназначенный код отменяет системное действие одиночной Win.
// Не используем Alt или Ctrl: у них могут быть глобальные привязки.
const VK_MENU_MASK: u32 = 0xE8;
const WIN_SHELL_EXTRA_INFO: usize = 0x5749_4E53; // "WINS"

const MAX_START_RECTS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedHotkey {
    pub modifiers: u32,
    pub vk: u32,
}

pub fn parse_hotkey(combo: &str) -> Result<ParsedHotkey> {
    let mut mods = MOD_NOREPEAT.0;
    let mut vk: Option<u32> = None;

    for raw_part in combo.split('+') {
        let part = raw_part.trim().to_lowercase();
        match part.as_str() {
            "alt" => mods |= MOD_ALT.0,
            "ctrl" | "control" => mods |= MOD_CONTROL.0,
            "shift" => mods |= MOD_SHIFT.0,
            "win" | "super" | "meta" => mods |= MOD_WIN.0,
            "space" => vk = Some(VK_SPACE.0 as u32),
            "tab" => vk = Some(VK_TAB.0 as u32),
            "enter" | "return" => vk = Some(VK_RETURN.0 as u32),
            "esc" | "escape" => vk = Some(VK_ESCAPE.0 as u32),
            s if s.starts_with('f') && s.len() <= 3 => {
                if let Ok(n) = s[1..].parse::<u32>() {
                    if (1..=24).contains(&n) {
                        vk = Some(0x70 + (n - 1));
                    }
                }
            }
            s if s.len() == 1 => {
                let ch = s.chars().next().unwrap().to_ascii_uppercase();
                if ch.is_ascii_alphanumeric() {
                    vk = Some(ch as u32);
                }
            }
            other => anyhow::bail!("Неизвестная клавиша в комбинации: '{other}'"),
        }
    }

    let Some(vk) = vk else {
        anyhow::bail!("В комбинации '{combo}' не указана основная клавиша");
    };
    if mods == MOD_NOREPEAT.0 {
        anyhow::bail!(
            "Укажите модификатор (Alt, Ctrl, Shift или Win) для безопасного RegisterHotKey"
        );
    }

    Ok(ParsedHotkey {
        modifiers: mods,
        vk,
    })
}

struct AtomicRect {
    left: AtomicI32,
    top: AtomicI32,
    right: AtomicI32,
    bottom: AtomicI32,
}

impl AtomicRect {
    const fn empty() -> Self {
        Self {
            left: AtomicI32::new(0),
            top: AtomicI32::new(0),
            right: AtomicI32::new(0),
            bottom: AtomicI32::new(0),
        }
    }

    fn store(&self, l: i32, t: i32, r: i32, b: i32) {
        self.left.store(l, Ordering::Relaxed);
        self.top.store(t, Ordering::Relaxed);
        self.right.store(r, Ordering::Relaxed);
        self.bottom.store(b, Ordering::Relaxed);
    }

    fn load(&self) -> (i32, i32, i32, i32) {
        (
            self.left.load(Ordering::Relaxed),
            self.top.load(Ordering::Relaxed),
            self.right.load(Ordering::Relaxed),
            self.bottom.load(Ordering::Relaxed),
        )
    }

    fn contains(&self, x: i32, y: i32) -> bool {
        let (l, t, r, b) = self.load();
        r > l && b > t && x >= l && x < r && y >= t && y < b
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShellWindowKind {
    Start,
    Search,
}

fn shell_window_kind(hwnd_val: usize) -> Option<ShellWindowKind> {
    if hwnd_val == 0 {
        return None;
    }
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(HWND(hwnd_val as *mut _), Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return None;
        };
        let mut pbuf = [0u16; 260];
        let mut plen = pbuf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            h,
            PROCESS_NAME_FORMAT(0),
            PWSTR(pbuf.as_mut_ptr()),
            &mut plen,
        )
        .is_ok();
        let _ = CloseHandle(h);
        if !ok || plen == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&pbuf[..plen as usize]);
        let name = path.rsplit('\\').next().unwrap_or(&path);
        if name.eq_ignore_ascii_case("StartMenuExperienceHost.exe") {
            Some(ShellWindowKind::Start)
        } else if name.eq_ignore_ascii_case("SearchHost.exe") {
            Some(ShellWindowKind::Search)
        } else {
            None
        }
    }
}

pub fn is_shell_start_window(hwnd_val: usize) -> bool {
    shell_window_kind(hwnd_val).is_some()
}

pub fn is_same_root_window(hwnd_val: usize, target_root: usize) -> bool {
    if hwnd_val == 0 || target_root == 0 {
        return false;
    }
    if hwnd_val == target_root {
        return true;
    }
    unsafe { GetAncestor(HWND(hwnd_val as *mut _), GA_ROOT).0 as usize == target_root }
}

fn post_hide_launcher(ctx: &HookContext) {
    let hook_hv = ctx.hook_hwnd.load(Ordering::Relaxed);
    if hook_hv != 0 {
        unsafe {
            let _ = PostMessageW(
                HWND(hook_hv as *mut _),
                WM_HIDE_LAUNCHER,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

#[inline]
fn now_ms() -> u64 {
    MONO_START
        .get()
        .map(|t| t.elapsed().as_millis() as u64)
        .unwrap_or(0)
}

pub fn mark_launcher_shown() {
    if let Some(ctx) = HOOK_CTX.get() {
        ctx.last_shown_ms.store(now_ms(), Ordering::Relaxed);
        ctx.launcher_visible.store(true, Ordering::Relaxed);
    }
}

pub fn is_within_show_grace(grace_ms: u64) -> bool {
    let Some(ctx) = HOOK_CTX.get() else {
        return false;
    };
    let shown = ctx.last_shown_ms.load(Ordering::Relaxed);
    if shown == 0 {
        return false;
    }
    now_ms().saturating_sub(shown) < grace_ms
}

pub fn get_launcher_hwnd() -> usize {
    HOOK_CTX
        .get()
        .map(|c| c.launcher_hwnd.load(Ordering::Relaxed))
        .unwrap_or(0)
}

pub fn set_launcher_hwnd(hwnd: usize) {
    if let Some(ctx) = HOOK_CTX.get() {
        ctx.launcher_hwnd.store(hwnd, Ordering::Relaxed);
    }
}

pub fn set_launcher_visible(visible: bool) {
    if let Some(ctx) = HOOK_CTX.get() {
        ctx.launcher_visible.store(visible, Ordering::Relaxed);
    }
}

struct HookContext {
    hook_hwnd: AtomicUsize,
    game_blocked: AtomicBool,
    win_hook_enabled: AtomicBool,
    win_phys_down: AtomicBool,
    win_injected_down: AtomicBool,
    combo_used: AtomicBool,
    which_win_vk: AtomicU32,
    which_win_scan: AtomicU32,
    start_btn_hook_enabled: AtomicBool,
    start_btn_swallowed: AtomicBool,
    start_rect_count: AtomicUsize,
    start_rects: [AtomicRect; MAX_START_RECTS],
    last_win_down_ms: AtomicU64,
    last_shown_ms: AtomicU64,
    launcher_hwnd: AtomicUsize,
    launcher_visible: AtomicBool,
    shutting_down: AtomicBool,
}

static MONO_START: OnceCell<Instant> = OnceCell::new();
static HOOK_CTX: OnceCell<HookContext> = OnceCell::new();

fn make_key_input(vk: u32, scan: u32, extended: bool, key_up: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if key_up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk as u16),
                wScan: scan as u16,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: WIN_SHELL_EXTRA_INFO,
            },
        },
    }
}

unsafe fn send_keys(inputs: &[INPUT]) {
    let _ = SendInput(inputs, std::mem::size_of::<INPUT>() as i32);
}

unsafe fn cancel_start_menu() {
    send_keys(&[
        make_key_input(VK_MENU_MASK, 0, false, false),
        make_key_input(VK_MENU_MASK, 0, false, true),
    ]);
}

unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        if let Some(ctx) = HOOK_CTX.get() {
            if ctx.win_hook_enabled.load(Ordering::Relaxed) {
                let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
                let msg = wparam.0 as u32;
                let is_win = kb.vkCode == VK_LWIN.0 as u32 || kb.vkCode == VK_RWIN.0 as u32;
                let is_injected =
                    kb.dwExtraInfo == WIN_SHELL_EXTRA_INFO || (kb.flags.0 & LLKHF_INJECTED.0) != 0;

                if !is_injected {
                    let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
                    let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;

                    if is_win {
                        if is_down {
                            let now = now_ms();
                            let last_down = ctx.last_win_down_ms.load(Ordering::Relaxed);
                            let stuck = ctx.win_phys_down.load(Ordering::Relaxed)
                                && last_down > 0
                                && now.saturating_sub(last_down) < 10_000;
                            if stuck {
                                return LRESULT(1);
                            }
                            if ctx.game_blocked.load(Ordering::Relaxed) {
                                return CallNextHookEx(HHOOK::default(), code, wparam, lparam);
                            }
                            // Ждём отпускания Win или второй клавиши сочетания.
                            if ctx.win_injected_down.swap(false, Ordering::Relaxed) {
                                let prev_vk = ctx.which_win_vk.load(Ordering::Relaxed);
                                let prev_scan = ctx.which_win_scan.load(Ordering::Relaxed);
                                send_keys(&[make_key_input(prev_vk, prev_scan, true, true)]);
                            }
                            ctx.which_win_vk.store(kb.vkCode, Ordering::Relaxed);
                            ctx.which_win_scan.store(kb.scanCode, Ordering::Relaxed);
                            ctx.combo_used.store(false, Ordering::Relaxed);
                            ctx.win_phys_down.store(true, Ordering::Relaxed);
                            ctx.last_win_down_ms.store(now, Ordering::Relaxed);
                            cancel_start_menu();
                            return LRESULT(1);
                        } else if is_up {
                            if ctx.win_phys_down.swap(false, Ordering::Relaxed) {
                                let combo = ctx.combo_used.swap(false, Ordering::Relaxed);
                                let injected = ctx.win_injected_down.swap(false, Ordering::Relaxed);
                                let win_vk = ctx.which_win_vk.load(Ordering::Relaxed);
                                let win_scan = ctx.which_win_scan.load(Ordering::Relaxed);
                                if injected || combo {
                                    if injected {
                                        // 0xE8 перед Win UP предотвращает открытие Пуска при отмене Win+Shift.
                                        send_keys(&[
                                            make_key_input(VK_MENU_MASK, 0, false, false),
                                            make_key_input(VK_MENU_MASK, 0, false, true),
                                            make_key_input(win_vk, win_scan, true, true),
                                        ]);
                                    }
                                    return LRESULT(1);
                                }
                                // Обрабатываем одиночную Win до того, как Пуск сменит состояние.
                                cancel_start_menu();
                                let hwnd = ctx.hook_hwnd.load(Ordering::Relaxed);
                                if hwnd != 0 {
                                    let _ = PostMessageW(
                                        HWND(hwnd as *mut _),
                                        WM_WIN_TAP,
                                        WPARAM(0),
                                        LPARAM(0),
                                    );
                                }
                                return LRESULT(1);
                            }
                            // Если нажатие получила Windows (например, в игре), отпускание
                            // тоже должно дойти до неё, даже если режим уже изменился.
                        }
                    } else if is_down && ctx.win_phys_down.load(Ordering::Relaxed) {
                        ctx.combo_used.store(true, Ordering::Relaxed);
                        if !ctx.win_injected_down.swap(true, Ordering::Relaxed) {
                            let win_vk = ctx.which_win_vk.load(Ordering::Relaxed);
                            let win_scan = ctx.which_win_scan.load(Ordering::Relaxed);
                            let ext = (kb.flags.0 & LLKHF_EXTENDED.0) != 0;
                            send_keys(&[
                                make_key_input(win_vk, win_scan, true, false),
                                make_key_input(kb.vkCode, kb.scanCode, ext, false),
                            ]);
                            return LRESULT(1);
                        }
                    }
                }
            }
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

unsafe extern "system" fn ll_mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        if let Some(ctx) = HOOK_CTX.get() {
            if ctx.start_btn_hook_enabled.load(Ordering::Relaxed) {
                let msg = wparam.0 as u32;
                if msg == WM_LBUTTONDOWN || msg == WM_LBUTTONUP {
                    let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
                    let x = ms.pt.x;
                    let y = ms.pt.y;
                    let blocked = ctx.game_blocked.load(Ordering::Relaxed);
                    let count = ctx
                        .start_rect_count
                        .load(Ordering::Relaxed)
                        .min(MAX_START_RECTS);
                    let hit = !blocked && ctx.start_rects[..count].iter().any(|r| r.contains(x, y));
                    // Обе половины клика обрабатывает один владелец. При уходе
                    // курсора за границы кнопки отпускание отменяет действие.
                    if msg == WM_LBUTTONDOWN {
                        ctx.start_btn_swallowed.store(hit, Ordering::Relaxed);
                        if hit {
                            return LRESULT(1);
                        }
                    } else if let Some(toggle) = finish_start_click(&ctx.start_btn_swallowed, hit) {
                        if !toggle {
                            return LRESULT(1);
                        }
                        let hwnd = ctx.hook_hwnd.load(Ordering::Relaxed);
                        if hwnd != 0 {
                            let _ = PostMessageW(
                                HWND(hwnd as *mut _),
                                WM_START_BTN_CLICK,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                        return LRESULT(1);
                    }
                }
            }
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

// None — нажатие получила сама панель задач. Перехваченную пару завершаем
// ровно один раз, даже если курсор успел уйти за пределы кнопки.
fn finish_start_click(pressed: &AtomicBool, hit: bool) -> Option<bool> {
    pressed.swap(false, Ordering::Relaxed).then_some(hit)
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if event != EVENT_SYSTEM_FOREGROUND {
        return;
    }
    if let Some(ctx) = HOOK_CTX.get() {
        let launcher = ctx.launcher_hwnd.load(Ordering::Relaxed);
        if ctx.launcher_visible.load(Ordering::Relaxed)
            && !is_within_show_grace(180)
            && launcher != 0
            && !hwnd.0.is_null()
            && !is_same_root_window(hwnd.0 as usize, launcher)
        {
            post_hide_launcher(ctx);
        }
    }
}

fn refresh_start_button_rects(auto: &IUIAutomation, ctx: &HookContext) {
    unsafe {
        let mut found = Vec::<(i32, i32, i32, i32)>::new();
        let val = VARIANT::from(BSTR::from("StartButton"));
        let Ok(cond) = auto.CreatePropertyCondition(UIA_AutomationIdPropertyId, &val) else {
            return;
        };

        let mut taskbars = Vec::new();
        let tray_class: Vec<u16> = "Shell_TrayWnd\0".encode_utf16().collect();
        if let Ok(tb) = FindWindowW(PCWSTR(tray_class.as_ptr()), None) {
            if !tb.0.is_null() {
                taskbars.push(tb);
            }
        }
        let sec_class: Vec<u16> = "Shell_SecondaryTrayWnd\0".encode_utf16().collect();
        let mut prev = HWND::default();
        loop {
            let next = FindWindowExW(HWND::default(), prev, PCWSTR(sec_class.as_ptr()), None);
            match next {
                Ok(h) if !h.0.is_null() => {
                    taskbars.push(h);
                    prev = h;
                }
                _ => break,
            }
        }

        for tb in &taskbars {
            if let Ok(el) = auto.ElementFromHandle(*tb) {
                if let Ok(btn) = el.FindFirst(TreeScope_Descendants, &cond) {
                    if let Ok(r) = btn.CurrentBoundingRectangle() {
                        if r.right > r.left && r.bottom > r.top {
                            found.push((r.left, r.top, r.right, r.bottom));
                        }
                    }
                }
            }
        }

        let count = found.len().min(MAX_START_RECTS);
        for (i, (l, t, r, b)) in found.iter().copied().take(MAX_START_RECTS).enumerate() {
            ctx.start_rects[i].store(l, t, r, b);
        }
        ctx.start_rect_count.store(count, Ordering::Relaxed);
    }
}

unsafe extern "system" fn hotkey_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LauncherTrigger {
    Shortcut,
    Start,
}

pub struct HotkeyService {
    hwnd: usize,
    desired_combo: Arc<RwLock<String>>,
    desired_win_hook: Arc<AtomicBool>,
    desired_start_btn_hook: Arc<AtomicBool>,
    stopped: AtomicBool,
    thread_handle: Mutex<Option<JoinHandle<()>>>,
}

impl HotkeyService {
    pub fn start(
        initial_combo: String,
        initial_win_hook: bool,
        initial_start_btn_hook: bool,
        general_cfg: Arc<RwLock<GeneralConfig>>,
        on_trigger: Arc<dyn Fn(LauncherTrigger) + Send + Sync>,
        on_hide: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self> {
        let _ = MONO_START.set(Instant::now());

        let _ = HOOK_CTX.set(HookContext {
            hook_hwnd: AtomicUsize::new(0),
            game_blocked: AtomicBool::new(false),
            win_hook_enabled: AtomicBool::new(initial_win_hook),
            win_phys_down: AtomicBool::new(false),
            win_injected_down: AtomicBool::new(false),
            combo_used: AtomicBool::new(false),
            which_win_vk: AtomicU32::new(VK_LWIN.0 as u32),
            which_win_scan: AtomicU32::new(0x5B),
            start_btn_hook_enabled: AtomicBool::new(initial_start_btn_hook),
            start_btn_swallowed: AtomicBool::new(false),
            start_rect_count: AtomicUsize::new(0),
            start_rects: [
                AtomicRect::empty(),
                AtomicRect::empty(),
                AtomicRect::empty(),
                AtomicRect::empty(),
            ],
            last_win_down_ms: AtomicU64::new(0),
            last_shown_ms: AtomicU64::new(0),
            launcher_hwnd: AtomicUsize::new(0),
            launcher_visible: AtomicBool::new(false),
            shutting_down: AtomicBool::new(false),
        });

        let guard_bg = general_cfg.clone();
        thread::Builder::new()
            .name("win-shell-guard-cache".into())
            .spawn(move || unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let automation: Option<IUIAutomation> =
                    CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok();

                loop {
                    let Some(ctx) = HOOK_CTX.get() else {
                        break;
                    };
                    if ctx.shutting_down.load(Ordering::Relaxed) {
                        break;
                    }

                    let win_on = ctx.win_hook_enabled.load(Ordering::Relaxed);
                    let start_btn_on = ctx.start_btn_hook_enabled.load(Ordering::Relaxed);
                    let any_hook = win_on || start_btn_on;
                    let blocked = any_hook && guard::is_blocked(&guard_bg.read()).is_some();
                    ctx.game_blocked.store(blocked, Ordering::Relaxed);

                    // Клик обрабатывается до того, как панель задач отметит Пуск нажатым.
                    if start_btn_on {
                        if let Some(auto) = automation.as_ref() {
                            refresh_start_button_rects(auto, ctx);
                        }
                    }

                    // Страховка от зависания неактивного окна: если лаунчер остался видимым,
                    // а фокус уже у другого окна (и прошло окно открытия), скрываем его.
                    let launcher_hv = ctx.launcher_hwnd.load(Ordering::Relaxed);
                    if launcher_hv != 0
                        && !is_within_show_grace(250)
                        && IsWindowVisible(HWND(launcher_hv as *mut _)).as_bool()
                    {
                        let fg = GetForegroundWindow().0 as usize;
                        if fg != 0
                            && !is_same_root_window(fg, launcher_hv)
                            && !is_shell_start_window(fg)
                        {
                            post_hide_launcher(ctx);
                        }
                    }

                    thread::sleep(Duration::from_millis(300));
                }
            })?;

        let desired_combo = Arc::new(RwLock::new(initial_combo));
        let desired_win_hook = Arc::new(AtomicBool::new(initial_win_hook));
        let desired_start_btn_hook = Arc::new(AtomicBool::new(initial_start_btn_hook));

        let (tx, rx) = std::sync::mpsc::channel::<usize>();
        let combo_clone = desired_combo.clone();
        let win_hook_clone = desired_win_hook.clone();
        let start_btn_clone = desired_start_btn_hook.clone();

        let handle = thread::Builder::new()
            .name("win-shell-hotkey".into())
            .spawn(move || unsafe {
                let class_name: Vec<u16> = "WinShellHotkeyWindow\0".encode_utf16().collect();
                let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(hotkey_wnd_proc),
                    hInstance: hinst,
                    lpszClassName: PCWSTR(class_name.as_ptr()),
                    ..Default::default()
                };
                RegisterClassW(&wc);

                let hwnd = CreateWindowExW(
                    Default::default(),
                    PCWSTR(class_name.as_ptr()),
                    PCWSTR(class_name.as_ptr()),
                    Default::default(),
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    None,
                    hinst,
                    None,
                )
                .unwrap_or_default();

                if let Some(ctx) = HOOK_CTX.get() {
                    ctx.hook_hwnd.store(hwnd.0 as usize, Ordering::Relaxed);
                }
                let _ = tx.send(hwnd.0 as usize);
                if hwnd.0.is_null() {
                    log::error!("Не удалось создать message-only окно для RegisterHotKey");
                    return;
                }

                let fg_hook = SetWinEventHook(
                    EVENT_SYSTEM_FOREGROUND,
                    EVENT_SYSTEM_FOREGROUND,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                );

                let mut active_kb_hook: Option<HHOOK> = None;
                let mut active_mouse_hook: Option<HHOOK> = None;
                apply_config(
                    hwnd,
                    &combo_clone.read(),
                    win_hook_clone.load(Ordering::Relaxed),
                    start_btn_clone.load(Ordering::Relaxed),
                    &mut active_kb_hook,
                    &mut active_mouse_hook,
                );

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    match msg.message {
                        WM_HOTKEY if msg.wParam.0 as i32 == HOTKEY_ID => {
                            let blocked = guard::is_blocked(&general_cfg.read()).is_some();
                            if !blocked {
                                on_trigger(LauncherTrigger::Shortcut);
                            }
                        }
                        WM_WIN_TAP | WM_START_BTN_CLICK => {
                            let blocked = HOOK_CTX
                                .get()
                                .map(|c| c.game_blocked.load(Ordering::Relaxed))
                                .unwrap_or(false);
                            if !blocked {
                                on_trigger(LauncherTrigger::Start);
                            }
                        }
                        WM_HIDE_LAUNCHER => {
                            on_hide();
                        }
                        WM_RECONFIGURE => {
                            let combo = combo_clone.read().clone();
                            let kb_on = win_hook_clone.load(Ordering::Relaxed);
                            let mouse_on = start_btn_clone.load(Ordering::Relaxed);
                            if let Some(ctx) = HOOK_CTX.get() {
                                ctx.win_hook_enabled.store(kb_on, Ordering::Relaxed);
                                ctx.start_btn_hook_enabled
                                    .store(mouse_on, Ordering::Relaxed);
                                if !kb_on {
                                    release_injected_win_if_needed(ctx);
                                }
                                if !mouse_on {
                                    ctx.start_btn_swallowed.store(false, Ordering::Relaxed);
                                }
                            }
                            apply_config(
                                hwnd,
                                &combo,
                                kb_on,
                                mouse_on,
                                &mut active_kb_hook,
                                &mut active_mouse_hook,
                            );
                        }
                        WM_SHUTDOWN_HOOK | WM_QUIT => break,
                        _ => {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                }

                let _ = UnregisterHotKey(hwnd, HOTKEY_ID);
                if let Some(h) = active_kb_hook.take() {
                    let _ = UnhookWindowsHookEx(h);
                }
                if let Some(h) = active_mouse_hook.take() {
                    let _ = UnhookWindowsHookEx(h);
                }
                if !fg_hook.0.is_null() {
                    let _ = UnhookWinEvent(fg_hook);
                }
                if let Some(ctx) = HOOK_CTX.get() {
                    release_injected_win_if_needed(ctx);
                }
            })?;

        let hwnd = rx.recv().unwrap_or(0);
        Ok(Self {
            hwnd,
            desired_combo,
            desired_win_hook,
            desired_start_btn_hook,
            stopped: AtomicBool::new(false),
            thread_handle: Mutex::new(Some(handle)),
        })
    }

    pub fn status_summary(&self) -> String {
        format!(
            "explorer_hook=off win_key={} start_button={}",
            self.desired_win_hook.load(Ordering::Relaxed),
            self.desired_start_btn_hook.load(Ordering::Relaxed),
        )
    }

    pub fn update(&self, combo: &str, intercept_win_key: bool, intercept_start_button: bool) {
        *self.desired_combo.write() = combo.to_string();
        self.desired_win_hook
            .store(intercept_win_key, Ordering::Relaxed);
        self.desired_start_btn_hook
            .store(intercept_start_button, Ordering::Relaxed);
        if self.hwnd != 0 {
            unsafe {
                let _ = PostMessageW(
                    HWND(self.hwnd as *mut _),
                    WM_RECONFIGURE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    pub fn stop(&self) {
        if self.stopped.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(ctx) = HOOK_CTX.get() {
            ctx.shutting_down.store(true, Ordering::SeqCst);
            unsafe {
                release_injected_win_if_needed(ctx);
            }
        }
        if self.hwnd != 0 {
            unsafe {
                let _ = PostMessageW(
                    HWND(self.hwnd as *mut _),
                    WM_SHUTDOWN_HOOK,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
        if let Some(handle) = self.thread_handle.lock().take() {
            let _ = handle.join();
        }
    }
}

impl Drop for HotkeyService {
    fn drop(&mut self) {
        self.stop();
    }
}

unsafe fn release_injected_win_if_needed(ctx: &HookContext) {
    ctx.win_phys_down.store(false, Ordering::Relaxed);
    ctx.combo_used.store(false, Ordering::Relaxed);
    if ctx.win_injected_down.swap(false, Ordering::Relaxed) {
        let win_vk = ctx.which_win_vk.load(Ordering::Relaxed);
        let win_scan = ctx.which_win_scan.load(Ordering::Relaxed);
        send_keys(&[make_key_input(win_vk, win_scan, true, true)]);
    }
}

unsafe fn apply_config(
    hwnd: HWND,
    combo: &str,
    intercept_win_key: bool,
    intercept_start_button: bool,
    active_kb_hook: &mut Option<HHOOK>,
    active_mouse_hook: &mut Option<HHOOK>,
) {
    let _ = UnregisterHotKey(hwnd, HOTKEY_ID);
    match parse_hotkey(combo) {
        Ok(parsed) => {
            if let Err(err) = RegisterHotKey(
                hwnd,
                HOTKEY_ID,
                HOT_KEY_MODIFIERS(parsed.modifiers),
                parsed.vk,
            ) {
                log::warn!("Не удалось зарегистрировать хоткей '{combo}': {err}");
            } else {
                log::info!("Хоткей зарегистрирован: {combo}");
            }
        }
        Err(_) if combo.is_empty() => {} // Лаунчер отключён.
        Err(err) => log::warn!("Ошибка разбора хоткея '{combo}': {err}"),
    }

    if intercept_win_key && active_kb_hook.is_none() {
        match SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), None, 0) {
            Ok(hook) => *active_kb_hook = Some(hook),
            Err(err) => log::error!("Не удалось установить WH_KEYBOARD_LL: {err}"),
        }
    } else if !intercept_win_key {
        if let Some(hook) = active_kb_hook.take() {
            let _ = UnhookWindowsHookEx(hook);
        }
    }

    if intercept_start_button && active_mouse_hook.is_none() {
        match SetWindowsHookExW(WH_MOUSE_LL, Some(ll_mouse_proc), None, 0) {
            Ok(hook) => *active_mouse_hook = Some(hook),
            Err(err) => log::error!("Не удалось установить WH_MOUSE_LL: {err}"),
        }
    } else if !intercept_start_button {
        if let Some(hook) = active_mouse_hook.take() {
            let _ = UnhookWindowsHookEx(hook);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_click_consumes_only_its_own_release() {
        let pressed = AtomicBool::new(false);
        assert_eq!(finish_start_click(&pressed, true), None);
        for hit in [true, false, true] {
            pressed.store(true, Ordering::Relaxed);
            assert_eq!(finish_start_click(&pressed, hit), Some(hit));
            assert_eq!(finish_start_click(&pressed, true), None);
        }
    }

    #[test]
    fn parse_valid_hotkeys() {
        let hk = parse_hotkey("Alt+Space").unwrap();
        assert_eq!(hk.vk, VK_SPACE.0 as u32);
        assert_ne!(hk.modifiers & MOD_ALT.0, 0);

        let hk2 = parse_hotkey("Ctrl+Shift+K").unwrap();
        assert_eq!(hk2.vk, 'K' as u32);
        assert_ne!(hk2.modifiers & MOD_CONTROL.0, 0);
        assert_ne!(hk2.modifiers & MOD_SHIFT.0, 0);
    }

    #[test]
    fn reject_bare_key_without_modifier() {
        assert!(parse_hotkey("Space").is_err());
    }
}
