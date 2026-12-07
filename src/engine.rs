use crate::{Snapshot, index::markdown, scan::scan, workers::Workers};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher, event::ModifyKind};
use same_file::Handle;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, RwLock, mpsc},
    time::{Duration, Instant},
};

const QUIET: Duration = Duration::from_millis(500);
const DIRECTORY_DELAY: Duration = Duration::from_secs(60);

pub(crate) enum Message {
    Event(notify::Result<Event>),
    Stop,
}

#[derive(Default)]
struct Pending {
    changes: BTreeMap<PathBuf, Instant>,
    scans: BTreeSet<PathBuf>,
    files: BTreeMap<PathBuf, (Instant, u32)>,
    denied: BTreeMap<PathBuf, (Instant, u32)>,
}

impl Pending {
    fn rescan(&mut self, path: PathBuf) {
        if path.ancestors().any(|p| self.scans.contains(p)) {
            return;
        }
        self.scans.retain(|p| !p.starts_with(&path));
        self.scans.insert(path);
    }
    fn changed(&mut self, path: PathBuf, modify: bool, now: Instant) {
        if modify {
            self.changes.insert(path, now + QUIET);
        } else {
            self.changes.insert(path, now);
        }
    }
}

pub(crate) struct Engine {
    root: PathBuf,
    identity: Handle,
    watcher: RecommendedWatcher,
    watched: BTreeSet<PathBuf>,
    workers: Workers,
    index: Arc<RwLock<Snapshot>>,
    pending: Pending,
}

fn watch_error(error: notify::Error) -> io::Error {
    match error.kind {
        notify::ErrorKind::Io(e) => e,
        _ => io::Error::other(error.to_string()),
    }
}

