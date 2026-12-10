//! Строки интерфейса: русский по умолчанию, английский — как переключатель.
//!
//! Каждый ключ обязан иметь обе локали: это проверяется тестом, чтобы
//! русская версия не отставала от английской.
//!
//! Что не переводится никогда (как в оригинале): вывод команд, код, пути,
//! сырые ответы API, названия моделей и провайдеров.

/// Язык интерфейса.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    /// Русский (по умолчанию).
    #[default]
    Ru,
    /// Английский.
    En,
}

impl Lang {
    /// Разбор тега: `ru`, `ru-RU`, `en`, `en-US`.
    pub fn from_tag(tag: &str) -> Option<Self> {
        let lower = tag.trim().to_ascii_lowercase();
        if lower.starts_with("ru") {
            Some(Self::Ru)
        } else if lower.starts_with("en") {
            Some(Self::En)
        } else {
            None
        }
    }

    /// Канонический тег.
    pub fn tag(self) -> &'static str {
        match self {
            Self::Ru => "ru",
            Self::En => "en",
        }
    }

    /// Язык из окружения (`FREEHAND_LANG`), иначе русский.
    pub fn from_env() -> Self {
        match std::env::var("FREEHAND_LANG") {
            Ok(value) => Self::from_tag(&value).unwrap_or(Self::Ru),
            Err(_) => Self::Ru,
        }
    }
}

/// Одна строка каталога.
pub struct Entry {
    /// Ключ.
    pub key: &'static str,
    /// Русский текст.
    pub ru: &'static str,
    /// Английский текст.
    pub en: &'static str,
}

