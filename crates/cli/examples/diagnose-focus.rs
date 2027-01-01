//! Portable support tool for win-shell 0.1.1 and later. Does not require PowerShell or installation.
//! cargo build --release -p win-shell-cli --example diagnose-focus
use anyhow::{bail, Context, Result};
use std::fs::File;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use win_shell_core::ipc::send_command;

fn create_report() -> Result<(PathBuf, File)> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let name = format!("win-shell-focus-{stamp}.txt");
    let mut path = std::env::current_exe()?.with_file_name(&name);
    let file = File::create_new(&path).or_else(|_| {
        path = std::env::temp_dir().join(name);
        File::create_new(&path)
    })?;
    Ok((path, file))
}

fn record(file: &mut File) -> Result<()> {
    // A stalled IPC server should not leave the diagnostic window waiting forever.
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || loop {
        let response = send_command("status");
        if tx.send(response).is_err() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    });

    let start = Instant::now();
    let mut previous = String::new();
    let mut connected = false;
    let mut opened = false;
    while start.elapsed() < Duration::from_secs(25) {
        let result = rx
            .recv_timeout(Duration::from_secs(3))
            .context("win-shell не отвечает. Проверьте, запущена ли программа.")?;
        let status = match result {
            Ok(s) if s.starts_with("apps=") && s.contains(" launcher=") => {
                if !connected {
                    println!("Идёт запись, 25 секунд. Перейдите в обычное окно.");
                    println!("1. Дважды быстро нажмите Win. Подождите 3 секунды.");
                    println!("2. Если меню открыто, закройте его через Esc. Нажмите Win, затем ещё раз через секунду.");
                    println!("3. Подождите 3 секунды. Закройте меню и проверьте Alt + Пробел.");
                }
                connected = true;
                opened |= s.contains(" launcher=open ");
                s
            }
            Ok(s) if !s.is_empty() => {
                bail!("Эта версия win-shell не поддерживает диагностику фокуса.")
            }
            Err(err) if !connected && start.elapsed() >= Duration::from_secs(2) => {
                bail!("Нет связи с win-shell. Запустите win-shell и повторите проверку. {err}");
            }
            _ => "status unavailable".to_string(),
        };
        if status != previous {
            writeln!(file, "{:>5} ms  {status}", start.elapsed().as_millis())?;
            previous = status;
        }
    }
    if !connected {
        bail!("Нет ответа на команду status. Проверьте версию win-shell.");
    }
    if !opened {
        println!("Открытие лаунчера не зафиксировано. Отчёт всё равно можно отправить.");
    }
    writeln!(file, "completed; launcher_seen={opened}")?;
    Ok(())
}

fn run() -> Result<()> {
    let (path, mut file) = create_report().context("Не удалось создать файл отчёта")?;
    println!("Отчёт: {}", path.display());
    writeln!(file, "win-shell focus diagnostic | interval=100ms")?;
    if let Err(err) = record(&mut file) {
        writeln!(file, "ERROR: {err:#}")?;
        return Err(err);
    }
    println!("Готово. Файл отчёта: {}", path.display());
    Ok(())
}

fn main() {
    println!("win-shell  ·  Проверка фокуса");
    if let Err(err) = run() {
        eprintln!("Ошибка: {err:#}");
    }
    println!("Нажмите Enter, чтобы закрыть окно.");
    let _ = io::stdin().read_line(&mut String::new());
}
