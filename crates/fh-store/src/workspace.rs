//! Рабочие конфиги в корне проекта: models.json, default-model.json, settings.json, mcp.json.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;
use serde_json::Value;

/// Цены модели за миллион токенов.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct Pricing {
    /// Вход.
    #[serde(default)]
    pub input: f64,
    /// Выход.
    #[serde(default)]
    pub output: f64,
    /// Вход из кэша.
    #[serde(default, rename = "cacheRead")]
    pub cache_read: f64,
}

impl Pricing {
    /// Стоимость запроса в долларах.
    pub fn cost(&self, input: u64, output: u64, cached: u64) -> f64 {
        let fresh = input.saturating_sub(cached) as f64 * self.input;
        let cached = cached as f64 * self.cache_read;
        let output = output as f64 * self.output;
        (fresh + cached + output) / 1_000_000.0
    }
}

/// Совместимость провайдера или модели с API (блок `compat` в models.json).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Compat {
    /// API принимает роль `developer`; иначе роль остаётся `system`.
    #[serde(default, rename = "supportsDeveloperRole")]
    pub supports_developer_role: Option<bool>,
    /// API принимает `reasoning_effort` в теле запроса.
    #[serde(default, rename = "supportsReasoningEffort")]
    pub supports_reasoning_effort: Option<bool>,
    /// Формат thinking для локальных моделей (`qwen-chat-template` и подобные).
    #[serde(default, rename = "thinkingFormat")]
    pub thinking_format: Option<String>,
    /// Просить adaptive thinking у Anthropic-совместимых прокси.
    #[serde(default, rename = "forceAdaptiveThinking")]
    pub force_adaptive_thinking: Option<bool>,
}

/// Описание модели из models.json.
#[derive(Debug, Clone, Deserialize)]
pub struct ModelInfo {
    /// Идентификатор.
    pub id: String,
    /// Отображаемое имя.
    #[serde(default)]
    pub name: Option<String>,
    /// Поддерживает reasoning.
    #[serde(default)]
    pub reasoning: Option<bool>,
    /// Окно контекста.
    #[serde(default, rename = "contextWindow")]
    pub context_window: Option<u64>,
    /// Максимум выходных токенов.
    #[serde(default, rename = "maxTokens")]
    pub max_tokens: Option<u64>,
    /// Типы входа.
    #[serde(default)]
    pub input: Vec<String>,
    /// Цены за миллион токенов.
    #[serde(default)]
    pub pricing: Option<Pricing>,
    /// Совместимость модели (важнее совместимости провайдера).
    #[serde(default)]
    pub compat: Option<Compat>,
}

/// Провайдер из models.json.
#[derive(Clone, Deserialize)]
pub struct ProviderConfig {
    /// Имя.
    #[serde(default)]
    pub name: Option<String>,
    /// Корень API.
    #[serde(default, rename = "baseUrl")]
    pub base_url: Option<String>,
    /// Тип API.
    #[serde(default)]
    pub api: Option<String>,
    /// Ключ (локальный файл, не коммитится).
    #[serde(default, rename = "apiKey")]
    pub api_key: Option<String>,
    /// Совместимость всех моделей провайдера.
    #[serde(default)]
    pub compat: Option<Compat>,
    /// Модели.
    #[serde(default)]
    pub models: Vec<ModelInfo>,
}

/// models.json.
#[derive(Default, Deserialize)]
struct ModelsFile {
    #[serde(default)]
    providers: BTreeMap<String, ProviderConfig>,
}

/// default-model.json.
#[derive(Default, Deserialize)]
struct DefaultFile {
    #[serde(default, rename = "defaultModel")]
    default_model: Option<DefaultModel>,
    /// Резервные модели на случай, когда основной провайдер недоступен.
    #[serde(default)]
    fallback: Vec<String>,
}

