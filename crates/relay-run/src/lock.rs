use anyhow::Context;
use fs2::FileExt;
use std::fs::{File, OpenOptions};
use std::path::Path;

pub struct JobLock {
    file: File,
}

impl JobLock {
    /// Try to acquire an exclusive, non-blocking advisory lock on `path`.
    /// Returns `Ok(None)` if another process already holds it.
    pub fn try_acquire(path: &Path) -> anyhow::Result<Option<Self>> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).with_context(|| format!("mkdir {parent:?}"))?;
        }
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(path)?;
        match file.try_lock_exclusive() {
            Ok(()) => Ok(Some(Self { file })),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}

impl Drop for JobLock {
    fn drop(&mut self) {
        // fs2::FileExt::unlock, not std::fs::File::unlock (stable since 1.89).
        #[allow(clippy::incompatible_msrv)]
        let _ = self.file.unlock();
    }
}
