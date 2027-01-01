use crate::windowing::{apply_dwm_style, hide_launcher, open_settings_window, SharedState};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};
use win_shell_core::calc;
use win_shell_core::config::{
    is_autostart_enabled, set_autostart, Config, DisplayMode, PinnedLayout,
};
use win_shell_core::launch;
use win_shell_core::module::ModuleInfo;
use win_shell_core::search::{filter_commands, query_apps, SearchItem, SystemCommand};

#[derive(Debug, Clone, Serialize)]
pub struct QueryResponse {
    pub mode: String, // "apps" | "calc" | "cmd" | "run"
    pub pinned: Vec<SearchItem>,
    pub apps: Vec<SearchItem>,
    pub commands: Vec<SystemCommand>,
    pub calc_result: Option<String>,
    pub run_text: Option<String>,
    pub total_apps: usize,
    pub show_uwp_badge: bool,
    pub show_pin_icon: bool,
    pub show_power_buttons: bool,
    pub display_mode: DisplayMode,
    pub pinned_layout: PinnedLayout,
    pub launchpad_scale: u8,
    pub backdrop: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThemeInfo {
    pub id: String,
    pub label: String,
    pub css: String,
}

#[tauri::command]
pub fn query_launcher(
    state: State<'_, Arc<SharedState>>,
    query: String,
    app_grid: Option<bool>,
) -> QueryResponse {
    let cfg = state.config.read().clone();
    let total_apps = state.apps.read().len();

    if let Some(expr) = query.strip_prefix('=') {
        let calc_result = calc::evaluate(expr);
        return QueryResponse {
            mode: "calc".into(),
            launchpad_scale: cfg.window.launchpad_scale,
            pinned: vec![],
            apps: vec![],
            commands: vec![],
            calc_result,
            run_text: None,
            total_apps,
            show_uwp_badge: cfg.general.show_uwp_badge,
            show_pin_icon: cfg.general.show_pin_icon,
            show_power_buttons: cfg.general.show_power_buttons,
            display_mode: cfg.general.display_mode,
            pinned_layout: cfg.general.pinned_layout,
            backdrop: cfg.window.backdrop.clone(),
        };
    }

    if let Some(cmd_q) = query.strip_prefix('>') {
        return QueryResponse {
            mode: "cmd".into(),
            launchpad_scale: cfg.window.launchpad_scale,
            pinned: vec![],
            apps: vec![],
            commands: filter_commands(cmd_q),
            calc_result: None,
            run_text: None,
            total_apps,
            show_uwp_badge: cfg.general.show_uwp_badge,
            show_pin_icon: cfg.general.show_pin_icon,
            show_power_buttons: cfg.general.show_power_buttons,
            display_mode: cfg.general.display_mode,
            pinned_layout: cfg.general.pinned_layout,
            backdrop: cfg.window.backdrop.clone(),
        };
    }

    if let Some(run_q) = query.strip_prefix(':') {
        return QueryResponse {
            mode: "run".into(),
            launchpad_scale: cfg.window.launchpad_scale,
            pinned: vec![],
            apps: vec![],
            commands: vec![],
            calc_result: None,
            run_text: Some(run_q.trim().to_string()),
            total_apps,
            show_uwp_badge: cfg.general.show_uwp_badge,
            show_pin_icon: cfg.general.show_pin_icon,
            show_power_buttons: cfg.general.show_power_buttons,
            display_mode: cfg.general.display_mode,
            pinned_layout: cfg.general.pinned_layout,
            backdrop: cfg.window.backdrop.clone(),
        };
    }

    let apps = state.apps.read();
    let pinned = state.pinned.read();
    let frecency = state.frecency.read();
    // В сетке без поискового запроса доступны все страницы каталога.
    let limit = if app_grid == Some(true) && query.trim().is_empty() {
        0
    } else {
        cfg.general.max_results
    };
    let (pinned_items, mut app_items) = query_apps(&apps, &query, &pinned, &frecency, limit);
    if query.trim().is_empty() && cfg.general.display_mode == DisplayMode::Pinned {
        app_items.clear();
    }

    QueryResponse {
        mode: "apps".into(),
        launchpad_scale: cfg.window.launchpad_scale,
        pinned: pinned_items,
        apps: app_items,
        commands: vec![],
        calc_result: None,
        run_text: None,
        total_apps: apps.len(),
        show_uwp_badge: cfg.general.show_uwp_badge,
        show_pin_icon: cfg.general.show_pin_icon,
        show_power_buttons: cfg.general.show_power_buttons,
        display_mode: cfg.general.display_mode,
        pinned_layout: cfg.general.pinned_layout,
        backdrop: cfg.window.backdrop.clone(),
    }
}

#[tauri::command]
pub fn launch_app(
    app: AppHandle,
    state: State<'_, Arc<SharedState>>,
    id: String,
    as_admin: bool,
) -> Result<(), String> {
    let target = state
        .apps
        .read()
        .iter()
        .find(|a| a.id == id)
        .cloned()
        .ok_or_else(|| "Приложение не найдено".to_string())?;

    hide_launcher(&app);

    launch::launch_app(&target, as_admin).map_err(|e| e.to_string())?;

    {
        let mut frec = state.frecency.write();
        frec.record(&target.id);
        let _ = frec.save(&state.paths.state_file);
    }
    Ok(())
}

#[tauri::command]
pub fn run_shell_command(app: AppHandle, command: String) -> Result<(), String> {
    hide_launcher(&app);
    launch::run_command_line(&command).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn run_system_action(
    app: AppHandle,
    state: State<'_, Arc<SharedState>>,
    action: String,
) -> Result<(), String> {
    hide_launcher(&app);
    match action.as_str() {
        "settings" => {
            open_settings_window(&app);
            Ok(())
        }
        "reload-apps" => {
            reload_apps(&app, &state);
            Ok(())
        }
        "reload-theme" => {
            let _ = app.emit("theme-changed", ());
            Ok(())
        }
        "open-config" => launch::open_folder(&state.paths.config_dir).map_err(|e| e.to_string()),
        "documents" | "pictures" | "music" | "downloads" | "computer" | "control" | "printers" | "defaults" => {
            let target = match action.as_str() {
                "documents" => "shell:Personal",
                "pictures" => "shell:My Pictures",
                "music" => "shell:My Music",
                "downloads" => "shell:Downloads",
                "computer" => "shell:MyComputerFolder",
                "control" => "shell:ControlPanelFolder",
                "printers" => "ms-settings:printers",
                _ => "ms-settings:defaultapps",
            };
            launch::shell_execute("open", target, None).map_err(|e| e.to_string())
        }
        "quit" => {
            if let Some(hk) = state.hotkey.read().as_ref() {
                hk.stop();
            }
            app.exit(0);
            Ok(())
        }
        power @ ("lock" | "sleep" | "restart" | "shutdown") => {
            launch::power_action(power).map_err(|e| e.to_string())
        }
        other => Err(format!("Неизвестное действие: {other}")),
    }
}

#[tauri::command]
pub fn move_pin(
    state: State<'_, Arc<SharedState>>,
    from_id: String,
    to_id: String,
) -> Result<(), String> {
    state.pinned.write()
        .move_and_save(&from_id, &to_id, &state.paths.pinned_file)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn toggle_pin(
    app: AppHandle,
    state: State<'_, Arc<SharedState>>,
    id: String,
) -> Result<bool, String> {
    let mut pinned = state.pinned.write();
    let is_now_pinned = pinned.toggle(&id);
    pinned
        .save(&state.paths.pinned_file)
        .map_err(|e| e.to_string())?;
    let _ = app.emit("apps-reloaded", ());
    Ok(is_now_pinned)
}

#[tauri::command]
pub fn open_app_location(state: State<'_, Arc<SharedState>>, id: String) -> Result<(), String> {
    let target = state
        .apps
        .read()
        .iter()
        .find(|a| a.id == id)
        .and_then(|a| a.target.clone())
        .ok_or_else(|| "Для этого приложения (UWP/MSIX) нет прямого пути на диске".to_string())?;
    launch::open_file_location(Path::new(&target)).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn hide_launcher_window(app: AppHandle) {
    hide_launcher(&app);
}

#[tauri::command]
pub fn finish_launcher_hide(app: AppHandle, token: u32) {
    crate::windowing::finish_launcher_hide(&app, token);
}

fn read_theme(dir: &Path, name: &str) -> Option<String> {
    if name.is_empty() || Path::new(name).file_name()?.to_str()? != name {
        return None;
    }
    std::fs::read_to_string(dir.join(format!("{name}.css"))).ok()
}

fn resolve_theme_css(dir: &Path, cfg: &Config, module: &str) -> String {
    read_theme(dir, cfg.theme_for(module))
        .or_else(|| read_theme(dir, &cfg.window.theme))
        .unwrap_or_else(|| crate::THEME_DARK_MINIMAL.to_owned())
}

// Не читаем CSS на каждом нажатии Win. Учитываем возврат к общей теме,
// если пользователь удалил файл отдельной темы лаунчера.
pub(crate) fn launcher_theme<'a>(dir: &Path, cfg: &'a Config) -> &'a str {
    [cfg.theme_for("launcher"), cfg.window.theme.as_str()]
        .into_iter()
        .find(|&name| {
            Path::new(name).file_name().and_then(|s| s.to_str()) == Some(name)
                && dir.join(format!("{name}.css")).is_file()
        })
        .unwrap_or("dark-minimal")
}

fn fullscreen_launcher(dir: &Path, cfg: &Config) -> bool {
    launcher_theme(dir, cfg) == "aurora-launchpad"
}

#[tauri::command]
pub fn get_active_theme_css(
    window: tauri::WebviewWindow,
    state: State<'_, Arc<SharedState>>,
) -> String {
    let cfg = state.config.read().clone();
    resolve_theme_css(&state.paths.themes_dir, &cfg, window.label())
}

#[tauri::command]
pub fn get_profile_name() -> String {
    std::env::var("USERNAME")
        .ok()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "Пользователь".into())
}

fn theme_label(id: &str) -> String {
    if let Some(&(_, label, _)) = crate::BUILTIN_THEMES.iter().find(|t| t.0 == id) {
        return label.to_owned();
    }
    let mut capitalize = true;
    id.replace('-', " ").chars().map(|ch| {
        let next = if capitalize { ch.to_ascii_uppercase() } else { ch };
        capitalize = !ch.is_ascii_alphanumeric() && ch != '_';
        next
    }).collect()
}

#[tauri::command]
pub fn list_themes(state: State<'_, Arc<SharedState>>) -> Vec<ThemeInfo> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&state.paths.themes_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("css") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    let Some(css) = read_theme(&state.paths.themes_dir, stem) else {
                        continue;
                    };
                    out.push(ThemeInfo {
                        css,
                        id: stem.to_string(),
                        label: theme_label(stem),
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| a.label.cmp(&b.label));
    out
}

// Нажатие уже зарегистрированной комбинации приходит как WM_HOTKEY,
// минуя WebView. На время записи направляем его в открытые настройки.
#[derive(Default)]
pub struct ShortcutCapture(parking_lot::Mutex<Option<std::time::Instant>>);

impl ShortcutCapture {
    pub fn cancel(&self) {
        *self.0.lock() = None;
    }