/// Выбранная по умолчанию модель.
#[derive(Clone, Deserialize)]
pub struct DefaultModel {
    /// Провайдер.
    #[serde(default)]
    pub provider: Option<String>,
    /// Модель.
    #[serde(default)]
    pub model: Option<String>,
    /// Корень API.
    #[serde(default, rename = "baseUrl")]
    pub base_url: Option<String>,
    /// Тип API.
    #[serde(default)]
    pub api: Option<String>,
    /// Ключ.
    #[serde(default, rename = "apiKey")]
    pub api_key: Option<String>,
    /// Окно контекста.
    #[serde(default, rename = "contextWindow")]
    pub context_window: Option<u64>,
    /// Максимум выходных токенов.
    #[serde(default, rename = "maxTokens")]
    pub max_tokens: Option<u64>,
    /// Цены за миллион токенов.
    #[serde(default)]
    pub pricing: Option<Pricing>,
    /// Совместимость выбранной по умолчанию модели (важнее описания провайдера).
    #[serde(default)]
    pub compat: Option<Compat>,
}

/// settings.json.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Settings {
    /// Разрешённые модели (glob-префиксы).
    #[serde(default, rename = "enabledModels")]
    pub enabled_models: Vec<String>,
    /// Уровни reasoning по модели.
    #[serde(default, rename = "modelThinkingLevels")]
    pub thinking_levels: BTreeMap<String, String>,
}

/// MCP-сервер из mcp.json (без заголовков и секретов).
#[derive(Debug, Clone)]
pub struct McpServer {
    /// Имя.
    pub name: String,
    /// URL (для HTTP).
    pub url: Option<String>,
    /// Описание.
    pub description: Option<String>,
    /// Заголовки; значения могут содержать переменные окружения.
    pub headers: BTreeMap<String, String>,
    /// Команда stdio-сервера.
    pub command: Option<String>,
    /// Аргументы команды.
    pub args: Vec<String>,
    /// Переменные окружения команды.
    pub env: BTreeMap<String, String>,
    /// Держать stdio-сервер живым между вызовами (persistent).
    pub persistent: bool,
}

/// Рабочая конфигурация проекта.
#[derive(Clone, Default)]
pub struct Workspace {
    /// Провайдеры и модели.
    pub providers: BTreeMap<String, ProviderConfig>,
    /// Модель по умолчанию.
    pub default: Option<DefaultModel>,
    /// Резервные модели (`provider/model` или имя модели) на случай 5xx и сетевых сбоев.
    pub fallback: Vec<String>,
    /// Настройки.
    pub settings: Settings,
    /// MCP-серверы.
    pub mcp: Vec<McpServer>,
}

/// Результат выбора модели/ключа.
#[derive(Clone)]
pub struct Resolved {
    /// Провайдер.
    pub provider: String,
    /// Модель.
    pub model: String,
    /// Корень API.
    pub base_url: String,
    /// Тип API.
    pub api: String,
    /// Ключ.
    pub api_key: Option<String>,
    /// Окно контекста.
    pub context_window: Option<u64>,
    /// Цены за миллион токенов.
    pub pricing: Option<Pricing>,
    /// Отправлять ли `reasoning_effort`: `false`, если провайдер его не принимает.
    pub reasoning_effort: bool,
}

impl Workspace {
    /// Найти корень с конфигами вверх по дереву; иначе — домашний каталог данных.
    ///
    /// Домашний путь нужен, чтобы `free` запускался из любого каталога, а не
    /// только из папки проекта: настройки лежат в `~/.freehand-rs`.
    pub fn discover(start: &Path) -> Self {
        Self::discover_with_home(start, &crate::home())
    }

    /// То же, но домашний каталог задан явно — так проверяется запасной путь.
    pub fn discover_with_home(start: &Path, home: &Path) -> Self {
        let mut current = start.to_path_buf();
        loop {
            if current.join("models.json").is_file() || current.join("default-model.json").is_file()
            {
                return Self::load(&current);
            }
            if !current.pop() {
                break;
            }
        }
        if home.join("models.json").is_file() || home.join("default-model.json").is_file() {
            return Self::load(home);
        }
        Self::load(start)
    }

