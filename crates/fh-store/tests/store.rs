//! Приёмочные проверки W2: перезапуск, атомарность, блокировка, undo, импорт.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use fh_store::{SnapshotError, Snapshots, Store};
use serde_json::{json, Value};
use tempfile::TempDir;

fn workdir(root: &Path) -> PathBuf {
    let path = root.join("work");
    std::fs::create_dir_all(&path).expect("рабочий каталог");
    path
}

fn snapshot_tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.filter_map(Result::ok) {
            let path = entry.path();
            let meta = std::fs::symlink_metadata(&path).expect("метаданные");
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                let rel = path
                    .strip_prefix(root)
                    .expect("относительный путь")
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel, std::fs::read(&path).expect("содержимое"));
            }
        }
    }
    out
}

#[test]
fn session_survives_restart() {
    let tmp = TempDir::new().expect("temp");
    let home = tmp.path().join("home");
    let wd = workdir(tmp.path());

    let store = Store::with_home(&home);
    let session = store
        .create(&wd, Some("openai-chat"), Some("test-model"), false)
        .expect("создание");
    let id = session.info().id.clone();
    session
        .save_messages(&[
            json!({ "role": "system", "content": "s" }),
            json!({ "role": "user", "content": "привет" }),
        ])
        .expect("транскрипт");
    session.record_turn(2).expect("метаданные");
    drop(session);

    // Перезапуск: новое хранилище над тем же каталогом.
    let store = Store::with_home(&home);
    let rows = store.list().expect("список");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, id);
    assert_eq!(rows[0].turns, 2);
    assert_eq!(rows[0].title, "привет");

    let session = store.open(&id[..8]).expect("открытие по префиксу");
    let messages = session.load_messages().expect("транскрипт");
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1]["content"], "привет");
}

#[test]
fn busy_session_is_refused() {
    let tmp = TempDir::new().expect("temp");
    let home = tmp.path().join("home");
    let wd = workdir(tmp.path());
    let store = Store::with_home(&home);
    let session = store.create(&wd, None, None, false).expect("создание");
    let id = session.info().id.clone();

    let err = store.open(&id).expect_err("вторая блокировка");
    assert!(
        matches!(err, fh_store::StoreError::Busy(_)),
        "ожидалась Busy, получено: {err:?}"
    );
    drop(session);
    store.open(&id).expect("после освобождения");
}

