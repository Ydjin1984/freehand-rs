//! Снапшоты рабочего каталога и undo.
//!
//! Перед каждым ходом порт записывает содержимое файлов в собственное
//! хранилище (objects + манифест), после хода — второй манифест. Undo
//! возвращает файлы к состоянию до хода, но только если их не изменил кто-то
//! ещё: любое расхождение с состоянием после хода — конфликт, и тогда ничего
//! не восстанавливается, пока не передан force.
//!
//! Хранилище общее для папки: путь ~/.freehand-rs/snapshots/<имя>-<хэш>.
//! Ссылки и junction в снапшот не попадают (вне области undo).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{absolute, atomic_write, now_unix, same_path, sha256_hex, unique_id, FileLock};

/// Файлы больше этого размера в снапшот не попадают.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;

const EXCLUDED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".venv",
    "venv",
    "__pycache__",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
    ".tox",
    ".freehand-rs",
];

const EXCLUDED_FILES: &[&str] = &[".DS_Store"];

const EXCLUDED_SUFFIXES: &[&str] = &[".pyc"];

/// Идентификатор снапшота.
pub type SnapshotId = String;

/// Ошибка снапшота и undo.
#[derive(Debug, thiserror::Error)]
pub enum SnapshotError {
    /// Undo отключён для этого каталога.
    #[error("undo недоступен: {0}")]
    Disabled(String),
    /// Ошибка файловой системы или разбор манифеста.
    #[error("снапшот: {0}")]
    Io(String),
    /// Файлы изменены после хода; ничего не восстановлено.
    #[error("конфликт: изменены после хода: {}", paths.join(", "))]
    Conflict {
        /// Пути конфликтов.
        paths: Vec<String>,
    },
    /// Чекпоинтов нет.
    #[error("нет чекпоинтов")]
    Empty,
    /// Чекпоинт без записанного конца хода.
    #[error("чекпоинт без конца хода: {0}")]
    NoEnd(String),
}

impl From<std::io::Error> for SnapshotError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

impl From<serde_json::Error> for SnapshotError {
    fn from(err: serde_json::Error) -> Self {
        Self::Io(err.to_string())
    }
}

impl From<crate::StoreError> for SnapshotError {
    fn from(err: crate::StoreError) -> Self {
        Self::Io(err.to_string())
    }
}

/// Запись файла в манифесте.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// SHA-256 содержимого.
    pub hash: String,
    /// Размер в байтах.
    pub size: u64,
    /// Исполняемый бит (Unix); на Windows всегда false.
    #[serde(default)]
    pub executable: bool,
}

/// Пропущенный путь и причина.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Skipped {
    /// Относительный путь.
    pub path: String,
    /// Причина: link, large, excluded, unreadable.
    pub reason: String,
}

/// Манифест снапшота.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Manifest {
    /// Когда снят (секунды Unix).
    #[serde(default)]
    pub created: f64,
    /// Рабочий каталог.
    #[serde(default)]
    pub workdir: String,
    /// Файлы: путь через / -> запись.
    #[serde(default)]
    pub files: BTreeMap<String, FileEntry>,
    /// Что пропущено.
    #[serde(default)]
    pub skipped: Vec<Skipped>,
}

/// Чекпоинт сессии.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    /// Снапшот до хода.
    pub checkpoint: SnapshotId,
    /// Надпись.
    pub label: String,
    /// Время (секунды Unix).
    pub time: f64,
    /// Снапшот после хода; None — ход не завершил запись.
    #[serde(default)]
    pub after: Option<SnapshotId>,
    /// Номер хода.
    #[serde(default)]
    pub turn: Option<u32>,
}

/// Изменение файла при undo.
#[derive(Debug, Clone, Serialize)]
pub struct ChangeRow {
    /// Относительный путь.
    pub path: String,
    /// restored / created / removed / conflict.
    pub status: String,
    /// Файл изменён после хода.
    pub conflict: bool,
}

/// Отчёт об undo.
#[derive(Debug, Clone, Serialize)]
pub struct UndoReport {
    /// Снятый чекпоинт.
    pub checkpoint: Entry,
    /// Что сделано с файлами.
    pub changes: Vec<ChangeRow>,
}

/// Снапшоты одной сессии в одном рабочем каталоге.
pub struct Snapshots {
    index: PathBuf,
    store: PathBuf,
    workdir: PathBuf,
    disabled: Option<String>,
}

