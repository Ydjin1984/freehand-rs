//! Контракт 1: детерминированный прогон на mock-провайдере с подставным
//! инструментом. Фиксирует хронологию событий и транскрипт.
//!
//! Это адаптер тестовых данных: реальный путь инструмента и настоящая сеть
//! здесь не участвуют, поэтому расхождение `pwsh`/`bash` не маскирует логику.

use std::pin::Pin;
use std::time::Duration;

use fh_core::{run_task, AgentConfig, AgentError, Event, SeqEvent, ToolExecutor};
use fh_providers::ChatClient;
use fh_shell::{Outcome, RunResult};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

struct FakeExecutor {
    stdout: String,
}

impl ToolExecutor for FakeExecutor {
    fn run<'a>(
        &'a self,
        _command: &'a str,
        _timeout: Option<Duration>,
        _cancel: CancellationToken,
    ) -> Pin<Box<dyn std::future::Future<Output = RunResult> + Send + 'a>> {
        let stdout = self.stdout.clone();
        Box::pin(async move {
            RunResult {
                outcome: Outcome::Exited { code: Some(0) },
                stdout,
                stderr: String::new(),
                truncated: false,
                stdout_bytes: 6,
                stderr_bytes: 0,
                duration: Duration::from_millis(12),
                timeout: Duration::from_secs(120),
            }
        })
    }
}

async fn serve(listener: tokio::net::TcpListener, responses: Vec<String>) {
    for body in responses {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        let mut buf = vec![0u8; 8192];
        let _ = socket.read(&mut buf).await;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = socket.write_all(response.as_bytes()).await;
        let _ = socket.shutdown().await;
    }
}

fn sse_tool_call() -> String {
    let chunk = serde_json::json!({
        "choices": [{
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "id": "call_1",
                    "function": { "name": "shell", "arguments": "{\"command\":\"echo hi\"}" }
                }]
            }
        }]
    });
    format!("data: {chunk}\n\ndata: [DONE]\n\n")
}

fn sse_text() -> String {
    let chunk = serde_json::json!({
        "choices": [{ "delta": { "content": "готово" } }]
    });
    format!("data: {chunk}\n\ndata: [DONE]\n\n")
}

