use file_indexer::{FileIndexer, Snapshot};
use std::{
    fs, thread,
    time::{Duration, Instant},
};

fn wait(service: &FileIndexer, condition: impl Fn(&Snapshot) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let snapshot = service.snapshot();
        assert_eq!(
            snapshot.bytes,
            snapshot.files.values().map(|f| f.size).sum::<u64>()
        );
        if condition(&snapshot) {
            return;
        }
        assert!(
            !service.is_finished() && Instant::now() < deadline,
            "unexpected snapshot: {snapshot:?}"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn live_create_modify_rename_and_delete() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("папка.md");
    let mut service = FileIndexer::start(root.path()).unwrap();
    fs::create_dir(&dir).unwrap();
    let file = dir.join("заметка.md");
    fs::write(&file, "a").unwrap();
    wait(&service, |s| s.bytes == 1);
    for size in 2..32 {
        fs::write(&file, vec![0; size]).unwrap();
    }
    wait(&service, |s| s.bytes == 31);
    let moved = root.path().join("moved");
    fs::rename(&dir, &moved).unwrap();
    wait(&service, |s| {
        s.files.len() == 1 && s.files.keys().next().unwrap().ends_with("moved/заметка.md")
    });
    fs::remove_dir_all(moved).unwrap();
    wait(&service, |s| s.files.is_empty());
    service.shutdown().unwrap();
    service.shutdown().unwrap();
}

#[test]
fn initial_scan_finishes_before_return_even_with_full_queues() {
    let root = tempfile::tempdir().unwrap();
    for n in 0..900 {
        fs::write(root.path().join(format!("{n}.md")), "abc").unwrap();
    }
    let service = FileIndexer::start(root.path()).unwrap();
    let snapshot = service.snapshot();
    assert_eq!(
        (snapshot.files.len(), snapshot.bytes, snapshot.errors),
        (900, 2700, 0)
    );
}

#[test]
fn moving_root_ends_session_with_error() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("root");
    fs::create_dir(&root).unwrap();
    let mut service = FileIndexer::start(&root).unwrap();
    fs::rename(root, parent.path().join("moved")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !service.is_finished() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(service.is_finished());
    assert!(service.shutdown().is_err());
}

#[test]
fn replacing_markdown_with_directory_removes_old_entry() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("notes.md");
    fs::write(&path, "old").unwrap();
    let service = FileIndexer::start(root.path()).unwrap();
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    fs::write(path.join("new.md"), "x").unwrap();
    wait(&service, |s| s.bytes == 1 && s.files.len() == 1);
}

#[cfg(unix)]
#[test]
fn links_are_skipped_and_root_link_is_rejected() {
    use std::os::unix::fs::symlink;
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("root");
    fs::create_dir(&root).unwrap();
    let file = parent.path().join("outside.md");
    fs::write(&file, "outside").unwrap();
    symlink(&file, root.join("file.md")).unwrap();
    symlink(parent.path(), root.join("loop")).unwrap();
    let link = parent.path().join("alias");
    symlink(&root, &link).unwrap();
    assert!(FileIndexer::start(link).is_err());
    let service = FileIndexer::start(root).unwrap();
    assert!(service.snapshot().files.is_empty());
}