    pub fn active(&self) -> bool {
        self.0.lock().is_some_and(|t| t.elapsed().as_secs() < 30)
    }
}

#[tauri::command]
pub fn capture_shortcut(window: tauri::WebviewWindow, state: State<'_, ShortcutCapture>, active: bool) {
    if window.label() == "settings" {
        *state.0.lock() = active.then(std::time::Instant::now);
    }
}

#[tauri::command]
pub fn check_shortcut(combo: String, state: State<'_, Arc<SharedState>>) -> Result<(), String> {
    use win_shell_core::hotkey::parse_hotkey;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS,
    };

    let key = parse_hotkey(&combo).map_err(|e| e.to_string())?;
    if parse_hotkey(&state.config.read().hotkey.combo).ok().as_ref() == Some(&key) {
        return Ok(());
    }
    // Проверяем до автосохранения, чтобы при конфликте оставить рабочую комбинацию.
    const CHECK_ID: i32 = 0x5753;
    unsafe {
        RegisterHotKey(HWND::default(), CHECK_ID, HOT_KEY_MODIFIERS(key.modifiers), key.vk)
            .map_err(|_| "Сочетание занято или зарезервировано Windows")?;
        UnregisterHotKey(HWND::default(), CHECK_ID).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub fn input_status(state: State<'_, Arc<SharedState>>) -> Result<win_shell_core::hotkey::InputStatus, String> {
    state.hotkey.read().as_ref().map(|hk| hk.status())
        .ok_or_else(|| "Служба горячих клавиш недоступна".into())
}

#[tauri::command]
pub async fn restart_input(state: State<'_, Arc<SharedState>>) -> Result<(), String> {
    let shared = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        shared.hotkey.read().as_ref().ok_or("Служба горячих клавиш недоступна")?
            .restart().map_err(|err| err.to_string())
    }).await.map_err(|err| err.to_string())?
}