#[tokio::test]
async fn chronology_and_transcript_are_deterministic() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(serve(listener, vec![sse_tool_call(), sse_text()]));

    let client = ChatClient::new(format!("http://{addr}/v1"), "test-model", None);
    let executor = FakeExecutor {
        stdout: "hi\n".into(),
    };

    let transcript = std::env::temp_dir().join(format!("fh-parity-{}.json", std::process::id()));
    let cfg = AgentConfig {
        max_turns: 5,
        transcript_path: transcript.clone(),
        ..AgentConfig::default()
    };

    let mut events: Vec<SeqEvent> = Vec::new();
    let mut collect = |event: &SeqEvent| events.push(event.clone());

    let text = run_task(
        &client,
        &executor,
        &cfg,
        "скажи hi",
        CancellationToken::new(),
        &mut collect,
    )
    .await
    .expect("прогон");

    server.abort();
    assert_eq!(text, "готово");

    // Хронология: вызов инструмента между двумя ходами.
    let kinds: Vec<&str> = events
        .iter()
        .map(|e| match &e.event {
            Event::TurnStarted { .. } => "turn_started",
            Event::Text { .. } => "text",
            Event::ToolStarted { .. } => "tool_started",
            Event::ToolFinished { .. } => "tool_finished",
            Event::TurnFinished { .. } => "turn_finished",
            Event::Result { .. } => "result",
            Event::Error { .. } => "error",
            Event::CompactionStarted { .. } => "compaction_started",
            Event::Compaction { .. } => "compaction",
            Event::CompactionFailed { .. } => "compaction_failed",
            Event::Stopped { .. } => "stopped",
        })
        .collect();

    assert_eq!(kinds.first(), Some(&"turn_started"));
    let started = kinds
        .iter()
        .position(|k| *k == "tool_started")
        .expect("tool_started");
    let finished = kinds
        .iter()
        .position(|k| *k == "tool_finished")
        .expect("tool_finished");
    assert!(started < finished, "tool_started раньше tool_finished");
    assert_eq!(kinds.last(), Some(&"result"));

    // seq монотонен и без пропусков.
    for (i, event) in events.iter().enumerate() {
        assert_eq!(event.seq, (i + 1) as u64);
    }

    // Исход и код возврата дошли до события.
    let tool_finished = events
        .iter()
        .find_map(|e| match &e.event {
            Event::ToolFinished {
                outcome, exit_code, ..
            } => Some((outcome.clone(), *exit_code)),
            _ => None,
        })
        .expect("исход инструмента");
    assert_eq!(tool_finished.0, "exited");
    assert_eq!(tool_finished.1, Some(0));

    // Транскрипт: system, user, assistant(tool_calls), tool, assistant(final).
    let raw = std::fs::read_to_string(&transcript).expect("транскрипт");
    let messages: Vec<serde_json::Value> = serde_json::from_str(&raw).expect("json");
    assert_eq!(messages.len(), 7, "ожидалось 7 сообщений, получено: {raw}");
    assert_eq!(messages[0]["role"], "system");
    assert_eq!(messages[1]["role"], "user");
    assert_eq!(messages[2]["role"], "assistant");
    assert_eq!(messages[2]["tool_calls"][0]["function"]["name"], "shell");
    assert_eq!(messages[3]["role"], "tool");
    assert_eq!(messages[3]["tool_call_id"], "call_1");
    // Как в оригинале: слитый вывод и хвост `[exit N, X.Xs]`, без блока полей.
    let tool_content = messages[3]["content"].as_str().expect("текст результата");
    assert!(
        tool_content.starts_with("hi\n[exit 0, "),
        "ожидался `$ cmd`-формат результата: {tool_content:?}"
    );
    assert!(tool_content.trim_end().ends_with(']'));
    assert!(!tool_content.contains("outcome:"), "блочный формат убран");
    assert_eq!(messages[4]["role"], "user");
    assert!(messages[4]["content"]
        .as_str()
        .unwrap()
        .starts_with("[harness] turn 1"));
    assert_eq!(messages[5]["content"], "готово");
    assert_eq!(messages[6]["role"], "user");
    assert!(messages[6]["content"]
        .as_str()
        .unwrap()
        .starts_with("[harness] turn 2"));

    let _ = std::fs::remove_file(transcript);
}

#[tokio::test]
async fn broken_stream_before_tool_call_does_not_execute() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    // Обрыв: только начало текста, без tool_call и без [DONE].
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"нача\"}}]}\n\n".to_string();
    let server = tokio::spawn(serve(listener, vec![body]));

    let client = ChatClient::new(format!("http://{addr}/v1"), "test-model", None);
    let executor = FakeExecutor {
        stdout: "hi\n".into(),
    };
    let cfg = AgentConfig {
        max_turns: 3,
        transcript_path: std::env::temp_dir()
            .join(format!("fh-broken-{}.json", std::process::id())),
        ..AgentConfig::default()
    };

    let mut executed = false;
    let mut events: Vec<SeqEvent> = Vec::new();
    let mut collect = |event: &SeqEvent| {
        if matches!(event.event, Event::ToolStarted { .. }) {
            executed = true;
        }
        events.push(event.clone());
    };

    let result = run_task(
        &client,
        &executor,
        &cfg,
        "скажи hi",
        CancellationToken::new(),
        &mut collect,
    )
    .await;

    server.abort();
    assert!(
        !executed,
        "вызов инструмента не должен исполняться при обрыве"
    );
    // Ответ без tool_calls — это финальный текст, а не ошибка.
    assert!(
        result.is_ok(),
        "обрыв без tool_call завершает ход текстом: {result:?}"
    );
}

