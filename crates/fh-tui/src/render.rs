//! Отрисовка TUI: шапка, лента веток, две линии, ввод, статус.

use std::time::Instant;

use std::path::Path;

use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use fh_i18n::{plural_ru, tr, Lang};

use crate::model::{
    context_bar, context_counts, duration_text, output_text, overlay_bar, percent_text, App,
    Branch, CachedBranch, Entry, Theme, ToolView,
};

/// Отрисовать кадр.
pub fn render(frame: &mut Frame, app: &mut App, theme: Theme) {
    render_at(frame, app, theme, Instant::now());
}

/// Отрисовать кадр с явным временем (детерминированные снимки).
pub fn render_at(frame: &mut Frame, app: &mut App, theme: Theme, now: Instant) {
    let area = frame.area();
    let width = area.width as usize;
    let input_height = if app.search.is_some() || app.find.is_some() {
        2
    } else {
        (display_input(app).split('\n').count() as u16).clamp(1, 4)
    };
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
    app.feed_y = layout[1].y;

    let height = layout[1].height as usize;
    let (visible, _offsets, _total) = feed_window(app, theme, width, height, now);
    frame.render_widget(Paragraph::new(visible), layout[1]);

    frame.render_widget(Paragraph::new(rule(theme, width)), layout[2]);
    frame.render_widget(
        Paragraph::new(input_lines(app, theme, width, usize::from(input_height))),
        layout[3],
    );
    frame.render_widget(Paragraph::new(rule(theme, width)), layout[4]);
    frame.render_widget(
        Paragraph::new(status_line(app, theme, width, now)),
        layout[5],
    );

    if !app.show_help && app.menu.is_none() && app.search.is_none() && app.find.is_none() {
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

    if let Some(menu) = &app.menu {
        let query = app.input.text();
        let query = query.trim_start_matches('/');
        let items = menu.filtered(query);
        let height = (items.len() as u16 + 2).min(16);
        let popup = centered_rect(64, 0, area);
        let popup = Rect {
            x: popup.x,
            y: area.height.saturating_sub(height + 4),
            width: popup.width,
            height,
        };
        frame.render_widget(Clear, popup);
        let mut lines = Vec::new();
        for (index, item) in items.iter().skip(menu.offset).take(14).enumerate() {
            let absolute = menu.offset + index;
            let style = if absolute == menu.index {
                extra(theme, Color::Yellow).add_modifier(Modifier::BOLD)
            } else {
                Style::new()
            };
            lines.push(Line::from(vec![
                Span::styled(format!("/{:<18}", item.command), style),
                Span::styled(item.description.clone(), dim(theme)),
            ]));
        }
        let title = format!(
            "{}  {}/{}",
            tr(app.lang, "tui.menu.title"),
            menu.index + 1,
            items.len()
        );
        let block = Block::default().borders(Borders::ALL).title(title);
        frame.render_widget(Paragraph::new(lines).block(block), popup);
    }

    if let Some(model_menu) = &app.model_menu {
        let height = (model_menu.items.len() as u16 + 2).min(16);
        let popup = centered_rect(60, 0, area);
        let popup = Rect {
            x: popup.x,
            y: area.height.saturating_sub(height + 4),
            width: popup.width,
            height,
        };
        frame.render_widget(Clear, popup);
        let mut lines = Vec::new();
        for (index, item) in model_menu.items.iter().take(14).enumerate() {
            let style = if index == model_menu.index {
                extra(theme, Color::Yellow).add_modifier(Modifier::BOLD)
            } else {
                Style::new()
            };
            lines.push(Line::from(Span::styled(item.clone(), style)));
        }
        let title = format!(
            "{}  {}/{}",
            tr(app.lang, "tui.models.title"),
            model_menu.index + 1,
            model_menu.items.len()
        );
        let block = Block::default().borders(Borders::ALL).title(title);
        frame.render_widget(Paragraph::new(lines).block(block), popup);
    }

    if let Some(effort_menu) = &app.effort_menu {
        let height = (effort_menu.items.len() as u16 + 2).min(16);
        let popup = centered_rect(40, 0, area);
        let popup = Rect {
            x: popup.x,
            y: area.height.saturating_sub(height + 4),
            width: popup.width,
            height,
        };
        frame.render_widget(Clear, popup);
        let mut lines = Vec::new();
        for (index, (label, _)) in effort_menu.items.iter().take(14).enumerate() {
            let style = if index == effort_menu.index {
                extra(theme, Color::Yellow).add_modifier(Modifier::BOLD)
            } else {
                Style::new()
            };
            lines.push(Line::from(Span::styled(label.clone(), style)));
        }
        let title = format!(
            "{}  {}/{}",
            tr(app.lang, "tui.effort.title"),
            effort_menu.index + 1,
            effort_menu.items.len()
        );
        let block = Block::default().borders(Borders::ALL).title(title);
        frame.render_widget(Paragraph::new(lines).block(block), popup);
    }

    if let Some(file_menu) = &app.file_menu {
        let query = app
            .input
            .text()
            .rsplit('@')
            .next()
            .unwrap_or("")
            .to_lowercase();
        let items: Vec<&String> = file_menu
            .items
            .iter()
            .filter(|item| item.to_lowercase().contains(&query))
            .collect();
        let height = (items.len() as u16 + 2).min(16);
        let popup = centered_rect(70, 0, area);
        let popup = Rect {
            x: popup.x,
            y: area.height.saturating_sub(height + 4),
            width: popup.width,
            height,
        };
        frame.render_widget(Clear, popup);
        let mut lines = Vec::new();
        for (index, item) in items.iter().take(14).enumerate() {
            let style = if index == file_menu.index {
                extra(theme, Color::Yellow).add_modifier(Modifier::BOLD)
            } else {
                Style::new()
            };
            lines.push(Line::from(Span::styled((*item).clone(), style)));
        }
        let title = format!(
            "{}  {}/{}",
            tr(app.lang, "tui.files.title"),
            file_menu.index + 1,
            items.len()
        );
        let block = Block::default().borders(Borders::ALL).title(title);
        frame.render_widget(Paragraph::new(lines).block(block), popup);
    }

    if let Some(update) = &app.update {
        let width = area.width.saturating_sub(4).clamp(20, 66);
        let height = 6u16.min(area.height);
        let popup = Rect {
            x: area.x + (area.width.saturating_sub(width)) / 2,
            y: area.y + (area.height.saturating_sub(height)) / 2,
            width,
            height,
        };
        frame.render_widget(Clear, popup);
        let mut lines: Vec<Line> = Vec::new();
        if update.running {
            lines.push(Line::from(tr(app.lang, "tui.update.running").to_string()));
        } else if let Some(error) = &update.error {
            lines.push(Line::from(tr(app.lang, "tui.update.failed").to_string()));
            lines.push(Line::from(Span::styled(
                error.clone(),
                extra(theme, Color::Red),
            )));
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                tr(app.lang, "tui.update.close").to_string(),
                dim(theme),
            )));
        } else if let Some(version) = &update.version {
            lines.push(Line::from(format!(
                "{}: {version}",
                tr(app.lang, "tui.update.installed")
            )));
            lines.push(Line::from(tr(app.lang, "tui.update.restart").to_string()));
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                tr(app.lang, "tui.update.choice").to_string(),
                dim(theme),
            )));
        }
        let block = Block::default()
            .borders(Borders::ALL)
            .title(tr(app.lang, "tui.update.title"));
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

