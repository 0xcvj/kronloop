//! The end of a job run (R2, R3) and the boot wait (R4), through the real
//! runner binary in a temp data dir. The webhook points at a local
//! `TcpListener` and the network probe at a local port: nothing leaves the
//! machine, and no test sleeps for real beyond a fraction of a second.
#![cfg(all(unix, debug_assertions))]

use sha2::Digest as _;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

fn bin() -> PathBuf {
    let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.pop();
    p.pop();
    p.push("target");
    p.push("debug");
    p.push("kronloop-run");
    p
}

fn test_path(tmp: &Path) -> String {
    let mut fake = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    fake.pop();
    fake.pop();
    fake.push("tests/fixtures/fake-claude/fake-claude.sh");
    let bin_dir = tmp.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::os::unix::fs::symlink(fake, bin_dir.join("claude")).unwrap();
    // /usr/bin for bash and curl.
    format!("{}:/usr/bin:/bin", bin_dir.display())
}

/// A data dir with one job `name`, migrated by a first (successful) run.
fn setup(name: &str) -> (tempfile::TempDir, String) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let migrations = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("kronloop-core/migrations");
    let specs: &[(i64, &str, &str)] = &[
        (1, "init", "0001_init.sql"),
        (2, "skip_permissions", "0002_skip_permissions.sql"),
        (3, "post_run_hook", "0003_post_run_hook.sql"),
    ];
    let conn = rusqlite::Connection::open(dir.join("kronloop.db")).unwrap();
    for (_, _, file) in specs {
        conn.execute_batch(&std::fs::read_to_string(migrations.join(file)).unwrap())
            .unwrap();
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS _sqlx_migrations (version INTEGER NOT NULL PRIMARY KEY, \
         description TEXT NOT NULL, installed_on TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%S','now')), \
         success BOOLEAN NOT NULL, checksum BLOB NOT NULL, execution_time INTEGER NOT NULL)",
    )
    .unwrap();
    for (v, desc, file) in specs {
        let checksum = sha2::Sha384::digest(std::fs::read(migrations.join(file)).unwrap()).to_vec();
        conn.execute(
            "INSERT INTO _sqlx_migrations(version, description, success, checksum, execution_time) \
             VALUES(?1,?2,1,?3,0)",
            rusqlite::params![*v, *desc, checksum],
        )
        .unwrap();
    }
    std::fs::create_dir_all(dir.join("prompts")).unwrap();
    let prompt = dir.join(format!("prompts/{name}-id.md"));
    std::fs::write(&prompt, "task").unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO jobs(id,name,cron,prompt_path,enabled,timeout_sec,created_at,updated_at) \
         VALUES(?1,?2,'* * * * *',?3,1,60,?4,?4)",
        rusqlite::params![format!("{name}-id"), name, prompt.to_string_lossy(), now],
    )
    .unwrap();
    let path = test_path(dir);
    let first = run(dir, name, &path, &[]);
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    (tmp, path)
}

fn run(dir: &Path, name: &str, path: &str, env: &[(&str, &str)]) -> std::process::Output {
    let mut c = Command::new(bin());
    c.env("KRONLOOP_DATA_DIR", dir)
        .env("PATH", path)
        .env_remove("KRONLOOP_RUN_ID")
        .env_remove("KRONLOOP_TEST_UPTIME_S")
        .env_remove("KRONLOOP_FAKE_SECRET_BACKEND");
    for (k, v) in env {
        c.env(k, v);
    }
    c.arg(name).output().unwrap()
}

fn db(dir: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(dir.join("kronloop.db")).unwrap()
}

/// Notifier `webhook`, the file store, and `KRONLOOP_ALERT_URL = url`.
fn use_webhook(dir: &Path, url: &str) {
    let secrets = dir.join("secrets.json");
    std::fs::write(
        &secrets,
        serde_json::json!({ "KRONLOOP_ALERT_URL": url }).to_string(),
    )
    .unwrap();
    std::fs::set_permissions(&secrets, std::fs::Permissions::from_mode(0o600)).unwrap();
    let conn = db(dir);
    for (k, v) in [("secrets_backend", "file"), ("memory.notifier", "webhook")] {
        conn.execute(
            "INSERT OR REPLACE INTO settings(key, value) VALUES(?1, ?2)",
            [k, v],
        )
        .unwrap();
    }
}

