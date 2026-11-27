use chrono::Utc;
use kronloop_core::memory::localtime;
use std::path::Path;
use tokio::fs::{File, OpenOptions};
use tokio::io::{AsyncWriteExt, BufWriter};

#[derive(Copy, Clone)]
pub enum Stream {
    Stdout,
    Stderr,
}

pub struct TimestampingWriter {
    inner: BufWriter<File>,
}

impl TimestampingWriter {
    pub async fn open(path: &Path) -> std::io::Result<Self> {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .await?;
        Ok(Self {
            inner: BufWriter::new(f),
        })
    }

    pub async fn write_line(&mut self, line: &[u8], stream: Stream) -> std::io::Result<()> {
        // Device time for people reading the log (owner rule 2026-11-27).
        let now = Utc::now();
        let ts = localtime::log_stamp(now.timestamp_millis())
            .unwrap_or_else(|| now.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string());
        let tag = match stream {
            Stream::Stdout => "OUT",
            Stream::Stderr => "ERR",
        };
        let prefix = format!("[{ts}] {tag} ");
        self.inner.write_all(prefix.as_bytes()).await?;
        self.inner.write_all(line).await?;
        if !line.ends_with(b"\n") {
            self.inner.write_all(b"\n").await?;
        }
        self.inner.flush().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `[2026-11-27 09:41:03.123 +01:00] OUT text`: local wall time with its
    /// offset, and the `"] OUT "` split that `consolidate::log_stdout` uses
    /// still finds the text.
    #[tokio::test]
    async fn line_stamp_is_local_time_with_offset() {
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let mut w = TimestampingWriter::open(tmp.path()).await.unwrap();
        w.write_line(b"hello", Stream::Stdout).await.unwrap();
        drop(w);
        let s = std::fs::read_to_string(tmp.path()).unwrap();
        let line = s.lines().next().unwrap();
        let (stamp, text) = line.split_once("] OUT ").unwrap();
        assert_eq!(text, "hello");
        let stamp = stamp.strip_prefix('[').unwrap();
        // "YYYY-MM-DD HH:MM:SS.mmm +HH:MM"
        let t = chrono::DateTime::parse_from_str(stamp, "%Y-%m-%d %H:%M:%S%.3f %:z")
            .unwrap_or_else(|e| panic!("{stamp}: {e}"));
        assert_eq!(stamp.len(), 30, "{stamp}");
        let age = Utc::now().timestamp_millis() - t.timestamp_millis();
        assert!((0..60_000).contains(&age), "{stamp}");
    }
}