fn status_line(app: &App, theme: Theme, width: usize, now: Instant) -> Line<'static> {
    let model = truncate(&app.model, width.saturating_sub(8), theme);
    let percent = app.context_percent();
    let percent_text = percent_text(percent, theme);
    let label = tr(app.lang, "tui.context");
    // Версия и скорость — в правом краю, после шкалы контекста.
    let version = format!("  v{}", app.version);
    let speed = app
        .tokens_per_sec
        .map(|speed| format!("  {speed:.0} tok/s"))
        .unwrap_or_default();
    let fixed =
        width_of(label) + 1 + 1 + width_of(&percent_text) + width_of(&version) + width_of(&speed);
    let cells = width
        .saturating_sub(width_of(&model))
        .saturating_sub(fixed)
        .saturating_sub(2)
        .max(3);
    let bar = context_bar(percent, cells, theme);
    let counts = context_counts(app.context_used, app.context_window);
    let overlay = counts
        .as_deref()
        .and_then(|label| overlay_bar(&bar, &format!(" {label} ")));
    let mut percent_style = dim(theme);
    if percent == Some(100) {
        percent_style = extra(theme, Color::Yellow).add_modifier(Modifier::BOLD);
    }
    let bar_style = if percent == Some(100) {
        extra(theme, Color::Yellow)
    } else {
        extra(theme, Color::Green)
    };
    let cost = if app.pricing.is_some() {
        format!("${:.6}  ", app.total_cost)
    } else {
        String::new()
    };
    let mode = if app.vim {
        if app.vim_normal {
            "VIM:N "
        } else {
            "VIM:I "
        }
    } else {
        ""
    };
    let right_width = width_of(&cost)
        + width_of(mode)
        + width_of(&version)
        + width_of(&speed)
        + width_of(label)
        + 1
        + width_of(&bar)
        + 1
        + width_of(&percent_text);
    let gap = width
        .saturating_sub(width_of(&model))
        .saturating_sub(right_width);
    let mut spans = Vec::new();
    if app.running && theme.color {
        let palette = [
            Color::Cyan,
            Color::Yellow,
            Color::Magenta,
            Color::Green,
            Color::Blue,
            Color::Red,
            Color::LightCyan,
            Color::LightYellow,
        ];
        let phase = (now.duration_since(app.started).as_millis() / 120) as usize;
        for (index, ch) in model.chars().enumerate() {
            spans.push(Span::styled(
                ch.to_string(),
                Style::new()
                    .fg(palette[(index + phase) % palette.len()])
                    .add_modifier(Modifier::BOLD),
            ));
        }
    } else {
        spans.push(Span::styled(model, dim(theme)));
    }
    spans.extend([
        Span::raw(" ".repeat(gap)),
        Span::styled(cost, dim(theme)),
        Span::styled(mode, extra(theme, Color::Yellow)),
        Span::styled(label, dim(theme)),
        Span::raw(" "),
    ]);
    match overlay {
        Some((left, middle, right)) => {
            spans.push(Span::styled(left, bar_style));
            spans.push(Span::styled(middle, bold(theme)));
            spans.push(Span::styled(right, bar_style));
        }
        None => spans.push(Span::styled(bar, bar_style)),
    }
    spans.push(Span::raw(" "));
    spans.push(Span::styled(percent_text, percent_style));
    spans.push(Span::styled(version, dim(theme)));
    spans.push(Span::styled(speed, dim(theme)));
    Line::from(spans)
}