#[test]
fn concurrent_writes_leave_valid_json() {
    let tmp = TempDir::new().expect("temp");
    let path = tmp.path().join("data.json");
    fh_store::atomic_write(&path, br#"{"n":0}"#).expect("первая запись");

    let mut writers = Vec::new();
    for writer in 0..4 {
        let path = path.clone();
        writers.push(std::thread::spawn(move || {
            for step in 0..25 {
                let text = format!("{{\"n\":{writer},\"step\":{step}}}");
                fh_store::atomic_write(&path, text.as_bytes()).expect("запись");
            }
        }));
    }
    let reader_path = path.clone();
    let reader = std::thread::spawn(move || {
        for _ in 0..300 {
            let text = std::fs::read_to_string(&reader_path).expect("чтение");
            let value: Value = serde_json::from_str(&text).expect("валидный JSON");
            assert!(value.get("n").is_some(), "неполная запись: {text}");
        }
    });
    for writer in writers {
        writer.join().expect("писатель");
    }
    reader.join().expect("читатель");
}

fn checkpointed(tmp: &TempDir) -> (PathBuf, PathBuf, Store, fh_store::Session, Snapshots) {
    let home = tmp.path().join("home");
    let wd = workdir(tmp.path());
    std::fs::write(wd.join("a.txt"), "one").expect("a");
    std::fs::write(wd.join("b.txt"), "two").expect("b");
    std::fs::write(wd.join("c.txt"), "three").expect("c");
    let store = Store::with_home(&home);
    let session = store.create(&wd, None, None, false).expect("сессия");
    let snaps = Snapshots::with_home(session.dir(), &wd, &home);
    (home, wd, store, session, snaps)
}

#[test]
fn undo_restores_modified_created_deleted() {
    let tmp = TempDir::new().expect("temp");
    let (_home, wd, _store, _session, snaps) = checkpointed(&tmp);

    let checkpoint = snaps
        .checkpoint("turn 1", Some(1))
        .expect("чекпоинт")
        .expect("включён");
    std::fs::write(wd.join("a.txt"), "changed").expect("изменение");
    std::fs::write(wd.join("d.txt"), "new").expect("создание");
    std::fs::remove_file(wd.join("c.txt")).expect("удаление");
    snaps.finish(&checkpoint).expect("конец хода");

    let report = snaps.undo_last(false).expect("undo");
    assert_eq!(std::fs::read_to_string(wd.join("a.txt")).unwrap(), "one");
    assert_eq!(std::fs::read_to_string(wd.join("c.txt")).unwrap(), "three");
    assert!(!wd.join("d.txt").exists(), "созданный файл удалён");
    assert!(report
        .changes
        .iter()
        .any(|row| row.path == "a.txt" && row.status == "restored"));
    assert!(report
        .changes
        .iter()
        .any(|row| row.path == "c.txt" && row.status == "created"));
    assert!(report
        .changes
        .iter()
        .any(|row| row.path == "d.txt" && row.status == "removed"));

    assert!(matches!(
        snaps.undo_last(false).expect_err("пусто"),
        SnapshotError::Empty
    ));
}

#[test]
fn undo_detects_external_edit() {
    let tmp = TempDir::new().expect("temp");
    let (_home, wd, _store, _session, snaps) = checkpointed(&tmp);

    let checkpoint = snaps
        .checkpoint("turn 1", Some(1))
        .expect("чекпоинт")
        .expect("включён");
    std::fs::write(wd.join("a.txt"), "changed by turn").expect("ход");
    std::fs::write(wd.join("d.txt"), "new").expect("создание");
    snaps.finish(&checkpoint).expect("конец хода");

    // Внешняя правка после хода: undo обязан отказать и ничего не трогать.
    std::fs::write(wd.join("a.txt"), "external edit").expect("внешняя правка");
    let err = snaps.undo_last(false).expect_err("конфликт");
    match err {
        SnapshotError::Conflict { paths } => {
            assert!(paths.contains(&"a.txt".to_string()), "пути: {paths:?}");
        }
        other => panic!("ожидался конфликт, получено: {other:?}"),
    }
    assert_eq!(
        std::fs::read_to_string(wd.join("a.txt")).unwrap(),
        "external edit"
    );
    assert!(
        wd.join("d.txt").exists(),
        "при конфликте ничего не меняется"
    );

    // Явная перезапись возвращает состояние до хода.
    let report = snaps.undo_last(true).expect("force");
    assert_eq!(std::fs::read_to_string(wd.join("a.txt")).unwrap(), "one");
    assert!(!wd.join("d.txt").exists());
    assert!(report.changes.iter().any(|row| row.conflict));
}

#[test]
fn undo_without_end_is_refused() {
    let tmp = TempDir::new().expect("temp");
    let (_home, wd, _store, _session, snaps) = checkpointed(&tmp);

    let checkpoint = snaps.checkpoint("turn 1", Some(1)).expect("чекпоинт");
    assert!(checkpoint.is_some());
    std::fs::write(wd.join("a.txt"), "after").expect("правка");
    let err = snaps.undo_last(false).expect_err("нет конца хода");
    assert!(matches!(err, SnapshotError::NoEnd(_)), "получено: {err:?}");
    assert_eq!(std::fs::read_to_string(wd.join("a.txt")).unwrap(), "after");
}

#[cfg(windows)]
#[test]
fn junction_is_outside_undo() {
    let tmp = TempDir::new().expect("temp");
    let home = tmp.path().join("home");
    let wd = workdir(tmp.path());
    let target = tmp.path().join("target");
    std::fs::create_dir_all(&target).expect("цель");
    std::fs::write(target.join("inner.txt"), "before").expect("файл цели");

    let link = wd.join("junc");
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(&target)
        .status()
        .expect("mklink");
    if !status.success() {
        eprintln!("пропуск: junction не создан в этой среде");
        return;
    }

    let store = Store::with_home(&home);
    let session = store.create(&wd, None, None, false).expect("сессия");
    let snaps = Snapshots::with_home(session.dir(), &wd, &home);
    let checkpoint = snaps
        .checkpoint("turn 1", Some(1))
        .expect("чекпоинт")
        .expect("включён");

    // Правка через junction не должна считаться правкой хода.
    std::fs::write(link.join("inner.txt"), "changed through junction").expect("через ссылку");
    snaps.finish(&checkpoint).expect("конец хода");

    let manifest_path = snaps
        .store()
        .join("manifests")
        .join(format!("{checkpoint}.json"));
    let manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(manifest_path).expect("манифест"))
            .expect("json");
    let skipped = manifest["skipped"].as_array().expect("пропуски");
    assert!(
        skipped
            .iter()
            .any(|row| row["path"] == "junc" && row["reason"] == "link"),
        "junction должен быть пропущен: {skipped:?}"
    );
    assert!(manifest["files"].get("junc").is_none());

    let _ = snaps.undo_last(false).expect("undo без ссылки");
    assert_eq!(
        std::fs::read_to_string(target.join("inner.txt")).unwrap(),
        "changed through junction",
        "undo не идёт через junction"
    );
}

