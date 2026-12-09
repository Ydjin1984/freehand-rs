//! Ядро агента: транскрипт, цикл вызова модели и инструментов, события.
//!
//! W1: один инструмент `shell`, один провайдер (`openai-chat`), запись
//! транскрипта в файл прогона. Сессии и undo — W2.

mod compaction;
mod context;
mod events;
mod message;

pub use compaction::{
    settings as compaction_settings, threshold as compaction_threshold,
    validate as compaction_validate, Checkpoint as CompactionCheckpoint,
    Settings as CompactionSettings,
};
pub use context::{context_block, skill_list};
pub use message::{ContentPart, Message, Role, SessionMeta, ToolCall};

/// Версия ядра.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fh_providers::{ChatClient, Delta, ProviderError};
use fh_shell::{Outcome, RunResult, ShellConfig, ShellMode};
use serde_json::{json, Value};
use thiserror::Error;
use tokio_util::sync::CancellationToken;

pub use events::{Event, SeqEvent};
pub use fh_shell::ShellMode as ShellPolicy;

/// Системный промпт (upstream-текст, адаптированный под `shell`).
pub const SYSTEM_PROMPT: &str = include_str!("prompt.md");

/// Ошибка прогона.
#[derive(Debug, Error)]
pub enum AgentError {
    /// Ошибка провайдера.
    #[error("провайдер: {0}")]
    Provider(#[from] ProviderError),
    /// Обрыв или ошибка потока.
    #[error("поток: {0}")]
    Stream(String),
    /// Транскрипт не удалось прочитать или записать.
    #[error("транскрипт: {0}")]
    Transcript(String),
}

/// Изображение, приложенное к сообщению.
#[derive(Debug, Clone)]
pub struct ImageInput {
    /// MIME-тип.
    pub mime: String,
    /// Данные в base64.
    pub base64: String,
}

/// Приёмник расхода токенов за запрос.
#[derive(Clone)]
pub struct UsageSink(Arc<dyn Fn(u64, u64, u64) + Send + Sync>);

impl UsageSink {
    /// Новый приёмник.
    pub fn new(report: impl Fn(u64, u64, u64) + Send + Sync + 'static) -> Self {
        Self(Arc::new(report))
    }

    /// Сообщить расход: вход и выход.
    pub fn report(&self, input_tokens: u64, output_tokens: u64, cached_tokens: u64) {
        (self.0)(input_tokens, output_tokens, cached_tokens);
    }
}

impl std::fmt::Debug for UsageSink {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("UsageSink")
    }
}

/// Настройки прогона.
#[derive(Debug, Clone)]
pub struct AgentConfig {
    /// Максимум ходов.
    pub max_turns: u32,
    /// Файл транскрипта прогона.
    pub transcript_path: PathBuf,
    /// Системный промпт.
    pub system_prompt: String,
    /// Сообщения для возобновления сессии; пусто — новая сессия.
    pub initial_messages: Vec<Value>,
    /// Рабочий каталог (для снапшотов ходов).
    pub workdir: PathBuf,
    /// Каталог сессии; None — без снапшотов.
    pub session_dir: Option<PathBuf>,
    /// Приёмник расхода токенов (для метра интерфейса).
    pub usage_sink: Option<UsageSink>,
    /// Контекст первого сообщения: среда, инструкции, skills.
    pub context: String,
    /// Добавлять статусную строку после каждого хода.
    pub status_line: bool,
    /// Изображения к новой задаче.
    pub images: Vec<ImageInput>,
    /// Настройки сжатия контекста.
    pub compaction: CompactionSettings,
    /// Окно контекста модели, если известно.
    pub context_window: Option<u64>,
    /// Имя провайдера: входит в отпечаток запроса и выбор переопределений.
    pub provider: String,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            max_turns: 100,
            transcript_path: std::env::temp_dir().join("freehand-rs-transcript.json"),
            system_prompt: SYSTEM_PROMPT.to_string(),
            initial_messages: Vec::new(),
            workdir: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            session_dir: None,
            usage_sink: None,
            context: String::new(),
            status_line: true,
            images: Vec::new(),
            compaction: CompactionSettings::default(),
            context_window: None,
            provider: "openai-chat".to_string(),
        }
    }
}

