//! Хуки человека на события жизненного цикла (порт `hooks.py`).
//!
//! Настраиваются только в домашнем `config.json` (`hooks`), никогда из репозитория:
//! `on_session_start`, `pre_bash`, `post_bash`, `post_turn`. Каждый получает JSON
//! события на stdin. Ненулевой выход `pre_bash` блокирует команду и возвращает
//! модели причину; остальные хуки наблюдательные и ход не ломают.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const DEFAULT_TIMEOUT_S: f64 = 15.0;
const MAX_TIMEOUT_S: f64 = 120.0;
const MAX_REASON_CHARS: usize = 1000;

/// Один хук: команда и её предел ожидания.
#[derive(Debug, Clone)]
pub struct Spec {
    /// Команда оболочки.
    pub command: String,
    /// Секунды до принудительного завершения.
    pub timeout_s: f64,
}

/// Хуки события из домашнего `config.json`.
#[must_use]
pub fn configured(home: &Path, event: &str) -> Vec<Spec> {
    let Ok(bytes) = std::fs::read(home.join("config.json")) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Vec::new();
    };
    let Some(entries) = value.get("hooks").and_then(|hooks| hooks.get(event)) else {
        return Vec::new();
    };
    let items: Vec<&serde_json::Value> = match entries {
        serde_json::Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };
    let mut specs = Vec::new();
    for item in items {
        match item {
            serde_json::Value::String(command) if !command.trim().is_empty() => specs.push(Spec {
                command: command.trim().to_string(),
                timeout_s: DEFAULT_TIMEOUT_S,
            }),
            serde_json::Value::Object(map) => {
                let Some(command) = map.get("command").and_then(|value| value.as_str()) else {
                    continue;
                };
                if command.trim().is_empty() {
                    continue;
                }
                let timeout_s = map
                    .get("timeout_s")
                    .and_then(|value| value.as_f64())
                    .map(|value| value.clamp(1.0, MAX_TIMEOUT_S))
                    .unwrap_or(DEFAULT_TIMEOUT_S);
                specs.push(Spec {
                    command: command.trim().to_string(),
                    timeout_s,
                });
            }
            _ => {}
        }
    }
    specs
}

/// Выполнить все хуки события; при `blocking` первый ненулевой выход — причина отказа.
pub fn run_event(
    home: &Path,
    event: &str,
    payload: &serde_json::Value,
    cwd: Option<&Path>,
    blocking: bool,
) -> Option<String> {
    let specs = configured(home, event);
    if specs.is_empty() {
        return None;
    }
    let mut body = serde_json::Map::new();
    body.insert(
        "event".to_string(),
        serde_json::Value::String(event.to_string()),
    );
    if let Some(serde_json::Value::Object(map)) = Some(payload) {
        for (key, value) in map {
            body.insert(key.clone(), value.clone());
        }
    }
    let body = format!("{}\n", serde_json::Value::Object(body));
    for spec in specs {
        match run_one(&spec, &body, cwd) {
            Ok(Some(reason)) => return Some(reason),
            Ok(None) => {}
            Err(reason) if blocking => return Some(reason),
            Err(_) => {}
        }
        if !blocking {
            continue;
        }
    }
    None
}

fn run_one(spec: &Spec, body: &str, cwd: Option<&Path>) -> Result<Option<String>, String> {
    let out_path = std::env::temp_dir().join(format!("fh-hook-out-{}", std::process::id()));
    let err_path = std::env::temp_dir().join(format!("fh-hook-err-{}", std::process::id()));
    let out = std::fs::File::create(&out_path).map_err(|err| err.to_string())?;
    let err = std::fs::File::create(&err_path).map_err(|err| err.to_string())?;
    let mut command = if cfg!(windows) {
        let mut command = Command::new("cmd");
        command.args(["/C", &spec.command]);
        command
    } else {
        let mut command = Command::new("sh");
        command.args(["-c", &spec.command]);
        command
    };
    if let Some(cwd) = cwd.filter(|path| path.is_dir()) {
        command.current_dir(cwd);
    }
    let mut child = match command
        .stdin(Stdio::piped())
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err))
        .spawn()
    {
        Ok(child) => child,
        Err(err) => {
            cleanup(&out_path, &err_path);
            return Err(format!("hook could not run ({err})"));
        }
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(body.as_bytes());
    }
    let started = Instant::now();
    let timeout = Duration::from_secs_f64(spec.timeout_s);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => break None,
        }
    };
    let stdout = std::fs::read_to_string(&out_path).unwrap_or_default();
    let stderr = std::fs::read_to_string(&err_path).unwrap_or_default();
    cleanup(&out_path, &err_path);
    let Some(status) = status else {
        return Err(format!("hook timed out after {}s", spec.timeout_s));
    };
    if status.success() {
        return Ok(None);
    }
    let reason = if !stderr.trim().is_empty() {
        stderr.trim()
    } else {
        stdout.trim()
    };
    if reason.is_empty() {
        Ok(Some(format!(
            "hook exited with status {}",
            status.code().unwrap_or(-1)
        )))
    } else {
        Ok(Some(reason.chars().take(MAX_REASON_CHARS).collect()))
    }
}

