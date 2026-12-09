//! Внутренние события и внешний NDJSON.

use serde::Serialize;

/// Событие хода. `seq` монотонен в пределах прогона; `turn_id` — номер хода,
/// `call_id` — идентификатор вызова инструмента от модели.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// Начало хода.
    TurnStarted {
        /// Номер хода.
        turn_id: u32,
    },
    /// Фрагмент текста модели.
    Text {
        /// Номер хода.
        turn_id: u32,
        /// Текст.
        delta: String,
    },
    /// Начало вызова инструмента.
    ToolStarted {
        /// Номер хода.
        turn_id: u32,
        /// Идентификатор вызова.
        call_id: String,
        /// Имя инструмента.
        name: String,
        /// Команда.
        command: String,
    },
    /// Завершение вызова.
    ToolFinished {
        /// Номер хода.
        turn_id: u32,
        /// Идентификатор вызова.
        call_id: String,
        /// Исход: exited / timed_out / cancelled / spawn_error / denied.
        outcome: String,
        /// Причина для не-`exited`.
        reason: Option<String>,
        /// Код возврата при наличии.
        exit_code: Option<i32>,
        /// Длительность, мс.
        duration_ms: u64,
        /// Байт stdout всего.
        stdout_bytes: usize,
        /// Байт stderr всего.
        stderr_bytes: usize,
        /// Вывод усечён.
        truncated: bool,
        /// Короткий фрагмент stderr для UI.
        stderr_preview: String,
    },
    /// Начало сжатия контекста.
    CompactionStarted {
        /// Оценка контекста до сжатия.
        tokens_before: u64,
        /// Причина: threshold или overflow.
        reason: String,
    },
    /// Контекст сжат.
    Compaction {
        /// Оценка контекста до сжатия.
        tokens_before: u64,
        /// Оценка контекста после сжатия.
        estimated_tokens_after: u64,
        /// Сколько сообщений было.
        old_items: usize,
        /// Сколько стало.
        new_items: usize,
        /// Причина: threshold или overflow.
        reason: String,
    },
    /// Сжатие не удалось или не имело смысла.
    CompactionFailed {
        /// Пояснение.
        error: String,
    },
    /// Конец хода.
    TurnFinished {
        /// Номер хода.
        turn_id: u32,
    },
    /// Финальный результат.
    Result {
        /// Ответ модели.
        text: String,
        /// Сколько ходов заняло.
        turns: u32,
    },
    /// Ошибка прогона.
    Error {
        /// Сообщение.
        message: String,
    },
    /// Прогон остановлен условием, а не ошибкой.
    Stopped {
        /// Статус: `stopped_max_turns`, `context_full`, `stopped_max_cost`, `stopped_usage_limit`.
        status: String,
        /// Что показать человеку.
        summary: String,
    },
}

/// Событие с порядковым номером для внешнего NDJSON.
#[derive(Debug, Clone, Serialize)]
pub struct SeqEvent {
    /// Сквозной номер.
    pub seq: u64,
    /// Событие.
    #[serde(flatten)]
    pub event: Event,
}
