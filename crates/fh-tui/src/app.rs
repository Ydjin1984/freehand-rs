//! Цикл TUI: терминал, ввод, события прогона, отмена.

use std::path::PathBuf;
use std::time::Duration;

use crossterm::event::{
    DisableBracketedPaste, EnableBracketedPaste, Event as TermEvent, EventStream, KeyCode,
    KeyEvent, KeyEventKind, KeyModifiers,
};
use crossterm::execute;
use fh_core::{AgentConfig, Event, SeqEvent, ShellExecutor};
use fh_i18n::{tr, Lang};
use fh_providers::ChatClient;
use fh_shell::ShellConfig;
use fh_store::Session;
use futures_util::StreamExt;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::model::{App, Theme};
use crate::render::render;

/// Настройки запуска TUI.
pub struct TuiOptions {
    /// Язык.
    pub lang: Lang,
    /// Модель.
    pub model: String,
    /// Корень API.
    pub api_base: String,
    /// Ключ.
    pub api_key: Option<String>,
    /// Рабочий каталог.
    pub cwd: PathBuf,
    /// Максимум ходов.
    pub max_turns: u32,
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
    Done(Result<String, String>),
}

/// Запустить TUI до выхода.
pub async fn run(options: TuiOptions) -> Result<(), String> {
    let theme = Theme {
        color: options.color,
        ascii: options.ascii,
    };
    let mut terminal = ratatui::init();
    let _ = execute!(std::io::stdout(), EnableBracketedPaste);

    let cwd = if options.session.info().cwd.trim().is_empty() {
        options.cwd.clone()
    } else {
        PathBuf::from(&options.session.info().cwd)
    };
    let mut app = App::new(
        options.lang,
        options.model.clone(),
        cwd.display().to_string(),
    );
    let (tx, mut rx) = mpsc::unbounded_channel::<UiEvent>();
    let mut events = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut cancel: Option<CancellationToken> = None;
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
                            Action::Submit => {
                                let prompt = app.input.text();
                                if !prompt.trim().is_empty() {
                                    app.input.clear();
                                    cancel = start_turn(&mut app, &options, &tx, &prompt);
                                }
                            }
                            Action::Queue => {
                                let prompt = app.input.text();
                                if !prompt.trim().is_empty() {
                                    app.input.clear();
                                    app.queue(&prompt);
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
                            Action::None => {}
                        }
                    }
                    Some(Ok(TermEvent::Paste(text))) => app.input.insert_str(&text),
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
                            if ok && turns > 0 {
                                let _ = options.session.record_turn(turns);
                            }
                            app.finish(result);
                            if ok {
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
                        other => apply(&mut app, other, &options.session),
                    }
                }
            }
            _ = tick.tick(), if app.running => {}
        }
    }

    ratatui::restore();
    let _ = execute!(std::io::stdout(), DisableBracketedPaste);
    Ok(())
}

fn apply(app: &mut App, event: UiEvent, session: &Session) {
    match event {
        UiEvent::Agent(event) => app.on_event(&event),
        UiEvent::Output {
            call_id,
            stdout,
            stderr,
        } => app.on_output(&call_id, &stdout, &stderr),
        UiEvent::Done(result) => {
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
    Submit,
    Queue,
    Cancel,
    Redraw,
}

fn handle_key(app: &mut App, key: KeyEvent) -> Action {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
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
    if app.find.is_some() {
        match key.code {
            KeyCode::Enter | KeyCode::Up => {
                app.find_next(1);
                return Action::None;
            }
            KeyCode::Down => {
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
    match key.code {
        // Некоторые терминалы (и ConPTY) отдают управляющие байты как символы.
        KeyCode::Char('\u{3}') => {
            if app.running {
                Action::Cancel
            } else {
                Action::Quit
            }
        }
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
        KeyCode::Char('c') if ctrl => {
            if app.running {
                Action::Cancel
            } else {
                Action::Quit
            }
        }
        KeyCode::Char('d') if ctrl => Action::Quit,
        KeyCode::Char('l') if ctrl => Action::Redraw,
        KeyCode::Char('o') if ctrl => {
            app.toggle_expand();
            Action::None
        }
        KeyCode::Char('j') if ctrl => {
            app.input.push('\n');
            Action::None
        }
        KeyCode::Enter if alt => {
            app.input.push('\n');
            Action::None
        }
        KeyCode::Enter => {
            if app.running {
                if app.input.is_empty() {
                    app.note = Some(tr(app.lang, "tui.busy").to_string());
                    Action::None
                } else {
                    Action::Queue
                }
            } else {
                Action::Submit
            }
        }
        KeyCode::Esc => {
            if app.running {
                Action::Cancel
            } else {
                app.input.clear();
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
        KeyCode::Char('?') if !ctrl && !alt && app.input.is_empty() && !app.running => {
            app.show_help = true;
            Action::None
        }
        KeyCode::Char(ch) if !ctrl && !alt => {
            app.input.push(ch);
            Action::None
        }
        _ => Action::None,
    }
}

fn start_turn(
    app: &mut App,
    options: &TuiOptions,
    tx: &mpsc::UnboundedSender<UiEvent>,
    prompt: &str,
) -> Option<CancellationToken> {
    let messages = match options.session.load_messages() {
        Ok(messages) => messages,
        Err(err) => {
            app.note = Some(err.to_string());
            return None;
        }
    };
    let workdir = if options.session.info().cwd.trim().is_empty() {
        options.cwd.clone()
    } else {
        PathBuf::from(&options.session.info().cwd)
    };
    let cfg = AgentConfig {
        max_turns: options.max_turns,
        transcript_path: options.session.transcript_path(),
        initial_messages: messages,
        workdir: workdir.clone(),
        session_dir: Some(options.session.dir().to_path_buf()),
        ..AgentConfig::default()
    };
    let client = ChatClient::new(
        options.api_base.clone(),
        options.model.clone(),
        options.api_key.clone(),
    );
    let shell_cfg = ShellConfig {
        cwd: workdir,
        timeout: Duration::from_secs(120),
        ..ShellConfig::default()
    };
    let task = prompt.to_string();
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
        let _ = tx.send(UiEvent::Done(result.map_err(|err| err.to_string())));
    });
    Some(cancel)
}

#[cfg(test)]
mod tests {
    use super::*;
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
            Action::Quit
        );
        app.running = true;
        assert_eq!(
            handle_key(&mut app, key(KeyCode::Char('\u{3}'), KeyModifiers::NONE)),
            Action::Cancel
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
}
