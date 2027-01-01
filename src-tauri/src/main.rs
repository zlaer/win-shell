#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod shadow;
mod tray;
mod widgets;
mod updates;
mod windowing;

use parking_lot::RwLock;
use std::sync::Arc;
use tauri::http::{header, Response, StatusCode};
use tauri::{Emitter, Manager, WindowEvent};
use win_shell_core::apps::icon_path;
use win_shell_core::config::{Config, FrecencyState, PinnedList};
use win_shell_core::hotkey::HotkeyService;
use win_shell_core::ipc;
use win_shell_core::module::{EventBus, LauncherModule, ModuleRegistry, PlannedModule};
use win_shell_core::AppPaths;

use crate::windowing::{
    apply_dwm_style, apply_settings_dwm_style, hide_launcher, open_settings_window,
    position_and_show_launcher, toggle_launcher, SharedState,
};

const THEME_SHAREX_EMERALD: &str = include_str!("../../ui/themes/sharex-emerald.css");
const THEME_DARK_MINIMAL: &str = include_str!("../../ui/themes/dark-minimal.css");
const THEME_GLASS_ACRYLIC: &str = include_str!("../../ui/themes/glass-acrylic.css");
const THEME_CATPPUCCIN: &str = include_str!("../../ui/themes/catppuccin-mocha.css");
const THEME_START_GRAPHITE: &str = include_str!("../../ui/themes/start-graphite.css");
const THEME_FROST_PANEL: &str = include_str!("../../ui/themes/frost-panel.css");
const THEME_FROST_DARK: &str = include_str!("../../ui/themes/frost-panel-dark.css");
const THEME_AURORA_LAUNCHPAD: &str = include_str!("../../ui/themes/aurora-launchpad.css");

fn state_hk_status(s: &SharedState) -> String {
    match s.hotkey.read().as_ref() {
        Some(hk) => hk.status_summary(),
        None => "explorer_hook=none".into(),
    }
}

// Идентификаторы используются в config.toml и именах пользовательских CSS.
const BUILTIN_THEMES: &[(&str, &str, &str)] = &[
    ("glass-acrylic", "Default", THEME_GLASS_ACRYLIC),
    ("dark-minimal", "Default dark", THEME_DARK_MINIMAL),
    ("sharex-emerald", "Default green", THEME_SHAREX_EMERALD),
    ("catppuccin-mocha", "Default purple", THEME_CATPPUCCIN),
    ("frost-panel", "Frost", THEME_FROST_PANEL),
    ("frost-panel-dark", "Frost dark", THEME_FROST_DARK),
    ("aurora-launchpad", "Launchpad", THEME_AURORA_LAUNCHPAD),
    ("start-graphite", "Start11", THEME_START_GRAPHITE),
    ("win7", "Win7", include_str!("../../ui/themes/win7.css")),
    ("win7-dark", "Win7 dark", include_str!("../../ui/themes/win7-dark.css")),
];

fn seed_default_themes(themes_dir: &std::path::Path) {
    for &(id, _, content) in BUILTIN_THEMES {
        let path = themes_dir.join(format!("{id}.css"));
        if !path.exists() {
            let _ = std::fs::write(path, content);
        }
    }
}

