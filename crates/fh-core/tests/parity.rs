//! Контракт 1: детерминированный прогон на mock-провайдере с подставным
//! инструментом. Фиксирует хронологию событий и транскрипт.
//!
//! Это адаптер тестовых данных: реальный путь инструмента и настоящая сеть
//! здесь не участвуют, поэтому расхождение `pwsh`/`bash` не маскирует логику.

use std::pin::Pin;
use std::time::Duration;

use fh_core::{run_task, AgentConfig, Event, SeqEvent, ToolExecutor};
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
    assert!(messages[3]["content"]
        .as_str()
        .unwrap()
        .contains("outcome: exited"));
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
