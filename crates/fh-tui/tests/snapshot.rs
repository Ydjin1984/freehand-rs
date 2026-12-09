//! Снимки TUI: компоновка, ветки, форматы, ширины, языки, ASCII.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use fh_core::Event;
use fh_i18n::Lang;
use fh_tui::{render_at, App, Theme};
use ratatui::backend::TestBackend;
use ratatui::Terminal;

/// Версия в статусной строке фиксирована: снимок не должен ломаться с каждым релизом.
fn fixed(app: App) -> App {
    let mut app = app;
    app.version = "1.2.1".to_string();
    app
}

fn sample(lang: Lang) -> App {
    let mut app = fixed(App::new(lang, "Kibborg_Flash_v5.7", "D:\\FreeHand_Rust"));
    // Версия в статусной строке зафиксирована: снимок не должен ломаться с каждым релизом.
    app.version = "1.2.1".to_string();
    app.context_used = Some(330_000);
    app.context_window = Some(1_000_000);

    let step = if lang == Lang::Ru {
        "Сначала посмотрю каталог."
    } else {
        "Let me look at the folder first."
    };
    let answer = if lang == Lang::Ru {
        "Файл создан."
    } else {
        "The file is created."
    };

    app.begin(if lang == Lang::Ru {
        "создай note.txt и покажи содержимое"
    } else {
        "create note.txt and show its contents"
    });
    app.on_event(&Event::TurnStarted { turn_id: 1 });
    app.on_event(&Event::Text {
        turn_id: 1,
        delta: step.to_string(),
    });
    app.on_event(&Event::ToolStarted {
        turn_id: 1,
        call_id: "call_1".to_string(),
        name: "shell".to_string(),
        command: "Get-ChildItem".to_string(),
    });
    app.on_output("call_1", "a\nb\nc\nd\n", "");
    app.on_event(&Event::ToolFinished {
        turn_id: 1,
        call_id: "call_1".to_string(),
        outcome: "exited".to_string(),
        reason: None,
        exit_code: Some(0),
        duration_ms: 200,
        stdout_bytes: 8,
        stderr_bytes: 0,
        truncated: false,
        stderr_preview: String::new(),
    });
    app.on_event(&Event::TurnFinished { turn_id: 1 });
    app.on_event(&Event::TurnStarted { turn_id: 2 });
    app.on_event(&Event::Text {
        turn_id: 2,
        delta: answer.to_string(),
    });
    app.on_event(&Event::TurnFinished { turn_id: 2 });
    app.on_event(&Event::Result {
        text: answer.to_string(),
        turns: 2,
    });
    app.finish(Ok(answer.to_string()));

    app.begin(if lang == Lang::Ru {
        "проверь процесс INPA"
    } else {
        "check the INPA process"
    });
    app.on_event(&Event::TurnStarted { turn_id: 1 });
    app.on_event(&Event::Text {
        turn_id: 1,
        delta: if lang == Lang::Ru {
            "Проверяю.".to_string()
        } else {
            "Checking.".to_string()
        },
    });
    app.on_event(&Event::ToolStarted {
        turn_id: 1,
        call_id: "call_2".to_string(),
        name: "shell".to_string(),
        command: "Get-Process -Name INPA".to_string(),
    });
    app.on_output("call_2", "", "NoProcessFoundForGivenName\nsecond line\n");
    app.on_event(&Event::ToolFinished {
        turn_id: 1,
        call_id: "call_2".to_string(),
        outcome: "exited".to_string(),
        reason: None,
        exit_code: Some(2),
        duration_ms: 350,
        stdout_bytes: 0,
        stderr_bytes: 48,
        truncated: false,
        stderr_preview: "NoProcessFoundForGivenName\nsecond line".to_string(),
    });
    app.on_event(&Event::TurnFinished { turn_id: 1 });
    app.on_event(&Event::Result {
        text: if lang == Lang::Ru {
            "Процесс не найден.".to_string()
        } else {
            "No such process.".to_string()
        },
        turns: 1,
    });
    app.finish(Ok(String::new()));
    app
}

fn render_text(app: &mut App, width: u16, height: u16, theme: Theme) -> String {
    render_text_at(app, width, height, theme, Instant::now())
}

