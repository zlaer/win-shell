use crate::apps::AppEntry;
use crate::config::{FrecencyState, PinnedList};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config as MatcherConfig, Matcher, Utf32Str};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchItem {
    pub app: AppEntry,
    pub pinned: bool,
    pub score: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemCommand {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub action: String,
}

pub fn builtin_commands() -> Vec<SystemCommand> {
    vec![
        SystemCommand {
            id: "cmd:settings".into(),
            title: "Настройки win-shell".into(),
            subtitle: "Открыть окно параметров, хоткеев и тем".into(),
            action: "settings".into(),
        },
        SystemCommand {
            id: "cmd:reload-apps".into(),
            title: "Обновить список приложений".into(),
            subtitle: "Пересканировать shell:AppsFolder и обновить кэш иконок".into(),
            action: "reload-apps".into(),
        },
        SystemCommand {
            id: "cmd:reload-theme".into(),
            title: "Перезагрузить тему".into(),
            subtitle: "Применить изменения в активном CSS-файле темы".into(),
            action: "reload-theme".into(),
        },
        SystemCommand {
            id: "cmd:open-config".into(),
            title: "Открыть папку конфигурации".into(),
            subtitle: "%AppData%\\win-shell (config.toml, themes)".into(),
            action: "open-config".into(),
        },
        SystemCommand {
            id: "cmd:lock".into(),
            title: "Блокировка экрана".into(),
            subtitle: "LockWorkStation".into(),
            action: "lock".into(),
        },
        SystemCommand {
            id: "cmd:sleep".into(),
            title: "Спящий режим".into(),
            subtitle: "Перевести компьютер в сон".into(),
            action: "sleep".into(),
        },
        SystemCommand {
            id: "cmd:restart".into(),
            title: "Перезагрузка".into(),
            subtitle: "Перезагрузить Windows".into(),
            action: "restart".into(),
        },
        SystemCommand {
            id: "cmd:shutdown".into(),
            title: "Выключение".into(),
            subtitle: "Завершить работу Windows".into(),
            action: "shutdown".into(),
        },
        SystemCommand {
            id: "cmd:quit".into(),
            title: "Выйти из win-shell".into(),
            subtitle: "Закрыть программу и убрать иконку из трея".into(),
            action: "quit".into(),
        },
    ]
}

pub fn filter_commands(query: &str) -> Vec<SystemCommand> {
    let all = builtin_commands();
    let q = query.trim();
    if q.is_empty() {
        return all;
    }
    let mut matcher = Matcher::new(MatcherConfig::DEFAULT);
    let pattern = Pattern::parse(q, CaseMatching::Ignore, Normalization::Smart);
    let mut buf = Vec::new();
    let mut scored: Vec<(u32, SystemCommand)> = all
        .into_iter()
        .filter_map(|cmd| {
            let haystack = format!("{} {}", cmd.title, cmd.subtitle);
            let score = pattern.score(Utf32Str::new(&haystack, &mut buf), &mut matcher)?;
            Some((score, cmd))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0));
    scored.into_iter().map(|(_, c)| c).collect()
}

pub fn query_apps(
    apps: &[AppEntry],
    query: &str,
    pinned: &PinnedList,
    frecency: &FrecencyState,
    max_results: usize,
) -> (Vec<SearchItem>, Vec<SearchItem>) {
    let q = query.trim();
    if q.is_empty() {
        let mut pinned_items = Vec::new();
        for pin_id in &pinned.ids {
            if let Some(app) = apps.iter().find(|a| &a.id == pin_id) {
                pinned_items.push(SearchItem {
                    app: app.clone(),
                    pinned: true,
                    score: frecency.score(&app.id),
                });
            }
        }

        let mut all_items: Vec<SearchItem> = apps
            .iter()
            .map(|app| SearchItem {
                app: app.clone(),
                pinned: pinned.contains(&app.id),
                score: frecency.score(&app.id),
            })
            .collect();

        all_items.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.app.name.to_lowercase().cmp(&b.app.name.to_lowercase()))
        });
        if max_results > 0 && all_items.len() > max_results {
            all_items.truncate(max_results);
        }
        return (pinned_items, all_items);
    }

    let mut matcher = Matcher::new(MatcherConfig::DEFAULT);
    let pattern = Pattern::parse(q, CaseMatching::Ignore, Normalization::Smart);
    let mut buf = Vec::new();

    let mut results: Vec<SearchItem> = apps
        .iter()
        .filter_map(|app| {
            let mut best = pattern.score(Utf32Str::new(&app.name, &mut buf), &mut matcher);
            if let Some(target) = &app.target {
                let target_score = pattern
                    .score(Utf32Str::new(target, &mut buf), &mut matcher)
                    .map(|s| s / 2);
                best = best.max(target_score);
            }
            let base_score = best?;
            let is_pinned = pinned.contains(&app.id);
            let boost = frecency.score(&app.id).min(200) + if is_pinned { 40 } else { 0 };
            Some(SearchItem {
                app: app.clone(),
                pinned: is_pinned,
                score: base_score.saturating_add(boost),
            })
        })
        .collect();

    results.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.app.name.to_lowercase().cmp(&b.app.name.to_lowercase()))
    });
    if max_results > 0 && results.len() > max_results {
        results.truncate(max_results);
    }
    (Vec::new(), results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::AppKind;

    fn sample_app(id: &str, name: &str) -> AppEntry {
        AppEntry {
            id: id.into(),
            name: name.into(),
            aumid: id.into(),
            target: None,
            kind: AppKind::Win32,
            icon_key: None,
        }
    }

    #[test]
    fn empty_query_returns_pinned_and_sorted_apps() {
        let apps = vec![
            sample_app("1", "Zebra"),
            sample_app("2", "Alpha"),
            sample_app("3", "Калькулятор"),
        ];
        let mut pinned = PinnedList::default();
        pinned.toggle("3");
        let frecency = FrecencyState::default();
        let (pins, all) = query_apps(&apps, "", &pinned, &frecency, 50);
        assert_eq!(pins.len(), 1);
        assert_eq!(pins[0].app.name, "Калькулятор");
        assert_eq!(all[0].app.name, "Alpha");
    }

    #[test]
    fn fuzzy_query_supports_cyrillic() {
        let apps = vec![
            sample_app("1", "Проводник"),
            sample_app("2", "Калькулятор"),
            sample_app("3", "Visual Studio Code"),
        ];
        let pinned = PinnedList::default();
        let frecency = FrecencyState::default();
        let (_, all) = query_apps(&apps, "калк", &pinned, &frecency, 50);
        assert!(!all.is_empty());
        assert_eq!(all[0].app.name, "Калькулятор");
    }
}
