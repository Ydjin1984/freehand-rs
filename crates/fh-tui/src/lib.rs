//! Терминальный интерфейс freehand-rs: лента веток, ввод, статус.
//!
//! Отрисовка по событиям, пакетирование стриминга, прокрутка истории,
//! отмена хода. Поведение и форматы — по docs/tui-reference.md.

mod app;
mod model;
mod render;

pub use app::{run, TuiOptions};
pub use model::{
    duration_text, group_digits, output_text, percent_text, plural_lines, App, Branch, Entry, Menu,
    MenuItem, Theme, ToolDone, ToolView, UpdateState,
};
pub use render::{render, render_at};
