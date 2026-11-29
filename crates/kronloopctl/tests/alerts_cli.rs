//! `kronloopctl alerts …` in a temp data dir. The keyring store is the
//! debug-only stand-in file, the webhook a local `TcpListener`: no real
//! keyring, no real network.
#![cfg(all(unix, debug_assertions))]

mod support;

use assert_cmd::Command;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;
use tempfile::TempDir;

const TOPIC: &str = "very-secret-topic-123";

fn data(td: &TempDir) -> PathBuf {
    td.path().join("data")
}

/// A folder with only `curl` in it (the webhook sends with curl).
fn curl_dir(td: &TempDir) -> PathBuf {
    let dir = td.path().join("curlbin");
    if !dir.is_dir() {
        std::fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink("/usr/bin/curl", dir.join("curl")).unwrap();
    }
    dir
}

fn ctl(td: &TempDir) -> Command {
    let mut c = Command::cargo_bin("kronloopctl").unwrap();
    support::fake_env(&mut c, td);
    let path = format!(
        "{}:{}",
        support::fake_systemd(td).display(),
        curl_dir(td).display()
    );
    c.env("PATH", path)
        .env(
            "KRONLOOP_TEST_KEYRING_FILE",
            td.path().join("fake-keyring.json"),
        )
        .env("KRONLOOP_TEST_UNIT_PATH", curl_dir(td))
        .env("KRONLOOP_DATA_DIR", data(td))
        .env_remove("KRONLOOP_RUN_ID");
    c
}

fn output(a: &assert_cmd::assert::Assert) -> String {
    let o = a.get_output();
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// A one-shot HTTP server; the thread hands back the request body.
fn server() -> (String, std::thread::JoinHandle<String>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/{TOPIC}", listener.local_addr().unwrap());
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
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
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
        body
    });
    (url, handle)
}

fn doctor_alerts(td: &TempDir) -> serde_json::Value {
    let out = ctl(td).args(["--json", "doctor"]).output().unwrap();
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let checks = report["checks"].as_array().unwrap();
    let retention = checks
        .iter()
        .find(|c| c["check"] == "log_retention")
        .expect("a log_retention line");
    assert_eq!(retention["level"], "info", "{retention}");
    assert!(
        retention["message"]
            .as_str()
            .unwrap()
            .contains("kept 90 days"),
        "{retention}"
    );
    checks
        .iter()
        .find(|c| c["check"] == "alerts")
        .expect("an alerts line")
        .clone()
}

#[test]
fn webhook_set_show_test_never_print_the_url() {
    let td = tempfile::tempdir().unwrap();
    let off = doctor_alerts(&td);
    assert_eq!(off["level"], "info", "no enabled job yet: {off}");

    let (url, srv) = server();
    let set = ctl(&td)
        .args(["alerts", "set", "webhook"])
        .write_stdin(format!("{url}\n"))
        .assert()
        .success();
    let text = output(&set);
    assert!(text.contains("alerts: webhook"), "{text}");
    assert!(!text.contains(TOPIC), "{text}");

    let show = ctl(&td).args(["alerts", "show"]).assert().success();
    assert_eq!(output(&show), "webhook (URL set)\n");
    let show = ctl(&td)
        .args(["--json", "alerts", "show"])
        .assert()
        .success();
    let v: serde_json::Value = serde_json::from_slice(&show.get_output().stdout).unwrap();
    assert_eq!(v["channel"], "webhook");
    assert_eq!(v["url_set"], true);
    assert!(!output(&show).contains(TOPIC));

    let list = ctl(&td).args(["secret", "list"]).assert().success();
    let text = output(&list);
    assert!(text.contains("KRONLOOP_ALERT_URL"), "{text}");
    assert!(!text.contains(TOPIC), "{text}");

    let ok = doctor_alerts(&td);
    assert_eq!(ok["level"], "ok", "{ok}");
    assert!(!ok.to_string().contains(TOPIC));

    let test = ctl(&td).args(["alerts", "test"]).assert().success();
    assert_eq!(output(&test), "Test alert sent (webhook).\n");
    let body = srv.join().unwrap();
    assert!(
        body.starts_with("Kronloop on ") && body.contains("test alert"),
        "{body}"
    );

    // Nothing listens any more: the test fails, without the URL.
    let failed = ctl(&td).args(["alerts", "test"]).assert().failure().code(2);
    let text = output(&failed);
    assert!(text.contains("webhook POST failed"), "{text}");
    assert!(!text.contains(TOPIC), "{text}");
}

#[test]
fn set_refuses_bad_urls_inside_a_run_and_test_when_off() {
    let td = tempfile::tempdir().unwrap();
    for bad in ["", "ftp://x/y"] {
        ctl(&td)
            .args(["alerts", "set", "webhook"])
            .write_stdin(format!("{bad}\n"))
            .assert()
            .failure()
            .code(64);
    }
    ctl(&td)
        .args(["alerts", "test"])
        .assert()
        .failure()
        .code(64);
    ctl(&td)
        .env("KRONLOOP_RUN_ID", "some-run")
        .args(["alerts", "set", "desktop"])
        .assert()
        .failure()
        .code(64);
    ctl(&td)
        .args(["alerts", "set", "desktop"])
        .assert()
        .success();
    let show = ctl(&td).args(["alerts", "show"]).assert().success();
    assert_eq!(output(&show), "desktop notification\n");
    ctl(&td).args(["alerts", "set", "none"]).assert().success();
    let show = ctl(&td).args(["alerts", "show"]).assert().success();
    assert_eq!(output(&show), "off (none)\n");
}

/// `job add` (disabled), then enabled straight in the database so no unit
/// is installed.
fn add_enabled_job(td: &TempDir, name: &str) {
    let prompt = td.path().join(format!("{name}.md"));
    std::fs::write(&prompt, "say hi").unwrap();
    ctl(td)
        .args(["job", "add", "--name", name, "--cron", "0 * * * *"])
        .arg("--prompt-file")
        .arg(&prompt)
        .args(["--enabled", "false"])
        .assert()
        .success();
    rusqlite::Connection::open(data(td).join("kronloop.db"))
        .unwrap()
        .execute("UPDATE jobs SET enabled = 1 WHERE name = ?1", [name])
        .unwrap();
}

#[test]
fn doctor_warns_when_alerts_are_off_and_an_enabled_job_has_no_hook() {
    let td = tempfile::tempdir().unwrap();
    add_enabled_job(&td, "nightly");
    let warn = doctor_alerts(&td);
    assert_eq!(warn["level"], "warn", "{warn}");
    assert!(
        warn["message"]
            .as_str()
            .unwrap()
            .contains("no enabled job has a post-run hook"),
        "{warn}"
    );
    assert!(warn["fix"].as_str().unwrap().contains("alerts set webhook"));

    // A job with a post-run hook reports on its own: info, not warn.
    rusqlite::Connection::open(data(&td).join("kronloop.db"))
        .unwrap()
        .execute(
            "UPDATE jobs SET post_run_hook = '/usr/bin/true' WHERE name = 'nightly'",
            [],
        )
        .unwrap();
    assert_eq!(doctor_alerts(&td)["level"], "info");
}