#[tokio::test]
async fn bad_tool_arguments_do_not_panic_or_execute() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let broken = serde_json::json!({
        "choices": [{
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "id": "call_bad",
                    "function": { "name": "shell", "arguments": "{not json" }
                }]
            }
        }]
    });
    let first = format!("data: {broken}\n\ndata: [DONE]\n\n");
    let second = serde_json::json!({
        "choices": [{ "delta": { "content": "аргументы неверны" } }]
    });
    let second = format!("data: {second}\n\ndata: [DONE]\n\n");

    let server = tokio::spawn(serve(listener, vec![first, second]));

    let client = ChatClient::new(format!("http://{addr}/v1"), "test-model", None);
    let executor = FakeExecutor {
        stdout: "hi\n".into(),
    };
    let cfg = AgentConfig {
        max_turns: 4,
        transcript_path: std::env::temp_dir().join(format!("fh-bad-{}.json", std::process::id())),
        ..AgentConfig::default()
    };

    let mut executed = false;
    let mut denied = false;
    let mut collect = |event: &SeqEvent| {
        if matches!(event.event, Event::ToolStarted { .. }) {
            executed = true;
        }
        if let Event::ToolFinished {
            outcome, reason, ..
        } = &event.event
        {
            if outcome == "denied" && reason.as_deref() == Some("bad_arguments") {
                denied = true;
            }
        }
    };

    let text = run_task(
        &client,
        &executor,
        &cfg,
        "сломай аргументы",
        CancellationToken::new(),
        &mut collect,
    )
    .await
    .expect("прогон не должен падать");

    server.abort();
    assert!(
        !executed,
        "инструмент не должен запускаться с битыми аргументами"
    );
    assert!(denied, "ожидалось denied/bad_arguments");
    assert_eq!(text, "аргументы неверны");
}

fn sse_empty() -> String {
    let chunk = serde_json::json!({ "choices": [{ "delta": {} }] });
    format!("data: {chunk}\n\ndata: [DONE]\n\n")
}

#[tokio::test]
async fn an_empty_reply_is_retried_and_then_answered() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(serve(listener, vec![sse_empty(), sse_empty(), sse_text()]));

    let client = ChatClient::new(format!("http://{addr}/v1"), "test-model", None);
    let executor = FakeExecutor {
        stdout: String::new(),
    };
    let transcript = std::env::temp_dir().join(format!("fh-empty-{}.json", std::process::id()));
    let cfg = AgentConfig {
        max_turns: 10,
        transcript_path: transcript.clone(),
        ..AgentConfig::default()
    };
    let mut events: Vec<SeqEvent> = Vec::new();
    let mut collect = |event: &SeqEvent| events.push(event.clone());

    let text = run_task(
        &client,
        &executor,
        &cfg,
        "скажи",
        CancellationToken::new(),
        &mut collect,
    )
    .await
    .expect("пустой ответ не должен ронять прогон");
    server.abort();
    assert_eq!(text, "готово");
    let turns = events
        .iter()
        .filter(|event| matches!(event.event, Event::TurnStarted { .. }))
        .count();
    assert_eq!(turns, 3, "две пустые попытки и третья с ответом");
    let _ = std::fs::remove_file(transcript);
}

#[tokio::test]
async fn three_empty_replies_end_the_run_with_an_error() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(serve(listener, vec![sse_empty(), sse_empty(), sse_empty()]));

    let client = ChatClient::new(format!("http://{addr}/v1"), "test-model", None);
    let executor = FakeExecutor {
        stdout: String::new(),
    };
    let transcript = std::env::temp_dir().join(format!("fh-empty2-{}.json", std::process::id()));
    let cfg = AgentConfig {
        max_turns: 10,
        transcript_path: transcript.clone(),
        ..AgentConfig::default()
    };
    let mut collect = |_event: &SeqEvent| {};

    let error = run_task(
        &client,
        &executor,
        &cfg,
        "скажи",
        CancellationToken::new(),
        &mut collect,
    )
    .await
    .expect_err("три пустых ответа — ошибка");
    server.abort();
    assert!(
        error.to_string().contains("no final answer was received"),
        "текст ошибки как в оригинале: {error}"
    );
    let _ = std::fs::remove_file(transcript);
}