fn branch_lines(
    app: &App,
    theme: Theme,
    width: usize,
    branch: &Branch,
    now: Instant,
) -> (Vec<Line<'static>>, Vec<Option<String>>) {
    let mut out = Vec::new();
    let mut tools: Vec<Option<String>> = Vec::new();
    push_prompt(&mut out, app, theme, width, branch);
    tools.resize(out.len(), None);
    let last = branch.entries.len().saturating_sub(1);
    for (entry_index, entry) in branch.entries.iter().enumerate() {
        let close = branch.done && entry_index == last;
        let start = out.len();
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
        // Кликабельна только строка вызова, остальные — для кликов по файлам.
        tools.resize(start, None);
        if let Entry::Tool(tool) = entry {
            tools.push(Some(tool.call_id.clone()));
            tools.resize(out.len(), None);
        } else {
            tools.resize(out.len(), None);
        }
    }
    (out, tools)
}

/// Обновить кэш веток: завершённые пересобираются только при изменении.
fn refresh_cache(app: &mut App, theme: Theme, width: usize, now: Instant) {
    if app.cache_width != width {
        app.feed_cache.clear();
        app.cache_width = width;
    }
    while app.feed_cache.len() < app.branches.len() {
        app.feed_cache.push(CachedBranch {
            revision: u64::MAX,
            lines: Vec::new(),
            tools: Vec::new(),
        });
    }
    app.feed_cache.truncate(app.branches.len());
    let rebuild: Vec<usize> = app
        .branches
        .iter()
        .enumerate()
        .filter_map(|(index, branch)| {
            let running = branch
                .entries
                .iter()
                .any(|entry| matches!(entry, Entry::Tool(tool) if tool.done.is_none()));
            let cached = &app.feed_cache[index];
            if running || cached.revision != branch.revision {
                Some(index)
            } else {
                None
            }
        })
        .collect();
    for index in rebuild {
        let (lines, tools) = branch_lines(app, theme, width, &app.branches[index], now);
        app.feed_cache[index] = CachedBranch {
            revision: app.branches[index].revision,
            lines,
            tools,
        };
    }
}

/// Видимые строки ленты: собираются только для окна прокрутки.
fn feed_window(
    app: &mut App,
    theme: Theme,
    width: usize,
    height: usize,
    now: Instant,
) -> (Vec<Line<'static>>, Vec<usize>, usize) {
    refresh_cache(app, theme, width, now);
    let mut offsets = Vec::with_capacity(app.feed_cache.len());
    let mut position = 0usize;
    for (index, cached) in app.feed_cache.iter().enumerate() {
        if index > 0 {
            position += 1;
        }
        offsets.push(position);
        position += cached.lines.len();
    }
    let note_lines: Vec<Line> = match &app.note {
        Some(note) => wrap(note, width)
            .into_iter()
            .map(|line| Line::from(Span::styled(line, dim(theme))))
            .collect(),
        None => Vec::new(),
    };
    let total = position + note_lines.len();
    let max_scroll = total.saturating_sub(height);
    app.max_scroll = max_scroll;
    if app.follow {
        app.scroll = max_scroll;
    } else {
        app.scroll = app.scroll.min(max_scroll);
    }
    app.branch_offsets = offsets.clone();

    let start = app.scroll;
    let end = (start + height).min(total);
    let mut out = Vec::new();
    let mut tools: Vec<Option<String>> = Vec::new();
    for (index, cached) in app.feed_cache.iter().enumerate() {
        let branch_start = offsets[index];
        if index > 0 && branch_start > 0 {
            let separator = branch_start - 1;
            if separator >= start && separator < end {
                out.push(Line::default());
                tools.push(None);
            }
        }
        let from = start.max(branch_start);
        let to = end.min(branch_start + cached.lines.len());
        if from < to {
            let range = from - branch_start..to - branch_start;
            out.extend(cached.lines[range.clone()].iter().cloned());
            if cached.tools.len() == cached.lines.len() {
                tools.extend(cached.tools[range].iter().cloned());
            } else {
                tools.resize(out.len(), None);
            }
        }
    }
    if !note_lines.is_empty() && position < end {
        let from = start.saturating_sub(position).min(note_lines.len());
        let to = (end - position).min(note_lines.len());
        if from < to {
            out.extend(note_lines[from..to].iter().cloned());
            tools.resize(out.len(), None);
        }
    }
    app.last_visible = out.iter().map(plain_line).collect();
    app.feed_tools = tools;
    (out, offsets, total)
}

