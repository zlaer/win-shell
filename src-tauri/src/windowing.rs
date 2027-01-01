use parking_lot::RwLock;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};
use win_shell_core::apps::AppEntry;
use win_shell_core::config::{
    Animation, Config, FrecencyState, MonitorTarget, PinnedList, WindowPosition,
};
use win_shell_core::hotkey::HotkeyService;
use win_shell_core::hotkey::LauncherTrigger;
use win_shell_core::module::{EventBus, ModuleRegistry, ShellEvent};
use win_shell_core::AppPaths;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMSBT_AUTO, DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW,
    DWMWA_BORDER_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_COLOR_NONE,
    DWMWA_CAPTION_COLOR, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_TEXT_COLOR,
    DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_DONOTROUND, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SetActiveWindow, VK_LBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::Shell::{
    DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetCursorPos,
    GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, IsIconic,
    GetWindowLongW, IsWindowVisible, SetWindowLongW, GWL_EXSTYLE, GWL_STYLE,
    STYLESTRUCT, WM_NCDESTROY, WM_STYLECHANGING, WS_CAPTION, WS_EX_WINDOWEDGE,
    SetForegroundWindow, SetWindowPos, HWND_NOTOPMOST, HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER,
};

pub struct SharedState {
    pub transition: LauncherTransition,
    pub shadow: crate::shadow::LauncherShadow,
    pub paths: AppPaths,
    pub config: Arc<RwLock<Config>>,
    pub pinned: RwLock<PinnedList>,
    pub frecency: RwLock<FrecencyState>,
    pub apps: RwLock<Vec<AppEntry>>,
    pub events: Arc<EventBus>,
    pub modules: RwLock<ModuleRegistry>,
    pub hotkey: RwLock<Option<HotkeyService>>,
    pub general_for_hotkey: Arc<RwLock<win_shell_core::config::GeneralConfig>>,
}

// Ответ WebView и резервный таймер действуют только для своего закрытия.
#[derive(Default)]
pub struct LauncherTransition(parking_lot::Mutex<TransitionState>);

#[derive(Default)]
struct TransitionState {
    token: u32,
    from_start: bool,
    activated: bool,
    closing: bool,
    opened: bool,
    stable_samples: u8,
    settling: bool,
    pending_blur: bool,
    return_to: Option<ReturnWindow>,
    last_hide: &'static str,
}

impl LauncherTransition {
    fn show(&self, previous: Option<ReturnWindow>, from_start: bool) -> u32 {
        let mut state = self.0.lock();
        // Повторное нажатие в середине закрытия продолжает тот же сеанс.
        if !state.opened && (!state.closing || state.last_hide == "blur") {
            state.return_to = previous;
        }
        state.token = state.token.wrapping_add(1);
        state.from_start = from_start;
        state.activated = false;
        state.opened = true;
        state.stable_samples = 0;
        state.settling = true;
        state.pending_blur = false;
        state.closing = false;
        state.token
    }

    // Только подтверждённая активация разрешает автоскрытие при потере фокуса.
    // Два последовательных наблюдения исключают мгновенный возврат в Пуск.
    fn observe_focus(&self, id: u32, focused: bool) -> bool {
        let mut state = self.0.lock();
        if !state.opened || state.token != id || !state.settling {
            return false;
        }
        state.stable_samples = if focused { state.stable_samples + 1 } else { 0 };
        if state.stable_samples == 2 {
            state.settling = false;
            return true;
        }
        false
    }

    fn current(&self, id: u32) -> bool {
        let state = self.0.lock();
        state.opened && state.token == id
    }

    fn mark_active(&self, id: u32) {
        let mut state = self.0.lock();
        if state.opened && state.token == id {
            state.activated = true;
        }
    }

    // После первой активации потеря фокуса может быть выбором пользователя.
    // Отложенный запрос не должен возвращать лаунчер поверх другого приложения.
    fn can_retry_activation(&self, id: u32) -> bool {
        let state = self.0.lock();
        state.opened && state.token == id && state.settling && !state.activated
    }

    fn awaiting_start_focus(&self, id: u32) -> bool {
        let state = self.0.lock();
        state.opened && state.token == id && state.settling
    }

    // Отказ в активации не равен потере фокуса. Таймер сам по себе
    // не должен закрывать окно, которое ни разу не стало активным.
    fn should_end_start_wait(&self, id: u32, clicked: bool, switched: bool) -> bool {
        (clicked || switched) && self.awaiting_start_focus(id)
    }

