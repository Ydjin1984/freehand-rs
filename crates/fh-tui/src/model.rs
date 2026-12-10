//! Состояние TUI и форматы строк: ветки, вызовы, шкала контекста.

use std::path::PathBuf;

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use fh_core::ImageInput;
use fh_store::{Pricing, Session, Trust};
use ratatui::text::Line;

use fh_core::Event;
use fh_i18n::{plural_ru, tr, Lang};

/// Начало ветки или промежуточный шаг.
pub const BRANCH: &str = "├─";
/// Завершение ветки.
pub const CLOSE: &str = "└─";
/// Продолжение строки.
pub const PIPE: &str = "│";
/// Многоточие (в ASCII-режиме заменяется).
pub const ELLIPSIS: &str = "…";
/// Заполненная ячейка шкалы.
pub const BAR_FULL: &str = "█";
/// Пустая ячейка шкалы.
pub const BAR_EMPTY: &str = "░";

/// Оформление: цвет и ASCII-символы.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    /// Цвет включён (NO_COLOR и --no-color выключают).
    pub color: bool,
    /// ASCII-символы вместо рамок.
    pub ascii: bool,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            color: true,
            ascii: false,
        }
    }
}

impl Theme {
    /// Символ с ASCII-заменой.
    pub fn glyph<'a>(&self, unicode: &'a str, ascii: &'a str) -> &'a str {
        if self.ascii {
            ascii
        } else {
            unicode
        }
    }

    /// Многоточие.
    pub fn ellipsis(&self) -> &'static str {
        if self.ascii {
            "~"
        } else {
            ELLIPSIS
        }
    }
}

/// Поле ввода с курсором.
#[derive(Debug, Default)]
pub struct Input {
    chars: Vec<char>,
    cursor: usize,
}

impl Input {
    /// Текст.
    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    /// Символы.
    pub fn chars(&self) -> &[char] {
        &self.chars
    }

    /// Позиция курсора (в символах).
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Пусто.
    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    /// Сколько строк занимает ввод.
    pub fn line_count(&self) -> usize {
        self.chars.iter().filter(|ch| **ch == '\n').count() + 1
    }

    /// Вставить символ.
    pub fn push(&mut self, ch: char) {
        self.chars.insert(self.cursor, ch);
        self.cursor += 1;
    }

    /// Вставить строку.
    pub fn insert_str(&mut self, text: &str) {
        for ch in text.chars() {
            self.push(ch);
        }
    }

    /// Удалить символ перед курсором.
    pub fn backspace(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        self.cursor -= 1;
        self.chars.remove(self.cursor);
        true
    }

    /// Удалить символ под курсором.
    pub fn delete(&mut self) -> bool {
        if self.cursor >= self.chars.len() {
            return false;
        }
        self.chars.remove(self.cursor);
        true
    }

    /// Курсор влево.
    pub fn left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    /// Курсор вправо.
    pub fn right(&mut self) {
        if self.cursor < self.chars.len() {
            self.cursor += 1;
        }
    }

    /// В начало.
    pub fn home(&mut self) {
        self.cursor = 0;
    }

    /// В конец.
    pub fn end(&mut self) {
        self.cursor = self.chars.len();
    }

    /// Очистить.
    pub fn clear(&mut self) {
        self.chars.clear();
        self.cursor = 0;
    }

    /// Забрать текст и очистить поле.
    pub fn take(&mut self) -> String {
        let text = self.text();
        self.clear();
        text
    }

    /// Заменить текст, курсор в конце.
    pub fn set(&mut self, text: &str) {
        self.chars = text.chars().collect();
        self.cursor = self.chars.len();
    }
}
/// Итог вызова инструмента.
#[derive(Debug, Clone)]
pub struct ToolDone {
    /// Исход: exited, timed_out, cancelled, spawn_error, denied.
    pub outcome: String,
    /// Причина для не-exited.
    pub reason: Option<String>,
    /// Код возврата.
    pub exit_code: Option<i32>,
    /// Длительность.
    pub duration: Duration,
    /// Байт stdout.
    pub stdout_bytes: usize,
    /// Короткий stderr.
    pub stderr_preview: String,
    /// Вывод усечён.
    pub truncated: bool,
}

/// Вызов инструмента в ленте.
#[derive(Debug)]
pub struct ToolView {
    /// Идентификатор вызова.
    pub call_id: String,
    /// Команда.
    pub command: String,
    /// Когда начался.
    pub started: Instant,
    /// Итог, когда завершился.
    pub done: Option<ToolDone>,
    /// Полный stdout (для Ctrl-O).
    pub stdout: String,
    /// Полный stderr (для Ctrl-O).
    pub stderr: String,
    /// Полный вывод раскрыт.
    pub expanded: bool,
}

impl ToolView {
    /// Сколько строк в выводе (для строки «вывод: N строк»).
    pub fn stdout_lines(&self) -> usize {
        self.stdout.lines().count()
    }
}

/// Элемент ветки.
#[derive(Debug)]
pub enum Entry {
    /// Текст модели.
    Assistant {
        /// Текст.
        text: String,
        /// Ход завершён.
        done: bool,
    },
    /// Вызов инструмента.
    Tool(Box<ToolView>),
    /// Ошибка прогона.
    Error(String),
}

/// Одна ветка: запрос и всё, что за ним.
#[derive(Debug)]
pub struct Branch {
    /// Запрос пользователя.
    pub prompt: String,
    /// Элементы.
    pub entries: Vec<Entry>,
    /// Ветка завершена.
    pub done: bool,
    /// Последний ход.
    pub turn: u32,
    /// Сколько ходов занял прогон.
    pub turns: u32,
    /// Версия для кэша отрисовки.
    pub revision: u64,
}

