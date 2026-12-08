//! Сквозные проверки W2 через бинарь fh: сессии, возобновление, undo.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fh_store::{Snapshots, Store};
use serde_json::Value;
use tempfile::TempDir;

fn fh() -> Command {
    Command::new(env!("CARGO_BIN_EXE_fh"))
}

fn workdir(root: &Path) -> PathBuf {
    let path = root.join("work");
    std::fs::create_dir_all(&path).expect("work");
    path
}

fn sse_body(text: &str) -> String {
    let chunk = serde_json::json!({
        "choices": [{ "delta": { "content": text } }]
    });
    format!("data: {chunk}\n\ndata: [DONE]\n\n")
}

fn read_request(socket: &mut std::net::TcpStream) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let read = socket.read(&mut chunk).expect("чтение запроса");
        if read == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..read]);
        if let Some(pos) = buf.windows(4).position(|window| window == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..pos]).to_ascii_lowercase();
            let length = head
                .lines()
                .find_map(|line| {
                    line.strip_prefix("content-length:")
                        .map(|value| value.trim().parse::<usize>().unwrap_or(0))
                })
                .unwrap_or(0);
            if buf.len() >= pos + 4 + length {
                break;
            }
        }
    }
    String::from_utf8_lossy(&buf).to_string()
}

fn spawn_mock(answers: Vec<&'static str>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("порт");
    let addr = listener.local_addr().expect("адрес");
    listener.set_nonblocking(true).expect("nonblocking");
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let captured = bodies.clone();
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(20);
        for answer in answers {
            let socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        if Instant::now() > deadline {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => return,
                }
            };
            socket.set_nonblocking(false).expect("blocking");
            let mut socket = socket;
            let request = read_request(&mut socket);
            captured.lock().expect("lock").push(request);
            let body = sse_body(answer);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(response.as_bytes());
            let _ = socket.shutdown(Shutdown::Both);
        }
    });
    (format!("http://{addr}/v1"), bodies)
}

fn request_messages(raw: &str) -> Vec<Value> {
    let body = raw.split("\r\n\r\n").nth(1).expect("тело запроса");
    let value: Value = serde_json::from_str(body).expect("JSON запроса");
    value["messages"].as_array().cloned().unwrap_or_default()
}

fn only_session(home: &Path) -> String {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(home.join("sessions"))
        .expect("sessions")
        .filter_map(Result::ok)
    {
        if entry.path().join("session.json").is_file() {
            names.push(entry.file_name().to_string_lossy().to_string());
        }
    }
    assert_eq!(names.len(), 1, "ожидалась одна сессия: {names:?}");
    names.remove(0)
}

#[test]
fn run_saves_session_and_resume_passes_history() {
    let tmp = TempDir::new().expect("temp");
    let home = tmp.path().join("home");
    let work = workdir(tmp.path());
    let (base, bodies) = spawn_mock(vec!["первый ответ", "второй ответ"]);

    let first = fh()
        .env("FREEHAND_HOME", &home)
        .args(["-p", "первый вопрос", "--api-base", &base, "--cwd"])
        .arg(&work)
        .output()
        .expect("первый запуск");
    assert!(
        first.status.success(),
        "код {:?}\nstdout: {}\nstderr: {}",
        first.status.code(),
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(String::from_utf8_lossy(&first.stdout).contains("первый ответ"));

    let id = only_session(&home);
    let transcript =
        std::fs::read_to_string(home.join("sessions").join(&id).join("transcript.json"))
            .expect("транскрипт");
    let messages: Vec<Value> = serde_json::from_str(&transcript).expect("json");
    assert_eq!(
        messages.len(),
        4,
        "system, user, assistant, status: {transcript}"
    );
    let first_user = messages[1]["content"].as_str().expect("текст");
    assert!(first_user.starts_with("<context>"), "{first_user}");
    assert!(first_user.ends_with("первый вопрос"), "{first_user}");
    assert_eq!(messages[3]["role"], "user");
    assert!(messages[3]["content"]
        .as_str()
        .unwrap()
        .starts_with("[harness] turn 1"));

    let second = fh()
        .env("FREEHAND_HOME", &home)
        .args([
            "-p",
            "второй вопрос",
            "--api-base",
            &base,
            "--session",
            &id,
            "--cwd",
        ])
        .arg(&work)
        .output()
        .expect("второй запуск");
    assert!(
        second.status.success(),
        "код {:?}\nstdout: {}\nstderr: {}",
        second.status.code(),
        String::from_utf8_lossy(&second.stdout),
        String::from_utf8_lossy(&second.stderr)
    );
    assert!(String::from_utf8_lossy(&second.stdout).contains("второй ответ"));

    let bodies = bodies.lock().expect("lock");
    assert_eq!(bodies.len(), 2, "два запроса к mock-провайдеру");
    let resumed = request_messages(&bodies[1]);
    assert!(
        resumed
            .iter()
            .any(|message| message["content"] == "первый ответ"),
        "история не попала в запрос: {resumed:?}"
    );
    assert!(
        resumed
            .iter()
            .any(|message| message["content"] == "второй вопрос"),
        "новая задача не попала в запрос: {resumed:?}"
    );

    let listed = fh()
        .env("FREEHAND_HOME", &home)
        .args(["sessions", "list", "--json"])
        .output()
        .expect("список");
    assert!(listed.status.success());
    let rows: Value = serde_json::from_slice(&listed.stdout).expect("json списка");
    assert_eq!(rows[0]["id"], id);

    let shown = fh()
        .env("FREEHAND_HOME", &home)
        .args(["sessions", "show", &id])
        .output()
        .expect("показ");
    assert!(shown.status.success());
    assert!(String::from_utf8_lossy(&shown.stdout).contains("первый вопрос"));
}

#[test]
fn undo_restores_files_and_reports_conflict() {
    let tmp = TempDir::new().expect("temp");
    let home = tmp.path().join("home");
    let work = workdir(tmp.path());
    std::fs::write(work.join("a.txt"), "one").expect("a");
    std::fs::write(work.join("b.txt"), "two").expect("b");
    std::fs::write(work.join("c.txt"), "three").expect("c");

    let store = Store::with_home(&home);
    let session = store.create(&work, None, None, false).expect("сессия");
    let id = session.info().id.clone();
    let snaps = Snapshots::with_home(session.dir(), &work, &home);
    let checkpoint = snaps
        .checkpoint("turn 1", Some(1))
        .expect("чекпоинт")
        .expect("включён");
    std::fs::write(work.join("a.txt"), "changed").expect("изменение");
    std::fs::write(work.join("d.txt"), "new").expect("создание");
    std::fs::remove_file(work.join("c.txt")).expect("удаление");
    snaps.finish(&checkpoint).expect("конец хода");
    drop(snaps);
    drop(session);

    let undo = fh()
        .current_dir(&work)
        .env("FREEHAND_HOME", &home)
        .arg("undo")
        .output()
        .expect("undo");
    assert!(
        undo.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&undo.stdout),
        String::from_utf8_lossy(&undo.stderr)
    );
    assert_eq!(std::fs::read_to_string(work.join("a.txt")).unwrap(), "one");
    assert_eq!(
        std::fs::read_to_string(work.join("c.txt")).unwrap(),
        "three"
    );
    assert!(!work.join("d.txt").exists());

    // Второй ход и внешняя правка: undo обязан отказать с кодом 3.
    let session = store.open(&id).expect("открытие");
    let snaps = Snapshots::with_home(session.dir(), &work, &home);
    let checkpoint = snaps
        .checkpoint("turn 2", Some(2))
        .expect("чекпоинт")
        .expect("включён");
    std::fs::write(work.join("a.txt"), "turn 2").expect("ход 2");
    snaps.finish(&checkpoint).expect("конец хода 2");
    std::fs::write(work.join("a.txt"), "external").expect("внешняя правка");
    drop(snaps);
    drop(session);

    let conflict = fh()
        .current_dir(&work)
        .env("FREEHAND_HOME", &home)
        .args(["undo", "--session", &id])
        .output()
        .expect("undo конфликт");
    assert_eq!(
        conflict.status.code(),
        Some(3),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&conflict.stdout),
        String::from_utf8_lossy(&conflict.stderr)
    );
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("Конфликт"));
    assert_eq!(
        std::fs::read_to_string(work.join("a.txt")).unwrap(),
        "external"
    );
}