#[tokio::test]
async fn max_turns_is_a_status_not_an_error() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(serve(listener, vec![sse_tool_call()]));

    let client = ChatClient::new(format!("http://{addr}/v1"), "test-model", None);
    let executor = FakeExecutor {
        stdout: "hi\n".into(),
    };
    let transcript = std::env::temp_dir().join(format!("fh-maxturns-{}.json", std::process::id()));
    let cfg = AgentConfig {
        max_turns: 1,
        transcript_path: transcript.clone(),
        ..AgentConfig::default()
    };
    let mut events: Vec<SeqEvent> = Vec::new();
    let mut collect = |event: &SeqEvent| events.push(event.clone());

    let error = run_task(
        &client,
        &executor,
        &cfg,
        "работай",
        CancellationToken::new(),
        &mut collect,
    )
    .await
    .expect_err("предел ходов — остановка, а не ответ");
    server.abort();
    match error {
        AgentError::Stopped { status, summary } => {
            assert_eq!(status.as_str(), "stopped_max_turns");
            assert_eq!(status.exit_code(), 0, "остановка по пределу ходов — код 0");
            assert!(summary.contains("max_turns=1 reached"), "{summary}");
        }
        other => panic!("ожидалась остановка, получено: {other}"),
    }
    assert!(
        events
            .iter()
            .any(|event| matches!(&event.event, Event::Stopped { status, .. } if status == "stopped_max_turns")),
        "событие stopped в NDJSON"
    );
    let _ = std::fs::remove_file(transcript);
}

struct BigExecutor {
    size: usize,
}

impl ToolExecutor for BigExecutor {
    fn run<'a>(
        &'a self,
        _command: &'a str,
        _timeout: Option<Duration>,
        _cancel: CancellationToken,
    ) -> Pin<Box<dyn std::future::Future<Output = RunResult> + Send + 'a>> {
        let stdout = "x".repeat(self.size);
        let bytes = stdout.len();
        Box::pin(async move {
            RunResult {
                outcome: Outcome::Exited { code: Some(0) },
                stdout,
                stderr: String::new(),
                truncated: false,
                stdout_bytes: bytes,
                stderr_bytes: 0,
                duration: Duration::from_millis(10),
                timeout: Duration::from_secs(120),
            }
        })
    }
}

#[tokio::test]
async fn full_output_is_written_to_a_file_and_named_in_the_marker() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(serve(listener, vec![sse_tool_call(), sse_text()]));

    let client = ChatClient::new(format!("http://{addr}/v1"), "test-model", None);
    let executor = BigExecutor { size: 50_000 };
    let dir = std::env::temp_dir().join(format!("fh-out-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("каталог");
    let transcript = dir.join("transcript.json");
    let cfg = AgentConfig {
        max_turns: 3,
        transcript_path: transcript.clone(),
        out_dir: Some(dir.join("outputs")),
        ..AgentConfig::default()
    };
    let mut collect = |_event: &SeqEvent| {};

    run_task(
        &client,
        &executor,
        &cfg,
        "работай",
        CancellationToken::new(),
        &mut collect,
    )
    .await
    .expect("прогон");
    server.abort();

    let out = dir.join("outputs").join("t001_c1.txt");
    let saved = std::fs::read_to_string(&out).expect("файл вывода команды");
    assert!(
        saved.starts_with("$ echo hi\n"),
        "файл начинается с команды"
    );
    assert_eq!(saved.len(), "$ echo hi\n".len() + 50_000);

    let raw = std::fs::read_to_string(&transcript).expect("транскрипт");
    let messages: Vec<serde_json::Value> = serde_json::from_str(&raw).expect("json");
    let content = messages[3]["content"].as_str().expect("результат");
    assert!(
        content.contains(&format!("; full output: {}", out.display())),
        "маркер ссылается на файл: {content}"
    );
    assert!(content.contains("chars truncated"));
    let _ = std::fs::remove_dir_all(&dir);
}

struct CancellingExecutor {
    cancel: CancellationToken,
}

impl ToolExecutor for CancellingExecutor {
    fn run<'a>(
        &'a self,
        _command: &'a str,
        _timeout: Option<Duration>,
        _cancel: CancellationToken,
    ) -> Pin<Box<dyn std::future::Future<Output = RunResult> + Send + 'a>> {
        let cancel = self.cancel.clone();
        Box::pin(async move {
            cancel.cancel();
            RunResult {
                outcome: Outcome::Cancelled,
                stdout: "не должно попасть в контекст".into(),
                stderr: String::new(),
                truncated: false,
                stdout_bytes: 0,
                stderr_bytes: 0,
                duration: Duration::from_millis(1),
                timeout: Duration::from_secs(120),
            }
        })
    }
}