/// Каталог строк. Ключи уникальны, обе локали заполнены.
pub const CATALOG: &[Entry] = &[
    Entry {
        key: "app.about",
        ru: "Агентный харнес, который оставляет решения модели",
        en: "An agent harness that leaves the decisions to the model",
    },
    Entry {
        key: "cli.lang.help",
        ru: "Язык интерфейса: ru или en (по умолчанию ru)",
        en: "Interface language: ru or en (default ru)",
    },
    Entry {
        key: "doctor.title",
        ru: "Проверка окружения",
        en: "Environment check",
    },
    Entry {
        key: "doctor.pwsh",
        ru: "PowerShell 7 (pwsh)",
        en: "PowerShell 7 (pwsh)",
    },
    Entry {
        key: "doctor.powershell",
        ru: "Windows PowerShell 5.1",
        en: "Windows PowerShell 5.1",
    },
    Entry {
        key: "doctor.home",
        ru: "Каталог данных",
        en: "Data directory",
    },
    Entry {
        key: "doctor.utf8",
        ru: "Кодировка консоли UTF-8",
        en: "Console encoding UTF-8",
    },
    Entry {
        key: "doctor.ok",
        ru: "есть",
        en: "present",
    },
    Entry {
        key: "doctor.missing",
        ru: "нет",
        en: "missing",
    },
    Entry {
        key: "plan.title",
        ru: "Волны порта",
        en: "Port waves",
    },
    Entry {
        key: "models.empty",
        ru: "models.json не найден или пуст",
        en: "models.json is missing or empty",
    },
    Entry {
        key: "models.default",
        ru: "По умолчанию",
        en: "Default",
    },
    Entry {
        key: "mcp.empty",
        ru: "mcp.json не найден или пуст",
        en: "mcp.json is missing or empty",
    },
    Entry {
        key: "plan.w0",
        ru: "W0  каркас, локализация, CI",
        en: "W0  scaffold, i18n, CI",
    },
    Entry {
        key: "plan.w1",
        ru: "W1  агент, openai-chat, shell-инструмент",
        en: "W1  agent, openai-chat, shell tool",
    },
    Entry {
        key: "plan.w2",
        ru: "W2  сессии, снапшоты, undo",
        en: "W2  sessions, snapshots, undo",
    },
    Entry {
        key: "plan.w3",
        ru: "W3  TUI (ratatui)",
        en: "W3  TUI (ratatui)",
    },
    Entry {
        key: "plan.w4",
        ru: "W4  провайдеры, авторизация, метр",
        en: "W4  providers, auth, meter",
    },
    Entry {
        key: "plan.w5",
        ru: "W5  MCP, ACP, skills, hooks",
        en: "W5  MCP, ACP, skills, hooks",
    },
    Entry {
        key: "plan.w6",
        ru: "W6  веб-интерфейс (axum)",
        en: "W6  web interface (axum)",
    },
    Entry {
        key: "plan.w7",
        ru: "W7  workbench: файлы, git, терминал",
        en: "W7  workbench: files, git, terminal",
    },
    Entry {
        key: "plan.w8",
        ru: "W8  desktop (Tauri)",
        en: "W8  desktop (Tauri)",
    },
    Entry {
        key: "plan.w9",
        ru: "W9  MSI, winget, документация",
        en: "W9  MSI, winget, docs",
    },
    Entry {
        key: "plan.status.done",
        ru: "готово",
        en: "done",
    },
    Entry {
        key: "plan.status.wip",
        ru: "в работе",
        en: "in progress",
    },
    Entry {
        key: "plan.status.todo",
        ru: "не начато",
        en: "not started",
    },
    Entry {
        key: "plan.hint",
        ru: "Подробности и оценки — в PLAN.md",
        en: "Details and estimates are in PLAN.md",
    },
    Entry {
        key: "sessions.empty",
        ru: "Сессий пока нет.",
        en: "No sessions yet.",
    },
    Entry {
        key: "sessions.header",
        ru: "ID                              СОЗДАНА                    ХОДОВ  КАТАЛОГ",
        en: "ID                              CREATED                    TURNS  CWD",
    },
    Entry {
        key: "sessions.show.title",
        ru: "Сессия",
        en: "Session",
    },
    Entry {
        key: "sessions.field.cwd",
        ru: "каталог",
        en: "directory",
    },
    Entry {
        key: "sessions.field.created",
        ru: "создана",
        en: "created",
    },
    Entry {
        key: "sessions.field.turns",
        ru: "ходов",
        en: "turns",
    },
    Entry {
        key: "sessions.field.title",
        ru: "заголовок",
        en: "title",
    },
    Entry {
        key: "sessions.imported",
        ru: "Импортирована сессия",
        en: "Imported session",
    },
    Entry {
        key: "sessions.messages",
        ru: "сообщений",
        en: "messages",
    },
    Entry {
        key: "sessions.warning",
        ru: "предупреждение:",
        en: "warning:",
    },
    Entry {
        key: "undo.none",
        ru: "Нет чекпоинтов.",
        en: "No checkpoints.",
    },
    Entry {
        key: "undo.no_changes",
        ru: "Ход не менял файлов.",
        en: "The turn changed no files.",
    },
    Entry {
        key: "undo.done",
        ru: "Возвращено:",
        en: "Restored:",
    },
    Entry {
        key: "undo.conflict",
        ru: "Конфликт: файлы изменены после хода. Ничего не восстановлено:",
        en: "Conflict: files changed after the turn. Nothing was restored:",
    },
    Entry {
        key: "undo.no_session",
        ru: "Нет сессии для текущего каталога; укажите --session.",
        en: "No session for the current directory; pass --session.",
    },
    Entry {
        key: "undo.list.title",
        ru: "Чекпоинты:",
        en: "Checkpoints:",
    },
    Entry {
        key: "undo.open",
        ru: " (без конца)",
        en: " (no end)",
    },
    Entry {
        key: "role.user",
        ru: "вы",
        en: "you",
    },
    Entry {
        key: "role.assistant",
        ru: "модель",
        en: "model",
    },
    Entry {
        key: "role.system",
        ru: "система",
        en: "system",
    },
    Entry {
        key: "role.tool",
        ru: "инструмент",
        en: "tool",
    },
    Entry {
        key: "role.other",
        ru: "?",
        en: "?",
    },
    Entry {
        key: "tui.you",
        ru: "Вы: ",
        en: "You: ",
    },
    Entry {
        key: "tui.assistant",
        ru: "FreeHand: ",
        en: "FreeHand: ",
    },
    Entry {
        key: "tui.context",
        ru: "Контекст",
        en: "Context",
    },
    Entry {
        key: "tui.context.none",
        ru: "—",
        en: "—",
    },
    Entry {
        key: "tui.placeholder",
        ru: "Введите сообщение…",
        en: "Type a message…",
    },
    Entry {
        key: "tui.line.one",
        ru: "строка",
        en: "line",
    },
    Entry {
        key: "tui.line.few",
        ru: "строки",
        en: "lines",
    },
    Entry {
        key: "tui.line.many",
        ru: "строк",
        en: "lines",
    },
    Entry {
        key: "tui.output",
        ru: "вывод",
        en: "output",
    },
    Entry {
        key: "tui.seconds",
        ru: "с",
        en: "s",
    },
    Entry {
        key: "tui.timeout",
        ru: "таймаут",
        en: "timeout",
    },
    Entry {
        key: "tui.cancelled",
        ru: "отменено",
        en: "cancelled",
    },
    Entry {
        key: "tui.not_started",
        ru: "не запущено",
        en: "not started",
    },
    Entry {
        key: "tui.denied",
        ru: "отклонено",
        en: "denied",
    },
    Entry {
        key: "tui.truncated",
        ru: "усечено",
        en: "truncated",
    },
    Entry {
        key: "tui.ok",
        ru: "ok",
        en: "ok",
    },
    Entry {
        key: "tui.busy",
        ru: "Ход уже идёт: дождитесь ответа или нажмите Esc",
        en: "A turn is running: wait for it or press Esc",
    },
    Entry {
        key: "tui.queued",
        ru: "В очереди",
        en: "Queued",
    },
    Entry {
        key: "tui.help.title",
        ru: "Клавиши",
        en: "Keys",
    },
    Entry {
        key: "tui.help",
        ru: "Enter — отправить\nEsc — отмена или очистка ввода\nCtrl-C — отмена, без хода — выход\nCtrl-D — выход\nCtrl-G — написать сообщение в редакторе, Ctrl-V — вставить изображение или текст\nCtrl-O — полный вывод вызова\nCtrl-L — перерисовать экран\nPgUp / PgDn — прокрутка ленты\n↑ / ↓ — история ввода\nAlt+Enter / Ctrl-J — перенос строки\n? — эта справка\n/quit — выход, /help — справка\n/model <имя> — сменить модель\n/trust — доверие к папкам\n/elevate — перезапуск с UAC",
        en: "Enter — send\nEsc — stop or clear the input\nCtrl-C — stop; when idle, quit\nCtrl-D — quit\nCtrl-G — write the message in an editor, Ctrl-V — paste an image or text\nCtrl-O — full tool output\nCtrl-L — redraw\nPgUp / PgDn — scroll the feed\n↑ / ↓ — input history\nAlt+Enter / Ctrl-J — new line\n? — this help\n/quit — quit, /help — help\n/model <name> — switch model\n/trust — folder trust\n/elevate — relaunch with UAC",
    },
    Entry {
        key: "tui.editor.failed",
        ru: "Не удалось открыть редактор",
        en: "Could not open the editor",
    },
    Entry {
        key: "tui.command.unknown",
        ru: "Неизвестная команда",
        en: "Unknown command",
    },
    Entry {
        key: "tui.model.usage",
        ru: "Использование: /model <имя>",
        en: "Usage: /model <name>",
    },
    Entry {
        key: "tui.model.set",
        ru: "Модель",
        en: "Model",
    },
    Entry {
        key: "tui.model.window",
        ru: "окно",
        en: "window",
    },
    Entry {
        key: "tui.effort.title",
        ru: "Мышление",
        en: "Reasoning",
    },
    Entry {
        key: "tui.effort.default",
        ru: "по умолчанию",
        en: "default",
    },
    Entry {
        key: "tui.effort.set",
        ru: "Мышление",
        en: "Reasoning",
    },
    Entry {
        key: "tui.trust",
        ru: "Доверие",
        en: "Trust",
    },
    Entry {
        key: "tui.trust.always",
        ru: "все папки",
        en: "every folder",
    },
    Entry {
        key: "tui.trust.ask",
        ru: "только по подтверждению",
        en: "explicit only",
    },
    Entry {
        key: "tui.trust.usage",
        ru: "Использование: /trust always|ask",
        en: "Usage: /trust always|ask",
    },
    Entry {
        key: "tui.elevate.failed",
        ru: "Не удалось перезапустить с правами администратора",
        en: "Could not relaunch as administrator",
    },
    Entry {
        key: "tui.image.attached",
        ru: "Изображение прикреплено",
        en: "Image attached",
    },
    Entry {
        key: "tui.image.failed",
        ru: "Не удалось вставить изображение",
        en: "Could not paste the image",
    },
    Entry {
        key: "tui.drop.files",
        ru: "Файлов в контексте",
        en: "Files in context",
    },
    Entry {
        key: "tui.models.title",
        ru: "Модели",
        en: "Models",
    },
    Entry {
        key: "tui.files.title",
        ru: "Файлы",
        en: "Files",
    },
    Entry {
        key: "tui.menu.title",
        ru: "Команды",
        en: "Commands",
    },
    Entry {
        key: "tui.menu",
        ru: "model — сменить модель\nupdate — обновить с GitHub\neffort — уровень reasoning\nthinking — режим thinking\ntheme — тема оформления\nresume — продолжить сессию\ninit — создать AGENTS.md\nreview — ревью изменений\ncontext — открыть контекст в редакторе\nskills — skills этой папки\ndiff — изменения файлов\nundo — отменить ход\ncopy — скопировать последний ответ\nfork — ветка сессии\nvim — vim-режим\nmouse — захват мыши\nexport — экспорт сессии\nstatus — модель, доверие, контекст\nusage — расход токенов\nnew — новая сессия\nrename — переименовать сессию\nmcp — MCP-серверы\nlogin — вход\nlogout — выход из аккаунта\nhelp — справка\nquit — выход",
        en: "model — switch model\nupdate — update from GitHub\neffort — reasoning level\nthinking — thinking mode\ntheme — color theme\nresume — resume a session\ninit — write AGENTS.md\nreview — review changes\ncontext — edit the context\nskills — skills in this folder\ndiff — changed files\nundo — undo a turn\ncopy — copy the last reply\nfork — fork the session\nvim — vim mode\nmouse — mouse capture\nexport — export the session\nstatus — model, trust, context\nusage — token usage\nnew — new session\nrename — rename session\nmcp — MCP servers\nlogin — sign in\nlogout — sign out\nhelp — help\nquit — quit",
    },
    Entry {
        key: "tui.update.title",
        ru: "Обновление",
        en: "Update",
    },
    Entry {
        key: "tui.update.running",
        ru: "Скачиваю последний релиз с GitHub…",
        en: "Downloading the latest release from GitHub…",
    },
    Entry {
        key: "tui.update.failed",
        ru: "Обновление не удалось",
        en: "Update failed",
    },
    Entry {
        key: "tui.update.close",
        ru: "Esc — закрыть",
        en: "Esc to close",
    },
    Entry {
        key: "tui.update.installed",
        ru: "Установлена версия",
        en: "Installed version",
    },
    Entry {
        key: "tui.update.restart",
        ru: "Перезагрузить харнес?",
        en: "Restart the harness?",
    },
    Entry {
        key: "tui.update.choice",
        ru: "Enter — да, Esc — нет",
        en: "Enter — yes, Esc — no",
    },
    Entry {
        key: "tui.command.not_implemented",
        ru: "Пока не реализовано",
        en: "Not implemented yet",
    },
    Entry {
        key: "sessions.remove.confirm",
        ru: "Подтверди удаление: fh sessions rm <id> --yes",
        en: "Confirm deletion: fh sessions rm <id> --yes",
    },
    Entry {
        key: "check.no_model",
        ru: "Модель не настроена",
        en: "Model is not configured",
    },
    Entry {
        key: "check.failed",
        ru: "Проверка не прошла",
        en: "Check failed",
    },
    Entry {
        key: "check.empty",
        ru: "Провайдер вернул пустой ответ",
        en: "Provider returned an empty reply",
    },
    Entry {
        key: "check.ok",
        ru: "Провайдер отвечает",
        en: "Provider responds",
    },
    Entry {
        key: "cli.skills.none",
        ru: "Skills не найдены.",
        en: "No skills found.",
    },
    Entry {
        key: "tui.ctrl_c",
        ru: "Ещё раз Ctrl-C — выход",
        en: "Press Ctrl-C again to quit",
    },
    Entry {
        key: "tui.status",
        ru: "Состояние",
        en: "Status",
    },
    Entry {
        key: "tui.usage",
        ru: "Расход",
        en: "Usage",
    },
    Entry {
        key: "tui.skills.none",
        ru: "Skills не найдены",
        en: "No skills found",
    },
    Entry {
        key: "tui.mcp.none",
        ru: "MCP-серверы не настроены",
        en: "No MCP servers configured",
    },
    Entry {
        key: "tui.copy.ok",
        ru: "Ответ скопирован",
        en: "Reply copied",
    },
    Entry {
        key: "tui.copy.fail",
        ru: "Нечего копировать",
        en: "Nothing to copy",
    },
    Entry {
        key: "tui.diff.empty",
        ru: "Изменений нет",
        en: "No changes",
    },
    Entry {
        key: "tui.search",
        ru: "Поиск",
        en: "Search",
    },
    Entry {
        key: "tui.search.none",
        ru: "нет совпадений",
        en: "no matches",
    },
    Entry {
        key: "tui.find",
        ru: "Поиск по ленте",
        en: "Find in feed",
    },
    Entry {
        key: "tui.find.prompt",
        ru: "введите запрос",
        en: "type a query",
    },
    Entry {
        key: "tui.find.none",
        ru: "нет совпадений",
        en: "no matches",
    },
    Entry {
        key: "compact.start",
        ru: "сжимаю контекст",
        en: "compacting context",
    },
    Entry {
        key: "compact.done",
        ru: "Контекст сжат: {from} → {to} токенов",
        en: "Context compacted: {from} → {to} tokens",
    },
    Entry {
        key: "compact.failed",
        ru: "Сжатие контекста пропущено: {error}",
        en: "Context compaction skipped: {error}",
    },
    Entry {
        key: "error.unknown_key",
        ru: "неизвестный ключ строки",
        en: "unknown string key",
    },
];

