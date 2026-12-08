//! Сессии на диске: каталог, метаданные, транскрипт, блокировка.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::snapshot::Snapshots;
use crate::{absolute, atomic_write, now_iso, now_unix, same_path, FileLock, StoreError};

/// Метаданные сессии (session.json). Неизвестные поля Python-сессии сохраняются
/// при импорте в config.json; здесь только то, что читает порт.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SessionInfo {
    /// Идентификатор.
    #[serde(default)]
    pub id: String,
    /// Рабочий каталог.
    #[serde(default)]
    pub cwd: String,
    /// Проектная папка (в Python-сессии может отсутствовать).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Время создания, ISO 8601.
    #[serde(default)]
    pub created: String,
    /// Интерактивная сессия.
    #[serde(default)]
    pub interactive: bool,
    /// Заголовок.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Провайдер.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Модель.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Откуда импортирована копия.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported_from: Option<String>,
}

/// Строка списка сессий.
#[derive(Debug, Clone, Serialize)]
pub struct SessionRow {
    /// Идентификатор.
    pub id: String,
    /// Рабочий каталог.
    pub cwd: String,
    /// Время создания.
    pub created: String,
    /// Когда сессию последний раз обновляли (секунды Unix).
    pub updated: f64,
    /// Сколько ходов записано.
    pub turns: u32,
    /// Есть ли сообщения в транскрипте.
    pub has_messages: bool,
    /// Заголовок (или первая строка сообщения пользователя).
    pub title: String,
    /// Каталог сессии.
    pub path: PathBuf,
}

/// Хранилище сессий в одном каталоге данных.
#[derive(Debug, Clone)]
pub struct Store {
    home: PathBuf,
}

impl Default for Store {
    fn default() -> Self {
        Self::new()
    }
}

impl Store {
    /// Хранилище в каталоге по умолчанию.
    pub fn new() -> Self {
        Self {
            home: crate::home(),
        }
    }

    /// Хранилище в явном каталоге (для тестов и FREEHAND_HOME).
    pub fn with_home(home: impl Into<PathBuf>) -> Self {
        Self { home: home.into() }
    }

    /// Каталог данных.
    pub fn home(&self) -> &Path {
        &self.home
    }

    /// Каталог сессий.
    pub fn sessions_dir(&self) -> PathBuf {
        self.home.join("sessions")
    }

    /// Каталог сессии по идентификатору.
    pub fn dir_of(&self, id: &str) -> PathBuf {
        self.sessions_dir().join(id)
    }

    /// Создать сессию и сразу взять её блокировку.
    pub fn create(
        &self,
        cwd: &Path,
        provider: Option<&str>,
        model: Option<&str>,
        interactive: bool,
    ) -> Result<Session, StoreError> {
        let id = crate::unique_id();
        let dir = self.dir_of(&id);
        std::fs::create_dir_all(dir.join(".state"))?;
        std::fs::create_dir_all(dir.join("log"))?;
        let info = SessionInfo {
            id: id.clone(),
            cwd: absolute(cwd).to_string_lossy().to_string(),
            created: now_iso(),
            interactive,
            provider: provider.map(str::to_string),
            model: model.map(str::to_string),
            ..SessionInfo::default()
        };
        write_info(&dir, &info)?;
        let config = json!({
            "provider": provider,
            "model": model,
            "workdir": info.cwd,
        });
        atomic_write(
            &dir.join("config.json"),
            serde_json::to_string_pretty(&config)?.as_bytes(),
        )?;
        let meta = json!({
            "turn": 0,
            "status": "idle",
            "created": now_unix(),
            "updated": now_unix(),
        });
        atomic_write(
            &dir.join(".state").join("meta.json"),
            serde_json::to_string_pretty(&meta)?.as_bytes(),
        )?;
        let lock = FileLock::try_exclusive(&dir.join(".state").join("session.lock"))?
            .ok_or_else(|| StoreError::Busy(id.clone()))?;
        Ok(Session {
            dir,
            info,
            home: self.home.clone(),
            _lock: lock,
        })
    }

