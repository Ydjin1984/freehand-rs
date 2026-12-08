//! Локальные API-ключи по провайдерам (auth.json).

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{atomic_write, StoreError};

#[derive(Debug, Default, Serialize, Deserialize)]
struct AuthFile {
    #[serde(default)]
    providers: BTreeMap<String, String>,
}

/// Хранилище ключей.
pub struct AuthStore {
    path: PathBuf,
}

impl Default for AuthStore {
    fn default() -> Self {
        Self::new()
    }
}

impl AuthStore {
    /// Хранилище в каталоге данных порта.
    pub fn new() -> Self {
        Self::with_home(crate::home())
    }

    /// Хранилище в явном каталоге.
    pub fn with_home(home: impl Into<PathBuf>) -> Self {
        Self {
            path: home.into().join("auth.json"),
        }
    }

    /// Ключ провайдера.
    pub fn get(&self, provider: &str) -> Option<String> {
        self.read()
            .providers
            .get(provider)
            .filter(|key| !key.trim().is_empty())
            .cloned()
    }

    /// Имена провайдеров с ключами.
    pub fn providers(&self) -> Vec<String> {
        self.read().providers.into_keys().collect()
    }

    /// Сохранить ключ.
    pub fn set(&self, provider: &str, key: &str) -> Result<(), StoreError> {
        let mut file = self.read();
        file.providers.insert(provider.to_string(), key.to_string());
        self.write(&file)
    }

    /// Удалить ключ.
    pub fn remove(&self, provider: &str) -> Result<(), StoreError> {
        let mut file = self.read();
        file.providers.remove(provider);
        self.write(&file)
    }

    fn read(&self) -> AuthFile {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn write(&self, file: &AuthFile) -> Result<(), StoreError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(file)?;
        atomic_write(&self.path, text.as_bytes())
    }
}
