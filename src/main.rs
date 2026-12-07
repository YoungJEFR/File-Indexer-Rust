use chrono::{DateTime, Utc};
use file_indexer::{FileIndexer, Snapshot};
use std::{
    io::{self, BufRead},
    sync::mpsc,
    thread,
    time::Duration,
};

fn print_index(snapshot: Snapshot) {
    println!(
        "Количество файлов: {}\nКоличество байт: {}\nКоличество ошибок: {}",
        snapshot.files.len(),
        snapshot.bytes,
        snapshot.errors
    );
    for (path, info) in snapshot.files {
        let modified: DateTime<Utc> = info.modified.into();
        println!(
            "{} — {} байт, {}",
            path.display(),
            info.size,
            modified.to_rfc3339()
        );
    }
}

fn main() -> io::Result<()> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    loop {
        println!("Введите путь к папке (пустая строка для выхода):");
        let Ok(line) = rx.recv() else { return Ok(()) };
        let line = line?;
        if line.is_empty() {
            return Ok(());
        }
        let mut service = match FileIndexer::start(line.trim_matches('"')) {
            Ok(service) => service,
            Err(e) => {
                eprintln!("Ошибка запуска: {e}");
                continue;
            }
        };
        print_index(service.snapshot());
        println!("Нажмите Enter, чтобы завершить наблюдение.");
        let mut eof = false;
        while !service.is_finished() {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(line) => {
                    line?;
                    break;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    eof = true;
                    break;
                }
            }
        }
        if let Err(e) = service.shutdown() {
            eprintln!("Наблюдение завершилось с ошибкой: {e}");
        }
        println!("Итоговое состояние:");
        print_index(service.snapshot());
        if eof {
            return Ok(());
        }
    }
}