pub(crate) fn path_like(token: &str) -> bool {
    let token = token.trim_matches(|ch: char| {
        ch == '"'
            || ch == '\''
            || ch == '('
            || ch == ')'
            || ch == '['
            || ch == ']'
            || ch == ','
            || ch == ';'
    });
    if token.is_empty() {
        return false;
    }
    let lower = token.to_ascii_lowercase();
    let extension = lower.rsplit('.').next().unwrap_or("");
    let known = matches!(
        extension,
        "md" | "json"
            | "rs"
            | "py"
            | "png"
            | "jpg"
            | "jpeg"
            | "webp"
            | "gif"
            | "pdf"
            | "zip"
            | "toml"
            | "yaml"
            | "yml"
            | "txt"
            | "js"
            | "ts"
            | "html"
            | "css"
            | "exe"
            | "dll"
            | "log"
            | "csv"
    );
    let has_separator = token.starts_with("C:\\")
        || token.starts_with("D:\\")
        || token.starts_with("\\\\")
        || token.starts_with('/')
        || token.starts_with("./")
        || token.starts_with("../")
        || token.contains('\\')
        || token.contains('/');
    if !has_separator {
        return known && token.contains('.') && token.len() > 3;
    }
    known || extension.len() > 1
}

fn styled_text(text: &str, theme: Theme) -> Line<'static> {
    let mut spans = Vec::new();
    for (index, token) in text.split(' ').enumerate() {
        if index > 0 {
            spans.push(Span::raw(" ".to_string()));
        }
        if path_like(token) {
            let style = if theme.color {
                Style::new()
                    .fg(Color::LightCyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::new().add_modifier(Modifier::BOLD)
            };
            spans.push(Span::styled(token.to_string(), style));
        } else {
            spans.push(Span::raw(token.to_string()));
        }
    }
    Line::from(spans)
}

fn plain_line(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect::<String>()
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
            let mut spans = vec![Span::styled(
                label.to_string(),
                extra(theme, Color::Yellow).add_modifier(Modifier::BOLD),
            )];
            spans.extend(styled_text(&line, theme).spans);
            out.push(Line::from(spans));
        } else {
            let mut spans = vec![Span::raw(" ".repeat(width_of(label)))];
            spans.extend(styled_text(&line, theme).spans);
            out.push(Line::from(spans));
        }
    }
}

fn flush_plain(out: &mut Vec<Span<'static>>, text: &mut String, style: Style, theme: Theme) {
    if text.is_empty() {
        return;
    }
    for part in text.split_inclusive(|ch: char| ch.is_whitespace()) {
        let word = part.trim_end();
        if word.is_empty() {
            out.push(Span::styled(part.to_string(), style));
        } else if path_like(word) {
            out.push(Span::styled(word.to_string(), path_style(theme)));
            let tail = &part[word.len()..];
            if !tail.is_empty() {
                out.push(Span::styled(tail.to_string(), style));
            }
        } else {
            out.push(Span::styled(part.to_string(), style));
        }
    }
    text.clear();
}

fn path_style(theme: Theme) -> Style {
    if theme.color {
        Style::new()
            .fg(Color::LightCyan)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::new().add_modifier(Modifier::BOLD)
    }
}

fn inline_spans(text: &str, base: Style, theme: Theme) -> Vec<Span<'static>> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut index = 0usize;
    while index < chars.len() {
        let rest = &chars[index..];
        if chars[index] == '\\' && index + 1 < chars.len() {
            plain.push(chars[index + 1]);
            index += 2;
            continue;
        }
        if chars[index] == '`' {
            if let Some(end) = rest.iter().skip(1).position(|ch| *ch == '`') {
                flush_plain(&mut out, &mut plain, base, theme);
                let code: String = rest[1..1 + end].iter().collect();
                let style = if theme.color {
                    Style::new().fg(Color::Yellow)
                } else {
                    base.add_modifier(Modifier::BOLD)
                };
                out.push(Span::styled(code, style));
                index += end + 2;
                continue;
            }
        }
        if rest.starts_with(&['*', '*']) {
            if let Some(end) = find_pair(&rest[2..], '*', '*') {
                flush_plain(&mut out, &mut plain, base, theme);
                let inner: String = rest[2..2 + end].iter().collect();
                out.push(Span::styled(inner, base.add_modifier(Modifier::BOLD)));
                index += end + 4;
                continue;
            }
        }
        if rest.starts_with(&['_', '_']) {
            if let Some(end) = find_pair(&rest[2..], '_', '_') {
                flush_plain(&mut out, &mut plain, base, theme);
                let inner: String = rest[2..2 + end].iter().collect();
                out.push(Span::styled(inner, base.add_modifier(Modifier::BOLD)));
                index += end + 4;
                continue;
            }
        }
        if chars[index] == '*' {
            if let Some(end) = rest[1..].iter().position(|ch| *ch == '*') {
                flush_plain(&mut out, &mut plain, base, theme);
                let inner: String = rest[1..1 + end].iter().collect();
                out.push(Span::styled(inner, base.add_modifier(Modifier::ITALIC)));
                index += end + 2;
                continue;
            }
        }
        if chars[index] == '[' {
            if let Some(close) = rest.iter().position(|ch| *ch == ']') {
                if rest.get(close + 1) == Some(&'(') {
                    if let Some(end) = rest[close + 2..].iter().position(|ch| *ch == ')') {
                        flush_plain(&mut out, &mut plain, base, theme);
                        let label: String = rest[1..close].iter().collect();
                        let style = if theme.color {
                            Style::new()
                                .fg(Color::LightBlue)
                                .add_modifier(Modifier::UNDERLINED)
                        } else {
                            base.add_modifier(Modifier::UNDERLINED)
                        };
                        out.push(Span::styled(label, style));
                        index += close + 2 + end + 1;
                        continue;
                    }
                }
            }
        }
        plain.push(chars[index]);
        index += 1;
    }
    flush_plain(&mut out, &mut plain, base, theme);
    out
}