    fn settle(&self, id: u32) -> bool {
        let mut state = self.0.lock();
        if state.token != id || !state.opened {
            return false;
        }
        state.settling = false;
        true
    }

    // Focused(false) и уведомление Windows нередко описывают один переход.
    fn queue_blur(&self) -> Option<u32> {
        let mut state = self.0.lock();
        if !state.opened || state.settling || state.pending_blur {
            return None;
        }
        state.pending_blur = true;
        Some(state.token)
    }

    fn take_blur(&self, id: u32) -> bool {
        let mut state = self.0.lock();
        state.token == id && std::mem::take(&mut state.pending_blur)
    }

    pub fn status(&self) -> String {
        let state = self.0.lock();
        let phase = if state.closing {
            "closing"
        } else if state.opened {
            "open"
        } else {
            "hidden"
        };
        format!(
            "launcher={phase} transition={} last_hide={} settling={} focused={} source={} activated={}",
            state.token,
            state.last_hide,
            state.opened && state.settling,
            launcher_has_focus(),
            if state.from_start { "start" } else { "shortcut" },
            state.activated
        )
    }

    pub fn is_closing(&self) -> bool {
        self.0.lock().closing
    }

    fn begin_hide(&self, reason: &'static str) -> Option<u32> {
        let mut state = self.0.lock();
        if !state.opened {
            return None;
        }
        state.opened = false;
        state.last_hide = reason;
        state.closing = true;
        state.token = state.token.wrapping_add(1);
        Some(state.token)
    }

    fn finish(&self, token: u32) -> Option<ClosedSession> {
        let mut state = self.0.lock();
        if !state.closing || state.token != token {
            return None;
        }
        state.closing = false;
        let previous = state.return_to.take();
        Some(ClosedSession {
            return_to: if state.last_hide == "blur" { None } else { previous },
        })
    }
}

#[test]
fn delayed_activation_cannot_steal_focus_after_a_switch_or_close() {
    let transition = LauncherTransition::default();
    for from_start in [true, false] {
        let id = transition.show(None, from_start);
        assert!(transition.can_retry_activation(id));
        transition.mark_active(id);
        assert!(!transition.can_retry_activation(id));
        let hide = transition.begin_hide("blur").unwrap();
        assert_eq!(transition.finish(hide).unwrap().return_to, None);
        let next = transition.show(None, from_start);
        assert!(!transition.can_retry_activation(id));
        assert!(transition.settle(next));
        assert!(!transition.can_retry_activation(next));
    }
}

#[test]
fn start_without_activation_survives_timeout_but_respects_user_switches() {
    let transition = LauncherTransition::default();
    let id = transition.show(None, true);
    for _ in 0..60 {
        assert!(!transition.observe_focus(id, false));
        assert!(!transition.should_end_start_wait(id, false, false));
        assert!(transition.queue_blur().is_none());
    }
    assert!(transition.should_end_start_wait(id, true, false));
    assert!(transition.should_end_start_wait(id, false, true));
    transition.mark_active(id);
    assert!(!transition.observe_focus(id, true));
    assert!(!transition.observe_focus(id, false));
    assert!(!transition.should_end_start_wait(id, false, false));
    transition.begin_hide("toggle").unwrap();
    let next = transition.show(None, true);
    transition.mark_active(id);
    assert!(!transition.0.lock().activated);
    assert!(!transition.awaiting_start_focus(id));
    assert!(transition.settle(next));
    assert!(!transition.awaiting_start_focus(next));
}

#[test]
fn start_waits_for_stable_focus_instead_of_closing_on_failed_activation() {
    let transition = LauncherTransition::default();
    let id = transition.show(None, true);
    for focused in [false, true, false, false, true] {
        assert!(!transition.observe_focus(id, focused));
        assert!(transition.queue_blur().is_none());
    }
    assert!(transition.observe_focus(id, true));
    assert_eq!(transition.queue_blur(), Some(id));
    let next = transition.show(None, true);
    assert!(!transition.observe_focus(id, true));
    assert!(!transition.observe_focus(next, true));
    assert!(transition.queue_blur().is_none());
}

#[test]
fn blur_is_coalesced_and_scoped_to_one_opening() {
    let transition = LauncherTransition::default();
    let first = transition.show(None, false);
    assert!(transition.queue_blur().is_none());
    assert!(transition.settle(first));
    assert_eq!(transition.queue_blur(), Some(first));
    assert!(transition.queue_blur().is_none());
    transition.begin_hide("toggle").unwrap();
    let second = transition.show(None, false);
    assert!(!transition.settle(first));
    assert!(transition.settle(second));
    assert_eq!(transition.queue_blur(), Some(second));
    assert!(!transition.take_blur(first));
    assert!(transition.take_blur(second));
}

