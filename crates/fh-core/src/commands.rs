//! Пользовательские команды: `/name words` — это сообщение, а не действие интерфейса.
//!
//! Порт `usercommands.py`: личные файлы `~/.freehand-rs/commands/NAME.md`, проектные
//! `<repo>/.freehand/commands/NAME.md`, скиллы по имени и две встроенные команды
//! `/init` и `/review`. Текст команды уходит модели с подстановкой аргументов.

use std::path::{Path, PathBuf};

use crate::context;

/// Откуда взялась команда.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    /// Встроенная (`/init`, `/review`).
    Builtin,
    /// Файл разметки человека.
    File,
    /// Скилл: имя ведёт к его `SKILL.md`.
    Skill,
}

/// Команда, которую видит человек в меню `/`.
#[derive(Debug, Clone)]
pub struct Command {
    /// Имя без слэша.
    pub name: String,
    /// Описание для меню.
    pub description: String,
    /// Откуда взялась.
    pub kind: CommandKind,
    /// Путь файла (для команд-файлов и скиллов).
    pub path: Option<PathBuf>,
}

const BUILTIN_INIT: (&str, &str) = (
    "write an AGENTS.md for this repository",
    "Look through this repository and write an AGENTS.md at its root for coding agents that work here: \
how to set it up, build, lint and run the tests (the exact commands), how the code is laid out, and \
the conventions and rules that matter here. Keep it short and specific to this repository. If there \
is an AGENTS.md already, improve it rather than starting over.\n\n$ARGUMENTS",
);

const BUILTIN_REVIEW: (&str, &str) = (
    "review the uncommitted changes",
    "Review my uncommitted changes (`git diff` and `git diff --staged`, and new files) as a careful \
reviewer would: bugs, missed cases, and anything that does not do what it seems to mean, most \
important first, each with the file and line. Do not change any file.\n\n$ARGUMENTS",
);

/// Допустимое имя команды: `[a-z0-9][a-z0-9_-]{0,39}`.
fn valid_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 40 {
        return false;
    }
    let first = bytes[0] as char;
    if !first.is_ascii_lowercase() && !first.is_ascii_digit() {
        return false;
    }
    name.chars()
        .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-')
}

/// Корень git-репозитория вверх по дереву, если он есть.
fn git_root(start: &Path) -> Option<PathBuf> {
    let mut current = start.to_path_buf();
    loop {
        if current.join(".git").exists() {
            return Some(current);
        }
        if !current.pop() {
            return None;
        }
    }
}

/// Где искать командные файлы: сначала личные, затем проектные.
fn command_dirs(cwd: &Path, home: &Path, project: bool) -> Vec<PathBuf> {
    let mut dirs = vec![home.join("commands")];
    if project {
        let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
        let mut bases = vec![git_root(&cwd).unwrap_or_else(|| cwd.clone())];
        if !bases.contains(&cwd) {
            bases.push(cwd);
        }
        for base in bases {
            dirs.push(base.join(".freehand").join("commands"));
        }
    }
    dirs
}

/// Все команды, которые здесь доступны; имена из `taken` не перекрываются.
#[must_use]
pub fn available(cwd: &Path, home: &Path, project: bool, taken: &[&str]) -> Vec<Command> {
    let mut found: Vec<Command> = Vec::new();
    for (name, about) in [("init", BUILTIN_INIT.0), ("review", BUILTIN_REVIEW.0)] {
        found.push(Command {
            name: name.to_string(),
            description: about.to_string(),
            kind: CommandKind::Builtin,
            path: None,
        });
    }
    for (name, description, path) in context::skill_list(cwd, home, project) {
        let name = name.to_lowercase();
        if valid_name(&name) {
            let description = if description.is_empty() {
                "a skill".to_string()
            } else {
                description.chars().take(200).collect()
            };
            push(
                &mut found,
                Command {
                    name,
                    description,
                    kind: CommandKind::Skill,
                    path: Some(path),
                },
            );
        }
    }
    for root in command_dirs(cwd, home, project) {
        if !root.is_dir() {
            continue;
        }
        let mut files: Vec<PathBuf> = std::fs::read_dir(&root)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
            .collect();
        files.sort();
        for file in files {
            let Some(stem) = file.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            let name = stem.to_lowercase();
            if !valid_name(&name) {
                continue;
            }
            let Ok(bytes) = std::fs::read(&file) else {
                continue;
            };
            let text: String = String::from_utf8_lossy(&bytes)
                .chars()
                .take(20000)
                .collect();
            let description = context::front_matter(&text)
                .get("description")
                .map(|value| value.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| first_line(&text));
            push(
                &mut found,
                Command {
                    name,
                    description: description.chars().take(200).collect(),
                    kind: CommandKind::File,
                    path: Some(file),
                },
            );
        }
    }
    found.retain(|command| !taken.iter().any(|name| *name == command.name));
    found.sort_by(|left, right| left.name.cmp(&right.name));
    found
}