    /// Найти каталог сессии по префиксу идентификатора.
    pub fn find(&self, prefix: &str) -> Result<PathBuf, StoreError> {
        let root = self.sessions_dir();
        if !root.is_dir() {
            return Err(StoreError::NotFound(prefix.to_string()));
        }
        let mut matches = Vec::new();
        for entry in std::fs::read_dir(&root)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with(prefix) && entry.path().join("session.json").is_file() {
                matches.push(entry.path());
            }
        }
        match matches.len() {
            0 => Err(StoreError::NotFound(prefix.to_string())),
            1 => Ok(matches.remove(0)),
            _ => Err(StoreError::Ambiguous(prefix.to_string())),
        }
    }

    /// Открыть сессию и взять блокировку; занятая сессия — ошибка Busy.
    pub fn open(&self, prefix: &str) -> Result<Session, StoreError> {
        let dir = self.find(prefix)?;
        let info = read_info(&dir)?;
        let lock = FileLock::try_exclusive(&dir.join(".state").join("session.lock"))?
            .ok_or_else(|| StoreError::Busy(info.id.clone()))?;
        Ok(Session {
            dir,
            info,
            home: self.home.clone(),
            _lock: lock,
        })
    }

    /// Все сессии, последние изменения первыми. Битая сессия не скрывает остальные.
    pub fn list(&self) -> Result<Vec<SessionRow>, StoreError> {
        let root = self.sessions_dir();
        if !root.is_dir() {
            return Ok(Vec::new());
        }
        let mut rows = Vec::new();
        for entry in std::fs::read_dir(&root)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let dir = entry.path();
            if !dir.join("session.json").is_file() {
                continue;
            }
            if let Ok(row) = self.row_of(&dir) {
                rows.push(row);
            }
        }
        rows.sort_by(|a, b| {
            b.updated
                .partial_cmp(&a.updated)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.id.cmp(&a.id))
        });
        Ok(rows)
    }

    /// Одна строка списка по каталогу сессии.
    pub fn row_of(&self, dir: &Path) -> Result<SessionRow, StoreError> {
        let info = read_info(dir)?;
        let messages = read_messages_file(&dir.join("transcript.json")).unwrap_or_default();
        let meta_path = dir.join(".state").join("meta.json");
        let meta = std::fs::read_to_string(&meta_path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .unwrap_or(Value::Null);
        let turns = meta.get("turn").and_then(Value::as_u64).unwrap_or(0) as u32;
        let updated = meta
            .get("updated")
            .and_then(Value::as_f64)
            .or_else(|| mtime_seconds(&meta_path))
            .or_else(|| mtime_seconds(&dir.join("session.json")))
            .unwrap_or(0.0);
        let title = info
            .title
            .clone()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| first_user_text(&messages));
        Ok(SessionRow {
            id: info.id.clone(),
            cwd: info.cwd.clone(),
            created: info.created.clone(),
            updated,
            turns,
            has_messages: !messages.is_empty(),
            title,
            path: dir.to_path_buf(),
        })
    }

    /// Последняя сессия, работавшая в этом каталоге.
    pub fn latest_for(&self, cwd: &Path) -> Result<Option<SessionRow>, StoreError> {
        Ok(self
            .list()?
            .into_iter()
            .find(|row| same_path(Path::new(&row.cwd), cwd)))
    }

    /// Прочитать сессию без блокировки: строка списка и сообщения.
    pub fn read(&self, prefix: &str) -> Result<(SessionRow, Vec<Value>), StoreError> {
        let dir = self.find(prefix)?;
        let row = self.row_of(&dir)?;
        let messages = read_messages_file(&dir.join("transcript.json")).unwrap_or_default();
        Ok((row, messages))
    }

    /// Импортировать копию Python-сессии. Исходный каталог только читается.
    pub fn import_python(
        &self,
        id: &str,
        from: Option<&Path>,
    ) -> Result<crate::ImportReport, StoreError> {
        crate::import::import_python(self, id, from)
    }
}

/// Открытая сессия; пока живёт значение, каталог заблокирован.
pub struct Session {
    dir: PathBuf,
    info: SessionInfo,
    home: PathBuf,
    _lock: FileLock,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("id", &self.info.id)
            .field("dir", &self.dir)
            .finish()
    }
}

impl Session {
    /// Каталог сессии.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Метаданные.
    pub fn info(&self) -> &SessionInfo {
        &self.info
    }

    /// Путь к транскрипту.
    pub fn transcript_path(&self) -> PathBuf {
        self.dir.join("transcript.json")
    }

