use chrono::Utc;
use kronloop_core::memory::localtime;
use std::path::Path;
use tokio::fs::{File, OpenOptions};
use tokio::io::{AsyncWriteExt, BufWriter};

#[derive(Copy, Clone)]
pub enum Stream {
    Stdout,
    Stderr,
    /// A line Kronloop itself writes (ask first, warnings, bookkeeping),
    /// not the CLI's output: tagged `KRL`, so it doesn't read as an error.
    Kronloop,
}

/// Secret values shorter than this are not masked: they would hide ordinary
/// words in the log and protect little.
pub const MIN_MASK_LEN: usize = 8;

pub struct TimestampingWriter {
    inner: BufWriter<File>,
    /// Exact values replaced by `***` in every written line, longest first.
    masks: Vec<Vec<u8>>,
}

impl TimestampingWriter {
    pub async fn open(path: &Path) -> std::io::Result<Self> {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        // Run logs may hold whatever the CLI prints; owner-only on unix.
        #[cfg(unix)]
        options.mode(0o600);
        let f = options.open(path).await?;
        Ok(Self {
            inner: BufWriter::new(f),
            masks: Vec::new(),
        })
    }

    /// Mask these values (the secrets injected into the child) as `***` in
    /// every line. Values under [`MIN_MASK_LEN`] characters are ignored.
    pub fn with_masks(mut self, values: impl IntoIterator<Item = String>) -> Self {
        let mut masks: Vec<Vec<u8>> = values
            .into_iter()
            .filter(|value| value.chars().count() >= MIN_MASK_LEN)
            .map(String::into_bytes)
            .collect();
        masks.sort_by_key(|mask| std::cmp::Reverse(mask.len()));
        masks.dedup();
        self.masks = masks;
        self
    }

    pub async fn write_line(&mut self, line: &[u8], stream: Stream) -> std::io::Result<()> {
        // Device time for people reading the log (owner rule 2026-11-27).
        let now = Utc::now();
        let ts = localtime::log_stamp(now.timestamp_millis())
            .unwrap_or_else(|| now.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string());
        let tag = match stream {
            Stream::Stdout => "OUT",
            Stream::Stderr => "ERR",
            Stream::Kronloop => "KRL",
        };
        let prefix = format!("[{ts}] {tag} ");
        self.inner.write_all(prefix.as_bytes()).await?;
        let masked;
        let line = if self.masks.is_empty() {
            line
        } else {
            masked = mask_line(line, &self.masks);
            &masked[..]
        };
        self.inner.write_all(line).await?;
        if !line.ends_with(b"\n") {
            self.inner.write_all(b"\n").await?;
        }
        self.inner.flush().await
    }
}

/// `text` with every secret value of at least [`MIN_MASK_LEN`] characters
/// replaced by `***`, the way the run log masks them.
pub fn mask_text(text: &str, values: &[String]) -> String {
    let mut masks: Vec<Vec<u8>> = values
        .iter()
        .filter(|value| value.chars().count() >= MIN_MASK_LEN)
        .map(|value| value.as_bytes().to_vec())
        .collect();
    masks.sort_by_key(|mask| std::cmp::Reverse(mask.len()));
    masks.dedup();
    String::from_utf8_lossy(&mask_line(text.as_bytes(), &masks)).into_owned()
}

/// Replace every exact occurrence of each mask (longest first) with `***`.
fn mask_line(line: &[u8], masks: &[Vec<u8>]) -> Vec<u8> {
    let mut out = line.to_vec();
    for mask in masks {
        if mask.is_empty() || out.len() < mask.len() {
            continue;
        }
        let mut next = Vec::with_capacity(out.len());
        let mut i = 0;
        while i < out.len() {
            if out[i..].starts_with(mask) {
                next.extend_from_slice(b"***");
                i += mask.len();
            } else {
                next.push(out[i]);
                i += 1;
            }
        }
        out = next;
    }
    out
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

    /// Injected secret values (8+ characters) never reach the log as-is.
    #[tokio::test]
    async fn masks_secret_values_in_each_line() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("run.log");
        let mut w = TimestampingWriter::open(&path)
            .await
            .unwrap()
            .with_masks(["ghp_secret_token_value".to_string(), "short".to_string()]);
        w.write_line(
            b"token=ghp_secret_token_value and again ghp_secret_token_value\n",
            Stream::Stdout,
        )
        .await
        .unwrap();
        w.write_line(b"short stays", Stream::Stderr).await.unwrap();
        drop(w);
        let s = std::fs::read_to_string(&path).unwrap();
        assert!(!s.contains("ghp_secret_token_value"), "{s}");
        assert!(s.contains("OUT token=*** and again ***\n"), "{s}");
        assert!(s.contains("ERR short stays\n"), "{s}");
    }

    /// Kronloop's own lines are `KRL`; the CLI's stderr stays `ERR`.
    #[tokio::test]
    async fn kronloop_lines_are_krl_and_stderr_is_err() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("run.log");
        let mut w = TimestampingWriter::open(&path).await.unwrap();
        w.write_line(b"ask first: denied by app", Stream::Kronloop)
            .await
            .unwrap();
        w.write_line(b"not signed in", Stream::Stderr)
            .await
            .unwrap();
        drop(w);
        let s = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = s.lines().collect();
        assert!(lines[0].ends_with("] KRL ask first: denied by app"), "{s}");
        assert!(lines[1].ends_with("] ERR not signed in"), "{s}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn new_log_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("logs").join("run.log");
        let mut w = TimestampingWriter::open(&path).await.unwrap();
        w.write_line(b"x", Stream::Stdout).await.unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{mode:o}");
    }
}
