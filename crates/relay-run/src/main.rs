mod lock;
mod log_writer;

fn main() {
    eprintln!("relay-run: not implemented yet");
    std::process::exit(2);
}

#[cfg(test)]
mod tests {
    use super::log_writer::*;
    use std::io::Read;

    #[tokio::test]
    async fn writer_prefixes_timestamps_per_line() {
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let path = tmp.path().to_path_buf();
        let mut w = TimestampingWriter::open(&path).await.unwrap();
        w.write_line(b"hello\n", Stream::Stdout).await.unwrap();
        w.write_line(b"oops\n", Stream::Stderr).await.unwrap();
        drop(w);

        let mut s = String::new();
        std::fs::File::open(&path).unwrap().read_to_string(&mut s).unwrap();
        let lines: Vec<&str> = s.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("OUT") && lines[0].contains("hello"));
        assert!(lines[1].contains("ERR") && lines[1].contains("oops"));
    }
}
