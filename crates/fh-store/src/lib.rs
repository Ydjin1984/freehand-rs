//! Данные порта: каталог, сессии, атомарная запись, снапшоты, undo, импорт.
//!
//! Каталог данных — %USERPROFILE%\.freehand-rs (или FREEHAND_HOME). Формат
//! session.json совместим с Python-оригиналом, чтобы копию его сессии можно
//! было импортировать и открыть; снапшоты — собственное хранилище порта.

mod auth;
mod config;
mod import;
mod session;
mod snapshot;
mod workspace;

pub use auth::AuthStore;
pub use config::{Config, Trust};
pub use import::ImportReport;
pub use session::{Session, SessionInfo, SessionRow, Store};
pub use snapshot::{ChangeRow, SnapshotError, SnapshotId, Snapshots, UndoReport};
pub use workspace::{McpServer, ModelInfo, Pricing, ProviderConfig, Resolved, Settings, Workspace};

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Имя каталога данных порта.
pub const HOME_DIR: &str = ".freehand-rs";

/// Каталог данных Python-версии (при импорте только читается).
pub const PYTHON_HOME_DIR: &str = ".freehand";

/// Ошибка хранилища.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// Ошибка файловой системы.
    #[error("файл: {0}")]
    Io(#[from] std::io::Error),
    /// Ошибка JSON.
    #[error("JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// Сессия не найдена.
    #[error("сессия не найдена: {0}")]
    NotFound(String),
    /// Префикс совпал с несколькими сессиями.
    #[error("неоднозначный идентификатор сессии: {0}")]
    Ambiguous(String),
    /// Сессию уже открыл другой процесс.
    #[error("сессия занята другим процессом: {0}")]
    Busy(String),
    /// Копия сессии уже импортирована.
    #[error("сессия уже импортирована: {0}")]
    AlreadyImported(String),
    /// Данные не того вида.
    #[error("неверные данные: {0}")]
    Invalid(String),
    /// Ошибка снапшота или undo.
    #[error(transparent)]
    Snapshot(#[from] SnapshotError),
}

/// Домашний каталог пользователя.
pub fn user_home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Каталог данных порта: FREEHAND_HOME переопределяет ~/.freehand-rs.
pub fn home() -> PathBuf {
    match std::env::var_os("FREEHAND_HOME") {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => user_home().join(HOME_DIR),
    }
}

/// Каталог данных Python-версии.
pub fn python_home() -> PathBuf {
    user_home().join(PYTHON_HOME_DIR)
}

/// Абсолютный путь без разрешения ссылок: не меняет вид пути префиксом \\?\.
pub(crate) fn absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
    }
}

/// Совпадают ли пути (на Windows — без учёта регистра).
pub fn same_path(a: &Path, b: &Path) -> bool {
    let a = absolute(a);
    let b = absolute(b);
    if cfg!(windows) {
        a.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
    } else {
        a == b
    }
}

/// Атомарная запись: временный файл рядом, сброс на диск, затем переименование.
///
/// Прерванная запись оставляет старый файл нетронутым; временный при сбое
/// удаляется. Это единственный способ, которым порт пишет данные сессии.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    let counter = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{name}.{}.{counter}.tmp", std::process::id()));
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(StoreError::Io)
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Эксклюзивная блокировка файла: между потоками и между процессами.
pub(crate) struct FileLock {
    file: std::fs::File,
}

impl FileLock {
    /// Ждать освобождения.
    pub(crate) fn exclusive(path: &Path) -> Result<Self, StoreError> {
        let file = open_lock(path)?;
        fs2::FileExt::lock_exclusive(&file)?;
        Ok(Self { file })
    }

    /// Не ждать: None, если файл уже заблокирован.
    pub(crate) fn try_exclusive(path: &Path) -> Result<Option<Self>, StoreError> {
        let file = open_lock(path)?;
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => Ok(Some(Self { file })),
            Err(err) if lock_is_taken(&err) => Ok(None),
            Err(err) => Err(StoreError::Io(err)),
        }
    }
}

/// Занятая блокировка: WouldBlock на Unix, ERROR_LOCK_VIOLATION на Windows.
fn lock_is_taken(err: &std::io::Error) -> bool {
    if err.kind() == std::io::ErrorKind::WouldBlock {
        return true;
    }
    cfg!(windows) && err.raw_os_error() == Some(33)
}

fn open_lock(path: &Path) -> Result<std::fs::File, StoreError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?)
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.file);
    }
}

/// Текущее время, секунды Unix (как time.time() в Python).
pub fn now_unix() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Текущее время в ISO 8601 (UTC).
pub fn now_iso() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

/// Время из секунд Unix в ISO 8601 (UTC).
pub fn format_unix(seconds: f64) -> String {
    let secs = if seconds.is_finite() && seconds > 0.0 {
        seconds as i64
    } else {
        0
    };
    time::OffsetDateTime::from_unix_timestamp(secs)
        .ok()
        .and_then(|t| {
            t.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_default()
}

/// Идентификатор в форме Python-оригинала: 20261208-173741-1a2b3c.
pub(crate) fn unique_id() -> String {
    use time::macros::format_description;

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let now = time::OffsetDateTime::now_utc();
    let stamp = now
        .format(format_description!(
            "[year][month][day]-[hour][minute][second]"
        ))
        .unwrap_or_else(|_| "00000000-000000".to_string());
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = u64::from(std::process::id());
    let suffix = (counter ^ (pid << 20) ^ (now.nanosecond() as u64)) & 0xff_ffff;
    format!("{stamp}-{suffix:06x}")
}

/// Хэш содержимого в hex.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};

    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}