impl Snapshots {
    /// Снапшоты для каталога сессии и рабочего каталога.
    pub fn new(session_dir: &Path, workdir: &Path) -> Self {
        Self::with_home(session_dir, workdir, &crate::home())
    }

    /// Снапшоты с явным каталогом данных (тесты и FREEHAND_HOME).
    pub fn with_home(session_dir: &Path, workdir: &Path, home: &Path) -> Self {
        let workdir = absolute(workdir);
        let store = store_for(&workdir, home);
        let disabled = if same_path(&workdir, &crate::user_home()) {
            Some(format!(
                "undo выключен при работе прямо в {}",
                workdir.display()
            ))
        } else if workdir.parent().is_none() {
            Some(format!("undo выключен на корне {}", workdir.display()))
        } else {
            None
        };
        Self {
            index: session_dir.join("snapshots.json"),
            store,
            workdir,
            disabled,
        }
    }

    /// Причина, по которой undo недоступен.
    pub fn disabled(&self) -> Option<&str> {
        self.disabled.as_deref()
    }

    /// Рабочий каталог.
    pub fn workdir(&self) -> &Path {
        &self.workdir
    }

    /// Хранилище снапшотов.
    pub fn store(&self) -> &Path {
        &self.store
    }

    /// Записать состояние файлов перед ходом.
    pub fn checkpoint(
        &self,
        label: &str,
        turn: Option<u32>,
    ) -> Result<Option<SnapshotId>, SnapshotError> {
        if self.disabled.is_some() {
            return Ok(None);
        }
        let _lock = self.lock()?;
        let (files, skipped) = self.scan(true)?;
        let id = unique_id();
        let manifest = Manifest {
            created: now_unix(),
            workdir: self.workdir.to_string_lossy().to_string(),
            files,
            skipped,
        };
        self.write_manifest(&id, &manifest)?;
        let mut entries = self.entries()?;
        entries.push(Entry {
            checkpoint: id.clone(),
            label: clip(label, 200),
            time: now_unix(),
            after: None,
            turn,
        });
        self.save_entries(&entries)?;
        Ok(Some(id))
    }

    /// Записать состояние файлов после хода.
    pub fn finish(&self, checkpoint: &str) -> Result<(), SnapshotError> {
        if self.disabled.is_some() {
            return Ok(());
        }
        let _lock = self.lock()?;
        let (files, skipped) = self.scan(true)?;
        let after = unique_id();
        let manifest = Manifest {
            created: now_unix(),
            workdir: self.workdir.to_string_lossy().to_string(),
            files,
            skipped,
        };
        self.write_manifest(&after, &manifest)?;
        let mut entries = self.entries()?;
        if let Some(entry) = entries
            .iter_mut()
            .find(|entry| entry.checkpoint == checkpoint)
        {
            entry.after = Some(after);
        } else {
            return Err(SnapshotError::NoEnd(checkpoint.to_string()));
        }
        self.save_entries(&entries)
    }

    /// Список чекпоинтов сессии.
    pub fn entries(&self) -> Result<Vec<Entry>, SnapshotError> {
        match std::fs::read_to_string(&self.index) {
            Ok(text) => Ok(serde_json::from_str(&text)?),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(err) => Err(err.into()),
        }
    }

    /// Отменить последний ход. При конфликте и force=false ничего не меняется.
    pub fn undo_last(&self, force: bool) -> Result<UndoReport, SnapshotError> {
        if let Some(reason) = &self.disabled {
            return Err(SnapshotError::Disabled(reason.clone()));
        }
        let _lock = self.lock()?;
        let mut entries = self.entries()?;
        let Some(last) = entries.last().cloned() else {
            return Err(SnapshotError::Empty);
        };
        let Some(after_id) = last.after.clone() else {
            return Err(SnapshotError::NoEnd(last.label.clone()));
        };
        let before = self.read_manifest(&last.checkpoint)?;
        let after = self.read_manifest(&after_id)?;
        let (now, _) = self.scan(false)?;

        let mut rows = Vec::new();
        let mut conflicts = Vec::new();
        let paths: BTreeSet<&String> = before.files.keys().chain(after.files.keys()).collect();
        for path in paths {
            let before_entry = before.files.get(path);
            let after_entry = after.files.get(path);
            if before_entry == after_entry {
                continue;
            }
            let current = now.get(path);
            let target = join_rel(&self.workdir, path);
            let current_is_dir = std::fs::symlink_metadata(&target)
                .map(|meta| meta.is_dir())
                .unwrap_or(false);
            let changed_outside = current != after_entry
                || (current.is_none() && current_is_dir && before_entry.is_some());
            if changed_outside {
                conflicts.push(path.clone());
                rows.push(ChangeRow {
                    path: path.clone(),
                    status: "conflict".to_string(),
                    conflict: true,
                });
                continue;
            }
            let status = match before_entry {
                None => "removed",
                Some(_) if current.is_none() => "created",
                Some(_) => "restored",
            };
            rows.push(ChangeRow {
                path: path.clone(),
                status: status.to_string(),
                conflict: false,
            });
        }

        if !conflicts.is_empty() && !force {
            return Err(SnapshotError::Conflict { paths: conflicts });
        }

        for row in &rows {
            if row.conflict && !force {
                continue;
            }
            self.apply(row, &before)?;
        }
        entries.pop();
        self.save_entries(&entries)?;
        Ok(UndoReport {
            checkpoint: last,
            changes: rows,
        })
    }

