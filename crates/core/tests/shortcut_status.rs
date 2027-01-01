//! Run separately on Windows. Own a temporary shortcut; never send keyboard input.
use parking_lot::RwLock;
use std::sync::Arc;
use std::time::{Duration, Instant};
use win_shell_core::hotkey::{parse_hotkey, HotkeyService};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS,
};

fn wait_for(service: &HotkeyService, expected: &str) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let status = service.status_summary();
        assert!(status.contains("worker=off"), "{status}");
        if status.contains(&format!("shortcut={expected} ")) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "Expected {expected}, got {status}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "Requires a Windows desktop and a free Ctrl+Shift+F23"]
fn standard_mode_reports_conflict_and_recovers_on_restart() -> anyhow::Result<()> {
    let combo = "Ctrl+Shift+F23";
    let key = parse_hotkey(combo)?;
    unsafe {
        RegisterHotKey(
            HWND::default(),
            27,
            HOT_KEY_MODIFIERS(key.modifiers),
            key.vk,
        )?;
    }
    let service = HotkeyService::start(
        combo.into(),
        false,
        false,
        0,
        Arc::new(RwLock::new(Default::default())),
        Arc::new(|_| {}),
        Arc::new(|| {}),
    )?;
    wait_for(&service, "conflict");
    unsafe {
        UnregisterHotKey(HWND::default(), 27)?;
    }
    service.restart()?;
    wait_for(&service, "registered");
    service.update("Ctrl", false, false);
    wait_for(&service, "invalid");
    service.update("", false, false);
    wait_for(&service, "off");
    service.stop();
    Ok(())
}