#[tokio::test]
async fn a_cancelled_call_closes_with_the_interrupted_marker() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(serve(listener, vec![sse_tool_call()]));

    let client = ChatClient::new(format!("http://{addr}/v1"), "test-model", None);
    let cancel = CancellationToken::new();
    let executor = CancellingExecutor {
        cancel: cancel.clone(),
    };
    let transcript = std::env::temp_dir().join(format!("fh-cancel-{}.json", std::process::id()));
    let cfg = AgentConfig {
        max_turns: 3,
        transcript_path: transcript.clone(),
        ..AgentConfig::default()
    };
    let mut events: Vec<SeqEvent> = Vec::new();
    let mut collect = |event: &SeqEvent| events.push(event.clone());

    let error = run_task(&client, &executor, &cfg, "работай", cancel, &mut collect)
        .await
        .expect_err("отмена завершает прогон");
    server.abort();
    assert!(error.to_string().contains("отменено"), "{error}");
    assert!(
        events
            .iter()
            .any(|event| matches!(&event.event, Event::Error { message } if message == "отменено")),
        "событие отмены"
    );

    let raw = std::fs::read_to_string(&transcript).expect("транскрипт");
    let messages: Vec<serde_json::Value> = serde_json::from_str(&raw).expect("json");
    let content = messages[3]["content"].as_str().expect("результат");
    assert_eq!(
        content, "[interrupted by the user before this finished]",
        "модель не видит вывод прерванной команды"
    );
    assert_eq!(messages[4]["role"], "user");
    assert!(messages[4]["content"]
        .as_str()
        .unwrap()
        .contains("the user interrupted your previous turn"));
    let _ = std::fs::remove_file(&transcript);
}

fn sse_tool_call_with_usage(input_tokens: u64) -> String {
    let chunk = serde_json::json!({
        "choices": [{
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "id": "call_1",
                    "function": { "name": "shell", "arguments": "{\"command\":\"echo hi\"}" }
                }]
            }
        }],
        "usage": { "prompt_tokens": input_tokens, "completion_tokens": 0 }
    });
    format!("data: {chunk}\n\ndata: [DONE]\n\n")
}

#[tokio::test]
async fn max_cost_stops_the_run_and_the_status_line_shows_the_cost() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(serve(listener, vec![sse_tool_call_with_usage(1000)]));

    let client = ChatClient::new(format!("http://{addr}/v1"), "test-model", None);
    let executor = FakeExecutor {
        stdout: "hi\n".into(),
    };
    let transcript = std::env::temp_dir().join(format!("fh-cost-{}.json", std::process::id()));
    let cfg = AgentConfig {
        max_turns: 5,
        transcript_path: transcript.clone(),
        pricing: Some(fh_store::Pricing {
            input: 1000.0,
            output: 0.0,
            cache_read: 0.0,
        }),
        max_cost_usd: Some(0.5),
        ..AgentConfig::default()
    };
    let mut events: Vec<SeqEvent> = Vec::new();
    let mut collect = |event: &SeqEvent| events.push(event.clone());

    let error = run_task(
        &client,
        &executor,
        &cfg,
        "работай",
        CancellationToken::new(),
        &mut collect,
    )
    .await
    .expect_err("предел стоимости — остановка");
    server.abort();
    match error {
        AgentError::Stopped { status, summary } => {
            assert_eq!(status.as_str(), "stopped_max_cost");
            assert_eq!(status.exit_code(), 0);
            assert!(summary.contains("max_cost_usd=0.5 reached"), "{summary}");
        }
        other => panic!("ожидалась остановка по стоимости: {other}"),
    }
    assert!(events
        .iter()
        .any(|event| matches!(&event.event, Event::Stopped { status, .. } if status == "stopped_max_cost")));

    let raw = std::fs::read_to_string(&transcript).expect("транскрипт");
    assert!(
        raw.contains(" | $1.00 | "),
        "статусная строка содержит стоимость: {raw}"
    );
    let _ = std::fs::remove_file(&transcript);
}

