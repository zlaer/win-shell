//! Нативная DLL-модуль для загрузки только внутрь `explorer.exe` (как в StartAllBack / ExplorerPatcher).
//! Перехватывает `XamlLauncher::ShowStartView` и `XamlLauncherState::ShowStartView` в `twinui.pcshell.dll`
//! по точным RVA, сверенным с RSDS-ключом PDB. При выключении, игре или закрытии win-shell
//! прозрачно возвращает управление нативному меню Пуск.

use minhook::MinHook;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, HMODULE, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::System::LibraryLoader::{
    DisableThreadLibraryCalls, FreeLibraryAndExitThread, GetModuleFileNameW, GetModuleHandleW,
};
use windows::Win32::System::Memory::{
    MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_ALL_ACCESS,
    MEMORY_MAPPED_VIEW_ADDRESS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CallNextHookEx, IsWindow, PostMessageW, HHOOK, WM_APP,
};

const SHARED_MEM_NAME: &str = "Local\\WinShellExplorerHook_v1\0";
const SHARED_MAGIC: u32 = 0x5753_4548; // "WSEH"
const SHARED_VERSION: u32 = 1;
const WM_EXPLORER_START_TOGGLE: u32 = WM_APP + 15;

// hook_status values
const STATUS_IDLE: u32 = 0;
const STATUS_HOOKED: u32 = 1;
const STATUS_RSDS_MISMATCH: u32 = 2;
const STATUS_ERROR: u32 = 3;

// Битовые флаги поля `enabled` в ExplorerSharedConfig.
const ENABLE_WIN_KEY: u32 = 1 << 0;
const ENABLE_START_BTN: u32 = 1 << 1;
// Значение IMMERSIVELAUNCHERSHOWMETHOD для клика по кнопке Пуск на панели задач (Windows 11).
const SHOW_METHOD_START_BUTTON: i32 = 11;

#[repr(C)]
pub struct ExplorerSharedConfig {
    pub magic: u32,
    pub version: u32,
    pub enabled: AtomicU32,
    pub game_blocked: AtomicU32,
    pub unload_requested: AtomicU32,
    pub can_free: AtomicU32,
    pub win_shell_pid: u32,
    pub _pad: u32,
    pub target_hwnd: AtomicU64,
    pub rva_show_start: u32,
    pub rva_state_show_start: u32,
    pub rsds_key: [u8; 64],
    pub hook_status: AtomicU32,
    pub last_error: AtomicU32,
    pub hit_count: AtomicU64,
}

type ShowStartViewFn = unsafe extern "system" fn(*mut c_void, i32, i32) -> i32;

static DLL_HMODULE: AtomicUsize = AtomicUsize::new(0);
static DLL_REF_HELD: AtomicBool = AtomicBool::new(false);
static INIT_STARTED: AtomicBool = AtomicBool::new(false);
static SHARED_PTR: AtomicPtr<ExplorerSharedConfig> = AtomicPtr::new(std::ptr::null_mut());
static ORIG_XAML_SHOW_START: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

#[inline]
unsafe fn should_intercept(cfg: &ExplorerSharedConfig, method: i32) -> Option<HWND> {
    let flags = cfg.enabled.load(Ordering::Relaxed);
    if flags == 0 || cfg.game_blocked.load(Ordering::Relaxed) != 0 {
        return None;
    }
    let need = if method == SHOW_METHOD_START_BUTTON {
        ENABLE_START_BTN
    } else {
        ENABLE_WIN_KEY
    };
    if (flags & need) == 0 {
        return None;
    }
    let hwnd_raw = cfg.target_hwnd.load(Ordering::Relaxed) as usize;
    if hwnd_raw == 0 {
        return None;
    }
    let hwnd = HWND(hwnd_raw as *mut _);
    if !IsWindow(hwnd).as_bool() {
        return None;
    }
    Some(hwnd)
}

unsafe fn handle_start_intercept(cfg: &ExplorerSharedConfig, hwnd: HWND, method: i32, flags: i32) {
    cfg.hit_count.fetch_add(1, Ordering::Relaxed);
    if cfg.win_shell_pid != 0 {
        let _ = AllowSetForegroundWindow(cfg.win_shell_pid);
    }
    let _ = PostMessageW(
        hwnd,
        WM_EXPLORER_START_TOGGLE,
        WPARAM(method as usize),
        LPARAM(flags as isize),
    );
}

