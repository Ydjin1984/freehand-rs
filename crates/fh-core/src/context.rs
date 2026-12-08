//! Контекст первого сообщения: среда, инструкции и skills.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_FILE_CHARS: usize = 40_000;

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
    if !mcp.is_empty() {
        let rows = mcp
            .iter()
            .map(|name| format!("- {name}"))
            .collect::<Vec<_>>()
            .join("\n");
        parts.push(format!(
            "<mcp>\nMCP servers are configured. List tools: fh mcp tools <server>. Call: fh mcp call <server> <tool> '<json>'.\n{rows}\n</mcp>"
        ));
    }
    let skills = skills(cwd, home, include_project);
    if !skills.is_empty() {
        let mut text = String::from(
            "Instructions the person keeps for particular kinds of task, one file each. Read a file when your task matches its description.",
        );
        for (name, description, path) in &skills {
            text.push_str(&format!("\n- {name}: {description} ({})", path.display()));
        }
        parts.push(format!("<skills>\n{text}\n</skills>"));
    }
    format!("<context>\n{}\n</context>\n\n", parts.join("\n"))
}

fn environment(cwd: &Path) -> String {
    let os = format!("{} ({})", os_name(), std::env::consts::ARCH);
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

fn os_name() -> &'static str {
    match std::env::consts::OS {
        "windows" => "Windows",
        "macos" => "macOS",
        "linux" => "Linux",
        other => other,
    }
}

fn today() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let (year, month, day) = civil_from_days((secs / 86_400) as i64);
    format!("{year:04}-{month:02}-{day:02}")
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (year + if month <= 2 { 1 } else { 0 }, month, day)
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
    let text = std::fs::read_to_string(path).ok()?;
    let text: String = text.chars().take(MAX_FILE_CHARS).collect();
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
        let agents = dir.join("AGENTS.md");
        if let Some(item) = read_instructions(&agents) {
            out.push(item);
            continue;
        }
        if let Some(item) = read_instructions(&dir.join("CLAUDE.md")) {
            out.push(item);
        }
    }
    out
}

fn tagged(tag: &str, path: &Path, text: &str) -> String {
    format!(
        "<{tag} path=\"{}\">\n{}\n</{tag}>",
        path.display(),
        text.trim()
    )
}

/// Skills, которые видит модель: (имя, описание, путь).
pub fn skill_list(
    cwd: &Path,
    home: &Path,
    include_project: bool,
) -> Vec<(String, String, PathBuf)> {
    skills(cwd, home, include_project)
}

fn skills(cwd: &Path, home: &Path, include_project: bool) -> Vec<(String, String, PathBuf)> {
    let mut roots = vec![home.join("skills")];
    if include_project {
        let root = git_root(cwd).unwrap_or_else(|| cwd.to_path_buf());
        for base in [root, cwd.to_path_buf()] {
            roots.push(base.join(".agents").join("skills"));
            roots.push(base.join(".freehand").join("skills"));
        }
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for root in roots {
        if !seen.insert(root.clone()) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            let file = dir.join("SKILL.md");
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            let (name, description) = skill_meta(&text);
            let name = name.unwrap_or_else(|| {
                dir.file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_default()
            });
            let description = description.unwrap_or_default();
            if !name.is_empty() {
                out.push((name, description, file));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn skill_meta(text: &str) -> (Option<String>, Option<String>) {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (None, None);
    }
    let mut name = None;
    let mut description = None;
    for line in lines {
        let line = line.trim();
        if line == "---" {
            break;
        }
        if let Some((key, value)) = line.split_once(':') {
            let value = value
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .to_string();
            match key.trim() {
                "name" => name = Some(value),
                "description" => description = Some(value),
                _ => {}
            }
        }
    }
    (name, description)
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

    #[test]
    fn includes_environment_and_user_instructions() {
        let dir = temp("user");
        std::fs::write(dir.join("AGENTS.md"), "всегда проверяй тесты").expect("write");
        let block = context_block(&dir, &dir, false, &[]);
        assert!(block.contains("<environment>"));
        assert!(block.contains(&dir.display().to_string()));
        assert!(block.contains("<user_instructions"));
        assert!(block.contains("всегда проверяй тесты"));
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
        let skill = dir.join("skills").join("release");
        std::fs::create_dir_all(&skill).expect("skill");
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: release\ndescription: Cut a release\n---\nbody",
        )
        .expect("write");
        let block = context_block(&dir, &dir, false, &[]);
        assert!(block.contains("<skills>"));
        assert!(block.contains("release: Cut a release"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcp_note_lists_servers() {
        let dir = temp("mcp-note");
        let block = context_block(&dir, &dir, false, &["context7".to_string()]);
        assert!(block.contains("<mcp>"));
        assert!(block.contains("context7"));
        assert!(block.contains("fh mcp tools"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