    /// Загрузить файлы из корня проекта. Отсутствующие файлы — пустые значения.
    pub fn load(root: &Path) -> Self {
        let models: ModelsFile = read_json(&root.join("models.json")).unwrap_or_default();
        let default_file = read_json::<DefaultFile>(&root.join("default-model.json")).ok();
        let default = default_file
            .as_ref()
            .and_then(|file| file.default_model.clone())
            .or_else(|| read_lenient_default(&root.join("model-config.json")));
        let fallback = default_file.map(|file| file.fallback).unwrap_or_default();
        let settings: Settings = read_json(&root.join("settings.json")).unwrap_or_default();
        let mut mcp = read_mcp(&root.join("mcp.json"));
        // Серверы из домашнего конфига (mcp_servers), как в оригинале;
        // проектный mcp.json важнее одноимённого домашнего.
        for server in home_mcp() {
            if !mcp.iter().any(|known| known.name == server.name) {
                mcp.push(server);
            }
        }
        Self {
            providers: models.providers,
            default,
            fallback,
            settings,
            mcp,
        }
    }

    /// Резервные модели по порядку: `provider/model` или полное имя модели.
    #[must_use]
    pub fn fallbacks(&self) -> Vec<Resolved> {
        let mut out: Vec<Resolved> = Vec::new();
        for entry in &self.fallback {
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            let model = match entry.split_once('/') {
                Some((provider, rest)) if self.providers.contains_key(provider) => rest,
                _ => entry,
            };
            if let Some(resolved) = self.resolve(Some(model), None, None) {
                if !out.iter().any(|known| known.model == resolved.model) {
                    out.push(resolved);
                }
            }
        }
        out
    }

    /// Разрешённые модели с учётом settings.enabledModels.
    pub fn enabled(&self) -> Vec<(&str, &ProviderConfig, &ModelInfo)> {
        let mut out = Vec::new();
        for (provider_id, provider) in &self.providers {
            for model in &provider.models {
                let full = format!("{provider_id}/{}", model.id);
                if self.settings.enabled_models.is_empty()
                    || self
                        .settings
                        .enabled_models
                        .iter()
                        .any(|pattern| glob_match(pattern, &full))
                {
                    out.push((provider_id.as_str(), provider, model));
                }
            }
        }
        out
    }

