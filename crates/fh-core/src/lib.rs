//! Ядро агента: транскрипт, цикл вызова модели и инструментов, события.
//!
//! W1: один инструмент `shell`, один провайдер (`openai-chat`), запись
//! транскрипта в файл прогона. Сессии и undo — W2.

mod commands;
mod compaction;
mod context;
mod events;
mod hooks;
mod message;
pub mod progress;

pub use commands::{available as command_list, expand as expand_command, Command, CommandKind};
pub use compaction::{
    settings as compaction_settings, threshold as compaction_threshold,
    validate as compaction_validate, Checkpoint as CompactionCheckpoint,
    Settings as CompactionSettings,
};
pub use context::{context_block, skill_list};
pub use hooks::{configured as configured_hooks, run_event as run_hook, Attached as HookSet};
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

/// Что дописывается к промпту в интерактивной сессии (текст оригинала).
pub const INTERACTIVE_NOTE: &str =
    "\nThis is an interactive session with a person. A reply without a tool call ends your turn and is \
shown to them; their next message continues the session.\n";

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
    /// Прогон остановлен условием, а не ошибкой: код выхода 0.
    #[error("{summary}")]
    Stopped {
        /// Причина остановки.
        status: RunStatus,
        /// Что показать человеку.
        summary: String,
    },
}

/// Чем закончился прогон без ошибки.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    /// Достигнут `max_turns`.
    MaxTurns,
    /// Контекст не помещается в окно модели.
    ContextFull,
    /// Достигнут `max_cost_usd`.
    MaxCost,
    /// Исчерпан лимит подписки.
    UsageLimit,
    /// Модель отказалась отвечать.
    Refusal,
}

impl RunStatus {
    /// Строка статуса как в оригинале.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MaxTurns => "stopped_max_turns",
            Self::ContextFull => "context_full",
            Self::MaxCost => "stopped_max_cost",
            Self::UsageLimit => "stopped_usage_limit",
            Self::Refusal => "stopped_refusal",
        }
    }

    /// Код выхода headless-прогона: 1 только у лимита подписки.
    #[must_use]
    pub fn exit_code(self) -> i32 {
        match self {
            Self::UsageLimit => 1,
            _ => 0,
        }
    }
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

/// Хук перед командой: `Some(причина)` блокирует вызов.
pub type PreBashHook = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;
/// Хук после команды: (команда, код выхода, секунды).
pub type PostBashHook = Arc<dyn Fn(&str, i32, f64) + Send + Sync>;
/// Хук после хода: номер хода.
pub type PostTurnHook = Arc<dyn Fn(u32) + Send + Sync>;

/// Настройки прогона.
#[derive(Clone)]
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
    /// Каталог полного вывода команд (`outputs/` сессии); None — файлы не пишутся.
    pub out_dir: Option<PathBuf>,
    /// Цены модели за миллион токенов; None — стоимость неизвестна и не показывается.
    pub pricing: Option<fh_store::Pricing>,
    /// Предел стоимости прогона в долларах.
    pub max_cost_usd: Option<f64>,
    /// Просить модель коротко отчитываться о прогрессе.
    pub progress_updates: bool,
    /// Очередь сообщений внутри прогона.
    pub steering: Option<Steering>,
    /// Хук перед командой: `Some(причина)` блокирует вызов (hooks.py, pre_bash).
    pub pre_bash: Option<PreBashHook>,
    /// Хук после команды: (команда, код выхода, секунды).
    pub post_bash: Option<PostBashHook>,
    /// Хук после хода: номер хода (hooks.py, post_turn).
    pub post_turn: Option<PostTurnHook>,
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
            out_dir: None,
            pricing: None,
            max_cost_usd: None,
            progress_updates: false,
            steering: None,
            pre_bash: None,
            post_bash: None,
            post_turn: None,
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

/// Инструкция к обязательному аргументу `description` (текст оригинала).
pub const DESCRIPTION_ARG: &str = "Required: a clear, concise description of what this command does, in active voice and in the \
person's language. Never use words like 'complex' or 'risk'; just describe what it does. \
Use plain words, not internal reasoning. Do not echo the command's text, flags or file paths: \
the person often reads this description without seeing the command. \
For simple commands (git, npm, standard CLI tools), keep it brief (about 5–10 English words, \
or similarly concise in the person's language): \
ls → 'List files in current directory'; git status → 'Show working tree status'; \
npm install → 'Install package dependencies'. \
For commands harder to parse at a glance (pipes, obscure flags, etc.), add enough context to \
clarify what they do: find . -name '*.tmp' -delete → 'Find and delete temporary files recursively'; \
git reset --hard origin/main → 'Discard all local changes and match remote main'; \
curl -s url | jq '.data[]' → 'Fetch JSON from URL and extract data array elements'.";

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
                    "command": { "type": "string" },
                    "timeout_s": {
                        "type": "integer",
                        "description": "seconds before the command is killed"
                    },
                    "description": {
                        "type": "string",
                        "description": DESCRIPTION_ARG
                    }
                },
                "required": ["command", "description"],
                "additionalProperties": false
            }
        }
    })
}

