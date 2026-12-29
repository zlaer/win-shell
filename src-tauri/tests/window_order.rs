//! Opt-in desktop test. Run with win-shell running and its launcher closed.
use std::time::{Duration, Instant};
use win_shell_core::ipc::send_command;
use windows::core::w;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::*;

// Keep the fixture responsive to cross-thread focus changes during each animation.
fn pump(ms: u64) {
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_millis(3));
    }
}

fn order(windows: &[HWND]) -> Vec<usize> {
    let mut found = Vec::new();
    unsafe {
        let mut next = GetTopWindow(None);
        while let Ok(hwnd) = next {
            if let Some(index) = windows.iter().position(|w| *w == hwnd) {
                found.push(index);
                if found.len() == windows.len() {
                    break;
                }
            }
            next = GetWindow(hwnd, GW_HWNDNEXT);
        }
    }
    found
}

fn fixture(offset: i32) -> windows::core::Result<HWND> {
    unsafe {
        CreateWindowExW(
            WS_EX_APPWINDOW,
            w!("STATIC"),
            if offset == 60 {
                w!("win-shell · focus test · front")
            } else if offset == 30 {
                w!("win-shell · focus test · target")
            } else {
                w!("win-shell · focus test")
            },
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            80 + offset,
            80 + offset,
            220,
            110,
            None,
            None,
            None,
            None,
        )
    }
}

#[test]
#[ignore = "Requires an interactive Windows desktop and the running launcher"]
fn repeated_toggles_preserve_window_order() -> anyhow::Result<()> {
    assert!(send_command("status")?.contains("launcher=hidden"));
    // A single GUI thread can reactivate its own last active window automatically.
    // Use independent input queues as with separate desktop applications.
    let (ready, handles) = std::sync::mpsc::channel();
    let (done, stop) = std::sync::mpsc::channel::<()>();
    let background = std::thread::spawn(move || {
        let pair = [fixture(0).unwrap(), fixture(30).unwrap()];
        ready.send(pair.map(|w| w.0 as usize)).unwrap();
        while matches!(stop.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)) {
            pump(10);
        }
        for hwnd in pair {
            unsafe {
                DestroyWindow(hwnd).unwrap();
            }
        }
    });
    let [back, middle] = handles.recv()?.map(|raw| HWND(raw as *mut _));
    let top = fixture(60)?;
    let windows = [back, middle, top];
    unsafe {
        let _ = SetForegroundWindow(top);
    }
    eprintln!("Activate the front test window if Windows did not grant it focus.");
    let deadline = Instant::now() + Duration::from_secs(45);
    while unsafe { GetForegroundWindow() } != top && Instant::now() < deadline {
        pump(50);
    }
    pump(1800);
    assert_eq!(
        unsafe { GetForegroundWindow() },
        top,
        "fixture did not get focus"
    );
    let baseline = order(&windows);
    assert_eq!(baseline.len(), 3);
    assert_eq!(baseline[0], 2);

    // A hidden launcher must leave normal activation and stacking in sync,
    // including switches away from a maximized window on a different thread.
    unsafe {
        let _ = ShowWindow(top, SW_MAXIMIZE);
    }
    pump(350);
    for next in [baseline[2], baseline[1], 2] {
        unsafe {
            assert!(SetForegroundWindow(windows[next]).as_bool());
        }
        pump(420);
        assert_eq!(unsafe { GetForegroundWindow() }, windows[next]);
        assert_eq!(order(&windows)[0], next, "active fixture is covered");
        assert!(send_command("status")?.contains("launcher=hidden"));
    }
    unsafe {
        let _ = ShowWindow(top, SW_RESTORE);
    }
    pump(250);
    assert_eq!(order(&windows), baseline);

    for (count, delay) in [(6, 90), (2, 450), (12, 75), (8, 200), (16, 40)] {
        for i in 0..count {
            assert_eq!(send_command("toggle")?, "ok");
            pump(delay);
            if i == 0 {
                let status = send_command("status")?;
                pump(20);
                assert!(
                    status.contains("launcher=open") && status.contains(" focused=true"),
                    "{status}"
                );
                // A background window can move up without the user switching to it.
                // SW_HIDE alone then activates that window instead of the original.
                if count == 6 {
                    unsafe {
                        SetWindowPos(
                            top,
                            windows[baseline[1]],
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        )?;
                    }
                    assert_ne!(order(&windows), baseline);
                }
            }
        }
        pump(650);
        let status = send_command("status")?;
        pump(20);
        assert!(status.contains("launcher=hidden"), "{status}");
        assert_eq!(
            unsafe { GetForegroundWindow() },
            top,
            "{count} toggles, {delay} ms"
        );
        assert_eq!(order(&windows), baseline, "{count} toggles, {delay} ms");
    }
    // Let the desktop select a different window. A background test process
    // cannot reproduce a taskbar click with SetForegroundWindow.
    assert_eq!(send_command("show")?, "ok");
    pump(550);
    assert!(send_command("status")?.contains(" focused=true"));
    eprintln!("Select the target test window while the launcher is open.");
    let deadline = Instant::now() + Duration::from_secs(45);
    while unsafe { GetForegroundWindow() } != middle && Instant::now() < deadline {
        pump(10);
    }
    assert_eq!(unsafe { GetForegroundWindow() }, middle, "target not selected");
    // Race a close request against the pending blur notification.
    assert_eq!(send_command("hide")?, "ok");
    pump(750);
    assert!(send_command("status")?.contains("launcher=hidden"));
    assert_eq!(unsafe { GetForegroundWindow() }, middle);
    assert_eq!(order(&windows)[0], 1);
    unsafe {
        DestroyWindow(top)?;
    }
    drop(done);
    background.join().unwrap();
    Ok(())
}