#[tauri::command]
pub fn get_config(state: State<'_, Arc<SharedState>>) -> Config {
    let mut cfg = state.config.read().clone();
    cfg.general.autostart = is_autostart_enabled();
    cfg
}

pub fn reload_apps(app: &AppHandle, state: &Arc<SharedState>) {
    let cfg = state.config.read();
    if !cfg.launcher_enabled() {
        return;
    }
    let hide = cfg.general.hide_uninstallers;
    let large_icons = fullscreen_launcher(&state.paths.themes_dir, &cfg);
    let state = state.clone();
    let handle = app.clone();
    std::thread::spawn(move || {
        match win_shell_core::apps::index_windows_apps(&state.paths.icons_dir, hide, large_icons) {
            Ok(apps) => {
                let current = state.config.read();
                if current.launcher_enabled()
                    && current.general.hide_uninstallers == hide
                    && fullscreen_launcher(&state.paths.themes_dir, &current) == large_icons
                {
                    *state.apps.write() = apps;
                    let _ = handle.emit("apps-reloaded", ());
                }
            }
            Err(err) => log::error!("Ошибка индексации приложений: {err}"),
        }
    });
}

#[tauri::command]
pub fn save_config(
    app: AppHandle,
    state: State<'_, Arc<SharedState>>,
    new_config: Config,
) -> Result<(), String> {
    let old = state.config.read().clone();
    let enabled = new_config.launcher_enabled();
    let reindex = enabled
        && (!old.launcher_enabled()
            || old.general.hide_uninstallers != new_config.general.hide_uninstallers
            || fullscreen_launcher(&state.paths.themes_dir, &old)
                != fullscreen_launcher(&state.paths.themes_dir, &new_config));
    {
        let mut registry = state.modules.write();
        registry
            .apply_enabled(&new_config.modules)
            .map_err(|e| e.to_string())?;
        if let Err(err) = new_config.save(&state.paths.config_file) {
            registry
                .apply_enabled(&old.modules)
                .map_err(|e| format!("{err}. Ошибка отката: {e}"))?;
            return Err(err.to_string());
        }
        *state.config.write() = new_config.clone();
    }

    if !enabled {
        hide_launcher(&app);
        state.apps.write().clear();
    } else if reindex {
        reload_apps(&app, &state);
    }

    if let Ok(exe) = std::env::current_exe() {
        let _ = set_autostart(new_config.general.autostart, &exe);
    }

    *state.general_for_hotkey.write() = new_config.general.clone();

    if let Some(hk) = state.hotkey.read().as_ref() {
        let (combo, win, button) = new_config.launcher_bindings();
        hk.update(combo, win, button);
    }

    if let Some(win) = app.get_webview_window("launcher") {
        apply_dwm_style(&win, &state.paths.themes_dir, &new_config);
    }

    let _ = app.emit("theme-changed", ());
    let _ = app.emit("apps-reloaded", ());
    Ok(())
}

