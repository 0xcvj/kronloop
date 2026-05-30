use notify::{Event, EventKind, RecursiveMode, Watcher};
use std::path::Path;
use std::sync::mpsc::channel;
use tauri::{AppHandle, Emitter};

pub fn start_watcher(app: AppHandle, data_dir: &Path) {
    let (tx, rx) = channel::<notify::Result<Event>>();
    let data_dir = data_dir.to_path_buf();
    std::thread::spawn(move || {
        let mut watcher = match notify::recommended_watcher(move |res| {
            let _ = tx.send(res);
        }) {
            Ok(w) => w,
            Err(e) => {
                tracing::error!("watcher create failed: {e}");
                return;
            }
        };
        if let Err(e) = watcher.watch(&data_dir.join("logs"), RecursiveMode::NonRecursive) {
            tracing::error!("watcher watch failed: {e}");
            return;
        }
        for event in rx.into_iter().flatten() {
            if matches!(event.kind, EventKind::Modify(_) | EventKind::Create(_)) {
                for path in event.paths {
                    let _ = app.emit("log_touched", path.to_string_lossy().to_string());
                }
            }
        }
    });
}

pub fn start_db_watcher(app: AppHandle, db_path: &Path) {
    let (tx, rx) = channel::<notify::Result<Event>>();
    // Watch the DB file's PARENT directory (not the file itself) — SQLite WAL
    // mode writes to kronloop.db-wal and kronloop.db-shm, and rename-on-write can
    // confuse watchers attached directly to the file inode.
    let parent = match db_path.parent() {
        Some(p) => p.to_path_buf(),
        None => {
            tracing::error!("db_path has no parent: {}", db_path.display());
            return;
        }
    };
    let db_filename = db_path.file_name().map(|n| n.to_os_string());

    std::thread::spawn(move || {
        let mut watcher = match notify::recommended_watcher(move |res| {
            let _ = tx.send(res);
        }) {
            Ok(w) => w,
            Err(e) => {
                tracing::error!("db watcher create failed: {e}");
                return;
            }
        };
        if let Err(e) = watcher.watch(&parent, RecursiveMode::NonRecursive) {
            tracing::error!("db watcher watch failed: {e}");
            return;
        }
        let mut last_emit = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(1))
            .unwrap_or_else(std::time::Instant::now);
        for event in rx.into_iter().flatten() {
            if !matches!(event.kind, EventKind::Modify(_) | EventKind::Create(_)) {
                continue;
            }
            // Only react when the event touched kronloop.db (or its WAL/SHM siblings).
            let touched_db = event
                .paths
                .iter()
                .any(|p| match (&db_filename, p.file_name()) {
                    (Some(want), Some(got)) => {
                        let got = got.to_string_lossy();
                        let want = want.to_string_lossy();
                        got == want || got.starts_with(&*want) // matches kronloop.db, kronloop.db-wal, kronloop.db-shm
                    }
                    _ => false,
                });
            if !touched_db {
                continue;
            }
            // Debounce: don't emit faster than once per 250ms.
            if last_emit.elapsed() < std::time::Duration::from_millis(250) {
                continue;
            }
            last_emit = std::time::Instant::now();
            let _ = app.emit("jobs_changed", ());
        }
    });
}
