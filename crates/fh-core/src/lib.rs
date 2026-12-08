//! Ядро агента: типы сообщений и транскрипта.
//!
//! Формат совместим с `transcript.json` Python-оригинала (Freehand, MIT):
//! те же имена полей, чтобы существующие сессии читались без миграции.

use serde::{Deserialize, Serialize};

/// Роль участника разговора.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Пользователь.
    User,
    /// Модель.
    Assistant,
    /// Результат вызова инструмента.
    Tool,
}

/// Часть содержимого сообщения.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentPart {
    /// Текст.
    Text { text: String },
    /// Изображение (base64 и медиатип).
    Image { media_type: String, data: String },
}

/// Запись транскрипта.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// Кто говорит.
    pub role: Role,
    /// Части содержимого.
    #[serde(default)]
    pub content: Vec<ContentPart>,
    /// Вызовы инструментов (для assistant).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    /// Идентификатор вызова, на который отвечает tool-сообщение.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

/// Вызов инструмента моделью.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    /// Идентификатор вызова.
    pub id: String,
    /// Имя инструмента.
    pub name: String,
    /// Аргументы как JSON-значение.
    pub arguments: serde_json::Value,
}

impl Message {
    /// Текстовое сообщение пользователя.
    pub fn user(text: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: vec![ContentPart::Text { text: text.into() }],
            tool_calls: Vec::new(),
            tool_call_id: None,
        }
    }

    /// Склеенный текст всех текстовых частей.
    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter_map(|part| match part {
                ContentPart::Text { text } => Some(text.as_str()),
                ContentPart::Image { .. } => None,
            })
            .collect::<Vec<_>>()
            .join("")
    }
}

/// Метаданные сессии.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionMeta {
    /// Идентификатор сессии.
    pub id: String,
    /// Рабочий каталог.
    pub workdir: String,
    /// Модель.
    #[serde(default)]
    pub model: Option<String>,
    /// Провайдер.
    #[serde(default)]
    pub provider: Option<String>,
}

/// Версия ядра.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_message_roundtrip() {
        let msg = Message::user("привет");
        let json = serde_json::to_string(&msg).expect("сериализация");
        assert!(json.contains("\"role\":\"user\""));
        let back: Message = serde_json::from_str(&json).expect("десериализация");
        assert_eq!(back, msg);
        assert_eq!(back.text(), "привет");
    }

    #[test]
    fn tool_call_roundtrip() {
        let msg = Message {
            role: Role::Assistant,
            content: Vec::new(),
            tool_calls: vec![ToolCall {
                id: "call_1".into(),
                name: "shell".into(),
                arguments: serde_json::json!({ "command": "dir" }),
            }],
            tool_call_id: None,
        };
        let json = serde_json::to_string(&msg).expect("сериализация");
        let back: Message = serde_json::from_str(&json).expect("десериализация");
        assert_eq!(back, msg);
    }
}