    fn apply(&self, row: &ChangeRow, before: &Manifest) -> Result<(), SnapshotError> {
        let target = join_rel(&self.workdir, &row.path);
        match before.files.get(&row.path) {
            None => {
                match std::fs::symlink_metadata(&target) {
                    Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(&target)?,
                    Ok(_) => std::fs::remove_file(&target)?,
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => return Err(err.into()),
                }
                prune_empty_dirs(target.parent(), &self.workdir);
            }
            Some(entry) => {
                let bytes = self.read_object(&entry.hash)?;
                make_writable(&target)?;
                atomic_write(&target, &bytes)?;
                restore_mode(&target, entry.executable)?;
            }
        }
        Ok(())
    }

    fn lock(&self) -> Result<FileLock, SnapshotError> {
        self.ensure_store()?;
        FileLock::exclusive(&self.store.join("store.lock"))
            .map_err(|err| SnapshotError::Io(err.to_string()))
    }

    fn ensure_store(&self) -> Result<(), SnapshotError> {
        std::fs::create_dir_all(self.store.join("objects"))?;
        std::fs::create_dir_all(self.store.join("manifests"))?;
        Ok(())
    }

    fn write_manifest(&self, id: &str, manifest: &Manifest) -> Result<(), SnapshotError> {
        let path = self.store.join("manifests").join(format!("{id}.json"));
        atomic_write(&path, serde_json::to_string(manifest)?.as_bytes())?;
        Ok(())
    }

    fn read_manifest(&self, id: &str) -> Result<Manifest, SnapshotError> {
        let path = self.store.join("manifests").join(format!("{id}.json"));
        let text = std::fs::read_to_string(&path)?;
        Ok(serde_json::from_str(&text)?)
    }

    fn save_entries(&self, entries: &[Entry]) -> Result<(), SnapshotError> {
        atomic_write(
            &self.index,
            serde_json::to_string_pretty(entries)?.as_bytes(),
        )?;
        Ok(())
    }

    fn object_path(&self, hash: &str) -> PathBuf {
        self.store.join("objects").join(hash)
    }

    fn save_object(&self, hash: &str, bytes: &[u8]) -> Result<(), SnapshotError> {
        let path = self.object_path(hash);
        if !path.is_file() {
            atomic_write(&path, bytes)?;
        }
        Ok(())
    }

    fn read_object(&self, hash: &str) -> Result<Vec<u8>, SnapshotError> {
        Ok(std::fs::read(self.object_path(hash))?)
    }

