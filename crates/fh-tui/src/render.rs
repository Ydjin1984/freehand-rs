//! Отрисовка TUI: шапка, лента веток, две линии, ввод, статус.

use std::time::Instant;

use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use fh_i18n::tr;

use crate::model::{
    context_bar, duration_text, output_text, percent_text, App, Branch, Entry, Theme, ToolView,
};

/// Отрисовать кадр.
pub fn render(frame: &mut Frame, app: &mut App, theme: Theme) {
    render_at(frame, app, theme, Instant::now());
}

/// Отрисовать кадр с явным временем (детерминированные снимки).
pub fn render_at(frame: &mut Frame, app: &mut App, theme: Theme, now: Instant) {
    let area = frame.area();
    let width = area.width as usize;
    let input_height = (app.input.line_count() as u16).clamp(1, 5);
    let layout = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(input_height),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .split(area);

    frame.render_widget(Paragraph::new(header(app, theme, width)), layout[0]);

    let lines = feed_lines(app, theme, width, now);
    let height = layout[1].height as usize;
    let max_scroll = lines.len().saturating_sub(height);
    app.max_scroll = max_scroll;
    if app.follow {
        app.scroll = max_scroll;
    } else {
        app.scroll = app.scroll.min(max_scroll);
    }
    let start = app.scroll;
    let visible: Vec<Line> = lines.into_iter().skip(start).take(height).collect();
    frame.render_widget(Paragraph::new(visible), layout[1]);

    frame.render_widget(Paragraph::new(rule(theme, width)), layout[2]);
    frame.render_widget(
        Paragraph::new(input_lines(app, theme, width, usize::from(input_height))),
        layout[3],
    );
    frame.render_widget(Paragraph::new(rule(theme, width)), layout[4]);
    frame.render_widget(Paragraph::new(status_line(app, theme, width)), layout[5]);

    if !app.show_help {
        let (line_index, column) = input_cursor(app, width);
        let x = layout[3].x + column as u16;
        let y = layout[3].y + line_index as u16;
        frame.set_cursor_position(Position::new(
            x.min(area.width.saturating_sub(1)),
            y.min(area.height.saturating_sub(1)),
        ));
    }

    if app.show_help {
        let popup = centered_rect(72, 60, area);
        frame.render_widget(Clear, popup);
        let lines: Vec<Line> = tr(app.lang, "tui.help")
            .lines()
            .map(|line| Line::from(line.to_string()))
            .collect();
        let block = Block::default()
            .borders(Borders::ALL)
            .title(tr(app.lang, "tui.help.title"));
        frame.render_widget(Paragraph::new(lines).block(block), popup);
    }
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::vertical([
        Constraint::Percentage((100 - percent_y) / 2),
        Constraint::Percentage(percent_y),
        Constraint::Percentage((100 - percent_y) / 2),
    ])
    .split(area);
    let horizontal = Layout::horizontal([
        Constraint::Percentage((100 - percent_x) / 2),
        Constraint::Percentage(percent_x),
        Constraint::Percentage((100 - percent_x) / 2),
    ])
    .split(vertical[1]);
    horizontal[1]
}

fn extra(theme: Theme, color: Color) -> Style {
    if theme.color {
        Style::new().fg(color)
    } else {
        Style::new()
    }
}

fn dim(theme: Theme) -> Style {
    extra(theme, Color::DarkGray)
}

fn bold(_theme: Theme) -> Style {
    Style::new().add_modifier(Modifier::BOLD)
}

fn rule(theme: Theme, width: usize) -> Line<'static> {
    let text = if theme.ascii {
        "-".repeat(width)
    } else {
        "─".repeat(width)
    };
    Line::from(Span::styled(text, dim(theme)))
}

