use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModuleInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub implemented: bool,
    pub version: String,
}

#[derive(Debug, Clone)]
pub enum ShellEvent {
    LauncherToggle,
    LauncherShow,
    LauncherHide,
    AppsReloaded,
    ThemeChanged(String),
    ConfigChanged,
}

pub type EventListener = Arc<dyn Fn(&ShellEvent) + Send + Sync>;

#[derive(Default)]
pub struct EventBus {
    listeners: parking_lot::RwLock<Vec<EventListener>>,
}

impl EventBus {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn subscribe(&self, listener: EventListener) {
        self.listeners.write().push(listener);
    }

    pub fn emit(&self, event: ShellEvent) {
        let listeners = self.listeners.read().clone();
        for listener in listeners {
            listener(&event);
        }
    }
}

pub struct ModuleContext {
    pub events: Arc<EventBus>,
}

/// Базовый контракт для всех модулей оболочки (launcher, bar, osd, switcher, clipboard...).
pub trait Module: Send + Sync {
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    fn description(&self) -> &'static str;
    fn version(&self) -> &'static str {
        "0.1.0"
    }
    fn enabled_by_default(&self) -> bool {
        true
    }
    fn is_implemented(&self) -> bool {
        true
    }
    fn start(&mut self, _ctx: &ModuleContext) -> Result<()> {
        Ok(())
    }
    fn stop(&mut self) -> Result<()> {
        Ok(())
    }
    fn on_command(&mut self, _cmd: &str, _args: &[String]) -> Result<()> {
        Ok(())
    }
}

pub struct ModuleRegistry {
    modules: Vec<Box<dyn Module>>,
    states: HashMap<String, bool>,
    ctx: ModuleContext,
}

impl ModuleRegistry {
    pub fn new(events: Arc<EventBus>) -> Self {
        Self {
            modules: Vec::new(),
            states: HashMap::new(),
            ctx: ModuleContext { events },
        }
    }

    pub fn register(&mut self, module: Box<dyn Module>, configured: Option<bool>) {
        let id = module.id().to_string();
        let enabled =
            configured.unwrap_or_else(|| module.enabled_by_default()) && module.is_implemented();
        self.states.insert(id, enabled);
        self.modules.push(module);
    }

    pub fn start_enabled(&mut self) {
        for m in &mut self.modules {
            let enabled = self.states.get(m.id()).copied().unwrap_or(false);
            if enabled && m.is_implemented() {
                if let Err(err) = m.start(&self.ctx) {
                    log::error!("Ошибка запуска модуля '{}': {err}", m.id());
                }
            }
        }
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> Result<bool> {
        let Some(m) = self.modules.iter_mut().find(|m| m.id() == id) else {
            anyhow::bail!("Модуль '{id}' не найден");
        };
        if !m.is_implemented() {
            self.states.insert(id.to_string(), false);
            return Ok(false);
        }
        let current = self.states.get(id).copied().unwrap_or(false);
        if enabled && !current {
            m.start(&self.ctx)?;
        } else if !enabled && current {
            m.stop()?;
        }
        self.states.insert(id.to_string(), enabled);
        Ok(enabled)
    }

    pub fn apply_enabled(&mut self, configured: &HashMap<String, bool>) -> Result<()> {
        let wanted: Vec<_> = self
            .modules
            .iter()
            .filter(|m| m.is_implemented())
            .map(|m| {
                (
                    m.id(),
                    configured
                        .get(m.id())
                        .copied()
                        .unwrap_or_else(|| m.enabled_by_default()),
                )
            })
            .collect();
        let mut changed = Vec::new();
        for (id, enabled) in wanted {
            if self.states.get(id) == Some(&enabled) {
                continue;
            }
            if let Err(err) = self.set_enabled(id, enabled) {
                for (other, old) in changed.into_iter().rev() {
                    if let Err(rollback) = self.set_enabled(other, old) {
                        log::error!("Не удалось вернуть состояние {other}: {rollback}");
                    }
                }
                return Err(err);
            }
            changed.push((id, !enabled));
        }
        Ok(())
    }

    pub fn list_info(&self) -> Vec<ModuleInfo> {
        self.modules
            .iter()
            .map(|m| ModuleInfo {
                id: m.id().to_string(),
                name: m.name().to_string(),
                description: m.description().to_string(),
                enabled: self.states.get(m.id()).copied().unwrap_or(false),
                implemented: m.is_implemented(),
                version: m.version().to_string(),
            })
            .collect()
    }
}

/// Заглушка-слот для будущих модулей интерфейса, чтобы их было видно в настройках.
pub struct PlannedModule {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
}

impl Module for PlannedModule {
    fn id(&self) -> &'static str {
        self.id
    }
    fn name(&self) -> &'static str {
        self.name
    }
    fn description(&self) -> &'static str {
        self.description
    }
    fn enabled_by_default(&self) -> bool {
        false
    }
    fn is_implemented(&self) -> bool {
        false
    }
}

/// Встроенный активный модуль Wofi-подобного лаунчера.
pub struct LauncherModule;

impl Module for LauncherModule {
    fn id(&self) -> &'static str {
        "launcher"
    }
    fn name(&self) -> &'static str {
        "Лаунчер"
    }
    fn description(&self) -> &'static str {
        "Меню запуска программ с нечётким поиском, закреплёнными и командами."
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_enabled_skips_planned_and_restores_defaults() {
        let mut registry = ModuleRegistry::new(Arc::new(EventBus::new()));
        registry.register(Box::new(LauncherModule), None);
        registry.register(
            Box::new(PlannedModule {
                id: "bar",
                name: "Панель",
                description: "",
            }),
            None,
        );
        let config = HashMap::from([("launcher".into(), false), ("bar".into(), true)]);
        registry.apply_enabled(&config).unwrap();
        assert!(registry.list_info().iter().all(|m| !m.enabled));
        registry.apply_enabled(&HashMap::new()).unwrap();
        assert!(registry.list_info()[0].enabled);
        assert!(!registry.list_info()[1].enabled);
    }
}