fn find_pair(chars: &[char], first: char, second: char) -> Option<usize> {
    let mut index = 0usize;
    while index + 1 < chars.len() {
        if chars[index] == first && chars[index + 1] == second {
            return Some(index);
        }
        index += 1;
    }
    None
}

fn wrap_spans(spans: Vec<Span<'static>>, width: usize) -> Vec<Line<'static>> {
    if width == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut line_spans: Vec<Span> = Vec::new();
    let mut text = String::new();
    let mut style = Style::new();
    let mut used = 0usize;
    let mut has_content = false;

    fn flush_text(line_spans: &mut Vec<Span>, text: &mut String, style: Style) {
        if !text.is_empty() {
            line_spans.push(Span::styled(std::mem::take(text), style));
        }
    }
    for span in spans {
        let span_style = span.style;
        for ch in span.content.chars() {
            let w = UnicodeWidthChar::width(ch).unwrap_or(0);
            if used + w > width && has_content {
                flush_text(&mut line_spans, &mut text, style);
                lines.push(Line::from(std::mem::take(&mut line_spans)));
                used = 0;
            }
            if span_style != style {
                flush_text(&mut line_spans, &mut text, style);
                style = span_style;
            }
            text.push(ch);
            used += w;
            has_content = true;
        }
    }
    flush_text(&mut line_spans, &mut text, style);
    if !line_spans.is_empty() {
        lines.push(Line::from(line_spans));
    }
    if lines.is_empty() {
        lines.push(Line::default());
    }
    lines
}

const FENCE: &str = "```";

/// Выравнивание колонки таблицы.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Align {
    Left,
    Center,
    Right,
}

/// Ячейки строки таблицы без обрамляющих `|`.
fn table_cells(line: &str) -> Vec<String> {
    let mut text = line.trim();
    if let Some(rest) = text.strip_prefix('|') {
        text = rest;
    }
    if let Some(rest) = text.strip_suffix('|') {
        text = rest;
    }
    text.split('|')
        .map(|cell| cell.trim().to_string())
        .collect()
}

/// Разделитель шапки таблицы: `|---|:--:|` → выравнивания колонок.
fn table_separator(line: &str) -> Option<Vec<Align>> {
    let trimmed = line.trim();
    if !trimmed.contains('-') || !trimmed.contains('|') {
        return None;
    }
    let cells = table_cells(trimmed);
    if cells.is_empty() {
        return None;
    }
    let mut aligns = Vec::with_capacity(cells.len());
    for cell in cells {
        if cell.is_empty() || !cell.contains('-') || !cell.chars().all(|ch| ch == '-' || ch == ':')
        {
            return None;
        }
        let left = cell.starts_with(':');
        let right = cell.ends_with(':');
        aligns.push(match (left, right) {
            (true, true) => Align::Center,
            (false, true) => Align::Right,
            _ => Align::Left,
        });
    }
    Some(aligns)
}

/// Таблица с позиции `index`: шапка, выравнивания, строки и номер следующей строки.
#[allow(clippy::type_complexity)]
fn parse_table(
    lines: &[&str],
    index: usize,
) -> Option<(Vec<String>, Vec<Align>, Vec<Vec<String>>, usize)> {
    let header_line = lines.get(index)?;
    if !header_line.contains('|') {
        return None;
    }
    let header = table_cells(header_line);
    if header.len() < 2 {
        return None;
    }
    let aligns = table_separator(lines.get(index + 1)?)?;
    if aligns.len() != header.len() {
        return None;
    }
    let mut rows = Vec::new();
    let mut next = index + 2;
    while let Some(line) = lines.get(next) {
        if line.trim().is_empty() || !line.contains('|') {
            break;
        }
        let cells = table_cells(line);
        if cells.len() != header.len() {
            break;
        }
        rows.push(cells);
        next += 1;
    }
    Some((header, aligns, rows, next))
}