fn render_text_at(app: &mut App, width: u16, height: u16, theme: Theme, now: Instant) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("терминал");
    terminal
        .draw(|frame| render_at(frame, app, theme, now))
        .expect("кадр");
    let buffer = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..height {
        let mut line = String::new();
        for x in 0..width {
            line.push_str(buffer[(x, y)].symbol());
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out.trim_end().to_string() + "\n"
}

fn check(name: &str, text: &str) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("snapshots");
    let path = dir.join(format!("{name}.txt"));
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::create_dir_all(&dir).expect("каталог снимков");
        std::fs::write(&path, text).expect("запись снимка");
        return;
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(text, expected, "снимок {name} не совпал");
}

#[test]
fn update_modal_asks_to_restart() {
    let mut app = sample(Lang::Ru);
    app.update = Some(fh_tui::UpdateState {
        running: false,
        version: Some("1.3.0".to_string()),
        dir: None,
        error: None,
    });
    let text = render_text(&mut app, 100, 24, Theme::default());
    assert!(text.contains("Перезагрузить харнес?"), "{text}");
    assert!(text.contains("Установлена версия: 1.3.0"), "{text}");
    assert!(text.contains("Enter — да, Esc — нет"), "{text}");
}

#[test]
fn layout_120_ru() {
    let mut app = sample(Lang::Ru);
    check(
        "layout_120_ru",
        &render_text(&mut app, 120, 24, Theme::default()),
    );
}

#[test]
fn width_80_ru() {
    let mut app = sample(Lang::Ru);
    check(
        "width_80_ru",
        &render_text(&mut app, 80, 24, Theme::default()),
    );
}

#[test]
fn width_160_ru() {
    let mut app = sample(Lang::Ru);
    check(
        "width_160_ru",
        &render_text(&mut app, 160, 24, Theme::default()),
    );
}

#[test]
fn expanded_call_shows_full_command() {
    let mut app = fixed(App::new(Lang::Ru, "m", "D:\\work"));
    app.begin("покажи каталог");
    app.on_event(&Event::TurnStarted { turn_id: 1 });
    app.on_event(&Event::ToolStarted {
        turn_id: 1,
        call_id: "call_1".to_string(),
        name: "shell".to_string(),
        command: "Get-ChildItem \"C:\\Users\\User\\Desktop\\MEVD17x\" -Recurse | Select-Object FullName, Length | Sort-Object Length -Descending".to_string(),
    });
    app.on_output("call_1", "a\nb\n", "");
    app.on_event(&Event::ToolFinished {
        turn_id: 1,
        call_id: "call_1".to_string(),
        outcome: "exited".to_string(),
        reason: None,
        exit_code: Some(0),
        duration_ms: 120,
        stdout_bytes: 4,
        stderr_bytes: 0,
        truncated: false,
        stderr_preview: String::new(),
    });
    let folded = render_text(&mut app, 100, 24, Theme::default());
    app.toggle_expand();
    let expanded = render_text(&mut app, 100, 24, Theme::default());
    assert!(
        !folded.contains("-Descending"),
        "свёрнутая команда должна быть обрезана"
    );
    assert!(
        expanded.contains("-Descending"),
        "раскрытая команда должна быть видна целиком"
    );
    assert!(
        expanded.matches('│').count() > folded.matches('│').count(),
        "раскрытие добавляет строки вывода"
    );
    check("expanded_call", &expanded);
}

#[test]
fn markdown_table_and_diagram() {
    let text = r#"| Файл | Размер | Что это |
|:-----|-------:|:--------|
| `Smart Money.pine` | 45 КБ | Индикатор по SMC |
| `PineScript6.mdc` | 21 КБ | Гайд |

```text
┌──────────────┬────────┐
│ Команда      │ Статус │
└──────────────┴────────┘
```"#;
    let mut app = fixed(App::new(Lang::Ru, "m", "D:\\work"));
    app.begin("покажи таблицу");
    app.on_event(&Event::TurnStarted { turn_id: 1 });
    app.on_event(&Event::Text {
        turn_id: 1,
        delta: text.to_string(),
    });
    app.finish(Ok(String::new()));
    check(
        "markdown_table",
        &render_text(&mut app, 100, 24, Theme::default()),
    );
}

