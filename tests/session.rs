use file_indexer::FileIndexer;
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[test]
fn console_handles_two_sessions_and_eof() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("Мои заметки");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("пример.md"), "hello").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_file-indexer"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        "{}\n\n{}",
        folder.display(),
        folder.display()
    )
    .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    let output = String::from_utf8(result.stdout).unwrap();
    assert_eq!(output.matches("Итоговое состояние").count(), 2);
    assert_eq!(output.matches("пример.md").count(), 4);
}

#[test]
fn stop_includes_last_write_and_preserves_snapshot() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("a.md");
    fs::write(&file, "a").unwrap();
    let mut service = FileIndexer::start(root.path()).unwrap();
    let old = service.snapshot();
    fs::write(&file, "final").unwrap();
    service.shutdown().unwrap();
    assert_eq!(old.bytes, 1);
    assert_eq!(service.snapshot().bytes, 5);
}

#[test]
fn recreated_directory_continues_receiving_events() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("notes");
    fs::create_dir(&dir).unwrap();
    let service = FileIndexer::start(root.path()).unwrap();
    fs::rename(&dir, root.path().join("archive")).unwrap();
    fs::create_dir(&dir).unwrap();
    let file = dir.join("a.md");
    let wait = |bytes| {
        let deadline = Instant::now() + Duration::from_secs(8);
        while service.snapshot().bytes != bytes {
            assert!(Instant::now() < deadline, "expected {bytes} bytes");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    fs::write(&file, "a").unwrap();
    wait(1);
    fs::write(&file, "changed").unwrap();
    wait(7);
}

#[cfg(unix)]
#[test]
fn unreadable_subtree_does_not_hide_neighbors() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let denied = root.path().join("private");
    fs::create_dir(&denied).unwrap();
    fs::write(denied.join("secret.md"), "private").unwrap();
    fs::write(root.path().join("visible.md"), "ok").unwrap();
    fs::set_permissions(&denied, fs::Permissions::from_mode(0)).unwrap();
    let restricted = fs::read_dir(&denied).is_err();
    let result = FileIndexer::start(root.path());
    fs::set_permissions(&denied, fs::Permissions::from_mode(0o700)).unwrap();
    let mut service = result.unwrap();
    if restricted {
        assert_eq!(service.snapshot().bytes, 2);
    }
    service.shutdown().unwrap();
    assert_eq!(service.snapshot().bytes, 9);
}