#[test]
fn reopening_cancels_pending_hide_and_ignores_stale_completions() {
    let transition = LauncherTransition::default();
    let original = ReturnWindow { handle: 10, pid: 100 };
    let other = ReturnWindow { handle: 20, pid: 200 };
    let opening = transition.show(Some(original), true);
    let first = transition.begin_hide("toggle").unwrap();
    assert!(transition.begin_hide("blur").is_none());
    assert_ne!(transition.show(Some(other), true), opening);
    assert!(!transition.is_closing());
    let second = transition.begin_hide("toggle").unwrap();
    assert_eq!(transition.finish(first), None);
    assert!(transition.is_closing());
    assert_eq!(transition.finish(second).unwrap().return_to, Some(original));
    assert_eq!(transition.finish(second), None);
    assert!(transition.begin_hide("blur").is_none());
    transition.show(Some(other), true);
    let third = transition.begin_hide("toggle").unwrap();
    assert_eq!(transition.finish(third).unwrap().return_to, Some(other));
    transition.show(Some(original), true);
    let blur = transition.begin_hide("blur").unwrap();
    assert_eq!(transition.finish(blur).unwrap().return_to, None);
}

#[test]
fn reopening_after_switching_apps_keeps_the_new_window() {
    let transition = LauncherTransition::default();
    let original = ReturnWindow { handle: 10, pid: 100 };
    let other = ReturnWindow { handle: 20, pid: 200 };
    transition.show(Some(original), true);
    let blur = transition.begin_hide("blur").unwrap();
    transition.show(Some(other), true);
    assert_eq!(transition.finish(blur), None);
    let hide = transition.begin_hide("toggle").unwrap();
    assert_eq!(transition.finish(hide).unwrap().return_to, Some(other));
}

pub fn settings_has_focus(app: &AppHandle) -> bool {
    app.get_webview_window("settings")
        .and_then(|win| win.hwnd().ok())
        .is_some_and(|hwnd| {
            win_shell_core::hotkey::is_same_root_window(
                unsafe { GetForegroundWindow().0 as usize },
                hwnd.0 as usize,
            )
        })
}

#[derive(Debug, PartialEq, Eq)]
struct ClosedSession {
    return_to: Option<ReturnWindow>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ReturnWindow {
    handle: usize,
    pid: u32,
}

fn is_taskbar(hwnd: HWND) -> bool {
    let mut class = [0; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut class) } as usize;
    matches!(
        String::from_utf16_lossy(&class[..len]).as_str(),
        "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    )
}

impl ReturnWindow {
    fn capture(handle: usize, launcher: usize) -> Option<Self> {
        if handle == 0
            || win_shell_core::hotkey::is_same_root_window(handle, launcher)
            || win_shell_core::hotkey::is_shell_start_window(handle)
        {
            return None;
        }
        let hwnd = HWND(handle as *mut _);
        if is_taskbar(hwnd) {
            return None;
        }
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        (pid != 0).then_some(Self { handle, pid })
    }

    // Активируем прежнее окно ДО SW_HIDE. После скрытия Windows уже может
    // выбрать другое окно. Не меняем порядок вручную и не отменяем Alt+Tab.
    fn restore(self, launcher: usize) {
        let hwnd = HWND(self.handle as *mut _);
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid != self.pid || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return;
            }
            // Даже короткий переход через панель задач или пустой foreground
            // может быть переключением приложений. Возвращаем только свой фокус.
            if win_shell_core::hotkey::is_same_root_window(GetForegroundWindow().0 as usize, launcher) {
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }
}

// Только Webview::set_focus (MoveFocus). WebviewWindow::set_focus при отказе
// Windows может эмулировать Alt, что срабатывает на глобальных хоткеях.
fn focus_search(win: &WebviewWindow) {
    if let Err(err) = win.as_ref().set_focus() {
        log::warn!("Не удалось передать фокус WebView2: {err}");
    }
    let _ = win.emit("launcher-focus", ());
}

// Одиночная Win, в отличие от RegisterHotKey, не всегда даёт процессу
// право активации. Только при первом показе и только пока исходное окно
// осталось активным. Отсоединяемся до передачи фокуса WebView и анимации.
fn activate_on_start(hwnd: HWND, previous: usize) {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() || fg.0 as usize != previous || mouse_pressed() {
            return;
        }
        let current = GetCurrentThreadId();
        let other = GetWindowThreadProcessId(fg, None);
        if other == 0 || other == current || !AttachThreadInput(current, other, true).as_bool() {
            return;
        }
        if GetForegroundWindow() == fg {
            let _ = SetForegroundWindow(hwnd);
            let _ = SetActiveWindow(hwnd);
        }
        if !AttachThreadInput(current, other, false).as_bool() {
            log::warn!("Не удалось разъединить очереди ввода после открытия лаунчера");
        }
    }
}

