//! Контекст первого сообщения: среда, инструкции, skills и MCP-серверы.
//!
//! Порт `session.py` (`environment`, `skills`, `context_block`). Порядок частей,
//! теги и тексты — как в оригинале; отличие только в том, что модели честно
//! называется фактическая оболочка.

use std::path::{Path, PathBuf};

const MAX_FILE_CHARS: usize = 40_000;
/// Сколько символов SKILL.md читается ради front matter.
const MAX_SKILL_HEAD: usize = 8000;
/// Предел описания skill в строке списка.
const MAX_DESCRIPTION_CHARS: usize = 500;

/// Одна skill для `<skills>`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Skill {
    name: String,
    description: String,
    path: PathBuf,
    /// Может ли skill предлагаться модели (`disable-model-invocation`).
    model_invocation: bool,
}

/// Собрать `<context>` для первого сообщения сессии.
pub fn context_block(cwd: &Path, home: &Path, include_project: bool, mcp: &[String]) -> String {
    let mut parts = vec![format!(
        "<environment>\n{}\n</environment>",
        environment(cwd)
    )];
    if let Some((path, text)) = read_instructions(&home.join("AGENTS.md")) {
        parts.push(tagged("user_instructions", &path, &text));
    }
    if include_project {
        for (path, text) in project_instructions(cwd) {
            parts.push(tagged("project_instructions", &path, &text));
        }
    }
    let listed: Vec<Skill> = skills(cwd, home, include_project)
        .into_iter()
        .filter(|skill| skill.model_invocation)
        .collect();
    if !listed.is_empty() {
        let mut text = String::from(
            "Instructions the person keeps for particular kinds of task, one file each. Read a file when your task matches its description.",
        );
        for skill in &listed {
            text.push_str(&format!(
                "\n- {}: {} ({})",
                skill.name,
                skill.description,
                skill.path.display()
            ));
        }
        parts.push(format!("<skills>\n{text}\n</skills>"));
    }
    if !mcp.is_empty() {
        let rows = mcp
            .iter()
            .map(|name| format!("- {name}"))
            .collect::<Vec<_>>()
            .join("\n");
        parts.push(format!(
            "<mcp_servers>\nMCP servers the person has set up, reached from PowerShell: \
`fh mcp tools <server>` lists a server's tools, `fh mcp tools <server> <tool>` shows one with its input schema, \
and `fh mcp call <server> <tool> '<JSON arguments>'` calls it.\n{rows}\n</mcp_servers>"
        ));
    }
    format!("<context>\n{}\n</context>\n\n", parts.join("\n"))
}

/// Список skills: имя, описание и путь (для `fh skills` и списка в TUI).
#[must_use]
pub fn skill_list(
    cwd: &Path,
    home: &Path,
    include_project: bool,
) -> Vec<(String, String, PathBuf)> {
    skills(cwd, home, include_project)
        .into_iter()
        .map(|skill| (skill.name, skill.description, skill.path))
        .collect()
}

/// Один файл инструкций внутри тега; длинный файл помечается как усечённый.
fn tagged(tag: &str, path: &Path, text: &str) -> String {
    let body = if text.chars().count() > MAX_FILE_CHARS {
        let head: String = text.chars().take(MAX_FILE_CHARS).collect();
        format!("{head}\n…[truncated; full file: {}]", path.display())
    } else {
        text.to_string()
    };
    format!(
        "<{tag} path=\"{}\">\n{}\n</{tag}>",
        path.display(),
        body.trim()
    )
}

fn environment(cwd: &Path) -> String {
    let os = format!("{} ({})", os_name(), machine());
    let mut lines = vec![
        format!("cwd: {}", cwd.display()),
        format!("os: {os}"),
        "shell: pwsh (commands run in PowerShell)".to_string(),
        format!("date: {}", today()),
    ];
    if let Some(root) = git_root(cwd) {
        lines.push(format!("git repository: {}", root.display()));
    }
    lines.join("\n")
}

fn os_name() -> String {
    match std::env::consts::OS {
        // `platform.release()` в Python возвращает «10» и на Windows 11.
        "windows" => "Windows 10".to_string(),
        "macos" => "macOS".to_string(),
        "linux" => "Linux".to_string(),
        other => other.to_string(),
    }
}

fn machine() -> String {
    std::env::var("PROCESSOR_ARCHITECTURE")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| std::env::consts::ARCH.to_string())
}

fn today() -> String {
    use time::macros::format_description;
    use time::OffsetDateTime;
    let format = format_description!("[year]-[month]-[day]");
    let now = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
    now.format(&format).unwrap_or_else(|_| String::new())
}

fn git_root(cwd: &Path) -> Option<PathBuf> {
    let mut current = cwd.to_path_buf();
    loop {
        if current.join(".git").exists() {
            return Some(current);
        }
        if !current.pop() {
            return None;
        }
    }
}

