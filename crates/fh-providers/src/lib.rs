//! Провайдеры моделей. W1: OpenAI Chat Completions со стримингом.
//!
//! Модуль не знает про агентный цикл: он отдаёт поток дельт, а сборку
//! сообщения и вызовы инструментов делает `fh-core`.

use serde_json::{json, Value};
use thiserror::Error;

/// Ошибка провайдера.
#[derive(Debug, Error)]
pub enum ProviderError {
    /// Сеть или транспорт.
    #[error("сеть: {0}")]
    Network(String),
    /// HTTP-ответ с ошибкой.
    #[error("HTTP {status}: {body}")]
    Http {
        /// Код ответа.
        status: u16,
        /// Тело ответа (усечено).
        body: String,
    },
    /// Протокол нарушен (неожиданный JSON, отсутствуют поля).
    #[error("протокол: {0}")]
    Protocol(String),
}

/// Дельта потока от модели.
#[derive(Debug, Clone, PartialEq)]
pub enum Delta {
    /// Фрагмент текста.
    Text(String),
    /// Фрагмент вызова инструмента.
    ToolCall {
        /// Индекс вызова в ответе.
        index: usize,
        /// Идентификатор (приходит в первом фрагменте).
        id: Option<String>,
        /// Имя функции (приходит в первом фрагменте).
        name: Option<String>,
        /// Фрагмент JSON-аргументов.
        args: Option<String>,
    },
    /// Причина завершения ответа.
    Finish(String),
    /// Расход токенов запроса.
    Usage {
        /// Токены входа (контекст).
        input_tokens: u64,
        /// Токены выхода.
        output_tokens: u64,
    },
}

/// Клиент OpenAI Chat Completions.
#[derive(Clone)]
pub struct ChatClient {
    http: reqwest::Client,
    base: String,
    model: String,
    api_key: Option<String>,
}

impl ChatClient {
    /// Новый клиент. `base` — корень API с `/v1`, например `http://127.0.0.1:8083/v1`.
    pub fn new(base: impl Into<String>, model: impl Into<String>, api_key: Option<String>) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(20))
            .build()
            .unwrap_or_default();
        Self {
            http,
            base: base.into().trim_end_matches('/').to_string(),
            model: model.into(),
            api_key,
        }
    }

    /// Модель, с которой работает клиент.
    pub fn model(&self) -> &str {
        &self.model
    }

    /// Потоковый запрос. Возвращает канал дельт; ошибки транспорта приходят как `Delta`-ошибка через канал.
    pub async fn stream(
        &self,
        messages: &[Value],
        tools: &[Value],
    ) -> Result<tokio::sync::mpsc::Receiver<Result<Delta, ProviderError>>, ProviderError> {
        let url = format!("{}/chat/completions", self.base);
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "stream": true,
            "stream_options": { "include_usage": true },
        });
        if !tools.is_empty() {
            body["tools"] = Value::Array(tools.to_vec());
            body["tool_choice"] = json!("auto");
        }

        let mut attempt = 0u32;
        let resp = loop {
            let mut req = self.http.post(&url).json(&body);
            if let Some(key) = &self.api_key {
                req = req.bearer_auth(key);
            }
            match req.send().await {
                Ok(response) if response.status().is_success() => break response,
                Ok(response) => {
                    let status = response.status();
                    if attempt < MAX_RETRIES && is_retryable(status.as_u16()) {
                        let delay = retry_delay(attempt, response.headers().get("retry-after"));
                        attempt += 1;
                        tokio::time::sleep(delay).await;
                        continue;
                    }
                    let body = response.text().await.unwrap_or_default();
                    let body = body.chars().take(500).collect::<String>();
                    return Err(ProviderError::Http {
                        status: status.as_u16(),
                        body,
                    });
                }
                Err(err) if attempt < MAX_RETRIES => {
                    let delay = retry_delay(attempt, None);
                    attempt += 1;
                    tokio::time::sleep(delay).await;
                    if attempt > MAX_RETRIES {
                        return Err(ProviderError::Network(err.to_string()));
                    }
                }
                Err(err) => return Err(ProviderError::Network(err.to_string())),
            }
        };

        let (tx, rx) = tokio::sync::mpsc::channel(64);
        tokio::spawn(async move {
            use futures_util::StreamExt;
            let mut stream = resp.bytes_stream();
            let mut decoder = SseDecoder::default();
            while let Some(chunk) = stream.next().await {
                match chunk {
                    Ok(bytes) => {
                        let text = String::from_utf8_lossy(&bytes);
                        for data in decoder.push(&text) {
                            match data.as_str() {
                                "[DONE]" => {
                                    let _ = tx.send(Ok(Delta::Finish("stop".into()))).await;
                                    return;
                                }
                                _ => {
                                    if let Err(err) = emit_delta(&data, &tx).await {
                                        let _ = tx.send(Err(err)).await;
                                        return;
                                    }
                                }
                            }
                        }
                    }
                    Err(err) => {
                        let _ = tx.send(Err(ProviderError::Network(err.to_string()))).await;
                        return;
                    }
                }
            }
            let _ = tx.send(Ok(Delta::Finish("eof".into()))).await;
        });

        Ok(rx)
    }
}

