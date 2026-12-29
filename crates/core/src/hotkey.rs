use crate::config::GeneralConfig;
use crate::explorer_mod::{resolve_twinui_symbols, ExplorerModManager, TwinuiSymbols};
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
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW,
    PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, SetWinEventHook, TreeScope_Descendants, UnhookWinEvent,
    UIA_AutomationIdPropertyId, HWINEVENTHOOK,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, SendInput, UnregisterHotKey, HOT_KEY_MODIFIERS, INPUT, INPUT_0,
    INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, VIRTUAL_KEY, VK_ESCAPE, VK_LWIN,
    VK_RETURN, VK_RWIN, VK_SPACE, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW,
    FindWindowExW, FindWindowW, GetAncestor, GetForegroundWindow, GetMessageW,
    GetWindowThreadProcessId, IsWindow, IsWindowVisible, PostMessageW, RegisterClassW,
    SetForegroundWindow, SetWindowPos, SetWindowsHookExW, ShowWindowAsync, TranslateMessage,
    UnhookWindowsHookEx, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, GA_ROOT, HHOOK,
    HWND_MESSAGE, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, LLKHF_INJECTED, MSG, MSLLHOOKSTRUCT,
    SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE,
    SW_SHOWNA, WH_KEYBOARD_LL, WH_MOUSE_LL, WINEVENT_OUTOFCONTEXT, WM_APP, WM_HOTKEY, WM_KEYDOWN,
    WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSW,
};

const HOTKEY_ID: i32 = 1;
const WM_RECONFIGURE: u32 = WM_APP + 10;
const WM_SHUTDOWN_HOOK: u32 = WM_APP + 11;
const WM_WIN_TAP: u32 = WM_APP + 12;
const WM_START_BTN_CLICK: u32 = WM_APP + 13;
const WM_HIDE_LAUNCHER: u32 = WM_APP + 14;
const WM_EXPLORER_START_TOGGLE: u32 = WM_APP + 15;
const WM_EXPLORER_MOD_INSTALL: u32 = WM_APP + 16;

// Неиспользуемая виртуальная клавиша 0xE8 маскирует одиночное нажатие Win,
// не ломая Win+E / Win+D / Win+Tab / Win+Shift+S.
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
        anyhow::bail!("Укажите модификатор (Alt, Ctrl, Shift или Win) для безопасного RegisterHotKey");
    }

    Ok(ParsedHotkey { modifiers: mods, vk })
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