fn width_of(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

fn truncate(text: &str, max: usize, theme: Theme) -> String {
    if max == 0 {
        return String::new();
    }
    if width_of(text) <= max {
        return text.to_string();
    }
    let ellipsis = theme.ellipsis();
    let target = max.saturating_sub(width_of(ellipsis));
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let w = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + w > target {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push_str(ellipsis);
    out
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for paragraph in text.split('\n') {
        if paragraph.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut line = String::new();
        let mut used = 0;
        for ch in paragraph.chars() {
            let w = UnicodeWidthChar::width(ch).unwrap_or(0);
            if used + w > width && !line.is_empty() {
                out.push(line);
                line = String::new();
                used = 0;
            }
            line.push(ch);
            used += w;
        }
        out.push(line);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

fn header(app: &App, theme: Theme, width: usize) -> Line<'static> {
    let name = Span::styled("FreeHand", bold(theme));
    let name_width = 8;
    if width <= name_width + 2 {
        return Line::from(name);
    }
    let rest = format!("  {}  {}  {}", app.cwd, theme.glyph("·", "*"), app.shell);
    let rest = truncate(&rest, width - name_width, theme);
    Line::from(vec![name, Span::styled(rest, dim(theme))])
}

fn status_line(app: &App, theme: Theme, width: usize) -> Line<'static> {
    let model = truncate(&app.model, width.saturating_sub(8), theme);
    let percent = app.context_percent();
    let percent_text = percent_text(percent, theme);
    let label = tr(app.lang, "tui.context");
    let fixed = width_of(label) + 1 + 1 + width_of(&percent_text);
    let cells = width
        .saturating_sub(width_of(&model))
        .saturating_sub(fixed)
        .saturating_sub(2)
        .max(3);
    let bar = context_bar(percent, cells, theme);
    let mut percent_style = dim(theme);
    if percent == Some(100) {
        percent_style = extra(theme, Color::Yellow).add_modifier(Modifier::BOLD);
    }
    let bar_style = if percent == Some(100) {
        extra(theme, Color::Yellow)
    } else {
        extra(theme, Color::Green)
    };
    let right_width = width_of(label) + 1 + width_of(&bar) + 1 + width_of(&percent_text);
    let gap = width
        .saturating_sub(width_of(&model))
        .saturating_sub(right_width);
    Line::from(vec![
        Span::styled(model, dim(theme)),
        Span::raw(" ".repeat(gap)),
        Span::styled(label, dim(theme)),
        Span::raw(" "),
        Span::styled(bar, bar_style),
        Span::raw(" "),
        Span::styled(percent_text, percent_style),
    ])
}

/// Строки ленты.
pub fn feed_lines(app: &App, theme: Theme, width: usize, now: Instant) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for (index, branch) in app.branches.iter().enumerate() {
        if index > 0 {
            out.push(Line::default());
        }
        push_prompt(&mut out, app, theme, width, branch);
        let last = branch.entries.len().saturating_sub(1);
        for (entry_index, entry) in branch.entries.iter().enumerate() {
            let close = branch.done && entry_index == last;
            match entry {
                Entry::Assistant { text, .. } => {
                    push_assistant(&mut out, app, theme, width, text, close);
                }
                Entry::Tool(tool) => {
                    push_tool(&mut out, app, theme, width, tool, close, now);
                }
                Entry::Error(message) => {
                    push_error(&mut out, app, theme, width, message, close);
                }
            }
        }
    }
    if let Some(note) = &app.note {
        for line in wrap(note, width) {
            out.push(Line::from(Span::styled(line, dim(theme))));
        }
    }
    out
}

fn mark(theme: Theme, close: bool) -> &'static str {
    if close {
        theme.glyph(crate::model::CLOSE, "\u{60}-")
    } else {
        theme.glyph(crate::model::BRANCH, "|-")
    }
}

fn pipe(theme: Theme) -> &'static str {
    theme.glyph(crate::model::PIPE, "|")
}

fn push_prompt(
    out: &mut Vec<Line<'static>>,
    app: &App,
    theme: Theme,
    width: usize,
    branch: &Branch,
) {
    let label = tr(app.lang, "tui.you");
    let text_width = width.saturating_sub(width_of(label)).max(1);
    let lines = wrap(&branch.prompt, text_width);
    for (index, line) in lines.into_iter().enumerate() {
        if index == 0 {
            out.push(Line::from(vec![
                Span::styled(label.to_string(), bold(theme)),
                Span::styled(line, bold(theme)),
            ]));
        } else {
            out.push(Line::from(vec![
                Span::raw(" ".repeat(width_of(label))),
                Span::styled(line, bold(theme)),
            ]));
        }
    }
}