    /// Обойти рабочий каталог. save=true — сложить содержимое в хранилище.
    fn scan(
        &self,
        save: bool,
    ) -> Result<(BTreeMap<String, FileEntry>, Vec<Skipped>), SnapshotError> {
        let mut files = BTreeMap::new();
        let mut skipped = Vec::new();
        let mut stack = vec![self.workdir.clone()];
        while let Some(dir) = stack.pop() {
            let read = match std::fs::read_dir(&dir) {
                Ok(read) => read,
                Err(_) => {
                    skipped.push(Skipped {
                        path: rel_path(&self.workdir, &dir),
                        reason: "unreadable".to_string(),
                    });
                    continue;
                }
            };
            let mut entries: Vec<_> = read.filter_map(Result::ok).collect();
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                let rel = rel_path(&self.workdir, &path);
                let meta = match std::fs::symlink_metadata(&path) {
                    Ok(meta) => meta,
                    Err(_) => {
                        skipped.push(Skipped {
                            path: rel,
                            reason: "unreadable".to_string(),
                        });
                        continue;
                    }
                };
                if is_link_or_reparse(&meta) {
                    skipped.push(Skipped {
                        path: rel,
                        reason: "link".to_string(),
                    });
                    continue;
                }
                if meta.is_dir() {
                    if EXCLUDED_DIRS
                        .iter()
                        .any(|dir_name| name.eq_ignore_ascii_case(dir_name))
                        || same_path(&path, &self.store)
                    {
                        skipped.push(Skipped {
                            path: rel,
                            reason: "excluded".to_string(),
                        });
                        continue;
                    }
                    stack.push(path);
                    continue;
                }
                if !meta.is_file() {
                    continue;
                }
                if EXCLUDED_FILES.iter().any(|file| name == *file)
                    || EXCLUDED_SUFFIXES
                        .iter()
                        .any(|suffix| name.to_ascii_lowercase().ends_with(suffix))
                {
                    skipped.push(Skipped {
                        path: rel,
                        reason: "excluded".to_string(),
                    });
                    continue;
                }
                if meta.len() > MAX_FILE_BYTES {
                    skipped.push(Skipped {
                        path: rel,
                        reason: "large".to_string(),
                    });
                    continue;
                }
                let bytes = match std::fs::read(&path) {
                    Ok(bytes) => bytes,
                    Err(_) => {
                        skipped.push(Skipped {
                            path: rel,
                            reason: "unreadable".to_string(),
                        });
                        continue;
                    }
                };
                let hash = sha256_hex(&bytes);
                if save {
                    self.save_object(&hash, &bytes)?;
                }
                files.insert(
                    rel,
                    FileEntry {
                        hash,
                        size: bytes.len() as u64,
                        executable: is_executable(&meta),
                    },
                );
            }
        }
        Ok((files, skipped))
    }
}

fn store_for(workdir: &Path, home: &Path) -> PathBuf {
    let hex = sha256_hex(workdir.to_string_lossy().as_bytes());
    let name = workdir
        .file_name()
        .map(|name| sanitize(&name.to_string_lossy()))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "root".to_string());
    home.join("snapshots")
        .join(format!("{name}-{}", &hex[..16]))
}

fn sanitize(name: &str) -> String {
    name.chars()
        .map(|ch| {
            if matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                ch
            }
        })
        .collect()
}

fn rel_path(workdir: &Path, path: &Path) -> String {
    match path.strip_prefix(workdir) {
        Ok(rest) => rest
            .components()
            .map(|component| component.as_os_str().to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join("/"),
        Err(_) => path.to_string_lossy().replace('\\', "/"),
    }
}

fn join_rel(workdir: &Path, rel: &str) -> PathBuf {
    let mut out = workdir.to_path_buf();
    for part in rel.split('/') {
        if !part.is_empty() {
            out.push(part);
        }
    }
    out
}

fn clip(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

#[cfg(windows)]
fn is_link_or_reparse(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    // FILE_ATTRIBUTE_REPARSE_POINT: и симлинк, и junction.
    meta.file_type().is_symlink() || meta.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn is_link_or_reparse(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

#[cfg(unix)]
fn is_executable(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;

    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_meta: &std::fs::Metadata) -> bool {
    false
}

#[cfg(unix)]
fn restore_mode(path: &Path, executable: bool) -> Result<(), SnapshotError> {
    use std::os::unix::fs::PermissionsExt;

    let mode = if executable { 0o755 } else { 0o644 };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    Ok(())
}

#[cfg(not(unix))]
fn restore_mode(_path: &Path, _executable: bool) -> Result<(), SnapshotError> {
    Ok(())
}

#[cfg(windows)]
// На Windows переименование поверх файла с атрибутом readonly не удаётся:
// снимаем атрибут. На Unix права файла замене не мешают.
#[allow(clippy::permissions_set_readonly_false)]
fn make_writable(path: &Path) -> Result<(), SnapshotError> {
    if let Ok(meta) = std::fs::metadata(path) {
        let mut permissions = meta.permissions();
        if permissions.readonly() {
            permissions.set_readonly(false);
            std::fs::set_permissions(path, permissions)?;
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn make_writable(_path: &Path) -> Result<(), SnapshotError> {
    Ok(())
}

fn prune_empty_dirs(mut dir: Option<&Path>, workdir: &Path) {
    while let Some(current) = dir {
        if current == workdir || !current.starts_with(workdir) {
            break;
        }
        let empty = std::fs::read_dir(current)
            .map(|mut entries| entries.next().is_none())
            .unwrap_or(false);
        if !empty || std::fs::remove_dir(current).is_err() {
            break;
        }
        dir = current.parent();
    }
}