fn read_instructions(path: &Path) -> Option<(PathBuf, String)> {
    if !path.is_file() {
        return None;
    }
    // Как в оригинале: не-UTF-8 байты заменяются, файл не пропадает.
    let bytes = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Some((path.to_path_buf(), text))
}

fn project_instructions(cwd: &Path) -> Vec<(PathBuf, String)> {
    let root = git_root(cwd).unwrap_or_else(|| cwd.to_path_buf());
    let mut dirs = Vec::new();
    let mut current = cwd.to_path_buf();
    loop {
        dirs.push(current.clone());
        if current == root || !current.pop() {
            break;
        }
    }
    dirs.reverse();
    let mut out = Vec::new();
    for dir in dirs {
        for name in ["AGENTS.md", "CLAUDE.md"] {
            let candidate = dir.join(name);
            if let Some((path, text)) = read_instructions(&candidate) {
                out.push((path, text));
                break;
            }
        }
    }
    out
}

/// Где искать skills: сначала личные, затем (в доверенной папке) проектные.
fn skill_dirs(cwd: &Path, home: &Path, project: bool) -> Vec<PathBuf> {
    let mut dirs = vec![home.join("skills")];
    // Установщики скиллов (Claude Code и общие) кладут их в домашние каталоги агентов.
    dirs.extend(agent_skill_dirs());
    if project {
        let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
        let mut bases: Vec<PathBuf> = Vec::new();
        bases.push(git_root(&cwd).unwrap_or_else(|| cwd.clone()));
        if !bases.contains(&cwd) {
            bases.push(cwd);
        }
        for base in bases {
            dirs.push(base.join(".agents").join("skills"));
            dirs.push(base.join(".freehand").join("skills"));
        }
    }
    dirs
}

/// Скиллы из домашних каталогов установщиков; переменная FREEHAND_NO_AGENT_SKILLS их отключает.
fn agent_skill_dirs() -> Vec<PathBuf> {
    if std::env::var_os("FREEHAND_NO_AGENT_SKILLS").is_some() {
        return Vec::new();
    }
    let Some(user) = user_home() else {
        return Vec::new();
    };
    vec![
        user.join(".claude").join("skills"),
        user.join(".agents").join("skills"),
    ]
}

fn user_home() -> Option<std::path::PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(std::path::PathBuf::from)
}

