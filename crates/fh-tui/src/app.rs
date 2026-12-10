//! Цикл TUI: терминал, ввод, события прогона, отмена.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event as TermEvent, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton,
    MouseEvent, MouseEventKind,
};
use crossterm::execute;
use fh_core::{AgentConfig, Event, ImageInput, SeqEvent, ShellExecutor, UsageSink};
use fh_i18n::{tr, Lang};
use fh_providers::ChatClient;
use fh_shell::ShellConfig;
use fh_store::Session;
use futures_util::StreamExt;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::model::{
    group_digits, App, EffortMenu, FileMenu, Menu, MenuItem, ModelMenu, Theme, UpdateState,
};
use crate::render::render;

/// Настройки запуска TUI.
pub struct TuiOptions {
    /// Язык.
    pub lang: Lang,
    /// Модель.
    pub model: String,
    /// Корень API.
    pub api_base: String,
    /// Тип API из models.json.
    pub api: String,
    /// Ключ.
    pub api_key: Option<String>,
    /// Рабочий каталог.
    pub cwd: PathBuf,
    /// Максимум ходов.
    pub max_turns: u32,
    /// Окно контекста модели в токенах (для шкалы).
    pub context_window: Option<u64>,
    /// Окно задано флагом `--context-window`, а не каталогом моделей.
    pub context_pinned: bool,
    /// Цены модели за миллион токенов.
    pub pricing: Option<fh_store::Pricing>,
    /// Цвет.
    pub color: bool,
    /// ASCII-символы.
    pub ascii: bool,
    /// Открытая сессия.
    pub session: Session,
}

enum UiEvent {
    Agent(Event),
    Output {
        call_id: String,
        stdout: String,
        stderr: String,
    },
    Usage {
        input_tokens: u64,
        output_tokens: u64,
        cached_tokens: u64,
    },
    ShellDone {
        output: String,
        share: bool,
    },
    Done(Result<String, String>),
    UpdateDone(Result<(String, PathBuf), String>),
}

/// Запустить TUI до выхода.
pub async fn run(options: TuiOptions) -> Result<(), String> {
    let config = fh_store::Config::load();
    let mut theme = Theme {
        color: if options.color {
            config.color.unwrap_or(true)
        } else {
            false
        },
        ascii: options.ascii,
    };
    let mut terminal = ratatui::init();
    let _ = execute!(std::io::stdout(), EnableBracketedPaste, EnableMouseCapture);

    let cwd = if options.session.info().cwd.trim().is_empty() {
        options.cwd.clone()
    } else {
        PathBuf::from(&options.session.info().cwd)
    };
    if config.elevate && !is_admin() {
        return elevate(options.lang);
    }
    let mut app = App::new(
        options.lang,
        options.model.clone(),
        cwd.display().to_string(),
    );
    app.context_window = options.context_window.filter(|window| *window > 0);
    app.context_pinned = options.context_pinned;
    app.session_dir = options.session.dir().to_path_buf();
    app.trust = config.trust;
    apply_config(&mut app, &config);
    if !app.mouse {
        let _ = execute!(std::io::stdout(), DisableMouseCapture);
    }
    let workspace = fh_store::Workspace::discover(&cwd);
    app.mcp = workspace
        .mcp
        .iter()
        .map(|server| server.name.clone())
        .collect();
    app.models = workspace
        .enabled()
        .into_iter()
        .map(|(_, _, model)| model.id.clone())
        .collect();
    app.fallback = workspace
        .fallbacks()
        .into_iter()
        .map(|resolved| resolved.model)
        .collect();
    let skills = fh_core::skill_list(
        &cwd,
        &fh_store::home(),
        app.trust == fh_store::Trust::Always,
    );
    app.skills = skills.iter().map(|(name, _, _)| name.clone()).collect();
    app.skill_paths = skills
        .iter()
        .map(|(_, _, path)| path.display().to_string())
        .collect();
    let (tx, mut rx) = mpsc::unbounded_channel::<UiEvent>();
    let mut events = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut cancel: Option<CancellationToken> = None;
    // Сообщения, дописанные во время прогона: уходят в живой ход.
    let mut quit = false;

    while !quit {
        terminal
            .draw(|frame| render(frame, &mut app, theme))
            .map_err(|err| err.to_string())?;

        tokio::select! {
            event = events.next() => {
                match event {
                    Some(Ok(TermEvent::Key(key))) if key.kind != KeyEventKind::Release => {
                        match handle_key(&mut app, key) {
                            Action::Quit => quit = true,
                            Action::Update => start_update(&mut app, &tx),
                            Action::Restart => restart_harness(&app),
                            Action::Submit => {
                                let prompt = app.input.text();
                                if !prompt.trim().is_empty() {
                                    app.input.clear();
                                    let taken: Vec<String> =
                                        menu_items(app.lang).iter().map(|item| item.command.clone()).collect();
                                    let taken: Vec<&str> = taken.iter().map(String::as_str).collect();
                                    let expanded = fh_core::expand_command(
                                        Path::new(&app.cwd),
                                        &fh_store::home(),
                                        app.trust == fh_store::Trust::Always,
                                        &taken,
                                        &prompt,
                                    );
                                    let prompt = expanded.unwrap_or(prompt);
                                    cancel = start_turn(&mut app, &options, &tx, &prompt);
                                }
                            }
                            Action::Queue => {
                                let prompt = app.input.text();
                                if !prompt.trim().is_empty() {
                                    app.input.clear();
                                    if app.running {
                                        // Живой прогон: текст уходит в ближайший запрос.
                                        app.steering.push(prompt.clone());
                                    } else {
                                        app.queue(&prompt);
                                    }
                                    app.note = Some(format!(
                                        "{}: {}",
                                        tr(app.lang, "tui.queued"),
                                        app.queued_len()
                                    ));
                                }
                            }
                            Action::Cancel => {
                                if let Some(token) = &cancel {
                                    token.cancel();
                                    app.cancelling = true;
                                }
                            }
                            Action::Redraw => {
                                let _ = terminal.clear();
                            }
                            Action::Editor => {
                                ratatui::restore();
                                if let Err(err) = edit_message(&mut app) {
                                    app.note = Some(err);
                                }
                                terminal = ratatui::init();
                                let _ = terminal.clear();
                            }
                            Action::Prompt(prompt) => {
                                if app.running {
                                    app.queue(prompt);
                                } else {
                                    app.input.clear();
                                    cancel = start_turn(&mut app, &options, &tx, prompt);
                                }
                            }
                            Action::Shell => {
                                if let Some((command, share)) = app.shell_request.take() {
                                    let cwd = if options.session.info().cwd.trim().is_empty() {
                                        options.cwd.clone()
                                    } else {
                                        PathBuf::from(&options.session.info().cwd)
                                    };
                                    let tx = tx.clone();
                                    tokio::spawn(async move {
                                        let cfg = ShellConfig {
                                            cwd,
                                            timeout: Duration::from_secs(120),
                                            ..ShellConfig::default()
                                        };
                                        let result = fh_shell::run(
                                            &command,
                                            &cfg,
                                            CancellationToken::new(),
                                        )
                                        .await;
                                        let mut output = result.stdout;
                                        if !result.stderr.is_empty() {
                                            if !output.is_empty() {
                                                output.push('\n');
                                            }
                                            output.push_str(&result.stderr);
                                        }
                                        if let Some(reason) = result.outcome.reason() {
                                            output.push_str(&format!("\n[{reason}]"));
                                        }
                                        if output.trim().is_empty() {
                                            output = "(нет вывода)".to_string();
                                        }
                                        let _ = tx.send(UiEvent::ShellDone { output, share });
                                    });
                                }
                            }
                            Action::Context => {
                                ratatui::restore();
                                if let Err(err) = edit_context(&mut app) {
                                    app.note = Some(err);
                                }
                                terminal = ratatui::init();
                                let _ = terminal.clear();
                            }
                            Action::Theme => {
                                theme.color = !theme.color;
                                app.note = Some(if theme.color {
                                    "Тема: цветная".to_string()
                                } else {
                                    "Тема: без цвета".to_string()
                                });
                                save_color(theme.color);
                            }
                            Action::Mouse => {
                                app.mouse = !app.mouse;
                                if app.mouse {
                                    let _ = execute!(std::io::stdout(), EnableMouseCapture);
                                } else {
                                    let _ = execute!(std::io::stdout(), DisableMouseCapture);
                                }
                                app.note = Some(if app.mouse {
                                    "Мышь: захват включён".to_string()
                                } else {
                                    "Мышь: захват выключен".to_string()
                                });
                                save_state(&app);
                            }
                            Action::Trust => {
                                let mut config = fh_store::Config::load();
                                config.trust = app.trust;
                                if let Err(err) = config.save() {
                                    app.note = Some(err.to_string());
                                }
                            }
                            Action::Elevate => match elevate(app.lang) {
                                Ok(()) => quit = true,
                                Err(err) => app.note = Some(err),
                            },
                            Action::None => {}
                        }
                    }
                    Some(Ok(TermEvent::Paste(text))) => {
                        if !drop_files(&mut app, &text) {
                            let lines = text.split('\n').count();
                            app.input.insert_str(&text);
                            app.pasted_lines = (lines > 2).then_some(lines);
                        }
                    }
                    Some(Ok(TermEvent::Mouse(mouse))) => handle_mouse(&mut app, mouse),
                    Some(Ok(_)) => {}
                    Some(Err(err)) => {
                        app.note = Some(err.to_string());
                    }
                    None => quit = true,
                }
            }
            Some(event) = rx.recv() => {
                let mut batch = vec![event];
                while let Ok(event) = rx.try_recv() {
                    batch.push(event);
                }
                for event in batch {
                    match event {
                        UiEvent::Done(result) => {
                            let turns = app.last_turns;
                            let ok = result.is_ok();
                            let session = app.session.as_ref().unwrap_or(&options.session);
                            if ok && turns > 0 {
                                let _ = session.record_turn(turns);
                            }
                            if ok && (app.turn_input > 0 || app.turn_output > 0) {
                                let _ = session.record_usage(
                                    app.turn_input,
                                    app.turn_output,
                                    app.turn_cached,
                                );
                            }
                            let failure = result.as_ref().err().map(|error| error.to_string());
                            app.finish(result);
                            // Провайдер недоступен — пробуем резервную модель из default-model.json.
                            if let Some(error) = failure {
                                if let Some(fallback) =
                                    fallback_choice(&error, &app.model, &app.fallback)
                                {
                                    if let Some(prompt) = app.last_prompt.clone() {
                                        retune_model(&mut app, &fallback);
                                        app.fallback.retain(|known| known != &fallback);
                                        app.note = Some(format!(
                                            "Провайдер недоступен, переключаюсь на {fallback}"
                                        ));
                                        cancel = start_turn(&mut app, &options, &tx, &prompt);
                                        continue;
                                    }
                                }
                                app.clear_queue();
                                cancel = None;
                            } else if ok {
                                if let Some(prompt) = app.pop_queued() {
                                    cancel = start_turn(&mut app, &options, &tx, &prompt);
                                } else {
                                    cancel = None;
                                }
                            } else {
                                app.clear_queue();
                                cancel = None;
                            }
                        }
                        other => apply(&mut app, other, &options),
                    }
                }
            }
            _ = tick.tick(), if app.running => {}
        }
    }

    ratatui::restore();
    let _ = execute!(
        std::io::stdout(),
        DisableBracketedPaste,
        DisableMouseCapture
    );
    Ok(())
}

