use super::*;
use notify::event::Flag;

#[cfg(unix)]
#[test]
fn file_failures_count_once_and_escalate_to_parent_after_three_retries() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("notes");
    fs::create_dir(&dir).unwrap();
    let file = dir.join("a.md");
    fs::write(&file, "old").unwrap();
    let index = Arc::new(RwLock::new(Snapshot::default()));
    let (tx, _rx) = mpsc::channel();
    let mut engine = Engine::start(root.path(), tx, index.clone()).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0)).unwrap();
    if fs::metadata(&file).is_err() {
        engine.read(BTreeSet::from([file.clone()]), false).unwrap();
        for attempt in 0..3 {
            let retry = engine.pending.files.get_mut(&file).unwrap();
            assert_eq!(retry.1, attempt);
            retry.0 = Instant::now();
            engine.process(false).unwrap();
        }
        assert!(engine.pending.files.is_empty());
        assert!(engine.pending.denied.contains_key(&dir));
        let snapshot = index.read().unwrap();
        assert_eq!((snapshot.errors, snapshot.bytes), (1, 3));
    }
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn repeated_modifications_move_deadline_and_delete_is_immediate() {
    let mut pending = Pending::default();
    let path = PathBuf::from("a.md");
    let now = Instant::now();
    pending.changed(path.clone(), true, now);
    pending.changed(path.clone(), true, now + QUIET);
    assert_eq!(pending.changes.len(), 1);
    assert_eq!(pending.changes[&path], now + QUIET * 2);
    pending.changed(path.clone(), false, now + QUIET);
    assert_eq!(pending.changes[&path], now + QUIET);
}

#[test]
fn parent_scan_covers_queued_children() {
    let mut pending = Pending::default();
    for dir in ["root/a", "root", "root/b", "root2"] {
        pending.rescan(dir.into());
    }
    assert_eq!(
        pending.scans,
        BTreeSet::from(["root".into(), "root2".into()])
    );
}

#[test]
fn overflow_repairs_missing_events() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("old.md");
    fs::write(&file, "old").unwrap();
    let index = Arc::new(RwLock::new(Snapshot::default()));
    let (tx, _rx) = mpsc::channel();
    let mut engine = Engine::start(dir.path(), tx, index.clone()).unwrap();
    fs::remove_file(file).unwrap();
    fs::write(dir.path().join("new.md"), "new file").unwrap();
    engine
        .event(Ok(Event::new(EventKind::Other).set_flag(Flag::Rescan)))
        .unwrap();
    engine.process(false).unwrap();
    let snapshot = index.read().unwrap();
    assert_eq!((snapshot.files.len(), snapshot.bytes), (1, 8));
}

#[cfg(unix)]
#[test]
fn denied_subtree_preserves_index_until_access_returns() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let child = dir.path().join("private");
    fs::create_dir(&child).unwrap();
    let file = child.join("a.md");
    fs::write(&file, "old").unwrap();
    let index = Arc::new(RwLock::new(Snapshot::default()));
    let (tx, _rx) = mpsc::channel();
    let mut engine = Engine::start(dir.path(), tx, index.clone()).unwrap();
    fs::remove_file(file).unwrap();
    fs::set_permissions(&child, fs::Permissions::from_mode(0)).unwrap();
    let restricted = fs::read_dir(&child).is_err();
    let root = engine.root.clone();
    let result = engine.reconcile(&root, false);
    fs::set_permissions(&child, fs::Permissions::from_mode(0o700)).unwrap();
    result.unwrap();
    if restricted {
        assert_eq!(index.read().unwrap().bytes, 3);
        assert_eq!(engine.pending.denied.len(), 1);
        engine.pending.denied.values_mut().next().unwrap().0 = Instant::now();
        engine.process(false).unwrap();
        assert!(engine.pending.denied.is_empty());
    }
    assert!(index.read().unwrap().files.is_empty());
}
