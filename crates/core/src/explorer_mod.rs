//! Управление нативным модулем `win_shell_explorer.dll` внутри `explorer.exe`.
//! Разрешает точные RVA функций `XamlLauncher::ShowStartView` и
//! `XamlLauncherState::ShowStartView` в `twinui.pcshell.dll` по PDB с Microsoft Symbol Server
//! (кэширует результат в `%LocalAppData%\win-shell\symbols\`) и передаёт их через Shared Memory.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::thread;
use std::time::Duration;
use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, FreeLibrary, HANDLE, HMODULE, HWND, INVALID_HANDLE_VALUE, LPARAM, WPARAM,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_ALL_ACCESS,
    MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowThreadProcessId, PostMessageW, SetWindowsHookExW, UnhookWindowsHookEx,
    HHOOK, HOOKPROC, WH_GETMESSAGE, WM_NULL,
};

const SHARED_MEM_NAME: &str = "Local\\WinShellExplorerHook_v1\0";
const SHARED_MAGIC: u32 = 0x5753_4548; // "WSEH"
const SHARED_VERSION: u32 = 1;

pub const STATUS_IDLE: u32 = 0;
pub const STATUS_HOOKED: u32 = 1;
pub const STATUS_RSDS_MISMATCH: u32 = 2;
pub const STATUS_ERROR: u32 = 3;

const ENABLE_WIN_KEY: u32 = 1 << 0;
const ENABLE_START_BTN: u32 = 1 << 1;

fn pack_enable_flags(intercept_win: bool, intercept_start_btn: bool) -> u32 {
    (if intercept_win { ENABLE_WIN_KEY } else { 0 })
        | (if intercept_start_btn { ENABLE_START_BTN } else { 0 })
}

const SYM_XAML_SHOW_START: &str =
    "?ShowStartView@XamlLauncher@@UEAAJW4IMMERSIVELAUNCHERSHOWMETHOD@@W4IMMERSIVELAUNCHERSHOWFLAGS@@@Z";
const SYM_STATE_SHOW_START: &str =
    "?ShowStartView@XamlLauncherState@@UEAAJW4IMMERSIVELAUNCHERSHOWMETHOD@@W4IMMERSIVELAUNCHERSHOWFLAGS@@@Z";

