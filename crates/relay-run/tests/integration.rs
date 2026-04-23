use sha2::Digest as _;
use std::process::Command;

fn bin() -> std::path::PathBuf {
    let mut p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.pop();
    p.pop();
    p.push("target");
    p.push(if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    });
    p.push("relay-run");
    p
}

fn fixture_fake_claude_dir() -> std::path::PathBuf {
    let mut p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.pop();
    p.pop();
    p.push("tests");
    p.push("fixtures");
    p.push("fake-claude");
    p
}

fn bootstrap(dir: &std::path::Path, name: &str, cron: &str, prompt: &str, timeout: i64) {
    let migration_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("relay-core/migrations/0001_init.sql");
    let migration = std::fs::read_to_string(&migration_path).unwrap();
    let migration_bytes = std::fs::read(&migration_path).unwrap();

    let conn = rusqlite::Connection::open(dir.join("relay.db")).unwrap();
    conn.execute_batch(&migration).unwrap();

    // Populate _sqlx_migrations so sqlx doesn't try to re-apply the migration.
    // sqlx checksum = SHA-384 of the raw migration file bytes.
    let checksum = sha2::Sha384::digest(&migration_bytes).to_vec();
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS _sqlx_migrations (\
            version         INTEGER NOT NULL PRIMARY KEY,\
            description     TEXT NOT NULL,\
            installed_on    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%S','now')),\
            success         BOOLEAN NOT NULL,\
            checksum        BLOB NOT NULL,\
            execution_time  INTEGER NOT NULL\
        )",
    )
    .unwrap();
    conn.execute(
        "INSERT OR IGNORE INTO _sqlx_migrations(version, description, success, checksum, execution_time) \
         VALUES(?1,?2,1,?3,0)",
        rusqlite::params![1i64, "init", checksum],
    ).unwrap();

    std::fs::create_dir_all(dir.join("prompts")).unwrap();
    std::fs::write(dir.join(format!("prompts/{name}-id.md")), prompt).unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO jobs(id,name,cron,prompt_path,enabled,timeout_sec,created_at,updated_at) \
         VALUES(?1,?2,?3,?4,1,?5,?6,?6)",
        rusqlite::params![
            format!("{name}-id"),
            name,
            cron,
            dir.join(format!("prompts/{name}-id.md"))
                .to_string_lossy()
                .to_string(),
            timeout,
            now,
        ],
    )
    .unwrap();
}

#[test]
fn job_not_found_exits_2() {
    let tmp = tempfile::tempdir().unwrap();
    let out = Command::new(bin())
        .env("RELAY_DATA_DIR", tmp.path())
        .env("PATH", fixture_fake_claude_dir())
        .arg("does-not-exist")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn missing_claude_exits_127_and_logs_path() {
    let tmp = tempfile::tempdir().unwrap();
    bootstrap(tmp.path(), "job1", "* * * * *", "hi", 60);
    let out = Command::new(bin())
        .env("RELAY_DATA_DIR", tmp.path())
        .env("PATH", "")
        .arg("job1")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(127));
    let logs: Vec<_> = std::fs::read_dir(tmp.path().join("logs"))
        .unwrap()
        .collect();
    assert!(!logs.is_empty());
    let contents = std::fs::read_to_string(logs[0].as_ref().unwrap().path()).unwrap();
    assert!(contents.contains("PATH="));
}

#[test]
fn happy_path_exits_0_and_writes_log() {
    let tmp = tempfile::tempdir().unwrap();
    bootstrap(tmp.path(), "job2", "* * * * *", "hi", 60);
    let fake_dir = fixture_fake_claude_dir();
    let bin_dir = tmp.path().join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(fake_dir.join("fake-claude.sh"), bin_dir.join("claude")).unwrap();
    #[cfg(windows)]
    std::fs::copy(fake_dir.join("fake-claude.cmd"), bin_dir.join("claude.cmd")).unwrap();

    // Include system dirs so bash is findable when the shebang script runs.
    let test_path = format!("{}:/usr/bin:/bin", bin_dir.display());
    let out = Command::new(bin())
        .env("RELAY_DATA_DIR", tmp.path())
        .env("PATH", &test_path)
        .env("FAKE_CLAUDE_STDOUT", "hello from fake")
        .arg("job2")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let logs: Vec<_> = std::fs::read_dir(tmp.path().join("logs"))
        .unwrap()
        .collect();
    let contents = std::fs::read_to_string(logs[0].as_ref().unwrap().path()).unwrap();
    assert!(contents.contains("hello from fake"));
}

#[test]
fn concurrent_second_run_exits_5() {
    let tmp = tempfile::tempdir().unwrap();
    bootstrap(tmp.path(), "job3", "* * * * *", "hi", 60);
    let fake_dir = fixture_fake_claude_dir();
    let bin_dir = tmp.path().join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(fake_dir.join("fake-claude.sh"), bin_dir.join("claude")).unwrap();
    #[cfg(windows)]
    std::fs::copy(fake_dir.join("fake-claude.cmd"), bin_dir.join("claude.cmd")).unwrap();

    // Include system dirs so bash is findable when the shebang script runs.
    let test_path = format!("{}:/usr/bin:/bin", bin_dir.display());
    let first = Command::new(bin())
        .env("RELAY_DATA_DIR", tmp.path())
        .env("PATH", &test_path)
        .env("FAKE_CLAUDE_SLEEP", "2")
        .arg("job3")
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let second = Command::new(bin())
        .env("RELAY_DATA_DIR", tmp.path())
        .env("PATH", &test_path)
        .arg("job3")
        .output()
        .unwrap();
    assert_eq!(second.status.code(), Some(5));
    let _ = first.wait_with_output();
}