fn write_python_session(root: &Path) -> PathBuf {
    let dir = root.join("sessions").join("20250101-120000-abcdef");
    std::fs::create_dir_all(dir.join("log")).expect("log");
    std::fs::create_dir_all(dir.join(".state")).expect(".state");
    std::fs::write(
        dir.join("session.json"),
        serde_json::to_string_pretty(&json!({
            "id": "20250101-120000-abcdef",
            "cwd": "C:\\work",
            "created": "2025-01-01T12:00:00+0000",
            "interactive": false,
            "title": "Тест"
        }))
        .unwrap(),
    )
    .expect("session.json");
    std::fs::write(
        dir.join("config.json"),
        serde_json::to_string_pretty(&json!({
            "provider": "openai-responses",
            "model": "gpt-test",
            "workdir": "C:\\work",
            "max_turns": 5
        }))
        .unwrap(),
    )
    .expect("config.json");
    std::fs::write(
        dir.join("transcript.json"),
        serde_json::to_string_pretty(&json!({
            "items": [
                { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "привет" }] },
                { "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": "ответ" }] },
                { "type": "function_call", "call_id": "c1", "name": "shell", "arguments": "{\"command\":\"dir\"}" },
                { "type": "function_call_output", "call_id": "c1", "output": "ok" }
            ]
        }))
        .unwrap(),
    )
    .expect("transcript.json");
    std::fs::write(
        dir.join("log").join("journal.jsonl"),
        "{\"kind\":\"user\",\"text\":\"привет\"}\n",
    )
    .expect("journal");
    std::fs::write(
        dir.join(".state").join("meta.json"),
        serde_json::to_string_pretty(&json!({ "turn": 3 })).unwrap(),
    )
    .expect("meta");
    dir
}

#[test]
fn imports_python_session_copy_without_touching_source() {
    let tmp = TempDir::new().expect("temp");
    let python_home = tmp.path().join("pyhome");
    let source = write_python_session(&python_home);
    let before = snapshot_tree(&source);

    let home = tmp.path().join("home");
    let store = Store::with_home(&home);
    let report = store
        .import_python("20250101", Some(&python_home))
        .expect("импорт");
    assert_eq!(report.messages, 4);
    assert!(!report.warnings.is_empty());

    assert_eq!(snapshot_tree(&source), before, "исходник только читается");

    let rows = store.list().expect("список");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "Тест");
    assert_eq!(rows[0].turns, 3);

    let session = store.open("20250101").expect("открытие");
    let messages = session.load_messages().expect("транскрипт");
    assert_eq!(messages.len(), 4);
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["content"], "привет");
    assert_eq!(messages[1]["content"], "ответ");
    assert_eq!(messages[2]["tool_calls"][0]["function"]["name"], "shell");
    assert_eq!(messages[3]["role"], "tool");
    assert_eq!(messages[3]["tool_call_id"], "c1");
    assert_eq!(messages[3]["content"], "ok");

    let again = store.import_python("20250101", Some(&python_home));
    assert!(matches!(
        again.expect_err("повторный импорт"),
        fh_store::StoreError::AlreadyImported(_)
    ));
}