#[repr(C)]
struct ExplorerSharedConfig {
    magic: u32,
    version: u32,
    enabled: AtomicU32,
    game_blocked: AtomicU32,
    unload_requested: AtomicU32,
    can_free: AtomicU32,
    win_shell_pid: u32,
    _pad: u32,
    target_hwnd: AtomicU64,
    rva_show_start: u32,
    rva_state_show_start: u32,
    rsds_key: [u8; 64],
    hook_status: AtomicU32,
    last_error: AtomicU32,
    hit_count: AtomicU64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TwinuiSymbols {
    pub rsds_key: String,
    pub rva_show_start: u32,
    pub rva_state_show_start: u32,
}

#[derive(Debug, Clone)]
struct RsdsInfo {
    pdb_name: String,
    key: String,
}

fn parse_pe_rsds(bytes: &[u8]) -> Result<RsdsInfo> {
    if bytes.len() < 0x40 || &bytes[0..2] != b"MZ" {
        anyhow::bail!("Неверный MZ-заголовок PE");
    }
    let e_lfanew = i32::from_le_bytes(bytes[0x3C..0x40].try_into()?) as usize;
    if e_lfanew + 24 + 240 > bytes.len() || &bytes[e_lfanew..e_lfanew + 4] != b"PE\0\0" {
        anyhow::bail!("Неверный PE-заголовок");
    }
    let num_sections = u16::from_le_bytes(bytes[e_lfanew + 6..e_lfanew + 8].try_into()?) as usize;
    let opt_size = u16::from_le_bytes(bytes[e_lfanew + 20..e_lfanew + 22].try_into()?) as usize;
    let opt_off = e_lfanew + 24;
    let magic = u16::from_le_bytes(bytes[opt_off..opt_off + 2].try_into()?);
    if magic != 0x020B {
        anyhow::bail!("Поддерживается только PE32+ (x64)");
    }
    let dbg_rva = u32::from_le_bytes(bytes[opt_off + 160..opt_off + 164].try_into()?) as usize;
    let dbg_size = u32::from_le_bytes(bytes[opt_off + 164..opt_off + 168].try_into()?) as usize;
    let sec_off = opt_off + opt_size;

    let rva_to_off = |rva: usize| -> Option<usize> {
        for i in 0..num_sections {
            let s = sec_off + i * 40;
            if s + 40 > bytes.len() {
                break;
            }
            let vsize = u32::from_le_bytes(bytes[s + 8..s + 12].try_into().ok()?) as usize;
            let vaddr = u32::from_le_bytes(bytes[s + 12..s + 16].try_into().ok()?) as usize;
            let rsize = u32::from_le_bytes(bytes[s + 16..s + 20].try_into().ok()?) as usize;
            let rptr = u32::from_le_bytes(bytes[s + 20..s + 24].try_into().ok()?) as usize;
            let span = vsize.max(rsize);
            if rva >= vaddr && rva < vaddr + span {
                return Some(rptr + (rva - vaddr));
            }
        }
        None
    };

    let dbg_off = rva_to_off(dbg_rva).context("Debug directory вне секций")?;
    let count = dbg_size / 28;
    for i in 0..count {
        let p = dbg_off + i * 28;
        if p + 28 > bytes.len() {
            break;
        }
        let dir_type = u32::from_le_bytes(bytes[p + 12..p + 16].try_into()?);
        if dir_type == 2 {
            let raw_ptr = u32::from_le_bytes(bytes[p + 24..p + 28].try_into()?) as usize;
            if raw_ptr + 24 >= bytes.len() || &bytes[raw_ptr..raw_ptr + 4] != b"RSDS" {
                continue;
            }
            let g = &bytes[raw_ptr + 4..raw_ptr + 20];
            let age = u32::from_le_bytes(bytes[raw_ptr + 20..raw_ptr + 24].try_into()?);
            let d1 = u32::from_le_bytes([g[0], g[1], g[2], g[3]]);
            let d2 = u16::from_le_bytes([g[4], g[5]]);
            let d3 = u16::from_le_bytes([g[6], g[7]]);
            let key = format!(
                "{d1:08X}{d2:04X}{d3:04X}{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}{age:X}",
                g[8], g[9], g[10], g[11], g[12], g[13], g[14], g[15]
            );
            let name_start = raw_ptr + 24;
            let name_end = bytes[name_start..]
                .iter()
                .position(|&b| b == 0)
                .map(|o| name_start + o)
                .unwrap_or(bytes.len());
            let pdb_name = String::from_utf8_lossy(&bytes[name_start..name_end]).into_owned();
            return Ok(RsdsInfo { pdb_name, key });
        }
    }
    anyhow::bail!("В PE не найден RSDS CodeView")
}

// Минимальные прямые привязки к System32\dbghelp.dll для чтения локального PDB.
#[repr(C)]
struct SymbolInfoW {
    size_of_struct: u32,
    type_index: u32,
    reserved: [u64; 2],
    index: u32,
    size: u32,
    mod_base: u64,
    flags: u32,
    value: u64,
    address: u64,
    register: u32,
    scope: u32,
    tag: u32,
    name_len: u32,
    max_name_len: u32,
    name: [u16; 256],
}

#[link(name = "dbghelp")]
extern "system" {
    fn SymSetOptions(sym_options: u32) -> u32;
    fn SymInitializeW(h_process: HANDLE, user_search_path: *const u16, f_invade: i32) -> i32;
    fn SymLoadModuleExW(
        h_process: HANDLE,
        h_file: HANDLE,
        image_name: *const u16,
        module_name: *const u16,
        base_of_dll: u64,
        dll_size: u32,
        data: *const c_void,
        flags: u32,
    ) -> u64;
    fn SymFromNameW(
        h_process: HANDLE,
        name: *const u16,
        symbol: *mut SymbolInfoW,
    ) -> i32;
    fn SymCleanup(h_process: HANDLE) -> i32;
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn resolve_symbols_from_pdb_dir(dll_path: &Path, pdb_dir: &Path) -> Result<(u32, u32)> {
    unsafe {
        let proc = GetCurrentProcess();
        SymSetOptions(0); // сохраняем декорированные C++ имена
        let search_w = to_wide(&pdb_dir.to_string_lossy());
        if SymInitializeW(proc, search_w.as_ptr(), 0) == 0 {
            anyhow::bail!("SymInitializeW failed");
        }
        let dll_w = to_wide(&dll_path.to_string_lossy());
        let base = SymLoadModuleExW(
            proc,
            HANDLE::default(),
            dll_w.as_ptr(),
            std::ptr::null(),
            0x1000_0000,
            0,
            std::ptr::null(),
            0,
        );
        if base == 0 {
            SymCleanup(proc);
            anyhow::bail!("SymLoadModuleExW failed");
        }

        let lookup = |sym_name: &str| -> Option<u32> {
            let mut info = SymbolInfoW {
                size_of_struct: 88,
                type_index: 0,
                reserved: [0; 2],
                index: 0,
                size: 0,
                mod_base: 0,
                flags: 0,
                value: 0,
                address: 0,
                register: 0,
                scope: 0,
                tag: 0,
                name_len: 0,
                max_name_len: 256,
                name: [0; 256],
            };
            let w = to_wide(sym_name);
            if SymFromNameW(proc, w.as_ptr(), &mut info) != 0 && info.address >= info.mod_base {
                Some((info.address - info.mod_base) as u32)
            } else {
                None
            }
        };

        let xaml_rva = lookup(SYM_XAML_SHOW_START);
        let state_rva = lookup(SYM_STATE_SHOW_START);
        SymCleanup(proc);

        let rva_show_start =
            xaml_rva.context("Не найден символ XamlLauncher::ShowStartView в PDB")?;
        Ok((rva_show_start, state_rva.unwrap_or(0)))
    }
}

fn symbol_url(rsds: &RsdsInfo) -> String {
    format!(
        "https://msdl.microsoft.com/download/symbols/{}/{}/{}",
        rsds.pdb_name, rsds.key, rsds.pdb_name
    )
}

pub fn resolve_twinui_symbols() -> Result<TwinuiSymbols> {
    let sys_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let dll_path = sys_root.join("System32").join("twinui.pcshell.dll");
    let bytes = std::fs::read(&dll_path)
        .with_context(|| format!("Не удалось прочитать {}", dll_path.display()))?;
    let rsds = parse_pe_rsds(&bytes)?;

    let local_root = dirs::data_local_dir()
        .context("Не удалось определить %LocalAppData%")?
        .join(crate::APP_NAME)
        .join("symbols");
    std::fs::create_dir_all(&local_root)?;

    let cache_file = local_root.join(format!("twinui.pcshell.{}.json", rsds.key));
    if cache_file.exists() {
        if let Ok(raw) = std::fs::read_to_string(&cache_file) {
            if let Ok(sym) = serde_json::from_str::<TwinuiSymbols>(&raw) {
                if sym.rsds_key.eq_ignore_ascii_case(&rsds.key) && sym.rva_show_start != 0 {
                    return Ok(sym);
                }
            }
        }
    }

    // Загрузка выполняется на рабочем потоке без запуска консольного процесса.
    let pdb_dir = local_root.join("tmp_pdb");
    std::fs::create_dir_all(&pdb_dir)?;
    let pdb_file = pdb_dir.join(&rsds.pdb_name);
    let url = symbol_url(&rsds);
    log::info!("Загружаем символы twinui.pcshell.dll ({})...", rsds.key);
    let res = download_symbols(&url, &pdb_file)
        .context("Ошибка загрузки PDB с Microsoft Symbol Server")
        .and_then(|_| resolve_symbols_from_pdb_dir(&dll_path, &pdb_dir));
    let _ = std::fs::remove_dir_all(&pdb_dir);
    let (rva_show_start, rva_state_show_start) = res?;

    let sym = TwinuiSymbols {
        rsds_key: rsds.key,
        rva_show_start,
        rva_state_show_start,
    };
    let _ = std::fs::write(&cache_file, serde_json::to_string_pretty(&sym)?);
    log::info!(
        "Символы twinui.pcshell.dll кэшированы: ShowStartView=0x{:X}, State=0x{:X}",
        sym.rva_show_start,
        sym.rva_state_show_start
    );
    Ok(sym)
}

fn download_symbols(url: &str, path: &std::path::Path) -> Result<()> {
    let mut response = reqwest::blocking::Client::builder()
        .https_only(true)
        .timeout(Duration::from_secs(45))
        .build()?
        .get(url)
        .send()?
        .error_for_status()?;
    let mut file = std::fs::File::create(path)?;
    response.copy_to(&mut file)?;
    Ok(())
}

fn locate_source_dll() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let candidate = dir.join("win_shell_explorer.dll");
    candidate.exists().then_some(candidate)
}

/// Копирует DLL во временную runtime-папку с PID в имени, чтобы исходный файл в target\release
/// не блокировался процессом explorer.exe при пересборках.
fn stage_runtime_dll(src: &Path) -> Result<PathBuf> {
    let runtime_dir = dirs::data_local_dir()
        .context("Не удалось определить %LocalAppData%")?
        .join(crate::APP_NAME)
        .join("runtime");
    std::fs::create_dir_all(&runtime_dir)?;

    // Подчищаем старые незанятые копии.
    if let Ok(entries) = std::fs::read_dir(&runtime_dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) == Some("dll") {
                let _ = std::fs::remove_file(&p);
            }
        }
    }

    let dst = runtime_dir.join(format!("win_shell_explorer_{}.dll", std::process::id()));
    std::fs::copy(src, &dst)
        .with_context(|| format!("Не удалось скопировать DLL в {}", dst.display()))?;
    Ok(dst)
}

