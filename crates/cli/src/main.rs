use anyhow::Result;
use win_shell_core::ipc;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = if args.is_empty() {
        "toggle".to_string()
    } else {
        args.join(" ")
    };

    match command.as_str() {
        "-h" | "--help" | "help" => {
            println!("win-shell-cli — управление запущенным экземпляром win-shell");
            println!("Команды:");
            println!("  toggle         Показать/скрыть меню лаунчера");
            println!("  show           Показать меню");
            println!("  hide           Скрыть меню");
            println!("  settings       Открыть окно настроек");
            println!("  reload         Переиндексировать приложения Windows");
            println!("  reload-theme   Перезагрузить активную CSS-тему");
            println!("  quit           Завершить win-shell");
            return Ok(());
        }
        _ => {}
    }

    match ipc::send_command(&command) {
        Ok(resp) => {
            if !resp.trim().is_empty() {
                println!("{resp}");
            }
            Ok(())
        }
        Err(err) => {
            eprintln!("Не удалось связаться с win-shell: {err}");
            std::process::exit(1);
        }
    }
}