#[test]
fn sessions_import_copies_python_session() {
    let tmp = TempDir::new().expect("temp");
    let py_home = tmp.path().join("pyhome");
    let source = py_home.join("sessions").join("20250101-120000-abcdef");
    std::fs::create_dir_all(source.join("log")).expect("log");
    std::fs::write(
        source.join("session.json"),
        r#"{"id":"20250101-120000-abcdef","cwd":"C:\\work","created":"2025-01-01T12:00:00+0000","interactive":false,"title":"Из Python"}"#,
    )
    .expect("session.json");
    std::fs::write(
        source.join("transcript.json"),
        r#"{"items":[{"role":"user","content":"старая задача"},{"role":"assistant","content":"старый ответ"}]}"#,
    )
    .expect("transcript.json");
    let before = std::fs::read(source.join("session.json")).expect("до");

    let home = tmp.path().join("home");
    let out = fh()
        .env("FREEHAND_HOME", &home)
        .args(["sessions", "import", "20250101", "--from"])
        .arg(&py_home)
        .output()
        .expect("импорт");
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("Импортирована сессия"));
    assert_eq!(
        std::fs::read(source.join("session.json")).expect("после"),
        before,
        "исходник не изменён"
    );

    let listed = fh()
        .env("FREEHAND_HOME", &home)
        .args(["sessions", "list"])
        .output()
        .expect("список");
    assert!(String::from_utf8_lossy(&listed.stdout).contains("20250101-120000-abcdef"));
    assert!(String::from_utf8_lossy(&listed.stdout).contains("Из Python"));
}

#[test]
fn session_lock_is_cross_process() {
    let tmp = TempDir::new().expect("temp");
    let home = tmp.path().join("home");
    let work = workdir(tmp.path());
    let store = Store::with_home(&home);
    let session = store.create(&work, None, None, false).expect("сессия");
    let id = session.info().id.clone();

    let busy = fh()
        .env("FREEHAND_HOME", &home)
        .args(["undo", "--session", &id])
        .output()
        .expect("занятая сессия");
    assert_eq!(busy.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&busy.stderr).contains("занята"),
        "stderr: {}",
        String::from_utf8_lossy(&busy.stderr)
    );

    drop(session);
    let free = fh()
        .env("FREEHAND_HOME", &home)
        .args(["undo", "--session", &id])
        .output()
        .expect("свободная сессия");
    assert!(free.status.success());
    assert!(String::from_utf8_lossy(&free.stdout).contains("Нет чекпоинтов"));
}

#[test]
fn tui_requires_a_terminal() {
    let out = fh().output().expect("справка");
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Использование:"), "ожидалась справка: {text}");
    assert!(text.contains("--ascii"));
    assert!(text.contains("--no-color"));
}