fn push(found: &mut Vec<Command>, command: Command) {
    match found
        .iter_mut()
        .find(|existing| existing.name == command.name)
    {
        Some(existing) => *existing = command,
        None => found.push(command),
    }
}

/// Что означает `/name words`, или `None`, если такой команды здесь нет.
#[must_use]
pub fn expand(
    cwd: &Path,
    home: &Path,
    project: bool,
    taken: &[&str],
    text: &str,
) -> Option<String> {
    let trimmed = text.trim();
    let (head, rest) = match trimmed.split_once(char::is_whitespace) {
        Some((head, rest)) => (head, rest.trim()),
        None => (trimmed, ""),
    };
    let name = head.strip_prefix('/')?.to_lowercase();
    let command = available(cwd, home, project, taken)
        .into_iter()
        .find(|command| command.name == name)?;
    let body = match command.kind {
        CommandKind::Builtin => {
            if name == "init" {
                BUILTIN_INIT.1.to_string()
            } else {
                BUILTIN_REVIEW.1.to_string()
            }
        }
        CommandKind::Skill => format!(
            "Use the `{name}` skill: read {} first and follow it.\n\n$ARGUMENTS",
            command
                .path
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_default()
        ),
        CommandKind::File => {
            let path = command.path.as_ref()?;
            let text = std::fs::read_to_string(path).ok()?;
            without_front_matter(&text).to_string()
        }
    };
    let body = if body.contains("$ARGUMENTS") {
        body.replace("$ARGUMENTS", rest)
    } else if rest.is_empty() {
        body
    } else {
        format!("{}\n\n{rest}", body.trim_end())
    };
    Some(body.trim().to_string())
}

fn without_front_matter(text: &str) -> &str {
    if !text.starts_with("---") {
        return text;
    }
    let Some(end) = text[3..].find("\n---") else {
        return text;
    };
    let rest = &text[3 + end + 4..];
    rest.strip_prefix('\n').unwrap_or(rest)
}

fn first_line(text: &str) -> String {
    without_front_matter(text)
        .lines()
        .find(|line| !line.trim().is_empty())
        .map(|line| line.trim().trim_start_matches('#').trim().to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fh-commands-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        dir
    }

    #[test]
    fn expands_builtin_init_with_arguments() {
        let dir = temp("init");
        let text = expand(&dir, &dir, false, &[], "/init сделай короче").expect("init");
        assert!(text.contains("write an AGENTS.md"));
        assert!(text.ends_with("сделай короче"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn expands_file_command_with_arguments() {
        let home = temp("file");
        std::fs::create_dir_all(home.join("commands")).expect("commands");
        std::fs::write(
            home.join("commands").join("ship.md"),
            "---
description: ship it
---
Ship it $ARGUMENTS",
        )
        .expect("write");
        let text = expand(&home, &home, false, &[], "/ship now").expect("ship");
        assert_eq!(text, "Ship it now");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn taken_names_win_over_files() {
        let home = temp("taken");
        std::fs::create_dir_all(home.join("commands")).expect("commands");
        std::fs::write(home.join("commands").join("model.md"), "switch model").expect("write");
        assert!(expand(&home, &home, false, &["model"], "/model x").is_none());
        assert!(expand(&home, &home, false, &[], "/model x").is_some());
        let _ = std::fs::remove_dir_all(&home);
    }
}