impl Engine {
    pub fn start(
        root: &Path,
        tx: mpsc::Sender<Message>,
        index: Arc<RwLock<Snapshot>>,
    ) -> io::Result<Self> {
        if !fs::symlink_metadata(root)?.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Укажите обычную папку без символической ссылки",
            ));
        }
        let root = root.canonicalize()?;
        let identity = Handle::from_path(&root)?;
        let watcher = notify::recommended_watcher(move |event| {
            let _ = tx.send(Message::Event(event));
        })
        .map_err(watch_error)?;
        let mut engine = Self {
            root: root.clone(),
            identity,
            watcher,
            watched: BTreeSet::new(),
            workers: Workers::start(3)?,
            index,
            pending: Pending::default(),
        };
        engine.reconcile(&root, true)?;
        Ok(engine)
    }

    fn check_root(&self) -> io::Result<()> {
        if !fs::symlink_metadata(&self.root)?.is_dir()
            || Handle::from_path(&self.root)? != self.identity
        {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Корневая папка перемещена или заменена",
            ));
        }
        Ok(())
    }

    // An old event can refer to a directory that has since become a link.
    fn inside(&self, path: &Path) -> bool {
        let Ok(relative) = path.strip_prefix(&self.root) else {
            return false;
        };
        let mut current = self.root.clone();
        for part in relative.components() {
            if !matches!(part, std::path::Component::Normal(_)) {
                return false;
            }
            current.push(part);
            if current != path && fs::symlink_metadata(&current).is_ok_and(|m| m.is_symlink()) {
                return false;
            }
        }
        true
    }

    fn reconcile(&mut self, dir: &Path, initial: bool) -> io::Result<()> {
        if !self.inside(dir) {
            return Ok(());
        }
        let found = scan(dir, |path| {
            if !self.watched.contains(path) {
                self.watcher
                    .watch(path, RecursiveMode::NonRecursive)
                    .map_err(watch_error)?;
                self.watched.insert(path.to_owned());
            }
            Ok(())
        })?;
        if dir == self.root {
            self.check_root()?;
            if found.denied.contains(dir) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    dir.display().to_string(),
                ));
            }
        }
        let stale: Vec<_> = self
            .watched
            .iter()
            .filter(|p| p.starts_with(dir) && !found.dirs.contains(*p) && !found.protects(p))
            .cloned()
            .collect();
        for path in stale {
            let _ = self.watcher.unwatch(&path);
            self.watched.remove(&path);
        }
        self.pending
            .denied
            .retain(|p, _| !p.starts_with(dir) || found.protects(p));
        for path in &found.denied {
            self.pending
                .denied
                .entry(path.clone())
                .or_insert((Instant::now() + DIRECTORY_DELAY, 0));
        }
        {
            let mut index = self.index.write().unwrap();
            let stale: Vec<_> = index
                .files
                .keys()
                .filter(|p| p.starts_with(dir) && !found.files.contains(*p) && !found.protects(p))
                .cloned()
                .collect();
            for path in stale {
                index.update(path.clone(), None);
                self.pending.files.remove(&path);
            }
        }
        self.read(found.files, !initial)
    }

    fn read(&mut self, paths: BTreeSet<PathBuf>, reconciliation: bool) -> io::Result<()> {
        let paths: Vec<_> = paths.into_iter().filter(|p| self.inside(p)).collect();
        for (path, result) in self.workers.read(paths)? {
            match result {
                Ok(info) => {
                    self.pending.files.remove(&path);
                    self.index.write().unwrap().update(path, info);
                }
                Err(e) => {
                    eprintln!("{}: {e}", path.display());
                    if reconciliation {
                        continue;
                    }
                    let attempts = self.pending.files.get(&path).map(|(_, n)| *n).unwrap_or(0);
                    if !self.pending.files.contains_key(&path) {
                        self.index.write().unwrap().errors += 1;
                    }
                    if attempts >= 3 {
                        self.pending.files.remove(&path);
                        self.pending.rescan(path.parent().unwrap().to_owned());
                    } else {
                        self.pending
                            .files
                            .entry(path)
                            .or_insert((Instant::now() + QUIET, 0));
                    }
                }
            }
        }
        Ok(())
    }

    fn event(&mut self, event: notify::Result<Event>) -> io::Result<()> {
        let event = event.map_err(watch_error)?;
        if event.need_rescan() || matches!(event.kind, EventKind::Any | EventKind::Other) {
            self.pending.rescan(self.root.clone());
            return Ok(());
        }
        if matches!(event.kind, EventKind::Access(_)) {
            return Ok(());
        }
        let modify =
            matches!(event.kind,EventKind::Modify(kind) if !matches!(kind,ModifyKind::Name(_)));
        for path in event.paths {
            if !self.inside(&path) {
                continue;
            }
            if path == self.root {
                self.check_root()?;
                continue;
            }
            let directory = fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir());
            let watched = self.watched.contains(&path);
            if watched && !modify {
                // A delete and recreation can share the same path but have different watches.
                let old: Vec<_> = self
                    .watched
                    .iter()
                    .filter(|p| p.starts_with(&path))
                    .cloned()
                    .collect();
                for child in old {
                    let _ = self.watcher.unwatch(&child);
                    self.watched.remove(&child);
                }
            }
            if (directory || watched || self.pending.denied.contains_key(&path))
                && (!modify || !directory || !watched || self.pending.denied.contains_key(&path))
            {
                self.pending.rescan(path.clone());
            }
            if markdown(&path) {
                self.pending.changed(path, modify, Instant::now());
            }
        }
        Ok(())
    }

    fn process(&mut self, flush: bool) -> io::Result<()> {
        let now = Instant::now();
        let mut due = BTreeSet::new();
        self.pending.changes.retain(|p, deadline| {
            if flush || *deadline <= now {
                due.insert(p.clone());
                false
            } else {
                true
            }
        });
        if !flush {
            for (path, (deadline, count)) in &mut self.pending.files {
                if *deadline <= now {
                    *count += 1;
                    *deadline = now + QUIET * (1 << *count);
                    due.insert(path.clone());
                }
            }
            let expired: Vec<_> = self
                .pending
                .denied
                .iter()
                .filter(|(_, (deadline, _))| *deadline <= now)
                .map(|(p, _)| p.clone())
                .collect();
            for path in expired {
                self.pending.rescan(path);
            }
        }
        if !due.is_empty() {
            self.read(due, false)?;
        }
        for dir in std::mem::take(&mut self.pending.scans) {
            self.reconcile(&dir, false)?;
            self.pending.denied.retain(|path, (deadline, count)| {
                if !path.starts_with(&dir) || *deadline > now {
                    return true;
                }
                *count += 1;
                if *count >= 3 {
                    eprintln!("Нет доступа после трёх проверок: {}", path.display());
                    return false;
                }
                *deadline = Instant::now() + DIRECTORY_DELAY;
                true
            });
        }
        Ok(())
    }

    pub fn run(&mut self, rx: mpsc::Receiver<Message>) -> io::Result<()> {
        let mut next_check = Instant::now();
        // ReadDirectoryChangesW can lose a batch without notify emitting a rescan event.
        let mut next_sweep = Instant::now() + Duration::from_secs(60);
        loop {
            let now = Instant::now();
            if now >= next_check {
                self.check_root()?;
                next_check = now + Duration::from_millis(500);
            }
            if cfg!(windows) && now >= next_sweep {
                for path in std::mem::take(&mut self.watched) {
                    let _ = self.watcher.unwatch(&path);
                }
                self.pending.rescan(self.root.clone());
                next_sweep = now + Duration::from_secs(60);
            }
            let wait = self
                .pending
                .changes
                .values()
                .copied()
                .chain(self.pending.files.values().map(|v| v.0))
                .chain(self.pending.denied.values().map(|v| v.0))
                .fold(next_check, Instant::min);
            let mut stop = false;
            let first = rx
                .recv_timeout(wait.saturating_duration_since(Instant::now()))
                .ok();
            for message in first.into_iter().chain(rx.try_iter().take(1023)) {
                match message {
                    Message::Event(event) => self.event(event)?,
                    Message::Stop => {
                        stop = true;
                        break;
                    }
                }
            }
            if stop {
                self.pending.rescan(self.root.clone());
            }
            self.process(stop)?;
            if stop {
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests;