/// Исполнитель команд: подменяется в тестах паритета.
pub trait ToolExecutor: Send + Sync {
    /// Выполнить команду.
    fn run<'a>(
        &'a self,
        command: &'a str,
        timeout: Option<Duration>,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn std::future::Future<Output = RunResult> + Send + 'a>>;
}

/// Исполнитель поверх `fh-shell`.
pub struct ShellExecutor {
    /// Конфигурация оболочки.
    pub cfg: ShellConfig,
}

impl ShellExecutor {
    /// Новый исполнитель.
    pub fn new(cfg: ShellConfig) -> Self {
        Self { cfg }
    }
}

impl ToolExecutor for ShellExecutor {
    fn run<'a>(
        &'a self,
        command: &'a str,
        timeout: Option<Duration>,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn std::future::Future<Output = RunResult> + Send + 'a>> {
        let mut cfg = self.cfg.clone();
        if let Some(timeout) = timeout {
            cfg.timeout = timeout;
        }
        Box::pin(async move { fh_shell::run(command, &cfg, cancel).await })
    }
}

/// Описание инструмента для модели: фактическая оболочка и её синтаксис.
pub fn shell_tool(description: &str) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "shell",
            "description": description,
            "parameters": {
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "The command to run." },
                    "timeout_s": { "type": "integer", "description": "Optional timeout in seconds." }
                },
                "required": ["command"]
            }
        }
    })
}

#[derive(Default)]
struct PendingCall {
    id: String,
    name: String,
    args: String,
}

fn emit(on_event: &mut (dyn FnMut(&SeqEvent) + Send), seq: &mut u64, event: Event) {
    *seq += 1;
    let wrapped = SeqEvent { seq: *seq, event };
    on_event(&wrapped);
}

fn truncate_preview(text: &str, limit: usize) -> String {
    let mut out: String = text.chars().take(limit).collect();
    if text.chars().count() > limit {
        out.push('…');
    }
    out
}

fn write_transcript(path: &Path, messages: &[Value]) -> Result<(), AgentError> {
    let text = serde_json::to_string_pretty(messages)
        .map_err(|e| AgentError::Transcript(e.to_string()))?;
    fh_store::atomic_write(path, text.as_bytes()).map_err(|e| AgentError::Transcript(e.to_string()))
}

/// Закрыть чекпоинт хода, если он был открыт: undo перестаёт отказывать.
fn finish_snapshot(snapshots: Option<&fh_store::Snapshots>, checkpoint: Option<&String>) {
    if let (Some(snapshots), Some(checkpoint)) = (snapshots, checkpoint) {
        let _ = snapshots.finish(checkpoint);
    }
}

fn read_transcript(path: &Path) -> Option<Vec<Value>> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<Vec<Value>>(&text).ok()
}

/// Полный вывод вызова для интерфейса: (call_id, stdout, stderr).
///
/// Отдельный канал, а не поле события: NDJSON и паритет W1 не меняются.
pub type OutputSink<'a> = &'a (dyn Fn(&str, &str, &str) + Send + Sync);

/// Один прогон задачи. Возвращает финальный текст модели.
pub async fn run_task(
    client: &ChatClient,
    executor: &dyn ToolExecutor,
    cfg: &AgentConfig,
    task: &str,
    cancel: CancellationToken,
    on_event: &mut (dyn FnMut(&SeqEvent) + Send),
) -> Result<String, AgentError> {
    run_task_with(client, executor, cfg, task, cancel, on_event, None).await
}

