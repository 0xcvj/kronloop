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