fn activate_launcher(app: &AppHandle, hwnd: HWND, start: Option<usize>) -> bool {
    if hwnd.0.is_null() || !unsafe { IsWindowVisible(hwnd).as_bool() } {
        return false;
    }
    if !launcher_has_focus() {
        unsafe { let _ = SetForegroundWindow(hwnd); }
        if let Some(previous) = start.filter(|_| !launcher_has_focus()) {
            activate_on_start(hwnd, previous);
        }
        if !launcher_has_focus() {
            return false;
        }
    }
    if let Some(win) = app.get_webview_window("launcher") {
        focus_search(&win);
    }
    true
}

#[tauri::command]
pub fn launcher_input_ready(app: AppHandle, token: Option<u32>) {
    let state = app.state::<Arc<SharedState>>();
    let active = {
        let s = state.transition.0.lock();
        s.opened && token.is_none_or(|id| id == s.token)
    };
    if active && launcher_has_focus() {
        if let Some(win) = app.get_webview_window("launcher") {
            focus_search(&win);
        }
    }
}

/// Позиционирует окно лаунчера с учётом DPI, выбранного монитора и положения панели задач.
pub fn position_and_show_launcher(app: &AppHandle, state: &SharedState) {
    show_launcher(app, state, false);
}

fn show_launcher(app: &AppHandle, state: &SharedState, from_start: bool) {
    if !state.config.read().launcher_enabled() {
        open_settings_window(app);
        return;
    }
    let Some(win) = app.get_webview_window("launcher") else {
        return;
    };

    // Запоминаем предыдущее обычное окно, чтобы при скрытии не отдавать фокус скрытому SearchHost.
    let our_hwnd = win.hwnd().map(|h| h.0 as usize).unwrap_or(0);
    if our_hwnd != 0 {
        win_shell_core::hotkey::set_launcher_hwnd(our_hwnd);
    }
    let prev_fg = unsafe { GetForegroundWindow().0 as usize };
    let previous = ReturnWindow::capture(prev_fg, our_hwnd);

    let config = state.config.read();
    let theme = crate::commands::launcher_theme(&state.paths.themes_dir, &config);
    let fullscreen = theme == "aurora-launchpad";
    let frost = is_frost(theme);
    let cfg = config.window.clone();
    drop(config);
    let opening = state.transition.show(previous, from_start);
    apply_launcher_geometry(&win, &cfg, fullscreen);
    let radius = if frost { crate::shadow::FROST_RADIUS } else { 8 };

    // Ставим отметку ДО win.show(), чтобы транзиторный Focused(false) во время показа не закрыл окно мгновенно.
    win_shell_core::hotkey::mark_launcher_shown();
    // Снимем inert до передачи клавиатуры. Отрисовка тени может занять
    // несколько кадров при первом открытии на мониторе с высоким DPI.
    let _ = win.emit(
        "launcher-opened",
        (cfg.enter_animation, cfg.enter_animation_ms.clamp(80, 400), opening),
    );
    let _ = win.show();
    if our_hwnd != 0 {
        let hwnd = HWND(our_hwnd as *mut _);
        if activate_launcher(app, hwnd, from_start.then_some(prev_fg)) {
            state.transition.mark_active(opening);
        }
        state.shadow.show(hwnd, if fullscreen { 0 } else { cfg.shadow_strength }, radius);
    }
    state.events.emit(ShellEvent::LauncherShow);

    if from_start {
        wait_for_start_focus(app, opening, our_hwnd, prev_fg);
        return;
    }

    // При вызове горячей клавишей возможна короткая передача фокуса WebView.
    // Дожидаемся окончания входной анимации, затем сверяем реальный foreground.
    let settle_ms = if cfg.enter_animation == Animation::None {
        200
    } else {
        cfg.enter_animation_ms.clamp(160, 400) + 60
    };
    let handle = app.clone();
    std::thread::spawn(move || {
        for (delay, final_check) in [(45, false), (settle_ms - 45, true)] {
            std::thread::sleep(Duration::from_millis(delay as u64));
            let h = handle.clone();
            let _ = handle.run_on_main_thread(move || {
                let state = h.state::<Arc<SharedState>>();
                if !state.transition.current(opening) {
                    return;
                }
                let hwnd = HWND(our_hwnd as *mut _);
                let fg = unsafe { GetForegroundWindow().0 as usize };
                let ours = win_shell_core::hotkey::is_same_root_window(fg, our_hwnd);
                let retry = !ours && state.transition.can_retry_activation(opening) && !mouse_pressed() && (fg == 0
                    || fg == prev_fg
                    || win_shell_core::hotkey::is_shell_start_window(fg));
                if ours || (retry && activate_launcher(&h, hwnd, None)) {
                    state.transition.mark_active(opening);
                }
                if final_check && state.transition.settle(opening) {
                    check_launcher_focus(&h);
                }
            });
        }
    });
}