/// Прогон с полным выводом инструментов для интерфейса.
#[allow(clippy::too_many_arguments)]
pub async fn run_task_with(
    client: &ChatClient,
    executor: &dyn ToolExecutor,
    cfg: &AgentConfig,
    task: &str,
    cancel: CancellationToken,
    on_event: &mut (dyn FnMut(&SeqEvent) + Send),
    on_output: Option<OutputSink<'_>>,
) -> Result<String, AgentError> {
    let tool = shell_tool(&fh_shell::tool_description(&ShellConfig::default()));
    let snapshots = cfg
        .session_dir
        .as_ref()
        .map(|dir| fh_store::Snapshots::new(dir, &cfg.workdir));
    let system_message = json!({ "role": "system", "content": cfg.system_prompt.replace("{transcript_path}", &cfg.transcript_path.display().to_string()).replace("{image_part}", "(image)") });
    let system_text = system_message
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    // Возобновление: история сессии плюс новая задача; системный промпт уже в ней.
    let mut messages = if cfg.initial_messages.is_empty() {
        let first = format!("{}{}", cfg.context, task);
        vec![
            system_message,
            json!({ "role": "user", "content": user_content(&first, &cfg.images) }),
        ]
    } else {
        let mut messages = cfg.initial_messages.clone();
        if messages
            .first()
            .and_then(|message| message.get("role"))
            .and_then(Value::as_str)
            != Some("system")
        {
            messages.insert(0, system_message);
        }
        messages.push(json!({ "role": "user", "content": user_content(task, &cfg.images) }));
        messages
    };
    write_transcript(&cfg.transcript_path, &messages)?;

    let mut seq = 0u64;
    let started = Instant::now();
    let mut model_calls = 0u64;
    let mut input_tokens = 0u64;
    let mut output_tokens = 0u64;
    let mut cached_tokens = 0u64;
    let mut last_context = 0u64;
    let request_key = compaction::request_fingerprint(
        client.model(),
        &cfg.provider,
        &system_text,
        std::slice::from_ref(&tool),
    );
    let mut compaction_baseline: Option<CompactionCheckpoint> = None;
    let mut overflow_compacted = false;

    'turns: for turn in 1..=cfg.max_turns {
        model_calls = model_calls.saturating_add(1);
        let checkpoint = snapshots.as_ref().and_then(|snaps| {
            snaps
                .checkpoint(&format!("turn {turn}"), Some(turn))
                .ok()
                .flatten()
        });
        emit(on_event, &mut seq, Event::TurnStarted { turn_id: turn });

        if cancel.is_cancelled() {
            emit(
                on_event,
                &mut seq,
                Event::Error {
                    message: "отменено".into(),
                },
            );
            finish_snapshot(snapshots.as_ref(), checkpoint.as_ref());
            return Err(AgentError::Stream("отменено".into()));
        }

        if !overflow_compacted {
            compact_context(
                client,
                cfg,
                &mut messages,
                &tool,
                false,
                &mut compaction_baseline,
                &request_key,
                on_event,
                &mut seq,
            )
            .await;
        }

        let mut rx = match client.stream(&messages, std::slice::from_ref(&tool)).await {
            Ok(rx) => rx,
            Err(err) => {
                if !overflow_compacted
                    && recall_after_overflow(
                        client,
                        cfg,
                        &mut messages,
                        &tool,
                        &err,
                        &mut compaction_baseline,
                        &request_key,
                        on_event,
                        &mut seq,
                    )
                    .await
                {
                    overflow_compacted = true;
                    finish_snapshot(snapshots.as_ref(), checkpoint.as_ref());
                    continue 'turns;
                }
                emit(
                    on_event,
                    &mut seq,
                    Event::Error {
                        message: err.to_string(),
                    },
                );
                finish_snapshot(snapshots.as_ref(), checkpoint.as_ref());
                return Err(AgentError::Provider(err));
            }
        };

        let mut text = String::new();
        let mut calls: BTreeMap<usize, PendingCall> = BTreeMap::new();

        while let Some(item) = rx.recv().await {
            match item {
                Ok(Delta::Text(delta)) => {
                    text.push_str(&delta);
                    emit(
                        on_event,
                        &mut seq,
                        Event::Text {
                            turn_id: turn,
                            delta,
                        },
                    );
                }
                Ok(Delta::ToolCall {
                    index,
                    id,
                    name,
                    args,
                }) => {
                    let entry = calls.entry(index).or_default();
                    if let Some(id) = id {
                        entry.id = id;
                    }
                    if let Some(name) = name {
                        entry.name.push_str(&name);
                    }
                    if let Some(args) = args {
                        entry.args.push_str(&args);
                    }
                }
                Ok(Delta::Finish(_)) => {}
                Ok(Delta::Usage {
                    input_tokens: request_input,
                    output_tokens: request_output,
                    cached_tokens: request_cached,
                }) => {
                    input_tokens = input_tokens.saturating_add(request_input);
                    output_tokens = output_tokens.saturating_add(request_output);
                    cached_tokens = cached_tokens.saturating_add(request_cached);
                    last_context = request_input;
                    if let Some(sink) = &cfg.usage_sink {
                        sink.report(request_input, request_output, request_cached);
                    }
                }
                Err(err) => {
                    if !overflow_compacted
                        && recall_after_overflow(
                            client,
                            cfg,
                            &mut messages,
                            &tool,
                            &err,
                            &mut compaction_baseline,
                            &request_key,
                            on_event,
                            &mut seq,
                        )
                        .await
                    {
                        overflow_compacted = true;
                        finish_snapshot(snapshots.as_ref(), checkpoint.as_ref());
                        continue 'turns;
                    }
                    emit(
                        on_event,
                        &mut seq,
                        Event::Error {
                            message: err.to_string(),
                        },
                    );
                    finish_snapshot(snapshots.as_ref(), checkpoint.as_ref());
                    return Err(AgentError::Provider(err));
                }
            }
        }

        // Отметка о фактическом расходе: следующий расчёт контекста не
        // переоценивает всю историю заново.
        if cfg.compaction.enabled && last_context > 0 {
            compaction_baseline = Some(compaction::checkpoint(
                &messages[1..],
                &request_key,
                last_context,
            ));
        }

        // Модель закончила без инструментов — это финальный ответ.
        if calls.is_empty() {
            messages.push(json!({ "role": "assistant", "content": text }));
            append_status(
                &mut messages,
                cfg,
                model_calls,
                last_context,
                input_tokens,
                output_tokens,
                cached_tokens,
                started,
            );
            write_transcript(&cfg.transcript_path, &messages)?;
            finish_snapshot(snapshots.as_ref(), checkpoint.as_ref());
            emit(on_event, &mut seq, Event::TurnFinished { turn_id: turn });
            emit(
                on_event,
                &mut seq,
                Event::Result {
                    text: text.clone(),
                    turns: turn,
                },
            );
            return Ok(text);
        }

        let mut assistant = json!({ "role": "assistant", "content": text });
        let mut tool_calls_json = Vec::new();
        for call in calls.values() {
            tool_calls_json.push(json!({
                "id": call.id,
                "type": "function",
                "function": { "name": call.name, "arguments": call.args }
            }));
        }
        assistant["tool_calls"] = Value::Array(tool_calls_json);
        messages.push(assistant);
        write_transcript(&cfg.transcript_path, &messages)?;

        for call in calls.values() {
            let call_id = call.id.clone();
            let parsed: Result<Value, _> = serde_json::from_str(&call.args);
            let (command, timeout_s) = match parsed {
                Ok(value) => (
                    value
                        .get("command")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    value.get("timeout_s").and_then(Value::as_u64),
                ),
                Err(err) => {
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": call_id,
                        "content": format!("invalid tool arguments: {err}")
                    }));
                    emit(
                        on_event,
                        &mut seq,
                        Event::ToolFinished {
                            turn_id: turn,
                            call_id,
                            outcome: "denied".into(),
                            reason: Some("bad_arguments".into()),
                            exit_code: None,
                            duration_ms: 0,
                            stdout_bytes: 0,
                            stderr_bytes: 0,
                            truncated: false,
                            stderr_preview: String::new(),
                        },
                    );
                    continue;
                }
            };

            let Some(command) = command else {
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": call_id,
                    "content": "missing required argument: command"
                }));
                emit(
                    on_event,
                    &mut seq,
                    Event::ToolFinished {
                        turn_id: turn,
                        call_id,
                        outcome: "denied".into(),
                        reason: Some("missing_command".into()),
                        exit_code: None,
                        duration_ms: 0,
                        stdout_bytes: 0,
                        stderr_bytes: 0,
                        truncated: false,
                        stderr_preview: String::new(),
                    },
                );
                continue;
            };

            emit(
                on_event,
                &mut seq,
                Event::ToolStarted {
                    turn_id: turn,
                    call_id: call_id.clone(),
                    name: call.name.clone(),
                    command: command.clone(),
                },
            );

            let result = executor
                .run(&command, timeout_s.map(Duration::from_secs), cancel.clone())
                .await;
            if let Some(sink) = on_output {
                sink(&call_id, &result.stdout, &result.stderr);
            }

            if cancel.is_cancelled() && result.outcome != Outcome::Cancelled {
                // отмена уже отражена исходом; иначе просто не продолжаем
            }

            let content = format!(
                "command: {command}\noutcome: {}\nexit_code: {}\nstdout:\n{}\nstderr:\n{}",
                result.outcome.kind(),
                result
                    .outcome
                    .exit_code()
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "null".into()),
                result.stdout,
                result.stderr
            );
            messages.push(json!({
                "role": "tool",
                "tool_call_id": call_id,
                "content": content
            }));

            emit(
                on_event,
                &mut seq,
                Event::ToolFinished {
                    turn_id: turn,
                    call_id,
                    outcome: result.outcome.kind().to_string(),
                    reason: result.outcome.reason().map(str::to_string),
                    exit_code: result.outcome.exit_code(),
                    duration_ms: result.duration.as_millis() as u64,
                    stdout_bytes: result.stdout_bytes,
                    stderr_bytes: result.stderr_bytes,
                    truncated: result.truncated,
                    stderr_preview: truncate_preview(&result.stderr, 300),
                },
            );
        }

        append_status(
            &mut messages,
            cfg,
            model_calls,
            last_context,
            input_tokens,
            output_tokens,
            cached_tokens,
            started,
        );
        write_transcript(&cfg.transcript_path, &messages)?;
        finish_snapshot(snapshots.as_ref(), checkpoint.as_ref());
        emit(on_event, &mut seq, Event::TurnFinished { turn_id: turn });

        // Модель могла отредактировать транскрипт между ходами.
        if let Some(edited) = read_transcript(&cfg.transcript_path) {
            if edited != messages {
                messages = edited;
            }
        }

        if cancel.is_cancelled() {
            emit(
                on_event,
                &mut seq,
                Event::Error {
                    message: "отменено".into(),
                },
            );
            finish_snapshot(snapshots.as_ref(), checkpoint.as_ref());
            return Err(AgentError::Stream("отменено".into()));
        }
    }

    emit(
        on_event,
        &mut seq,
        Event::Error {
            message: format!("достигнут максимум ходов: {}", cfg.max_turns),
        },
    );
    Err(AgentError::Stream("max_turns".into()))
}

