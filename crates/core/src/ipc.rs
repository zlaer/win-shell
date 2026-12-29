use anyhow::Result;
use std::sync::Arc;
use std::thread;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_NONE,
    OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId, PIPE_READMODE_MESSAGE,
    PIPE_TYPE_MESSAGE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

pub fn pipe_name() -> String {
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "default".into());
    let clean: String = user
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    format!(r"\\.\pipe\win-shell-ipc-{clean}")
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Отправляет команду запущенному экземпляру `win-shell` по Named Pipe.
pub fn send_command(command: &str) -> Result<String> {
    let name = to_wide(&pipe_name());
    unsafe {
        let handle = CreateFileW(
            PCWSTR(name.as_ptr()),
            (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            Default::default(),
            None,
        )?;

        // Только инициатор открытия может передать своё право на активацию.
        // Не выдаём его всем процессам и не трогаем фоновые запросы status.
        if matches!(command, "show" | "toggle" | "settings") {
            let mut pid = 0;
            if GetNamedPipeServerProcessId(handle, &mut pid).is_ok() && pid != 0 && pid != u32::MAX {
                let _ = AllowSetForegroundWindow(pid);
            }
        }
        let payload = command.as_bytes();
        let mut written = 0u32;
        let write_res = WriteFile(handle, Some(payload), Some(&mut written), None);

        let mut buf = [0u8; 4096];
        let mut read = 0u32;
        let resp = if write_res.is_ok()
            && ReadFile(handle, Some(&mut buf), Some(&mut read), None).is_ok()
        {
            String::from_utf8_lossy(&buf[..read as usize]).to_string()
        } else {
            String::new()
        };

        let _ = CloseHandle(handle);
        write_res?;
        Ok(resp)
    }
}

/// Проверяет, запущен ли уже экземпляр, отправляя команду (обычно `toggle`).
pub fn try_forward_to_existing(command: &str) -> bool {
    send_command(command).is_ok()
}

/// Запускает Named Pipe сервер в фоновом потоке.
pub fn start_server(handler: Arc<dyn Fn(&str) -> String + Send + Sync>) -> Result<()> {
    let name = pipe_name();
    thread::Builder::new()
        .name("win-shell-ipc".into())
        .spawn(move || {
            let wide = to_wide(&name);
            loop {
                unsafe {
                    let handle: HANDLE = CreateNamedPipeW(
                        PCWSTR(wide.as_ptr()),
                        PIPE_ACCESS_DUPLEX,
                        PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT,
                        PIPE_UNLIMITED_INSTANCES,
                        4096,
                        4096,
                        0,
                        None,
                    );
                    if handle == INVALID_HANDLE_VALUE {
                        log::error!("CreateNamedPipeW failed");
                        thread::sleep(std::time::Duration::from_millis(250));
                        continue;
                    }

                    let connected = ConnectNamedPipe(handle, None).is_ok()
                        || GetLastError() == ERROR_PIPE_CONNECTED;
                    if connected {
                        let mut buf = [0u8; 2048];
                        let mut read = 0u32;
                        if ReadFile(handle, Some(&mut buf), Some(&mut read), None).is_ok()
                            && read > 0
                        {
                            let cmd = String::from_utf8_lossy(&buf[..read as usize])
                                .trim()
                                .to_string();
                            let reply = handler(&cmd);
                            let mut written = 0u32;
                            let _ = WriteFile(
                                handle,
                                Some(reply.as_bytes()),
                                Some(&mut written),
                                None,
                            );
                        }
                    }

                    let _ = DisconnectNamedPipe(handle);
                    let _ = CloseHandle(handle);
                }
            }
        })?;
    Ok(())
}