fn push_assistant(
    out: &mut Vec<Line<'static>>,
    app: &App,
    theme: Theme,
    width: usize,
    text: &str,
    close: bool,
) {
    let mark = mark(theme, close);
    let pipe = pipe(theme);
    let first_prefix = format!("{mark} {}", tr(app.lang, "tui.assistant"));
    let cont_prefix = if close {
        "    ".to_string()
    } else {
        format!("{pipe}   ")
    };
    let text_width = width.saturating_sub(width_of(&first_prefix)).max(1);
    let lines = wrap(text, text_width);
    for (index, line) in lines.into_iter().enumerate() {
        if index == 0 {
            out.push(Line::from(vec![
                Span::styled(first_prefix.clone(), dim(theme)),
                Span::raw(line),
            ]));
        } else {
            out.push(Line::from(vec![
                Span::styled(cont_prefix.clone(), dim(theme)),
                Span::raw(line),
            ]));
        }
    }
    let _ = app;
}

fn push_tool(
    out: &mut Vec<Line<'static>>,
    app: &App,
    theme: Theme,
    width: usize,
    tool: &ToolView,
    close: bool,
    now: Instant,
) {
    let mark = mark(theme, close);
    let pipe = pipe(theme);
    let (symbol, style) = match &tool.done {
        None => (theme.ellipsis(), dim(theme)),
        Some(done) if done.outcome == "exited" && done.exit_code == Some(0) => {
            ("+", extra(theme, Color::Green))
        }
        Some(_) => ("!", extra(theme, Color::Red)),
    };
    let suffix = tool_suffix(app, theme, tool, now);
    let prefix = format!("{mark} {symbol} shell  ");
    let available = width
        .saturating_sub(width_of(&prefix))
        .saturating_sub(width_of(&suffix));
    let command = truncate(&tool.command, available, theme);
    out.push(Line::from(vec![
        Span::styled(format!("{mark} "), dim(theme)),
        Span::styled(format!("{symbol} "), style),
        Span::styled("shell  ".to_string(), dim(theme)),
        Span::raw(command),
        Span::styled(suffix, dim(theme)),
    ]));

    let done = tool.done.as_ref();
    if tool.expanded {
        for line in tool.stdout.lines() {
            out.push(Line::from(vec![
                Span::styled(format!("{pipe}   "), dim(theme)),
                Span::raw(line.to_string()),
            ]));
        }
        for line in tool.stderr.lines() {
            out.push(Line::from(vec![
                Span::styled(format!("{pipe}   "), dim(theme)),
                Span::raw(line.to_string()),
            ]));
        }
    } else if let Some(done) = done {
        let preview = done.stderr_preview.trim_end();
        if !preview.is_empty() {
            for (index, line) in preview.lines().enumerate() {
                let text = if index == 0 {
                    format!("stderr  {line}")
                } else {
                    format!("        {line}")
                };
                out.push(Line::from(vec![
                    Span::styled(format!("{pipe}   "), dim(theme)),
                    Span::styled(text, dim(theme)),
                ]));
            }
        }
    }
}

fn tool_suffix(app: &App, theme: Theme, tool: &ToolView, now: Instant) -> String {
    let dot = theme.glyph("·", "*");
    match &tool.done {
        None => format!(
            "  {dot}  {}",
            duration_text(app.lang, now.saturating_duration_since(tool.started))
        ),
        Some(done) => {
            if done.outcome == "exited" && done.exit_code == Some(0) {
                let mut suffix = format!(
                    "  {dot}  {}  {dot}  {}",
                    duration_text(app.lang, done.duration),
                    output_text(app.lang, tool.stdout_lines())
                );
                if done.truncated {
                    suffix.push_str(&format!("  {dot}  {}", tr(app.lang, "tui.truncated")));
                }
                suffix
            } else {
                match done.outcome.as_str() {
                    "exited" => format!(
                        "  {dot}  exit {}",
                        done.exit_code
                            .map(|code| code.to_string())
                            .unwrap_or_else(|| "?".to_string())
                    ),
                    "timed_out" => format!(
                        "  {dot}  {} {}",
                        tr(app.lang, "tui.timeout"),
                        duration_text(app.lang, done.duration)
                    ),
                    "cancelled" => format!("  {dot}  {}", tr(app.lang, "tui.cancelled")),
                    "spawn_error" => format!(
                        "  {dot}  {} ({})",
                        tr(app.lang, "tui.not_started"),
                        done.reason.as_deref().unwrap_or("spawn_error")
                    ),
                    "denied" => format!(
                        "  {dot}  {} ({})",
                        tr(app.lang, "tui.denied"),
                        done.reason.as_deref().unwrap_or("denied")
                    ),
                    other => format!("  {dot}  {other}"),
                }
            }
        }
    }
}

