use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub general: GeneralConfig,
    pub hotkey: HotkeyConfig,
    pub window: WindowConfig,
    pub bar: BarConfig,
    pub modules: HashMap<String, bool>,
    /// Отсутствие записи означает наследование общей темы window.theme.
    pub module_themes: HashMap<String, String>,
}

impl Default for Config {
    fn default() -> Self {
        let mut modules = HashMap::new();
        modules.insert("launcher".to_string(), true);
        Self {
            general: GeneralConfig::default(),
            hotkey: HotkeyConfig::default(),
            window: WindowConfig::default(),
            bar: BarConfig::default(),
            modules,
            module_themes: HashMap::new(),
        }
    }
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Overflow {
    #[default]
    Compact,
    Move,
    Hide,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct BarConfig {
    pub order: Vec<String>,
    /// Distance from the chosen screen edge in logical pixels.
    pub offset: u32,
    pub right: bool,
    pub overflow: Overflow,
    pub all_monitors: bool,
    pub cpu: bool,
    pub ram: bool,
    pub gpu: bool,
    pub temperatures: bool,
    pub interval: u32,
}

impl Default for BarConfig {
    fn default() -> Self {
        Self {
            order: vec![],
            offset: 0,
            right: false,
            overflow: Overflow::Compact,
            all_monitors: false,
            cpu: true,
            ram: true,
            gpu: true,
            temperatures: false,
            interval: 1,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DisplayMode {
    All,
    Pinned,
}

impl Default for DisplayMode {
    fn default() -> Self {
        Self::All
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PinnedLayout {
    Grid,
    List,
}

impl Default for PinnedLayout {
    fn default() -> Self {
        Self::Grid
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub autostart: bool,
    pub autosave: bool,
    pub settings_animations: bool,
    pub show_pin_icon: bool,
    pub check_updates: bool,
    pub auto_update: bool,
    pub hide_in_fullscreen: bool,
    pub show_uwp_badge: bool,
    pub show_power_buttons: bool,
    pub display_mode: DisplayMode,
    pub pinned_layout: PinnedLayout,
    pub hide_uninstallers: bool,
    pub max_results: usize,
    pub process_blacklist: Vec<String>,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            autostart: false,
            autosave: false,
            settings_animations: true,
            show_pin_icon: true,
            check_updates: true,
            auto_update: false,
            hide_in_fullscreen: true,
            show_uwp_badge: true,
            show_power_buttons: true,
            display_mode: DisplayMode::All,
            pinned_layout: PinnedLayout::Grid,
            hide_uninstallers: true,
            max_results: 60,
            process_blacklist: vec![
                "cs2.exe".to_string(),
                "VALORANT-Win64-Shipping.exe".to_string(),
                "r5apex.exe".to_string(),
                "FortniteClient-Win64-Shipping.exe".to_string(),
                "dota2.exe".to_string(),
            ],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyConfig {
    pub combo: String,
    /// Обработка одиночной клавиши Win отдельным процессом.
    /// По умолчанию выключен ради максимальной совместимости с античитами.
    pub intercept_win_key: bool,
    /// Независимая обработка клика по кнопке «Пуск».
    pub intercept_start_button: bool,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            combo: "Alt+Space".to_string(),
            intercept_win_key: false,
            intercept_start_button: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WindowPosition {
    Center,
    Taskbar,
}

impl Default for WindowPosition {
    fn default() -> Self {
        Self::Center
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MonitorTarget {
    Cursor,
    Primary,
}

impl Default for MonitorTarget {
    fn default() -> Self {
        Self::Cursor
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Animation {
    None,
    Fade,
    Zoom,
    Bottom,
    Top,
    Left,
    Right,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowConfig {
    pub enter_animation: Animation,
    pub exit_animation: Animation,
    pub enter_animation_ms: u32,
    pub exit_animation_ms: u32,
    pub shadow_strength: u8,
    pub launchpad_scale: u8,
    pub position: WindowPosition,
    pub monitor: MonitorTarget,
    pub width: u32,
    pub max_height: u32,
    pub offset_y: i32,
    pub theme: String,
    pub backdrop: String, // "none" | "acrylic" | "mica"
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            enter_animation: Animation::Zoom,
            exit_animation: Animation::Fade,
            enter_animation_ms: 160,
            exit_animation_ms: 160,
            shadow_strength: 35,
            launchpad_scale: 75,
            position: WindowPosition::Center,
            monitor: MonitorTarget::Cursor,
            width: 660,
            max_height: 540,
            offset_y: 0,
            theme: "dark-minimal".to_string(),
            backdrop: "none".to_string(),
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            let cfg = Self::default();
            cfg.save(path)?;
            return Ok(cfg);
        }
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("Ошибка чтения конфига {}", path.display()))?;
        let mut data: toml::Table = toml::from_str(&raw)
            .with_context(|| format!("Ошибка разбора TOML в {}", path.display()))?;
        // Переносим общую длительность в памяти, не перезаписывая файл при запуске.
        if let Some(window) = data.get_mut("window").and_then(toml::Value::as_table_mut) {
            if let Some(ms) = window.remove("animation_ms") {
                window.entry("enter_animation_ms").or_insert_with(|| ms.clone());
                window.entry("exit_animation_ms").or_insert(ms);
            }
        }
        toml::Value::Table(data)
            .try_into()
            .with_context(|| format!("Ошибка разбора настроек в {}", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let raw = toml::to_string_pretty(self).context("Ошибка сериализации config.toml")?;
        std::fs::write(path, raw)
            .with_context(|| format!("Ошибка записи конфига {}", path.display()))?;
        Ok(())
    }

    pub fn is_module_enabled(&self, id: &str, default_enabled: bool) -> bool {
        self.modules.get(id).copied().unwrap_or(default_enabled)
    }

    pub fn launcher_enabled(&self) -> bool {
        self.is_module_enabled("launcher", true)
    }

    pub fn launcher_bindings(&self) -> (&str, bool, bool) {
        if !self.launcher_enabled() {
            return ("", false, false);
        }
        (
            &self.hotkey.combo,
            self.hotkey.intercept_win_key,
            self.hotkey.intercept_start_button,
        )
    }

    pub fn theme_for(&self, id: &str) -> &str {
        self.module_themes
            .get(id)
            .map(String::as_str)
            .filter(|name| !name.trim().is_empty())
            .unwrap_or(&self.window.theme)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PinnedList {
    pub ids: Vec<String>,
}

impl PinnedList {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let raw = serde_json::to_string_pretty(self)?;
        // При ошибке записи сохраняем предыдущий порядок на диске.
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, raw)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }

    pub fn contains(&self, id: &str) -> bool {
        self.ids.iter().any(|x| x == id)
    }

    pub fn toggle(&mut self, id: &str) -> bool {
        if let Some(pos) = self.ids.iter().position(|x| x == id) {
            self.ids.remove(pos);
            false
        } else {
            self.ids.push(id.to_string());
            true
        }
    }

    pub fn move_item(&mut self, from_id: &str, to_id: &str) {
        if from_id == to_id {
            return;
        }
        let Some(from_idx) = self.ids.iter().position(|x| x == from_id) else {
            return;
        };
        let Some(to_idx) = self.ids.iter().position(|x| x == to_id) else {
            return;
        };
        let item = self.ids.remove(from_idx);
        self.ids.insert(to_idx, item);
    }

    pub fn move_and_save(&mut self, from: &str, to: &str, path: &Path) -> Result<()> {
        anyhow::ensure!(self.contains(from) && self.contains(to), "Список закреплений изменился");
        if from == to {
            return Ok(());
        }
        let mut next = self.clone();
        next.move_item(from, to);
        next.save(path)?;
        *self = next;
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FrecencyEntry {
    pub count: u32,
    pub last_used: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FrecencyState {
    pub entries: HashMap<String, FrecencyEntry>,
}

impl FrecencyState {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let raw = serde_json::to_string_pretty(self)?;
        std::fs::write(path, raw)?;
        Ok(())
    }

    pub fn record(&mut self, id: &str) {
        let now = now_unix();
        let entry = self.entries.entry(id.to_string()).or_default();
        entry.count = entry.count.saturating_add(1);
        entry.last_used = now;
    }

    pub fn score(&self, id: &str) -> u32 {
        self.score_at(id, now_unix())
    }

    pub fn score_at(&self, id: &str, now: u64) -> u32 {
        let Some(entry) = self.entries.get(id) else {
            return 0;
        };
        let age_secs = now.saturating_sub(entry.last_used);
        let recency_bonus = if age_secs < 3600 {
            100
        } else if age_secs < 86_400 {
            60
        } else if age_secs < 7 * 86_400 {
            30
        } else if age_secs < 30 * 86_400 {
            10
        } else {
            0
        };
        entry.count.saturating_mul(10).saturating_add(recency_bonus)
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE_NAME: &str = "win-shell";

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn set_autostart(enabled: bool, exe_path: &Path) -> Result<()> {
    let subkey = to_wide(RUN_KEY);
    let value_name = to_wide(RUN_VALUE_NAME);
    unsafe {
        let mut hkey = HKEY::default();
        let status = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_WRITE,
            &mut hkey,
        );
        if status.is_err() {
            anyhow::bail!("Не удалось открыть HKCU\\{RUN_KEY}: {status:?}");
        }
        let res = if enabled {
            let cmd = format!("\"{}\"", exe_path.display());
            let wide_cmd = to_wide(&cmd);
            let bytes = std::slice::from_raw_parts(
                wide_cmd.as_ptr() as *const u8,
                wide_cmd.len() * std::mem::size_of::<u16>(),
            );
            RegSetValueExW(hkey, PCWSTR(value_name.as_ptr()), 0, REG_SZ, Some(bytes))
        } else {
            let del = RegDeleteValueW(hkey, PCWSTR(value_name.as_ptr()));
            if del.is_err() {
                // Значение может просто отсутствовать — это не ошибка.
                windows::Win32::Foundation::ERROR_SUCCESS
            } else {
                del
            }
        };
        let _ = RegCloseKey(hkey);
        if res.is_err() {
            anyhow::bail!("Ошибка изменения автозапуска в реестре: {res:?}");
        }
    }
    Ok(())
}

pub fn is_autostart_enabled() -> bool {
    let subkey = to_wide(RUN_KEY);
    let value_name = to_wide(RUN_VALUE_NAME);
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }
        let mut len = 0u32;
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(value_name.as_ptr()),
            None,
            None,
            None,
            Some(&mut len),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn interface_options_are_backward_compatible() {
        let mut cfg: Config = toml::from_str("[general]\nautostart = true").unwrap();
        assert!(!cfg.general.autosave);
        assert!(cfg.general.show_pin_icon && cfg.general.settings_animations);
        cfg.general.autosave = true;
        cfg.general.settings_animations = false;
        cfg.general.show_pin_icon = false;
        let loaded: Config = toml::from_str(&toml::to_string(&cfg).unwrap()).unwrap();
        assert!(loaded.general.autosave);
        assert!(!loaded.general.show_pin_icon && !loaded.general.settings_animations);
    }

    #[test]
    fn update_settings_are_backward_compatible() {
        let mut cfg: Config = toml::from_str("[general]\nautostart = false").unwrap();
        assert!(cfg.general.check_updates);
        assert!(!cfg.general.auto_update);
        for (check, auto) in [(false, false), (true, false), (true, true)] {
            cfg.general.check_updates = check;
            cfg.general.auto_update = auto;
            let saved = toml::to_string(&cfg).unwrap();
            let loaded: Config = toml::from_str(&saved).unwrap();
            assert_eq!(loaded.general.check_updates, check);
            assert_eq!(loaded.general.auto_update, auto);
        }
    }

    #[test]
    fn module_theme_inherits_and_survives_disable() {
        let mut cfg: Config = toml::from_str("[window]\ntheme = 'custom'").unwrap();
        assert_eq!(cfg.theme_for("launcher"), "custom");
        assert!(cfg.launcher_enabled());
        cfg.module_themes
            .insert("launcher".into(), "dark-minimal".into());
        cfg.window.theme = "glass-acrylic".into();
        cfg.modules.insert("launcher".into(), false);
        assert_eq!(cfg.launcher_bindings(), ("", false, false));
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        cfg.save(&path).unwrap();
        let mut loaded = Config::load(&path).unwrap();
        assert!(!loaded.launcher_enabled());
        loaded.modules.insert("launcher".into(), true);
        assert_eq!(loaded.launcher_bindings().0, "Alt+Space");
        assert_eq!(loaded.theme_for("launcher"), "dark-minimal");
        assert_eq!(loaded.theme_for("bar"), "glass-acrylic");
        loaded.module_themes.remove("launcher");
        assert_eq!(loaded.theme_for("launcher"), "glass-acrylic");
    }

    #[test]
    fn legacy_motion_duration_fills_only_missing_values() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let old = "[window]\nanimation_ms = 100\n";
        std::fs::write(&path, old).unwrap();
        let cfg = Config::load(&path).unwrap();
        assert_eq!(cfg.window.enter_animation_ms, 100);
        assert_eq!(cfg.window.exit_animation_ms, 100);
        assert_eq!(cfg.window.shadow_strength, 35);
        assert_eq!(cfg.window.launchpad_scale, 75);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
        std::fs::write(&path, format!("{old}exit_animation_ms = 220\n")).unwrap();
        let cfg = Config::load(&path).unwrap();
        assert_eq!(cfg.window.enter_animation_ms, 100);
        assert_eq!(cfg.window.exit_animation_ms, 220);
    }

    #[test]
    fn config_roundtrip_toml() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut cfg = Config::default();
        cfg.window.position = WindowPosition::Taskbar;
        cfg.window.width = 720;
        cfg.window.enter_animation = Animation::Left;
        cfg.window.exit_animation = Animation::None;
        cfg.window.enter_animation_ms = 270;
        cfg.window.exit_animation_ms = 110;
        cfg.window.shadow_strength = 0;
        cfg.window.launchpad_scale = 60;
        cfg.hotkey.combo = "Ctrl+Space".to_string();
        cfg.general.display_mode = DisplayMode::Pinned;
        cfg.general.pinned_layout = PinnedLayout::List;
        cfg.modules.insert("bar".into(), true);
        cfg.bar.overflow = Overflow::Move;
        cfg.bar.order = vec!["RAM".into(), "CPU".into()];
        cfg.bar.offset = 135;
        cfg.bar.right = true;
        cfg.bar.interval = 5;
        cfg.save(&path).unwrap();

        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded.window.position, WindowPosition::Taskbar);
        assert_eq!(loaded.window.width, 720);
        assert_eq!(loaded.window.enter_animation, Animation::Left);
        assert_eq!(loaded.window.exit_animation, Animation::None);
        assert_eq!(loaded.window.enter_animation_ms, 270);
        assert_eq!(loaded.window.exit_animation_ms, 110);
        assert_eq!(loaded.window.shadow_strength, 0);
        assert_eq!(loaded.window.launchpad_scale, 60);
        assert_eq!(loaded.hotkey.combo, "Ctrl+Space");
        assert!(!loaded.hotkey.intercept_win_key);
        assert!(loaded.general.show_power_buttons);
        assert_eq!(loaded.general.display_mode, DisplayMode::Pinned);
        assert_eq!(loaded.general.pinned_layout, PinnedLayout::List);
        assert!(loaded.is_module_enabled("bar", false));
        assert_eq!(loaded.bar, cfg.bar);
    }

    #[test]
    fn pin_order_survives_reload_in_both_directions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pinned.json");
        let mut pins = PinnedList::default();
        for id in ["a", "missing", "b", "c"] { pins.toggle(id); }
        pins.save(&path).unwrap();
        pins.move_and_save("a", "c", &path).unwrap();
        let mut loaded = PinnedList::load(&path);
        assert_eq!(loaded.ids, ["missing", "b", "c", "a"]);
        loaded.move_and_save("a", "b", &path).unwrap();
        assert_eq!(PinnedList::load(&path).ids, ["missing", "a", "b", "c"]);
        assert!(loaded.move_and_save("b", "unknown", &path).is_err());
        assert!(loaded.move_and_save("c", "a", &path.join("bad")).is_err());
        assert_eq!(loaded.ids, PinnedList::load(&path).ids);
    }

    #[test]
    fn pinned_toggle_and_move() {
        let mut pinned = PinnedList::default();
        assert!(pinned.toggle("a"));
        assert!(pinned.toggle("b"));
        assert!(pinned.toggle("c"));
        assert!(pinned.contains("b"));
        pinned.move_item("c", "a");
        assert_eq!(pinned.ids, vec!["c", "a", "b"]);
        assert!(!pinned.toggle("a"));
        assert_eq!(pinned.ids, vec!["c", "b"]);
    }

    #[test]
    fn frecency_scoring_prefers_recent_and_frequent() {
        let mut state = FrecencyState::default();
        let now = 1_800_000_000;
        state.entries.insert(
            "recent".into(),
            FrecencyEntry {
                count: 2,
                last_used: now - 300,
            },
        );
        state.entries.insert(
            "old".into(),
            FrecencyEntry {
                count: 2,
                last_used: now - 40 * 86_400,
            },
        );
        assert!(state.score_at("recent", now) > state.score_at("old", now));
    }
}
