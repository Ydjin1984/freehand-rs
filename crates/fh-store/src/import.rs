//! Импорт копии Python-сессии: исходный каталог только читается.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{json, Value};

use crate::session::{write_info, SessionInfo};
use crate::{absolute, atomic_write, now_iso, now_unix, python_home, Store, StoreError};

/// Что получилось при импорте.
#[derive(Debug, Clone, Serialize)]
pub struct ImportReport {
    /// Идентификатор новой сессии.
    pub id: String,
    /// Каталог новой сессии.
    pub path: PathBuf,
    /// Сколько сообщений перенесено.
    pub messages: usize,
    /// Предупреждения (например, снапшоты не переносятся).
    pub warnings: Vec<String>,
}

pub(crate) fn import_python(
    store: &Store,
    id: &str,
    from: Option<&Path>,
) -> Result<ImportReport, StoreError> {
    let root = from.map(absolute).unwrap_or_else(python_home);
    let src = locate(&root, id)?;
    let name = src
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .ok_or_else(|| StoreError::Invalid(format!("{}: нет имени сессии", src.display())))?;
    let dest = store.sessions_dir().join(&name);
    if dest.exists() {
        return Err(StoreError::AlreadyImported(name));
    }

    let python_info = read_json(&src.join("session.json"))?;
    let cwd = python_info
        .get("cwd")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let created = python_info
        .get("created")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(now_iso);
    let interactive = python_info
        .get("interactive")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let title = python_info
        .get("title")
        .and_then(Value::as_str)
        .map(str::to_string);
    let config = read_json_opt(&src.join("config.json"));
    let provider = config
        .as_ref()
        .and_then(|config| config.get("provider"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let model = config
        .as_ref()
        .and_then(|config| config.get("model"))
        .and_then(Value::as_str)
        .map(str::to_string);

    let mut warnings = Vec::new();
    let messages = match read_json_opt(&src.join("transcript.json")) {
        Some(value) => convert_transcript(&value),
        None => Vec::new(),
    };
    if messages.is_empty() {
        warnings.push("транскрипт Python-сессии пуст или не распознан".to_string());
    }

    std::fs::create_dir_all(dest.join(".state"))?;
    std::fs::create_dir_all(dest.join("log"))?;
    let info = SessionInfo {
        id: name.clone(),
        cwd,
        created,
        interactive,
        title,
        provider,
        model,
        imported_from: Some(src.to_string_lossy().to_string()),
        ..SessionInfo::default()
    };
    write_info(&dest, &info)?;

    match &config {
        Some(config) => atomic_write(
            &dest.join("config.json"),
            serde_json::to_string_pretty(config)?.as_bytes(),
        )?,
        None => atomic_write(
            &dest.join("config.json"),
            serde_json::to_string_pretty(&json!({
                "provider": info.provider,
                "model": info.model,
                "workdir": info.cwd,
            }))?
            .as_bytes(),
        )?,
    }

    if !messages.is_empty() {
        atomic_write(
            &dest.join("transcript.json"),
            serde_json::to_string_pretty(&messages)?.as_bytes(),
        )?;
    }
    copy_if_exists(&src.join("prompt.md"), &dest.join("prompt.md"))?;
    copy_if_exists(&src.join("messages.json"), &dest.join("messages.json"))?;
    copy_if_exists(
        &src.join("log").join("journal.jsonl"),
        &dest.join("log").join("journal.jsonl"),
    )?;

    let mut meta = read_json_opt(&src.join(".state").join("meta.json"))
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    if meta.get("turn").is_none() {
        meta["turn"] = json!(0);
    }
    meta["updated"] = json!(now_unix());
    meta["imported"] = json!(true);
    atomic_write(
        &dest.join(".state").join("meta.json"),
        serde_json::to_string_pretty(&meta)?.as_bytes(),
    )?;

    warnings
        .push("снапшоты Python-сессии не импортируются: undo начнётся с нового хода".to_string());
    Ok(ImportReport {
        id: name,
        path: dest,
        messages: messages.len(),
        warnings,
    })
}

fn locate(root: &Path, id: &str) -> Result<PathBuf, StoreError> {
    if root.join("session.json").is_file() {
        return Ok(root.to_path_buf());
    }
    let base = if root.join("sessions").is_dir() {
        root.join("sessions")
    } else {
        root.to_path_buf()
    };
    if !base.is_dir() {
        return Err(StoreError::NotFound(format!(
            "{} (нет каталога {})",
            id,
            base.display()
        )));
    }
    let mut matches = Vec::new();
    for entry in std::fs::read_dir(&base)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with(id) && entry.path().join("session.json").is_file() {
            matches.push(entry.path());
        }
    }
    match matches.len() {
        0 => Err(StoreError::NotFound(id.to_string())),
        1 => Ok(matches.remove(0)),
        _ => Err(StoreError::Ambiguous(id.to_string())),
    }
}

fn read_json(path: &Path) -> Result<Value, StoreError> {
    let text = std::fs::read_to_string(path)?;
    Ok(serde_json::from_str(&text)?)
}

fn read_json_opt(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn copy_if_exists(from: &Path, to: &Path) -> Result<(), StoreError> {
    if from.is_file() {
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(from, to)?;
    }
    Ok(())
}

/// Превратить транскрипт Python-версии (Responses API или Chat) в сообщения Chat.
pub(crate) fn convert_transcript(value: &Value) -> Vec<Value> {
    let items: &[Value] = match value {
        Value::Array(items) => items,
        Value::Object(map) => map
            .get("items")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]),
        _ => return Vec::new(),
    };

    let mut out = Vec::new();
    for item in items {
        let Some(object) = item.as_object() else {
            continue;
        };
        let kind = object.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "function_call" => {
                let call_id = object
                    .get("call_id")
                    .or_else(|| object.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("call")
                    .to_string();
                let name = object
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("shell");
                let arguments = object
                    .get("arguments")
                    .and_then(Value::as_str)
                    .unwrap_or("{}");
                out.push(json!({
                    "role": "assistant",
                    "content": "",
                    "tool_calls": [{
                        "id": call_id,
                        "type": "function",
                        "function": { "name": name, "arguments": arguments }
                    }]
                }));
            }
            "function_call_output" => {
                let call_id = object
                    .get("call_id")
                    .and_then(Value::as_str)
                    .unwrap_or("call");
                let output = object.get("output").map(value_text).unwrap_or_default();
                out.push(json!({
                    "role": "tool",
                    "tool_call_id": call_id,
                    "content": output
                }));
            }
            "" | "message" => {
                let role = object.get("role").and_then(Value::as_str).unwrap_or("user");
                if !matches!(role, "user" | "assistant" | "system" | "tool") {
                    continue;
                }
                let content = object.get("content").map(value_text).unwrap_or_default();
                if role == "tool" {
                    let call_id = object
                        .get("tool_call_id")
                        .and_then(Value::as_str)
                        .unwrap_or("call");
                    out.push(json!({
                        "role": "tool",
                        "tool_call_id": call_id,
                        "content": content
                    }));
                } else if let Some(calls) = object.get("tool_calls").and_then(Value::as_array) {
                    out.push(json!({
                        "role": role,
                        "content": content,
                        "tool_calls": calls
                    }));
                } else {
                    out.push(json!({ "role": role, "content": content }));
                }
            }
            _ => {}
        }
    }
    out
}

fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .map(|part| match part {
                Value::String(text) => text.clone(),
                Value::Object(map) => map
                    .get("text")
                    .or_else(|| map.get("content"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                _ => String::new(),
            })
            .collect::<Vec<_>>()
            .join(""),
        Value::Object(map) => map
            .get("text")
            .or_else(|| map.get("content"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        _ => String::new(),
    }
}
