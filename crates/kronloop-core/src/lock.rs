//! Advisory bot and host-upkeep locks. Acquire before opening a write transaction.
use crate::{paths::Dirs, CoreError, CoreResult};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const BOT_LOCK_WAIT: Duration = Duration::from_secs(900);
const POLL: Duration = Duration::from_secs(2);

/// The upkeep lock's poll interval. Test hook (debug builds only, like
/// `KRONLOOP_BOT_LOCK_WAIT_MS`): `KRONLOOP_UPKEEP_POLL_MS`.
fn upkeep_poll() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(ms) = std::env::var("KRONLOOP_UPKEEP_POLL_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
    {
        return Duration::from_millis(ms);
    }
    POLL
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockMode {
    Shared,
    Exclusive,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LockRecord {
    pub runner_pid: u32,
    /// OS process creation identity, not a wall-clock observation (detects PID reuse).
    pub runner_started_at: i64,
    pub child_pgid: Option<i32>,
    /// Creation identity of the group leader. Legacy records are unverifiable.
    #[serde(default)]
    pub child_started_at: Option<i64>,
    pub run_id: Option<String>,
}

pub enum LockAttempt {
    Acquired(BotLock),
    Busy(Option<LockRecord>),
}

pub struct BotLock {
    file: File,
    mode: LockMode,
    previous: Option<LockRecord>,
    reader_dir: PathBuf,
    reader_record: std::sync::Mutex<Option<PathBuf>>,
}

fn open_lock(path: &Path) -> CoreResult<File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok(options.open(path)?)
}

fn read_record(mut file: &File) -> Option<LockRecord> {
    file.seek(SeekFrom::Start(0)).ok()?;
    // A damaged record must not make an otherwise usable lock unusable.
    serde_json::from_reader(file.take(64 * 1024)).ok()
}

impl BotLock {
    pub fn try_acquire(dirs: &Dirs, bot_id: &str, mode: LockMode) -> CoreResult<LockAttempt> {
        let file = open_lock(&dirs.bot_lock_path(bot_id))?;
        let result = match mode {
            LockMode::Shared => FileExt::try_lock_shared(&file),
            LockMode::Exclusive => FileExt::try_lock_exclusive(&file),
        };
        match result {
            Ok(()) => {
                let previous = read_record(&file);
                Ok(LockAttempt::Acquired(Self {
                    file,
                    mode,
                    previous,
                    reader_dir: dirs.bot_lock_path(bot_id).with_extension("readers"),
                    reader_record: std::sync::Mutex::new(None),
                }))
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                // A shared probe distinguishes readers from an exclusive
                // holder. Readers never own the common record, so do not
                // attribute their contention to an old exclusive run.
                let record =
                    if mode == LockMode::Exclusive && FileExt::try_lock_shared(&file).is_ok() {
                        let _ = FileExt::unlock(&file);
                        None
                    } else {
                        read_record(&file)
                    };
                Ok(LockAttempt::Busy(record))
            }
            Err(error) => Err(error.into()),
        }
    }

    pub async fn acquire_within(
        dirs: &Dirs,
        bot_id: &str,
        mode: LockMode,
        wait: Duration,
    ) -> CoreResult<LockAttempt> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let attempt = Self::try_acquire(dirs, bot_id, mode)?;
            if matches!(attempt, LockAttempt::Acquired(_))
                || tokio::time::Instant::now() >= deadline
            {
                return Ok(attempt);
            }
            tokio::time::sleep_until((tokio::time::Instant::now() + POLL).min(deadline)).await;
        }
    }

    /// Only an exclusive holder may replace the common lock record.
    pub fn write_record(&self, rec: &LockRecord) -> CoreResult<()> {
        if self.mode != LockMode::Exclusive {
            return Err(CoreError::Config(
                "shared lock cannot replace the lock record".into(),
            ));
        }
        let bytes = serde_json::to_vec(rec).map_err(|e| CoreError::Internal(e.to_string()))?;
        let mut file = &self.file;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&bytes)?;
        file.set_len(bytes.len() as u64)?;
        file.sync_data()?;
        Ok(())
    }

    /// Call after the child group has been stopped, before releasing the bot
    /// lock. Drop alone retains the record for recovery after an incomplete run.
    pub fn clear_child_record(&self) -> CoreResult<()> {
        if self.mode == LockMode::Exclusive {
            self.file.set_len(0)?;
            self.file.sync_data()?;
        } else if let Some(path) = self
            .reader_record
            .lock()
            .expect("reader record mutex")
            .as_ref()
        {
            match std::fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    pub fn previous_record(&self) -> Option<&LockRecord> {
        self.previous.as_ref()
    }

    /// Shared holders keep separate records so concurrent readers never overwrite
    /// each other's child group. A killed reader leaves its record for recovery.
    pub fn track_child(&self, rec: &LockRecord) -> CoreResult<()> {
        if self.mode == LockMode::Exclusive {
            return self.write_record(rec);
        }
        std::fs::create_dir_all(&self.reader_dir)?;
        let path = self.reader_path(rec);
        let bytes = serde_json::to_vec(rec).map_err(|e| CoreError::Internal(e.to_string()))?;
        let mut file = open_lock(&path)?;
        file.write_all(&bytes)?;
        file.set_len(bytes.len() as u64)?;
        file.sync_data()?;
        *self.reader_record.lock().expect("reader record mutex") = Some(path);
        Ok(())
    }

    pub fn previous_readers(&self) -> CoreResult<Vec<LockRecord>> {
        let entries = match std::fs::read_dir(&self.reader_dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(error) => return Err(error.into()),
        };
        let mut records = vec![];
        for entry in entries {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                if let Some(record) = read_record(&File::open(entry.path())?) {
                    records.push(record);
                }
            }
        }
        Ok(records)
    }

    pub fn clear_reader(&self, rec: &LockRecord) -> CoreResult<()> {
        match std::fs::remove_file(self.reader_path(rec)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    fn reader_path(&self, rec: &LockRecord) -> PathBuf {
        self.reader_dir
            .join(format!("{}-{}.json", rec.runner_pid, rec.runner_started_at))
    }
}

impl Drop for BotLock {
    fn drop(&mut self) {
        if let Some(path) = self
            .reader_record
            .get_mut()
            .expect("reader record mutex")
            .take()
        {
            let _ = std::fs::remove_file(path);
        }
        let _ = FileExt::unlock(&self.file);
    }
}

pub struct UpkeepLock {
    file: File,
}

impl UpkeepLock {
    pub async fn acquire_within(dirs: &Dirs, wait: Duration) -> CoreResult<Option<Self>> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let file = open_lock(&dirs.upkeep_lock_path())?;
            match FileExt::try_lock_exclusive(&file) {
                Ok(()) => return Ok(Some(Self { file })),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error.into()),
            }
            if tokio::time::Instant::now() >= deadline {
                return Ok(None);
            }
            tokio::time::sleep_until((tokio::time::Instant::now() + upkeep_poll()).min(deadline))
                .await;
        }
    }
}