fn start_target_unchanged(fg: HWND, previous: usize) -> bool {
    let current = fg.0 as usize;
    current == 0 || current == previous || is_taskbar(fg)
        || win_shell_core::hotkey::is_shell_start_window(current)
}

// При Win Windows может ещё держать фокус на панели задач, даже когда
// win.show() уже вернул успех. Таймер не является подтверждением активации.
fn wait_for_start_focus(app: &AppHandle, opening: u32, hwnd: usize, prev_fg: usize) {
    let handle = app.clone();
    let shared = app.state::<Arc<SharedState>>().inner().clone();
    std::thread::spawn(move || {
        let mut elapsed = Duration::ZERO;
        let mut retries = [45, 130, 280, 500].into_iter().peekable();
        let mut mouse_down = mouse_pressed();
        let mut was_focused = false;
        while shared.transition.awaiting_start_focus(opening) {
            let delay = Duration::from_millis(if elapsed.as_millis() < 600 { 20 } else { 40 });
            std::thread::sleep(delay);
            elapsed += delay;
            let down = mouse_pressed();
            let clicked = down && !mouse_down;
            mouse_down = down;
            if !shared.transition.awaiting_start_focus(opening) {
                break;
            }
            let fg = unsafe { GetForegroundWindow() };
            let focused = win_shell_core::hotkey::is_same_root_window(fg.0 as usize, hwnd);
            if focused && !was_focused {
                shared.transition.mark_active(opening);
                let h = handle.clone();
                let _ = handle.run_on_main_thread(move || {
                    if h.state::<Arc<SharedState>>().transition.current(opening)
                        && launcher_has_focus()
                    {
                        if let Some(win) = h.get_webview_window("launcher") {
                            focus_search(&win);
                        }
                    }
                });
            }
            let switched = !focused && (was_focused || !start_target_unchanged(fg, prev_fg));
            was_focused = focused;
            if !focused && shared.transition.should_end_start_wait(opening, clicked, switched) {
                let h = handle.clone();
                let _ = handle.run_on_main_thread(move || {
                    let state = h.state::<Arc<SharedState>>();
                    if state.transition.settle(opening) {
                        check_launcher_focus(&h);
                    }
                });
                break;
            }
            if elapsed.as_millis() >= 350 && shared.transition.observe_focus(opening, focused) {
                break;
            }
            if retries.peek().is_some_and(|&ms| elapsed.as_millis() >= ms) {
                retries.next();
                if focused {
                    continue;
                }
                let h = handle.clone();
                let _ = handle.run_on_main_thread(move || {
                    let state = h.state::<Arc<SharedState>>();
                    if !state.transition.can_retry_activation(opening) || launcher_has_focus() || mouse_pressed()
                    {
                        return;
                    }
                    let fg = unsafe { GetForegroundWindow() };
                    if start_target_unchanged(fg, prev_fg) {
                        if activate_launcher(&h, HWND(hwnd as *mut _), None) {
                            state.transition.mark_active(opening);
                        }
                    } else if state.transition.settle(opening) {
                        check_launcher_focus(&h);
                    }
                });
            }
        }
    });
}

fn mouse_pressed() -> bool {
    unsafe {
        GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 || GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0
    }
}

fn launcher_has_focus() -> bool {
    let fg = unsafe { GetForegroundWindow().0 as usize };
    win_shell_core::hotkey::is_same_root_window(fg, win_shell_core::hotkey::get_launcher_hwnd())
}

