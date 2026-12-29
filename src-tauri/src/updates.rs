use crate::windowing::SharedState;
use parking_lot::Mutex;
use serde::Serialize;
use std::{sync::Arc, time::Duration};
use tauri::{Manager, State, WebviewWindow};
use tauri_plugin_updater::{Update, UpdaterExt};

#[derive(Default)]
pub struct Pending(Mutex<Option<Update>>);

#[derive(Serialize)]
pub struct Release {
    version: String,
    notes: String,
}

// Only the settings window can request installation. The webview never supplies
// an installer URL, a signature or a path to an executable.
#[tauri::command]
pub async fn check_update(
    window: WebviewWindow,
    pending: State<'_, Pending>,
) -> Result<Option<Release>, String> {
    if window.label() != "settings" {
        return Err("Откройте настройки приложения.".into());
    }
    pending.0.lock().take();
    let app = window.app_handle().clone();
    let updater = window
        .updater_builder()
        .timeout(Duration::from_secs(30))
        .on_before_exit(move || {
            let state = app.state::<Arc<SharedState>>();
            if let Some(hk) = state.hotkey.read().as_ref() {
                hk.stop();
            }
            app.cleanup_before_exit();
        })
        .build()
        .map_err(|e| e.to_string())?;
    let Some(update) = updater.check().await.map_err(|e| {
        log::warn!("Update check: {e}");
        "Не удалось проверить обновления. Проверьте подключение к GitHub."
    })?
    else {
        return Ok(None);
    };
    if !update
        .download_url
        .as_str()
        .starts_with("https://github.com/zlaer/win-shell/releases/download/")
    {
        return Err("Неизвестный источник обновления.".into());
    }
    let release = Release {
        version: update.version.clone(),
        notes: update.body.clone().unwrap_or_default(),
    };
    *pending.0.lock() = Some(update);
    Ok(Some(release))
}

#[tauri::command]
pub async fn install_update(
    window: WebviewWindow,
    pending: State<'_, Pending>,
    version: String,
) -> Result<(), String> {
    if window.label() != "settings" {
        return Err("Откройте настройки приложения.".into());
    }
    let update = pending
        .0
        .lock()
        .take()
        .filter(|u| u.version == version)
        .ok_or("Проверьте обновления ещё раз.")?;
    // Tauri verifies the minisign signature before launching NSIS.
    update
        .download_and_install(|_, _| {}, || {})
        .await
        .map_err(|e| {
            log::warn!("Update install: {e}");
            "Не удалось загрузить, проверить или установить обновление.".to_owned()
        })
}