unsafe extern "system" fn detour_xaml_show_start_view(
    this: *mut c_void,
    method: i32,
    flags: i32,
) -> i32 {
    let ptr = SHARED_PTR.load(Ordering::Acquire);
    if !ptr.is_null() {
        let cfg = &*ptr;
        if let Some(hwnd) = should_intercept(cfg, method) {
            handle_start_intercept(cfg, hwnd, method, flags);
            return 0; // S_OK
        }
    }
    let orig = ORIG_XAML_SHOW_START.load(Ordering::Acquire);
    if !orig.is_null() {
        let f: ShowStartViewFn = std::mem::transmute(orig);
        return f(this, method, flags);
    }
    0
}

unsafe fn is_explorer_process() -> bool {
    let mut buf = [0u16; 512];
    let len = GetModuleFileNameW(None, &mut buf) as usize;
    if len == 0 || len >= buf.len() {
        return false;
    }
    let path = String::from_utf16_lossy(&buf[..len]);
    path.rsplit('\\')
        .next()
        .map(|name| name.eq_ignore_ascii_case("explorer.exe"))
        .unwrap_or(false)
}

/// Читает RSDS GUID+age ключ из загруженного в память PE-модуля (`twinui.pcshell.dll`).
unsafe fn read_loaded_pe_rsds_key(base: *const u8) -> Option<String> {
    if base.is_null() {
        return None;
    }
    let dos_sig = *(base as *const u16);
    if dos_sig != 0x5A4D {
        return None; // "MZ"
    }
    let e_lfanew = *(base.add(0x3C) as *const i32);
    if e_lfanew <= 0 || e_lfanew > 0x10000 {
        return None;
    }
    let nt = base.add(e_lfanew as usize);
    if *(nt as *const u32) != 0x0000_4550 {
        return None; // "PE\0\0"
    }
    let opt = nt.add(24);
    let magic = *(opt as *const u16);
    if magic != 0x020B {
        return None; // PE32+
    }
    let size_of_image = *(opt.add(56) as *const u32) as usize;
    // DataDirectory[6] = IMAGE_DIRECTORY_ENTRY_DEBUG (offset 112 + 6*8 = 160)
    let dbg_rva = *(opt.add(160) as *const u32) as usize;
    let dbg_size = *(opt.add(164) as *const u32) as usize;
    if dbg_rva == 0 || dbg_size < 28 || dbg_rva.saturating_add(dbg_size) > size_of_image {
        return None;
    }

    let count = dbg_size / 28;
    for i in 0..count {
        let entry = base.add(dbg_rva + i * 28);
        let dir_type = *(entry.add(12) as *const u32);
        if dir_type == 2 {
            // IMAGE_DEBUG_TYPE_CODEVIEW
            let data_rva = *(entry.add(20) as *const u32) as usize;
            let data_size = *(entry.add(16) as *const u32) as usize;
            if data_rva == 0 || data_size < 24 || data_rva.saturating_add(data_size) > size_of_image
            {
                continue;
            }
            let cv = base.add(data_rva);
            let sig = std::slice::from_raw_parts(cv, 4);
            if sig != b"RSDS" {
                continue;
            }
            let g = std::slice::from_raw_parts(cv.add(4), 16);
            let age = *(cv.add(20) as *const u32);
            // Формат Microsoft GUID: Data1 LE u32, Data2 LE u16, Data3 LE u16, Data4[8] raw bytes
            let d1 = u32::from_le_bytes([g[0], g[1], g[2], g[3]]);
            let d2 = u16::from_le_bytes([g[4], g[5]]);
            let d3 = u16::from_le_bytes([g[6], g[7]]);
            return Some(format!(
                "{d1:08X}{d2:04X}{d3:04X}{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}{age:X}",
                g[8], g[9], g[10], g[11], g[12], g[13], g[14], g[15]
            ));
        }
    }
    None
}

fn cstr_bytes_to_str(bytes: &[u8]) -> &str {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    std::str::from_utf8(&bytes[..end]).unwrap_or("")
}

extern "system" {
    fn GetModuleHandleExW(flags: u32, addr: *const u16, ph: *mut HMODULE) -> i32;
}

const GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS: u32 = 0x0000_0004;