    /// Выбрать модель: CLI > env > default-model > первая из models.json.
    pub fn resolve(
        &self,
        model: Option<&str>,
        base_url: Option<&str>,
        key_env: Option<&str>,
    ) -> Option<Resolved> {
        let default = self.default.as_ref();
        let mut provider_id = default.and_then(|d| d.provider.clone());
        let mut model_id = model
            .map(str::to_string)
            .or_else(|| default.and_then(|d| d.model.clone()))
            .or_else(|| std::env::var("FREEHAND_MODEL").ok());

        if model_id.is_none() {
            if let Some(first) = self.enabled().into_iter().next() {
                provider_id = Some(first.0.to_string());
                model_id = Some(first.2.id.clone());
            }
        }
        let model_id = model_id.unwrap_or_else(|| "gpt-4o-mini".to_string());

        let explicit_model = model.is_some() || std::env::var("FREEHAND_MODEL").is_ok();
        // Одна и та же модель бывает у нескольких провайдеров (локальный сервер и прокси
        // к нему): провайдер из default-model важнее алфавитного порядка provider'ов.
        let by_model = provider_id
            .as_deref()
            .and_then(|id| self.providers.get(id).map(|provider| (id, provider)))
            .filter(|(_, provider)| provider.models.iter().any(|item| item.id == model_id))
            .map(|(id, provider)| (id.to_string(), provider.clone()))
            .or_else(|| {
                self.providers
                    .iter()
                    .find(|(_, provider)| provider.models.iter().any(|item| item.id == model_id))
                    .map(|(id, provider)| (id.clone(), provider.clone()))
            });
        let (mut provider_id, mut provider) = if explicit_model {
            match &by_model {
                Some((id, provider)) => (Some(id.clone()), Some(provider.clone())),
                None => (provider_id, None),
            }
        } else {
            (
                provider_id.clone(),
                provider_id
                    .as_ref()
                    .and_then(|id| self.providers.get(id))
                    .cloned(),
            )
        };
        if provider.is_none() {
            if let Some((id, found)) = by_model {
                provider_id = Some(id);
                provider = Some(found);
            }
        }

        // Запись default-model.json описывает модель по умолчанию: её
        // соединение относится только к ней. Для другой модели провайдер
        // берётся из каталога — вместе с baseUrl, api и ключом; иначе запрос
        // уходит на чужой шлюз (в оригинале — model_changes при смене модели).
        let chosen = provider
            .as_ref()
            .and_then(|p| p.models.iter().find(|m| m.id == model_id));
        let same_as_default = default
            .and_then(|d| d.model.as_deref())
            .is_some_and(|name| name == model_id.as_str());

        let base = base_url
            .map(str::to_string)
            .or_else(|| {
                default
                    .and_then(|d| d.base_url.clone())
                    .filter(|_| same_as_default)
            })
            .or_else(|| provider.as_ref().and_then(|p| p.base_url.clone()))
            .or_else(|| default.and_then(|d| d.base_url.clone()))
            .or_else(|| std::env::var("FREEHAND_API_BASE").ok())
            .or_else(|| std::env::var("OPENAI_CHAT_API_BASE").ok())?;

        let api = default
            .and_then(|d| d.api.clone())
            .filter(|_| same_as_default)
            .or_else(|| provider.as_ref().and_then(|p| p.api.clone()))
            .or_else(|| default.and_then(|d| d.api.clone()))
            .unwrap_or_else(|| "openai-completions".to_string());

        let key = key_env
            .and_then(|name| std::env::var(name).ok())
            .filter(|key| !key.trim().is_empty())
            .or_else(|| {
                provider_id
                    .as_deref()
                    .and_then(|id| crate::AuthStore::new().get(id))
            })
            .or_else(|| {
                default
                    .and_then(|d| d.api_key.clone())
                    .filter(|_| same_as_default)
            })
            .or_else(|| provider.as_ref().and_then(|p| p.api_key.clone()))
            .or_else(|| default.and_then(|d| d.api_key.clone()));

        // Окно и цены — свойства самой модели: у каждой свои.
        let context_window = if same_as_default {
            default
                .and_then(|d| d.context_window)
                .or_else(|| chosen.and_then(|m| m.context_window))
        } else {
            chosen.and_then(|m| m.context_window)
        };
        let pricing = if same_as_default {
            default
                .and_then(|d| d.pricing)
                .or_else(|| chosen.and_then(|m| m.pricing))
        } else {
            chosen.and_then(|m| m.pricing)
        };
        // Порядок важности: default-model, затем модель, затем провайдер.
        let compat = default
            .and_then(|d| d.compat.as_ref())
            .or_else(|| chosen.and_then(|m| m.compat.as_ref()))
            .or_else(|| provider.as_ref().and_then(|p| p.compat.as_ref()));
        // Модель без reasoning (локальные llama.cpp) не принимает reasoning_effort:
        // с ним прокси отвечает 400 и клиент видит пустой ответ.
        let reasoning_effort = compat
            .and_then(|c| c.supports_reasoning_effort)
            .or_else(|| chosen.and_then(|m| m.reasoning))
            .unwrap_or(true);

        Some(Resolved {
            provider: provider_id.unwrap_or_else(|| "davinchi".to_string()),
            model: model_id,
            base_url: base,
            api,
            api_key: key,
            context_window,
            pricing,
            reasoning_effort,
        })
    }

