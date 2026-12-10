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
        /// Токены входа из кэша.
        cached_tokens: u64,
    },
}

/// Тип API провайдера.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Api {
    /// OpenAI Chat Completions.
    OpenAi,
    /// OpenAI Responses.
    Responses,
    /// Anthropic Messages.
    Anthropic,
}

/// Клиент модели: OpenAI Chat Completions или Anthropic Messages.
#[derive(Clone)]
pub struct ChatClient {
    http: reqwest::Client,
    base: String,
    model: String,
    api_key: Option<String>,
    api: Api,
    effort: Option<String>,
    thinking: bool,
    /// Провайдер принимает `reasoning_effort` (`compat.supportsReasoningEffort`).
    supports_reasoning_effort: bool,
    /// Предел токенов ответа (для запроса сводки).
    max_output_tokens: Option<u32>,
}

impl ChatClient {
    /// Новый клиент OpenAI. `base` — корень API с `/v1`.
    pub fn new(base: impl Into<String>, model: impl Into<String>, api_key: Option<String>) -> Self {
        Self::with_api("openai-completions", base, model, api_key)
    }

    /// Клиент с явным типом API из `models.json` (`openai-completions` или `anthropic-messages`).
    pub fn with_api(
        api: impl AsRef<str>,
        base: impl Into<String>,
        model: impl Into<String>,
        api_key: Option<String>,
    ) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(20))
            .build()
            .unwrap_or_default();
        let api = if api.as_ref().contains("anthropic") {
            Api::Anthropic
        } else if api.as_ref().contains("responses") {
            Api::Responses
        } else {
            Api::OpenAi
        };
        Self {
            http,
            base: base.into().trim_end_matches('/').to_string(),
            model: model.into(),
            api_key,
            api,
            effort: None,
            thinking: false,
            supports_reasoning_effort: true,
            max_output_tokens: None,
        }
    }

    /// Как этот API называет изображение в транскрипте (подстановка `{image_part}`).
    #[must_use]
    pub fn image_part(&self) -> &'static str {
        match self.api {
            Api::OpenAi => "an image_url part",
            Api::Responses => "an input_image part",
            Api::Anthropic => "an image block",
        }
    }

    /// Предел токенов ответа: запрос сводки не должен занимать всё окно.
    #[must_use]
    pub fn with_max_tokens(mut self, tokens: u32) -> Self {
        self.max_output_tokens = Some(tokens);
        self
    }

    /// Уровень reasoning и thinking для следующих запросов.
    pub fn with_options(mut self, effort: Option<String>, thinking: bool) -> Self {
        self.effort = effort;
        self.thinking = thinking;
        self
    }

    /// Принимает ли API параметр `reasoning_effort` (`compat.supportsReasoningEffort`).
    ///
    /// Локальные модели (llama.cpp и прокси к ним) отвечают на него 400, поэтому
    /// для них параметр не отправляется вовсе.
    #[must_use]
    pub fn with_reasoning_effort_support(mut self, supported: bool) -> Self {
        self.supports_reasoning_effort = supported;
        self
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
        if self.api == Api::Anthropic {
            return self.anthropic_stream(messages, tools).await;
        }
        if self.api == Api::Responses {
            return self.responses_stream(messages, tools).await;
        }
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
        if self.supports_reasoning_effort {
            if let Some(effort) = &self.effort {
                body["reasoning_effort"] = json!(effort);
            }
        }
        if self.thinking {
            body["enable_thinking"] = json!(true);
        }
        if let Some(tokens) = self.max_output_tokens {
            body["max_tokens"] = json!(tokens);
        }

        let resp = send_with_retries(|| {
            let mut req = self.http.post(&url).json(&body);
            if let Some(key) = &self.api_key {
                req = req.bearer_auth(key);
            }
            req
        })
        .await?;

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
    async fn responses_stream(
        &self,
        messages: &[Value],
        tools: &[Value],
    ) -> Result<tokio::sync::mpsc::Receiver<Result<Delta, ProviderError>>, ProviderError> {
        let mut body = responses_request(messages, tools, &self.model);
        if let Some(effort) = &self.effort {
            body["reasoning"] = json!({"effort": effort});
        }
        let url = responses_url(&self.base);
        if let Some(tokens) = self.max_output_tokens {
            body["max_output_tokens"] = json!(tokens);
        }
        let resp = send_with_retries(|| {
            let mut req = self.http.post(&url).json(&body);
            if let Some(key) = &self.api_key {
                req = req.bearer_auth(key);
            }
            req
        })
        .await?;
        let value: Value = resp
            .json()
            .await
            .map_err(|err| ProviderError::Protocol(format!("не JSON: {err}")))?;
        if let Some(error) = value.get("error") {
            return Err(ProviderError::Protocol(format!("responses: {error}")));
        }
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        tokio::spawn(async move {
            if let Some(usage) = value.get("usage") {
                let input = usage
                    .get("input_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let output = usage
                    .get("output_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let cached = usage
                    .get("input_tokens_details")
                    .and_then(|details| details.get("cached_tokens"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let _ = tx
                    .send(Ok(Delta::Usage {
                        input_tokens: input,
                        output_tokens: output,
                        cached_tokens: cached,
                    }))
                    .await;
            }
            if let Some(output) = value.get("output").and_then(Value::as_array) {
                for (index, item) in output.iter().enumerate() {
                    match item.get("type").and_then(Value::as_str) {
                        Some("message") => {
                            if let Some(content) = item.get("content").and_then(Value::as_array) {
                                for part in content {
                                    if let Some(text) = part.get("text").and_then(Value::as_str) {
                                        if !text.is_empty() {
                                            let _ =
                                                tx.send(Ok(Delta::Text(text.to_string()))).await;
                                        }
                                    }
                                }
                            }
                        }
                        Some("function_call") => {
                            let id = item
                                .get("call_id")
                                .or_else(|| item.get("id"))
                                .and_then(Value::as_str)
                                .map(str::to_string);
                            let name = item.get("name").and_then(Value::as_str).map(str::to_string);
                            let args = item
                                .get("arguments")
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
                        _ => {}
                    }
                }
            }
            let status = value
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("completed")
                .to_string();
            let _ = tx.send(Ok(Delta::Finish(status))).await;
        });
        Ok(rx)
    }

    async fn anthropic_stream(
        &self,
        messages: &[Value],
        tools: &[Value],
    ) -> Result<tokio::sync::mpsc::Receiver<Result<Delta, ProviderError>>, ProviderError> {
        let mut body = anthropic_request(messages, tools, &self.model);
        if self.thinking {
            body["thinking"] = json!({"type": "enabled", "budget_tokens": 4096});
            body["max_tokens"] = json!(8192);
        }
        let url = anthropic_url(&self.base);
        if let Some(tokens) = self.max_output_tokens {
            body["max_tokens"] = json!(tokens);
        }
        let resp = send_with_retries(|| {
            let mut req = self.http.post(&url).json(&body);
            if let Some(key) = &self.api_key {
                req = req
                    .header("x-api-key", key)
                    .header("anthropic-version", "2023-06-01");
            }
            req
        })
        .await?;

        let value: Value = resp
            .json()
            .await
            .map_err(|err| ProviderError::Protocol(format!("не JSON: {err}")))?;
        if let Some(error) = value.get("error") {
            return Err(ProviderError::Protocol(format!("anthropic: {error}")));
        }

        let (tx, rx) = tokio::sync::mpsc::channel(64);
        tokio::spawn(async move {
            if let Some(usage) = value.get("usage") {
                let input = usage
                    .get("input_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let output = usage
                    .get("output_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let _ = tx
                    .send(Ok(Delta::Usage {
                        input_tokens: input,
                        output_tokens: output,
                        cached_tokens: usage
                            .get("cache_read_input_tokens")
                            .and_then(Value::as_u64)
                            .unwrap_or(0),
                    }))
                    .await;
            }
            if let Some(blocks) = value.get("content").and_then(Value::as_array) {
                for (index, block) in blocks.iter().enumerate() {
                    match block.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            if let Some(text) = block.get("text").and_then(Value::as_str) {
                                if !text.is_empty() {
                                    let _ = tx.send(Ok(Delta::Text(text.to_string()))).await;
                                }
                            }
                        }
                        Some("tool_use") => {
                            let id = block.get("id").and_then(Value::as_str).map(str::to_string);
                            let name = block
                                .get("name")
                                .and_then(Value::as_str)
                                .map(str::to_string);
                            let args = block
                                .get("input")
                                .map(|input| serde_json::to_string(input).unwrap_or_default());
                            let _ = tx
                                .send(Ok(Delta::ToolCall {
                                    index,
                                    id,
                                    name,
                                    args,
                                }))
                                .await;
                        }
                        _ => {}
                    }
                }
            }
            let reason = value
                .get("stop_reason")
                .and_then(Value::as_str)
                .unwrap_or("stop")
                .to_string();
            let _ = tx.send(Ok(Delta::Finish(reason))).await;
        });
        Ok(rx)
    }
}

fn responses_url(base: &str) -> String {
    if base.ends_with("/responses") {
        base.to_string()
    } else if base.ends_with("/v1") {
        format!("{base}/responses")
    } else {
        format!("{base}/v1/responses")
    }
}

fn responses_request(messages: &[Value], tools: &[Value], model: &str) -> Value {
    let mut system = Vec::new();
    let mut input: Vec<Value> = Vec::new();
    for message in messages {
        let role = message
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("user");
        let content = message.get("content");
        match role {
            "system" => {
                if let Some(text) = content.and_then(Value::as_str) {
                    system.push(text.to_string());
                }
            }
            "assistant" => {
                if let Some(text) = content.and_then(Value::as_str) {
                    if !text.is_empty() {
                        input.push(json!({ "role": "assistant", "content": text }));
                    }
                }
                if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
                    for call in calls {
                        let function = call.get("function").unwrap_or(&Value::Null);
                        input.push(json!({
                            "type": "function_call",
                            "call_id": call.get("id").and_then(Value::as_str).unwrap_or(""),
                            "name": function.get("name").and_then(Value::as_str).unwrap_or("tool"),
                            "arguments": function.get("arguments").and_then(Value::as_str).unwrap_or("{}"),
                        }));
                    }
                }
            }
            "tool" => {
                input.push(json!({
                    "type": "function_call_output",
                    "call_id": message.get("tool_call_id").and_then(Value::as_str).unwrap_or(""),
                    "output": content.and_then(Value::as_str).unwrap_or(""),
                }));
            }
            _ => {
                let parts = responses_parts(content);
                if !parts.is_empty() {
                    input.push(json!({ "role": "user", "content": parts }));
                }
            }
        }
    }
    let mut body = json!({
        "model": model,
        "input": input,
        "max_output_tokens": 8192,
    });
    if !system.is_empty() {
        body["instructions"] = json!(system.join("\n\n"));
    }
    let tools: Vec<Value> = tools
        .iter()
        .filter_map(|tool| tool.get("function"))
        .map(|function| {
            json!({
                "type": "function",
                "name": function.get("name").cloned().unwrap_or(Value::Null),
                "description": function.get("description").cloned().unwrap_or(Value::Null),
                "parameters": function.get("parameters").cloned().unwrap_or_else(|| json!({"type": "object"})),
            })
        })
        .collect();
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools);
    }
    body
}

fn responses_parts(content: Option<&Value>) -> Vec<Value> {
    match content {
        Some(Value::String(text)) => {
            if text.is_empty() {
                Vec::new()
            } else {
                vec![json!({ "type": "input_text", "text": text })]
            }
        }
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| match part.get("type").and_then(Value::as_str) {
                Some("text") | Some("input_text") => part
                    .get("text")
                    .and_then(Value::as_str)
                    .map(|text| json!({ "type": "input_text", "text": text })),
                Some("image_url") => part
                    .get("image_url")
                    .and_then(|image| image.get("url"))
                    .and_then(Value::as_str)
                    .map(|url| json!({ "type": "input_image", "image_url": url })),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn anthropic_url(base: &str) -> String {
    if base.ends_with("/v1") || base.ends_with("/messages") {
        format!("{base}/messages")
    } else {
        format!("{base}/v1/messages")
    }
}

fn anthropic_request(messages: &[Value], tools: &[Value], model: &str) -> Value {
    let mut system = Vec::new();
    let mut converted: Vec<Value> = Vec::new();
    for message in messages {
        let role = message
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("user");
        let content = message.get("content");
        match role {
            "system" => {
                if let Some(text) = content.and_then(Value::as_str) {
                    if !text.is_empty() {
                        system.push(text.to_string());
                    }
                }
            }
            "assistant" => {
                let mut blocks = Vec::new();
                anthropic_parts(content, &mut blocks);
                if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
                    for (index, call) in calls.iter().enumerate() {
                        let function = call.get("function").unwrap_or(&Value::Null);
                        let id = call
                            .get("id")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("call_{index}"));
                        let name = function
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("tool");
                        let input = function
                            .get("arguments")
                            .and_then(Value::as_str)
                            .and_then(|text| serde_json::from_str::<Value>(text).ok())
                            .unwrap_or_else(|| json!({}));
                        blocks.push(json!({
                            "type": "tool_use",
                            "id": id,
                            "name": name,
                            "input": input,
                        }));
                    }
                }
                if !blocks.is_empty() {
                    push_anthropic_message(&mut converted, "assistant", blocks);
                }
            }
            "tool" => {
                let id = message
                    .get("tool_call_id")
                    .or_else(|| message.get("tool_use_id"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let text = content
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_default();
                push_anthropic_message(
                    &mut converted,
                    "user",
                    vec![json!({
                        "type": "tool_result",
                        "tool_use_id": id,
                        "content": text,
                    })],
                );
            }
            _ => {
                let mut blocks = Vec::new();
                anthropic_parts(content, &mut blocks);
                if !blocks.is_empty() {
                    push_anthropic_message(&mut converted, "user", blocks);
                }
            }
        }
    }

    let mut body = json!({
        "model": model,
        "max_tokens": 8192,
        "messages": converted,
    });
    if !system.is_empty() {
        body["system"] = json!(system.join("\n\n"));
    }
    let tools: Vec<Value> = tools
        .iter()
        .filter_map(|tool| tool.get("function"))
        .map(|function| {
            json!({
                "name": function.get("name").cloned().unwrap_or(Value::Null),
                "description": function.get("description").cloned().unwrap_or(Value::Null),
                "input_schema": function.get("parameters").cloned().unwrap_or_else(|| json!({"type": "object"})),
            })
        })
        .collect();
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools);
    }
    body
}

fn push_anthropic_message(messages: &mut Vec<Value>, role: &str, blocks: Vec<Value>) {
    if let Some(last) = messages.last_mut() {
        if last.get("role").and_then(Value::as_str) == Some(role) {
            if let Some(content) = last.get_mut("content").and_then(Value::as_array_mut) {
                content.extend(blocks);
                return;
            }
        }
    }
    messages.push(json!({ "role": role, "content": Value::Array(blocks) }));
}

fn anthropic_parts(content: Option<&Value>, blocks: &mut Vec<Value>) {
    match content {
        Some(Value::String(text)) => {
            if !text.is_empty() {
                blocks.push(json!({ "type": "text", "text": text }));
            }
        }
        Some(Value::Array(parts)) => {
            for part in parts {
                match part.get("type").and_then(Value::as_str) {
                    Some("text") | Some("input_text") => {
                        if let Some(text) = part.get("text").and_then(Value::as_str) {
                            if !text.is_empty() {
                                blocks.push(json!({ "type": "text", "text": text }));
                            }
                        }
                    }
                    Some("image_url") => {
                        let url = part
                            .get("image_url")
                            .and_then(|image| image.get("url"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        if let Some((mime, data)) = data_url(url) {
                            blocks.push(json!({
                                "type": "image",
                                "source": {
                                    "type": "base64",
                                    "media_type": mime,
                                    "data": data,
                                },
                            }));
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

fn data_url(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("data:")?;
    let (mime, data) = rest.split_once(";base64,")?;
    Some((mime, data))
}

async fn emit_delta(
    data: &str,
    tx: &tokio::sync::mpsc::Sender<Result<Delta, ProviderError>>,
) -> Result<(), ProviderError> {
    let value: Value =
        serde_json::from_str(data).map_err(|e| ProviderError::Protocol(format!("не JSON: {e}")))?;
    // Ошибку провайдер может прислать отдельным SSE-событием (апстрим ответил 400 и т.п.).
    // Раньше она молча отбрасывалась: в событии нет `choices`, и модель выглядела «молчащей».
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("провайдер вернул ошибку без описания");
        let kind = error
            .get("type")
            .or_else(|| error.get("code"))
            .and_then(Value::as_str);
        let text = match kind {
            Some(kind) => format!("провайдер: {message} ({kind})"),
            None => format!("провайдер: {message}"),
        };
        return Err(ProviderError::Protocol(text));
    }
    if let Some((input_tokens, output_tokens, cached_tokens)) = usage_from(&value) {
        let _ = tx
            .send(Ok(Delta::Usage {
                input_tokens,
                output_tokens,
                cached_tokens,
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

/// Сколько раз повторяется запрос (оригинал: `request_max_retries`).
const REQUEST_MAX_RETRIES: u32 = 4;
/// База экспоненциальной паузы между попытками (оригинал: `RETRY_DELAY_S`).
const RETRY_BASE: std::time::Duration = std::time::Duration::from_millis(200);
/// Предел паузы по заголовку `Retry-After`.
const MAX_RETRY_AFTER: u64 = 120;

/// Коды ошибок, которые повтор не исправит (список оригинала).
const NON_RETRYABLE_CODES: &[&str] = &[
    "subscription_sharing_usage_limit_exceeded",
    "subscription_sharing_user_not_eligible",
    "subscription_sharing_unsupported_capability",
    "subscription_sharing_route_not_supported",
    "subscription_sharing_invalid_user",
    "chatpass_v2_scope_not_authorized",
    "chatpass_v2_invalid_authorization_context",
    "insufficient_quota",
    "quota_exceeded",
    "usage_limit_reached",
    "billing_hard_limit_reached",
    "invalid_api_key",
    "authentication_error",
    "permission_error",
    "invalid_request_error",
    "context_length_exceeded",
    "model_not_found",
    "content_policy_violation",
];

/// Код ошибки из тела ответа (`"code": "..."`), если он есть.
#[must_use]
pub fn error_code(body: &str) -> Option<String> {
    let value: Value = serde_json::from_str(body).ok()?;
    let code = value
        .get("error")
        .and_then(|error| error.get("code"))
        .or_else(|| value.get("code"))?;
    code.as_str().map(str::to_string)
}

/// Повторять ли ответ: только 5xx, 408/409 и 429 с советом сервера.
fn retryable_response(status: u16, body: &str, has_retry_after: bool) -> bool {
    if non_retryable_body(body) || is_overflow_body(body) {
        return false;
    }
    status >= 500
        || status == 408
        || status == 409
        || (status == 429
            && (has_retry_after
                || matches!(
                    error_code(body).as_deref(),
                    Some("rate_limit_exceeded" | "rate_limit_error")
                )))
}

fn non_retryable_body(body: &str) -> bool {
    NON_RETRYABLE_CODES.iter().any(|code| body.contains(code))
}

/// Тело ответа говорит, что контекст не помещается: повтор бесполезен.
#[must_use]
pub fn is_overflow_body(body: &str) -> bool {
    let body = body.to_lowercase();
    if body.contains("rate limit") || body.contains("too many requests") || body.contains("throttl")
    {
        return false;
    }
    if body.contains("context_length_exceeded") {
        return true;
    }
    const PATTERNS: &[&str] = &[
        "maximum context",
        "maximum prompt length",
        "exceeded model token limit",
        "context window exceeds",
        "reduce the length of the messages",
        "exceeds the available context size",
        "exceeded the model's context size",
        "prompt is too long",
        "prompt too long",
        "too many input tokens",
    ];
    if PATTERNS.iter().any(|pattern| body.contains(pattern)) {
        return true;
    }
    let compact: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
    (compact.contains("context length") || compact.contains("context window"))
        && (compact.contains("exceed") || compact.contains("limit") || compact.contains("too long"))
}

/// Отправить запрос с повторами по правилам оригинала.
async fn send_with_retries<F>(make: F) -> Result<reqwest::Response, ProviderError>
where
    F: Fn() -> reqwest::RequestBuilder,
{
    let mut attempt = 0u32;
    loop {
        let response = match make().send().await {
            Ok(response) => response,
            Err(err) => {
                if attempt < REQUEST_MAX_RETRIES {
                    let delay = retry_delay(attempt, None);
                    attempt += 1;
                    tokio::time::sleep(delay).await;
                    continue;
                }
                return Err(ProviderError::Network(err.to_string()));
            }
        };
        if response.status().is_success() {
            return Ok(response);
        }
        let status = response.status().as_u16();
        let retry_after = response.headers().get("retry-after").cloned();
        let body = response.text().await.unwrap_or_default();
        if attempt < REQUEST_MAX_RETRIES && retryable_response(status, &body, retry_after.is_some())
        {
            let delay = retry_delay(attempt, retry_after.as_ref());
            attempt += 1;
            tokio::time::sleep(delay).await;
            continue;
        }
        return Err(ProviderError::Http {
            status,
            body: error_body(&body),
        });
    }
}

/// Тело ошибки для человека: HTML-заглушка сводится к заголовку или тексту без тегов.
fn error_body(body: &str) -> String {
    let text = body.trim();
    if !text.contains('<') {
        return text.chars().take(300).collect();
    }
    let lower = text.to_ascii_lowercase();
    if let Some(start) = lower.find("<title>") {
        let rest = &text[start + "<title>".len()..];
        if let Some(end) = rest.to_ascii_lowercase().find("</title>") {
            let title = rest[..end].trim();
            if !title.is_empty() {
                return title.chars().take(200).collect();
            }
        }
    }
    let mut out = String::new();
    let mut inside = false;
    for ch in text.chars() {
        match ch {
            '<' => inside = true,
            '>' => inside = false,
            _ if !inside => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(200)
        .collect()
}

/// Пауза перед повтором после обрыва потока: `0.2·2^n` секунд.
#[must_use]
pub fn retry_pause(attempt: u32) -> std::time::Duration {
    RETRY_BASE * 2u32.pow(attempt.min(16))
}

fn retry_delay(
    attempt: u32,
    retry_after: Option<&reqwest::header::HeaderValue>,
) -> std::time::Duration {
    if let Some(value) = retry_after {
        if let Ok(text) = value.to_str() {
            if let Ok(seconds) = text.trim().parse::<u64>() {
                return std::time::Duration::from_secs(seconds.min(MAX_RETRY_AFTER));
            }
        }
    }
    RETRY_BASE * 2u32.pow(attempt.min(16))
}

fn usage_from(value: &Value) -> Option<(u64, u64, u64)> {
    let usage = value.get("usage")?;
    let input = usage
        .get("prompt_tokens")
        .or_else(|| usage.get("input_tokens"))?
        .as_u64()?;
    let output = usage
        .get("completion_tokens")
        .or_else(|| usage.get("output_tokens"))?
        .as_u64()?;
    let cached = usage
        .get("prompt_tokens_details")
        .and_then(|details| details.get("cached_tokens"))
        .or_else(|| usage.get("cache_read_input_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    Some((input, output, cached))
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
        assert_eq!(retry_delay(0, None), std::time::Duration::from_millis(200));
        assert_eq!(retry_delay(4, None), std::time::Duration::from_millis(3200));
        let header = reqwest::header::HeaderValue::from_static("1");
        assert_eq!(
            retry_delay(0, Some(&header)),
            std::time::Duration::from_secs(1)
        );
        let huge = reqwest::header::HeaderValue::from_static("9999");
        assert_eq!(
            retry_delay(0, Some(&huge)),
            std::time::Duration::from_secs(MAX_RETRY_AFTER)
        );
    }

    #[test]
    fn retryable_statuses() {
        // 5xx повторяем; 429 — только с советом сервера или кодом rate_limit.
        assert!(retryable_response(500, "{}", false));
        assert!(retryable_response(503, "{}", false));
        assert!(retryable_response(408, "{}", false));
        assert!(retryable_response(429, "{}", true));
        assert!(retryable_response(
            429,
            r#"{"error":{"code":"rate_limit_exceeded"}}"#,
            false
        ));
        assert!(!retryable_response(429, "{}", false));
        assert!(!retryable_response(400, "{}", false));
        assert!(!retryable_response(404, "{}", false));
    }

    #[test]
    fn non_retryable_codes_and_overflow_stop_retries() {
        assert!(!retryable_response(
            500,
            r#"{"error":{"code":"invalid_api_key"}}"#,
            false
        ));
        assert!(!retryable_response(
            500,
            r#"{"error":{"code":"insufficient_quota"}}"#,
            false
        ));
        assert!(!retryable_response(
            500,
            "maximum context length is 8192 tokens",
            false
        ));
        assert_eq!(
            error_code(r#"{"error":{"code":"model_not_found"}}"#).as_deref(),
            Some("model_not_found")
        );
        assert!(is_overflow_body(
            "This model's maximum context length is 8192 tokens"
        ));
        assert!(!is_overflow_body(
            "rate limit reached: context window exceeded"
        ));
    }

    #[test]
    fn usage_is_parsed() {
        let openai: Value = serde_json::from_str(
            r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":5}}"#,
        )
        .expect("json");
        assert_eq!(usage_from(&openai), Some((10, 5, 0)));
        let cached: Value = serde_json::from_str(
            r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":5,"prompt_tokens_details":{"cached_tokens":7}}}"#,
        )
        .expect("json");
        assert_eq!(usage_from(&cached), Some((10, 5, 7)));
        let other: Value =
            serde_json::from_str(r#"{"usage":{"input_tokens":7,"output_tokens":2}}"#)
                .expect("json");
        assert_eq!(usage_from(&other), Some((7, 2, 0)));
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

    #[test]
    fn anthropic_request_converts_messages_and_tools() {
        let messages = vec![
            json!({"role": "system", "content": "rules"}),
            json!({"role": "user", "content": "hi"}),
            json!({
                "role": "assistant",
                "content": "calling",
                "tool_calls": [{
                    "id": "t1",
                    "type": "function",
                    "function": {"name": "shell", "arguments": "{\"command\":\"dir\"}"}
                }]
            }),
            json!({"role": "tool", "tool_call_id": "t1", "content": "ok"}),
        ];
        let tools = vec![json!({
            "type": "function",
            "function": {
                "name": "shell",
                "description": "run",
                "parameters": {"type": "object", "properties": {"command": {"type": "string"}}}
            }
        })];
        let body = anthropic_request(&messages, &tools, "m");
        assert_eq!(body["system"], "rules");
        assert_eq!(body["messages"][1]["content"][1]["type"], "tool_use");
        assert_eq!(body["messages"][2]["content"][0]["type"], "tool_result");
        assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
        assert_eq!(
            anthropic_url("https://x/anthropic"),
            "https://x/anthropic/v1/messages"
        );
        assert_eq!(anthropic_url("https://x/v1"), "https://x/v1/messages");
    }

    #[test]
    fn responses_request_converts_messages_and_tools() {
        let messages = vec![
            json!({"role": "system", "content": "rules"}),
            json!({"role": "user", "content": "hi"}),
            json!({
                "role": "assistant",
                "content": "calling",
                "tool_calls": [{"id": "c1", "function": {"name": "shell", "arguments": "{\"command\":\"dir\"}"}}]
            }),
            json!({"role": "tool", "tool_call_id": "c1", "content": "ok"}),
        ];
        let tools = vec![json!({
            "type": "function",
            "function": {"name": "shell", "description": "run", "parameters": {"type": "object"}}
        })];
        let body = responses_request(&messages, &tools, "m");
        assert_eq!(body["instructions"], "rules");
        assert_eq!(body["input"][2]["type"], "function_call");
        assert_eq!(body["input"][3]["type"], "function_call_output");
        assert_eq!(body["tools"][0]["name"], "shell");
        assert_eq!(responses_url("https://x/v1"), "https://x/v1/responses");
        assert_eq!(responses_url("https://x"), "https://x/v1/responses");
    }

    /// Прочитать HTTP-запрос целиком: заголовки и тело по Content-Length.
    async fn read_http_request(socket: &mut tokio::net::TcpStream) -> String {
        use tokio::io::AsyncReadExt;
        let mut data = Vec::new();
        let mut buffer = [0u8; 4096];
        loop {
            if let Some(pos) = data.windows(4).position(|window| window == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&data[..pos]).to_string();
                let length = head
                    .lines()
                    .find_map(|line| line.strip_prefix("Content-Length: "))
                    .and_then(|value| value.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if data.len() >= pos + 4 + length {
                    break;
                }
            }
            let read = socket.read(&mut buffer).await.unwrap_or(0);
            if read == 0 {
                break;
            }
            data.extend_from_slice(&buffer[..read]);
        }
        String::from_utf8_lossy(&data).to_string()
    }

    #[tokio::test]
    async fn an_sse_error_reaches_the_caller() {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let _ = read_http_request(&mut socket).await;
            let body = "data: {\"error\":{\"message\":\"локальная модель ответила 400\",\"type\":\"upstream_error\"}}\n\ndata: [DONE]\n\n";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(response.as_bytes()).await;
        });
        let client = ChatClient::new(format!("http://{addr}/v1"), "test", None);
        let mut rx = client
            .stream(&[json!({"role": "user", "content": "привет"})], &[])
            .await
            .expect("стрим открыт");
        let mut message = None;
        while let Some(item) = rx.recv().await {
            if let Err(err) = item {
                message = Some(err.to_string());
                break;
            }
        }
        let message = message.expect("ошибка из SSE должна дойти до вызывающего");
        assert!(
            message.contains("локальная модель ответила 400"),
            "{message}"
        );
    }

    async fn request_has_reasoning_effort(supported: bool) -> bool {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let request = read_http_request(&mut socket).await;
            let _ = tx.send(request);
            let body = "data: [DONE]\n\n";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(response.as_bytes()).await;
        });
        let client = ChatClient::new(format!("http://{addr}/v1"), "test", None)
            .with_options(Some("medium".to_string()), false)
            .with_reasoning_effort_support(supported);
        let mut stream = client
            .stream(&[json!({"role": "user", "content": "привет"})], &[])
            .await
            .expect("стрим открыт");
        while stream.recv().await.is_some() {}
        rx.await
            .expect("запрос пришёл")
            .contains("reasoning_effort")
    }

    #[tokio::test]
    async fn reasoning_effort_is_omitted_when_the_api_rejects_it() {
        assert!(
            request_has_reasoning_effort(true).await,
            "поддерживающий API должен получать reasoning_effort"
        );
        assert!(
            !request_has_reasoning_effort(false).await,
            "провайдер с supportsReasoningEffort=false не должен получать параметр"
        );
    }
}

#[tokio::test]
async fn a_500_is_retried_and_then_succeeds() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        for attempt in 0..2 {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let mut buffer = [0u8; 4096];
            let _ = socket.read(&mut buffer).await;
            let (status, body) = if attempt == 0 {
                ("500 Internal Server Error", "boom")
            } else {
                ("200 OK", "data: [DONE]\n\n")
            };
            let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
            let _ = socket.write_all(response.as_bytes()).await;
        }
    });
    let client = ChatClient::new(format!("http://{addr}/v1"), "test", None);
    let mut rx = client
        .stream(&[json!({"role": "user", "content": "привет"})], &[])
        .await
        .expect("вторая попытка проходит");
    while rx.recv().await.is_some() {}
}

#[tokio::test]
async fn a_non_retryable_code_fails_at_once() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        let mut buffer = [0u8; 4096];
        let _ = socket.read(&mut buffer).await;
        let body = r#"{"error":{"code":"invalid_api_key"}}"#;
        let response = format!(
                "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
        let _ = socket.write_all(response.as_bytes()).await;
    });
    let client = ChatClient::new(format!("http://{addr}/v1"), "test", None);
    let started = std::time::Instant::now();
    let error = client
        .stream(&[json!({"role": "user", "content": "привет"})], &[])
        .await
        .expect_err("повтор бесполезен");
    assert!(error.to_string().contains("invalid_api_key"), "{error}");
    assert!(
        started.elapsed() < std::time::Duration::from_millis(150),
        "без паузы перед повтором"
    );
}