#[tokio::test]
async fn a_broken_stream_is_retried_before_anything_was_emitted() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    // Первый поток ломается на нечитаемом чанке, второй — нормальный ответ.
    let broken = "data: {не json}\n\ndata: [DONE]\n\n".to_string();
    let server = tokio::spawn(serve(listener, vec![broken, sse_text()]));

    let client = ChatClient::new(format!("http://{addr}/v1"), "test-model", None);
    let executor = FakeExecutor {
        stdout: String::new(),
    };
    let transcript = std::env::temp_dir().join(format!("fh-stream-{}.json", std::process::id()));
    let cfg = AgentConfig {
        max_turns: 5,
        transcript_path: transcript.clone(),
        ..AgentConfig::default()
    };
    let mut events: Vec<SeqEvent> = Vec::new();
    let mut collect = |event: &SeqEvent| events.push(event.clone());

    let text = run_task(
        &client,
        &executor,
        &cfg,
        "скажи",
        CancellationToken::new(),
        &mut collect,
    )
    .await
    .expect("повтор после обрыва потока");
    server.abort();
    assert_eq!(text, "готово");
    assert!(
        !events
            .iter()
            .any(|event| matches!(event.event, Event::Error { .. })),
        "обрыв не должен доходить до пользователя"
    );
    let _ = std::fs::remove_file(transcript);
}

struct EditingExecutor {
    path: std::path::PathBuf,
}

impl ToolExecutor for EditingExecutor {
    fn run<'a>(
        &'a self,
        _command: &'a str,
        _timeout: Option<Duration>,
        _cancel: CancellationToken,
    ) -> Pin<Box<dyn std::future::Future<Output = RunResult> + Send + 'a>> {
        let path = self.path.clone();
        Box::pin(async move {
            let items = serde_json::json!({
                "items": [
                    { "role": "user", "content": "правка человека" },
                    { "role": "assistant", "content": "ок" }
                ]
            });
            std::fs::write(&path, serde_json::to_string(&items).expect("json")).expect("правка");
            RunResult {
                outcome: Outcome::Exited { code: Some(0) },
                stdout: "hi\n".into(),
                stderr: String::new(),
                truncated: false,
                stdout_bytes: 3,
                stderr_bytes: 0,
                duration: Duration::from_millis(2),
                timeout: Duration::from_secs(120),
            }
        })
    }
}