/// Кэш готовых строк ветки.
#[derive(Debug)]
pub struct CachedBranch {
    /// Версия ветки, для которой построены строки.
    pub revision: u64,
    /// Строки ветки без разделителя.
    pub lines: Vec<Line<'static>>,
    /// Идентификатор вызова для каждой строки (для клика).
    pub tools: Vec<Option<String>>,
}

/// Поиск по истории ввода (Ctrl-R).
#[derive(Debug, Default)]
pub struct Search {
    /// Запрос.
    pub query: String,
    /// Индексы истории, новые первыми.
    pub matches: Vec<usize>,
    /// Текущее совпадение.
    pub index: usize,
    /// Что было в поле до поиска.
    pub previous: String,
}

/// Поиск по ленте (Ctrl-F).
#[derive(Debug, Default)]
pub struct Find {
    /// Запрос.
    pub query: String,
    /// Абсолютные номера строк, новые первыми.
    pub matches: Vec<usize>,
    /// Текущее совпадение.
    pub index: usize,
    /// Enter/↑/↓ уже включили режим n/N.
    pub moving: bool,
}

/// Пункт меню команд.
#[derive(Debug, Clone)]
pub struct MenuItem {
    /// Команда без слэша.
    pub command: String,
    /// Описание.
    pub description: String,
}

/// Меню моделей по Alt-P.
#[derive(Debug)]
pub struct ModelMenu {
    /// Идентификаторы моделей.
    pub items: Vec<String>,
    /// Выбранный пункт.
    pub index: usize,
}

impl ModelMenu {
    /// Новое меню.
    pub fn new(items: Vec<String>) -> Self {
        Self { items, index: 0 }
    }
}

/// Меню уровней мышления, открывается после выбора модели.
#[derive(Debug)]
pub struct EffortMenu {
    /// Пункты: подпись и значение (`None` — уровень по умолчанию).
    pub items: Vec<(String, Option<String>)>,
    /// Выбранный пункт.
    pub index: usize,
}

impl EffortMenu {
    /// Меню из готовых подписей и значений.
    pub fn new(items: Vec<(String, Option<String>)>) -> Self {
        Self { items, index: 0 }
    }
}

/// Меню файлов по `@`.
#[derive(Debug)]
pub struct FileMenu {
    /// Пути относительно cwd.
    pub items: Vec<String>,
    /// Выбранный пункт.
    pub index: usize,
}

impl FileMenu {
    /// Новое меню.
    pub fn new(items: Vec<String>) -> Self {
        Self { items, index: 0 }
    }
}

/// Меню команд по слэшу.
#[derive(Debug)]
pub struct Menu {
    /// Все пункты.
    pub items: Vec<MenuItem>,
    /// Выбранный пункт.
    pub index: usize,
    /// Первый видимый пункт.
    pub offset: usize,
}

impl Menu {
    /// Новое меню.
    pub fn new(items: Vec<MenuItem>) -> Self {
        Self {
            items,
            index: 0,
            offset: 0,
        }
    }

    /// Держать выбранный пункт в окне из visible строк.
    pub fn ensure_visible(&mut self, visible: usize) {
        if self.index < self.offset {
            self.offset = self.index;
        }
        if self.index >= self.offset + visible {
            self.offset = self.index + 1 - visible;
        }
    }

    /// Отфильтрованные пункты.
    pub fn filtered(&self, query: &str) -> Vec<&MenuItem> {
        let query = query.trim();
        self.items
            .iter()
            .filter(|item| query.is_empty() || item.command.starts_with(query))
            .collect()
    }
}

/// Обновление из GitHub: что делает `/update`.
#[derive(Debug, Clone, Default)]
pub struct UpdateState {
    /// Скачивание и распаковка идут.
    pub running: bool,
    /// Версия, которую скачали.
    pub version: Option<String>,
    /// Каталог с новыми бинарями.
    pub dir: Option<PathBuf>,
    /// Ошибка обновления.
    pub error: Option<String>,
}

impl UpdateState {
    /// Показывать ли модальное окно с вопросом о перезагрузке.
    pub fn show(&self) -> bool {
        !self.running && (self.version.is_some() || self.error.is_some())
    }
}