fn cleanup(out: &PathBuf, err: &PathBuf) {
    let _ = std::fs::remove_file(out);
    let _ = std::fs::remove_file(err);
}

/// Хуки сессии: pre/post для команд и уведомление о старте.
#[derive(Debug, Clone)]
pub struct Attached {
    /// Домашний каталог с `config.json`.
    pub home: PathBuf,
    /// Рабочий каталог хука.
    pub cwd: PathBuf,
}

impl Attached {
    /// Пустые хуки для каталога.
    #[must_use]
    pub fn new(home: &Path, cwd: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
            cwd: cwd.to_path_buf(),
        }
    }

    /// Заблокировать команду, если `pre_bash` так решил.
    pub fn pre_bash(&self, session: &str, command: &str) -> Option<String> {
        let payload = serde_json::json!({
            "session": session,
            "cwd": self.cwd.display().to_string(),
            "command": command,
        });
        run_event(&self.home, "pre_bash", &payload, Some(&self.cwd), true)
    }

    /// Уведомить о завершённой команде.
    pub fn post_bash(&self, session: &str, command: &str, exit_code: i32, duration_s: f64) {
        let payload = serde_json::json!({
            "session": session,
            "cwd": self.cwd.display().to_string(),
            "command": command,
            "exit_code": exit_code,
            "duration_s": (duration_s * 1000.0).round() / 1000.0,
        });
        let _ = run_event(&self.home, "post_bash", &payload, Some(&self.cwd), false);
    }

    /// Уведомить о старте сессии.
    pub fn on_session_start(&self, session: &str) {
        let payload = serde_json::json!({
            "session": session,
            "cwd": self.cwd.display().to_string(),
        });
        let _ = run_event(
            &self.home,
            "on_session_start",
            &payload,
            Some(&self.cwd),
            false,
        );
    }

    /// Уведомить о завершённом ходе.
    pub fn post_turn(&self, session: &str, turn: u32) {
        let payload = serde_json::json!({
            "session": session,
            "cwd": self.cwd.display().to_string(),
            "turn": turn,
        });
        let _ = run_event(&self.home, "post_turn", &payload, Some(&self.cwd), false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fh-hooks-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        dir
    }

    #[test]
    fn reads_specs_from_config() {
        let home = temp("specs");
        std::fs::write(
            home.join("config.json"),
            r#"{"hooks":{"pre_bash":["check.sh",{"command":"audit.sh","timeout_s":5}]}}"#,
        )
        .expect("write");
        let specs = configured(&home, "pre_bash");
        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].command, "check.sh");
        assert_eq!(specs[0].timeout_s, DEFAULT_TIMEOUT_S);
        assert_eq!(specs[1].command, "audit.sh");
        assert_eq!(specs[1].timeout_s, 5.0);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn blocking_hook_returns_its_reason() {
        let home = temp("reason");
        std::fs::write(
            home.join("config.json"),
            r#"{"hooks":{"pre_bash":["echo blocked 1>&2 & exit 3"]}}"#,
        )
        .expect("write");
        let reason = run_event(
            &home,
            "pre_bash",
            &serde_json::json!({"command": "dir"}),
            None,
            true,
        );
        assert_eq!(reason.as_deref(), Some("blocked"));
        let _ = std::fs::remove_dir_all(&home);
    }
}