pub fn check_launcher_focus(app: &AppHandle) {
    if launcher_has_focus() {
        return;
    }
    let state = app.state::<Arc<SharedState>>();
    let Some(opening) = state.transition.queue_blur() else {
        return;
    };
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(55));
        let h = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            let state = h.state::<Arc<SharedState>>();
            if !state.transition.take_blur(opening) || launcher_has_focus() {
                return;
            }
            let fg = unsafe { GetForegroundWindow().0 as usize };
            if fg == 0 {
                return;
            }
            request_hide(&h, "blur");
        });
    });
}

pub fn hide_launcher(app: &AppHandle) {
    request_hide(app, "command");
}

fn request_hide(app: &AppHandle, reason: &'static str) {
    let state = app.state::<Arc<SharedState>>();
    let Some(win) = app.get_webview_window("launcher") else {
        return;
    };
    if !win.is_visible().unwrap_or(false) {
        return;
    }
    let Some(token) = state.transition.begin_hide(reason) else {
        return;
    };
    win_shell_core::hotkey::set_launcher_visible(false);
    let cfg = state.config.read().window.clone();
    let duration = if cfg.exit_animation == Animation::None {
        0
    } else {
        cfg.exit_animation_ms.clamp(80, 400)
    };
    if win
        .emit("launcher-closing", (cfg.exit_animation, duration, token))
        .is_err()
        || duration == 0
    {
        finish_launcher_hide(app, token);
        return;
    }
    // Если WebView ещё загружается или не отвечает, всё равно закрываем окно.
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(duration as u64 + 150));
        let h = handle.clone();
        let _ = handle.run_on_main_thread(move || finish_launcher_hide(&h, token));
    });
}

// HWND_TOPMOST нужен только при показе. Скрытые окна не должны оставаться
// в верхней группе окон, в том числе при переключении в полноэкранный режим.
pub(crate) fn clear_topmost(hwnd: HWND) {
    unsafe {
        let _ = SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
    }
}

pub fn finish_launcher_hide(app: &AppHandle, token: u32) {
    let state = app.state::<Arc<SharedState>>();
    let Some(session) = state.transition.finish(token) else {
        return;
    };
    state.shadow.hide();
    let Some(win) = app.get_webview_window("launcher") else {
        return;
    };
    if !win.is_visible().unwrap_or(false) {
        return;
    }
    if let (Some(previous), Ok(hwnd)) = (session.return_to, win.hwnd()) {
        previous.restore(hwnd.0 as usize);
    }
    let _ = win.hide();
    if let Ok(hwnd) = win.hwnd() {
        clear_topmost(HWND(hwnd.0));
    }
    let _ = win.emit("launcher-hidden", token);
    state.events.emit(ShellEvent::LauncherHide);
}

pub fn toggle_launcher(app: &AppHandle, state: &SharedState) {
    toggle_from(app, state, LauncherTrigger::Shortcut);
}

pub fn toggle_from(app: &AppHandle, state: &SharedState, source: LauncherTrigger) {
    let Some(win) = app.get_webview_window("launcher") else {
        return;
    };
    let visible = win.is_visible().unwrap_or(false);
    if visible && !state.transition.is_closing() {
        request_hide(app, "toggle");
    } else {
        show_launcher(app, state, source != LauncherTrigger::Shortcut);
    }
}

pub fn open_settings_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("settings") {
        let _ = win.unminimize();
        let _ = win.show();
        if let Ok(hwnd) = win.hwnd() {
            unsafe {
                let _ = SetForegroundWindow(HWND(hwnd.0));
            }
        }
    }
}