/// Состояние интерфейса.
#[derive(Debug)]
pub struct App {
    /// Язык.
    pub lang: Lang,
    /// Модель.
    pub model: String,
    /// Рабочий каталог.
    pub cwd: String,
    /// Оболочка.
    pub shell: String,
    /// Ветки запросов.
    pub branches: Vec<Branch>,
    /// Поле ввода.
    pub input: Input,
    /// Начальная строка окна ленты.
    pub scroll: usize,
    /// Лента прижата к хвосту.
    pub follow: bool,
    /// Максимальная прокрутка при последнем кадре.
    pub max_scroll: usize,
    /// Идёт прогон.
    pub running: bool,
    /// Запрошена отмена.
    pub cancelling: bool,
    /// Использовано токенов контекста.
    pub context_used: Option<u64>,
    /// Окно модели: у каждой модели своё, смена модели его меняет.
    pub context_window: Option<u64>,
    /// Окно задано флагом `--context-window`: смена модели его не трогает.
    pub context_pinned: bool,
    /// Токены входа текущего хода.
    pub turn_input: u64,
    /// Токены выхода текущего хода.
    pub turn_output: u64,
    /// Токены из кэша за ход.
    pub turn_cached: u64,
    /// Цены модели за миллион токенов.
    pub pricing: Option<Pricing>,
    /// Команда !/!!, ожидающая исполнения.
    pub shell_request: Option<(String, bool)>,
    /// Вывод !command для следующего сообщения.
    pub shared_output: Option<String>,
    /// Стоимость текущего хода.
    pub turn_cost: f64,
    /// Стоимость всех ходов.
    pub total_cost: f64,
    /// Политика доверия к инструкциям проекта.
    pub trust: Trust,
    /// Приложенные изображения.
    pub images: Vec<ImageInput>,
    /// Меню команд по слэшу.
    pub menu: Option<Menu>,
    /// Меню файлов по `@`.
    pub file_menu: Option<FileMenu>,
    /// Меню моделей по Alt-P.
    pub model_menu: Option<ModelMenu>,
    /// Меню уровней мышления после выбора модели.
    pub effort_menu: Option<EffortMenu>,
    /// Доступные модели.
    pub models: Vec<String>,
    /// Последний Ctrl-X.
    pub last_ctrl_x: Option<Instant>,
    /// Последний Esc для двойного нажатия.
    pub last_esc: Option<Instant>,
    /// Видимые строки ленты (для кликов по файлам).
    pub last_visible: Vec<String>,
    /// Вызов инструмента для каждой видимой строки (для кликов по командам).
    pub feed_tools: Vec<Option<String>>,
    /// Верх ленты на экране.
    pub feed_y: u16,
    /// Имена MCP-серверов.
    pub mcp: Vec<String>,
    /// Skills, которые видит модель.
    pub skills: Vec<String>,
    /// Пути SKILL.md: их находит поиск по `@`.
    pub skill_paths: Vec<String>,
    /// Версия программы для правого угла статусной строки.
    pub version: String,
    /// Скорость генерации в токенах в секунду за текущий прогон.
    pub tokens_per_sec: Option<f64>,
    /// Начало прогона — от него считается скорость.
    pub turn_started: Option<Instant>,
    /// Обновление из GitHub: идёт, готово или ошибка.
    pub update: Option<UpdateState>,
    /// Резервные модели на случай недоступности провайдера.
    pub fallback: Vec<String>,
    /// Последняя отправленная задача: её повторяют на резервной модели.
    pub last_prompt: Option<String>,
    /// Захват мыши включён.
    pub mouse: bool,
    /// Каталог текущей сессии.
    pub session_dir: PathBuf,
    /// Новая сессия после /new (иначе сессия из options).
    pub session: Option<Session>,
    /// Уровень reasoning.
    pub effort: Option<String>,
    /// Включено thinking.
    pub thinking: bool,
    /// Vim-режим включён.
    pub vim: bool,
    /// Vim normal mode (иначе insert).
    pub vim_normal: bool,
    /// Последний ответ модели.
    pub last_answer: Option<String>,
    /// Начало сеанса (для анимации модели).
    pub started: Instant,
    /// Последний Ctrl-C.
    pub last_ctrl_c: Option<Instant>,
    /// Сколько строк было вставлено (сворачиваем только вставку).
    pub pasted_lines: Option<usize>,
    /// История отправленного.
    pub history: Vec<String>,
    /// Позиция в истории.
    pub history_at: Option<usize>,
    /// Ходов в последнем прогоне.
    pub last_turns: u32,
    /// Служебная подсказка.
    pub note: Option<String>,
    /// Сообщения, отправленные во время хода.
    pub queued: VecDeque<String>,
    /// Очередь сообщений, доставляемых в живой прогон.
    pub steering: fh_core::Steering,
    /// Открыта справка по клавишам.
    pub show_help: bool,
    /// Поиск по истории.
    pub search: Option<Search>,
    /// Поиск по ленте.
    pub find: Option<Find>,
    /// Начала веток в строках ленты (обновляет рендер).
    pub branch_offsets: Vec<usize>,
    /// Кэш строк завершённых веток.
    pub feed_cache: Vec<CachedBranch>,
    /// Ширина, для которой собран кэш.
    pub cache_width: usize,
}
impl App {
    /// Новое состояние.
    pub fn new(lang: Lang, model: impl Into<String>, cwd: impl Into<String>) -> Self {
        Self {
            lang,
            model: model.into(),
            cwd: cwd.into(),
            shell: "pwsh".to_string(),
            branches: Vec::new(),
            steering: fh_core::Steering::new(),
            input: Input::default(),
            scroll: 0,
            follow: true,
            max_scroll: 0,
            running: false,
            cancelling: false,
            context_used: None,
            context_window: None,
            context_pinned: false,
            turn_input: 0,
            turn_output: 0,
            turn_cached: 0,
            pricing: None,
            shell_request: None,
            shared_output: None,
            turn_cost: 0.0,
            total_cost: 0.0,
            trust: Trust::Always,
            images: Vec::new(),
            menu: None,
            file_menu: None,
            model_menu: None,
            effort_menu: None,
            models: Vec::new(),
            last_ctrl_x: None,
            last_esc: None,
            last_visible: Vec::new(),
            feed_tools: Vec::new(),
            feed_y: 0,
            mcp: Vec::new(),
            skills: Vec::new(),
            skill_paths: Vec::new(),
            version: fh_core::VERSION.to_string(),
            tokens_per_sec: None,
            turn_started: None,
            update: None,
            fallback: Vec::new(),
            last_prompt: None,
            mouse: true,
            session_dir: PathBuf::new(),
            session: None,
            effort: None,
            thinking: false,
            vim: false,
            vim_normal: true,
            last_answer: None,
            started: Instant::now(),
            last_ctrl_c: None,
            pasted_lines: None,
            history: Vec::new(),
            history_at: None,
            last_turns: 0,
            note: None,
            queued: VecDeque::new(),
            show_help: false,
            search: None,
            find: None,
            branch_offsets: Vec::new(),
            feed_cache: Vec::new(),
            cache_width: 0,
        }
    }

    /// Текущая (незавершённая) ветка.
    pub fn active_branch(&self) -> Option<&Branch> {
        self.branches.iter().rev().find(|branch| !branch.done)
    }

    fn active_branch_mut(&mut self) -> Option<&mut Branch> {
        self.branches.iter_mut().rev().find(|branch| !branch.done)
    }