    /// Есть ли модель в каталоге.
    pub fn has_model(&self, model: &str) -> bool {
        self.providers
            .values()
            .any(|provider| provider.models.iter().any(|item| item.id == model))
    }
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, serde_json::Error> {
    let text = std::fs::read_to_string(path).map_err(serde_json::Error::io)?;
    let start = text.find('{').unwrap_or(0);
    serde_json::from_str(&text[start..])
}

fn read_lenient_default(path: &Path) -> Option<DefaultModel> {
    let text = std::fs::read_to_string(path).ok()?;
    let start = text.find('{')?;
    let value: Value = serde_json::from_str(&text[start..]).ok()?;
    let default = value.get("defaultModel")?;
    serde_json::from_value::<DefaultModel>(default.clone()).ok()
}

/// MCP-серверы из домашнего config.json (mcp_servers).
fn home_mcp() -> Vec<McpServer> {
    let path = crate::home().join("config.json");
    read_mcp_entries(&path, "mcp_servers")
}

fn read_mcp(path: &Path) -> Vec<McpServer> {
    read_mcp_entries(path, "mcpServers")
}

fn read_mcp_entries(path: &Path, key: &str) -> Vec<McpServer> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let Some(servers) = value.get(key).and_then(Value::as_object) else {
        return Vec::new();
    };
    servers
        .iter()
        .map(|(name, server)| McpServer {
            name: name.clone(),
            url: server
                .get("url")
                .and_then(Value::as_str)
                .map(str::to_string),
            description: server
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_string),
            persistent: server
                .get("persistent")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            headers: server
                .get("headers")
                .and_then(Value::as_object)
                .map(|headers| {
                    headers
                        .iter()
                        .filter_map(|(key, value)| {
                            value.as_str().map(|value| (key.clone(), value.to_string()))
                        })
                        .collect()
                })
                .unwrap_or_default(),
            command: server
                .get("command")
                .and_then(Value::as_str)
                .map(str::to_string),
            args: server
                .get("args")
                .and_then(Value::as_array)
                .map(|args| {
                    args.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            env: server
                .get("env")
                .and_then(Value::as_object)
                .map(|env| {
                    env.iter()
                        .filter_map(|(key, value)| {
                            value.as_str().map(|value| (key.clone(), value.to_string()))
                        })
                        .collect()
                })
                .unwrap_or_default(),
        })
        .collect()
}

fn glob_match(pattern: &str, value: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    match pattern.strip_suffix('*') {
        Some(prefix) => value.starts_with(prefix),
        None => pattern == value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_servers_from_the_home_key() {
        let dir = temp("home-mcp");
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            r#"{"mcp_servers":{"home":{"url":"http://127.0.0.1:1/mcp"}}}"#,
        )
        .expect("write");
        let servers = read_mcp_entries(&path, "mcp_servers");
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].name, "home");
        assert_eq!(servers[0].url.as_deref(), Some("http://127.0.0.1:1/mcp"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("fh-workspace-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        dir
    }

    #[test]
    fn loads_models_and_default() {
        let dir = temp("models");
        std::fs::write(
            dir.join("models.json"),
            r#"{"providers":{"p":{"baseUrl":"http://x/v1","api":"openai-completions","apiKey":"k","models":[{"id":"m","contextWindow":100}]}}}"#,
        )
        .expect("models");
        std::fs::write(
            dir.join("default-model.json"),
            r#"{"defaultModel":{"provider":"p","model":"m"}}"#,
        )
        .expect("default");
        let workspace = Workspace::load(&dir);
        let resolved = workspace.resolve(None, None, None).expect("resolve");
        assert_eq!(resolved.model, "m");
        assert_eq!(resolved.base_url, "http://x/v1");
        assert_eq!(resolved.api_key.as_deref(), Some("k"));
        assert_eq!(resolved.context_window, Some(100));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chosen_model_uses_its_own_connection() {
        let dir = temp("connection");
        std::fs::write(
            dir.join("models.json"),
            r#"{"providers":{
                "gateway":{"baseUrl":"http://127.0.0.1:8091/v1","api":"openai-completions","apiKey":"k-gateway",
                    "models":[{"id":"home-model","contextWindow":262144}]},
                "remote":{"baseUrl":"https://api.example/anthropic","api":"anthropic-messages","apiKey":"k-remote",
                    "models":[{"id":"remote-model","contextWindow":1000000}]}
            }}"#,
        )
        .expect("models");
        std::fs::write(
            dir.join("default-model.json"),
            r#"{"defaultModel":{"provider":"gateway","model":"home-model","baseUrl":"http://127.0.0.1:8091/v1",
                "api":"openai-completions","apiKey":"k-gateway","contextWindow":262144}}"#,
        )
        .expect("default");
        let workspace = Workspace::load(&dir);
        // Модель по умолчанию — как записано в default-model.json.
        let home = workspace.resolve(None, None, None).expect("default");
        assert_eq!(home.base_url, "http://127.0.0.1:8091/v1");
        assert_eq!(home.api, "openai-completions");
        // Смена модели переводит запрос на её собственный провайдер.
        let remote = workspace
            .resolve(Some("remote-model"), None, None)
            .expect("remote");
        assert_eq!(remote.provider, "remote");
        assert_eq!(remote.base_url, "https://api.example/anthropic");
        assert_eq!(remote.api, "anthropic-messages");
        assert_eq!(remote.api_key.as_deref(), Some("k-remote"));
        assert_eq!(remote.context_window, Some(1_000_000));
        // Явный --api-base по-прежнему важнее каталога.
        let forced = workspace
            .resolve(Some("remote-model"), Some("http://127.0.0.1:7777/v1"), None)
            .expect("forced");
        assert_eq!(forced.base_url, "http://127.0.0.1:7777/v1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chosen_model_keeps_its_own_window_and_prices() {
        let dir = temp("switch");
        std::fs::write(
            dir.join("models.json"),
            r#"{"providers":{"p":{"baseUrl":"http://x/v1","api":"openai-completions","apiKey":"k","models":[
                {"id":"small","contextWindow":262144,"pricing":{"input":1.0,"output":2.0}},
                {"id":"large","contextWindow":1000000,"pricing":{"input":0.5,"output":1.5}}
            ]}}}"#,
        )
        .expect("models");
        std::fs::write(
            dir.join("default-model.json"),
            r#"{"defaultModel":{"provider":"p","model":"small","contextWindow":262144,
                "pricing":{"input":1.0,"output":2.0}}}"#,
        )
        .expect("default");
        let workspace = Workspace::load(&dir);
        // Модель по умолчанию — как записано в default-model.json.
        let home = workspace.resolve(None, None, None).expect("default");
        assert_eq!(home.model, "small");
        assert_eq!(home.context_window, Some(262144));
        // Смена модели берёт её собственное окно, а не окно модели по умолчанию.
        let other = workspace.resolve(Some("large"), None, None).expect("large");
        assert_eq!(other.model, "large");
        assert_eq!(other.context_window, Some(1_000_000));
        assert_eq!(other.pricing.map(|p| p.input), Some(0.5));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_model_does_not_borrow_the_default_window() {
        let dir = temp("unknown");
        std::fs::write(
            dir.join("models.json"),
            r#"{"providers":{"p":{"baseUrl":"http://x/v1","api":"openai-completions","models":[{"id":"small","contextWindow":262144}]}}}"#,
        )
        .expect("models");
        std::fs::write(
            dir.join("default-model.json"),
            r#"{"defaultModel":{"provider":"p","model":"small","baseUrl":"http://x/v1","contextWindow":262144}}"#,
        )
        .expect("default");
        let workspace = Workspace::load(&dir);
        let resolved = workspace
            .resolve(Some("elsewhere"), None, None)
            .expect("resolve");
        assert_eq!(resolved.context_window, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_provider_wins_for_a_shared_model_name() {
        let dir = temp("shared-model");
        std::fs::write(
            dir.join("models.json"),
            r#"{"providers":{"proxy":{"baseUrl":"http://proxy/v1","api":"openai-completions","models":[{"id":"shared"}]},"local":{"baseUrl":"http://local/v1","api":"openai-completions","models":[{"id":"shared"}]}}}"#,
        )
        .expect("models");
        std::fs::write(
            dir.join("default-model.json"),
            r#"{"defaultModel":{"provider":"local","model":"shared"}}"#,
        )
        .expect("default");
        let workspace = Workspace::load(&dir);
        let resolved = workspace
            .resolve(Some("shared"), None, None)
            .expect("resolve");
        assert_eq!(resolved.provider, "local");
        assert_eq!(resolved.base_url, "http://local/v1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn compat_switches_reasoning_effort_off() {
        let dir = temp("compat");
        std::fs::write(
            dir.join("models.json"),
            r#"{"providers":{"local":{"baseUrl":"http://x/v1","api":"openai-completions","compat":{"supportsReasoningEffort":false},"models":[{"id":"m"}]},"cloud":{"baseUrl":"http://y/v1","api":"openai-completions","models":[{"id":"c","reasoning":true}]},"plain":{"baseUrl":"http://z/v1","api":"openai-completions","models":[{"id":"p","reasoning":false}]}}}"#,
        )
        .expect("models");
        let workspace = Workspace::load(&dir);
        assert!(
            !workspace
                .resolve(Some("m"), None, None)
                .expect("local")
                .reasoning_effort,
            "провайдер просил не отправлять reasoning_effort"
        );
        assert!(
            workspace
                .resolve(Some("c"), None, None)
                .expect("cloud")
                .reasoning_effort
        );
        assert!(
            !workspace
                .resolve(Some("p"), None, None)
                .expect("plain")
                .reasoning_effort,
            "модель без reasoning не принимает reasoning_effort"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn model_config_is_read_leniently() {
        let dir = temp("lenient");
        std::fs::write(
            dir.join("model-config.json"),
            "# comment\n$(date)\n{\"defaultModel\":{\"provider\":\"p\",\"model\":\"m\"}}",
        )
        .expect("config");
        let workspace = Workspace::load(&dir);
        assert_eq!(
            workspace.default.and_then(|d| d.model).as_deref(),
            Some("m")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcp_names_are_listed_without_secrets() {
        let dir = temp("mcp");
        std::fs::write(
            dir.join("mcp.json"),
            r#"{"mcpServers":{"context7":{"url":"https://x","headers":{"Authorization":"secret"}}}}"#,
        )
        .expect("mcp");
        let workspace = Workspace::load(&dir);
        assert_eq!(workspace.mcp.len(), 1);
        assert_eq!(workspace.mcp[0].name, "context7");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fallback_models_are_resolved_in_order() {
        let dir = temp("fallback");
        std::fs::write(
            dir.join("models.json"),
            r#"{"providers":{"a":{"baseUrl":"http://a/v1","api":"openai-completions","apiKey":"k","models":[{"id":"first"}]},"b":{"baseUrl":"http://b/v1","api":"openai-completions","apiKey":"k","models":[{"id":"second"}]}}}"#,
        )
        .expect("models");
        std::fs::write(
            dir.join("default-model.json"),
            r#"{"defaultModel":{"provider":"a","model":"first"},"fallback":["b/second","first"]}"#,
        )
        .expect("default");
        let workspace = Workspace::load(&dir);
        let fallbacks = workspace.fallbacks();
        assert_eq!(fallbacks.len(), 2);
        assert_eq!(fallbacks[0].model, "second");
        assert_eq!(fallbacks[0].base_url, "http://b/v1");
        assert_eq!(fallbacks[1].model, "first");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn falls_back_to_home_configs() {
        let home = temp("discover-home");
        std::fs::write(
            home.join("default-model.json"),
            r#"{"defaultModel":{"provider":"p","model":"home"}}"#,
        )
        .expect("default");
        // Проектный каталог без своих конфигов лежит внутри домашнего: поиск
        // вверх доходит до домашнего и берёт его. Так тест не зависит от
        // конфигов в профиле выше по дереву (`C:\Users\<имя>\models.json`).
        let work = home.join("project");
        std::fs::create_dir_all(&work).expect("проект");
        let workspace = Workspace::discover_with_home(&work, &home);
        assert_eq!(
            workspace.default.and_then(|d| d.model).as_deref(),
            Some("home")
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn discovers_configs_in_a_parent() {
        let root = temp("discover");
        let child = root.join("a").join("b");
        std::fs::create_dir_all(&child).expect("child");
        std::fs::write(
            root.join("default-model.json"),
            r#"{"defaultModel":{"provider":"p","model":"m"}}"#,
        )
        .expect("default");
        let workspace = Workspace::discover(&child);
        assert_eq!(
            workspace.default.and_then(|d| d.model).as_deref(),
            Some("m")
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