fn push_error(
    out: &mut Vec<Line<'static>>,
    app: &App,
    theme: Theme,
    width: usize,
    message: &str,
    close: bool,
) {
    let mark = mark(theme, close);
    let prefix = format!("{mark} ! ");
    let cont = format!("{}   ", pipe(theme));
    let text_width = width.saturating_sub(width_of(&prefix)).max(1);
    let lines = wrap(message, text_width);
    for (index, line) in lines.into_iter().enumerate() {
        if index == 0 {
            out.push(Line::from(vec![
                Span::styled(format!("{mark} "), dim(theme)),
                Span::styled("! ".to_string(), extra(theme, Color::Red)),
                Span::raw(line),
            ]));
        } else {
            out.push(Line::from(vec![
                Span::styled(cont.clone(), dim(theme)),
                Span::raw(line),
            ]));
        }
    }
    let _ = app;
}

fn placeholder(lang: fh_i18n::Lang) -> &'static str {
    tr(lang, "tui.placeholder")
}

fn tail(text: &str, max: usize) -> String {
    if width_of(text) <= max {
        return text.to_string();
    }
    let mut chars: Vec<char> = text.chars().collect();
    let mut used = 0;
    let mut start = chars.len();
    while start > 0 {
        let w = UnicodeWidthChar::width(chars[start - 1]).unwrap_or(0);
        if used + w > max {
            break;
        }
        used += w;
        start -= 1;
    }
    chars.drain(..start);
    chars.into_iter().collect()
}

fn input_lines(app: &App, theme: Theme, width: usize, height: usize) -> Vec<Line<'static>> {
    let placeholder = placeholder(app.lang);
    let text = app.input.text();
    let available = width.saturating_sub(2);
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = Vec::new();
    for (index, line) in lines.iter().enumerate().take(height) {
        let prefix = if index == 0 { "> " } else { "  " };
        let (body, style) = if text.is_empty() && index == 0 {
            (truncate(placeholder, available, theme), dim(theme))
        } else if width_of(line) > available {
            (tail(line, available), Style::new())
        } else {
            (line.to_string(), Style::new())
        };
        out.push(Line::from(vec![
            Span::styled(prefix.to_string(), dim(theme)),
            Span::styled(body, style),
        ]));
    }
    while out.len() < height {
        out.push(Line::from(Span::styled(
            if out.is_empty() { "> " } else { "  " }.to_string(),
            dim(theme),
        )));
    }
    out.truncate(height);
    out
}

fn input_cursor(app: &App, width: usize) -> (usize, usize) {
    let chars = app.input.chars();
    let cursor = app.input.cursor().min(chars.len());
    let mut line = 0usize;
    let mut start = 0usize;
    for (index, ch) in chars.iter().enumerate().take(cursor) {
        if *ch == '\n' {
            line += 1;
            start = index + 1;
        }
    }
    let end = chars[start..]
        .iter()
        .position(|ch| *ch == '\n')
        .map(|offset| start + offset)
        .unwrap_or(chars.len());
    let full: String = chars[start..end].iter().collect();
    let before: String = chars[start..cursor].iter().collect();
    let available = width.saturating_sub(2);
    let offset = width_of(&full).saturating_sub(available);
    let column = 2 + width_of(&before).saturating_sub(offset);
    (line, column)
}
