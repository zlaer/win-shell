use crate::config::GeneralConfig;
use std::path::Path;
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

/// Проверяет, следует ли временно игнорировать вызов меню (полноэкранная игра или процесс из blacklist).
/// Использует только официальные Win32 API (безопасно для античитов).
pub fn is_blocked(cfg: &GeneralConfig) -> Option<String> {
    if !cfg.hide_in_fullscreen && cfg.process_blacklist.is_empty() {
        return None;
    }

    if let Some(exe_name) = foreground_process_name() {
        let lower = exe_name.to_lowercase();
        if cfg
            .process_blacklist
            .iter()
            .any(|item| item.trim().to_lowercase() == lower)
        {
            return Some(format!("Процесс в списке исключений: {exe_name}"));
        }
    }

    if cfg.hide_in_fullscreen {
        unsafe {
            // Не проверяем QUNS_BUSY: Windows возвращает его даже при обычных развёрнутых окнах,
            // видео в браузере и системных оверлеях на рабочем столе.
            if let Ok(state) = SHQueryUserNotificationState() {
                if state == QUNS_RUNNING_D3D_FULL_SCREEN {
                    return Some("Активно полноэкранное D3D-приложение / игра".to_string());
                }
            }
        }
    }

    None
}

pub fn foreground_process_name() -> Option<String> {
    unsafe {
        let hwnd: HWND = GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || size == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..size as usize]);
        Path::new(&full)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
    }
}
