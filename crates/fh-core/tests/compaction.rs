//! Сжатие контекста в живом цикле: порог, запрос сводки, замена транскрипта.
//!
//! Модель подменена локальным сервером, инструмент — заглушкой, поэтому тест
//! проверяет именно логику сжатия, а не сеть и не `pwsh`.

use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fh_core::{run_task, AgentConfig, CompactionSettings, Event, SeqEvent, ToolExecutor};
use fh_providers::ChatClient;
use fh_shell::{Outcome, RunResult};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

struct FakeExecutor;

impl ToolExecutor for FakeExecutor {
    fn run<'a>(
        &'a self,
        _command: &'a str,
        _timeout: Option<Duration>,
        _cancel: CancellationToken,
    ) -> Pin<Box<dyn std::future::Future<Output = RunResult> + Send + 'a>> {
        Box::pin(async move {
            RunResult {
                outcome: Outcome::Exited { code: Some(0) },
                stdout: "hi\n".into(),
                stderr: String::new(),
                truncated: false,
                stdout_bytes: 3,
                stderr_bytes: 0,
                duration: Duration::from_millis(5),
                timeout: Duration::from_secs(120),
            }
        })
    }
}

/// Сервер отвечает заранее заданными телами и записывает тела запросов.
async fn serve(
    listener: tokio::net::TcpListener,
    responses: Vec<String>,
    seen: Arc<Mutex<Vec<String>>>,
) {
    for body in responses {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        let mut raw = Vec::new();
        let mut buffer = [0u8; 8192];
        loop {
            let Ok(read) = socket.read(&mut buffer).await else {
                return;
            };
            if read == 0 {
                break;
            }
            raw.extend_from_slice(&buffer[..read]);
            if let Some(end) = find_header_end(&raw) {
                let length = content_length(&raw[..end]).unwrap_or(0);
                if raw.len() >= end + length {
                    break;
                }
            }
        }
        if let Some(end) = find_header_end(&raw) {
            let request = String::from_utf8_lossy(&raw[end..]).to_string();
            seen.lock().expect("запись запросов").push(request);
        }
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = socket.write_all(response.as_bytes()).await;
        let _ = socket.shutdown().await;
    }
}

fn find_header_end(raw: &[u8]) -> Option<usize> {
    raw.windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|at| at + 4)
}

fn content_length(headers: &[u8]) -> Option<usize> {
    let text = String::from_utf8_lossy(headers).to_lowercase();
    let start = text.find("content-length:")? + "content-length:".len();
    let rest = &text[start..];
    let end = rest.find("\r\n").unwrap_or(rest.len());
    rest[..end].trim().parse().ok()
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

fn sse_text(text: &str) -> String {
    let chunk = serde_json::json!({
        "choices": [{ "delta": { "content": text } }]
    });
    format!("data: {chunk}\n\ndata: [DONE]\n\n")
}

fn enabled_immediately() -> CompactionSettings {
    CompactionSettings {
        enabled: true,
        threshold_tokens: Some(1),
        reserve_tokens: 0,
        keep_recent_tokens: 1,
    }
}

async fn transcript_path(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("fh-compact-{name}-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

#[tokio::test]
async fn compaction_replaces_the_head_with_a_summary() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = tokio::spawn(serve(
        listener,
        vec![
            sse_tool_call(),
            sse_text("## Goal\nсделать"),
            sse_text("готово"),
        ],
        Arc::clone(&seen),
    ));

    let client = ChatClient::new(format!("http://{addr}/v1"), "test-model", None);
    let executor = FakeExecutor;
    let archive_dir =
        std::env::temp_dir().join(format!("fh-compact-archive-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&archive_dir);
    let transcript = transcript_path("on").await;
    let cfg = AgentConfig {
        max_turns: 5,
        transcript_path: transcript.clone(),
        compaction: enabled_immediately(),
        out_dir: Some(archive_dir.clone()),
        ..AgentConfig::default()
    };

    let mut events: Vec<SeqEvent> = Vec::new();
    let mut collect = |event: &SeqEvent| events.push(event.clone());
    // Задача должна быть длиннее самой сводки, иначе замена не уменьшит контекст
    // и сжатие честно откажется (как в оригинале).
    let task = format!("сделай задачу: {}", "подробность ".repeat(200));
    let text = run_task(
        &client,
        &executor,
        &cfg,
        &task,
        CancellationToken::new(),
        &mut collect,
    )
    .await
    .expect("прогон");
    server.abort();

    assert_eq!(text, "готово");
    let kinds: Vec<&str> = events
        .iter()
        .map(|event| match &event.event {
            Event::CompactionStarted { .. } => "compaction_started",
            Event::Compaction { .. } => "compaction",
            Event::CompactionFailed { .. } => "compaction_failed",
            _ => "other",
        })
        .collect();
    assert!(kinds.contains(&"compaction_started"), "сжатие началось");
    let failures: Vec<&str> = events
        .iter()
        .filter_map(|event| match &event.event {
            Event::CompactionFailed { error } => Some(error.as_str()),
            _ => None,
        })
        .collect();
    assert!(failures.is_empty(), "сжатие отказало: {failures:?}");
    assert!(kinds.contains(&"compaction"), "сжатие завершилось");

    // Запрос сводки: системная инструкция сжатия и разговор внутри тега.
    let requests = seen.lock().expect("запросы");
    let summary = requests
        .iter()
        .find(|body| body.contains("context summarization assistant"))
        .expect("запрос сводки ушёл в модель");
    assert!(summary.contains("<conversation>"));
    assert!(summary.contains("Summarize the beginning of this user task"));

    // Транскрипт: голова заменена сводкой, хвост сохранён.
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&transcript).expect("транскрипт"))
            .expect("json");
    let messages = saved.as_array().expect("массив");
    assert_eq!(messages[0]["role"], "system");
    let first = messages[1]["content"].as_str().expect("текст сводки");
    assert!(
        first.starts_with(fh_core::compaction_prefix()),
        "первое сообщение — сводка: {first}"
    );
    assert!(first.contains("сделать"), "сводка сохранена");

    // Архив свёрнутой истории: исходные сообщения можно восстановить.
    let archives: Vec<_> = std::fs::read_dir(&archive_dir)
        .expect("каталог архива")
        .flatten()
        .collect();
    assert!(!archives.is_empty(), "архив создан");
    let body = std::fs::read_to_string(archives[0].path()).expect("архив");
    assert!(body.contains("\"items\""), "форма {{\"items\": [...]}}");
    assert!(body.contains("подробность"), "в архиве исходные сообщения");
    let _ = std::fs::remove_dir_all(&archive_dir);
    let _ = std::fs::remove_file(&transcript);
}

#[tokio::test]
async fn compaction_stays_off_by_default() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = tokio::spawn(serve(
        listener,
        vec![sse_tool_call(), sse_text("готово")],
        Arc::clone(&seen),
    ));

    let client = ChatClient::new(format!("http://{addr}/v1"), "test-model", None);
    let executor = FakeExecutor;
    let transcript = transcript_path("off").await;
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
        "сделай задачу",
        CancellationToken::new(),
        &mut collect,
    )
    .await
    .expect("прогон");
    server.abort();

    assert_eq!(text, "готово");
    assert!(
        !events
            .iter()
            .any(|event| matches!(event.event, Event::CompactionStarted { .. })),
        "без настройки сжатие не запускается"
    );
    let requests = seen.lock().expect("запросы");
    assert!(
        !requests
            .iter()
            .any(|body| body.contains("context summarization assistant")),
        "запроса сводки нет"
    );
    let _ = std::fs::remove_file(&transcript);
}