async fn emit_delta(
    data: &str,
    tx: &tokio::sync::mpsc::Sender<Result<Delta, ProviderError>>,
) -> Result<(), ProviderError> {
    let value: Value =
        serde_json::from_str(data).map_err(|e| ProviderError::Protocol(format!("не JSON: {e}")))?;
    if let Some((input_tokens, output_tokens)) = usage_from(&value) {
        let _ = tx
            .send(Ok(Delta::Usage {
                input_tokens,
                output_tokens,
            }))
            .await;
    }
    let Some(choice) = value.get("choices").and_then(|c| c.get(0)) else {
        return Ok(());
    };
    if let Some(delta) = choice.get("delta") {
        if let Some(text) = delta.get("content").and_then(Value::as_str) {
            if !text.is_empty() {
                let _ = tx.send(Ok(Delta::Text(text.to_string()))).await;
            }
        }
        if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
            for call in calls {
                let index = call.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let id = call.get("id").and_then(Value::as_str).map(str::to_string);
                let name = call
                    .get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let args = call
                    .get("function")
                    .and_then(|f| f.get("arguments"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let _ = tx
                    .send(Ok(Delta::ToolCall {
                        index,
                        id,
                        name,
                        args,
                    }))
                    .await;
            }
        }
    }
    if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
        let _ = tx.send(Ok(Delta::Finish(reason.to_string()))).await;
    }
    Ok(())
}

const MAX_RETRIES: u32 = 2;
const RETRY_BASE: std::time::Duration = std::time::Duration::from_millis(300);

fn is_retryable(status: u16) -> bool {
    status == 408 || status == 409 || status == 429 || status >= 500
}

fn retry_delay(
    attempt: u32,
    retry_after: Option<&reqwest::header::HeaderValue>,
) -> std::time::Duration {
    if let Some(value) = retry_after {
        if let Ok(text) = value.to_str() {
            if let Ok(seconds) = text.trim().parse::<u64>() {
                return std::time::Duration::from_secs(seconds.min(5));
            }
        }
    }
    RETRY_BASE * 2u32.pow(attempt.min(3))
}

fn usage_from(value: &Value) -> Option<(u64, u64)> {
    let usage = value.get("usage")?;
    let input = usage
        .get("prompt_tokens")
        .or_else(|| usage.get("input_tokens"))?
        .as_u64()?;
    let output = usage
        .get("completion_tokens")
        .or_else(|| usage.get("output_tokens"))?
        .as_u64()?;
    Some((input, output))
}

/// Разбор SSE-потока по границам чанков: сервер может разрезать строку где угодно.
#[derive(Default)]
pub struct SseDecoder {
    buffer: String,
}

impl SseDecoder {
    /// Добавить фрагмент, получить завершённые `data:`-полезные нагрузки.
    pub fn push(&mut self, chunk: &str) -> Vec<String> {
        self.buffer.push_str(chunk);
        let mut out = Vec::new();
        while let Some(pos) = self.buffer.find('\n') {
            let line = self.buffer[..pos].trim_end_matches('\r').to_string();
            self.buffer.drain(..=pos);
            if let Some(data) = line.strip_prefix("data:") {
                let data = data.trim();
                if !data.is_empty() {
                    out.push(data.to_string());
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_survives_split_chunks() {
        let mut d = SseDecoder::default();
        assert!(d.push("data: {\"a\"").is_empty());
        let got = d.push(":1}\n\ndata: [DONE]\n");
        assert_eq!(got, vec!["{\"a\":1}".to_string(), "[DONE]".to_string()]);
    }

    #[test]
    fn sse_ignores_comments_and_empty() {
        let mut d = SseDecoder::default();
        let got = d.push(": keep-alive\n\nevent: x\n\ndata: {}\n");
        assert_eq!(got, vec!["{}".to_string()]);
    }

    #[test]
    fn retry_delay_is_bounded() {
        assert_eq!(retry_delay(0, None), std::time::Duration::from_millis(300));
        assert_eq!(retry_delay(3, None), std::time::Duration::from_millis(2400));
        let header = reqwest::header::HeaderValue::from_static("1");
        assert_eq!(
            retry_delay(0, Some(&header)),
            std::time::Duration::from_secs(1)
        );
    }

    #[test]
    fn retryable_statuses() {
        assert!(is_retryable(429));
        assert!(is_retryable(500));
        assert!(is_retryable(408));
        assert!(!is_retryable(400));
        assert!(!is_retryable(404));
    }

    #[test]
    fn usage_is_parsed() {
        let openai: Value = serde_json::from_str(
            r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":5}}"#,
        )
        .expect("json");
        assert_eq!(usage_from(&openai), Some((10, 5)));
        let other: Value =
            serde_json::from_str(r#"{"usage":{"input_tokens":7,"output_tokens":2}}"#)
                .expect("json");
        assert_eq!(usage_from(&other), Some((7, 2)));
        assert_eq!(usage_from(&serde_json::json!({"choices": []})), None);
    }

    #[test]
    fn sse_crlf() {
        let mut d = SseDecoder::default();
        let got = d.push("data: [DONE]\r\n\r\n");
        assert_eq!(got, vec!["[DONE]".to_string()]);
    }

    #[tokio::test]
    async fn retries_after_500() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut socket, _) = listener.accept().await.expect("accept");
                let mut buffer = vec![0u8; 8192];
                let _ = socket.read(&mut buffer).await;
                if attempt == 0 {
                    socket
                        .write_all(
                            b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\n\r\n",
                        )
                        .await
                        .expect("500");
                } else {
                    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    socket.write_all(response.as_bytes()).await.expect("200");
                }
            }
        });
        let client = ChatClient::new(format!("http://{addr}/v1"), "m", None);
        let mut rx = client.stream(&[], &[]).await.expect("stream");
        let mut text = String::new();
        while let Some(item) = rx.recv().await {
            match item {
                Ok(Delta::Text(delta)) => text.push_str(&delta),
                Ok(_) => {}
                Err(err) => panic!("{err}"),
            }
        }
        assert_eq!(text, "ok");
        server.await.expect("server");
    }
}
