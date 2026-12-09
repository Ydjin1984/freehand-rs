//! Напоминания о прогрессе (порт `runtime/progress.py`).
//!
//! Напоминание едет в существующем запросе к модели и никогда не запускает
//! свой: бюджет молчания считается на один ход человека.

use std::time::Instant;

/// Что дописывается в системный промпт при включённых напоминаниях.
pub const PROMPT: &str = "
## Progress updates
Before your first tool call, state in one sentence what you are about to do. While working, give short updates at
key moments: when you find something, change direction, or hit a blocker. Brief is good; silent is not. One sentence
per update is almost always enough. Use the person's language.
Share useful findings, decisions and next steps, not your internal deliberation. Group related operations into one
update rather than narrating each tool call. Do not invent progress or repeat an update when nothing has changed.
Before a lengthy operation, briefly say what you are doing and why. If work remains, include your update with the
next tool call in the same response: a reply without a tool call ends your turn. Finish with the result, not a promise
to keep working.
";

/// Текст напоминания, который видит модель.
pub const REMINDER: &str = "[harness] The user hasn't heard from you in a while. As you continue, keep them updated \
when there's something to tell: a finding, a change of plan, or a blocker. One short sentence is enough; don't \
narrate internal deliberation or invent progress. If work remains, include the update with your next tool call in \
the same response.";

/// Через сколько пустых ответов напомнить.
const SILENT_RESPONSES: u32 = 5;
/// Через сколько секунд молчания напомнить.
const SILENT_SECONDS: u64 = 60;
/// Сколько напоминаний за ход допустимо.
const MAX_REMINDERS: u32 = 3;

/// Бюджет молчания одного хода человека.
#[derive(Debug, Clone)]
pub struct Reminder {
    since: Instant,
    silent: u32,
    sent: u32,
}

impl Default for Reminder {
    fn default() -> Self {
        Self::new()
    }
}

impl Reminder {
    /// Новый бюджет: отсчёт с текущего момента.
    #[must_use]
    pub fn new() -> Self {
        Self {
            since: Instant::now(),
            silent: 0,
            sent: 0,
        }
    }

    /// Учесть ответ модели: текст считается отчётом о прогрессе.
    pub fn observe(&mut self, text: &str) {
        self.observe_at(text, Instant::now());
    }

    /// Напоминание, если человек давно ничего не слышал.
    pub fn note(&mut self) -> Option<&'static str> {
        self.note_at(Instant::now())
    }

    fn observe_at(&mut self, text: &str, now: Instant) {
        if text.trim().is_empty() {
            self.silent = self.silent.saturating_add(1);
        } else {
            self.since = now;
            self.silent = 0;
            self.sent = 0;
        }
    }

    fn note_at(&mut self, now: Instant) -> Option<&'static str> {
        if self.silent == 0 || self.sent >= MAX_REMINDERS {
            return None;
        }
        if self.silent < SILENT_RESPONSES
            && now.saturating_duration_since(self.since).as_secs() < SILENT_SECONDS
        {
            return None;
        }
        self.sent = self.sent.saturating_add(1);
        // Отсчёт заново от напоминания, а не от исходного отчёта: иначе
        // напоминания по времени копились бы.
        self.silent = 0;
        self.since = now;
        Some(REMINDER)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn text_resets_the_silence_budget() {
        let mut reminder = Reminder::new();
        let start = Instant::now();
        for _ in 0..4 {
            reminder.observe_at("", start);
        }
        reminder.observe_at("нашёл причину", start);
        assert_eq!(
            reminder.note_at(start),
            None,
            "после отчёта напоминаний нет"
        );
    }

    #[test]
    fn five_silent_replies_trigger_reminder() {
        let mut reminder = Reminder::new();
        let start = Instant::now();
        for count in 1..=4 {
            reminder.observe_at("", start);
            assert_eq!(reminder.note_at(start), None, "тишина {count} мало");
        }
        reminder.observe_at("", start);
        assert!(reminder.note_at(start).is_some(), "пятая тишина напоминает");
    }

    #[test]
    fn a_minute_of_silence_is_enough_even_after_one_empty_reply() {
        let mut reminder = Reminder::new();
        let start = Instant::now();
        reminder.observe_at("", start);
        assert_eq!(reminder.note_at(start + Duration::from_secs(59)), None);
        assert!(reminder.note_at(start + Duration::from_secs(60)).is_some());
    }

    #[test]
    fn no_more_than_three_reminders_per_turn() {
        let mut reminder = Reminder::new();
        let start = Instant::now();
        for _ in 0..3 {
            for _ in 0..5 {
                reminder.observe_at("", start);
            }
            assert!(reminder.note_at(start).is_some());
        }
        for _ in 0..5 {
            reminder.observe_at("", start);
        }
        assert_eq!(reminder.note_at(start), None, "четвёртого напоминания нет");
    }

    #[test]
    fn the_texts_match_the_original() {
        assert!(PROMPT.starts_with("\n## Progress updates\n"));
        assert!(PROMPT.ends_with("keep working.\n"));
        assert!(REMINDER.starts_with("[harness] The user hasn't heard from you in a while."));
        assert!(REMINDER.ends_with("in the same response."));
    }
}