/// Сжать контекст, если включено и есть что сворачивать.
///
/// Возвращает `true`, если транскрипт заменён сводкой. Ошибки не поднимаются:
/// исходная история остаётся главной, а событие `compaction_failed` объясняет
/// отказ (как в оригинале).
#[allow(clippy::too_many_arguments)]
async fn compact_context(
    client: &ChatClient,
    cfg: &AgentConfig,
    messages: &mut Vec<Value>,
    tool: &Value,
    force: bool,
    baseline: &mut Option<CompactionCheckpoint>,
    request_key: &str,
    on_event: &mut (dyn FnMut(&SeqEvent) + Send),
    seq: &mut u64,
) -> bool {
    if !cfg.compaction.enabled {
        return false;
    }
    let Some(system) = messages.first() else {
        return false;
    };
    if system.get("role").and_then(Value::as_str) != Some("system") {
        return false;
    }
    let system_text = system
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let tools = vec![tool.clone()];
    let config = json!({ "context_window": cfg.context_window });
    let before = compaction::context_tokens(
        &system_text,
        &tools,
        &messages[1..],
        baseline.as_ref(),
        request_key,
    );
    let limit = compaction::threshold(&config, &cfg.compaction);
    let reason = if force { "overflow" } else { "threshold" };
    if !force && limit.is_none_or(|limit| before <= limit) {
        return false;
    }
    let Some(prepared) = compaction::prepare(&messages[1..], cfg.compaction.keep_recent_tokens)
    else {
        return false;
    };

    emit(
        on_event,
        seq,
        Event::CompactionStarted {
            tokens_before: before,
            reason: reason.to_string(),
        },
    );

    let mut tasks: Vec<(Vec<Value>, String, bool)> =
        vec![(prepared.history.clone(), prepared.previous.clone(), false)];
    if !prepared.prefix.is_empty() {
        tasks.push((prepared.prefix.clone(), String::new(), true));
    }
    let mut parts: Vec<String> = Vec::new();
    for (items, previous, split) in tasks {
        if items.is_empty() && previous.is_empty() {
            continue;
        }
        let content = compaction::prompt(&items, &previous, split);
        let request = vec![
            json!({ "role": "system", "content": compaction::SYSTEM }),
            json!({ "role": "user", "content": content }),
        ];
        let mut rx = match client.stream(&request, &[]).await {
            Ok(rx) => rx,
            Err(err) => {
                emit(
                    on_event,
                    seq,
                    Event::CompactionFailed {
                        error: err.to_string(),
                    },
                );
                return false;
            }
        };
        let mut text = String::new();
        let mut used_tools = false;
        while let Some(item) = rx.recv().await {
            match item {
                Ok(Delta::Text(delta)) => text.push_str(&delta),
                Ok(Delta::ToolCall { .. }) => used_tools = true,
                Ok(_) => {}
                Err(err) => {
                    emit(
                        on_event,
                        seq,
                        Event::CompactionFailed {
                            error: err.to_string(),
                        },
                    );
                    return false;
                }
            }
        }
        let reply = text.trim();
        if used_tools || reply.is_empty() {
            emit(
                on_event,
                seq,
                Event::CompactionFailed {
                    error: "the summary was empty, incomplete, refused, or contained tool calls"
                        .to_string(),
                },
            );
            return false;
        }
        parts.push(if split {
            format!("## Current Task (Early Messages)\n{reply}")
        } else {
            reply.to_string()
        });
    }

    let summary = parts.join("\n\n");
    let mut replacement = vec![json!({
        "role": "user",
        "content": format!("{}{}{}", compaction::PREFIX, summary, compaction::SUFFIX),
    })];
    replacement.extend(prepared.kept.iter().cloned());
    if summary.is_empty()
        || compaction::estimate(&Value::Array(replacement.clone()))
            >= compaction::estimate(&Value::Array(messages[1..].to_vec()))
    {
        emit(
            on_event,
            seq,
            Event::CompactionFailed {
                error: "the summary would not reduce the context".to_string(),
            },
        );
        return false;
    }

    let old_items = messages.len() - 1;
    let new_items = replacement.len();
    messages.truncate(1);
    messages.extend(replacement);
    *baseline = None;
    let after = compaction::context_tokens(&system_text, &tools, &messages[1..], None, request_key);
    emit(
        on_event,
        seq,
        Event::Compaction {
            tokens_before: before,
            estimated_tokens_after: after,
            old_items,
            new_items,
            reason: reason.to_string(),
        },
    );
    true
}