    /// Начать ветку.
    pub fn begin(&mut self, prompt: &str) {
        self.turn_input = 0;
        self.turn_output = 0;
        self.turn_cached = 0;
        self.turn_cost = 0.0;
        self.turn_started = Some(Instant::now());
        self.tokens_per_sec = None;
        self.images.clear();
        self.menu = None;
        self.pasted_lines = None;
        for branch in &mut self.branches {
            branch.done = true;
            branch.revision = branch.revision.wrapping_add(1);
        }
        self.branches.push(Branch {
            prompt: prompt.to_string(),
            entries: Vec::new(),
            done: false,
            turn: 0,
            turns: 0,
            revision: 0,
        });
        self.running = true;
        self.cancelling = false;
        self.scroll = 0;
        self.follow = true;
        self.last_turns = 0;
        self.note = None;
    }

    /// Событие прогона.
    pub fn on_event(&mut self, event: &Event) {
        match event {
            Event::TurnStarted { turn_id } => {
                if let Some(branch) = self.active_branch_mut() {
                    branch.turn = *turn_id;
                }
            }
            Event::Text { delta, .. } => {
                if delta.is_empty() {
                    return;
                }
                if let Some(branch) = self.active_branch_mut() {
                    match branch.entries.last_mut() {
                        Some(Entry::Assistant { text, done }) if !*done => text.push_str(delta),
                        _ => branch.entries.push(Entry::Assistant {
                            text: delta.clone(),
                            done: false,
                        }),
                    }
                    branch.revision = branch.revision.wrapping_add(1);
                }
            }
            Event::ToolStarted {
                call_id, command, ..
            } => {
                if let Some(branch) = self.active_branch_mut() {
                    mark_assistant_done(branch);
                    branch.entries.push(Entry::Tool(Box::new(ToolView {
                        call_id: call_id.clone(),
                        command: command.clone(),
                        started: Instant::now(),
                        done: None,
                        stdout: String::new(),
                        stderr: String::new(),
                        expanded: false,
                    })));
                    branch.revision = branch.revision.wrapping_add(1);
                }
            }
            Event::ToolFinished {
                call_id,
                outcome,
                reason,
                exit_code,
                duration_ms,
                stdout_bytes,
                stderr_preview,
                truncated,
                ..
            } => {
                let done = ToolDone {
                    outcome: outcome.clone(),
                    reason: reason.clone(),
                    exit_code: *exit_code,
                    duration: Duration::from_millis(*duration_ms),
                    stdout_bytes: *stdout_bytes,
                    stderr_preview: stderr_preview.clone(),
                    truncated: *truncated,
                };
                self.finish_tool(call_id, done);
            }
            Event::TurnFinished { .. } => {
                if let Some(branch) = self.active_branch_mut() {
                    mark_assistant_done(branch);
                    branch.revision = branch.revision.wrapping_add(1);
                }
            }
            Event::Result { text, turns } => {
                self.last_turns = *turns;
                if !text.is_empty() {
                    self.last_answer = Some(text.clone());
                }
                if let Some(branch) = self.active_branch_mut() {
                    if !text.is_empty() {
                        match branch.entries.last_mut() {
                            Some(Entry::Assistant { text: last, done }) => {
                                if last.is_empty() {
                                    *last = text.clone();
                                }
                                *done = true;
                            }
                            _ => branch.entries.push(Entry::Assistant {
                                text: text.clone(),
                                done: true,
                            }),
                        }
                    }
                    mark_assistant_done(branch);
                    branch.done = true;
                    branch.turns = *turns;
                    branch.revision = branch.revision.wrapping_add(1);
                }
                self.running = false;
            }
            Event::Error { message } => {
                if let Some(branch) = self.active_branch_mut() {
                    branch.entries.push(Entry::Error(message.clone()));
                    branch.revision = branch.revision.wrapping_add(1);
                }
                self.running = false;
            }
            Event::CompactionStarted { .. } => {
                self.note = Some(tr(self.lang, "compact.start").to_string());
            }
            Event::Compaction {
                tokens_before,
                estimated_tokens_after,
                ..
            } => {
                self.note = Some(
                    tr(self.lang, "compact.done")
                        .replace("{from}", &group_digits(*tokens_before))
                        .replace("{to}", &group_digits(*estimated_tokens_after)),
                );
            }
            Event::CompactionFailed { error } => {
                self.note = Some(tr(self.lang, "compact.failed").replace("{error}", error));
            }
            Event::Stopped { status, summary } => {
                if let Some(branch) = self.active_branch_mut() {
                    mark_assistant_done(branch);
                    branch.done = true;
                    branch.revision = branch.revision.wrapping_add(1);
                }
                self.note = Some(format!("{status}: {summary}"));
                self.running = false;
            }
        }
    }

    /// Полный вывод вызова (для Ctrl-O).
    pub fn on_output(&mut self, call_id: &str, stdout: &str, stderr: &str) {
        for branch in self.branches.iter_mut().rev() {
            let mut found = false;
            for entry in branch.entries.iter_mut().rev() {
                if let Entry::Tool(tool) = entry {
                    if tool.call_id == call_id {
                        tool.stdout = stdout.to_string();
                        tool.stderr = stderr.to_string();
                        found = true;
                        break;
                    }
                }
            }
            if found {
                branch.revision = branch.revision.wrapping_add(1);
                return;
            }
        }
    }

    /// Завершение прогона (успех или ошибка).
    pub fn finish(&mut self, result: Result<String, String>) {
        if let Err(message) = &result {
            let has_error = self
                .active_branch()
                .map(|branch| matches!(branch.entries.last(), Some(Entry::Error(_))))
                .unwrap_or(false);
            if !has_error {
                if let Some(branch) = self.active_branch_mut() {
                    branch.entries.push(Entry::Error(message.clone()));
                }
            }
        }
        if let Some(branch) = self.active_branch_mut() {
            mark_assistant_done(branch);
            branch.done = true;
            branch.revision = branch.revision.wrapping_add(1);
        }
        self.running = false;
        self.cancelling = false;
    }