/// The newest run row: (id, log path).
fn newest_run(dir: &Path) -> (String, String) {
    db(dir)
        .query_row(
            "SELECT id, log_path FROM runs ORDER BY started_at DESC, id DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

/// A local HTTP server answering 200 to every request; each request's body
/// arrives on the channel. Stops when the guard drops.
struct Server {
    url: String,
    bodies: mpsc::Receiver<String>,
    stop: Arc<AtomicBool>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn server() -> Server {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/alert-topic-xyz", listener.local_addr().unwrap());
    let (tx, bodies) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    std::thread::spawn(move || {
        while !stopped.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    let mut req = Vec::new();
                    let mut buf = [0u8; 4096];
                    let body = loop {
                        let n = stream.read(&mut buf).unwrap_or(0);
                        if n == 0 {
                            break String::new();
                        }
                        req.extend_from_slice(&buf[..n]);
                        let text = String::from_utf8_lossy(&req).into_owned();
                        if let Some(end) = text.find("\r\n\r\n") {
                            let len = text[..end]
                                .lines()
                                .find_map(|l| {
                                    l.to_ascii_lowercase()
                                        .strip_prefix("content-length:")
                                        .and_then(|v| v.trim().parse::<usize>().ok())
                                })
                                .unwrap_or(0);
                            if req.len() >= end + 4 + len {
                                break text[end + 4..].to_string();
                            }
                        }
                    };
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    let _ = tx.send(body);
                }
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    });
    Server { url, bodies, stop }
}

/// The URL of a port nothing listens on.
fn closed_url() -> String {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    format!("http://{}/alert-topic-xyz", l.local_addr().unwrap())
}

#[test]
fn failing_job_posts_an_alert_and_a_succeeding_one_does_not() {
    let (tmp, path) = setup("alert-job");
    let srv = server();
    use_webhook(tmp.path(), &srv.url);

    let out = run(tmp.path(), "alert-job", &path, &[("FAKE_CLAUDE_EXIT", "3")]);
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let body = srv
        .bodies
        .recv_timeout(Duration::from_secs(5))
        .expect("no alert POST");
    let (run_id, log_path) = newest_run(tmp.path());
    assert!(body.starts_with("Kronloop on "), "{body}");
    assert!(
        body.ends_with(&format!(
            ": alert-job failed (non-zero exit, exit 3). Log: kronloopctl logs {run_id}"
        )),
        "{body}"
    );
    let log = std::fs::read_to_string(&log_path).unwrap();
    assert!(log.contains("failure alert sent (webhook)"), "{log}");
    assert!(!log.contains("alert-topic-xyz"), "the URL is never logged");

    let out = run(tmp.path(), "alert-job", &path, &[]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(
        srv.bodies.recv_timeout(Duration::from_millis(300)).is_err(),
        "success never alerts"
    );
    let (_, log_path) = newest_run(tmp.path());
    assert!(!std::fs::read_to_string(log_path).unwrap().contains("alert"));
}

#[test]
fn deferred_for_locked_secrets_alerts() {
    let (tmp, path) = setup("locked-alert");
    let srv = server();
    use_webhook(tmp.path(), &srv.url);
    db(tmp.path())
        .execute(
            "UPDATE jobs SET secret_keys='[\"SOME_SECRET\"]' WHERE name='locked-alert'",
            [],
        )
        .unwrap();
    let out = run(
        tmp.path(),
        "locked-alert",
        &path,
        &[("KRONLOOP_FAKE_SECRET_BACKEND", "locked")],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let body = srv
        .bodies
        .recv_timeout(Duration::from_secs(5))
        .expect("no alert POST");
    assert!(
        body.contains("locked-alert failed (deferred: the secret store is locked). Log:"),
        "{body}"
    );
}

#[test]
fn alert_post_failure_does_not_fail_the_run() {
    let (tmp, path) = setup("broken-hook");
    use_webhook(tmp.path(), &closed_url());
    let out = run(
        tmp.path(),
        "broken-hook",
        &path,
        &[("FAKE_CLAUDE_EXIT", "4")],
    );
    assert_eq!(out.status.code(), Some(4), "the job's own exit code");
    let (_, log_path) = newest_run(tmp.path());
    let log = std::fs::read_to_string(&log_path).unwrap();
    assert!(
        log.contains("failure alert not sent (webhook): the webhook POST failed"),
        "{log}"
    );
    assert!(!log.contains("alert-topic-xyz"), "{log}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("alert-topic-xyz"), "{stderr}");

    // Webhook chosen but no URL stored: still the job's exit code.
    std::fs::write(tmp.path().join("secrets.json"), "{}").unwrap();
    let out = run(
        tmp.path(),
        "broken-hook",
        &path,
        &[("FAKE_CLAUDE_EXIT", "2")],
    );
    assert_eq!(out.status.code(), Some(2));
    let (_, log_path) = newest_run(tmp.path());
    assert!(std::fs::read_to_string(log_path)
        .unwrap()
        .contains("kronloopctl alerts set webhook"));
}

#[test]
fn end_of_run_prunes_this_jobs_old_logs() {
    let (tmp, path) = setup("prune-job");
    let conn = db(tmp.path());
    conn.execute(
        "INSERT INTO settings(key, value) VALUES('runs.log_retention_days', '1')",
        [],
    )
    .unwrap();
    // 21 old finished runs with logs, plus the first run: 22 before this one.
    let old = chrono::Utc::now().timestamp_millis() - 10 * 86_400_000;
    let logs = tmp.path().join("logs");
    let mut ids = Vec::new();
    for i in 0..21i64 {
        let id = format!("00000000-0000-7000-8000-{i:012}");
        let log = logs.join(format!("{id}.log"));
        std::fs::write(&log, "old\n").unwrap();
        conn.execute(
            "INSERT INTO runs(id,job_id,trigger,started_at,ended_at,exit_code,log_path) \
             VALUES(?1,'prune-job-id','scheduled',?2,?2,0,?3)",
            rusqlite::params![id, old + i, log.to_string_lossy()],
        )
        .unwrap();
        ids.push(log);
    }
    let out = run(tmp.path(), "prune-job", &path, &[]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    // 23 runs: the newest 20 keep their logs; the 3 oldest old ones go.
    for (i, log) in ids.iter().enumerate() {
        assert_eq!(log.exists(), i >= 3, "old run {i}");
    }
    let rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM runs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 23, "run rows stay");
}

#[test]
fn boot_wait_runs_with_the_uptime_override() {
    let (tmp, path) = setup("boot-job");
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = probe.local_addr().unwrap().to_string();
    let out = run(
        tmp.path(),
        "boot-job",
        &path,
        &[
            ("KRONLOOP_TEST_UPTIME_S", "42"),
            ("KRONLOOP_BOOT_PROBE_ADDR", &addr),
            ("KRONLOOP_BOOT_JITTER_MAX_MS", "50"),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let (_, log_path) = newest_run(tmp.path());
    let log = std::fs::read_to_string(log_path).unwrap();
    assert!(
        log.contains("just booted (up 42.0 s): waiting up to 120.0 s for the network"),
        "{log}"
    );
    assert!(log.contains("network reachable after"), "{log}");
    assert!(log.contains("random start delay after boot:"), "{log}");
}

#[test]
fn boot_wait_is_skipped_without_the_override_and_after_ten_minutes() {
    let (tmp, path) = setup("no-boot");
    for env in [vec![], vec![("KRONLOOP_TEST_UPTIME_S", "600")]] {
        let out = run(tmp.path(), "no-boot", &path, &env);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        let (_, log_path) = newest_run(tmp.path());
        let log = std::fs::read_to_string(log_path).unwrap();
        assert!(!log.contains("just booted"), "{log}");
    }
}

/// The wait happens under the job lock: a second fire during it exits 5.
#[test]
fn second_fire_during_the_boot_wait_exits_already_running() {
    let (tmp, path) = setup("boot-lock");
    let closed = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().to_string()
    };
    let env = [
        ("KRONLOOP_TEST_UPTIME_S", "5"),
        ("KRONLOOP_BOOT_PROBE_ADDR", closed.as_str()),
        ("KRONLOOP_BOOT_NET_WAIT_MS", "1200"),
        ("KRONLOOP_BOOT_JITTER_MAX_MS", "0"),
    ];
    let mut first = Command::new(bin());
    first
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &path)
        .env_remove("KRONLOOP_RUN_ID");
    for (k, v) in env {
        first.env(k, v);
    }
    let first = first
        .arg("boot-lock")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(400));
    let second = run(tmp.path(), "boot-lock", &path, &env);
    assert_eq!(second.status.code(), Some(5), "{second:?}");
    let first = first.wait_with_output().unwrap();
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    let (_, log_path) = newest_run(tmp.path());
    let log = std::fs::read_to_string(log_path).unwrap();
    assert!(
        log.contains("network not reachable after 1.2 s; starting anyway"),
        "{log}"
    );
}
