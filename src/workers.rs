use crate::index::{FileInfo, metadata};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::PathBuf,
    sync::mpsc,
    thread,
};

type ResultEntry = (PathBuf, io::Result<Option<FileInfo>>);
type Job = (PathBuf, mpsc::Sender<ResultEntry>);

pub(crate) struct Workers {
    queues: Vec<mpsc::SyncSender<Job>>,
    threads: Vec<thread::JoinHandle<()>>,
}

impl Workers {
    pub fn start(count: usize) -> io::Result<Self> {
        let mut pool = Self {
            queues: vec![],
            threads: vec![],
        };
        for id in 0..count {
            let (tx, rx) = mpsc::sync_channel::<Job>(256);
            let thread = thread::Builder::new()
                .name(format!("index-{id}"))
                .spawn(move || {
                    for (path, reply) in rx {
                        let info = metadata(&path);
                        if reply.send((path, info)).is_err() {
                            break;
                        }
                    }
                })?;
            pool.queues.push(tx);
            pool.threads.push(thread);
        }
        Ok(pool)
    }

    // Dropping the last reply sender closes this batch even if a worker panics.
    pub fn read(&self, paths: impl IntoIterator<Item = PathBuf>) -> io::Result<Vec<ResultEntry>> {
        let (tx, rx) = mpsc::channel();
        let mut sent = 0;
        for path in paths {
            let mut hash = DefaultHasher::new();
            path.hash(&mut hash);
            let queue = &self.queues[hash.finish() as usize % self.queues.len()];
            queue
                .send((path, tx.clone()))
                .map_err(|_| io::Error::other("Worker stopped"))?;
            sent += 1;
        }
        drop(tx);
        let results: Vec<_> = rx.into_iter().collect();
        if results.len() != sent {
            return Err(io::Error::other("Worker failed during indexing"));
        }
        Ok(results)
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        self.queues.clear();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}