unsafe fn init_worker() {
    let name: Vec<u16> = SHARED_MEM_NAME.encode_utf16().collect();
    let map_handle = match OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, PCWSTR(name.as_ptr())) {
        Ok(h) if !h.is_invalid() => h,
        _ => return,
    };

    let view: MEMORY_MAPPED_VIEW_ADDRESS = MapViewOfFile(
        map_handle,
        FILE_MAP_ALL_ACCESS,
        0,
        0,
        std::mem::size_of::<ExplorerSharedConfig>(),
    );
    if view.Value.is_null() {
        let _ = CloseHandle(map_handle);
        return;
    }

    let cfg_ptr = view.Value as *mut ExplorerSharedConfig;
    let cfg = &*cfg_ptr;
    if cfg.magic != SHARED_MAGIC || cfg.version != SHARED_VERSION {
        let _ = UnmapViewOfFile(view);
        let _ = CloseHandle(map_handle);
        return;
    }

    SHARED_PTR.store(cfg_ptr, Ordering::Release);

    // Ждём загрузки twinui.pcshell.dll в explorer.exe (на холодном старте может занять пару секунд).
    let dll_name: Vec<u16> = "twinui.pcshell.dll\0".encode_utf16().collect();
    let mut base_ptr: *mut u8 = std::ptr::null_mut();
    for _ in 0..40 {
        if let Ok(h) = GetModuleHandleW(PCWSTR(dll_name.as_ptr())) {
            if !h.0.is_null() {
                base_ptr = h.0 as *mut u8;
                break;
            }
        }
        if cfg.unload_requested.load(Ordering::Relaxed) != 0 {
            break;
        }
        thread::sleep(Duration::from_millis(250));
    }

    if base_ptr.is_null() {
        cfg.hook_status.store(STATUS_ERROR, Ordering::Release);
        cfg.last_error.store(1, Ordering::Release);
        cleanup_and_maybe_free(view, map_handle, false);
        return;
    }

    // Жёсткая проверка RSDS GUID+age: при несовпадении версии DLL не трогаем ни байта!
    let expected_key = cstr_bytes_to_str(&cfg.rsds_key);
    let actual_key = match read_loaded_pe_rsds_key(base_ptr) {
        Some(k) => k,
        None => {
            cfg.hook_status.store(STATUS_RSDS_MISMATCH, Ordering::Release);
            cfg.last_error.store(2, Ordering::Release);
            cleanup_and_maybe_free(view, map_handle, false);
            return;
        }
    };
    if expected_key.is_empty() || !actual_key.eq_ignore_ascii_case(expected_key) {
        cfg.hook_status.store(STATUS_RSDS_MISMATCH, Ordering::Release);
        cfg.last_error.store(3, Ordering::Release);
        cleanup_and_maybe_free(view, map_handle, false);
        return;
    }

    if cfg.rva_show_start == 0 {
        cfg.hook_status.store(STATUS_ERROR, Ordering::Release);
        cfg.last_error.store(4, Ordering::Release);
        cleanup_and_maybe_free(view, map_handle, false);
        return;
    }

    let target_xaml = base_ptr.add(cfg.rva_show_start as usize) as *mut c_void;
    let mut hooks_installed = false;
    if let Ok(orig) = MinHook::create_hook(target_xaml, detour_xaml_show_start_view as *mut c_void)
    {
        if !orig.is_null() {
            ORIG_XAML_SHOW_START.store(orig, Ordering::Release);
            if MinHook::enable_hook(target_xaml).is_ok() {
                hooks_installed = true;
            }
        }
    }

    if !hooks_installed {
        cfg.hook_status.store(STATUS_ERROR, Ordering::Release);
        cfg.last_error.store(5, Ordering::Release);
        cleanup_and_maybe_free(view, map_handle, false);
        return;
    }

    cfg.hook_status.store(STATUS_HOOKED, Ordering::Release);

    // Ждём команды выгрузки или завершения win-shell.exe.
    loop {
        if cfg.unload_requested.load(Ordering::Relaxed) != 0 {
            break;
        }
        let target = cfg.target_hwnd.load(Ordering::Relaxed) as usize;
        if target == 0 || !IsWindow(HWND(target as *mut _)).as_bool() {
            break;
        }
        thread::sleep(Duration::from_millis(80));
    }

    // Сначала снимаем хуки и ждём завершения возможных вызовов, затем освобождаем трамплины MinHook.
    let _ = MinHook::disable_all_hooks();
    SHARED_PTR.store(std::ptr::null_mut(), Ordering::Release);
    thread::sleep(Duration::from_millis(120));
    MinHook::uninitialize();
    cleanup_and_maybe_free(view, map_handle, true);
}

