//! Проверка чтения models.json/default-model.json/mcp.json.

use std::path::Path;
use std::process::Command;

fn fh() -> Command {
    Command::new(env!("CARGO_BIN_EXE_fh"))
}

fn temp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("fh-config-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");
    dir
}

#[test]
fn models_and_mcp_are_listed_without_keys() {
    let root = temp("list");
    let home = root.join("home");
    std::fs::create_dir_all(&home).expect("home");
    std::fs::write(
        root.join("models.json"),
        r#"{"providers":{"p":{"baseUrl":"http://127.0.0.1:1/v1","api":"openai-completions","apiKey":"SECRET-KEY","models":[{"id":"m","name":"Model M","contextWindow":1000}]}}}"#,
    )
    .expect("models");
    std::fs::write(
        root.join("default-model.json"),
        r#"{"defaultModel":{"provider":"p","model":"m"}}"#,
    )
    .expect("default");
    std::fs::write(
        root.join("mcp.json"),
        r#"{"mcpServers":{"context7":{"url":"https://example.test/mcp"}}}"#,
    )
    .expect("mcp");

    let models = fh()
        .current_dir(&root)
        .env("FREEHAND_HOME", &home)
        .arg("models")
        .output()
        .expect("models");
    assert!(models.status.success());
    let text = String::from_utf8_lossy(&models.stdout);
    assert!(text.contains("p/m"), "{text}");
    assert!(text.contains("Model M"), "{text}");
    assert!(!text.contains("SECRET-KEY"), "{text}");

    let mcp = fh()
        .current_dir(&root)
        .env("FREEHAND_HOME", &home)
        .args(["mcp", "list"])
        .output()
        .expect("mcp");
    assert!(mcp.status.success());
    let text = String::from_utf8_lossy(&mcp.stdout);
    assert!(text.contains("context7"), "{text}");

    let _ = std::fs::remove_dir_all(Path::new(&root));
}