/// Убрать простое inline-оформление из ячейки.
fn strip_inline(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '`' => {}
            '*' => {
                while chars.peek() == Some(&'*') {
                    chars.next();
                }
            }
            '[' => {
                let mut label = String::new();
                let mut closed = false;
                for next in chars.by_ref() {
                    if next == ']' {
                        closed = true;
                        break;
                    }
                    label.push(next);
                }
                if closed && chars.peek() == Some(&'(') {
                    let mut depth = 0usize;
                    for next in chars.by_ref() {
                        match next {
                            '(' => depth += 1,
                            ')' => {
                                depth = depth.saturating_sub(1);
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                    out.push_str(&label);
                } else {
                    out.push('[');
                    out.push_str(&label);
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// Ячейка по ширине колонки: обрезка и выравнивание.
fn fit_cell(text: &str, width: usize, align: Align, theme: Theme) -> String {
    let plain = strip_inline(text);
    let text = truncate(&plain, width, theme);
    let pad = width.saturating_sub(width_of(&text));
    match align {
        Align::Left => format!("{text}{}", " ".repeat(pad)),
        Align::Right => format!("{}{text}", " ".repeat(pad)),
        Align::Center => {
            let left = pad / 2;
            format!("{}{text}{}", " ".repeat(left), " ".repeat(pad - left))
        }
    }
}

/// Отрисовать таблицу рамками; при нехватке ширины колонки сужаются.
fn push_table(
    out: &mut Vec<Line<'static>>,
    header: &[String],
    aligns: &[Align],
    rows: &[Vec<String>],
    width: usize,
    theme: Theme,
) {
    let columns = aligns.len();
    if columns == 0 {
        return;
    }
    let mut widths = vec![3usize; columns];
    for (index, cell) in header.iter().enumerate().take(columns) {
        widths[index] = widths[index].max(width_of(&strip_inline(cell)));
    }
    for row in rows {
        for (index, cell) in row.iter().enumerate().take(columns) {
            widths[index] = widths[index].max(width_of(&strip_inline(cell)));
        }
    }
    let total = |widths: &[usize]| widths.iter().sum::<usize>() + 3 * columns + 1;
    while total(&widths) > width && widths.iter().any(|column| *column > 3) {
        let mut widest = 0;
        for (index, column) in widths.iter().enumerate() {
            if *column > widths[widest] {
                widest = index;
            }
        }
        widths[widest] -= 1;
    }
    let (tl, tm, tr, ml, mm, mr, bl, bm, br, vertical, horizontal) = if theme.ascii {
        ("+", "+", "+", "+", "+", "+", "+", "+", "+", "|", "-")
    } else {
        ("┌", "┬", "┐", "├", "┼", "┤", "└", "┴", "┘", "│", "─")
    };
    let border = |left: &str, middle: &str, right: &str| {
        let mut text = String::from(left);
        for (index, column) in widths.iter().enumerate() {
            if index > 0 {
                text.push_str(middle);
            }
            text.push_str(&horizontal.repeat(column + 2));
        }
        text.push_str(right);
        Line::from(Span::styled(text, dim(theme)))
    };
    let row_line = |cells: &[String], strong: bool| {
        let mut spans = vec![Span::styled(vertical.to_string(), dim(theme))];
        for (index, column) in widths.iter().enumerate() {
            let raw = cells.get(index).map(String::as_str).unwrap_or("");
            let align = aligns.get(index).copied().unwrap_or(Align::Left);
            let text = fit_cell(raw, *column, align, theme);
            let style = if strong { bold(theme) } else { Style::new() };
            spans.push(Span::styled(format!(" {text} "), style));
            spans.push(Span::styled(vertical.to_string(), dim(theme)));
        }
        Line::from(spans)
    };
    out.push(border(tl, tm, tr));
    out.push(row_line(header, true));
    if !rows.is_empty() {
        out.push(border(ml, mm, mr));
        for row in rows {
            out.push(row_line(row, false));
        }
    }
    out.push(border(bl, bm, br));
}

/// Markdown с поддержкой таблиц: таблицы рисуются рамками, остальное — как раньше.
fn markdown_lines(text: &str, width: usize, theme: Theme) -> Vec<Line<'static>> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = Vec::new();
    let mut chunk: Vec<&str> = Vec::new();
    let mut index = 0;
    let mut code = false;
    while index < lines.len() {
        let raw = lines[index];
        if raw.trim_start().starts_with(FENCE) {
            code = !code;
            chunk.push(raw);
            index += 1;
            continue;
        }
        if !code {
            if let Some((header, aligns, rows, next)) = parse_table(&lines, index) {
                if !chunk.is_empty() {
                    out.extend(markdown_text_lines(&chunk.join("\n"), width, theme));
                    chunk.clear();
                }
                push_table(&mut out, &header, &aligns, &rows, width, theme);
                index = next;
                continue;
            }
        }
        chunk.push(raw);
        index += 1;
    }
    if !chunk.is_empty() {
        out.extend(markdown_text_lines(&chunk.join("\n"), width, theme));
    }
    if out.is_empty() {
        out.push(Line::default());
    }
    out
}

fn markdown_text_lines(text: &str, width: usize, theme: Theme) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    let mut code = false;
    let code_style = if theme.color {
        Style::new().fg(Color::LightGreen)
    } else {
        Style::new().add_modifier(Modifier::DIM)
    };
    for raw in text.split('\n') {
        let trimmed = raw.trim_start();
        if code {
            if trimmed.starts_with(FENCE) {
                code = false;
                continue;
            }
            // Схемы и ASCII-графика сохраняют выравнивание: строки не переносим.
            out.push(Line::from(vec![
                Span::styled("  ".to_string(), code_style),
                Span::styled(raw.to_string(), code_style),
            ]));
            continue;
        }
        if trimmed.starts_with(FENCE) {
            code = true;
            continue;
        }
        if trimmed.is_empty() {
            out.push(Line::default());
            continue;
        }
        let level = trimmed.chars().take_while(|ch| *ch == '#').count();
        if level > 0 && trimmed.chars().nth(level) == Some(' ') {
            let content = trimmed[level + 1..].trim_start();
            let (marker, color) = match level {
                1 => ("■ ", Color::LightCyan),
                2 => ("▪ ", Color::Cyan),
                _ => ("› ", Color::LightBlue),
            };
            let marker = if theme.ascii {
                match level {
                    1 => "# ",
                    2 => "## ",
                    _ => "### ",
                }
            } else {
                marker
            };
            let base = if theme.color {
                Style::new().fg(color).add_modifier(Modifier::BOLD)
            } else {
                Style::new().add_modifier(Modifier::BOLD)
            };
            let body_width = width.saturating_sub(width_of(marker)).max(1);
            for (index, line) in wrap_spans(inline_spans(content, base, theme), body_width)
                .into_iter()
                .enumerate()
            {
                let prefix = if index == 0 { marker } else { "  " };
                let mut spans = vec![Span::styled(prefix.to_string(), base)];
                spans.extend(line.spans);
                out.push(Line::from(spans));
            }
            continue;
        }
        if is_rule(trimmed) {
            let rule = if theme.ascii {
                "-".repeat(width)
            } else {
                "─".repeat(width)
            };
            out.push(Line::from(Span::styled(rule, dim(theme))));
            continue;
        }
        if trimmed.starts_with('>') {
            let content = trimmed.trim_start_matches('>').trim_start();
            let prefix = if theme.ascii { "| " } else { "│ " };
            let body_width = width.saturating_sub(2).max(1);
            let base = dim(theme).add_modifier(Modifier::ITALIC);
            for (index, line) in wrap_spans(inline_spans(content, base, theme), body_width)
                .into_iter()
                .enumerate()
            {
                let prefix = if index == 0 { prefix } else { "  " };
                let mut spans = vec![Span::styled(prefix.to_string(), base)];
                spans.extend(line.spans);
                out.push(Line::from(spans));
            }
            continue;
        }
        if let Some((prefix, content)) = list_item(raw) {
            let indent = raw.len().saturating_sub(trimmed.len());
            let prefix_width = width_of(&prefix) + indent;
            let body_width = width.saturating_sub(prefix_width).max(1);
            for (index, line) in wrap_spans(inline_spans(&content, Style::new(), theme), body_width)
                .into_iter()
                .enumerate()
            {
                let mut spans = vec![Span::raw(" ".repeat(indent))];
                if index == 0 {
                    spans.push(Span::styled(prefix.clone(), extra(theme, Color::Yellow)));
                } else {
                    spans.push(Span::raw(" ".repeat(width_of(&prefix))));
                }
                spans.extend(line.spans);
                out.push(Line::from(spans));
            }
            continue;
        }
        out.extend(wrap_spans(inline_spans(raw, Style::new(), theme), width));
    }
    if out.is_empty() {
        out.push(Line::default());
    }
    out
}

fn is_rule(text: &str) -> bool {
    let text = text.trim();
    text.len() >= 3
        && (text.chars().all(|ch| ch == '-')
            || text.chars().all(|ch| ch == '*')
            || text.chars().all(|ch| ch == '_'))
}

fn list_item(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim_start();
    for marker in ["- ", "* ", "+ "] {
        if let Some(content) = trimmed.strip_prefix(marker) {
            let bullet = if marker == "- " { "• " } else { marker };
            return Some((bullet.to_string(), content.to_string()));
        }
    }
    let digits: String = trimmed
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect();
    if !digits.is_empty() {
        let rest = &trimmed[digits.len()..];
        if let Some(content) = rest.strip_prefix(". ") {
            return Some((format!("{digits}. "), content.to_string()));
        }
    }
    None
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
    let lines: Vec<&str> = text.split('\n').collect();
    let first = lines
        .iter()
        .position(|line| !line.trim().is_empty())
        .unwrap_or(0);
    // Таблица и блок кода начинаются с новой строки, а не после подписи.
    let own_line = parse_table(&lines, first).is_some()
        || lines
            .get(first)
            .map(|line| line.trim_start().starts_with(FENCE))
            .unwrap_or(false);
    let mut index = 0;
    if own_line {
        out.push(Line::from(Span::styled(
            first_prefix.clone(),
            extra(theme, Color::Cyan),
        )));
        index = 1;
    }
    for line in markdown_lines(text, text_width, theme) {
        let mut spans = vec![if index == 0 {
            Span::styled(first_prefix.clone(), extra(theme, Color::Cyan))
        } else {
            Span::styled(cont_prefix.clone(), dim(theme))
        }];
        spans.extend(line.spans);
        out.push(Line::from(spans));
        index += 1;
    }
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
    let failed = matches!(
        &tool.done,
        Some(done) if !(done.outcome == "exited" && done.exit_code == Some(0))
    );
    let suffix_style = if failed {
        extra(theme, Color::Red)
    } else {
        dim(theme)
    };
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
        Span::styled(suffix, suffix_style),
    ]));

    let done = tool.done.as_ref();
    if tool.expanded {
        // Полная команда: в свёрнутом виде она обрезана до ширины строки.
        if width_of(&tool.command) > available {
            for line in wrap(&tool.command, width.saturating_sub(width_of(pipe) + 3)) {
                out.push(Line::from(vec![
                    Span::styled(format!("{pipe}   "), dim(theme)),
                    Span::raw(line),
                ]));
            }
        }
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
                    "  {dot}  {}  {dot}  {}  {dot}  {}",
                    tr(app.lang, "tui.ok"),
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

fn placeholder(lang: Lang) -> &'static str {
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
    if let Some(find) = &app.find {
        let available = width.saturating_sub(2);
        let label = tr(app.lang, "tui.find");
        let first = format!("{label}: {}", find.query);
        let second = match app.find_match_text() {
            Some(text) => text,
            None if find.query.is_empty() => tr(app.lang, "tui.find.prompt").to_string(),
            None => tr(app.lang, "tui.find.none").to_string(),
        };
        return vec![
            Line::from(vec![
                Span::styled("> ".to_string(), dim(theme)),
                Span::styled(truncate(&first, available, theme), Style::new()),
            ]),
            Line::from(vec![
                Span::styled("  ".to_string(), dim(theme)),
                Span::styled(truncate(&second, available, theme), dim(theme)),
            ]),
        ];
    }
    if let Some(search) = &app.search {
        let available = width.saturating_sub(2);
        let label = tr(app.lang, "tui.search");
        let first = format!("{label}: {}", search.query);
        let second = match app.search_match() {
            Some(text) => text.to_string(),
            None => tr(app.lang, "tui.search.none").to_string(),
        };
        return vec![
            Line::from(vec![
                Span::styled("> ".to_string(), dim(theme)),
                Span::styled(truncate(&first, available, theme), Style::new()),
            ]),
            Line::from(vec![
                Span::styled("  ".to_string(), dim(theme)),
                Span::styled(truncate(&second, available, theme), dim(theme)),
            ]),
        ];
    }
    let placeholder = placeholder(app.lang);
    let text = display_input(app);
    let available = width.saturating_sub(2);
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = Vec::new();
    for (index, line) in lines.iter().enumerate().take(height) {
        let prefix = if index == 0 { "> " } else { "  " };
        let body = if text.is_empty() && index == 0 {
            Line::from(Span::styled(
                truncate(placeholder, available, theme),
                dim(theme),
            ))
        } else if width_of(line) > available {
            styled_text(&tail(line, available), theme)
        } else {
            styled_text(line, theme)
        };
        let mut spans = vec![Span::styled(prefix.to_string(), dim(theme))];
        spans.extend(body.spans);
        out.push(Line::from(spans));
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

fn display_input(app: &App) -> String {
    let text = app.input.text();
    if let Some(lines) = app.pasted_lines {
        let suffix = if app.lang == Lang::Ru {
            plural_ru(lines as i64, "строка", "строки", "строк")
        } else {
            "lines"
        };
        return format!("[вставлено {lines} {suffix}]");
    }
    let mut out_lines = Vec::new();
    for line in text.split('\n') {
        let mut out = Vec::new();
        for token in shell_tokens(line) {
            let raw = token.trim_matches('"').trim_matches('\'');
            if path_like(raw) {
                if let Some(name) = Path::new(raw).file_name() {
                    out.push(name.to_string_lossy().to_string());
                    continue;
                }
            }
            out.push(token);
        }
        out_lines.push(out.join(" "));
    }
    out_lines.join("\n")
}

fn shell_tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    for ch in text.chars() {
        if let Some(active) = quote {
            current.push(ch);
            if ch == active {
                quote = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            current.push(ch);
        } else if ch.is_whitespace() {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn input_cursor(app: &App, width: usize) -> (usize, usize) {
    let displayed = display_input(app);
    if displayed != app.input.text() {
        let lines = displayed.lines().count().max(1);
        let last = displayed.lines().last().unwrap_or("");
        return (lines - 1, 2 + width_of(last).min(width.saturating_sub(2)));
    }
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