    /// Прочитать транскрипт: массив сообщений (или объект с items, как в Python).
    pub fn load_messages(&self) -> Result<Vec<Value>, StoreError> {
        if !self.transcript_path().is_file() {
            return Ok(Vec::new());
        }
        read_messages_file(&self.transcript_path())
    }

    /// Записать транскрипт атомарно.
    pub fn save_messages(&self, messages: &[Value]) -> Result<(), StoreError> {
        atomic_write(
            &self.transcript_path(),
            serde_json::to_string_pretty(messages)?.as_bytes(),
        )
    }

    /// Прибавить завершённые ходы к счётчику .state/meta.json, сохранив чужие поля.
    pub fn record_turn(&self, turns: u32) -> Result<(), StoreError> {
        let path = self.dir.join(".state").join("meta.json");
        let mut meta = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        let done = meta.get("turn").and_then(Value::as_u64).unwrap_or(0) as u32;
        meta["turn"] = json!(done.saturating_add(turns));
        meta["status"] = json!("idle");
        meta["updated"] = json!(now_unix());
        atomic_write(&path, serde_json::to_string_pretty(&meta)?.as_bytes())
    }

    /// Прибавить расход токенов к .state/meta.json.
    pub fn record_usage(&self, input: u64, output: u64, cached: u64) -> Result<(), StoreError> {
        let path = self.dir.join(".state").join("meta.json");
        let mut meta = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        let input_total = meta
            .get("input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .saturating_add(input);
        let output_total = meta
            .get("output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .saturating_add(output);
        let cached_total = meta
            .get("cached_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .saturating_add(cached);
        meta["input_tokens"] = json!(input_total);
        meta["output_tokens"] = json!(output_total);
        meta["cached_tokens"] = json!(cached_total);
        meta["updated"] = json!(now_unix());
        atomic_write(&path, serde_json::to_string_pretty(&meta)?.as_bytes())
    }

    /// Снапшоты этой сессии в её рабочем каталоге.
    pub fn snapshots(&self) -> Snapshots {
        Snapshots::with_home(&self.dir, Path::new(&self.info.cwd), &self.home)
    }
}

pub(crate) fn read_info(dir: &Path) -> Result<SessionInfo, StoreError> {
    let path = dir.join("session.json");
    let text = std::fs::read_to_string(&path)?;
    let info: SessionInfo = serde_json::from_str(&text)
        .map_err(|err| StoreError::Invalid(format!("{}: {err}", path.display())))?;
    if info.id.is_empty() {
        return Err(StoreError::Invalid(format!(
            "{}: пустой идентификатор",
            path.display()
        )));
    }
    Ok(info)
}

pub(crate) fn write_info(dir: &Path, info: &SessionInfo) -> Result<(), StoreError> {
    atomic_write(
        &dir.join("session.json"),
        serde_json::to_string_pretty(info)?.as_bytes(),
    )
}

pub(crate) fn read_messages_file(path: &Path) -> Result<Vec<Value>, StoreError> {
    let text = std::fs::read_to_string(path)?;
    let value: Value = serde_json::from_str(&text)?;
    match value {
        Value::Array(items) => Ok(items.into_iter().filter(Value::is_object).collect()),
        Value::Object(map) => match map.get("items") {
            Some(Value::Array(items)) => Ok(items
                .iter()
                .filter(|item| item.is_object())
                .cloned()
                .collect()),
            _ => Err(StoreError::Invalid(format!(
                "{}: ожидался массив сообщений",
                path.display()
            ))),
        },
        _ => Err(StoreError::Invalid(format!(
            "{}: ожидался массив сообщений",
            path.display()
        ))),
    }
}

fn mtime_seconds(path: &Path) -> Option<f64> {
    std::fs::metadata(path)
        .ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
}

/// Первые слова пользователя: без блока контекста и без Markdown.
fn first_user_text(messages: &[Value]) -> String {
    for message in messages {
        if message.get("role").and_then(Value::as_str) != Some("user") {
            continue;
        }
        let text = match message.get("content") {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Array(parts)) => parts
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(""),
            _ => String::new(),
        };
        let text = text.rsplit("</context>").next().unwrap_or("").trim();
        let line = text.lines().next().unwrap_or("").trim();
        if line.is_empty() {
            return String::new();
        }
        return line.chars().take(80).collect();
    }
    String::new()
}