/// Принудительное сжатие после ответа «контекст не помещается».
#[allow(clippy::too_many_arguments)]
async fn recall_after_overflow(
    client: &ChatClient,
    cfg: &AgentConfig,
    messages: &mut Vec<Value>,
    tool: &Value,
    error: &ProviderError,
    baseline: &mut Option<CompactionCheckpoint>,
    request_key: &str,
    on_event: &mut (dyn FnMut(&SeqEvent) + Send),
    seq: &mut u64,
) -> bool {
    if !compaction::overflow(error) {
        return false;
    }
    compact_context(
        client,
        cfg,
        messages,
        tool,
        true,
        baseline,
        request_key,
        on_event,
        seq,
    )
    .await
}

fn user_content(text: &str, images: &[ImageInput]) -> Value {
    if images.is_empty() {
        return json!(text);
    }
    let mut parts = vec![json!({ "type": "text", "text": text })];
    for image in images {
        parts.push(json!({
            "type": "image_url",
            "image_url": {
                "url": format!("data:{};base64,{}", image.mime, image.base64)
            }
        }));
    }
    Value::Array(parts)
}

#[allow(clippy::too_many_arguments)]
fn append_status(
    messages: &mut Vec<Value>,
    cfg: &AgentConfig,
    turn: u64,
    context: u64,
    input: u64,
    output: u64,
    cached: u64,
    started: Instant,
) {
    if !cfg.status_line {
        return;
    }
    let seconds = started.elapsed().as_secs_f64();
    let window = match cfg.context_window {
        Some(window) => format!(" / {}", thousands(window)),
        None => String::new(),
    };
    let note = format!(
        "[harness] turn {turn} | context {}{window} tokens | total in {} (cached {}) out {} | {:.1} min elapsed",
        thousands(context),
        thousands(input),
        thousands(cached),
        thousands(output),
        seconds / 60.0
    );
    messages.push(json!({ "role": "user", "content": note }));
}