/// Очередь сообщений, приходящих в живой прогон (steering).
///
/// Человек может дописать указание, пока модель работает: текст уходит в
/// следующий запрос, не дожидаясь конца прогона.
#[derive(Debug, Clone, Default)]
pub struct Steering {
    queue: Arc<std::sync::Mutex<Vec<String>>>,
}

impl Steering {
    /// Пустая очередь.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Положить сообщение; его увидит ближайший запрос.
    pub fn push(&self, text: impl Into<String>) {
        if let Ok(mut queue) = self.queue.lock() {
            queue.push(text.into());
        }
    }

    /// Снять конкретное сообщение (если его ещё не забрали).
    pub fn remove(&self, text: &str) -> bool {
        if let Ok(mut queue) = self.queue.lock() {
            if let Some(index) = queue.iter().position(|item| item == text) {
                queue.remove(index);
                return true;
            }
        }
        false
    }

    /// Забрать последнее сообщение (человек передумал).
    #[must_use]
    pub fn take_last(&self) -> Option<String> {
        self.queue.lock().ok()?.pop()
    }

    /// Забрать все накопившиеся сообщения.
    #[must_use]
    pub fn drain(&self) -> Vec<String> {
        self.queue
            .lock()
            .map(|mut queue| std::mem::take(&mut *queue))
            .unwrap_or_default()
    }
}

/// Расход токенов запроса сводки: входит в метр и стоимость прогона.
#[derive(Debug, Clone, Copy, Default)]
struct SummaryUsage {
    input: u64,
    output: u64,
    cached: u64,
}