    fn finish_tool(&mut self, call_id: &str, done: ToolDone) {
        for branch in self.branches.iter_mut().rev() {
            let mut found = false;
            for entry in branch.entries.iter_mut().rev() {
                if let Entry::Tool(tool) = entry {
                    if tool.call_id == call_id {
                        tool.done = Some(done.clone());
                        found = true;
                        break;
                    }
                }
            }
            if found {
                branch.revision = branch.revision.wrapping_add(1);
                return;
            }
        }
    }

    /// Раскрыть или свернуть вызов по идентификатору (клик по строке).
    pub fn toggle_expand_call(&mut self, call_id: &str) {
        for branch in self.branches.iter_mut().rev() {
            let mut found = false;
            for entry in branch.entries.iter_mut().rev() {
                if let Entry::Tool(tool) = entry {
                    if tool.call_id == call_id {
                        tool.expanded = !tool.expanded;
                        found = true;
                        break;
                    }
                }
            }
            if found {
                branch.revision = branch.revision.wrapping_add(1);
                return;
            }
        }
    }

    /// Раскрыть или свернуть последний вызов (Ctrl-O).
    pub fn toggle_expand(&mut self) {
        for branch in self.branches.iter_mut().rev() {
            let mut found = false;
            for entry in branch.entries.iter_mut().rev() {
                if let Entry::Tool(tool) = entry {
                    tool.expanded = !tool.expanded;
                    found = true;
                    break;
                }
            }
            if found {
                branch.revision = branch.revision.wrapping_add(1);
                return;
            }
        }
    }

    /// Учесть расход токенов запроса: контекст и сумма хода.
    pub fn add_usage(&mut self, input: u64, output: u64, cached: u64) {
        self.context_used = Some(input.saturating_add(output));
        self.turn_input = self.turn_input.saturating_add(input);
        self.turn_output = self.turn_output.saturating_add(output);
        self.turn_cached = self.turn_cached.saturating_add(cached);
        if let Some(pricing) = self.pricing {
            let cost = pricing.cost(input, output, cached);
            self.turn_cost += cost;
            self.total_cost += cost;
        }
        // Скорость: токены ответа, пришедшие за время прогона.
        if let Some(started) = self.turn_started {
            let seconds = started.elapsed().as_secs_f64();
            if seconds >= 0.05 && self.turn_output > 0 {
                self.tokens_per_sec = Some(self.turn_output as f64 / seconds);
            }
        }
    }

    /// Процент контекста, если известны токены и окно.
    pub fn context_percent(&self) -> Option<u8> {
        match (self.context_used, self.context_window) {
            (Some(used), Some(window)) if window > 0 => {
                Some(((used.saturating_mul(100) / window).min(100)) as u8)
            }
            _ => None,
        }
    }

    /// Прокрутка вверх; позиция дальше не сбивается новыми событиями.
    pub fn page_up(&mut self, page: usize) {
        self.follow = false;
        self.scroll = self.scroll.saturating_sub(page.max(1));
    }

    /// Прокрутка вниз.
    pub fn page_down(&mut self, page: usize) {
        self.scroll = self.scroll.saturating_add(page.max(1));
        if self.scroll >= self.max_scroll {
            self.scroll = self.max_scroll;
            self.follow = true;
        }
    }

    /// К хвосту.
    pub fn to_end(&mut self) {
        self.follow = true;
        self.scroll = self.max_scroll;
    }

