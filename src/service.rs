use crate::{
    Snapshot,
    engine::{Engine, Message},
};
use std::{
    io,
    path::Path,
    sync::{Arc, RwLock, mpsc},
    thread,
    time::Duration,
};

pub struct FileIndexer {
    index: Arc<RwLock<Snapshot>>,
    tx: mpsc::Sender<Message>,
    thread: Option<thread::JoinHandle<io::Result<()>>>,
}

impl FileIndexer {
    pub fn start(root: impl AsRef<Path>) -> io::Result<Self> {
        let mut attempts = 0;
        loop {
            match Self::launch(root.as_ref()) {
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied && attempts < 2 => {
                    attempts += 1;
                    thread::sleep(Duration::from_millis(200));
                }
                result => return result,
            }
        }
    }
    fn launch(root: &Path) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let index = Arc::new(RwLock::new(Snapshot::default()));
        let mut engine = Engine::start(root, tx.clone(), index.clone())?;
        let thread = thread::Builder::new()
            .name("file-indexer".into())
            .spawn(move || engine.run(rx))?;
        Ok(Self {
            index,
            tx,
            thread: Some(thread),
        })
    }
    pub fn snapshot(&self) -> Snapshot {
        self.index.read().unwrap().clone()
    }
    pub fn is_finished(&self) -> bool {
        self.thread
            .as_ref()
            .is_none_or(thread::JoinHandle::is_finished)
    }
    pub fn shutdown(&mut self) -> io::Result<()> {
        if let Some(thread) = self.thread.take() {
            let _ = self.tx.send(Message::Stop);
            thread
                .join()
                .map_err(|_| io::Error::other("Indexer thread failed"))??;
        }
        Ok(())
    }
}
impl Drop for FileIndexer {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}
