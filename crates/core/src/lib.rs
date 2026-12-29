pub mod apps;
pub mod calc;
pub mod config;
pub mod explorer_mod;
pub mod guard;
pub mod hotkey;
pub mod ipc;
pub mod launch;
pub mod module;
pub mod search;

use anyhow::{Context, Result};
use std::path::PathBuf;

pub const APP_NAME: &str = "win-shell";

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub themes_dir: PathBuf,
    pub data_dir: PathBuf,
    pub icons_dir: PathBuf,
    pub config_file: PathBuf,
    pub pinned_file: PathBuf,
    pub state_file: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Result<Self> {
        let config_root = dirs::config_dir()
            .context("Не удалось определить %AppData%")?
            .join(APP_NAME);
        let local_root = dirs::data_local_dir()
            .context("Не удалось определить %LocalAppData%")?
            .join(APP_NAME);

        let paths = Self {
            themes_dir: config_root.join("themes"),
            config_file: config_root.join("config.toml"),
            pinned_file: config_root.join("pinned.json"),
            config_dir: config_root,
            icons_dir: local_root.join("icons"),
            state_file: local_root.join("state.json"),
            data_dir: local_root,
        };
        paths.ensure_dirs()?;
        Ok(paths)
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        std::fs::create_dir_all(&self.config_dir)?;
        std::fs::create_dir_all(&self.themes_dir)?;
        std::fs::create_dir_all(&self.data_dir)?;
        std::fs::create_dir_all(&self.icons_dir)?;
        Ok(())
    }
}
