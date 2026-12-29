use crate::windowing::{open_settings_window, toggle_launcher, SharedState};
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};

pub fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let open_item = MenuItem::with_id(app, "open", "Открыть меню", true, None::<&str>)?;
    let settings_item = MenuItem::with_id(app, "settings", "Настройки", true, None::<&str>)?;
    let reload_apps = MenuItem::with_id(app, "reload_apps", "Обновить программы", true, None::<&str>)?;
    let reload_theme = MenuItem::with_id(app, "reload_theme", "Перезагрузить тему", true, None::<&str>)?;
    let open_config = MenuItem::with_id(app, "open_config", "Открыть папку конфига", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, "quit", "Выход", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[
            &open_item,
            &settings_item,
            &reload_apps,
            &reload_theme,
            &open_config,
            &sep,
            &quit_item,
        ],
    )?;

    let icon = app.default_window_icon().cloned();
    let mut builder = TrayIconBuilder::with_id("win-shell-tray")
        .menu(&menu)
        .tooltip("win-shell")
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let state = app.state::<Arc<SharedState>>();
            match event.id.as_ref() {
                "open" => toggle_launcher(app, &state),
                "settings" => open_settings_window(app),
                "reload_apps" => crate::commands::reload_apps(app, &state),
                "reload_theme" => {
                    let _ = app.emit("theme-changed", ());
                }
                "open_config" => {
                    let _ = win_shell_core::launch::open_folder(&state.paths.config_dir);
                }
                "quit" => {
                    if let Some(hk) = state.hotkey.read().as_ref() {
                        hk.stop();
                    }
                    app.exit(0);
                }
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                open_settings_window(app);
            }
        });

    if let Some(ico) = icon {
        builder = builder.icon(ico);
    }

    builder.build(app)?;
    Ok(())
}