/// Строка по ключу; при отсутствии возвращается сам ключ (видно в отладке).
pub fn tr(lang: Lang, key: &str) -> &'static str {
    for entry in CATALOG {
        if entry.key == key {
            return match lang {
                Lang::Ru => entry.ru,
                Lang::En => entry.en,
            };
        }
    }
    // Возвращаем утечку статической строки-ключа, чтобы подпись не исчезла.
    Box::leak(key.to_string().into_boxed_str())
}

/// Русская форма множественного числа: 1 файл, 2 файла, 5 файлов.
pub fn plural_ru(n: i64, one: &'static str, few: &'static str, many: &'static str) -> &'static str {
    let n = n.abs() % 100;
    let n1 = n % 10;
    if n > 10 && n < 20 {
        return many;
    }
    match n1 {
        1 => one,
        2..=4 => few,
        _ => many,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn keys_are_unique() {
        let mut seen = HashSet::new();
        for entry in CATALOG {
            assert!(seen.insert(entry.key), "дубликат ключа: {}", entry.key);
        }
    }

    #[test]
    fn both_locales_filled() {
        for entry in CATALOG {
            assert!(!entry.ru.is_empty(), "пустой ru: {}", entry.key);
            assert!(!entry.en.is_empty(), "пустой en: {}", entry.key);
        }
    }

    #[test]
    fn lang_from_tag() {
        assert_eq!(Lang::from_tag("ru-RU"), Some(Lang::Ru));
        assert_eq!(Lang::from_tag("EN"), Some(Lang::En));
        assert_eq!(Lang::from_tag("de"), None);
    }

    #[test]
    fn russian_plurals() {
        assert_eq!(plural_ru(1, "файл", "файла", "файлов"), "файл");
        assert_eq!(plural_ru(2, "файл", "файла", "файлов"), "файла");
        assert_eq!(plural_ru(5, "файл", "файла", "файлов"), "файлов");
        assert_eq!(plural_ru(11, "файл", "файла", "файлов"), "файлов");
        assert_eq!(plural_ru(21, "файл", "файла", "файлов"), "файл");
    }

    #[test]
    fn translation_lookup() {
        assert_eq!(tr(Lang::Ru, "doctor.title"), "Проверка окружения");
        assert_eq!(tr(Lang::En, "doctor.title"), "Environment check");
    }
}
