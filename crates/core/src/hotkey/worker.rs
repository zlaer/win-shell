//! Обычный RegisterHotKey остаётся в приложении. Дополнительный процесс
//! обслуживает только явно включённые Win и кнопку на панели задач.
use super::*;
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;

type Trigger = Arc<dyn Fn(LauncherTrigger) + Send + Sync>;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Bindings {
    win: bool,
    button: bool,
    fullscreen: bool,
    exclusions: Vec<String>,
    launcher: usize,
}

impl Bindings {
    fn enabled(&self) -> bool {
        self.win || self.button
    }
}

// Состояние регистрации и счётчики действий. В канал не попадают
// содержимое сочетаний, ввод пользователя и названия активных приложений.
#[derive(Default, Debug, Clone, Serialize, Deserialize)]
struct Report {
    keyboard_registered: bool,
    mouse_registered: bool,
    buttons: usize,
    blocked: bool,
    passed_win: u32,
    ignored_win: u32,
    menu_errors: u32,
    pulse: u32,
}

#[derive(Serialize, Deserialize)]
enum Event {
    Win,
    Button,
    Status(Report),
}

pub fn run_start_worker() -> Result<()> {
    let mut input = io::stdin().lock();
    let mut line = String::new();
    input.read_line(&mut line)?;
    let opts: Bindings = serde_json::from_str(&line)?;
    anyhow::ensure!(opts.enabled(), "Не выбрано действие");
    let general = GeneralConfig {
        hide_in_fullscreen: opts.fullscreen,
        process_blacklist: opts.exclusions,
        ..Default::default()
    };
    let (tx, rx) = mpsc::channel();
    let listener = Listener::start(
        String::new(),
        opts.win,
        opts.button,
        Arc::new(RwLock::new(general)),
        Arc::new(move |source| {
            let _ = tx.send(match source {
                LauncherTrigger::Win => Event::Win,
                LauncherTrigger::Button => Event::Button,
                LauncherTrigger::Shortcut => return,
            });
        }),
        Arc::new(|| {}),
    )?;
    set_launcher_hwnd(opts.launcher);
    let ctx = HOOK_CTX.get().unwrap();
    // Отдельная запись в stdout, чтобы обработчик сообщений никогда не ждал UI.
    thread::spawn(move || {
        let mut output = io::stdout().lock();
        let mut next = Instant::now();
        loop {
            let event = match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(event) => event,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    next = Instant::now() + Duration::from_millis(750);
                    unsafe {
                        let hwnd = HWND(ctx.hook_hwnd.load(Ordering::Relaxed) as *mut _);
                        let _ = PostMessageW(hwnd, WM_PULSE, WPARAM(0), LPARAM(0));
                    }
                    Event::Status(Report {
                        keyboard_registered: ctx.keyboard_registered.load(Ordering::Acquire),
                        mouse_registered: ctx.mouse_registered.load(Ordering::Acquire),
                        buttons: ctx.start_rect_count.load(Ordering::Relaxed),
                        blocked: ctx.game_blocked.load(Ordering::Relaxed),
                        passed_win: ctx.passed_win.load(Ordering::Relaxed),
                        ignored_win: ctx.ignored_win.load(Ordering::Relaxed),
                        menu_errors: ctx.menu_errors.load(Ordering::Relaxed),
                        pulse: ctx.pulse.load(Ordering::Relaxed),
                    })
                }
            };
            if serde_json::to_writer(&mut output, &event).is_err()
                || output
                    .write_all(b"\n")
                    .and_then(|_| output.flush())
                    .is_err()
            {
                break;
            }
        }
    });
    // Только родитель держит второй конец stdin. Даже при его аварийном
    // завершении Windows закрывает канал, и обработчики освобождаются.
    line.clear();
    let _ = input.read_line(&mut line);
    listener.stop();
    Ok(())
}

#[derive(Default)]
struct Activity {
    last_pulse: Option<Instant>,
    report: Report,
    taps: u32,
    clicks: u32,
    last: &'static str,
}

struct Worker {
    child: Child,
    started: Instant,
    activity: Arc<Mutex<Activity>>,
    running: Arc<AtomicBool>,
}