fn main() {
    if std::env::args_os().nth(1).is_some_and(|arg| arg == "--start-worker") {
        if win_shell_core::hotkey::run_start_worker().is_err() {
            std::process::exit(1);
        }
        return;
    }
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    // Поддержка CLI-команд через основной exe (single-instance): `win-shell.exe toggle | settings | reload | quit`
    let cli_args: Vec<String> = std::env::args().skip(1).collect();
    if !cli_args.is_empty() {
        let cmd = cli_args.join(" ");
        if ipc::try_forward_to_existing(&cmd) {
            return;
        }
    } else if ipc::try_forward_to_existing("toggle") {
        return;
    }

    let paths = AppPaths::resolve().expect("Не удалось инициализировать каталоги приложения");
    seed_default_themes(&paths.themes_dir);

    let config = Config::load(&paths.config_file).unwrap_or_default();
    let pinned = PinnedList::load(&paths.pinned_file);
    let frecency = FrecencyState::load(&paths.state_file);

    let events = Arc::new(EventBus::new());
    let mut registry = ModuleRegistry::new(events.clone());
    registry.register(
        Box::new(LauncherModule),
        config.modules.get("launcher").copied(),
    );
    let live_config = Arc::new(RwLock::new(config.clone()));
    registry.register(
        Box::new(widgets::Widgets::new(live_config.clone())),
        config.modules.get("bar").copied(),
    );
    registry.register(
        Box::new(PlannedModule {
            id: "switcher",
            name: "Window Switcher (свой Alt+Tab)",
            description: "Быстрый текстовый и визуальный переключатель открытых окон.",
        }),
        config.modules.get("switcher").copied(),
    );
    registry.register(
        Box::new(PlannedModule {
            id: "clipboard",
            name: "Clipboard History",
            description: "История буфера обмена с поиском прямо из меню.",
        }),
        config.modules.get("clipboard").copied(),
    );
    registry.register(
        Box::new(PlannedModule {
            id: "osd",
            name: "OSD Overlay",
            description: "Компактные индикаторы громкости и яркости в стиле вашей темы.",
        }),
        config.modules.get("osd").copied(),
    );
    registry.register(
        Box::new(PlannedModule {
            id: "notifications",
            name: "Custom Notifications",
            description: "Кастомные уведомления в стиле Linux (mako/dunst).",
        }),
        config.modules.get("notifications").copied(),
    );
    registry.start_enabled();

    let general_for_hotkey = Arc::new(RwLock::new(config.general.clone()));
    let shared = Arc::new(SharedState {
        transition: Default::default(),
        shadow: Default::default(),
        paths: paths.clone(),
        config: live_config,
        pinned: RwLock::new(pinned),
        frecency: RwLock::new(frecency),
        apps: RwLock::new(Vec::new()),
        events,
        modules: RwLock::new(registry),
        hotkey: RwLock::new(None),
        general_for_hotkey,
    });

    // Протокол winicon:// для быстрой отдачи кэшированных PNG-иконок без base64.
    let icons_dir_proto = paths.icons_dir.clone();

    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(updates::Pending::default())
        .manage(commands::ShortcutCapture::default())
        .manage(shared.clone())
        .register_uri_scheme_protocol("winicon", move |_ctx, req| {
            let key = req.uri().path().trim_start_matches('/');
            let file_path = icon_path(&icons_dir_proto, key);
            match std::fs::read(&file_path) {
                Ok(bytes) => Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "image/png")
                    .header(header::CACHE_CONTROL, "public, max-age=86400")
                    .body(bytes)
                    .unwrap(),
                Err(_) => Response::builder()
                    .status(StatusCode::NOT_FOUND)
                    .body(Vec::new())
                    .unwrap(),
            }
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            let state = app.state::<Arc<SharedState>>().inner().clone();

            if let Some(win) = handle.get_webview_window("launcher") {
                let config = state.config.read().clone();
                apply_dwm_style(&win, &state.paths.themes_dir, &config);
            }
            if let Some(swin) = handle.get_webview_window("settings") {
                apply_settings_dwm_style(&swin);
            }

            tray::setup_tray(&handle)?;

            commands::reload_apps(&handle, &state);

            // Глобальный хоткей (RegisterHotKey + опциональный WH_KEYBOARD_LL при явном включении).
            {
                let h = handle.clone();
                let s = state.clone();
                let (combo, intercept_win, intercept_start_btn) = config.launcher_bindings();
                let h_hide = handle.clone();
                let guard_cfg = state.general_for_hotkey.clone();
                match HotkeyService::start(
                    combo.to_owned(),
                    intercept_win,
                    intercept_start_btn,
                    handle.get_webview_window("launcher").and_then(|win| win.hwnd().ok())
                        .map_or(0, |hwnd| hwnd.0 as usize),
                    guard_cfg,
                    Arc::new(move |source| {
                        // Не блокируем поток WH_KEYBOARD_LL: переносим работу с окном в главный UI-поток.
                        let h2 = h.clone();
                        let s2 = s.clone();
                        let _ = h.run_on_main_thread(move || {
                            if h2.state::<commands::ShortcutCapture>().active()
                                && windowing::settings_has_focus(&h2)
                            {
                                if source == win_shell_core::hotkey::LauncherTrigger::Shortcut {
                                    let combo = s2.config.read().hotkey.combo.clone();
                                    let _ = h2.emit_to("settings", "shortcut-pressed", combo);
                                    return;
                                }
                                if source == win_shell_core::hotkey::LauncherTrigger::Win {
                                    return;
                                }
                            }
                            if s2.config.read().launcher_enabled() {
                                windowing::toggle_from(&h2, &s2, source);
                            }
                        });
                    }),
                    Arc::new(move || {
                        let h2 = h_hide.clone();
                        let _ = h_hide.run_on_main_thread(move || {
                            windowing::check_launcher_focus(&h2);
                        });
                    }),
                ) {
                    Ok(service) => {
                        *state.hotkey.write() = Some(service);
                    }
                    Err(err) => log::error!("Не удалось запустить HotkeyService: {err}"),
                }
            }

            // Named Pipe IPC сервер для CLI-управления и single-instance.
            {
                let h = handle.clone();
                let s = state.clone();
                let _ = ipc::start_server(Arc::new(move |cmd| {
                    match cmd.trim().to_lowercase().as_str() {
                        "toggle" | "" => {
                            let h2 = h.clone();
                            let s2 = s.clone();
                            let _ = h.run_on_main_thread(move || toggle_launcher(&h2, &s2));
                            "ok".into()
                        }
                        "show" => {
                            let h2 = h.clone();
                            let s2 = s.clone();
                            let _ = h.run_on_main_thread(move || {
                                position_and_show_launcher(&h2, &s2);
                            });
                            "ok".into()
                        }
                        "hide" => {
                            let h2 = h.clone();
                            let _ = h.run_on_main_thread(move || hide_launcher(&h2));
                            "ok".into()
                        }
                        "settings" => {
                            let h2 = h.clone();
                            let _ = h.run_on_main_thread(move || open_settings_window(&h2));
                            "ok".into()
                        }
                        "reload" => {
                            commands::reload_apps(&h, &s);
                            "ok".into()
                        }
                        "reload-theme" => {
                            let _ = h.emit("theme-changed", ());
                            "ok".into()
                        }
                        "quit" => {
                            if let Some(hk) = s.hotkey.read().as_ref() {
                                hk.stop();
                            }
                            h.exit(0);
                            "ok".into()
                        }
                        "status" => {
                            let hk_status = state_hk_status(&s);
                            let settings_focused = windowing::settings_has_focus(&h);
                            let system_start = win_shell_core::hotkey::system_start_focused();
                            format!(
                                "apps={} {hk_status} {} settings_focused={settings_focused} shadow={} system_start={system_start} version={}",
                                s.apps.read().len(),
                                s.transition.status(),
                                s.shadow.visible_strength(),
                                env!("CARGO_PKG_VERSION")
                            )
                        }
                        other => format!("unknown command: {other}"),
                    }
                }));
            }

            Ok(())
        })
        .on_window_event(|window, event| match window.label() {
            // Скрывать лаунчер при потере фокуса (классическое поведение Wofi/Rofi/Spotlight).
            "launcher" => {
                if let WindowEvent::Focused(false) = event {
                    windowing::check_launcher_focus(window.app_handle());
                }
            }
            // Закрытие окна настроек только прячет его, не убивая резидентный процесс.
            "settings" => {
                if matches!(event, WindowEvent::Focused(false) | WindowEvent::CloseRequested { .. }) {
                    widgets::end_edit();
                    window.state::<commands::ShortcutCapture>().cancel();
                }
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            updates::check_update,
            updates::install_update,
            commands::query_launcher,
            commands::launch_app,
            commands::run_shell_command,
            commands::run_system_action,
            commands::toggle_pin,
            commands::move_pin,
            commands::open_app_location,
            commands::hide_launcher_window,
            windowing::launcher_input_ready,
            commands::finish_launcher_hide,
            commands::get_active_theme_css,
            commands::get_profile_name,
            commands::list_themes,
            commands::get_config,
            commands::capture_shortcut,
            commands::check_shortcut,
            commands::input_status,
            commands::restart_input,
            commands::save_config,
            commands::get_modules,
            widgets::edit_widgets,
            commands::open_themes_folder,
            commands::open_config_folder,
            commands::get_paths_info,
        ])
        .build(tauri::generate_context!())
        .expect("Ошибка запуска win-shell")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                let state = app.state::<Arc<SharedState>>();
                state.shadow.destroy();
                let hk_guard = state.hotkey.read();
                if let Some(hk) = hk_guard.as_ref() {
                    hk.stop();
                }
            }
        });
}