#[tauri::command]
pub fn get_modules(state: State<'_, Arc<SharedState>>) -> Vec<ModuleInfo> {
    state.modules.read().list_info()
}

#[tauri::command]
pub fn open_themes_folder(state: State<'_, Arc<SharedState>>) -> Result<(), String> {
    launch::open_folder(&state.paths.themes_dir).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn open_config_folder(state: State<'_, Arc<SharedState>>) -> Result<(), String> {
    launch::open_folder(&state.paths.config_dir).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_paths_info(state: State<'_, Arc<SharedState>>) -> serde_json::Value {
    serde_json::json!({
        "configDir": state.paths.config_dir.display().to_string(),
        "themesDir": state.paths.themes_dir.display().to_string(),
        "iconsDir": state.paths.icons_dir.display().to_string(),
        "appCount": state.apps.read().len(),
        "version": env!("CARGO_PKG_VERSION"),
        "changelog": include_str!("../../CHANGELOG.md"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_names_preserve_saved_ids_and_custom_labels() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/themes");
        for &(id, label, css) in crate::BUILTIN_THEMES {
            assert_eq!(theme_label(id), label);
            assert_eq!(read_theme(&dir, id).as_deref(), Some(css));
        }
        assert_eq!(theme_label("my-own-theme"), "My Own Theme");
    }

    #[test]
    fn start_graphite_can_be_selected_for_launcher_only() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/themes");
        let mut cfg = Config::default();
        cfg.window.theme = "glass-acrylic".into();
        cfg.module_themes
            .insert("launcher".into(), "start-graphite".into());
        assert_eq!(
            resolve_theme_css(&dir, &cfg, "launcher"),
            crate::THEME_START_GRAPHITE
        );
        assert_eq!(
            resolve_theme_css(&dir, &cfg, "other"),
            crate::THEME_GLASS_ACRYLIC
        );
    }

    #[test]
    fn missing_module_theme_falls_back_to_global_then_builtin() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/themes");
        let mut cfg = Config::default();
        cfg.window.theme = "glass-acrylic".into();
        cfg.module_themes
            .insert("launcher".into(), "catppuccin-mocha".into());
        assert_eq!(
            resolve_theme_css(&dir, &cfg, "launcher"),
            crate::THEME_CATPPUCCIN
        );
        cfg.module_themes
            .insert("launcher".into(), "missing".into());
        assert_eq!(
            resolve_theme_css(&dir, &cfg, "launcher"),
            crate::THEME_GLASS_ACRYLIC
        );
        cfg.window.theme = "missing".into();
        assert_eq!(
            resolve_theme_css(&dir, &cfg, "launcher"),
            crate::THEME_DARK_MINIMAL
        );
    }

    #[test]
    fn app_grid_themes_use_the_effective_launcher_layout() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/themes");
        let mut cfg = Config::default();
        cfg.window.theme = "aurora-launchpad".into();
        assert!(fullscreen_launcher(&dir, &cfg));
        assert_eq!(
            resolve_theme_css(&dir, &cfg, "launcher"),
            crate::THEME_AURORA_LAUNCHPAD
        );
        cfg.module_themes
            .insert("launcher".into(), "frost-panel".into());
        assert!(!fullscreen_launcher(&dir, &cfg));
        assert_eq!(
            resolve_theme_css(&dir, &cfg, "launcher"),
            crate::THEME_FROST_PANEL
        );
        cfg.module_themes
            .insert("launcher".into(), "frost-panel-dark".into());
        assert_eq!(launcher_theme(&dir, &cfg), "frost-panel-dark");
        assert_eq!(
            resolve_theme_css(&dir, &cfg, "launcher"),
            crate::THEME_FROST_DARK
        );
        cfg.module_themes
            .insert("launcher".into(), "missing".into());
        assert!(fullscreen_launcher(&dir, &cfg));
        cfg.window.theme = "dark-minimal".into();
        cfg.module_themes
            .insert("launcher".into(), "aurora-launchpad".into());
        assert!(fullscreen_launcher(&dir, &cfg));
    }
}
