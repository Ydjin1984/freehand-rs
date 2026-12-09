//! Настройки порта: доверие к папкам и запуск.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{atomic_write, home, StoreError};

/// Политика доверия к инструкциям проекта.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Trust {
    /// Читать `AGENTS.md`/`CLAUDE.md` и skills в любой папке запуска.
    #[default]
    Always,
    /// Не читать проектные инструкции без отдельного подтверждения.
    Ask,
}

/// Настройки в `config.json` каталога данных.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Политика доверия.
    #[serde(default)]
    pub trust: Trust,
    /// Просить повышение прав при запуске.
    #[serde(default)]
    pub elevate: bool,
    /// Последняя выбранная модель.
    #[serde(default)]
    pub model: Option<String>,
    /// Последний уровень reasoning.
    #[serde(default)]
    pub effort: Option<String>,
    /// Режим thinking.
    #[serde(default)]
    pub thinking: Option<bool>,
    /// Vim-режим.
    #[serde(default)]
    pub vim: Option<bool>,
    /// Захват мыши.
    #[serde(default)]
    pub mouse: Option<bool>,
    /// Цветное оформление.
    #[serde(default)]
    pub color: Option<bool>,
    /// Просить модель отчитываться о прогрессе (`progress_updates`).
    #[serde(default)]
    pub progress_updates: Option<bool>,
    /// Настройки сжатия контекста (`compaction` из оригинала).
    #[serde(default)]
    pub compaction: Option<serde_json::Value>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            trust: Trust::Always,
            elevate: false,
            model: None,
            effort: None,
            thinking: None,
            vim: None,
            mouse: None,
            color: None,
            progress_updates: None,
            compaction: None,
        }
    }
}

impl Config {
    /// Загрузить настройки из `FREEHAND_HOME`/`~/.freehand-rs`.
    pub fn load() -> Self {
        Self::load_from(&home())
    }

    /// Загрузить настройки из указанного каталога.
    pub fn load_from(root: &Path) -> Self {
        let path = root.join("config.json");
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Сохранить настройки атомарно.
    pub fn save(&self) -> Result<(), StoreError> {
        self.save_to(&home())
    }

    /// Сохранить настройки в указанный каталог.
    pub fn save_to(&self, root: &Path) -> Result<(), StoreError> {
        let text = serde_json::to_string_pretty(self)?;
        atomic_write(&root.join("config.json"), text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_trusts_every_folder() {
        assert_eq!(Config::default().trust, Trust::Always);
    }

    #[test]
    fn config_roundtrip() {
        let dir = std::env::temp_dir().join(format!("fh-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let config = Config {
            trust: Trust::Ask,
            elevate: false,
            ..Default::default()
        };
        config.save_to(&dir).expect("save");
        let loaded = Config::load_from(&dir);
        assert_eq!(loaded.trust, Trust::Ask);
        assert!(!loaded.elevate);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn last_state_is_kept_between_runs() {
        let dir = std::env::temp_dir().join(format!("fh-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let config = Config {
            trust: Trust::Always,
            elevate: false,
            model: Some("deepseek-flash".to_string()),
            effort: Some("high".to_string()),
            thinking: Some(true),
            vim: Some(true),
            mouse: Some(false),
            color: Some(false),
            progress_updates: Some(true),
            compaction: Some(serde_json::json!({ "enabled": true, "reserve_tokens": 8192 })),
        };
        config.save_to(&dir).expect("save");
        let loaded = Config::load_from(&dir);
        assert_eq!(loaded.model.as_deref(), Some("deepseek-flash"));
        assert_eq!(loaded.effort.as_deref(), Some("high"));
        assert_eq!(loaded.thinking, Some(true));
        assert_eq!(loaded.vim, Some(true));
        assert_eq!(loaded.mouse, Some(false));
        assert_eq!(loaded.color, Some(false));
        assert_eq!(
            loaded
                .compaction
                .as_ref()
                .and_then(|value| value.get("enabled")),
            Some(&serde_json::Value::Bool(true)),
            "настройки сжатия переживают запись и чтение"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_config_without_state_fields_still_loads() {
        let dir = std::env::temp_dir().join(format!("fh-old-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join("config.json"), r#"{"trust":"ask","elevate":true}"#)
            .expect("write");
        let loaded = Config::load_from(&dir);
        assert_eq!(loaded.trust, Trust::Ask);
        assert!(loaded.elevate);
        assert!(loaded.model.is_none());
        assert!(loaded.effort.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