fn is_window_uncloaked(hwnd_val: usize) -> bool {
    if hwnd_val == 0 {
        return false;
    }
    unsafe {
        let mut cloaked: u32 = 1;
        let ok = DwmGetWindowAttribute(
            HWND(hwnd_val as *mut _),
            DWMWA_CLOAKED,
            &mut cloaked as *mut _ as *mut _,
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok();
        ok && cloaked == 0
    }
}

pub fn is_any_start_window_uncloaked() -> bool {
    let Some(ctx) = HOOK_CTX.get() else {
        return false;
    };
    is_window_uncloaked(ctx.search_hwnd.load(Ordering::Relaxed))
        || is_window_uncloaked(ctx.start_hwnd.load(Ordering::Relaxed))
}

/// Устанавливает последний безопасный HWND (не win-shell, не Start/Search),
/// куда можно вернуть фокус при закрытии меню или подавлении случайного Пуска.
pub fn set_safe_prev_fg(hwnd: usize) {
    if let Some(ctx) = HOOK_CTX.get() {
        if hwnd != 0 && !is_shell_start_window(hwnd) {
            ctx.safe_prev_fg.store(hwnd, Ordering::Relaxed);
        }
    }
}

pub fn get_safe_prev_fg() -> usize {
    HOOK_CTX
        .get()
        .map(|c| c.safe_prev_fg.load(Ordering::Relaxed))
        .unwrap_or(0)
}

#[inline]
fn now_ms() -> u64 {
    MONO_START
        .get()
        .map(|t| t.elapsed().as_millis() as u64)
        .unwrap_or(0)
}

pub fn should_suppress_start_popup() -> bool {
    let Some(ctx) = HOOK_CTX.get() else {
        return false;
    };
    let active = ctx.win_hook_enabled.load(Ordering::Relaxed)
        || ctx.start_btn_hook_enabled.load(Ordering::Relaxed);
    if !active || ctx.game_blocked.load(Ordering::Relaxed) {
        return false;
    }
    let now = now_ms();
    let last_combo = ctx.last_combo_ms.load(Ordering::Relaxed);
    if last_combo > 0 && now.saturating_sub(last_combo) < 2000 {
        return false;
    }
    if ctx.launcher_visible.load(Ordering::Relaxed) {
        return true;
    }
    let last_tap = ctx.last_swallow_tap_ms.load(Ordering::Relaxed);
    last_tap > 0 && now.saturating_sub(last_tap) < 1200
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
    last_swallow_tap_ms: AtomicU64,
    last_combo_ms: AtomicU64,
    last_search_combo_ms: AtomicU64,
    last_win_down_ms: AtomicU64,
    last_shown_ms: AtomicU64,
    last_explorer_toggle_ms: AtomicU64,
    launcher_hwnd: AtomicUsize,
    launcher_visible: AtomicBool,
    safe_prev_fg: AtomicUsize,
    search_hwnd: AtomicUsize,
    start_hwnd: AtomicUsize,
    start_menu_suppressed: AtomicBool,
    search_host_suppressed: AtomicBool,
    explorer_mod_active: AtomicBool,
    shutting_down: AtomicBool,
    visibility_lock: Mutex<()>,
}

static MONO_START: OnceCell<Instant> = OnceCell::new();
static HOOK_CTX: OnceCell<HookContext> = OnceCell::new();

unsafe fn force_fg_hwnd(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    if SetForegroundWindow(hwnd).as_bool() && GetForegroundWindow() == hwnd {
        return true;
    }
    let fg = GetForegroundWindow();
    let cur = GetCurrentThreadId();
    let fgt = if !fg.0.is_null() {
        GetWindowThreadProcessId(fg, None)
    } else {
        0
    };
    let attached = if fgt != 0 && fgt != cur {
        AttachThreadInput(cur, fgt, true).as_bool()
    } else {
        false
    };
    let _ = BringWindowToTop(hwnd);
    let _ = SetForegroundWindow(hwnd);
    if attached {
        let _ = AttachThreadInput(cur, fgt, false);
    }
    is_same_root_window(GetForegroundWindow().0 as usize, hwnd.0 as usize)
}

/// Находит CoreWindow процессов StartMenuExperienceHost.exe и SearchHost.exe.
/// В Windows 11 эти окна скрыты от EnumWindows, поэтому используем FindWindowExW.
unsafe fn refresh_shell_core_windows(ctx: &HookContext) {
    let cls: Vec<u16> = "Windows.UI.Core.CoreWindow\0".encode_utf16().collect();
    let mut prev = HWND::default();
    let mut found_start = 0usize;
    let mut found_search = 0usize;

    while let Ok(h) = FindWindowExW(HWND::default(), prev, PCWSTR(cls.as_ptr()), None) {
        if h.0.is_null() {
            break;
        }
        prev = h;
        let hv = h.0 as usize;
        match shell_window_kind(hv) {
            Some(ShellWindowKind::Start) => found_start = hv,
            Some(ShellWindowKind::Search) => found_search = hv,
            None => {}
        }
        if found_start != 0 && found_search != 0 {
            break;
        }
    }

    ctx.start_hwnd.store(found_start, Ordering::Relaxed);
    ctx.search_hwnd.store(found_search, Ordering::Relaxed);
}

unsafe fn set_search_host_visible(hwnd: HWND, visible: bool) {
    // Без SWP_ASYNCWINDOWPOS: SearchHost.exe игнорирует асинхронный SW_HIDE/SWP_HIDEWINDOW.
    let base = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
    let flags = if visible {
        base | SWP_SHOWWINDOW
    } else {
        base | SWP_HIDEWINDOW
    };
    let _ = SetWindowPos(hwnd, HWND::default(), 0, 0, 0, 0, flags);
}

unsafe fn set_start_menu_hidden_locked(ctx: &HookContext, hidden: bool) {
    let mut start_hv = ctx.start_hwnd.load(Ordering::Relaxed);
    let mut search_hv = ctx.search_hwnd.load(Ordering::Relaxed);
    if start_hv == 0
        || !IsWindow(HWND(start_hv as *mut _)).as_bool()
        || search_hv == 0
        || !IsWindow(HWND(search_hv as *mut _)).as_bool()
    {
        refresh_shell_core_windows(ctx);
        start_hv = ctx.start_hwnd.load(Ordering::Relaxed);
        search_hv = ctx.search_hwnd.load(Ordering::Relaxed);
    }

    if start_hv != 0 {
        let hwnd = HWND(start_hv as *mut _);
        if IsWindow(hwnd).as_bool() {
            if hidden {
                if !ctx.start_menu_suppressed.swap(true, Ordering::Relaxed) {
                    log::info!("Подавление окна Пуска активно (hwnd=0x{start_hv:X})");
                }
                if IsWindowVisible(hwnd).as_bool() {
                    let _ = ShowWindowAsync(hwnd, SW_HIDE);
                }
            } else if ctx.start_menu_suppressed.swap(false, Ordering::Relaxed) {
                // SW_SHOWNA восстанавливает WS_VISIBLE, не раскрывая меню Пуск (cloak остаётся 2).
                let _ = ShowWindowAsync(hwnd, SW_SHOWNA);
                log::info!("Окно Пуска восстановлено (hwnd=0x{start_hv:X})");
            }
        }
    }

    if search_hv != 0 {
        let hwnd = HWND(search_hv as *mut _);
        if IsWindow(hwnd).as_bool() {
            // Если пользователь явно нажал Win+S / Win+Q — оставляем SearchHost видимым, пока он открыт.
            let last_search = ctx.last_search_combo_ms.load(Ordering::Relaxed);
            let search_allowed = last_search > 0
                && (now_ms().saturating_sub(last_search) < 5000 || is_window_uncloaked(search_hv));
            if hidden && !search_allowed {
                if last_search > 0 {
                    ctx.last_search_combo_ms.store(0, Ordering::Relaxed);
                }
                if !ctx.search_host_suppressed.swap(true, Ordering::Relaxed) {
                    log::info!("Подавление SearchHost активно (hwnd=0x{search_hv:X})");
                }
                if IsWindowVisible(hwnd).as_bool() {
                    set_search_host_visible(hwnd, false);
                }
            } else if ctx.search_host_suppressed.swap(false, Ordering::Relaxed) {
                // SWP_SHOWWINDOW восстанавливает WS_VISIBLE, сохраняя cloak=2 (без вспышки Поиска).
                set_search_host_visible(hwnd, true);
                log::info!("Окно SearchHost восстановлено (hwnd=0x{search_hv:X})");
            }
        }
    }
}

fn sync_start_menu_visibility(ctx: &HookContext) {
    let _guard = ctx.visibility_lock.lock();
    // Когда активен нативный хук в explorer.exe (twinui.pcshell.dll), окна Пуска и Поиска
    // вообще не нужно скрывать — ShowStartView перехватывается до их вызова.
    let want_hidden = !ctx.shutting_down.load(Ordering::Relaxed)
        && !ctx.explorer_mod_active.load(Ordering::Relaxed)
        && (ctx.win_hook_enabled.load(Ordering::Relaxed)
            || ctx.start_btn_hook_enabled.load(Ordering::Relaxed))
        && !ctx.game_blocked.load(Ordering::Relaxed);
    unsafe {
        set_start_menu_hidden_locked(ctx, want_hidden);
    }
}

fn restore_start_menu_if_suppressed() {
    if let Some(ctx) = HOOK_CTX.get() {
        let _guard = ctx.visibility_lock.lock();
        unsafe {
            set_start_menu_hidden_locked(ctx, false);
        }
    }
}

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
                            // Отложенный Win DOWN + маска vkE8:
                            // 1) VK_LWIN/VK_RWIN вообще не уходят в win32k при одиночном нажатии/спаме;
                            // 2) vkE8 гасит любую возможную активацию Start/Search и даёт окну приоритет фокуса.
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
                            send_keys(&[
                                make_key_input(VK_MENU_MASK, 0, false, false),
                                make_key_input(VK_MENU_MASK, 0, false, true),
                            ]);
                            return LRESULT(1);
                        } else if is_up {
                            if ctx.win_phys_down.swap(false, Ordering::Relaxed) {
                                let combo = ctx.combo_used.swap(false, Ordering::Relaxed);
                                let injected = ctx.win_injected_down.swap(false, Ordering::Relaxed);
                                let win_vk = ctx.which_win_vk.load(Ordering::Relaxed);
                                let win_scan = ctx.which_win_scan.load(Ordering::Relaxed);
                                if injected || combo {
                                    ctx.last_combo_ms.store(now_ms(), Ordering::Relaxed);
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
                                // Одиночное нажатие Win: в win32k не уходит VK_LWIN/VK_RWIN, только маска vkE8.
                                send_keys(&[
                                    make_key_input(VK_MENU_MASK, 0, false, false),
                                    make_key_input(VK_MENU_MASK, 0, false, true),
                                ]);
                                ctx.last_swallow_tap_ms.store(now_ms(), Ordering::Relaxed);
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
                            } else if !ctx.game_blocked.load(Ordering::Relaxed) {
                                return LRESULT(1);
                            }
                        }
                    } else if is_down && ctx.win_phys_down.load(Ordering::Relaxed) {
                        ctx.combo_used.store(true, Ordering::Relaxed);
                        let now = now_ms();
                        ctx.last_combo_ms.store(now, Ordering::Relaxed);
                        // Для явных Win+S / Win+Q временно возвращаем SearchHost вне потока WH_KEYBOARD_LL.
                        if kb.vkCode == 0x53 || kb.vkCode == 0x51 {
                            ctx.last_search_combo_ms.store(now, Ordering::Relaxed);
                            let sh = ctx.search_hwnd.load(Ordering::Relaxed);
                            if sh != 0 && ctx.search_host_suppressed.swap(false, Ordering::Relaxed)
                            {
                                let _ = thread::spawn(move || unsafe {
                                    set_search_host_visible(HWND(sh as *mut _), true);
                                });
                            }
                        }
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
                if msg == WM_LBUTTONDOWN {
                    let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
                    let x = ms.pt.x;
                    let y = ms.pt.y;
                    let blocked = ctx.game_blocked.load(Ordering::Relaxed);
                    let mut hit = false;
                    if !blocked {
                        let count = ctx
                            .start_rect_count
                            .load(Ordering::Relaxed)
                            .min(MAX_START_RECTS);
                        for i in 0..count {
                            if ctx.start_rects[i].contains(x, y) {
                                hit = true;
                                break;
                            }
                        }
                    }
                    if hit {
                        ctx.start_btn_swallowed.store(true, Ordering::Relaxed);
                        ctx.last_swallow_tap_ms.store(now_ms(), Ordering::Relaxed);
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
                } else if msg == WM_LBUTTONUP
                    && ctx.start_btn_swallowed.swap(false, Ordering::Relaxed)
                {
                    return LRESULT(1);
                }
            }
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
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
    if event == EVENT_SYSTEM_FOREGROUND || event == EVENT_OBJECT_UNCLOAKED {
        let hv = hwnd.0 as usize;
        if let Some(ctx) = HOOK_CTX.get() {
            let start_hv = ctx.start_hwnd.load(Ordering::Relaxed);
            let search_hv = ctx.search_hwnd.load(Ordering::Relaxed);
            // Реагируем только на реальные CoreWindow Пуска/Поиска (игнорируем служебные IME/Tooltip окна).
            let kind = if hv != 0 && hv == search_hv {
                Some(ShellWindowKind::Search)
            } else if hv != 0 && hv == start_hv {
                Some(ShellWindowKind::Start)
            } else {
                None
            };

            if kind.is_some() {
                if should_suppress_start_popup() {
                    if kind == Some(ShellWindowKind::Search) {
                        set_search_host_visible(HWND(hv as *mut _), false);
                        ctx.search_host_suppressed.store(true, Ordering::Relaxed);
                    } else {
                        let _ = ShowWindowAsync(HWND(hv as *mut _), SW_HIDE);
                        ctx.start_menu_suppressed.store(true, Ordering::Relaxed);
                    }
                    let target = if ctx.launcher_visible.load(Ordering::Relaxed) {
                        ctx.launcher_hwnd.load(Ordering::Relaxed)
                    } else {
                        ctx.safe_prev_fg.load(Ordering::Relaxed)
                    };
                    if target != 0 && target != hv {
                        let ok = force_fg_hwnd(HWND(target as *mut _));
                        // Если удержать фокус на лаунчере не удалось вне окна открытия — закрываем его.
                        if ctx.launcher_visible.load(Ordering::Relaxed)
                            && !is_within_show_grace(180)
                            && !ok
                        {
                            post_hide_launcher(ctx);
                        }
                    }
                }
            } else if event == EVENT_SYSTEM_FOREGROUND
                && ctx.launcher_visible.load(Ordering::Relaxed)
                && !is_within_show_grace(180)
            {
                let launcher_hv = ctx.launcher_hwnd.load(Ordering::Relaxed);
                if launcher_hv != 0 && hv != 0 && !is_same_root_window(hv, launcher_hv) {
                    post_hide_launcher(ctx);
                }
            }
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
                            found.push((r.left - 2, r.top - 2, r.right + 2, r.bottom + 2));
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
    explorer_mod: Arc<Mutex<Option<ExplorerModManager>>>,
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
            last_swallow_tap_ms: AtomicU64::new(0),
            last_combo_ms: AtomicU64::new(0),
            last_search_combo_ms: AtomicU64::new(0),
            last_win_down_ms: AtomicU64::new(0),
            last_shown_ms: AtomicU64::new(0),
            last_explorer_toggle_ms: AtomicU64::new(0),
            launcher_hwnd: AtomicUsize::new(0),
            launcher_visible: AtomicBool::new(false),
            safe_prev_fg: AtomicUsize::new(0),
            search_hwnd: AtomicUsize::new(0),
            start_hwnd: AtomicUsize::new(0),
            start_menu_suppressed: AtomicBool::new(false),
            search_host_suppressed: AtomicBool::new(false),
            explorer_mod_active: AtomicBool::new(false),
            shutting_down: AtomicBool::new(false),
            visibility_lock: Mutex::new(()),
        });

        let explorer_mod: Arc<Mutex<Option<ExplorerModManager>>> = Arc::new(Mutex::new(None));
        let explorer_mod_bg = explorer_mod.clone();
        let explorer_mod_hk = explorer_mod.clone();
        let pending_symbols: Arc<Mutex<Option<TwinuiSymbols>>> = Arc::new(Mutex::new(None));
        let pending_symbols_hk = pending_symbols.clone();
        let install_in_flight = Arc::new(AtomicBool::new(false));
        let install_in_flight_hk = install_in_flight.clone();

        let guard_bg = general_cfg.clone();
        thread::Builder::new()
            .name("win-shell-guard-cache".into())
            .spawn(move || unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let automation: Option<IUIAutomation> =
                    CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok();

                let mut tick = 0u32;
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

                    let prev_mod_active = ctx.explorer_mod_active.load(Ordering::Relaxed);
                    let mod_active = if let Some(m) = explorer_mod_bg.try_lock() {
                        if let Some(mgr) = m.as_ref() {
                            let hooked = mgr.is_hooked();
                            mgr.set_flags(win_on, start_btn_on);
                            mgr.set_game_blocked(blocked);
                            hooked
                        } else {
                            false
                        }
                    } else {
                        prev_mod_active
                    };
                    ctx.explorer_mod_active.store(mod_active, Ordering::Relaxed);
                    // Если explorer.exe перезапустился вручную, переустанавливаем модуль.
                    if any_hook && prev_mod_active && !mod_active {
                        let hook_hv = ctx.hook_hwnd.load(Ordering::Relaxed);
                        if hook_hv != 0 {
                            let _ = PostMessageW(
                                HWND(hook_hv as *mut _),
                                WM_RECONFIGURE,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    }

                    // На старте и каждые ~3с обновляем кэш CoreWindow на случай перезапуска Start/Search.
                    if tick % 10 == 0
                        || (any_hook
                            && (ctx.start_hwnd.load(Ordering::Relaxed) == 0
                                || ctx.search_hwnd.load(Ordering::Relaxed) == 0))
                    {
                        let _guard = ctx.visibility_lock.lock();
                        refresh_shell_core_windows(ctx);
                    }

                    // Удерживаем StartMenuExperienceHost/SearchHost скрытыми только в fallback-режиме
                    // (когда нативный explorer-модуль ещё не активен).
                    sync_start_menu_visibility(ctx);

                    // Координаты кнопки Пуск обновляем только в fallback-режиме (без explorer-модуля).
                    if !mod_active && ctx.start_btn_hook_enabled.load(Ordering::Relaxed) {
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

                    tick = tick.wrapping_add(1);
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
                let uncloak_hook = SetWinEventHook(
                    EVENT_OBJECT_UNCLOAKED,
                    EVENT_OBJECT_UNCLOAKED,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                );

                let mut active_kb_hook: Option<HHOOK> = None;
                let mut active_mouse_hook: Option<HHOOK> = None;
                let any_init = win_hook_clone.load(Ordering::Relaxed)
                    || start_btn_clone.load(Ordering::Relaxed);
                apply_config(
                    hwnd,
                    &combo_clone.read(),
                    win_hook_clone.load(Ordering::Relaxed),
                    start_btn_clone.load(Ordering::Relaxed),
                    &mut active_kb_hook,
                    &mut active_mouse_hook,
                );
                if any_init {
                    spawn_symbol_resolve(
                        hwnd.0 as usize,
                        explorer_mod_hk.clone(),
                        pending_symbols_hk.clone(),
                        install_in_flight_hk.clone(),
                    );
                }

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    match msg.message {
                        WM_HOTKEY if msg.wParam.0 as i32 == HOTKEY_ID => {
                            let blocked = guard::is_blocked(&general_cfg.read()).is_some();
                            if !blocked {
                                on_trigger(LauncherTrigger::Shortcut);
                            }
                        }
                        WM_EXPLORER_START_TOGGLE => {
                            if let Some(ctx) = HOOK_CTX.get() {
                                let now = now_ms();
                                let prev = ctx.last_explorer_toggle_ms.swap(now, Ordering::Relaxed);
                                if prev > 0 && now.saturating_sub(prev) < 60 {
                                    continue;
                                }
                                let blocked = ctx.game_blocked.load(Ordering::Relaxed);
                                if !blocked {
                                    on_trigger(LauncherTrigger::Start);
                                }
                            }
                        }
                        WM_EXPLORER_MOD_INSTALL => {
                            // Устанавливаем WH_GETMESSAGE на долгоживущем потоке win-shell-hotkey,
                            // т.к. Windows снимает WH_GETMESSAGE сразу при завершении потока-установщика!
                            let sym = pending_symbols_hk.lock().take();
                            let kb_on = win_hook_clone.load(Ordering::Relaxed);
                            let mouse_on = start_btn_clone.load(Ordering::Relaxed);
                            let want_on = kb_on || mouse_on;
                            let shutting = HOOK_CTX
                                .get()
                                .map(|c| c.shutting_down.load(Ordering::Relaxed))
                                .unwrap_or(true);
                            if let Some(sym) = sym {
                                if want_on && !shutting {
                                    let need_install = {
                                        let mut guard = explorer_mod_hk.lock();
                                        let alive = guard
                                            .as_ref()
                                            .map(|m| m.is_hooked())
                                            .unwrap_or(false);
                                        if !alive {
                                            if let Some(mut stale) = guard.take() {
                                                stale.stop();
                                            }
                                            true
                                        } else {
                                            false
                                        }
                                    };
                                    if need_install {
                                        match ExplorerModManager::install(
                                            hwnd.0 as usize,
                                            &sym,
                                            kb_on,
                                            mouse_on,
                                        ) {
                                            Ok(mgr) => {
                                                *explorer_mod_hk.lock() = Some(mgr);
                                                if let Some(ctx) = HOOK_CTX.get() {
                                                    ctx.explorer_mod_active
                                                        .store(true, Ordering::Relaxed);
                                                    release_injected_win_if_needed(ctx);
                                                    if let Some(h) = active_kb_hook.take() {
                                                        let _ = UnhookWindowsHookEx(h);
                                                    }
                                                    if let Some(h) = active_mouse_hook.take() {
                                                        let _ = UnhookWindowsHookEx(h);
                                                    }
                                                    sync_start_menu_visibility(ctx);
                                                    log::info!("Переключено на нативный перехват explorer.exe (LL-хуки сняты)");
                                                }
                                            }
                                            Err(err) => {
                                                log::warn!(
                                                    "Не удалось активировать explorer-модуль: {err}"
                                                );
                                            }
                                        }
                                    }
                                }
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
                            let any_on = kb_on || mouse_on;
                            let mut mod_active = false;
                            if let Some(mgr) = explorer_mod_hk.lock().as_ref() {
                                mgr.set_flags(kb_on, mouse_on);
                                mod_active = mgr.is_hooked();
                            }
                            if any_on && !mod_active {
                                spawn_symbol_resolve(
                                    hwnd.0 as usize,
                                    explorer_mod_hk.clone(),
                                    pending_symbols_hk.clone(),
                                    install_in_flight_hk.clone(),
                                );
                            }
                            if let Some(ctx) = HOOK_CTX.get() {
                                ctx.win_hook_enabled.store(kb_on, Ordering::Relaxed);
                                ctx.start_btn_hook_enabled.store(mouse_on, Ordering::Relaxed);
                                ctx.explorer_mod_active.store(mod_active, Ordering::Relaxed);
                                if !kb_on || mod_active {
                                    release_injected_win_if_needed(ctx);
                                }
                                if !mouse_on || mod_active {
                                    ctx.start_btn_swallowed.store(false, Ordering::Relaxed);
                                }
                                sync_start_menu_visibility(ctx);
                            }
                            // Если нативный explorer-модуль активен, LL-хуки не ставим.
                            apply_config(
                                hwnd,
                                &combo,
                                kb_on && !mod_active,
                                mouse_on && !mod_active,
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
                if let Some(mut mgr) = explorer_mod_hk.lock().take() {
                    mgr.stop();
                }
                if !fg_hook.0.is_null() {
                    let _ = UnhookWinEvent(fg_hook);
                }
                if !uncloak_hook.0.is_null() {
                    let _ = UnhookWinEvent(uncloak_hook);
                }
                if let Some(ctx) = HOOK_CTX.get() {
                    release_injected_win_if_needed(ctx);
                }
                restore_start_menu_if_suppressed();
            })?;

        let hwnd = rx.recv().unwrap_or(0);
        Ok(Self {
            hwnd,
            desired_combo,
            desired_win_hook,
            desired_start_btn_hook,
            explorer_mod,
            stopped: AtomicBool::new(false),
            thread_handle: Mutex::new(Some(handle)),
        })
    }

    pub fn status_summary(&self) -> String {
        if let Some(m) = self.explorer_mod.try_lock() {
            if let Some(mgr) = m.as_ref() {
                return format!(
                    "explorer_hook={} hits={} err={}",
                    mgr.status(),
                    mgr.hit_count(),
                    mgr.last_error()
                );
            }
        }
        "explorer_hook=off".into()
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
        // Гарантируем остановку explorer-модуля и восстановление окон до app.exit(0).
        if let Some(mut mgr) = self.explorer_mod.lock().take() {
            mgr.stop();
        }
        restore_start_menu_if_suppressed();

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

fn spawn_symbol_resolve(
    target_hwnd: usize,
    slot: Arc<Mutex<Option<ExplorerModManager>>>,
    pending_symbols: Arc<Mutex<Option<TwinuiSymbols>>>,
    in_flight: Arc<AtomicBool>,
) {
    if in_flight.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = thread::Builder::new()
        .name("win-shell-symbol-resolve".into())
        .spawn(move || {
            let already_hooked = slot
                .lock()
                .as_ref()
                .map(|m| m.is_hooked())
                .unwrap_or(false);
            if already_hooked {
                in_flight.store(false, Ordering::Release);
                return;
            }
            let sym: TwinuiSymbols = match resolve_twinui_symbols() {
                Ok(s) => s,
                Err(err) => {
                    log::warn!("Не удалось получить символы twinui.pcshell.dll: {err}");
                    in_flight.store(false, Ordering::Release);
                    return;
                }
            };
            if HOOK_CTX
                .get()
                .map(|c| c.shutting_down.load(Ordering::Relaxed))
                .unwrap_or(true)
            {
                in_flight.store(false, Ordering::Release);
                return;
            }
            *pending_symbols.lock() = Some(sym);
            in_flight.store(false, Ordering::Release);
            unsafe {
                let _ = PostMessageW(
                    HWND(target_hwnd as *mut _),
                    WM_EXPLORER_MOD_INSTALL,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        });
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