#[test]
fn layout_120_en() {
    let mut app = sample(Lang::En);
    check(
        "layout_120_en",
        &render_text(&mut app, 120, 24, Theme::default()),
    );
}

#[test]
fn ascii_and_no_color() {
    let mut app = sample(Lang::Ru);
    let theme = Theme {
        color: false,
        ascii: true,
    };
    check("ascii_no_color", &render_text(&mut app, 120, 24, theme));
}

#[test]
fn context_scale_modes() {
    for (name, used) in [("context_zero", Some(0)), ("context_full", Some(1_000_000))] {
        let mut app = fixed(App::new(Lang::Ru, "model", "D:\\work"));
        app.context_used = used;
        app.context_window = Some(1_000_000);
        check(name, &render_text(&mut app, 120, 8, Theme::default()));
    }
    let mut app = fixed(App::new(Lang::Ru, "model", "D:\\work"));
    check(
        "context_unknown",
        &render_text(&mut app, 120, 8, Theme::default()),
    );
}

#[test]
fn output_does_not_steal_focus() {
    let mut app = fixed(App::new(Lang::Ru, "model", "D:\\work"));
    app.input.insert_str("черновик");
    app.begin("запрос");
    app.on_event(&Event::ToolStarted {
        turn_id: 1,
        call_id: "c1".to_string(),
        name: "shell".to_string(),
        command: "dir".to_string(),
    });
    app.on_output("c1", "a\nb\n", "");
    assert_eq!(app.input.text(), "черновик");
    let text = render_text(&mut app, 120, 16, Theme::default());
    assert!(text.contains("черновик"), "ввод не виден: {text}");
}

#[test]
fn line_formats() {
    let now = Instant::now();
    let mut app = fixed(App::new(Lang::Ru, "model", "D:\\work"));
    app.begin("покажи форматы");
    app.on_event(&Event::TurnStarted { turn_id: 1 });

    app.on_event(&Event::ToolStarted {
        turn_id: 1,
        call_id: "run".to_string(),
        name: "shell".to_string(),
        command: "Start-Sleep 300".to_string(),
    });
    if let Some(fh_tui::Entry::Tool(tool)) = app.branches[0].entries.last_mut() {
        tool.started = now - Duration::from_millis(400);
    }

    for (call_id, command, outcome, reason, exit_code, duration_ms, truncated) in [
        (
            "timeout",
            "Start-Sleep 300",
            "timed_out",
            Some("timeout"),
            None,
            120_000u64,
            false,
        ),
        (
            "cancel",
            "dir",
            "cancelled",
            Some("cancelled"),
            None,
            30,
            false,
        ),
        (
            "spawn",
            "no-such-program",
            "spawn_error",
            Some("job_assign_failed"),
            None,
            0,
            false,
        ),
        ("denied", "del x", "denied", Some("dry_run"), None, 0, false),
        (
            "trunc",
            "Get-Content big.log",
            "exited",
            None,
            Some(0),
            120,
            true,
        ),
    ] {
        app.on_event(&Event::ToolStarted {
            turn_id: 1,
            call_id: call_id.to_string(),
            name: "shell".to_string(),
            command: command.to_string(),
        });
        if call_id == "trunc" {
            app.on_output("trunc", "1\n2\n3\n4\n5\n", "");
        }
        app.on_event(&Event::ToolFinished {
            turn_id: 1,
            call_id: call_id.to_string(),
            outcome: outcome.to_string(),
            reason: reason.map(str::to_string),
            exit_code,
            duration_ms,
            stdout_bytes: 10,
            stderr_bytes: 0,
            truncated,
            stderr_preview: String::new(),
        });
    }
    app.on_event(&Event::TurnFinished { turn_id: 1 });
    app.on_event(&Event::Result {
        text: "готово".to_string(),
        turns: 1,
    });
    app.finish(Ok("готово".to_string()));
    check(
        "line_formats",
        &render_text_at(&mut app, 120, 40, Theme::default(), now),
    );
}

