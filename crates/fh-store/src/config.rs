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
}

impl Default for Config {
    fn default() -> Self {
        Self {
            trust: Trust::Always,
            elevate: false,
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
        };
        config.save_to(&dir).expect("save");
        let loaded = Config::load_from(&dir);
        assert_eq!(loaded.trust, Trust::Ask);
        assert!(!loaded.elevate);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