impl Drop for UpkeepLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}

/// The per-job run lock (`Dirs::lock_path`). The runner holds it for the
/// whole run, so a lock taken without waiting proves no runner of that job
/// is live. Moved here from `kronloop-run` so reconcile in the CLI and the
/// app can share [`crate::run::close_stale_runs_unlocked`].
pub struct JobLock {
    file: File,
}

impl JobLock {
    /// Try to acquire an exclusive, non-blocking advisory lock on `path`.
    /// Returns `Ok(None)` if another process already holds it.
    pub fn try_acquire(path: &Path) -> anyhow::Result<Option<Self>> {
        use anyhow::Context;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).with_context(|| format!("mkdir {parent:?}"))?;
        }
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(path)?;
        match FileExt::try_lock_exclusive(&file) {
            Ok(()) => Ok(Some(Self { file })),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}

impl Drop for JobLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dirs(root: &std::path::Path) -> Dirs {
        Dirs {
            data: root.into(),
            prompts: root.join("prompts"),
            logs: root.join("logs"),
            runs: root.join("runs"),
            backups: root.join("backups"),
            kronbots: root.join("kronbots"),
        }
    }
    #[test]
    fn shared_locks_coexist_exclusive_excludes() {
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        let LockAttempt::Acquired(first) =
            BotLock::try_acquire(&d, "bot", LockMode::Shared).unwrap()
        else {
            panic!("first shared lock")
        };
        let LockAttempt::Acquired(second) =
            BotLock::try_acquire(&d, "bot", LockMode::Shared).unwrap()
        else {
            panic!("second shared lock")
        };
        assert!(matches!(
            BotLock::try_acquire(&d, "bot", LockMode::Exclusive).unwrap(),
            LockAttempt::Busy(_)
        ));
        drop(first);
        drop(second);
        let LockAttempt::Acquired(writer) =
            BotLock::try_acquire(&d, "bot", LockMode::Exclusive).unwrap()
        else {
            panic!("writer lock")
        };
        assert!(matches!(
            BotLock::try_acquire(&d, "bot", LockMode::Shared).unwrap(),
            LockAttempt::Busy(_)
        ));
        writer
            .write_record(&LockRecord {
                runner_pid: 42,
                runner_started_at: 123,
                child_pgid: Some(43),
                child_started_at: Some(123),
                run_id: Some("run-1".into()),
            })
            .unwrap();
        assert!(
            matches!(BotLock::try_acquire(&d,"bot",LockMode::Exclusive).unwrap(),LockAttempt::Busy(Some(r)) if r.run_id.as_deref()==Some("run-1"))
        );
        drop(writer);
        let LockAttempt::Acquired(next) =
            BotLock::try_acquire(&d, "bot", LockMode::Exclusive).unwrap()
        else {
            panic!("next lock")
        };
        assert_eq!(next.previous_record().unwrap().runner_pid, 42);
    }
    #[tokio::test]
    async fn bounded_wait_and_upkeep_release() {
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        let first = UpkeepLock::acquire_within(&d, Duration::ZERO)
            .await
            .unwrap()
            .unwrap();
        assert!(UpkeepLock::acquire_within(&d, Duration::from_millis(30))
            .await
            .unwrap()
            .is_none());
        drop(first);
        assert!(UpkeepLock::acquire_within(&d, Duration::ZERO)
            .await
            .unwrap()
            .is_some());
        let LockAttempt::Acquired(first) =
            BotLock::try_acquire(&d, "bot", LockMode::Exclusive).unwrap()
        else {
            panic!("lock")
        };
        let started = std::time::Instant::now();
        assert!(matches!(
            BotLock::acquire_within(&d, "bot", LockMode::Exclusive, Duration::from_millis(30))
                .await
                .unwrap(),
            LockAttempt::Busy(_)
        ));
        assert!(started.elapsed() >= Duration::from_millis(30));
        drop(first);
    }
    #[test]
    fn shared_holder_cannot_replace_exclusive_record() {
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        let LockAttempt::Acquired(lock) =
            BotLock::try_acquire(&d, "bot", LockMode::Shared).unwrap()
        else {
            panic!("lock")
        };
        assert!(lock
            .write_record(&LockRecord {
                runner_pid: 1,
                runner_started_at: 1,
                child_pgid: None,
                child_started_at: None,
                run_id: None
            })
            .is_err());
    }
}