/// Число с разделителями тысяч, как в статусной строке оригинала.
fn thousands(number: u64) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Начало свёрнутой истории в первом сообщении сессии.
#[must_use]
pub fn compaction_prefix() -> &'static str {
    compaction::PREFIX
}

/// Строка режима оболочки для CLI.
pub fn parse_shell_mode(deny: bool, dry_run: bool) -> ShellMode {
    if deny {
        ShellMode::Deny
    } else if dry_run {
        ShellMode::DryRun
    } else {
        ShellMode::Allow
    }
}

#[cfg(test)]
#[cfg(test)]
mod image_tests {
    use super::*;

    #[test]
    fn text_only_is_a_string() {
        assert_eq!(user_content("привет", &[]), json!("привет"));
    }

    #[test]
    fn images_become_content_parts() {
        let images = vec![ImageInput {
            mime: "image/png".into(),
            base64: "AAA".into(),
        }];
        let value = user_content("смотри", &images);
        let parts = value.as_array().expect("parts");
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[1]["type"], "image_url");
        assert!(parts[1]["image_url"]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,"));
    }
}

#[cfg(test)]
mod usage_tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn sink_reports_input_and_output() {
        let total = Arc::new(AtomicU64::new(0));
        let sink = UsageSink::new({
            let total = Arc::clone(&total);
            move |input, output, _cached| {
                total.fetch_add(input + output, Ordering::SeqCst);
            }
        });
        sink.report(3, 4, 0);
        assert_eq!(total.load(Ordering::SeqCst), 7);
    }
}
