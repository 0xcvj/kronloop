use chrono::Utc;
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
        let ts = Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ");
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