fn apply_launcher_geometry(
    win: &WebviewWindow,
    cfg: &win_shell_core::config::WindowConfig,
    fullscreen: bool,
) {
    let Ok(hwnd_raw) = win.hwnd() else {
        return;
    };
    let hwnd = HWND(hwnd_raw.0);

    unsafe {
        let monitor = match cfg.monitor {
            MonitorTarget::Cursor => {
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST)
            }
            MonitorTarget::Primary => {
                MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY)
            }
        };

        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut mi).as_bool() {
            return;
        }

        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        let scale = (dpi_x as f64 / 96.0).max(1.0);

        let work: RECT = mi.rcWork;
        let full: RECT = mi.rcMonitor;
        if fullscreen {
            let _ = SetWindowPos(
                hwnd, HWND_TOPMOST, full.left, full.top,
                full.right - full.left, full.bottom - full.top, SWP_NOACTIVATE,
            );
            return;
        }

        let width_px = ((cfg.width.clamp(420, 1200) as f64) * scale).round() as i32;
        let max_w = (work.right - work.left - 24).max(360);
        let width_px = width_px.min(max_w);

        let height_px = ((cfg.max_height.clamp(320, 1000) as f64) * scale).round() as i32;
        let max_h = (work.bottom - work.top - 24).max(280);
        let height_px = height_px.min(max_h);

        let margin = (14.0 * scale).round() as i32;
        let offset_y = ((cfg.offset_y as f64) * scale).round() as i32;

        let x = work.left + ((work.right - work.left) - width_px) / 2;
        let y = match cfg.position {
            WindowPosition::Center => {
                work.top + ((work.bottom - work.top) - height_px) / 2 + offset_y
            }
            WindowPosition::Taskbar => {
                // Определяем, у какого края находится панель задач, сравнивая rcWork и rcMonitor.
                let top_bar = work.top > full.top;
                let bottom_bar = work.bottom < full.bottom;
                if top_bar && !bottom_bar {
                    work.top + margin + offset_y
                } else {
                    work.bottom - height_px - margin + offset_y
                }
            }
        };

        // Не пересоздаём поверхность WebView при повторном открытии в том же размере.
        let mut current = RECT::default();
        let mut flags = SWP_NOACTIVATE;
        if GetWindowRect(hwnd, &mut current).is_ok() {
            if current.right - current.left == width_px && current.bottom - current.top == height_px
            {
                flags |= SWP_NOSIZE;
            }
            if current.left == x && current.top == y {
                flags |= SWP_NOMOVE;
            }
        }
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            width_px,
            height_px,
            flags,
        );
    }
}

fn is_frost(theme: &str) -> bool {
    matches!(theme, "frost-panel" | "frost-panel-dark")
}

// tao заново задаёт стили при show() и hide(). Меняем их до применения,
// пока Windows ещё не нарисовала заголовок за прозрачным WebView.
unsafe extern "system" fn frost_frame_proc(
    hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, _: usize,
) -> LRESULT {
    if msg == WM_NCDESTROY {
        let _ = RemoveWindowSubclass(hwnd, Some(frost_frame_proc), id);
    }
    let result = DefSubclassProc(hwnd, msg, wp, lp);
    if msg == WM_STYLECHANGING && lp.0 != 0 {
        let style = &mut *(lp.0 as *mut STYLESTRUCT);
        match wp.0 as i32 {
            n if n == GWL_STYLE.0 => style.styleNew &= !WS_CAPTION.0,
            n if n == GWL_EXSTYLE.0 => style.styleNew &= !WS_EX_WINDOWEDGE.0,
            _ => {}
        }
    }
    result
}

fn set_frost_frame_filter(hwnd: HWND, enabled: bool) {
    const ID: usize = 1;
    unsafe {
        let mut saved = 0;
        let installed = GetWindowSubclass(hwnd, Some(frost_frame_proc), ID, Some(&mut saved));
        if installed.as_bool() == enabled {
            return;
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if enabled {
            // Сохраняем только биты рамки, не затрагивая видимость и фокус.
            let frame = (style & WS_CAPTION.0) | (ex & WS_EX_WINDOWEDGE.0);
            if !SetWindowSubclass(hwnd, Some(frost_frame_proc), ID, frame as usize).as_bool() {
                log::warn!("Не удалось отключить рамку Frost");
            }
            SetWindowLongW(hwnd, GWL_STYLE, (style & !WS_CAPTION.0) as i32);
            SetWindowLongW(hwnd, GWL_EXSTYLE, (ex & !WS_EX_WINDOWEDGE.0) as i32);
        } else {
            let _ = RemoveWindowSubclass(hwnd, Some(frost_frame_proc), ID);
            SetWindowLongW(hwnd, GWL_STYLE, (style | (saved as u32 & WS_CAPTION.0)) as i32);
            SetWindowLongW(hwnd, GWL_EXSTYLE, (ex | (saved as u32 & WS_EX_WINDOWEDGE.0)) as i32);
        }
    }
}

#[test]
fn frost_frame_stays_off_during_style_changes_and_restores() {
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_CLIPSIBLINGS, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    unsafe {
        let style = (WS_POPUP | WS_CAPTION | WS_CLIPSIBLINGS).0 as i32;
        let ex = WS_EX_WINDOWEDGE | WS_EX_TOOLWINDOW;
        let hwnd = CreateWindowExW(
            ex, w!("STATIC"), None, WS_POPUP | WS_CAPTION,
            0, 0, 420, 390, None, None, None, None,
        ).unwrap();
        for _ in 0..3 {
            set_frost_frame_filter(hwnd, true);
            SetWindowLongW(hwnd, GWL_STYLE, style);
            SetWindowLongW(hwnd, GWL_EXSTYLE, ex.0 as i32);
            assert_eq!(GetWindowLongW(hwnd, GWL_STYLE) as u32, style as u32 & !WS_CAPTION.0);
            assert_eq!(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32, WS_EX_TOOLWINDOW.0);
        }
        set_frost_frame_filter(hwnd, false);
        assert_eq!(GetWindowLongW(hwnd, GWL_STYLE), style);
        assert_eq!(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32, ex.0);
        DestroyWindow(hwnd).unwrap();
    }
}

// Системная подложка видна за радиусом WebView, а область GDI не сглаживает края.
// У Frost весь контур, включая прозрачные углы, рисует один слой WebView.
fn native_backdrop<'a>(theme: &str, backdrop: &'a str) -> &'a str {
    if is_frost(theme) { "none" } else { backdrop }
}