fn apply(app: &mut App, event: UiEvent, options: &TuiOptions) {
    match event {
        UiEvent::Agent(event) => app.on_event(&event),
        UiEvent::Output {
            call_id,
            stdout,
            stderr,
        } => app.on_output(&call_id, &stdout, &stderr),
        UiEvent::Usage {
            input_tokens,
            output_tokens,
            cached_tokens,
        } => app.add_usage(input_tokens, output_tokens, cached_tokens),
        UiEvent::UpdateDone(result) => {
            app.update = Some(match result {
                Ok((version, dir)) => UpdateState {
                    running: false,
                    version: Some(version),
                    dir: Some(dir),
                    error: None,
                },
                Err(error) => UpdateState {
                    running: false,
                    version: None,
                    dir: None,
                    error: Some(error),
                },
            });
        }
        UiEvent::ShellDone { output, share } => {
            if share {
                app.shared_output = Some(output.clone());
            }
            app.note = Some(output);
        }
        UiEvent::Done(result) => {
            let session = app.session.as_ref().unwrap_or(&options.session);
            let turns = app.last_turns;
            if result.is_ok() && turns > 0 {
                let _ = session.record_turn(turns);
            }
            app.finish(result);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    None,
    Quit,
    Update,
    Restart,
    Submit,
    Queue,
    Cancel,
    Redraw,
    Editor,
    Trust,
    Elevate,
    Prompt(&'static str),
    Shell,
    Context,
    Theme,
    Mouse,
}

fn handle_key(app: &mut App, key: KeyEvent) -> Action {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    // Вопрос «перезагрузить?» перекрывает всё остальное.
    if app.update.as_ref().is_some_and(UpdateState::show) {
        if key.code == KeyCode::Char('c') && ctrl {
            return Action::Quit;
        }
        return match key.code {
            KeyCode::Enter => Action::Restart,
            KeyCode::Esc => {
                app.update = None;
                Action::None
            }
            _ => Action::None,
        };
    }
    if app.show_help {
        app.show_help = false;
        if key.code == KeyCode::Char('c') && ctrl {
            return Action::Quit;
        }
        return Action::None;
    }
    if app.search.is_some() {
        match key.code {
            KeyCode::Enter => {
                app.search_accept();
                return Action::None;
            }
            KeyCode::Esc => {
                app.search_cancel();
                return Action::None;
            }
            KeyCode::Char('r') if ctrl => {
                app.search_next();
                return Action::None;
            }
            KeyCode::Char('') => {
                app.search_next();
                return Action::None;
            }
            KeyCode::Backspace => {
                app.search_backspace();
                return Action::None;
            }
            KeyCode::Char(ch) if !ctrl && !alt => {
                app.search_push(ch);
                return Action::None;
            }
            _ => return Action::None,
        }
    }
    if app.menu.is_some() {
        match key.code {
            KeyCode::Esc => {
                app.menu = None;
                app.input.clear();
                return Action::None;
            }
            KeyCode::Up => {
                if let Some(menu) = &mut app.menu {
                    let count = menu
                        .filtered(app.input.text().trim_start_matches('/'))
                        .len();
                    if count > 0 {
                        menu.index = menu.index.saturating_sub(1);
                        menu.ensure_visible(14);
                    }
                }
                return Action::None;
            }
            KeyCode::PageUp => {
                if let Some(menu) = &mut app.menu {
                    menu.index = menu.index.saturating_sub(10);
                    menu.ensure_visible(14);
                }
                return Action::None;
            }
            KeyCode::PageDown => {
                if let Some(menu) = &mut app.menu {
                    let count = menu
                        .filtered(app.input.text().trim_start_matches('/'))
                        .len();
                    menu.index = (menu.index + 10).min(count.saturating_sub(1));
                    menu.ensure_visible(14);
                }
                return Action::None;
            }
            KeyCode::Down => {
                if let Some(menu) = &mut app.menu {
                    let count = menu
                        .filtered(app.input.text().trim_start_matches('/'))
                        .len();
                    if count > 0 {
                        menu.index = (menu.index + 1).min(count - 1);
                        menu.ensure_visible(14);
                    }
                }
                return Action::None;
            }
            KeyCode::Enter => {
                let query = app.input.text().trim_start_matches('/').to_string();
                let command = app
                    .menu
                    .as_ref()
                    .and_then(|menu| menu.filtered(&query).get(menu.index).cloned())
                    .map(|item| item.command.clone());
                let Some(command) = command else {
                    app.menu = None;
                    return Action::None;
                };
                app.menu = None;
                let no_args = [
                    "help", "quit", "exit", "status", "usage", "mcp", "skills", "copy", "diff",
                    "init", "review", "context", "theme", "mouse", "export", "new", "undo", "fork",
                    "vim", "model", "effort",
                ];
                if no_args.contains(&command.as_str()) {
                    app.input.set(&format!("/{command}"));
                    return slash_command(app);
                }
                app.input.set(&format!("/{command} "));
                return Action::None;
            }
            KeyCode::Backspace => {
                app.input.backspace();
                if !app.input.text().starts_with('/') || app.input.text().is_empty() {
                    app.menu = None;
                } else if let Some(menu) = &mut app.menu {
                    let count = menu
                        .filtered(app.input.text().trim_start_matches('/'))
                        .len();
                    menu.index = menu.index.min(count.saturating_sub(1));
                    menu.offset = menu.offset.min(menu.index);
                    menu.ensure_visible(14);
                }
                return Action::None;
            }
            KeyCode::Char(' ') => {
                app.input.push(' ');
                app.menu = None;
                return Action::None;
            }
            KeyCode::Char(ch) if !ctrl && !alt => {
                app.input.push(ch);
                if let Some(menu) = &mut app.menu {
                    let count = menu
                        .filtered(app.input.text().trim_start_matches('/'))
                        .len();
                    menu.index = menu.index.min(count.saturating_sub(1));
                    menu.offset = 0;
                    menu.ensure_visible(14);
                }
                return Action::None;
            }
            _ => return Action::None,
        }
    }
    if app.model_menu.is_some() {
        match key.code {
            KeyCode::Esc => {
                app.model_menu = None;
                return Action::None;
            }
            KeyCode::Up => {
                if let Some(menu) = &mut app.model_menu {
                    menu.index = menu.index.saturating_sub(1);
                }
                return Action::None;
            }
            KeyCode::Down => {
                if let Some(menu) = &mut app.model_menu {
                    menu.index = (menu.index + 1).min(menu.items.len().saturating_sub(1));
                }
                return Action::None;
            }
            KeyCode::Enter => {
                if let Some(menu) = app.model_menu.take() {
                    if let Some(model) = menu.items.get(menu.index) {
                        set_model(app, model);
                    }
                }
                return Action::None;
            }
            _ => return Action::None,
        }
    }
    if app.effort_menu.is_some() {
        match key.code {
            KeyCode::Esc => {
                app.effort_menu = None;
                return Action::None;
            }
            KeyCode::Up => {
                if let Some(menu) = &mut app.effort_menu {
                    menu.index = menu.index.saturating_sub(1);
                }
                return Action::None;
            }
            KeyCode::Down => {
                if let Some(menu) = &mut app.effort_menu {
                    menu.index = (menu.index + 1).min(menu.items.len().saturating_sub(1));
                }
                return Action::None;
            }
            KeyCode::Enter => {
                if let Some(menu) = app.effort_menu.take() {
                    if let Some((label, value)) = menu.items.get(menu.index) {
                        app.effort = value.clone();
                        app.note = Some(format!("{}: {label}", tr(app.lang, "tui.effort.set")));
                        save_state(app);
                    }
                }
                return Action::None;
            }
            _ => return Action::None,
        }
    }
    if app.file_menu.is_some() {
        match key.code {
            KeyCode::Esc => {
                app.file_menu = None;
                return Action::None;
            }
            KeyCode::Up => {
                if let Some(menu) = &mut app.file_menu {
                    menu.index = menu.index.saturating_sub(1);
                }
                return Action::None;
            }
            KeyCode::Down => {
                let count = file_matches(app).len();
                if let Some(menu) = &mut app.file_menu {
                    menu.index = (menu.index + 1).min(count.saturating_sub(1));
                }
                return Action::None;
            }
            KeyCode::Enter | KeyCode::Tab => {
                let matches = file_matches(app);
                let path = matches
                    .get(app.file_menu.as_ref().map(|menu| menu.index).unwrap_or(0))
                    .cloned();
                if let Some(path) = path {
                    insert_file(app, &path);
                }
                return Action::None;
            }
            KeyCode::Char(ch) if !ctrl && !alt => {
                app.input.push(ch);
                if !app.input.text().contains('@') {
                    app.file_menu = None;
                } else {
                    let count = file_matches(app).len();
                    if let Some(menu) = &mut app.file_menu {
                        menu.index = menu.index.min(count.saturating_sub(1));
                    }
                }
                return Action::None;
            }
            KeyCode::Backspace => {
                app.input.backspace();
                if !app.input.text().contains('@') {
                    app.file_menu = None;
                } else {
                    let count = file_matches(app).len();
                    if let Some(menu) = &mut app.file_menu {
                        menu.index = menu.index.min(count.saturating_sub(1));
                    }
                }
                return Action::None;
            }
            _ => return Action::None,
        }
    }
    if app.find.is_some() {
        let moving = app.find.as_ref().map(|find| find.moving).unwrap_or(false);
        match key.code {
            KeyCode::Enter | KeyCode::Up => {
                app.find_accept();
                app.find_next(-1);
                return Action::None;
            }
            KeyCode::Down => {
                app.find_accept();
                app.find_next(1);
                return Action::None;
            }
            KeyCode::Char('n') if moving => {
                app.find_next(1);
                return Action::None;
            }
            KeyCode::Char('N') if moving => {
                app.find_next(-1);
                return Action::None;
            }
            KeyCode::Esc => {
                app.find_close();
                return Action::None;
            }
            KeyCode::Backspace => {
                app.find_backspace();
                return Action::None;
            }
            KeyCode::Char('f') if ctrl => {
                app.find_next(1);
                return Action::None;
            }
            KeyCode::Char('\u{6}') => {
                app.find_next(1);
                return Action::None;
            }
            KeyCode::Char(ch) if !ctrl && !alt => {
                app.find_push(ch);
                return Action::None;
            }
            _ => return Action::None,
        }
    }
    if app.vim {
        if app.vim_normal {
            match key.code {
                KeyCode::Esc => return Action::None,
                KeyCode::Char('i') => app.vim_normal = false,
                KeyCode::Char('a') => {
                    app.input.right();
                    app.vim_normal = false;
                }
                KeyCode::Char('I') => {
                    app.input.home();
                    app.vim_normal = false;
                }
                KeyCode::Char('A') => {
                    app.input.end();
                    app.vim_normal = false;
                }
                KeyCode::Char('h') => app.input.left(),
                KeyCode::Char('l') => app.input.right(),
                KeyCode::Char('0') => app.input.home(),
                KeyCode::Char('$') => app.input.end(),
                KeyCode::Char('x') => {
                    app.input.delete();
                }
                KeyCode::Char('j') | KeyCode::Char('k') => {}
                _ => {}
            }
            return Action::None;
        }
        if key.code == KeyCode::Esc {
            app.vim_normal = true;
            return Action::None;
        }
    }
    match key.code {
        // Некоторые терминалы (и ConPTY) отдают управляющие байты как символы.
        KeyCode::Char('\u{3}') => ctrl_c(app),
        KeyCode::Char('\u{4}') => Action::Quit,
        KeyCode::Char('\u{c}') => Action::Redraw,
        KeyCode::Char('\u{f}') => {
            app.toggle_expand();
            Action::None
        }
        KeyCode::Char('\u{1b}') => {
            if app.running {
                Action::Cancel
            } else {
                app.input.clear();
                Action::None
            }
        }
        KeyCode::Char('\n') => {
            app.input.push('\n');
            Action::None
        }
        KeyCode::Char('\u{7f}') => {
            app.input.backspace();
            Action::None
        }
        KeyCode::Char('c') if ctrl => ctrl_c(app),
        KeyCode::Char('d') if ctrl => Action::Quit,
        KeyCode::Char('z') if ctrl => {
            app.note = Some("Ctrl-Z: suspend не поддержан на Windows".to_string());
            Action::None
        }
        KeyCode::Char('l') if ctrl => Action::Redraw,
        KeyCode::Char('v') if ctrl || alt => {
            paste_image(app);
            Action::None
        }
        KeyCode::Insert if ctrl || shift => {
            paste_image(app);
            Action::None
        }
        KeyCode::Char('\u{16}') => {
            paste_image(app);
            Action::None
        }
        KeyCode::Char('g') if ctrl => Action::Editor,
        KeyCode::Char('\u{7}') => Action::Editor,
        KeyCode::Char('x') if ctrl => {
            app.last_ctrl_x = Some(Instant::now());
            Action::None
        }
        KeyCode::Char('e') if ctrl => {
            let around = app
                .last_ctrl_x
                .map(|last| Instant::now().duration_since(last) < Duration::from_secs(1))
                .unwrap_or(false);
            if around {
                Action::Editor
            } else {
                app.note = Some("Ctrl-X Ctrl-E: нажмите подряд".to_string());
                Action::None
            }
        }
        KeyCode::Char('o') if ctrl => {
            app.toggle_expand();
            Action::None
        }
        KeyCode::Char('j') if ctrl => {
            app.input.push('\n');
            Action::None
        }
        KeyCode::Enter if shift || alt => {
            app.input.push('\n');
            app.pasted_lines = None;
            Action::None
        }
        KeyCode::Enter => {
            let input = app.input.text();
            let trimmed = input.trim();
            if !app.running && trimmed.starts_with('!') {
                let share = !trimmed.starts_with("!!");
                let command = trimmed.trim_start_matches('!').trim().to_string();
                if !command.is_empty() {
                    app.input.clear();
                    app.shell_request = Some((command, share));
                    return Action::Shell;
                }
            }
            if app.running {
                if app.input.is_empty() {
                    app.note = Some(tr(app.lang, "tui.busy").to_string());
                    Action::None
                } else {
                    Action::Queue
                }
            } else {
                slash_command(app)
            }
        }
        KeyCode::Esc => {
            if app.running {
                Action::Cancel
            } else {
                let now = Instant::now();
                let double = app
                    .last_esc
                    .map(|last| now.duration_since(last) < Duration::from_secs(1))
                    .unwrap_or(false);
                app.last_esc = Some(now);
                app.input.clear();
                if double {
                    app.clear_queue();
                    app.note = Some("Ввод и очередь очищены".to_string());
                }
                Action::None
            }
        }
        KeyCode::Up if alt || ctrl => {
            app.jump_branch(-1);
            Action::None
        }
        KeyCode::Down if alt || ctrl => {
            app.jump_branch(1);
            Action::None
        }
        KeyCode::Up if app.running && app.input.is_empty() => {
            if let Some(prompt) = app.withdraw_queued() {
                app.input.set(&prompt);
            } else if let Some(prompt) = app.steering.take_last() {
                // Сообщение ещё не забрано прогоном: возвращаем в поле ввода.
                app.input.set(&prompt);
            }
            Action::None
        }
        KeyCode::Up => {
            app.history_prev();
            Action::None
        }
        KeyCode::Down => {
            app.history_next();
            Action::None
        }
        KeyCode::Left => {
            app.input.left();
            Action::None
        }
        KeyCode::Right => {
            app.input.right();
            Action::None
        }
        KeyCode::Home => {
            app.input.home();
            Action::None
        }
        KeyCode::End => {
            app.input.end();
            app.to_end();
            Action::None
        }
        KeyCode::Backspace => {
            app.input.backspace();
            app.pasted_lines = None;
            Action::None
        }
        KeyCode::Delete => {
            app.input.delete();
            Action::None
        }
        KeyCode::PageUp => {
            app.page_up(10);
            Action::None
        }
        KeyCode::PageDown => {
            app.page_down(10);
            Action::None
        }
        KeyCode::Char('r') if ctrl => {
            if !app.search_open() {
                app.note = Some(tr(app.lang, "tui.search.none").to_string());
            }
            Action::None
        }
        KeyCode::Char('') => {
            if !app.search_open() {
                app.note = Some(tr(app.lang, "tui.search.none").to_string());
            }
            Action::None
        }
        KeyCode::Char('f') if ctrl => {
            app.find_open();
            Action::None
        }
        KeyCode::Char('\u{6}') => {
            app.find_open();
            Action::None
        }
        KeyCode::Char('p') if alt => {
            if app.models.is_empty() {
                app.input.set("/model ");
                app.note = Some(tr(app.lang, "tui.model.usage").to_string());
            } else {
                app.model_menu = Some(ModelMenu::new(app.models.clone()));
            }
            Action::None
        }
        KeyCode::Char('@')
            if !ctrl
                && !alt
                && (app.input.is_empty()
                    || app.input.text().ends_with(' ')
                    || app.input.text().ends_with('\n')) =>
        {
            app.input.push('@');
            // Сначала файлы проекта, затем скиллы: поиск по `@` находит и их.
            let mut items = collect_files(&app.cwd, 300);
            items.extend(app.skill_paths.iter().cloned());
            app.file_menu = Some(FileMenu::new(items));
            Action::None
        }
        KeyCode::Char('/') if !ctrl && !alt && app.input.is_empty() => {
            app.input.push('/');
            app.menu = Some(Menu::new(menu_items(app.lang)));
            Action::None
        }
        KeyCode::Char('?') if !ctrl && !alt && app.input.is_empty() && !app.running => {
            app.show_help = true;
            Action::None
        }
        KeyCode::Char(ch) if !ctrl && !alt => {
            app.input.push(ch);
            app.pasted_lines = None;
            Action::None
        }
        _ => Action::None,
    }
}

fn handle_mouse(app: &mut App, mouse: MouseEvent) {
    match mouse.kind {
        MouseEventKind::ScrollUp => app.page_up(3),
        MouseEventKind::ScrollDown => app.page_down(3),
        MouseEventKind::Down(MouseButton::Left) => {
            let row = mouse.row.saturating_sub(app.feed_y) as usize;
            // Клик по строке вызова раскрывает команду и её вывод.
            if let Some(Some(call_id)) = app.feed_tools.get(row).cloned() {
                app.toggle_expand_call(&call_id);
                return;
            }
            if let Some(line) = app.last_visible.get(row) {
                if let Some(path) = path_at(line, mouse.column as usize, &app.cwd) {
                    open_path(&path);
                }
            }
        }
        _ => {}
    }
}

fn path_at(line: &str, column: usize, cwd: &str) -> Option<PathBuf> {
    let chars: Vec<char> = line.chars().collect();
    if column >= chars.len() {
        return None;
    }
    let mut start = column;
    while start > 0 && !chars[start - 1].is_whitespace() {
        start -= 1;
    }
    let mut end = column;
    while end < chars.len() && !chars[end].is_whitespace() {
        end += 1;
    }
    let token: String = chars[start..end].iter().collect();
    let token = token
        .trim_matches(|ch: char| {
            ch == '"' || ch == '\'' || ch == '(' || ch == ')' || ch == '[' || ch == ']'
        })
        .trim_end_matches([',', ';', '.'])
        .to_string();
    let token = match token.rsplit_once(':') {
        Some((path, suffix)) if suffix.chars().all(|ch| ch.is_ascii_digit()) => path.to_string(),
        _ => token,
    };
    if !crate::render::path_like(&token) {
        return None;
    }
    let path = PathBuf::from(&token);
    let path = if path.is_absolute() {
        path
    } else {
        PathBuf::from(cwd).join(path)
    };
    path.exists().then_some(path)
}

fn open_path(path: &PathBuf) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", ""])
            .arg(path)
            .status();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).status();
    }
}