    /// Предыдущий ввод из истории.
    pub fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let index = match self.history_at {
            Some(0) | None => self.history.len() - 1,
            Some(index) => index - 1,
        };
        self.history_at = Some(index);
        self.input.set(&self.history[index]);
    }

    /// Следующий ввод из истории.
    pub fn history_next(&mut self) {
        let Some(index) = self.history_at else {
            return;
        };
        if index + 1 < self.history.len() {
            self.history_at = Some(index + 1);
            let text = self.history[index + 1].clone();
            self.input.set(&text);
        } else {
            self.history_at = None;
            self.input.clear();
        }
    }

    /// Запомнить отправленное.
    pub fn remember(&mut self, prompt: &str) {
        if !prompt.trim().is_empty() {
            self.history.push(prompt.to_string());
        }
        self.history_at = None;
    }

    /// Поставить сообщение в очередь до конца текущего хода.
    pub fn queue(&mut self, prompt: &str) {
        if !prompt.trim().is_empty() {
            self.queued.push_back(prompt.to_string());
        }
    }

    /// Взять следующее сообщение из очереди.
    pub fn pop_queued(&mut self) -> Option<String> {
        self.queued.pop_front()
    }

    /// Забрать последнее сообщение из очереди.
    pub fn withdraw_queued(&mut self) -> Option<String> {
        self.queued.pop_back()
    }

    /// Переключиться на новую сессию и очистить ленту.
    pub fn reset_session(&mut self, session: Session) {
        self.session_dir = session.dir().to_path_buf();
        self.session = Some(session);
        self.branches.clear();
        self.feed_cache.clear();
        self.clear_queue();
        self.context_used = None;
        self.scroll = 0;
        self.follow = true;
        self.last_answer = None;
        self.shared_output = None;
    }

    /// Сколько сообщений ждёт.
    pub fn queued_len(&self) -> usize {
        self.queued.len()
    }

    /// Очистить очередь.
    pub fn clear_queue(&mut self) {
        self.queued.clear();
    }

    /// Открыть поиск по истории. false — истории нет.
    pub fn search_open(&mut self) -> bool {
        if self.history.is_empty() {
            return false;
        }
        self.search = Some(Search {
            query: String::new(),
            matches: (0..self.history.len()).rev().collect(),
            index: 0,
            previous: self.input.text(),
        });
        true
    }

    /// Добавить символ в запрос поиска.
    pub fn search_push(&mut self, ch: char) {
        if let Some(search) = &mut self.search {
            search.query.push(ch);
        }
        self.search_refresh();
    }

    /// Удалить символ из запроса.
    pub fn search_backspace(&mut self) {
        if let Some(search) = &mut self.search {
            search.query.pop();
        }
        self.search_refresh();
    }

    /// Следующее совпадение.
    pub fn search_next(&mut self) {
        if let Some(search) = &mut self.search {
            if !search.matches.is_empty() {
                search.index = (search.index + 1) % search.matches.len();
            }
        }
    }

    /// Текущее совпадение.
    pub fn search_match(&self) -> Option<&str> {
        let search = self.search.as_ref()?;
        let index = *search.matches.get(search.index)?;
        self.history.get(index).map(String::as_str)
    }

    /// Принять совпадение в поле ввода.
    pub fn search_accept(&mut self) -> bool {
        let Some(search) = self.search.take() else {
            return false;
        };
        let Some(index) = search.matches.get(search.index) else {
            self.input.set(&search.previous);
            return false;
        };
        let text = self.history[*index].clone();
        self.input.set(&text);
        true
    }

    /// Отменить поиск и вернуть прежний ввод.
    pub fn search_cancel(&mut self) {
        if let Some(search) = self.search.take() {
            self.input.set(&search.previous);
        }
    }

    fn search_refresh(&mut self) {
        let Some(query) = self
            .search
            .as_ref()
            .map(|search| search.query.to_lowercase())
        else {
            return;
        };
        let matches: Vec<usize> = (0..self.history.len())
            .rev()
            .filter(|index| self.history[*index].to_lowercase().contains(&query))
            .collect();
        if let Some(search) = &mut self.search {
            search.matches = matches;
            search.index = 0;
        }
    }

    /// Открыть поиск по ленте.
    pub fn find_open(&mut self) {
        self.find = Some(Find::default());
    }

    /// Закрыть поиск.
    pub fn find_close(&mut self) {
        self.find = None;
    }

    /// Добавить символ в запрос поиска по ленте.
    pub fn find_push(&mut self, ch: char) {
        if let Some(find) = &mut self.find {
            find.query.push(ch);
            find.moving = false;
        }
        self.find_refresh();
    }

    /// Перейти в режим n/N после запроса.
    pub fn find_accept(&mut self) {
        if let Some(find) = &mut self.find {
            find.moving = true;
        }
    }

    /// Удалить символ из запроса.
    pub fn find_backspace(&mut self) {
        if let Some(find) = &mut self.find {
            find.query.pop();
        }
        self.find_refresh();
    }

    /// Следующее (1) или предыдущее (-1) совпадение.
    pub fn find_next(&mut self, direction: i32) {
        if let Some(find) = &mut self.find {
            if !find.matches.is_empty() {
                let len = find.matches.len();
                if direction > 0 {
                    find.index = (find.index + 1) % len;
                } else {
                    find.index = (find.index + len - 1) % len;
                }
            }
        }
        self.find_jump();
    }

    /// Текст текущего совпадения.
    pub fn find_match_text(&self) -> Option<String> {
        let find = self.find.as_ref()?;
        let index = *find.matches.get(find.index)?;
        self.feed_plain_lines().get(index).cloned()
    }

    fn find_refresh(&mut self) {
        let Some(query) = self.find.as_ref().map(|find| find.query.to_lowercase()) else {
            return;
        };
        let lines = self.feed_plain_lines();
        let matches: Vec<usize> = if query.is_empty() {
            Vec::new()
        } else {
            (0..lines.len())
                .rev()
                .filter(|index| lines[*index].to_lowercase().contains(&query))
                .collect()
        };
        if let Some(find) = &mut self.find {
            find.matches = matches;
            find.index = 0;
        }
        self.find_jump();
    }

    fn find_jump(&mut self) {
        let Some(index) = self
            .find
            .as_ref()
            .and_then(|find| find.matches.get(find.index).copied())
        else {
            return;
        };
        self.follow = false;
        self.scroll = index;
    }

    fn feed_plain_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (index, cached) in self.feed_cache.iter().enumerate() {
            if index > 0 {
                out.push(String::new());
            }
            for line in &cached.lines {
                out.push(line_text(line));
            }
        }
        out
    }

    /// Перейти к предыдущей или следующей ветке.
    pub fn jump_branch(&mut self, direction: i32) {
        if self.branch_offsets.is_empty() {
            return;
        }
        let current = if self.follow {
            self.max_scroll
        } else {
            self.scroll
        };
        let mut index = self
            .branch_offsets
            .iter()
            .rposition(|offset| *offset <= current)
            .unwrap_or(0);
        let at_start = self.branch_offsets[index] == current;
        if direction < 0 {
            if at_start && index > 0 {
                index -= 1;
            }
        } else if index + 1 < self.branch_offsets.len() {
            index += 1;
        } else {
            self.follow = true;
            self.scroll = self.max_scroll;
            return;
        }
        self.follow = false;
        self.scroll = self.branch_offsets[index];
    }
}

fn line_text(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect::<String>()
}

fn mark_assistant_done(branch: &mut Branch) {
    if let Some(Entry::Assistant { done, .. }) = branch.entries.last_mut() {
        *done = true;
    }
}

/// Строка/строки: 1 строка, 2 строки, 5 строк, 11 строк, 21 строка.
pub fn plural_lines(lang: Lang, n: usize) -> String {
    match lang {
        Lang::Ru => format!(
            "{n} {}",
            plural_ru(
                n as i64,
                tr(lang, "tui.line.one"),
                tr(lang, "tui.line.few"),
                tr(lang, "tui.line.many")
            )
        ),
        Lang::En => {
            if n == 1 {
                format!("{n} {}", tr(lang, "tui.line.one"))
            } else {
                format!("{n} {}", tr(lang, "tui.line.many"))
            }
        }
    }
}

