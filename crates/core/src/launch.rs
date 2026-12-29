use crate::apps::{AppEntry, AppKind};
use anyhow::Result;
use std::path::Path;
use std::process::Command;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_SUCCESS, HANDLE};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED,
    SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_LOCAL_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::{
    ExitWindowsEx, LockWorkStation, EWX_POWEROFF, EWX_REBOOT, EWX_SHUTDOWN, EXIT_WINDOWS_FLAGS,
    SHTDN_REASON_MAJOR_APPLICATION, SHTDN_REASON_MINOR_OTHER,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::{
    ApplicationActivationManager, IApplicationActivationManager, ShellExecuteExW, AO_NONE,
    SEE_MASK_DEFAULT, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Запускает приложение (Win32 или UWP/MSIX) стандартными API Windows.
pub fn launch_app(app: &AppEntry, as_admin: bool) -> Result<()> {
    if as_admin {
        return launch_admin(app);
    }
    match app.kind {
        AppKind::Uwp => launch_uwp(&app.aumid),
        AppKind::Win32 => {
            if let Some(target) = &app.target {
                if shell_execute("open", target, None).is_ok() {
                    return Ok(());
                }
            }
            // Надёжный универсальный фоллбэк через shell:AppsFolder\<AUMID>
            launch_via_shell_apps_folder(&app.aumid)
        }
    }
}

fn launch_uwp(aumid: &str) -> Result<()> {
    unsafe {
        let com_hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let should_uninit = com_hr.is_ok();
        let res = (|| -> Result<()> {
            let mgr: IApplicationActivationManager =
                CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)?;
            let wide = to_wide(aumid);
            let _pid = mgr.ActivateApplication(PCWSTR(wide.as_ptr()), PCWSTR::null(), AO_NONE)?;
            Ok(())
        })();
        if should_uninit {
            CoUninitialize();
        }
        if res.is_ok() {
            return Ok(());
        }
    }
    launch_via_shell_apps_folder(aumid)
}

fn launch_via_shell_apps_folder(aumid: &str) -> Result<()> {
    let arg = format!("shell:AppsFolder\\{aumid}");
    shell_execute("open", "explorer.exe", Some(&arg))
}

fn launch_admin(app: &AppEntry) -> Result<()> {
    if let Some(target) = &app.target {
        return shell_execute("runas", target, None);
    }
    let arg = format!("shell:AppsFolder\\{}", app.aumid);
    shell_execute("runas", "explorer.exe", Some(&arg))
}

pub fn run_command_line(cmd: &str) -> Result<()> {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    if Path::new(trimmed).exists()
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
    {
        return shell_execute("open", trimmed, None);
    }
    let (program, args) = split_program_args(trimmed);
    shell_execute("open", program, args)
}

fn split_program_args(s: &str) -> (&str, Option<&str>) {
    if let Some(rest) = s.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            let prog = &rest[..end];
            let tail = rest[end + 1..].trim();
            return (prog, if tail.is_empty() { None } else { Some(tail) });
        }
    }
    match s.find(char::is_whitespace) {
        Some(idx) => {
            let prog = &s[..idx];
            let tail = s[idx..].trim();
            (prog, if tail.is_empty() { None } else { Some(tail) })
        }
        None => (s, None),
    }
}

pub fn shell_execute(verb: &str, file: &str, params: Option<&str>) -> Result<()> {
    let verb_w = to_wide(verb);
    let file_w = to_wide(file);
    let params_w = params.map(to_wide);

    unsafe {
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_DEFAULT,
            lpVerb: PCWSTR(verb_w.as_ptr()),
            lpFile: PCWSTR(file_w.as_ptr()),
            lpParameters: params_w
                .as_ref()
                .map(|p| PCWSTR(p.as_ptr()))
                .unwrap_or(PCWSTR::null()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        ShellExecuteExW(&mut info)?;
    }
    Ok(())
}

pub fn open_file_location(path: &Path) -> Result<()> {
    if path.exists() {
        let arg = format!("/select,\"{}\"", path.display());
        Command::new("explorer.exe").arg(arg).spawn()?;
        Ok(())
    } else if let Some(parent) = path.parent() {
        Command::new("explorer.exe").arg(parent).spawn()?;
        Ok(())
    } else {
        anyhow::bail!("Путь не найден: {}", path.display())
    }
}

pub fn open_folder(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path)?;
    Command::new("explorer.exe").arg(path).spawn()?;
    Ok(())
}

fn enable_shutdown_privilege() -> Result<()> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )?;
        let res = (|| -> Result<()> {
            let mut luid = Default::default();
            LookupPrivilegeValueW(PCWSTR::null(), SE_SHUTDOWN_NAME, &mut luid)?;
            let tp = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: SE_PRIVILEGE_ENABLED,
                }],
            };
            AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None)?;
            if GetLastError() != ERROR_SUCCESS {
                anyhow::bail!("Привилегия SeShutdownPrivilege не назначена");
            }
            Ok(())
        })();
        let _ = CloseHandle(token);
        res
    }
}

/// Мягкое завершение/перезагрузка без EWX_FORCE и без флага SHUTDOWN_INSTALL_UPDATES:
/// Windows отправляет WM_QUERYENDSESSION всем окнам (программы нормально сохраняются)
/// и не запускает установку отложенных обновлений Windows.
fn graceful_exit_windows(flags: EXIT_WINDOWS_FLAGS) -> Result<()> {
    enable_shutdown_privilege()?;
    unsafe {
        ExitWindowsEx(flags, SHTDN_REASON_MAJOR_APPLICATION | SHTDN_REASON_MINOR_OTHER)?;
    }
    Ok(())
}

pub fn power_action(action: &str) -> Result<()> {
    match action {
        "lock" => unsafe {
            LockWorkStation()?;
            Ok(())
        },
        "sleep" => unsafe {
            // force=false, wakeup_events_disabled=false: обычный мягкий спящий режим.
            let ok = SetSuspendState(false, false, false);
            if !ok.as_bool() {
                anyhow::bail!("SetSuspendState не удался");
            }
            Ok(())
        },
        "restart" => graceful_exit_windows(EWX_REBOOT),
        "shutdown" => graceful_exit_windows(EWX_SHUTDOWN | EWX_POWEROFF),
        _ => anyhow::bail!("Неизвестное системное действие: {action}"),
    }
}