unsafe fn cleanup_and_maybe_free(
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    map_handle: windows::Win32::Foundation::HANDLE,
    had_hooks: bool,
) {
    let cfg = &*(view.Value as *mut ExplorerSharedConfig);
    cfg.hook_status.store(STATUS_IDLE, Ordering::Release);

    // Ждём подтверждения UnhookWindowsHookEx со стороны win-shell.exe (до 1с),
    // прежде чем выгружать саму DLL из адресного пространства explorer.exe.
    let mut allow_free = false;
    for _ in 0..25 {
        if cfg.can_free.load(Ordering::Acquire) != 0 {
            allow_free = true;
            break;
        }
        thread::sleep(Duration::from_millis(40));
    }

    let _ = had_hooks;
    let _ = UnmapViewOfFile(view);
    let _ = CloseHandle(map_handle);

    let ref_held = DLL_REF_HELD.swap(false, Ordering::AcqRel);
    if allow_free || ref_held {
        thread::sleep(Duration::from_millis(80));
        let hmod = DLL_HMODULE.load(Ordering::Relaxed);
        if hmod != 0 {
            FreeLibraryAndExitThread(HMODULE(hmod as *mut _), 0);
        }
    }
}

#[no_mangle]
pub unsafe extern "system" fn get_msg_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if !INIT_STARTED.swap(true, Ordering::AcqRel) && is_explorer_process() {
        // Удерживаем +1 refcount на DLL на всё время жизни рабочего потока ws-explorer-init,
        // чтобы Windows не выгрузил код из-под потока даже при аварийном закрытии win-shell.exe.
        let mut self_mod = HMODULE::default();
        if GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
            get_msg_proc as *const u16,
            &mut self_mod,
        ) != 0
            && !self_mod.0.is_null()
        {
            DLL_HMODULE.store(self_mod.0 as usize, Ordering::Relaxed);
            DLL_REF_HELD.store(true, Ordering::Release);
        }
        if thread::Builder::new()
            .name("ws-explorer-init".into())
            .spawn(|| init_worker())
            .is_err()
            && DLL_REF_HELD.swap(false, Ordering::AcqRel)
        {
            let hmod = DLL_HMODULE.load(Ordering::Relaxed);
            if hmod != 0 {
                let _ = windows::Win32::Foundation::FreeLibrary(HMODULE(hmod as *mut _));
            }
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

#[no_mangle]
pub unsafe extern "system" fn DllMain(
    hinst: HMODULE,
    reason: u32,
    _reserved: *mut c_void,
) -> i32 {
    if reason == 1 {
        // DLL_PROCESS_ATTACH — только сохраняем HMODULE и отключаем DLL_THREAD_ATTACH.
        DLL_HMODULE.store(hinst.0 as usize, Ordering::Relaxed);
        let _ = DisableThreadLibraryCalls(hinst);
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "system" fn test_detour_state(
        _this: *mut c_void,
        _method: i32,
        _flags: i32,
    ) -> i32 {
        0
    }

    #[test]
    fn shared_config_abi_size() {
        assert_eq!(std::mem::size_of::<ExplorerSharedConfig>(), 128);
    }

    #[test]
    fn minhook_twinui_in_self_process() {
        unsafe {
            let name: Vec<u16> = "twinui.pcshell.dll\0".encode_utf16().collect();
            let h = windows::Win32::System::LibraryLoader::LoadLibraryW(PCWSTR(name.as_ptr()))
                .expect("load twinui.pcshell.dll");
            let base = h.0 as *mut u8;
            let key = read_loaded_pe_rsds_key(base).expect("rsds");
            assert_eq!(key, "21EBF8C7535EEFCFFBA43869628C0C281");
            let t1 = base.add(0xF6EC0) as *mut c_void;
            let orig1 = MinHook::create_hook(t1, detour_xaml_show_start_view as *mut c_void)
                .expect("create_hook xaml");
            assert!(!orig1.is_null());
            MinHook::enable_hook(t1).expect("enable_hook xaml");
            let t2 = base.add(0x26CD00) as *mut c_void;
            let orig2 = MinHook::create_hook(t2, test_detour_state as *mut c_void)
                .expect("create_hook state");
            assert!(!orig2.is_null());
            MinHook::enable_hook(t2).expect("enable_hook state");
            MinHook::disable_all_hooks().expect("disable_all_hooks");
            MinHook::uninitialize();
        }
    }
}