/// «вывод: N строк» / «output: N lines».
pub fn output_text(lang: Lang, n: usize) -> String {
    format!("{}: {}", tr(lang, "tui.output"), plural_lines(lang, n))
}

/// Длительность: 0.2 с / 120 с.
pub fn duration_text(lang: Lang, duration: Duration) -> String {
    let seconds = duration.as_secs_f64();
    let unit = tr(lang, "tui.seconds");
    if seconds >= 10.0 {
        format!("{seconds:.0} {unit}")
    } else {
        format!("{seconds:.1} {unit}")
    }
}

/// Шкала контекста: заполненные и пустые ячейки.
pub fn context_bar(percent: Option<u8>, cells: usize, theme: Theme) -> String {
    let cells = cells.max(1);
    let filled = match percent {
        Some(percent) => ((cells as f64 * f64::from(percent) / 100.0).round() as usize).min(cells),
        None => 0,
    };
    let full = theme.glyph(BAR_FULL, "#");
    let empty = theme.glyph(BAR_EMPTY, "-");
    format!("{}{}", full.repeat(filled), empty.repeat(cells - filled))
}

/// Текст процента: 33% или —.
pub fn percent_text(percent: Option<u8>, theme: Theme) -> String {
    match percent {
        Some(percent) => format!("{percent}%"),
        None => theme.glyph("—", "-").to_string(),
    }
}