#[test]
fn frost_uses_webview_surface_only() {
    for effect in ["acrylic", "mica", "auto", "none"] {
        assert_eq!(native_backdrop("frost-panel", effect), "none");
        assert_eq!(native_backdrop("frost-panel-dark", effect), "none");
        assert_eq!(native_backdrop("start-graphite", effect), effect);
    }
}

#[repr(C)]
struct Margins {
    cx_left_width: i32,
    cx_right_width: i32,
    cy_top_height: i32,
    cy_bottom_height: i32,
}

#[link(name = "dwmapi")]
extern "system" {
    fn DwmExtendFrameIntoClientArea(hwnd: HWND, p_mar_inset: *const Margins) -> i32;
}

pub fn apply_dwm_style(win: &WebviewWindow, themes_dir: &std::path::Path, cfg: &Config) {
    let theme = crate::commands::launcher_theme(themes_dir, cfg);
    let backdrop = native_backdrop(theme, &cfg.window.backdrop);
    let frost = is_frost(theme);
    let Ok(hwnd_raw) = win.hwnd() else {
        return;
    };
    unsafe {
        let hwnd = HWND(hwnd_raw.0);

        // Отключаем стандартную DWM-анимацию скрытия/показа: убирает рывки при закрытии прозрачного WebView2.
        let disable_transitions: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            &disable_transitions as *const _ as *const _,
            std::mem::size_of::<i32>() as u32,
        );

        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const _,
            std::mem::size_of::<i32>() as u32,
        );

        set_frost_frame_filter(hwnd, frost);
        let border = if frost { DWMWA_COLOR_NONE } else { DWMWA_COLOR_DEFAULT };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border as *const _ as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        let corner = if frost { DWMWCP_DONOTROUND } else { DWMWCP_ROUND };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            std::mem::size_of::<i32>() as u32,
        );

        let backdrop_type = match backdrop {
            "acrylic" => DWMSBT_TRANSIENTWINDOW,
            "mica" => DWMSBT_MAINWINDOW,
            "auto" => DWMSBT_AUTO,
            _ => DWMSBT_NONE,
        };
        // Расширяем только нижний край на 1px (cyTopHeight = 0), чтобы включить DWM-поверхность
        // без призрачных кнопок «— □ ×» и серой шапки заголовка.
        let margins = if backdrop == "none" {
            Margins {
                cx_left_width: 0,
                cx_right_width: 0,
                cy_top_height: 0,
                cy_bottom_height: 0,
            }
        } else {
            Margins {
                cx_left_width: 0,
                cx_right_width: 0,
                cy_top_height: 0,
                cy_bottom_height: 1,
            }
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop_type as *const _ as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        let _ = SetWindowPos(
            hwnd,
            HWND::default(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

/// Тёмный заголовок окна настроек в тон графитовой темы (#1e1e1e).
pub fn apply_settings_dwm_style(win: &WebviewWindow) {
    let Ok(hwnd_raw) = win.hwnd() else {
        return;
    };
    unsafe {
        let hwnd = HWND(hwnd_raw.0);
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        let caption_color: u32 = 0x001E_1E1E;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            &caption_color as *const _ as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        let text_color: u32 = 0x00EC_ECEC;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TEXT_COLOR,
            &text_color as *const _ as *const _,
            std::mem::size_of::<u32>() as u32,
        );
    }
}