impl Worker {
    fn spawn(config: &Bindings, trigger: Trigger) -> Result<Self> {
        let initial = serde_json::to_string(config)?;
        let child = Command::new(std::env::current_exe()?)
            .arg("--start-worker")
            .creation_flags(0x08000000) // CREATE_NO_WINDOW, включая отладочную сборку
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let running = Arc::new(AtomicBool::new(true));
        let activity = Arc::new(Mutex::new(Activity::default()));
        let mut worker = Self {
            child,
            started: Instant::now(),
            running: running.clone(),
            activity: activity.clone(),
        };
        let output = worker.child.stdout.take().unwrap();
        writeln!(worker.child.stdin.as_mut().unwrap(), "{initial}")?;
        thread::Builder::new()
            .name("win-shell-start-events".into())
            .spawn(move || {
                for line in io::BufReader::new(output).lines() {
                    let Ok(line) = line else { break };
                    let Ok(event) = serde_json::from_str::<Event>(&line) else {
                        continue;
                    };
                    if !running.load(Ordering::Acquire) {
                        break;
                    }
                    let mut a = activity.lock();
                    let source = match event {
                        Event::Status(report) => {
                            if report.pulse != a.report.pulse {
                                a.last_pulse = Some(Instant::now());
                            }
                            a.report = report;
                            continue;
                        }
                        Event::Win => {
                            a.taps += 1;
                            a.last = "win";
                            LauncherTrigger::Win
                        }
                        Event::Button => {
                            a.clicks += 1;
                            a.last = "button";
                            LauncherTrigger::Button
                        }
                    };
                    drop(a);
                    trigger(source);
                }
                running.store(false, Ordering::Release);
            })?;
        Ok(worker)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
        drop(self.child.stdin.take());
        let deadline = Instant::now() + Duration::from_millis(1200);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
struct Slot {
    config: Bindings,
    worker: Option<Worker>,
}

#[derive(Serialize)]
pub struct InputStatus {
    worker: &'static str,
    shortcut: &'static str,
    win_key: bool,
    start_button: bool,
    taps: u32,
    clicks: u32,
    last: &'static str,
    #[serde(flatten)]
    report: Report,
}

pub struct HotkeyService {
    shortcut: Listener,
    trigger: Trigger,
    general: Arc<RwLock<GeneralConfig>>,
    slot: Mutex<Slot>,
}

impl HotkeyService {
    pub fn start(
        combo: String,
        win: bool,
        button: bool,
        launcher: usize,
        general: Arc<RwLock<GeneralConfig>>,
        trigger: Trigger,
        hide: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self> {
        let shortcut = Listener::start(
            combo.clone(),
            false,
            false,
            general.clone(),
            trigger.clone(),
            hide,
        )?;
        set_launcher_hwnd(launcher);
        let service = Self {
            shortcut,
            trigger,
            general,
            slot: Mutex::default(),
        };
        service.update(&combo, win, button);
        Ok(service)
    }

    fn replace(&self, slot: &mut Slot) -> Result<()> {
        slot.worker.take();
        if slot.config.enabled() && !self.shortcut.stopped.load(Ordering::Acquire) {
            slot.worker = Some(Worker::spawn(&slot.config, self.trigger.clone())?);
        }
        Ok(())
    }

    pub fn update(&self, combo: &str, win: bool, button: bool) {
        if *self.shortcut.desired_combo.read() != combo {
            self.shortcut.update(combo);
        }
        let general = self.general.read();
        let config = Bindings {
            win,
            button,
            launcher: get_launcher_hwnd(),
            fullscreen: general.hide_in_fullscreen,
            exclusions: general.process_blacklist.clone(),
        };
        drop(general);
        let mut slot = self.slot.lock();
        if config != slot.config {
            slot.config = config;
            if let Err(err) = self.replace(&mut slot) {
                log::error!("Не удалось запустить обработчик Пуска: {err}");
            }
        }
    }

    pub fn restart(&self) -> Result<()> {
        let combo = self.shortcut.desired_combo.read().clone();
        self.shortcut.update(&combo);
        self.replace(&mut self.slot.lock())
    }

    pub fn status(&self) -> InputStatus {
        let slot = self.slot.lock();
        let shortcut = match HOOK_CTX
            .get()
            .map(|ctx| ctx.shortcut.load(Ordering::Acquire))
        {
            Some(0) => "off",
            Some(1) => "registered",
            Some(2) => "conflict",
            Some(4) => "invalid",
            _ => "error",
        };
        let mut s = InputStatus {
            shortcut,
            win_key: slot.config.win,
            start_button: slot.config.button,
            worker: if slot.config.enabled() {
                "stopped"
            } else {
                "off"
            },
            report: Report::default(),
            taps: 0,
            clicks: 0,
            last: "none",
        };
        if let Some(worker) = &slot.worker {
            let a = worker.activity.lock();
            s.worker = if !worker.running.load(Ordering::Acquire) {
                "stopped"
            } else if a.last_pulse.unwrap_or(worker.started).elapsed() > Duration::from_secs(3) {
                "timeout"
            } else if a.last_pulse.is_none() {
                "starting"
            } else {
                "running"
            };
            s.report = a.report.clone();
            s.taps = a.taps;
            s.clicks = a.clicks;
            if !a.last.is_empty() {
                s.last = a.last;
            }
        }
        s
    }

    pub fn status_summary(&self) -> String {
        let s = self.status();
        let r = s.report;
        format!("explorer_hook=off win_key={} start_button={} worker={} shortcut={} keyboard_registered={} mouse_registered={} buttons={} blocked={} win_taps={} clicks={} last_start={} passed_win={} ignored_win={} menu_errors={}",
            s.win_key,s.start_button,s.worker,s.shortcut,r.keyboard_registered,r.mouse_registered,r.buttons,r.blocked,s.taps,s.clicks,s.last,r.passed_win,r.ignored_win,r.menu_errors)
    }

    pub fn stop(&self) {
        self.shortcut.stop();
        self.slot.lock().worker.take();
    }
}