#[tokio::test]
async fn an_edited_transcript_is_adopted_with_the_current_turn_appended() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(serve(listener, vec![sse_tool_call(), sse_text()]));

    let client = ChatClient::new(format!("http://{addr}/v1"), "test-model", None);
    let transcript = std::env::temp_dir().join(format!("fh-edit-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&transcript);
    let executor = EditingExecutor {
        path: transcript.clone(),
    };
    let cfg = AgentConfig {
        max_turns: 3,
        transcript_path: transcript.clone(),
        ..AgentConfig::default()
    };
    let mut collect = |_event: &SeqEvent| {};

    run_task(
        &client,
        &executor,
        &cfg,
        "работай",
        CancellationToken::new(),
        &mut collect,
    )
    .await
    .expect("прогон");
    server.abort();

    let raw = std::fs::read_to_string(&transcript).expect("транскрипт");
    assert!(raw.contains("правка человека"), "правка сохранена: {raw}");
    assert!(
        raw.contains("loaded your edited transcript.json (3 -> 2 items; the 1 items of the current turn were appended after them)"),
        "нота о правке как в оригинале: {raw}"
    );
    let messages: Vec<serde_json::Value> = serde_json::from_str(&raw).expect("json");
    assert_eq!(messages[0]["role"], "system", "системный промпт не потерян");
    assert!(
        messages
            .iter()
            .any(|message| message["role"] == "tool" && message["content"] == "hi\n[exit 0, 0.0s]"),
        "результат текущего хода дописан после правки"
    );
    let _ = std::fs::remove_file(&transcript);
}

#[tokio::test]
async fn a_classifier_refusal_ends_the_turn_and_keeps_nothing() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let chunk = serde_json::json!({
        "choices": [{
            "delta": { "content": "нельзя" },
            "finish_reason": "content_filter"
        }]
    });
    let body = format!("data: {chunk}\n\ndata: [DONE]\n\n");
    let server = tokio::spawn(serve(listener, vec![body]));

    let client = ChatClient::new(format!("http://{addr}/v1"), "test-model", None);
    let executor = FakeExecutor {
        stdout: String::new(),
    };
    let transcript = std::env::temp_dir().join(format!("fh-refusal-{}.json", std::process::id()));
    let cfg = AgentConfig {
        max_turns: 3,
        transcript_path: transcript.clone(),
        ..AgentConfig::default()
    };
    let mut collect = |_event: &SeqEvent| {};

    let error = run_task(
        &client,
        &executor,
        &cfg,
        "скажи",
        CancellationToken::new(),
        &mut collect,
    )
    .await
    .expect_err("отказ классификатора — остановка");
    server.abort();
    match error {
        AgentError::Stopped { status, summary } => {
            assert_eq!(status.as_str(), "stopped_refusal");
            assert_eq!(status.exit_code(), 0);
            assert!(summary.contains("safety classifier"), "{summary}");
        }
        other => panic!("ожидался stopped_refusal: {other}"),
    }
    let raw = std::fs::read_to_string(&transcript).expect("транскрипт");
    assert!(!raw.contains("нельзя"), "ответ отказа не сохранён: {raw}");
    let _ = std::fs::remove_file(&transcript);
}

struct SteeringExecutor {
    steering: fh_core::Steering,
}

impl ToolExecutor for SteeringExecutor {
    fn run<'a>(
        &'a self,
        _command: &'a str,
        _timeout: Option<Duration>,
        _cancel: CancellationToken,
    ) -> Pin<Box<dyn std::future::Future<Output = RunResult> + Send + 'a>> {
        let steering = self.steering.clone();
        Box::pin(async move {
            steering.push("новое указание человека");
            RunResult {
                outcome: Outcome::Exited { code: Some(0) },
                stdout: "hi\n".into(),
                stderr: String::new(),
                truncated: false,
                stdout_bytes: 3,
                stderr_bytes: 0,
                duration: Duration::from_millis(2),
                timeout: Duration::from_secs(120),
            }
        })
    }
}

#[tokio::test]
async fn a_message_sent_during_the_run_reaches_the_next_request() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(serve(listener, vec![sse_tool_call(), sse_text()]));

    let client = ChatClient::new(format!("http://{addr}/v1"), "test-model", None);
    let steering = fh_core::Steering::new();
    let executor = SteeringExecutor {
        steering: steering.clone(),
    };
    let transcript = std::env::temp_dir().join(format!("fh-steer-{}.json", std::process::id()));
    let cfg = AgentConfig {
        max_turns: 4,
        transcript_path: transcript.clone(),
        steering: Some(steering.clone()),
        ..AgentConfig::default()
    };
    let mut collect = |_event: &SeqEvent| {};

    run_task(
        &client,
        &executor,
        &cfg,
        "работай",
        CancellationToken::new(),
        &mut collect,
    )
    .await
    .expect("прогон");
    server.abort();
    assert!(steering.drain().is_empty(), "очередь вычитана");

    let raw = std::fs::read_to_string(&transcript).expect("транскрипт");
    assert!(
        raw.contains("новое указание человека"),
        "текст ушёл в транскрипт: {raw}"
    );
    let messages: Vec<serde_json::Value> = serde_json::from_str(&raw).expect("json");
    let position = messages
        .iter()
        .position(|message| message["content"] == "новое указание человека")
        .expect("сообщение в транскрипте");
    assert!(
        messages[position]["role"] == "user",
        "как сообщение человека"
    );
    let _ = std::fs::remove_file(&transcript);
}