fn skills(cwd: &Path, home: &Path, project: bool) -> Vec<Skill> {
    let mut found: Vec<Skill> = Vec::new();
    for root in skill_dirs(cwd, home, project) {
        if !root.is_dir() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path().join("SKILL.md"))
            .filter(|file| file.is_file())
            .collect();
        files.sort();
        for file in files {
            let Ok(bytes) = std::fs::read(&file) else {
                continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            let head: String = text.chars().take(MAX_SKILL_HEAD).collect();
            let meta = front_matter(&head);
            let name = match meta.get("name").filter(|name| !name.is_empty()) {
                Some(name) => name.clone(),
                None => match file.parent().and_then(Path::file_name) {
                    Some(name) => name.to_string_lossy().into_owned(),
                    None => continue,
                },
            };
            if name.is_empty() {
                continue;
            }
            let description: String = meta
                .get("description")
                .map(|description| description.split_whitespace().collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
            let description: String = description.chars().take(MAX_DESCRIPTION_CHARS).collect();
            let skill = Skill {
                name: name.clone(),
                description,
                path: file,
                model_invocation: model_invocation(meta.get("disable-model-invocation")),
            };
            // Одно имя — одна запись; проектный skill заменяет личный на том же месте.
            match found.iter_mut().find(|existing| existing.name == name) {
                Some(existing) => *existing = skill,
                None => found.push(skill),
            }
        }
    }
    found
}

/// Прятать ли skill от модели. `disable-model-invocation: true/yes/1`.
fn model_invocation(value: Option<&String>) -> bool {
    let value = value
        .map(|value| value.trim().to_lowercase())
        .unwrap_or_default();
    !matches!(value.as_str(), "true" | "yes" | "1")
}

/// `key: value` между первыми `---`: кавычки, продолжение отступом, `>` и `|`.
pub(crate) fn front_matter(text: &str) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return out;
    }
    let mut key: Option<String> = None;
    for line in lines {
        if line.trim() == "---" {
            break;
        }
        if let Some(current) = &key {
            if line.starts_with(' ') || line.starts_with('\t') {
                let merged = format!(
                    "{} {}",
                    out.get(current).cloned().unwrap_or_default(),
                    line.trim()
                );
                out.insert(current.clone(), merged.trim().to_string());
                continue;
            }
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() || name.starts_with('#') {
            continue;
        }
        let value = value.trim();
        let stored = if matches!(value, ">" | "|" | ">-" | "|-") {
            String::new()
        } else {
            value.trim_matches(|ch| ch == '"' || ch == '\'').to_string()
        };
        out.insert(name.to_string(), stored);
        key = Some(name.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fh-context-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        dir
    }

    fn write_skill(root: &Path, dir: &str, body: &str) {
        let skill = root.join(dir);
        std::fs::create_dir_all(&skill).expect("skill");
        std::fs::write(skill.join("SKILL.md"), body).expect("write");
    }

    #[test]
    fn includes_environment_and_user_instructions() {
        let dir = temp("user");
        std::fs::write(dir.join("AGENTS.md"), "всегда проверяй тесты").expect("write");
        let block = context_block(&dir, &dir, false, &[]);
        assert!(block.contains("<environment>"));
        assert!(block.contains(&dir.display().to_string()));
        assert!(block.contains("<user_instructions"));
        assert!(block.contains("всегда проверяй тесты"));
        assert!(
            block.contains("shell: pwsh"),
            "модели сообщается фактическая оболочка"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn project_instructions_respect_trust() {
        let project = temp("project");
        let home = temp("project-home");
        std::fs::write(project.join("AGENTS.md"), "правила проекта").expect("write");
        assert!(context_block(&project, &home, true, &[]).contains("правила проекта"));
        assert!(!context_block(&project, &home, false, &[]).contains("правила проекта"));
        let _ = std::fs::remove_dir_all(&project);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn lists_skills() {
        let dir = temp("skills");
        write_skill(
            &dir.join("skills"),
            "release",
            "---\nname: release\ndescription: Cut a release\n---\nbody",
        );
        let block = context_block(&dir, &dir, false, &[]);
        assert!(block.contains("<skills>"));
        assert!(block.contains("release: Cut a release"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_skill_with_disabled_model_invocation_is_hidden() {
        let dir = temp("skills-hidden");
        write_skill(
            &dir.join("skills"),
            "secret",
            "---\nname: secret\ndescription: Hidden\n---\nbody",
        );
        write_skill(
            &dir.join("skills"),
            "silent",
            "---\nname: silent\ndescription: Quiet\ndisable-model-invocation: yes\n---\nbody",
        );
        let block = context_block(&dir, &dir, false, &[]);
        assert!(block.contains("secret: Hidden"));
        assert!(!block.contains("silent"), "skill спрятан от модели");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_project_skill_replaces_the_personal_one() {
        let home = temp("skills-home");
        let project = temp("skills-project");
        write_skill(
            &home.join("skills"),
            "deploy",
            "---\nname: deploy\ndescription: личный\n---\nbody",
        );
        write_skill(
            &project.join(".freehand").join("skills"),
            "deploy",
            "---\nname: deploy\ndescription: проектный\n---\nbody",
        );
        let block = context_block(&project, &home, true, &[]);
        assert!(block.contains("deploy: проектный"));
        assert!(!block.contains("deploy: личный"), "одна запись на имя");
        assert_eq!(block.matches("- deploy:").count(), 1);
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&project);
    }

    #[test]
    fn folded_and_multiline_descriptions_are_read() {
        let dir = temp("skills-folded");
        write_skill(
            &dir.join("skills"),
            "alpha",
            "---\nname: alpha\ndescription: >\n  первая строка\n  вторая строка\n---\n",
        );
        let block = context_block(&dir, &dir, false, &[]);
        assert!(
            block.contains("alpha: первая строка вторая строка"),
            "склейка описания: {block}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_long_instruction_file_is_marked_as_truncated() {
        let dir = temp("truncated");
        std::fs::write(dir.join("AGENTS.md"), "я".repeat(MAX_FILE_CHARS + 10)).expect("write");
        let block = context_block(&dir, &dir, false, &[]);
        assert!(block.contains("…[truncated; full file:"), "маркер усечения");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_with_invalid_utf8_is_kept_with_replacement() {
        let dir = temp("broken-utf8");
        std::fs::write(dir.join("AGENTS.md"), b"\xff\xfe valid tail").expect("write");
        let block = context_block(&dir, &dir, false, &[]);
        assert!(block.contains("valid tail"), "файл не пропадает");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcp_note_lists_servers() {
        // На машине разработчика в ~/.claude/skills есть скиллы: проверяем блок без них.
        std::env::set_var("FREEHAND_NO_AGENT_SKILLS", "1");
        let dir = temp("mcp-note");
        let block = context_block(&dir, &dir, false, &["context7".to_string()]);
        assert!(block.contains("<mcp_servers>"));
        assert!(block.contains("context7"));
        assert!(block.contains("`fh mcp tools <server> <tool>` shows one with its input schema"));
        assert!(!block.contains("<skills>"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcp_note_comes_after_skills() {
        let dir = temp("mcp-order");
        write_skill(
            &dir.join("skills"),
            "release",
            "---\nname: release\ndescription: Cut\n---\n",
        );
        let block = context_block(&dir, &dir, false, &["srv".to_string()]);
        let skills_at = block.find("<skills>").expect("skills");
        let mcp_at = block.find("<mcp_servers>").expect("mcp");
        assert!(skills_at < mcp_at, "skills раньше MCP, как в оригинале");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