/// Группы по три разряда через пробел: 262144 → «262 144».
pub fn group_digits(value: u64) -> String {
    let text = value.to_string();
    let len = text.len();
    let mut out = String::with_capacity(len + len / 3);
    for (index, ch) in text.chars().enumerate() {
        if index > 0 && (len - index).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}

/// Числа контекста для шкалы: «использовано / доступно».
pub fn context_counts(used: Option<u64>, window: Option<u64>) -> Option<String> {
    let window = window?;
    let used = used.unwrap_or(0).min(window);
    Some(format!("{} / {}", group_digits(used), group_digits(window)))
}

/// Наложить подпись по центру шкалы: (слева, подпись, справа).
/// `None`, если подпись шире шкалы.
pub fn overlay_bar(bar: &str, label: &str) -> Option<(String, String, String)> {
    let cells = bar.chars().count();
    let label_cells = label.chars().count();
    if label_cells > cells {
        return None;
    }
    let start = (cells - label_cells) / 2;
    let left: String = bar.chars().take(start).collect();
    let right: String = bar.chars().skip(start + label_cells).collect();
    Some((left, label.to_string(), right))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plurals_follow_russian_rules() {
        assert_eq!(plural_lines(Lang::Ru, 1), "1 строка");
        assert_eq!(plural_lines(Lang::Ru, 2), "2 строки");
        assert_eq!(plural_lines(Lang::Ru, 5), "5 строк");
        assert_eq!(plural_lines(Lang::Ru, 11), "11 строк");
        assert_eq!(plural_lines(Lang::Ru, 21), "21 строка");
        assert_eq!(plural_lines(Lang::En, 1), "1 line");
        assert_eq!(plural_lines(Lang::En, 2), "2 lines");
        assert_eq!(output_text(Lang::Ru, 4), "вывод: 4 строки");
        assert_eq!(output_text(Lang::En, 4), "output: 4 lines");
    }

    #[test]
    fn durations_use_seconds() {
        assert_eq!(duration_text(Lang::Ru, Duration::from_millis(200)), "0.2 с");
        assert_eq!(duration_text(Lang::Ru, Duration::from_secs(120)), "120 с");
        assert_eq!(duration_text(Lang::En, Duration::from_millis(500)), "0.5 s");
    }

    #[test]
    fn context_bars_and_text() {
        let theme = Theme::default();
        assert_eq!(context_bar(Some(0), 6, theme), "░░░░░░");
        assert_eq!(context_bar(Some(33), 6, theme), "██░░░░");
        assert_eq!(context_bar(Some(100), 6, theme), "██████");
        assert_eq!(context_bar(None, 6, theme), "░░░░░░");
        assert_eq!(
            context_bar(
                Some(33),
                6,
                Theme {
                    color: false,
                    ascii: true
                }
            ),
            "##----"
        );
        assert_eq!(percent_text(None, theme), "—");
        assert_eq!(
            percent_text(
                None,
                Theme {
                    color: false,
                    ascii: true
                }
            ),
            "-"
        );
    }

    #[test]
    fn digits_are_grouped_in_threes() {
        assert_eq!(group_digits(0), "0");
        assert_eq!(group_digits(999), "999");
        assert_eq!(group_digits(1000), "1 000");
        assert_eq!(group_digits(12345), "12 345");
        assert_eq!(group_digits(262144), "262 144");
        assert_eq!(group_digits(1000000), "1 000 000");
    }

    #[test]
    fn context_counts_show_used_and_available() {
        assert_eq!(
            context_counts(Some(12_345), Some(262_144)).as_deref(),
            Some("12 345 / 262 144")
        );
        assert_eq!(
            context_counts(None, Some(1000)).as_deref(),
            Some("0 / 1 000")
        );
        assert_eq!(
            context_counts(Some(500), Some(1000)).as_deref(),
            Some("500 / 1 000")
        );
        assert_eq!(context_counts(Some(7), None), None);
    }

    #[test]
    fn overlay_centers_label_inside_bar() {
        let (left, middle, right) = overlay_bar("##########", "ab").expect("в шкале есть место");
        assert_eq!(left, "####");
        assert_eq!(middle, "ab");
        assert_eq!(right, "####");
        assert!(overlay_bar("##", "abc").is_none());
        let (left, middle, right) = overlay_bar("####", "ab").expect("ровное деление");
        assert_eq!(
            (left.as_str(), middle.as_str(), right.as_str()),
            ("#", "ab", "#")
        );
    }

    #[test]
    fn context_percent_clamps_to_100() {
        let mut app = App::new(Lang::Ru, "m", "c");
        assert_eq!(app.context_percent(), None);
        app.context_used = Some(33);
        app.context_window = Some(100);
        assert_eq!(app.context_percent(), Some(33));
        app.context_used = Some(200);
        assert_eq!(app.context_percent(), Some(100));
    }

    #[test]
    fn input_edits_unicode_by_chars() {
        let mut input = Input::default();
        input.insert_str("привет");
        input.left();
        input.push('!');
        assert_eq!(input.text(), "приве!т");
        assert!(input.backspace());
        assert_eq!(input.text(), "привет");
        input.home();
        assert!(input.delete());
        assert_eq!(input.text(), "ривет");
    }

    #[test]
    fn history_walks_back_and_forward() {
        let mut app = App::new(Lang::Ru, "m", "c");
        app.remember("первый");
        app.remember("второй");
        app.history_prev();
        assert_eq!(app.input.text(), "второй");
        app.history_prev();
        assert_eq!(app.input.text(), "первый");
        app.history_next();
        assert_eq!(app.input.text(), "второй");
        app.history_next();
        assert!(app.input.is_empty());
    }

    #[test]
    fn events_build_one_branch_per_request() {
        let mut app = App::new(Lang::Ru, "m", "c");
        app.begin("запрос");
        app.on_event(&Event::TurnStarted { turn_id: 1 });
        app.on_event(&Event::Text {
            turn_id: 1,
            delta: "шаг".to_string(),
        });
        app.on_event(&Event::ToolStarted {
            turn_id: 1,
            call_id: "c1".to_string(),
            name: "shell".to_string(),
            command: "dir".to_string(),
        });
        app.on_event(&Event::TurnFinished { turn_id: 1 });
        app.on_event(&Event::Result {
            text: "готово".to_string(),
            turns: 2,
        });
        app.finish(Ok("готово".to_string()));
        assert_eq!(app.branches.len(), 1);
        assert!(app.branches[0].done);
        assert_eq!(app.branches[0].turns, 2);
        app.begin("второй");
        assert_eq!(app.branches.len(), 2);
        assert!(app.branches[0].done);
    }

    #[test]
    fn history_search_walks_matches() {
        let mut app = App::new(Lang::Ru, "m", "c");
        app.remember("первый");
        app.remember("второй");
        app.remember("третий");
        assert!(app.search_open());
        app.search_push('в');
        assert_eq!(app.search_match(), Some("второй"));
        app.search_next();
        assert_eq!(app.search_match(), Some("первый"));
        assert!(app.search_accept());
        assert_eq!(app.input.text(), "первый");
        assert!(app.search.is_none());
    }

    #[test]
    fn search_cancel_restores_input() {
        let mut app = App::new(Lang::Ru, "m", "c");
        app.remember("старое");
        app.input.insert_str("черновик");
        assert!(app.search_open());
        app.search_push('с');
        app.search_cancel();
        assert_eq!(app.input.text(), "черновик");
        assert!(app.search.is_none());
    }

    #[test]
    fn search_without_history_does_not_open() {
        let mut app = App::new(Lang::Ru, "m", "c");
        assert!(!app.search_open());
        assert!(app.search.is_none());
    }

    #[test]
    fn branch_jumps_follow_offsets() {
        let mut app = App::new(Lang::Ru, "m", "c");
        app.branch_offsets = vec![0, 5, 10];
        app.max_scroll = 20;
        app.scroll = 10;
        app.follow = false;
        app.jump_branch(-1);
        assert_eq!(app.scroll, 5);
        app.jump_branch(1);
        assert_eq!(app.scroll, 10);
        app.jump_branch(1);
        assert!(app.follow);
        assert_eq!(app.scroll, 20);
    }

    #[test]
    fn find_matches_cached_lines_and_jumps() {
        let mut app = App::new(Lang::Ru, "m", "c");
        app.feed_cache.push(CachedBranch {
            revision: 0,
            lines: vec![Line::from("первый shell"), Line::from("второй")],
            tools: Vec::new(),
        });
        app.feed_cache.push(CachedBranch {
            revision: 1,
            lines: vec![Line::from("третий shell")],
            tools: Vec::new(),
        });
        app.find_open();
        app.find_push('s');
        app.find_push('h');
        let matches = app.find.as_ref().expect("поиск").matches.clone();
        assert_eq!(matches, vec![3, 0]);
        assert_eq!(app.scroll, 3);
        app.find_next(1);
        assert_eq!(app.scroll, 0);
        assert!(app.find_match_text().expect("совпадение").contains("shell"));
        app.find_close();
        assert!(app.find.is_none());
    }

    #[test]
    fn usage_updates_context_and_turn() {
        let mut app = App::new(Lang::Ru, "m", "c");
        app.context_window = Some(200);
        app.pricing = Some(Pricing {
            input: 1.0,
            output: 2.0,
            cache_read: 0.5,
        });
        app.add_usage(100, 50, 20);
        assert_eq!(app.context_used, Some(150));
        assert!((app.turn_cost - 0.00019).abs() < 1e-9);
        assert_eq!(app.context_percent(), Some(75));
        assert_eq!(app.turn_input, 100);
        assert_eq!(app.turn_output, 50);
        app.begin("next");
        assert_eq!(app.turn_input, 0);
        assert_eq!(app.turn_output, 0);
    }

    #[test]
    fn page_scroll_clamps_and_follows() {
        let mut app = App::new(Lang::Ru, "m", "c");
        app.max_scroll = 100;
        app.scroll = 50;
        app.follow = false;
        app.page_up(10);
        assert_eq!(app.scroll, 40);
        app.page_down(10);
        assert_eq!(app.scroll, 50);
        app.page_down(100);
        assert_eq!(app.scroll, 100);
        assert!(app.follow);
    }
}
