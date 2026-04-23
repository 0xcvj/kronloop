mod lock;
mod log_writer;
mod spawn;
mod timeout;

fn main() {
    eprintln!("relay-run: not implemented yet");
    std::process::exit(2);
}

#[cfg(test)]
mod spawn_tests {
    use super::spawn::*;
    use std::path::PathBuf;

    fn fixture_sh() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/fake-claude/fake-claude.sh")
    }

    #[tokio::test]
    async fn spawn_captures_stdout_stderr_and_exit() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("run.log");
        let mut env = std::collections::BTreeMap::new();
        env.insert("FAKE_CLAUDE_STDOUT".into(), "hello world".into());
        env.insert("FAKE_CLAUDE_STDERR".into(), "a warning".into());
        env.insert("FAKE_CLAUDE_EXIT".into(), "7".into());

        let outcome = spawn_and_stream(SpawnSpec {
            program: fixture_sh(),
            args: vec!["-p".into(), "noop".into()],
            cwd: None,
            env,
            log_path: log.clone(),
            timeout: std::time::Duration::from_secs(5),
        }).await.unwrap();

        assert_eq!(outcome.exit_code, 7);
        assert!(!outcome.timed_out);
        let body = std::fs::read_to_string(&log).unwrap();
        assert!(body.contains("hello world"));
        assert!(body.contains("a warning"));
    }
}

#[cfg(test)]
mod timeout_tests {
    use super::spawn::*;
    use std::path::PathBuf;
    use std::time::Duration;

    fn fixture_sh() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/fake-claude/fake-claude.sh")
    }

    #[tokio::test]
    async fn timeout_produces_124() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("run.log");
        let mut env = std::collections::BTreeMap::new();
        env.insert("FAKE_CLAUDE_SLEEP".into(), "10".into());

        let outcome = spawn_and_stream(SpawnSpec {
            program: fixture_sh(),
            args: vec![],
            cwd: None,
            env,
            log_path: log,
            timeout: Duration::from_millis(300),
        }).await.unwrap();
        assert!(outcome.timed_out);
        assert_eq!(outcome.exit_code, 124);
    }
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