const INIT_PROMPT: &str = "Explore this repository and write AGENTS.md at its root: purpose, architecture, entry points, build/test/lint commands, conventions and safety rules. Keep it concise and factual. Use the shell tool to inspect the files and write the file.";

const REVIEW_PROMPT: &str = "Review the uncommitted changes in this repository. Inspect git diff and the affected files, then report correctness bugs, regressions, missing tests and risky changes, with file:line references. Do not change files unless asked.";

fn ctrl_c(app: &mut App) -> Action {
    let now = std::time::Instant::now();
    let again = app
        .last_ctrl_c
        .map(|last| now.duration_since(last) < Duration::from_secs(1))
        .unwrap_or(false);
    app.last_ctrl_c = Some(now);
    if again {
        return Action::Quit;
    }
    app.note = Some(tr(app.lang, "tui.ctrl_c").to_string());
    if app.running {
        Action::Cancel
    } else {
        Action::None
    }
}

fn collect_files(root: &str, limit: usize) -> Vec<String> {
    fn walk(dir: &std::path::Path, base: &std::path::Path, out: &mut Vec<String>, limit: usize) {
        if out.len() >= limit {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            if out.len() >= limit {
                return;
            }
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if name == ".git" || name == "target" || name == "node_modules" {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                walk(&path, base, out, limit);
            } else if kind.is_file() {
                if let Ok(relative) = path.strip_prefix(base) {
                    out.push(relative.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(
        std::path::Path::new(root),
        std::path::Path::new(root),
        &mut out,
        limit,
    );
    out.sort();
    out
}

fn file_matches(app: &App) -> Vec<String> {
    let text = app.input.text();
    let query = text.rsplit('@').next().unwrap_or("").to_lowercase();
    app.file_menu
        .as_ref()
        .map(|menu| {
            menu.items
                .iter()
                .filter(|item| item.to_lowercase().contains(&query))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn insert_file(app: &mut App, path: &str) {
    let text = app.input.text();
    if let Some(pos) = text.rfind('@') {
        let quoted = if path.contains(' ') {
            format!("\"{path}\"")
        } else {
            path.to_string()
        };
        app.input.set(&format!("{}@{quoted}", &text[..pos]));
    }
    app.file_menu = None;
}

/// Применить сохранённое состояние к приложению.
fn apply_config(app: &mut App, config: &fh_store::Config) {
    app.effort = config.effort.clone();
    app.thinking = config.thinking.unwrap_or(app.thinking);
    app.vim = config.vim.unwrap_or(app.vim);
    app.vim_normal = app.vim;
    app.mouse = config.mouse.unwrap_or(app.mouse);
}

/// Подтянуть свойства выбранной модели из каталога: окно контекста и цены у
/// каждой модели свои (в оригинале — `session.model_changes`). Соединение —
/// `baseUrl`, `api`, ключ — остаётся прежним.
fn retune_model(app: &mut App, model: &str) {
    app.model = model.to_string();
    let workspace = fh_store::Workspace::discover(Path::new(&app.cwd));
    if let Some(resolved) = workspace.resolve(Some(model), None, None) {
        if !app.context_pinned {
            app.context_window = resolved.context_window;
        }
        app.pricing = resolved.pricing;
    }
}

/// Сменить модель по `/model` или из меню Alt-P: свойства модели, меню уровня
/// мышления и запомненный выбор.
fn set_model(app: &mut App, model: &str) {
    retune_model(app, model);
    let window = match app.context_window {
        Some(window) => format!(
            " · {} {}",
            tr(app.lang, "tui.model.window"),
            group_digits(window)
        ),
        None => String::new(),
    };
    app.note = Some(format!(
        "{}: {model}{window}",
        tr(app.lang, "tui.model.set")
    ));
    app.effort_menu = Some(effort_menu(app.lang));
    save_state(app);
}

/// Запомнить последнее состояние TUI в config.json.
fn save_state(app: &App) {
    let mut config = fh_store::Config::load();
    config.model = Some(app.model.clone());
    config.effort = app.effort.clone();
    config.thinking = Some(app.thinking);
    config.vim = Some(app.vim);
    config.mouse = Some(app.mouse);
    let _ = config.save();
}

/// Запомнить выбранное оформление.
fn save_color(color: bool) {
    let mut config = fh_store::Config::load();
    config.color = Some(color);
    let _ = config.save();
}

/// Меню уровней мышления: сброс и три уровня.
fn effort_menu(lang: Lang) -> EffortMenu {
    EffortMenu::new(vec![
        (tr(lang, "tui.effort.default").to_string(), None),
        ("low".to_string(), Some("low".to_string())),
        ("medium".to_string(), Some("medium".to_string())),
        ("high".to_string(), Some("high".to_string())),
    ])
}

fn menu_items(lang: Lang) -> Vec<MenuItem> {
    tr(lang, "tui.menu")
        .lines()
        .filter_map(|line| {
            line.split_once(" — ")
                .map(|(command, description)| MenuItem {
                    command: command.trim().to_string(),
                    description: description.trim().to_string(),
                })
        })
        .collect()
}

/// Оболочка PowerShell, которая есть на машине.
fn powershell() -> &'static str {
    let ok = std::process::Command::new("pwsh")
        .args(["-NoProfile", "-Command", "exit 0"])
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    if ok {
        "pwsh"
    } else {
        "powershell"
    }
}

/// Скачать последний релиз и распаковать рядом с временным каталогом.
fn download_update() -> Result<(String, PathBuf), String> {
    let dir = std::env::temp_dir().join(format!("freehand-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;

    let zip = dir.join("free-windows-x86_64.zip");
    let url =
        "https://github.com/Ydjin1984/freehand-rs/releases/latest/download/free-windows-x86_64.zip";
    let script = format!(
        "$ProgressPreference='SilentlyContinue'; Invoke-WebRequest -Uri '{url}' -OutFile '{zip}' -UseBasicParsing; Expand-Archive -Path '{zip}' -DestinationPath '{dir}' -Force",
        url = url,
        zip = zip.display(),
        dir = dir.display()
    );
    let status = std::process::Command::new(powershell())
        .args(["-NoProfile", "-Command", &script])
        .status()
        .map_err(|err| format!("PowerShell: {err}"))?;
    if !status.success() {
        return Err("не удалось скачать последний релиз".to_string());
    }

    let exe = dir.join("free.exe");
    if !exe.is_file() {
        return Err("в архиве нет free.exe".to_string());
    }
    let output = std::process::Command::new(&exe)
        .arg("--version")
        .output()
        .map_err(|err| err.to_string())?;
    let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if version.is_empty() {
        return Err("скачанный free.exe не отвечает версией".to_string());
    }
    Ok((version, dir))
}

/// Резервная модель, если провайдер недоступен и резерв отличается от текущей.
fn fallback_choice(error: &str, model: &str, fallbacks: &[String]) -> Option<String> {
    let provider_failure =
        error.contains("провайдер") || error.contains("HTTP 5") || error.contains("сеть");
    if !provider_failure {
        return None;
    }
    fallbacks
        .iter()
        .find(|fallback| *fallback != model)
        .cloned()
}

fn start_update(app: &mut App, tx: &mpsc::UnboundedSender<UiEvent>) {
    app.update = Some(UpdateState {
        running: true,
        ..UpdateState::default()
    });
    let tx = tx.clone();
    std::thread::spawn(move || {
        let result = download_update();
        let _ = tx.send(UiEvent::UpdateDone(result));
    });
}

/// Подменить бинари после выхода: запущенный .exe на Windows иначе не перезаписать.
fn restart_harness(app: &App) {
    let Some(update) = &app.update else {
        return;
    };
    let Some(dir) = &update.dir else {
        return;
    };
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("free.exe"));
    let bin = exe
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let bat = std::env::temp_dir().join("freehand-restart.bat");
    let script = format!(
        "@echo off\r\ntimeout /t 2 /nobreak >nul\r\ncopy /y \"{new}\\free.exe\" \"{bin}\\free.exe\" >nul\r\ncopy /y \"{new}\\fh.exe\" \"{bin}\\fh.exe\" >nul\r\nstart \"\" \"{bin}\\free.exe\"\r\ndel \"%~f0\"\r\n",
        new = dir.display(),
        bin = bin.display()
    );
    if std::fs::write(&bat, script).is_err() {
        return;
    }
    let _ = std::process::Command::new("cmd")
        .args(["/c", "start", "", "/b", &bat.to_string_lossy()])
        .spawn();
    std::process::exit(0);
}

fn copy_text(text: &str) -> bool {
    std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            "Set-Clipboard -Value $env:FH_COPY",
        ])
        .env("FH_COPY", text)
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn git_diff(cwd: &str, lang: Lang) -> String {
    let output = std::process::Command::new("git")
        .args(["-C", cwd, "diff", "--stat"])
        .output();
    match output {
        Ok(output) if output.status.success() => {
            let text = String::from_utf8_lossy(&output.stdout);
            if text.trim().is_empty() {
                tr(lang, "tui.diff.empty").to_string()
            } else {
                text.lines().take(8).collect::<Vec<_>>().join("\n")
            }
        }
        _ => tr(lang, "tui.diff.empty").to_string(),
    }
}

fn slash_command(app: &mut App) -> Action {
    let text = app.input.text();
    let trimmed = text.trim();
    let Some(command) = trimmed.strip_prefix('/') else {
        return Action::Submit;
    };
    app.input.clear();
    let command = command.trim();
    if command == "update" {
        return Action::Update;
    }
    if command == "elevate" {
        return Action::Elevate;
    }
    if command == "logout" || command.starts_with("logout ") {
        let provider = command.strip_prefix("logout").unwrap_or("").trim();
        if provider.is_empty() {
            app.note = Some("Использование: /logout <provider>".to_string());
        } else {
            app.note = Some(match fh_store::AuthStore::new().remove(provider) {
                Ok(()) => format!("Ключ удалён: {provider}"),
                Err(err) => format!("Logout: {err}"),
            });
        }
        return Action::None;
    }
    if command == "login" || command.starts_with("login ") {
        let rest = command.strip_prefix("login").unwrap_or("").trim();
        let mut parts = rest.splitn(2, char::is_whitespace);
        let provider = parts.next().unwrap_or("").trim();
        let key = parts.next().unwrap_or("").trim();
        if provider.is_empty() || key.is_empty() {
            app.note = Some("Использование: /login <provider> <api-key>".to_string());
        } else {
            app.note = Some(match fh_store::AuthStore::new().set(provider, key) {
                Ok(()) => format!("Ключ сохранён: {provider}"),
                Err(err) => format!("Login: {err}"),
            });
        }
        return Action::None;
    }
    if command == "effort" || command.starts_with("effort ") {
        let value = command.strip_prefix("effort").unwrap_or("").trim();
        if value.is_empty() {
            app.effort_menu = Some(effort_menu(app.lang));
        } else {
            app.effort = Some(value.to_string());
            app.note = Some(format!("{}: {value}", tr(app.lang, "tui.effort.set")));
            save_state(app);
        }
        return Action::None;
    }
    if command == "thinking" || command.starts_with("thinking ") {
        let value = command.strip_prefix("thinking").unwrap_or("").trim();
        app.thinking = !matches!(value, "off" | "false" | "0");
        if value.is_empty() {
            app.thinking = !app.thinking;
        }
        app.note = Some(format!(
            "Thinking: {}",
            if app.thinking { "on" } else { "off" }
        ));
        save_state(app);
        return Action::None;
    }
    if command == "vim" {
        app.vim = !app.vim;
        app.vim_normal = app.vim;
        app.note = Some(if app.vim {
            "VIM: normal (i — ввод, Esc — normal)".to_string()
        } else {
            "VIM выключен".to_string()
        });
        save_state(app);
        return Action::None;
    }
    if command == "fork" {
        let source = app.session_dir.join("transcript.json");
        let transcript = std::fs::read_to_string(&source).unwrap_or_else(|_| "[]".to_string());
        let messages: serde_json::Value =
            serde_json::from_str(&transcript).unwrap_or_else(|_| serde_json::json!([]));
        let cwd = PathBuf::from(&app.cwd);
        match fh_store::Store::new().create(&cwd, None, Some(&app.model), true) {
            Ok(session) => {
                if let Err(err) = std::fs::write(
                    session.transcript_path(),
                    serde_json::to_string_pretty(&messages).unwrap_or_default(),
                ) {
                    app.note = Some(format!("Fork: {err}"));
                } else {
                    let id = session.info().id.clone();
                    app.reset_session(session);
                    app.note = Some(format!("Ветка сессии: {id}"));
                }
            }
            Err(err) => app.note = Some(format!("Fork: {err}")),
        }
        return Action::None;
    }
    if command == "resume" || command.starts_with("resume ") {
        let id = command.strip_prefix("resume").unwrap_or("").trim();
        let store = fh_store::Store::new();
        if id.is_empty() {
            app.note = Some(match store.list() {
                Ok(rows) => format!(
                    "Сессии: {}",
                    rows.iter()
                        .take(8)
                        .map(|row| row.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                Err(err) => err.to_string(),
            });
            return Action::None;
        }
        match store.open(id) {
            Ok(session) => {
                let history = session
                    .load_messages()
                    .map(|messages| {
                        messages
                            .iter()
                            .filter_map(|message| {
                                let role = message.get("role").and_then(|value| value.as_str())?;
                                let text =
                                    message.get("content").and_then(|value| value.as_str())?;
                                if text.is_empty() {
                                    None
                                } else {
                                    Some(format!("{role}: {text}"))
                                }
                            })
                            .collect::<Vec<_>>()
                            .join("\n\n")
                    })
                    .unwrap_or_default();
                let id = session.info().id.clone();
                app.reset_session(session);
                app.branches.push(crate::model::Branch {
                    prompt: "История сессии".to_string(),
                    entries: vec![crate::model::Entry::Assistant {
                        text: history,
                        done: true,
                    }],
                    done: true,
                    turn: 0,
                    turns: 0,
                    revision: 1,
                });
                app.note = Some(format!("Продолжена сессия {id}"));
            }
            Err(err) => app.note = Some(format!("Сессия: {err}")),
        }
        return Action::None;
    }
    if command == "undo" {
        let snapshots = fh_store::Snapshots::with_home(
            &app.session_dir,
            std::path::Path::new(&app.cwd),
            &fh_store::home(),
        );
        app.note = Some(match snapshots.undo_last(false) {
            Ok(report) => format!("Отменено: файлов {}", report.changes.len()),
            Err(err) => format!("Undo: {err}"),
        });
        return Action::None;
    }
    if command == "new" {
        let cwd = PathBuf::from(&app.cwd);
        match fh_store::Store::new().create(&cwd, None, Some(&app.model), true) {
            Ok(session) => {
                app.reset_session(session);
                app.note = Some("Новая сессия".to_string());
            }
            Err(err) => app.note = Some(format!("Не удалось создать сессию: {err}")),
        }
        return Action::None;
    }
    if command == "export" {
        app.note = Some(match export_session(app) {
            Ok(path) => format!("Экспорт: {}", path.display()),
            Err(err) => err,
        });
        return Action::None;
    }
    if command == "rename" || command.starts_with("rename ") {
        let title = command.strip_prefix("rename").unwrap_or("").trim();
        if title.is_empty() {
            app.note = Some("Использование: /rename <название>".to_string());
            return Action::None;
        }
        app.note = Some(match rename_session(app, title) {
            Ok(()) => format!("Сессия переименована: {title}"),
            Err(err) => err,
        });
        return Action::None;
    }
    if command == "trust" || command.starts_with("trust ") {
        let value = command.strip_prefix("trust").unwrap_or("").trim();
        match value {
            "" => {
                app.note = Some(format!(
                    "{}: {}",
                    tr(app.lang, "tui.trust"),
                    if app.trust == fh_store::Trust::Always {
                        tr(app.lang, "tui.trust.always")
                    } else {
                        tr(app.lang, "tui.trust.ask")
                    }
                ));
            }
            "always" => {
                app.trust = fh_store::Trust::Always;
                app.note = Some(format!(
                    "{}: {}",
                    tr(app.lang, "tui.trust"),
                    tr(app.lang, "tui.trust.always")
                ));
                return Action::Trust;
            }
            "ask" => {
                app.trust = fh_store::Trust::Ask;
                app.note = Some(format!(
                    "{}: {}",
                    tr(app.lang, "tui.trust"),
                    tr(app.lang, "tui.trust.ask")
                ));
                return Action::Trust;
            }
            _ => {
                app.note = Some(tr(app.lang, "tui.trust.usage").to_string());
            }
        }
        return Action::None;
    }
    if command == "model" || command.starts_with("model ") {
        let name = command.strip_prefix("model").unwrap_or("").trim();
        if name.is_empty() {
            if app.models.is_empty() {
                app.note = Some(tr(app.lang, "tui.model.usage").to_string());
            } else {
                app.model_menu = Some(ModelMenu::new(app.models.clone()));
            }
        } else {
            let name = name.to_string();
            set_model(app, &name);
        }
        return Action::None;
    }
    match command {
        "quit" | "exit" => Action::Quit,
        "help" => {
            app.show_help = true;
            Action::None
        }
        "status" => {
            app.note = Some(format!(
                "{}: {} · {} · trust {} · ctx {} · img {}",
                tr(app.lang, "tui.status"),
                app.model,
                app.cwd,
                if app.trust == fh_store::Trust::Always {
                    tr(app.lang, "tui.trust.always")
                } else {
                    tr(app.lang, "tui.trust.ask")
                },
                app.context_used
                    .map(|used| used.to_string())
                    .unwrap_or_else(|| "—".to_string()),
                app.images.len()
            ));
            Action::None
        }
        "usage" => {
            let cost = if app.pricing.is_some() {
                format!("${:.6}", app.turn_cost)
            } else {
                "—".to_string()
            };
            app.note = Some(format!(
                "{}: context {} · in {} out {} · cached {} · cost {}",
                tr(app.lang, "tui.usage"),
                app.context_used
                    .map(|used| used.to_string())
                    .unwrap_or_else(|| "—".to_string()),
                app.turn_input,
                app.turn_output,
                app.turn_cached,
                cost
            ));
            Action::None
        }
        "mcp" => {
            app.note = Some(if app.mcp.is_empty() {
                tr(app.lang, "tui.mcp.none").to_string()
            } else {
                format!("MCP: {}", app.mcp.join(", "))
            });
            Action::None
        }
        "skills" => {
            app.note = Some(if app.skills.is_empty() {
                tr(app.lang, "tui.skills.none").to_string()
            } else {
                format!("Skills: {}", app.skills.join(", "))
            });
            Action::None
        }
        "copy" => {
            app.note = Some(match app.last_answer.as_deref() {
                Some(text) if copy_text(text) => tr(app.lang, "tui.copy.ok").to_string(),
                _ => tr(app.lang, "tui.copy.fail").to_string(),
            });
            Action::None
        }
        "diff" => {
            let cwd = app.cwd.clone();
            app.note = Some(git_diff(&cwd, app.lang));
            Action::None
        }
        "init" => Action::Prompt(INIT_PROMPT),
        "review" => Action::Prompt(REVIEW_PROMPT),
        "context" => Action::Context,
        "theme" => Action::Theme,
        "mouse" => Action::Mouse,
        other => {
            let known = menu_items(app.lang)
                .iter()
                .any(|item| item.command == other);
            let label = if known {
                tr(app.lang, "tui.command.not_implemented")
            } else {
                tr(app.lang, "tui.command.unknown")
            };
            app.note = Some(format!("{label}: /{other}"));
            Action::None
        }
    }
}

fn export_session(app: &App) -> Result<PathBuf, String> {
    let mut text = String::from("# FreeHand session\n\n");
    for branch in &app.branches {
        text.push_str(&format!("## {}\n\n", branch.prompt));
        for entry in &branch.entries {
            match entry {
                crate::model::Entry::Assistant { text: body, .. } => {
                    text.push_str(body);
                    text.push_str("\n\n");
                }
                crate::model::Entry::Tool(tool) => {
                    text.push_str(&format!("### shell\n\n```\n{}\n```\n\n", tool.command));
                    if !tool.stdout.is_empty() {
                        text.push_str("```\n");
                        text.push_str(&tool.stdout);
                        text.push_str("\n```\n\n");
                    }
                }
                crate::model::Entry::Error(message) => {
                    text.push_str(&format!("**Ошибка:** {message}\n\n"));
                }
            }
        }
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_secs())
        .unwrap_or(0);
    let path = PathBuf::from(&app.cwd).join(format!("fh-export-{stamp}.md"));
    std::fs::write(&path, text).map_err(|err| format!("Экспорт: {err}"))?;
    Ok(path)
}

fn rename_session(app: &App, title: &str) -> Result<(), String> {
    let path = app.session_dir.join("session.json");
    let text = std::fs::read_to_string(&path).map_err(|err| err.to_string())?;
    let mut value: serde_json::Value =
        serde_json::from_str(&text).map_err(|err| err.to_string())?;
    value["title"] = serde_json::json!(title);
    let text = serde_json::to_string_pretty(&value).map_err(|err| err.to_string())?;
    std::fs::write(&path, text).map_err(|err| err.to_string())?;
    Ok(())
}

/// MIME изображения по расширению файла.
fn image_mime(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        _ => None,
    }
}

/// Разбить текст перетаскивания на токены: по строкам и пробелам вне кавычек.
fn split_drop(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in text.chars() {
        match ch {
            '\r' => {}
            '\n' if quote.is_none() => {
                if !current.trim().is_empty() {
                    out.push(current.trim().to_string());
                }
                current.clear();
            }
            '"' | '\'' if quote.is_none() => {
                quote = Some(ch);
                current.push(ch);
            }
            c if Some(c) == quote => {
                quote = None;
                current.push(c);
            }
            ' ' if quote.is_none() => {
                if !current.trim().is_empty() {
                    out.push(current.trim().to_string());
                }
                current.clear();
            }
            c => current.push(c),
        }
    }
    if !current.trim().is_empty() {
        out.push(current.trim().to_string());
    }
    out
}

/// Процентное декодирование из `file://`-ссылки.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Токен перетаскивания в путь (кавычки и `file://` убираются).
fn drop_token_to_path(token: &str) -> Option<PathBuf> {
    let mut text = token.trim();
    if text.len() >= 2
        && ((text.starts_with('"') && text.ends_with('"'))
            || (text.starts_with('\'') && text.ends_with('\'')))
    {
        text = &text[1..text.len() - 1];
    }
    if let Some(rest) = text.strip_prefix("file://") {
        let decoded = percent_decode(rest);
        let trimmed = decoded.trim_start_matches('/');
        let local = trimmed
            .get(..2)
            .map(|head| head.ends_with(':'))
            .unwrap_or(false);
        let path = if local {
            trimmed.replace('/', "\\")
        } else {
            format!("\\\\{}", decoded.trim_start_matches('/').replace('/', "\\"))
        };
        return Some(PathBuf::from(path));
    }
    if text.is_empty() {
        None
    } else {
        Some(PathBuf::from(text))
    }
}

/// Существующие файлы из текста перетаскивания.
fn parse_dropped(text: &str) -> Vec<PathBuf> {
    split_drop(text)
        .iter()
        .filter_map(|token| drop_token_to_path(token))
        .filter(|path| path.is_file())
        .collect()
}

/// Прикрепить перетащенные файлы: картинки — вложением, остальные — ссылкой `@`.
/// Возвращает false, если файлов в тексте нет (тогда текст вставляется как есть).
fn drop_files(app: &mut App, text: &str) -> bool {
    let paths = parse_dropped(text);
    if paths.is_empty() {
        return false;
    }
    let mut mentions = Vec::new();
    for path in paths {
        match image_mime(&path) {
            Some(mime) => match std::fs::read(&path) {
                Ok(bytes) if bytes.len() <= 4_000_000 => {
                    app.images.push(ImageInput {
                        mime: mime.to_string(),
                        base64: base64::engine::general_purpose::STANDARD.encode(bytes),
                    });
                }
                _ => {
                    app.note = Some(tr(app.lang, "tui.image.failed").to_string());
                    return true;
                }
            },
            None => mentions.push(path.display().to_string()),
        }
    }
    if mentions.is_empty() {
        app.note = Some(format!(
            "{}: {}",
            tr(app.lang, "tui.image.attached"),
            app.images.len()
        ));
        return true;
    }
    for path in &mentions {
        let quoted = if path.contains(' ') {
            format!("\"{path}\" ")
        } else {
            format!("{path} ")
        };
        app.input.insert_str(&format!("@{quoted}"));
    }
    app.note = Some(format!(
        "{}: {}",
        tr(app.lang, "tui.drop.files"),
        mentions.len()
    ));
    true
}

fn paste_image(app: &mut App) {
    let image = std::env::temp_dir().join(format!("fh-clipboard-{}.png", std::process::id()));
    let text_file = std::env::temp_dir().join(format!("fh-clipboard-{}.txt", std::process::id()));
    let script = "Add-Type -AssemblyName System.Windows.Forms; $img=[System.Windows.Forms.Clipboard]::GetImage(); if ($img -ne $null) { $img.Save($env:FH_IMG,[System.Drawing.Imaging.ImageFormat]::Png); exit 0 }; $text=[System.Windows.Forms.Clipboard]::GetText(); if ($text) { [IO.File]::WriteAllText($env:FH_TXT,$text); exit 2 }; $files=[System.Windows.Forms.Clipboard]::GetFileDropList(); if ($files -and $files.Count -gt 0) { [IO.File]::WriteAllText($env:FH_TXT, ($files -join [Environment]::NewLine)); exit 2 }; exit 1";
    let status = std::process::Command::new("powershell")
        .args(["-STA", "-NoProfile", "-Command", script])
        .env("FH_IMG", &image)
        .env("FH_TXT", &text_file)
        .status();
    let code = status.ok().and_then(|status| status.code());
    if code == Some(2) {
        if let Ok(text) = std::fs::read_to_string(&text_file) {
            if !drop_files(app, &text) {
                let lines = text.split('\n').count();
                app.input.insert_str(&text);
                app.pasted_lines = (lines > 2).then_some(lines);
            }
        }
        let _ = std::fs::remove_file(&text_file);
        return;
    }
    if code != Some(0) {
        app.note = Some(tr(app.lang, "tui.image.failed").to_string());
        return;
    }
    let bytes = match std::fs::read(&image) {
        Ok(bytes) => bytes,
        Err(_) => {
            app.note = Some(tr(app.lang, "tui.image.failed").to_string());
            return;
        }
    };
    let _ = std::fs::remove_file(&image);
    if bytes.len() > 4_000_000 {
        app.note = Some(tr(app.lang, "tui.image.failed").to_string());
        return;
    }
    app.images.push(ImageInput {
        mime: "image/png".to_string(),
        base64: base64::engine::general_purpose::STANDARD.encode(bytes),
    });
    app.note = Some(format!(
        "{}: {}",
        tr(app.lang, "tui.image.attached"),
        app.images.len()
    ));
}

fn editor_command() -> (String, Vec<String>) {
    let raw = std::env::var("VISUAL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            std::env::var("EDITOR")
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "notepad.exe".to_string()
            } else {
                "vi".to_string()
            }
        });
    let mut parts = raw.split_whitespace();
    let program = parts.next().unwrap_or("vi").to_string();
    let args = parts.map(str::to_string).collect();
    (program, args)
}

fn normalize_edited(text: &str) -> String {
    text.trim_end_matches(['\r', '\n']).to_string()
}

#[cfg(windows)]
fn is_admin() -> bool {
    std::process::Command::new("whoami")
        .args(["/groups", "/fo", "csv", "/nh"])
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).contains("S-1-16-12288"))
        .unwrap_or(false)
}

#[cfg(not(windows))]
fn is_admin() -> bool {
    false
}

#[cfg(windows)]
fn elevate(lang: Lang) -> Result<(), String> {
    let prefix = tr(lang, "tui.elevate.failed");
    let exe = std::env::current_exe().map_err(|err| format!("{prefix}: {err}"))?;
    let args: Vec<String> = std::env::args()
        .skip(1)
        .map(|arg| format!("\"{}\"", arg.replace('"', "\\\"")))
        .collect();
    let cwd = std::env::current_dir().map_err(|err| format!("{prefix}: {err}"))?;
    let script = "if ($env:FH_ARGS) { Start-Process -FilePath $env:FH_EXE -ArgumentList $env:FH_ARGS -Verb RunAs -WorkingDirectory $env:FH_CWD } else { Start-Process -FilePath $env:FH_EXE -Verb RunAs -WorkingDirectory $env:FH_CWD }";
    let status = std::process::Command::new("powershell")
        .env("FH_EXE", &exe)
        .env("FH_ARGS", args.join(" "))
        .env("FH_CWD", &cwd)
        .args(["-NoProfile", "-Command", script])
        .status()
        .map_err(|err| format!("{prefix}: {err}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{prefix}: UAC"))
    }
}

#[cfg(not(windows))]
fn elevate(lang: Lang) -> Result<(), String> {
    Err(tr(lang, "tui.elevate.failed").to_string())
}

fn is_script(program: &str) -> bool {
    let lower = program.to_ascii_lowercase();
    lower.ends_with(".cmd") || lower.ends_with(".bat")
}

fn edit_message(app: &mut App) -> Result<(), String> {
    let path = std::env::temp_dir().join(format!("fh-message-{}.md", std::process::id()));
    std::fs::write(&path, app.input.text())
        .map_err(|err| format!("{}: {err}", tr(app.lang, "tui.editor.failed")))?;
    let (program, args) = editor_command();
    let mut command = if cfg!(windows) && is_script(&program) {
        let mut command = std::process::Command::new("cmd");
        command.arg("/C").arg(&program);
        command
    } else {
        std::process::Command::new(&program)
    };
    let status = command
        .args(&args)
        .arg(&path)
        .status()
        .map_err(|err| format!("{} {program}: {err}", tr(app.lang, "tui.editor.failed")))?;
    let text = std::fs::read_to_string(&path)
        .map_err(|err| format!("{}: {err}", tr(app.lang, "tui.editor.failed")))?;
    let _ = std::fs::remove_file(&path);
    if !status.success() {
        return Err(format!("{}: {status}", tr(app.lang, "tui.editor.failed")));
    }
    app.input.set(&normalize_edited(&text));
    Ok(())
}

fn edit_context(app: &mut App) -> Result<(), String> {
    let path = PathBuf::from(&app.cwd).join("AGENTS.md");
    if !path.exists() {
        std::fs::write(&path, "# AGENTS.md\n\n")
            .map_err(|err| format!("{}: {err}", tr(app.lang, "tui.editor.failed")))?;
    }
    let (program, args) = editor_command();
    let mut command = if cfg!(windows) && is_script(&program) {
        let mut command = std::process::Command::new("cmd");
        command.arg("/C").arg(&program);
        command
    } else {
        std::process::Command::new(&program)
    };
    command
        .args(&args)
        .arg(&path)
        .status()
        .map_err(|err| format!("{} {program}: {err}", tr(app.lang, "tui.editor.failed")))?;
    app.note = Some(format!("Контекст: {}", path.display()));
    Ok(())
}

fn start_turn(
    app: &mut App,
    options: &TuiOptions,
    tx: &mpsc::UnboundedSender<UiEvent>,
    prompt: &str,
) -> Option<CancellationToken> {
    app.last_prompt = Some(prompt.to_string());
    let session = app.session.as_ref().unwrap_or(&options.session);
    let messages = match session.load_messages() {
        Ok(messages) => messages,
        Err(err) => {
            app.note = Some(err.to_string());
            return None;
        }
    };
    let workdir = if session.info().cwd.trim().is_empty() {
        options.cwd.clone()
    } else {
        PathBuf::from(&session.info().cwd)
    };
    let transcript_path = session.transcript_path();
    let session_dir = session.dir().to_path_buf();
    let usage_tx = tx.clone();
    let workspace = fh_store::Workspace::discover(&workdir);
    let mcp_names: Vec<String> = workspace
        .mcp
        .iter()
        .map(|server| server.name.clone())
        .collect();
    let context = fh_core::context_block(
        &workdir,
        &fh_store::home(),
        app.trust == fh_store::Trust::Always,
        &mcp_names,
    );
    let images = std::mem::take(&mut app.images);
    let out_dir = session_dir.join("outputs");
    // Хуки человека из домашнего config.json (hooks.py): pre_bash блокирует команду.
    let hooks = fh_core::HookSet::new(&fh_store::home(), &workdir);
    let hook_session = session.info().id.clone();
    let pre_hooks = hooks.clone();
    let pre_session = hook_session.clone();
    let post_hooks = hooks.clone();
    let post_session = hook_session.clone();
    let turn_hooks = hooks.clone();
    let turn_session = hook_session;
    let mut cfg = AgentConfig {
        max_turns: options.max_turns,
        // Интерактивная сессия: модели говорят, что ответ без вызова завершает ход.
        system_prompt: format!("{}{}", fh_core::SYSTEM_PROMPT, fh_core::INTERACTIVE_NOTE),
        progress_updates: true,
        steering: Some(app.steering.clone()),
        transcript_path,
        initial_messages: messages,
        workdir: workdir.clone(),
        session_dir: Some(session_dir),
        context,
        images,
        out_dir: Some(out_dir),
        usage_sink: Some(UsageSink::new(
            move |input_tokens, output_tokens, cached_tokens| {
                let _ = usage_tx.send(UiEvent::Usage {
                    input_tokens,
                    output_tokens,
                    cached_tokens,
                });
            },
        )),
        pre_bash: Some(Arc::new(move |command: &str| {
            pre_hooks.pre_bash(&pre_session, command)
        })),
        post_bash: Some(Arc::new(
            move |command: &str, exit_code: i32, duration_s: f64| {
                post_hooks.post_bash(&post_session, command, exit_code, duration_s);
            },
        )),
        post_turn: Some(Arc::new(move |turn: u32| {
            turn_hooks.post_turn(&turn_session, turn);
        })),
        ..AgentConfig::default()
    };
    let (api, base, key, pricing, window, reasoning_effort) = workspace
        .resolve(Some(&app.model), None, None)
        .map(|resolved| {
            (
                resolved.api,
                resolved.base_url,
                resolved.api_key,
                resolved.pricing,
                resolved.context_window,
                resolved.reasoning_effort,
            )
        })
        .unwrap_or_else(|| {
            (
                options.api.clone(),
                options.api_base.clone(),
                options.api_key.clone(),
                options.pricing,
                app.context_window,
                true,
            )
        });
    app.pricing = pricing;
    if !app.context_pinned {
        // Окно всегда от текущей модели: и смена модели, и резервная модель
        // меняют его вместе с моделью (в оригинале — context_window(model)).
        app.context_window = window;
    }
    cfg.provider = api.clone();
    cfg.context_window = app.context_window;
    cfg.pricing = app.pricing;
    if let Some(compaction) = fh_store::Config::load().compaction {
        let config_json = serde_json::json!({
            "provider": cfg.provider,
            "model": app.model,
            "context_window": cfg.context_window,
            "compaction": compaction,
        });
        cfg.compaction = fh_core::compaction_settings(&config_json);
    }
    let client = ChatClient::with_api(api, base, app.model.clone(), key)
        .with_options(app.effort.clone(), app.thinking)
        .with_reasoning_effort_support(reasoning_effort);
    let shell_cfg = ShellConfig {
        cwd: workdir,
        timeout: Duration::from_secs(120),
        ..ShellConfig::default()
    };
    let mut task = prompt.to_string();
    if let Some(output) = app.shared_output.take() {
        task = format!("Output of my earlier shell command:\n\n{output}\n\n{prompt}");
    }
    app.remember(prompt);
    app.begin(prompt);

    let cancel = CancellationToken::new();
    let task_cancel = cancel.clone();
    let tx = tx.clone();
    tokio::spawn(async move {
        let executor = ShellExecutor::new(shell_cfg);
        let mut on_event = |event: &SeqEvent| {
            let _ = tx.send(UiEvent::Agent(event.event.clone()));
        };
        let sink = |call_id: &str, stdout: &str, stderr: &str| {
            let _ = tx.send(UiEvent::Output {
                call_id: call_id.to_string(),
                stdout: stdout.to_string(),
                stderr: stderr.to_string(),
            });
        };
        let result = fh_core::run_task_with(
            &client,
            &executor,
            &cfg,
            &task,
            task_cancel,
            &mut on_event,
            Some(&sink),
        )
        .await;
        let outcome = match result {
            Ok(text) => Ok(text),
            // Остановка условием — не ошибка: показываем как завершение с пояснением.
            Err(fh_core::AgentError::Stopped { summary, .. }) => Ok(summary),
            Err(err) => Err(err.to_string()),
        };
        let _ = tx.send(UiEvent::Done(outcome));
    });
    Some(cancel)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Каталог данных для тестов: не трогаем настоящий config.json.
    fn test_home() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let dir = std::env::temp_dir().join(format!("fh-tui-home-{}", std::process::id()));
            std::fs::create_dir_all(&dir).expect("каталог данных для тестов");
            std::env::set_var("FREEHAND_HOME", dir);
        });
    }
    use crate::model::CachedBranch;
    use ratatui::text::Line;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn raw_control_bytes_quit_and_cancel() {
        let mut app = App::new(Lang::Ru, "m", "c");
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Char('\u{4}'), KeyModifiers::NONE)),
            Action::Quit
        );
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Char('\u{3}'), KeyModifiers::NONE)),
            Action::None
        );
        assert!(app.note.as_deref().unwrap_or_default().contains("Ctrl-C"));
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Char('\u{3}'), KeyModifiers::NONE)),
            Action::Quit
        );

        let mut app = App::new(Lang::Ru, "m", "c");
        app.running = true;
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Char('\u{3}'), KeyModifiers::NONE)),
            Action::Cancel
        );
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Char('\u{3}'), KeyModifiers::NONE)),
            Action::Quit
        );
    }

    #[test]
    fn escape_clears_input_when_idle() {
        let mut app = App::new(Lang::Ru, "m", "c");
        app.input.insert_str("черновик");
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Char('\u{1b}'), KeyModifiers::NONE)),
            Action::None
        );
        assert!(app.input.is_empty());
        app.running = true;
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Char('\u{1b}'), KeyModifiers::NONE)),
            Action::Cancel
        );
    }

    #[test]
    fn enter_submits_only_when_idle() {
        let mut app = App::new(Lang::Ru, "m", "c");
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE)),
            Action::Submit
        );
        app.running = true;
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE)),
            Action::None
        );
        assert!(app.note.is_some());
    }

    #[test]
    fn raw_delete_removes_a_char() {
        let mut app = App::new(Lang::Ru, "m", "c");
        app.input.insert_str("ab");
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Char('\u{7f}'), KeyModifiers::NONE)),
            Action::None
        );
        assert_eq!(app.input.text(), "a");
    }

    #[test]
    fn enter_queues_a_message_while_a_turn_runs() {
        let mut app = App::new(Lang::Ru, "m", "c");
        app.running = true;
        app.input.insert_str("следующее");
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE)),
            Action::Queue
        );
        app.queue("следующее");
        assert_eq!(app.queued_len(), 1);
        assert_eq!(app.pop_queued().as_deref(), Some("следующее"));
        assert_eq!(app.queued_len(), 0);

        app.queue("в очереди");
        app.input.clear();
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Up, KeyModifiers::NONE)),
            Action::None
        );
        assert_eq!(app.input.text(), "в очереди");
        assert_eq!(app.queued_len(), 0);
    }

    #[test]
    fn question_mark_opens_help_only_on_empty_input() {
        let mut app = App::new(Lang::Ru, "m", "c");
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Char('?'), KeyModifiers::NONE)),
            Action::None
        );
        assert!(app.show_help);
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Esc, KeyModifiers::NONE)),
            Action::None
        );
        assert!(!app.show_help);
        app.input.insert_str("x");
        handle_key(&mut app, key(KeyCode::Char('?'), KeyModifiers::NONE));
        assert!(!app.show_help);
        assert_eq!(app.input.text(), "x?");
    }

    #[test]
    fn ctrl_r_searches_history() {
        let mut app = App::new(Lang::Ru, "m", "c");
        app.remember("раз");
        app.remember("два");
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Char('r'), KeyModifiers::CONTROL)),
            Action::None
        );
        assert!(app.search.is_some());
        handle_key(&mut app, key(KeyCode::Char('д'), KeyModifiers::NONE));
        assert_eq!(app.search_match(), Some("два"));
        handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.input.text(), "два");
    }

    #[test]
    fn alt_up_jumps_between_branches() {
        let mut app = App::new(Lang::Ru, "m", "c");
        app.branch_offsets = vec![0, 5, 10];
        app.max_scroll = 20;
        app.scroll = 10;
        app.follow = false;
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Up, KeyModifiers::ALT)),
            Action::None
        );
        assert_eq!(app.scroll, 5);
        handle_key(&mut app, key(KeyCode::Down, KeyModifiers::ALT));
        assert_eq!(app.scroll, 10);
    }

    #[test]
    fn ctrl_f_opens_feed_search() {
        let mut app = App::new(Lang::Ru, "m", "c");
        app.feed_cache.push(CachedBranch {
            revision: 0,
            lines: vec![Line::from("строка про shell")],
            tools: Vec::new(),
        });
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Char('f'), KeyModifiers::CONTROL)),
            Action::None
        );
        assert!(app.find.is_some());
        handle_key(&mut app, key(KeyCode::Char('s'), KeyModifiers::NONE));
        handle_key(&mut app, key(KeyCode::Char('h'), KeyModifiers::NONE));
        assert_eq!(app.find.as_ref().expect("поиск").matches, vec![0]);
        handle_key(&mut app, key(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.find.is_none());
    }

    #[test]
    fn fallback_is_used_only_for_provider_failures() {
        let list = vec!["deepseek-flash".to_string(), "munito/model".to_string()];
        assert_eq!(
            fallback_choice("провайдер: HTTP 503", "kiborg", &list).as_deref(),
            Some("deepseek-flash")
        );
        assert_eq!(
            fallback_choice("провайдер: HTTP 503", "deepseek-flash", &list).as_deref(),
            Some("munito/model")
        );
        assert_eq!(fallback_choice("ошибка JSON", "kiborg", &list), None);
    }

    #[test]
    fn slash_commands_quit_and_help() {
        let mut app = App::new(Lang::Ru, "m", "c");
        app.input.set("/quit");
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE)),
            Action::Quit
        );
        app.input.set("/help");
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE)),
            Action::None
        );
        assert!(app.show_help);
        app.show_help = false;
        app.input.set("/nope");
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE)),
            Action::None
        );
        assert!(app
            .note
            .as_deref()
            .unwrap_or_default()
            .contains("Неизвестная"));
    }

    #[test]
    fn ctrl_g_requests_the_editor() {
        let mut app = App::new(Lang::Ru, "m", "c");
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Char('g'), KeyModifiers::CONTROL)),
            Action::Editor
        );
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Char('\u{7}'), KeyModifiers::NONE)),
            Action::Editor
        );
    }

    #[test]
    fn edited_text_drops_only_trailing_newlines() {
        assert_eq!(normalize_edited("первая\nвторая\r\n\n"), "первая\nвторая");
        assert_eq!(normalize_edited(""), "");
    }

    #[test]
    fn script_editors_are_detected() {
        assert!(is_script("C:\\temp\\edit.cmd"));
        assert!(is_script("edit.BAT"));
        assert!(!is_script("notepad.exe"));
    }

    #[test]
    fn slash_model_takes_the_window_of_the_chosen_model() {
        test_home();
        let dir = catalog_dir("switch");
        let mut app = App::new(Lang::Ru, "small", dir.display().to_string());
        app.context_window = Some(262_144);
        app.input.set("/model large");
        handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.model, "large");
        assert_eq!(app.context_window, Some(1_000_000));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pinned_window_survives_a_model_switch() {
        test_home();
        let dir = catalog_dir("pinned");
        let mut app = App::new(Lang::Ru, "small", dir.display().to_string());
        app.context_window = Some(4096);
        app.context_pinned = true;
        app.input.set("/model large");
        handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.model, "large");
        assert_eq!(app.context_window, Some(4096));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Каталог моделей во временном каталоге: small на 262144, large на 1000000.
    fn catalog_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("fh-tui-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог");
        std::fs::write(
            dir.join("models.json"),
            r#"{"providers":{"p":{"baseUrl":"http://127.0.0.1:1/v1","api":"openai-completions","models":[
                {"id":"small","contextWindow":262144},{"id":"large","contextWindow":1000000}]}}}"#,
        )
        .expect("models.json");
        std::fs::write(
            dir.join("default-model.json"),
            r#"{"defaultModel":{"provider":"p","model":"small","contextWindow":262144}}"#,
        )
        .expect("default-model.json");
        dir
    }

    #[test]
    fn slash_model_switches_the_model() {
        test_home();
        let mut app = App::new(Lang::Ru, "m", "c");
        app.input.set("/model test-model-2");
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE)),
            Action::None
        );
        assert_eq!(app.model, "test-model-2");
        assert!(app
            .note
            .as_deref()
            .unwrap_or_default()
            .contains("test-model-2"));
    }

    #[test]
    fn slash_model_opens_picker_then_effort_menu() {
        test_home();
        let mut app = App::new(Lang::Ru, "m", "c");
        app.models = vec!["model-a".to_string(), "model-b".to_string()];
        app.input.set("/model");
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE)),
            Action::None
        );
        assert!(app.model_menu.is_some());

        handle_key(&mut app, key(KeyCode::Down, KeyModifiers::NONE));
        handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.model, "model-b");
        assert!(app.model_menu.is_none());
        assert!(app.effort_menu.is_some());

        handle_key(&mut app, key(KeyCode::Down, KeyModifiers::NONE));
        handle_key(&mut app, key(KeyCode::Down, KeyModifiers::NONE));
        handle_key(&mut app, key(KeyCode::Down, KeyModifiers::NONE));
        handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.effort.as_deref(), Some("high"));
        assert!(app.effort_menu.is_none());
    }

    #[test]
    fn effort_menu_offers_default_and_esc_cancels() {
        test_home();
        let mut app = App::new(Lang::Ru, "m", "c");
        app.effort = Some("low".to_string());
        app.input.set("/effort");
        handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.effort_menu.is_some());
        handle_key(&mut app, key(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.effort_menu.is_none());
        assert_eq!(app.effort.as_deref(), Some("low"));

        app.input.set("/effort");
        handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE));
        handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.effort, None);
    }

    #[test]
    fn dropped_files_become_mentions_and_images() {
        let dir = std::env::temp_dir().join(format!("fh-drop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let note = dir.join("note.txt");
        std::fs::write(&note, "hello").expect("write");
        let pic = dir.join("pic.png");
        std::fs::write(&pic, [0x89, 0x50, 0x4e, 0x47]).expect("write");

        let text = format!("\"{}\"\n{}", note.display(), pic.display());
        let mut app = App::new(Lang::Ru, "m", "c");
        assert!(drop_files(&mut app, &text));
        assert_eq!(app.images.len(), 1);
        assert_eq!(app.images[0].mime, "image/png");
        assert!(app.input.text().starts_with('@'));
        assert!(app.input.text().contains("note.txt"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plain_text_is_not_a_drop() {
        let mut app = App::new(Lang::Ru, "m", "c");
        assert!(!drop_files(&mut app, "просто текст без файлов"));
        assert!(app.images.is_empty());
    }

    #[test]
    fn quoted_drop_with_spaces_is_one_file() {
        let dir = std::env::temp_dir().join(format!("fh drop {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let note = dir.join("with space.txt");
        std::fs::write(&note, "hello").expect("write");

        let paths = parse_dropped(&format!("\"{}\"", note.display()));
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0], note);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_uri_drop_is_understood() {
        let dir = std::env::temp_dir().join(format!("fh-uri-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let note = dir.join("doc.txt");
        std::fs::write(&note, "hello").expect("write");

        let slashed = note.display().to_string().replace('\\', "/");
        let uri = format!("file:///{}", slashed);
        let paths = parse_dropped(&uri);
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0], note);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saved_state_is_applied_on_start() {
        let mut app = App::new(Lang::Ru, "m", "c");
        let config = fh_store::Config {
            effort: Some("high".to_string()),
            thinking: Some(true),
            vim: Some(true),
            mouse: Some(false),
            ..Default::default()
        };
        apply_config(&mut app, &config);
        assert_eq!(app.effort.as_deref(), Some("high"));
        assert!(app.thinking);
        assert!(app.vim);
        assert!(app.vim_normal);
        assert!(!app.mouse);
    }

    #[test]
    fn click_expands_only_the_chosen_call() {
        let mut app = App::new(Lang::Ru, "m", "c");
        app.begin("q");
        for (call_id, command) in [("a", "one"), ("b", "two")] {
            app.on_event(&Event::ToolStarted {
                turn_id: 1,
                call_id: call_id.to_string(),
                name: "shell".to_string(),
                command: command.to_string(),
            });
        }
        app.toggle_expand_call("a");
        let expanded = |app: &App, id: &str| {
            app.branches
                .iter()
                .flat_map(|branch| branch.entries.iter())
                .filter_map(|entry| match entry {
                    crate::model::Entry::Tool(tool) => Some(tool),
                    _ => None,
                })
                .find(|tool| tool.call_id == id)
                .map(|tool| tool.expanded)
                .unwrap_or(false)
        };
        assert!(expanded(&app, "a"));
        assert!(!expanded(&app, "b"));
        app.toggle_expand_call("a");
        assert!(!expanded(&app, "a"));
    }

    #[test]
    fn alt_p_prefills_the_model_command() {
        let mut app = App::new(Lang::Ru, "m", "c");
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Char('p'), KeyModifiers::ALT)),
            Action::None
        );
        assert_eq!(app.input.text(), "/model ");
    }

    #[test]
    fn trust_command_switches_policy() {
        let mut app = App::new(Lang::Ru, "m", "c");
        app.input.set("/trust ask");
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE)),
            Action::Trust
        );
        assert_eq!(app.trust, fh_store::Trust::Ask);
        app.input.set("/trust");
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE)),
            Action::None
        );
        assert!(app
            .note
            .as_deref()
            .unwrap_or_default()
            .contains("подтверждению"));
        app.input.set("/trust always");
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE)),
            Action::Trust
        );
        assert_eq!(app.trust, fh_store::Trust::Always);
    }

    #[test]
    fn elevate_command_is_a_menu_action() {
        let mut app = App::new(Lang::Ru, "m", "c");
        app.input.set("/elevate");
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE)),
            Action::Elevate
        );
    }

    #[test]
    fn shift_enter_inserts_a_newline() {
        let mut app = App::new(Lang::Ru, "m", "c");
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::SHIFT)),
            Action::None
        );
        assert!(app.input.text().contains('\n'));
    }

    #[test]
    fn slash_opens_menu_and_selects_a_command() {
        let mut app = App::new(Lang::Ru, "m", "c");
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Char('/'), KeyModifiers::NONE)),
            Action::None
        );
        assert!(app.menu.is_some());
        for ch in "logi".chars() {
            handle_key(&mut app, key(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Enter, KeyModifiers::NONE)),
            Action::None
        );
        assert!(app.menu.is_none());
        assert_eq!(app.input.text(), "/login ");
    }
}