pub struct ExplorerModManager {
    map_handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    hhook: Option<HHOOK>,
    local_mod: Option<HMODULE>,
    tray_hwnd: HWND,
    explorer_pid: u32,
    stopped: bool,
}

unsafe impl Send for ExplorerModManager {}
unsafe impl Sync for ExplorerModManager {}

impl ExplorerModManager {
    pub fn install(
        target_hwnd: usize,
        symbols: &TwinuiSymbols,
        intercept_win: bool,
        intercept_start_btn: bool,
    ) -> Result<Self> {
        let src_dll = locate_source_dll()
            .context("Не найден win_shell_explorer.dll рядом с win-shell.exe")?;
        let runtime_dll = stage_runtime_dll(&src_dll)?;

        unsafe {
            let tray_class = to_wide("Shell_TrayWnd");
            let tray_hwnd = FindWindowW(PCWSTR(tray_class.as_ptr()), None)
                .context("Не найдено окно Shell_TrayWnd (explorer.exe)")?;
            if tray_hwnd.0.is_null() {
                anyhow::bail!("Shell_TrayWnd == NULL");
            }
            let mut explorer_pid = 0u32;
            let tray_tid = GetWindowThreadProcessId(tray_hwnd, Some(&mut explorer_pid));
            if tray_tid == 0 || explorer_pid == 0 {
                anyhow::bail!("Не удалось получить поток/PID Shell_TrayWnd");
            }

            let name_w = to_wide(SHARED_MEM_NAME.trim_end_matches('\0'));
            let map_handle = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                std::mem::size_of::<ExplorerSharedConfig>() as u32,
                PCWSTR(name_w.as_ptr()),
            )
            .context("CreateFileMappingW failed")?;

            let view = MapViewOfFile(
                map_handle,
                FILE_MAP_ALL_ACCESS,
                0,
                0,
                std::mem::size_of::<ExplorerSharedConfig>(),
            );
            if view.Value.is_null() {
                let _ = CloseHandle(map_handle);
                anyhow::bail!("MapViewOfFile failed");
            }

            let cfg = &mut *(view.Value as *mut ExplorerSharedConfig);
            *cfg = ExplorerSharedConfig {
                magic: SHARED_MAGIC,
                version: SHARED_VERSION,
                enabled: AtomicU32::new(pack_enable_flags(intercept_win, intercept_start_btn)),
                game_blocked: AtomicU32::new(0),
                unload_requested: AtomicU32::new(0),
                can_free: AtomicU32::new(0),
                win_shell_pid: std::process::id(),
                _pad: 0,
                target_hwnd: AtomicU64::new(target_hwnd as u64),
                rva_show_start: symbols.rva_show_start,
                rva_state_show_start: symbols.rva_state_show_start,
                rsds_key: [0; 64],
                hook_status: AtomicU32::new(STATUS_IDLE),
                last_error: AtomicU32::new(0),
                hit_count: AtomicU64::new(0),
            };
            let kb = symbols.rsds_key.as_bytes();
            let copy_len = kb.len().min(cfg.rsds_key.len() - 1);
            cfg.rsds_key[..copy_len].copy_from_slice(&kb[..copy_len]);

            let dll_w = to_wide(&runtime_dll.to_string_lossy());
            let local_mod = LoadLibraryW(PCWSTR(dll_w.as_ptr()))
                .context("LoadLibraryW win_shell_explorer.dll failed")?;
            let proc_addr = GetProcAddress(local_mod, PCSTR(b"get_msg_proc\0".as_ptr()));
            let Some(raw_fn) = proc_addr else {
                let _ = FreeLibrary(local_mod);
                let _ = UnmapViewOfFile(view);
                let _ = CloseHandle(map_handle);
                anyhow::bail!("В win_shell_explorer.dll не найден экспорт get_msg_proc");
            };
            let hook_proc: HOOKPROC = Some(std::mem::transmute(raw_fn));
            let hhook = SetWindowsHookExW(WH_GETMESSAGE, hook_proc, local_mod, tray_tid)
                .context("SetWindowsHookExW(WH_GETMESSAGE) на Shell_TrayWnd failed")?;

            // Будим очередь сообщений explorer.exe, чтобы DLL загрузилась мгновенно.
            let _ = PostMessageW(tray_hwnd, WM_NULL, WPARAM(0), LPARAM(0));

            let mut mgr = Self {
                map_handle,
                view,
                hhook: Some(hhook),
                local_mod: Some(local_mod),
                tray_hwnd,
                explorer_pid,
                stopped: false,
            };

            // Ждём подтверждения установки MinHook внутри explorer.exe (до 3с).
            let mut st = STATUS_IDLE;
            for _ in 0..60 {
                st = mgr.status();
                if st == STATUS_HOOKED || st == STATUS_RSDS_MISMATCH || st == STATUS_ERROR {
                    break;
                }
                let _ = PostMessageW(tray_hwnd, WM_NULL, WPARAM(0), LPARAM(0));
                thread::sleep(Duration::from_millis(50));
            }

            if st != STATUS_HOOKED {
                let err = mgr.last_error();
                mgr.stop();
                anyhow::bail!("Модуль explorer.exe не активировался (status={st}, err={err})");
            }

            log::info!("Explorer-модуль активен (twinui.pcshell.dll ShowStartView перехвачен)");
            Ok(mgr)
        }
    }

    pub fn status(&self) -> u32 {
        unsafe {
            (*(self.view.Value as *const ExplorerSharedConfig))
                .hook_status
                .load(Ordering::Acquire)
        }
    }

    pub fn last_error(&self) -> u32 {
        unsafe {
            (*(self.view.Value as *const ExplorerSharedConfig))
                .last_error
                .load(Ordering::Acquire)
        }
    }

    pub fn hit_count(&self) -> u64 {
        unsafe {
            (*(self.view.Value as *const ExplorerSharedConfig))
                .hit_count
                .load(Ordering::Relaxed)
        }
    }

    pub fn is_hooked(&self) -> bool {
        if self.status() != STATUS_HOOKED {
            return false;
        }
        unsafe {
            let tray_class = to_wide("Shell_TrayWnd");
            if let Ok(hwnd) = FindWindowW(PCWSTR(tray_class.as_ptr()), None) {
                if !hwnd.0.is_null() {
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(hwnd, Some(&mut pid));
                    return pid == self.explorer_pid;
                }
            }
        }
        false
    }

    pub fn explorer_pid(&self) -> u32 {
        self.explorer_pid
    }

    pub fn set_flags(&self, intercept_win: bool, intercept_start_btn: bool) {
        unsafe {
            (*(self.view.Value as *const ExplorerSharedConfig))
                .enabled
                .store(
                    pack_enable_flags(intercept_win, intercept_start_btn),
                    Ordering::Relaxed,
                );
        }
    }

    pub fn set_game_blocked(&self, blocked: bool) {
        unsafe {
            (*(self.view.Value as *const ExplorerSharedConfig))
                .game_blocked
                .store(u32::from(blocked), Ordering::Relaxed);
        }
    }

    pub fn stop(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        unsafe {
            if !self.view.Value.is_null() {
                let cfg = &*(self.view.Value as *const ExplorerSharedConfig);
                cfg.enabled.store(0, Ordering::Release);
                cfg.unload_requested.store(1, Ordering::Release);
            }
            let _ = PostMessageW(self.tray_hwnd, WM_NULL, WPARAM(0), LPARAM(0));
            if let Some(h) = self.hhook.take() {
                let _ = UnhookWindowsHookEx(h);
            }
            if !self.view.Value.is_null() {
                let cfg = &*(self.view.Value as *const ExplorerSharedConfig);
                cfg.can_free.store(1, Ordering::Release);
                for _ in 0..10 {
                    if cfg.hook_status.load(Ordering::Acquire) == STATUS_IDLE {
                        break;
                    }
                    thread::sleep(Duration::from_millis(40));
                }
                let _ = UnmapViewOfFile(self.view);
                self.view = MEMORY_MAPPED_VIEW_ADDRESS::default();
            }
            if let Some(m) = self.local_mod.take() {
                let _ = FreeLibrary(m);
            }
            if !self.map_handle.0.is_null() {
                let _ = CloseHandle(self.map_handle);
                self.map_handle = HANDLE::default();
            }
        }
    }
}

impl Drop for ExplorerModManager {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Downloads matching Windows symbols into an isolated temporary directory"]
    fn download_symbols_without_cache() -> Result<()> {
        let dll = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32")
            .join("twinui.pcshell.dll");
        let rsds = parse_pe_rsds(&std::fs::read(dll)?)?;
        let dir = tempfile::tempdir()?;
        let file = dir.path().join(&rsds.pdb_name);
        download_symbols(&symbol_url(&rsds), &file)?;
        assert!(std::fs::read(file)?.starts_with(b"Microsoft C/C++ MSF"));
        Ok(())
    }

    #[test]
    fn shared_config_size_reasonable() {
        assert_eq!(std::mem::size_of::<ExplorerSharedConfig>(), 128);
    }
}