#[test]
fn scroll_position_survives_new_output() {
    let mut app = fixed(App::new(Lang::Ru, "model", "D:\\work"));
    app.begin("длинный запрос");
    for index in 0..10 {
        let call_id = format!("c{index}");
        app.on_event(&Event::ToolStarted {
            turn_id: 1,
            call_id: call_id.clone(),
            name: "shell".to_string(),
            command: format!("команда {index}"),
        });
        app.on_event(&Event::ToolFinished {
            turn_id: 1,
            call_id,
            outcome: "exited".to_string(),
            reason: None,
            exit_code: Some(0),
            duration_ms: 10,
            stdout_bytes: 0,
            stderr_bytes: 0,
            truncated: false,
            stderr_preview: String::new(),
        });
    }
    let now = Instant::now();
    let _ = render_text_at(&mut app, 80, 8, Theme::default(), now);
    app.page_up(2);
    let before = app.scroll;
    assert!(!app.follow);
    app.on_event(&Event::Text {
        turn_id: 1,
        delta: "новый вывод".to_string(),
    });
    let _ = render_text_at(&mut app, 80, 8, Theme::default(), now);
    assert_eq!(app.scroll, before, "позиция прокрутки сдвинулась");
}

#[test]
fn help_overlay() {
    let mut app = sample(Lang::Ru);
    app.show_help = true;
    check(
        "help_overlay",
        &render_text(&mut app, 120, 30, Theme::default()),
    );
}

#[test]
fn history_search() {
    let mut app = fixed(App::new(Lang::Ru, "model", "D:\\work"));
    app.remember("создай note.txt");
    app.remember("проверь процесс");
    assert!(app.search_open());
    app.search_push('п');
    app.search_push('р');
    check(
        "history_search",
        &render_text(&mut app, 120, 12, Theme::default()),
    );
}

#[test]
fn find_overlay() {
    let mut app = sample(Lang::Ru);
    let _ = render_text(&mut app, 120, 24, Theme::default());
    app.find_open();
    app.find_push('s');
    app.find_push('h');
    check(
        "find_overlay",
        &render_text(&mut app, 120, 24, Theme::default()),
    );
}

#[test]
fn input_paths_and_paste_are_collapsed() {
    let mut app = fixed(App::new(Lang::Ru, "model", "D:\\work"));
    app.input.set("C:\\Users\\lex66\\Pictures\\screenshot.png");
    check(
        "input_path",
        &render_text(&mut app, 100, 10, Theme::default()),
    );

    let mut app = fixed(App::new(Lang::Ru, "model", "D:\\work"));
    app.input.set("первая\nвторая\nтретья");
    app.pasted_lines = Some(3);
    check(
        "input_paste",
        &render_text(&mut app, 100, 10, Theme::default()),
    );

    let mut app = fixed(App::new(Lang::Ru, "model", "D:\\work"));
    app.input.set("первая\nвторая\nтретья\nчетвёртая");
    check(
        "input_multiline",
        &render_text(&mut app, 100, 12, Theme::default()),
    );
}

#[test]
fn menu_overlay() {
    let mut app = fixed(App::new(Lang::Ru, "model", "D:\\work"));
    app.input.set("/m");
    app.menu = Some(fh_tui::Menu::new(vec![
        fh_tui::MenuItem {
            command: "model".to_string(),
            description: "сменить модель".to_string(),
        },
        fh_tui::MenuItem {
            command: "mcp".to_string(),
            description: "MCP-серверы".to_string(),
        },
    ]));
    check(
        "menu_overlay",
        &render_text(&mut app, 100, 20, Theme::default()),
    );
}

#[test]
fn markdown_render() {
    let mut app = fixed(App::new(Lang::Ru, "model", "D:\\work"));
    app.begin("md");
    app.on_event(&Event::TurnStarted { turn_id: 1 });
    app.on_event(&Event::Result {
        text: "## Заголовок\n\nТекст с **жирным** и `код`.\n\n```rust\nfn main() {}\n```\n\n- первый\n- второй\n\n> цитата\n\n---\n".to_string(),
        turns: 1,
    });
    check(
        "markdown_render",
        &render_text(&mut app, 100, 24, Theme::default()),
    );
}