impl SummaryUsage {
    /// Перенести расход сводки в общие счётчики и стоимость.
    fn apply(
        &mut self,
        cfg: &AgentConfig,
        input: &mut u64,
        output: &mut u64,
        cached: &mut u64,
        cost: &mut f64,
    ) {
        *input = input.saturating_add(self.input);
        *output = output.saturating_add(self.output);
        *cached = cached.saturating_add(self.cached);
        if let Some(pricing) = &cfg.pricing {
            *cost += pricing.cost(self.input, self.output, self.cached);
        }
        *self = Self::default();
    }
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

/// Переполнение контекста — статус `context_full`, иначе ошибка провайдера.
fn stop_reason(cfg: &AgentConfig, last_context: u64, err: ProviderError) -> AgentError {
    if compaction::overflow(&err) {
        let window = match cfg.context_window {
            Some(window) => format!(" of {}", thousands(window)),
            None => String::new(),
        };
        return AgentError::Stopped {
            status: RunStatus::ContextFull,
            summary: format!(
                "the context no longer fits the model's window{window} tokens \
(last request: {} tokens before this turn)",
                thousands(last_context)
            ),
        };
    }
    AgentError::Provider(err)
}

/// Предел вывода инструмента, который видит модель (как `tool_output_max_chars`).
const TOOL_OUTPUT_MAX_CHARS: usize = 40_000;

/// Чем закрывается вызов, прерванный человеком (текст оригинала).
const INTERRUPTED_RESULT: &str = "[interrupted by the user before this finished]";

/// Сколько раз повторяется запрос после обрыва потока (оригинал: `stream_max_retries`).
const STREAM_MAX_RETRIES: u32 = 5;

/// Чем закрывается вызов, у которого нет результата (текст оригинала).
const NO_RESULT: &str =
    "[harness] this tool call has no result: the agent process stopped before it returned";

/// Закрыть вызовы без результата, чтобы следующий запрос был валидным.
///
/// Порт `repair_tool_pairs`: недостающий результат ставится сразу после
/// сообщения ассистента, объявившего вызов.
fn repair_tool_pairs(messages: &mut Vec<Value>) -> usize {
    let mut answered: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for message in messages.iter() {
        if message.get("role").and_then(Value::as_str) == Some("tool") {
            if let Some(id) = message.get("tool_call_id").and_then(Value::as_str) {
                answered.insert(id.to_string());
            }
        }
    }
    let mut added = 0usize;
    let mut index = 0usize;
    while index < messages.len() {
        let ids: Vec<String> = messages[index]
            .get("tool_calls")
            .and_then(Value::as_array)
            .map(|calls| {
                calls
                    .iter()
                    .filter_map(|call| call.get("id").and_then(Value::as_str).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let missing: Vec<String> = ids
            .into_iter()
            .filter(|id| !answered.contains(id))
            .collect();
        if missing.is_empty() {
            index += 1;
            continue;
        }
        for (offset, id) in missing.iter().enumerate() {
            messages.insert(
                index + 1 + offset,
                json!({ "role": "tool", "tool_call_id": id, "content": NO_RESULT }),
            );
            answered.insert(id.clone());
        }
        added += missing.len();
        index += 1 + missing.len();
    }
    added
}

/// Разобрать аргументы вызова так же строго, как оригинал.
///
/// Возвращает команду и действующий таймаут; текст ошибки уходит модели как
/// результат вызова, а не как сбой прогона.
fn prepare_call(name: &str, raw: &str) -> Result<(String, u64), String> {
    if name != "shell" {
        return Err(format!("unknown tool {name}"));
    }
    let args: Value = serde_json::from_str(raw)
        .map_err(|err| format!("{name}: arguments are not valid JSON ({err})"))?;
    let Some(object) = args.as_object() else {
        return Err(format!(
            "{name}: arguments must be a JSON object; nothing was run"
        ));
    };
    let Some(command) = object.get("command").filter(|value| value.is_string()) else {
        let received = serde_json::to_string(&args).unwrap_or_default();
        let received: String = received.chars().take(500).collect();
        return Err(format!(
            "{name}: missing or invalid argument(s) command; nothing was run. Received: {received}"
        ));
    };
    let mut timeout = 120u64;
    if let Some(value) = object.get("timeout_s").filter(|value| !value.is_null()) {
        let number = match value {
            Value::Number(number) => number.as_f64(),
            Value::String(text)
                if !text.trim().is_empty() && text.trim().chars().all(|ch| ch.is_ascii_digit()) =>
            {
                text.trim().parse::<f64>().ok()
            }
            _ => None,
        };
        let Some(number) = number else {
            return Err(
                "shell: timeout_s must be a number of seconds; nothing was run".to_string(),
            );
        };
        timeout = number as u64;
        if !(1..=86_400).contains(&timeout) {
            return Err(format!(
                "shell: timeout_s must be between 1 and 86400 seconds, got {timeout}; the command was not run"
            ));
        }
    }
    Ok((command.as_str().unwrap_or_default().to_string(), timeout))
}

/// Результат вызова в том виде, в каком его видит модель: слитый вывод и хвост.
fn tool_result_text(result: &RunResult, out_path: Option<&Path>) -> String {
    let merged = format!("{}{}", result.stdout, result.stderr);
    let shown = truncate_middle(&merged, TOOL_OUTPUT_MAX_CHARS, out_path);
    let tail = match &result.outcome {
        Outcome::TimedOut => format!("[killed after {}s timeout]", result.timeout.as_secs()),
        Outcome::Exited { code } => {
            let code = code.unwrap_or(-1);
            format!("[exit {code}, {:.1}s]", result.duration.as_secs_f64())
        }
        other => match other.reason() {
            Some(reason) => format!("[{}: {reason}]", other.kind()),
            None => format!("[{}]", other.kind()),
        },
    };
    let body = if shown.trim().is_empty() {
        String::new()
    } else {
        format!("{}\n", shown.trim_end_matches('\n'))
    };
    format!("{body}{tail}")
}

/// Усечение с сохранением головы и хвоста; смещённый кусок обозначен явно.
fn truncate_middle(text: &str, limit: usize, full_path: Option<&Path>) -> String {
    let chars: Vec<char> = text.chars().collect();
    if limit == 0 || chars.len() <= limit {
        return text.to_string();
    }
    let head = limit / 2;
    let tail = limit - head;
    let removed = chars.len() - head - tail;
    let where_ = full_path
        .map(|path| format!("; full output: {}", path.display()))
        .unwrap_or_default();
    let head: String = chars[..head].iter().collect();
    let tail: String = chars[chars.len() - tail..].iter().collect();
    format!("{head}\n…[{removed} chars truncated{where_}]…\n{tail}")
}

fn write_transcript(path: &Path, messages: &[Value]) -> Result<(), AgentError> {
    let text = serde_json::to_string_pretty(messages)
        .map_err(|e| AgentError::Transcript(e.to_string()))?;
    fh_store::atomic_write(path, text.as_bytes()).map_err(|e| AgentError::Transcript(e.to_string()))
}

/// Отпечаток файла: sha256 в шестнадцатеричном виде.
fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

/// Что записано в транскрипт последним: длина и отпечаток файла.
#[derive(Debug, Clone)]
struct TranscriptState {
    len: usize,
    sha: String,
}

/// Записать транскрипт и запомнить, что именно записано.
fn save_transcript(path: &Path, messages: &[Value]) -> Result<TranscriptState, AgentError> {
    write_transcript(path, messages)?;
    let text = serde_json::to_string_pretty(messages)
        .map_err(|e| AgentError::Transcript(e.to_string()))?;
    Ok(TranscriptState {
        len: messages.len(),
        sha: sha256_hex(text.as_bytes()),
    })
}

/// Принять правку `transcript.json`, сделанную человеком или моделью.
///
/// Порт `load_transcript_if_edited`: элементы, дописанные после последней
/// записи, сохраняются после отредактированных. Возвращает ноту для модели.
fn load_if_edited(
    path: &Path,
    messages: &mut Vec<Value>,
    state: &mut TranscriptState,
) -> Option<String> {
    let raw = std::fs::read(path).ok()?;
    let sha = sha256_hex(&raw);
    if sha == state.sha {
        return None;
    }
    let parsed = serde_json::from_slice::<Value>(&raw)
        .ok()
        .and_then(|value| match value {
            Value::Array(items) => Some(items),
            Value::Object(mut map) => map
                .remove("items")
                .and_then(|items| items.as_array().cloned()),
            _ => None,
        });
    let Some(items) = parsed.filter(|items| items.iter().all(Value::is_object)) else {
        state.sha = sha;
        return Some(
            "[harness] transcript.json was edited but could not be loaded \
(expected {\"items\": [ {...}, ... ]}); the previous transcript is used."
                .to_string(),
        );
    };
    let before = state.len.min(messages.len());
    let tail: Vec<Value> = messages[before..].to_vec();
    let kept = if tail.is_empty() {
        String::new()
    } else {
        format!(
            "; the {} items of the current turn were appended after them",
            tail.len()
        )
    };
    let after = items.len();
    // Наш транскрипт хранит системный промпт первым элементом: если правка его
    // выбросила, возвращаем — иначе следующий запрос уйдёт без инструкций.
    let mut adopted = items;
    if let Some(system) = messages
        .first()
        .filter(|message| message.get("role").and_then(Value::as_str) == Some("system"))
    {
        if adopted
            .first()
            .and_then(|message| message.get("role"))
            .and_then(Value::as_str)
            != Some("system")
        {
            adopted.insert(0, system.clone());
        }
    }
    *messages = adopted;
    messages.extend(tail);
    state.sha = sha;
    Some(format!(
        "[harness] loaded your edited transcript.json ({before} -> {after} items{kept})."
    ))
}

/// Закрыть чекпоинт хода, если он был открыт: undo перестаёт отказывать.
fn finish_snapshot(snapshots: Option<&fh_store::Snapshots>, checkpoint: Option<&String>) {
    if let (Some(snapshots), Some(checkpoint)) = (snapshots, checkpoint) {
        let _ = snapshots.finish(checkpoint);
    }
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
    // Отчёты о прогрессе: инструкция живёт в системном промпте, напоминание —
    // в ходе (оригинал: runtime/progress.py).
    let system_prompt = if cfg.progress_updates {
        format!("{}{}", cfg.system_prompt, progress::PROMPT)
    } else {
        cfg.system_prompt.clone()
    };
    let system_message = json!({ "role": "system", "content": system_prompt.replace("{transcript_path}", &cfg.transcript_path.display().to_string()).replace("{image_part}", client.image_part()) });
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
        // Возобновление после падения могло оставить вызовы без результата:
        // закрываем их, иначе API отклонит весь транскрипт.
        let repaired = repair_tool_pairs(&mut messages);
        if repaired > 0 {
            messages.push(json!({
                "role": "user",
                "content": format!(
                    "[harness] {repaired} tool call(s) had no result because the agent process stopped \
before they returned; each got an error result. Re-run them if still needed."
                )
            }));
        }
        messages.push(json!({ "role": "user", "content": user_content(task, &cfg.images) }));
        messages
    };
    let mut transcript_state = save_transcript(&cfg.transcript_path, &messages)?;

    let mut seq = 0u64;
    let started = Instant::now();
    let mut model_calls = 0u64;
    let mut input_tokens = 0u64;
    let mut output_tokens = 0u64;
    let mut cached_tokens = 0u64;
    let mut last_context = 0u64;
    let mut cost_usd = 0.0f64;
    let mut summary_usage = SummaryUsage::default();
    let mut progress_reminder = cfg.progress_updates.then(progress::Reminder::new);
    let request_key = compaction::request_fingerprint(
        client.model(),
        &cfg.provider,
        &system_text,
        std::slice::from_ref(&tool),
    );
    let mut compaction_baseline: Option<CompactionCheckpoint> = None;
    let mut overflow_compacted = false;
    let mut empty_replies = 0u32;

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

        // Сообщения, пришедшие во время прогона: уходят в этот же запрос.
        if let Some(steering) = &cfg.steering {
            for text in steering.drain() {
                messages.push(json!({ "role": "user", "content": text }));
            }
        }

        // Правка transcript.json важнее нашей версии: принимаем её до запроса.
        if let Some(note) =
            load_if_edited(&cfg.transcript_path, &mut messages, &mut transcript_state)
        {
            messages.push(json!({ "role": "user", "content": note }));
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
                &mut summary_usage,
            )
            .await;
        }

        if let Some(limit) = cfg.max_cost_usd {
            if cost_usd >= limit {
                let stopped = AgentError::Stopped {
                    status: RunStatus::MaxCost,
                    summary: format!("max_cost_usd={limit} reached"),
                };
                emit_stop(on_event, &mut seq, &stopped);
                finish_snapshot(snapshots.as_ref(), checkpoint.as_ref());
                return Err(stopped);
            }
        }

        let mut text = String::new();
        let mut calls: BTreeMap<usize, PendingCall> = BTreeMap::new();
        let mut stream_attempt = 0u32;
        let mut finish_reason = String::new();

        'stream: loop {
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
                            &mut summary_usage,
                        )
                        .await
                    {
                        overflow_compacted = true;
                        finish_snapshot(snapshots.as_ref(), checkpoint.as_ref());
                        continue 'turns;
                    }
                    finish_snapshot(snapshots.as_ref(), checkpoint.as_ref());
                    let reason = stop_reason(cfg, last_context, err);
                    emit_stop(on_event, &mut seq, &reason);
                    return Err(reason);
                }
            };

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
                    // Причина приходит из чанка, а следом [DONE] присылает
                    // «stop»: содержательную причину не перетираем.
                    Ok(Delta::Finish(reason)) => {
                        if finish_reason.is_empty()
                            || matches!(finish_reason.as_str(), "stop" | "eof")
                        {
                            finish_reason = reason;
                        }
                    }
                    Ok(Delta::Usage {
                        input_tokens: request_input,
                        output_tokens: request_output,
                        cached_tokens: request_cached,
                    }) => {
                        input_tokens = input_tokens.saturating_add(request_input);
                        output_tokens = output_tokens.saturating_add(request_output);
                        cached_tokens = cached_tokens.saturating_add(request_cached);
                        last_context = request_input;
                        if let Some(pricing) = &cfg.pricing {
                            cost_usd += pricing.cost(request_input, request_output, request_cached);
                        }
                        if let Some(sink) = &cfg.usage_sink {
                            sink.report(request_input, request_output, request_cached);
                        }
                    }
                    Err(err) => {
                        // Оборванный поток повторяем, пока модель не выдала ни текста,
                        // ни вызова (второй слой повторов оригинала).
                        if text.is_empty()
                            && calls.is_empty()
                            && stream_attempt < STREAM_MAX_RETRIES
                            && !compaction::overflow(&err)
                        {
                            stream_attempt = stream_attempt.saturating_add(1);
                            tokio::time::sleep(fh_providers::retry_pause(stream_attempt)).await;
                            continue 'stream;
                        }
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
                                &mut summary_usage,
                            )
                            .await
                        {
                            overflow_compacted = true;
                            finish_snapshot(snapshots.as_ref(), checkpoint.as_ref());
                            continue 'turns;
                        }
                        finish_snapshot(snapshots.as_ref(), checkpoint.as_ref());
                        let reason = stop_reason(cfg, last_context, err);
                        emit_stop(on_event, &mut seq, &reason);
                        return Err(reason);
                    }
                }
            }
            break;
        }

        // Классификатор безопасности остановил ход: ничего из ответа не
        // сохраняется и не исполняется (оригинал: handle_refusal).
        if finish_reason == "content_filter" {
            let stopped = AgentError::Stopped {
                status: RunStatus::Refusal,
                summary: "the model's safety classifier declined this turn; nothing from that response was \
kept or run"
                    .to_string(),
            };
            emit_stop(on_event, &mut seq, &stopped);
            finish_snapshot(snapshots.as_ref(), checkpoint.as_ref());
            return Err(stopped);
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

        // Модель закончила без инструментов — это финальный ответ, но пустой
        // ответ сбоем не считается ответом: три попытки, как в оригинале.
        if calls.is_empty() {
            if text.trim().is_empty() {
                empty_replies = empty_replies.saturating_add(1);
                if empty_replies >= 3 {
                    let message = "the model returned no assistant text or tool calls in 3 consecutive responses; \
no final answer was received";
                    emit(
                        on_event,
                        &mut seq,
                        Event::Error {
                            message: message.to_string(),
                        },
                    );
                    finish_snapshot(snapshots.as_ref(), checkpoint.as_ref());
                    return Err(AgentError::Stream(message.to_string()));
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue 'turns;
            }
            messages.push(json!({ "role": "assistant", "content": text }));
            summary_usage.apply(
                cfg,
                &mut input_tokens,
                &mut output_tokens,
                &mut cached_tokens,
                &mut cost_usd,
            );
            append_status(
                &mut messages,
                cfg,
                model_calls,
                last_context,
                input_tokens,
                output_tokens,
                cached_tokens,
                cfg.pricing.as_ref().map(|_| cost_usd),
                started,
            );
            if let Some(hook) = &cfg.post_turn {
                hook(turn);
            }
            save_transcript(&cfg.transcript_path, &messages)?;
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

        empty_replies = 0;
        let reply_text = text.clone();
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
        transcript_state = save_transcript(&cfg.transcript_path, &messages)?;

        for (index, call) in calls.values().enumerate() {
            let k = index + 1;
            let call_id = call.id.clone();
            let (command, timeout_s) = match prepare_call(&call.name, &call.args) {
                Ok(prepared) => prepared,
                Err(reason) => {
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": call_id,
                        "content": reason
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

            let out_path = cfg.out_dir.as_ref().map(|dir| {
                let _ = std::fs::create_dir_all(dir);
                dir.join(format!("t{turn:03}_c{k}.txt"))
            });
            // Хук человека до запуска: ненулевой выход блокирует команду.
            if let Some(hook) = &cfg.pre_bash {
                if let Some(reason) = hook(&command) {
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": call_id,
                        "content": reason
                    }));
                    emit(
                        on_event,
                        &mut seq,
                        Event::ToolFinished {
                            turn_id: turn,
                            call_id,
                            outcome: "denied".into(),
                            reason: Some("hook".into()),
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
            }
            let result = executor
                .run(
                    &command,
                    Some(Duration::from_secs(timeout_s)),
                    cancel.clone(),
                )
                .await;
            if let Some(sink) = on_output {
                sink(&call_id, &result.stdout, &result.stderr);
            }
            // Наблюдательный хук после команды: ход он не ломает.
            if let Some(hook) = &cfg.post_bash {
                hook(
                    &command,
                    result.outcome.exit_code().unwrap_or(-1),
                    result.duration.as_secs_f64(),
                );
            }

            // Отмена: результат модели не показываем, открытые вызовы закрываем
            // пометкой, чтобы транскрипт остался валидным (как `interrupted()`).
            if cancel.is_cancelled() || result.outcome == Outcome::Cancelled {
                for open in calls.values() {
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": open.id,
                        "content": INTERRUPTED_RESULT
                    }));
                }
                messages.push(json!({
                    "role": "user",
                    "content": "[harness] the user interrupted your previous turn."
                }));
                let _ = save_transcript(&cfg.transcript_path, &messages);
                finish_snapshot(snapshots.as_ref(), checkpoint.as_ref());
                emit(
                    on_event,
                    &mut seq,
                    Event::Error {
                        message: "отменено".to_string(),
                    },
                );
                return Err(AgentError::Stream("отменено".to_string()));
            }

            if let Some(path) = &out_path {
                let merged = format!("{}{}", result.stdout, result.stderr);
                let _ = fh_store::atomic_write(path, format!("$ {command}\n{merged}").as_bytes());
            }

            let content = tool_result_text(&result, out_path.as_deref());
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

        // Правка, сделанная через shell во время хода: принимаем до записи файла.
        if let Some(note) =
            load_if_edited(&cfg.transcript_path, &mut messages, &mut transcript_state)
        {
            messages.push(json!({ "role": "user", "content": note }));
        }

        // Напоминание о прогрессе: человек давно ничего не слышал.
        if let Some(reminder) = progress_reminder.as_mut() {
            reminder.observe(&reply_text);
            if let Some(note) = reminder.note() {
                messages.push(json!({ "role": "user", "content": note }));
            }
        }

        summary_usage.apply(
            cfg,
            &mut input_tokens,
            &mut output_tokens,
            &mut cached_tokens,
            &mut cost_usd,
        );
        append_status(
            &mut messages,
            cfg,
            model_calls,
            last_context,
            input_tokens,
            output_tokens,
            cached_tokens,
            cfg.pricing.as_ref().map(|_| cost_usd),
            started,
        );
        if let Some(hook) = &cfg.post_turn {
            hook(turn);
        }
        transcript_state = save_transcript(&cfg.transcript_path, &messages)?;
        finish_snapshot(snapshots.as_ref(), checkpoint.as_ref());
        emit(on_event, &mut seq, Event::TurnFinished { turn_id: turn });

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

    let stopped = AgentError::Stopped {
        status: RunStatus::MaxTurns,
        summary: format!("max_turns={} reached", cfg.max_turns),
    };
    emit_stop(on_event, &mut seq, &stopped);
    Err(stopped)
}

/// Событие остановки: статус для остановки условием, ошибка для настоящей ошибки.
fn emit_stop(on_event: &mut (dyn FnMut(&SeqEvent) + Send), seq: &mut u64, error: &AgentError) {
    match error {
        AgentError::Stopped { status, summary } => emit(
            on_event,
            seq,
            Event::Stopped {
                status: status.as_str().to_string(),
                summary: summary.clone(),
            },
        ),
        other => emit(
            on_event,
            seq,
            Event::Error {
                message: other.to_string(),
            },
        ),
    }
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
    usage: &mut SummaryUsage,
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
    // Отпечаток транскрипта до сводки: правку, сделанную во время запроса,
    // сводка не должна затирать.
    let transcript_before = std::fs::read(&cfg.transcript_path)
        .ok()
        .map(|raw| sha256_hex(&raw));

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
        // Лимит выхода сводки: не больше 16384 и не больше свободного места окна.
        let estimated = compaction::estimate(&Value::Array(request.clone()));
        let cap = match cfg.context_window {
            Some(window) => 16_384u64.min(window.saturating_sub(estimated).saturating_sub(1024)),
            None => 16_384,
        };
        if cap < 256 {
            emit(
                on_event,
                seq,
                Event::CompactionFailed {
                    error: "not enough context space to generate a summary".to_string(),
                },
            );
            return false;
        }
        let summary_client = client.clone().with_max_tokens(cap as u32);
        let mut rx = match summary_client.stream(&request, &[]).await {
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
                Ok(Delta::Usage {
                    input_tokens: i,
                    output_tokens: o,
                    cached_tokens: c,
                }) => {
                    usage.input = usage.input.saturating_add(i);
                    usage.output = usage.output.saturating_add(o);
                    usage.cached = usage.cached.saturating_add(c);
                }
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

    // Правка транскрипта во время сводки важнее: сводка старой версии
    // затирала бы её (оригинал: transcript_sha).
    if let Some(written) = &transcript_before {
        let current = std::fs::read(&cfg.transcript_path)
            .ok()
            .map(|raw| sha256_hex(&raw));
        if current.as_ref() != Some(written) {
            emit(
                on_event,
                seq,
                Event::CompactionFailed {
                    error: "the transcript changed while summarizing; kept the edit".to_string(),
                },
            );
            return false;
        }
    }

    let old_items = messages.len() - 1;
    let new_items = replacement.len();
    // Архив свёрнутой истории: оригинал и после сжатия его не восстановить.
    if let Some(dir) = &cfg.out_dir {
        let _ = std::fs::create_dir_all(dir);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.subsec_nanos())
            .unwrap_or(0);
        let path = dir.join(format!("compaction-{stamp:08x}.json"));
        let payload = json!({ "items": messages[1..].to_vec() });
        let _ = fh_store::atomic_write(&path, payload.to_string().as_bytes());
    }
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
    usage: &mut SummaryUsage,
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
        usage,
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
    cost: Option<f64>,
    started: Instant,
) {
    if !cfg.status_line {
        return;
    }
    let seconds = started.elapsed().as_secs_f64();
    let cost = match cost {
        Some(cost) => format!(" | ${cost:.2}"),
        None => String::new(),
    };
    let window = match cfg.context_window {
        Some(window) => format!(" / {}", thousands(window)),
        None => String::new(),
    };
    let note = format!(
        "[harness] turn {turn} | context {}{window} tokens | total in {} (cached {}) out {}{cost} | {:.1} min elapsed",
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

#[cfg(test)]
mod tool_contract_tests {
    use super::*;

    #[test]
    fn tool_schema_matches_the_original_contract() {
        let tool = shell_tool("описание");
        let params = &tool["function"]["parameters"];
        assert_eq!(params["type"], "object");
        assert_eq!(
            params["required"],
            json!(["command", "description"]),
            "description обязателен, как в оригинале"
        );
        assert_eq!(params["additionalProperties"], false);
        assert_eq!(params["properties"]["command"]["type"], "string");
        assert!(params["properties"]["command"].get("description").is_none());
        assert_eq!(
            params["properties"]["timeout_s"]["description"],
            "seconds before the command is killed"
        );
        assert_eq!(
            params["properties"]["description"]["description"],
            DESCRIPTION_ARG
        );
        assert_eq!(tool["function"]["name"], "shell");
    }

    #[test]
    fn timeout_defaults_and_accepts_a_numeric_string() {
        assert_eq!(
            prepare_call("shell", r#"{"command":"dir","description":"d"}"#).unwrap(),
            ("dir".to_string(), 120)
        );
        assert_eq!(
            prepare_call("shell", r#"{"command":"dir","timeout_s":"30"}"#)
                .unwrap()
                .1,
            30
        );
        assert_eq!(
            prepare_call("shell", r#"{"command":"dir","timeout_s":1.9}"#)
                .unwrap()
                .1,
            1
        );
    }

    #[test]
    fn timeout_errors_read_like_the_original() {
        assert_eq!(
            prepare_call("shell", r#"{"command":"dir","timeout_s":"soon"}"#).unwrap_err(),
            "shell: timeout_s must be a number of seconds; nothing was run"
        );
        assert_eq!(
            prepare_call("shell", r#"{"command":"dir","timeout_s":0}"#).unwrap_err(),
            "shell: timeout_s must be between 1 and 86400 seconds, got 0; the command was not run"
        );
        assert_eq!(
            prepare_call("shell", r#"{"command":"dir","timeout_s":86401}"#).unwrap_err(),
            "shell: timeout_s must be between 1 and 86400 seconds, got 86401; the command was not run"
        );
    }

    #[test]
    fn argument_errors_read_like_the_original() {
        assert_eq!(
            prepare_call("other", "{}").unwrap_err(),
            "unknown tool other"
        );
        assert!(prepare_call("shell", "не json")
            .unwrap_err()
            .starts_with("shell: arguments are not valid JSON ("));
        assert_eq!(
            prepare_call("shell", "[1,2]").unwrap_err(),
            "shell: arguments must be a JSON object; nothing was run"
        );
        assert!(prepare_call("shell", r#"{"command":5}"#)
            .unwrap_err()
            .starts_with(
                "shell: missing or invalid argument(s) command; nothing was run. Received: "
            ));
    }

    fn result(outcome: Outcome, stdout: &str, stderr: &str, timeout_secs: u64) -> RunResult {
        RunResult {
            outcome,
            stdout: stdout.to_string(),
            stderr: stderr.to_string(),
            truncated: false,
            stdout_bytes: stdout.len(),
            stderr_bytes: stderr.len(),
            duration: Duration::from_millis(100),
            timeout: Duration::from_secs(timeout_secs),
        }
    }

    #[test]
    fn model_sees_merged_output_and_a_short_tail() {
        let text = tool_result_text(
            &result(Outcome::Exited { code: Some(0) }, "file\n", "warn\n", 120),
            None,
        );
        assert_eq!(text, "file\nwarn\n[exit 0, 0.1s]");
        let empty = tool_result_text(
            &result(Outcome::Exited { code: Some(3) }, "", "", 120),
            None,
        );
        assert_eq!(empty, "[exit 3, 0.1s]");
        let killed = tool_result_text(&result(Outcome::TimedOut, "", "", 5), None);
        assert_eq!(killed, "[killed after 5s timeout]");
    }

    #[test]
    fn long_output_is_truncated_in_the_middle() {
        let long = format!("{}{}", "голова".repeat(20_000), "хвост".repeat(1_000));
        let text = tool_result_text(
            &result(Outcome::Exited { code: Some(0) }, &long, "", 120),
            None,
        );
        assert!(text.contains("chars truncated"));
        assert!(text.contains("хвост"), "хвост сохранён");
        assert!(text.len() < long.len(), "вывод сокращён");
    }
}

#[cfg(test)]
mod repair_tests {
    use super::*;

    fn assistant(ids: &[&str]) -> Value {
        let calls: Vec<Value> = ids
            .iter()
            .map(|id| json!({ "id": id, "type": "function", "function": { "name": "shell", "arguments": "{}" } }))
            .collect();
        json!({ "role": "assistant", "content": "", "tool_calls": calls })
    }

    #[test]
    fn a_missing_result_is_placed_after_its_assistant_message() {
        let mut messages = vec![
            json!({ "role": "user", "content": "задача" }),
            assistant(&["c1"]),
            json!({ "role": "user", "content": "[harness] turn 1" }),
        ];
        assert_eq!(repair_tool_pairs(&mut messages), 1);
        assert_eq!(messages[1]["role"], "assistant");
        assert_eq!(messages[2]["role"], "tool");
        assert_eq!(messages[2]["tool_call_id"], "c1");
        assert_eq!(messages[2]["content"], NO_RESULT);
        assert_eq!(messages[3]["role"], "user");
    }

    #[test]
    fn a_paired_call_is_left_alone() {
        let mut messages = vec![
            json!({ "role": "user", "content": "задача" }),
            assistant(&["c1"]),
            json!({ "role": "tool", "tool_call_id": "c1", "content": "ok" }),
        ];
        assert_eq!(repair_tool_pairs(&mut messages), 0);
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[2]["content"], "ok");
    }

    #[test]
    fn every_call_of_one_message_gets_a_result_in_order() {
        let mut messages = vec![assistant(&["c1", "c2"])];
        assert_eq!(repair_tool_pairs(&mut messages), 2);
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[1]["tool_call_id"], "c1");
        assert_eq!(messages[2]["tool_call_id"], "c2");
    }

    #[test]
    fn only_the_unanswered_call_is_repaired() {
        let mut messages = vec![
            assistant(&["c1", "c2"]),
            json!({ "role": "tool", "tool_call_id": "c1", "content": "ok" }),
        ];
        assert_eq!(repair_tool_pairs(&mut messages), 1);
        assert_eq!(messages[1]["tool_call_id"], "c2");
        assert_eq!(messages[1]["content"], NO_RESULT);
        assert_eq!(messages[2]["tool_call_id"], "c1");
    }
}

#[cfg(test)]
mod prompt_tests {
    use super::*;

    #[test]
    fn the_interactive_note_matches_the_original_verbatim() {
        assert_eq!(
            INTERACTIVE_NOTE,
            "\nThis is an interactive session with a person. A reply without a tool call ends your turn and is \
shown to them; their next message continues the session.\n"
        );
        assert!(INTERACTIVE_NOTE.starts_with('\n') && INTERACTIVE_NOTE.ends_with('\n'));
        assert!(
            SYSTEM_PROMPT.contains("Tool: shell"),
            "промпт называет фактическую оболочку"
        );
    }
}

#[cfg(test)]
mod steering_tests {
    use super::*;

    #[test]
    fn messages_are_drained_in_order() {
        let steering = Steering::new();
        steering.push("первое");
        steering.push("второе");
        assert_eq!(steering.drain(), vec!["первое", "второе"]);
        assert!(steering.drain().is_empty(), "очередь пуста");
    }

    #[test]
    fn a_specific_message_can_be_withdrawn() {
        let steering = Steering::new();
        steering.push("оставить");
        steering.push("снять");
        assert!(steering.remove("снять"), "сообщение найдено");
        assert!(!steering.remove("снять"), "второй раз его уже нет");
        assert_eq!(steering.drain(), vec!["оставить"]);
    }

    #[test]
    fn the_last_message_can_be_taken_back() {
        let steering = Steering::new();
        steering.push("первое");
        steering.push("второе");
        assert_eq!(steering.take_last().as_deref(), Some("второе"));
        assert_eq!(steering.drain(), vec!["первое"]);
        assert_eq!(steering.take_last(), None, "пустая очередь");
    }
}
