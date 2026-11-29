//! `kronloopctl uninstall`. Hermetic: the fake `systemctl` from `support` is
//! the only one on PATH, the unit folder is under a temp `XDG_CONFIG_HOME`,
//! the data folder is a temp `KRONLOOP_DATA_DIR`, the keyring is the
//! stand-in file. No real unit is ever touched.
#![cfg(all(target_os = "linux", debug_assertions))]

mod support;

use assert_cmd::Command;
use std::path::PathBuf;
use tempfile::TempDir;

fn data(td: &TempDir) -> PathBuf {
    td.path().join("data")
}

fn unit_dir(td: &TempDir) -> PathBuf {
    td.path().join("config/systemd/user")
}

fn ctl(td: &TempDir) -> Command {
    let mut c = Command::cargo_bin("kronloopctl").unwrap();
    support::fake_env(&mut c, td);
    c.env(
        "KRONLOOP_TEST_KEYRING_FILE",
        td.path().join("fake-keyring.json"),
    )
    .env("KRONLOOP_DATA_DIR", data(td))
    .env_remove("KRONLOOP_RUN_ID")
    .env("KRONLOOP_AGENT", "uninstall-test");
    c
}

fn add_job(td: &TempDir, name: &str, enabled: bool) {
    let prompt = td.path().join(format!("{name}.md"));
    std::fs::write(&prompt, "say hi").unwrap();
    ctl(td)
        .args(["job", "add", "--name", name, "--cron", "0 * * * *"])
        .arg("--prompt-file")
        .arg(&prompt)
        .args(["--enabled", if enabled { "true" } else { "false" }])
        .assert()
        .success();
}

fn db(td: &TempDir) -> rusqlite::Connection {
    rusqlite::Connection::open(data(td).join("kronloop.db")).unwrap()
}

fn enabled_jobs(td: &TempDir) -> Vec<String> {
    let conn = db(td);
    let mut stmt = conn
        .prepare("SELECT name FROM jobs WHERE enabled = 1 ORDER BY name")
        .unwrap();
    stmt.query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn unit_files(td: &TempDir) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(unit_dir(td))
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn stdout(out: &assert_cmd::assert::Assert) -> String {
    String::from_utf8_lossy(&out.get_output().stdout).into_owned()
}

#[test]
fn refused_inside_a_run() {
    let td = tempfile::tempdir().unwrap();
    add_job(&td, "daily", true);
    ctl(&td)
        .env("KRONLOOP_RUN_ID", "run-1")
        .args(["uninstall", "--yes"])
        .assert()
        .code(64);
    assert_eq!(enabled_jobs(&td), ["daily"]);
    assert_eq!(unit_files(&td).len(), 3, "{:?}", unit_files(&td));
}

#[test]
fn without_a_terminal_it_needs_yes() {
    let td = tempfile::tempdir().unwrap();
    add_job(&td, "daily", true);
    let before = support::systemd_log(&td).len();
    ctl(&td).arg("uninstall").write_stdin("").assert().code(64);
    ctl(&td)
        .args(["uninstall", "--delete-data"])
        .write_stdin("")
        .assert()
        .code(64);
    assert_eq!(support::systemd_log(&td).len(), before, "nothing removed");
    assert_eq!(enabled_jobs(&td), ["daily"]);
    assert!(data(&td).join("kronloop.db").is_file());
}

#[test]
fn removes_every_unit_switches_jobs_off_and_keeps_data() {
    let td = tempfile::tempdir().unwrap();
    add_job(&td, "daily", true);
    add_job(&td, "hourly", true);
    add_job(&td, "parked", false);
    // A timer whose job row is gone (an orphan): the driver lists it, so it
    // goes too.
    add_job(&td, "orphan", true);
    db(&td)
        .execute("DELETE FROM jobs WHERE name = 'orphan'", [])
        .unwrap();
    assert_eq!(unit_files(&td).len(), 7, "{:?}", unit_files(&td));
    let before = support::systemd_log(&td).len();

    let out = ctl(&td)
        .args(["uninstall", "--yes"])
        .write_stdin("")
        .assert()
        .success();
    let text = stdout(&out);

    assert!(unit_files(&td).is_empty(), "{:?}", unit_files(&td));
    let log = support::systemd_log(&td)[before..].to_vec();
    for name in ["daily", "hourly", "orphan"] {
        assert!(
            log.iter().any(|l| l
                .starts_with(&format!("systemctl --user disable --now kronloop-{name}-"))),
            "{name} stopped through the driver: {log:?}"
        );
    }
    assert!(enabled_jobs(&td).is_empty());
    // Jobs stay in the database, with an audit row per switch-off.
    let names: i64 = db(&td)
        .query_row(
            "SELECT COUNT(*) FROM jobs WHERE deleted_at IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(names, 3);
    let audits: Vec<(String, String)> = {
        let conn = db(&td);
        let mut stmt = conn
            .prepare(
                "SELECT context_kind, detail FROM audit_log WHERE action = 'job_disable' ORDER BY id",
            )
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(audits.len(), 2, "{audits:?}");
    for (kind, detail) in &audits {
        assert_eq!(kind, "cli");
        assert!(detail.contains("uninstall-test"), "{detail}");
    }

    assert!(data(&td).join("kronloop.db").is_file(), "data kept");
    for needle in [
        "stops and removes 3 Kronloop timer(s)",
        "Removed 3 timer(s) and service(s).",
        "Switched off 2 job(s): daily, hourly.",
        &format!("rm -rf {}", data(&td).display()),
        "To remove the program: rm ",
        "kronloop-run",
    ] {
        assert!(text.contains(needle), "missing `{needle}` in:\n{text}");
    }

    // Again: nothing left, still fine.
    ctl(&td)
        .args(["uninstall", "--yes"])
        .write_stdin("")
        .assert()
        .success();
}

#[test]
fn delete_data_with_yes_deletes_the_data_folder() {
    let td = tempfile::tempdir().unwrap();
    add_job(&td, "daily", true);
    let out = ctl(&td)
        .args(["uninstall", "--delete-data", "--yes"])
        .write_stdin("")
        .assert()
        .success();
    assert!(!data(&td).exists(), "data folder deleted");
    assert!(unit_files(&td).is_empty());
    assert!(stdout(&out).contains("Deleted the data folder"));
}

#[test]
fn a_scheduler_failure_keeps_the_job_enabled_and_the_data() {
    let td = tempfile::tempdir().unwrap();
    add_job(&td, "daily", true);
    ctl(&td)
        .env("FAKE_SYSTEMD_FAIL", "1")
        .args(["uninstall", "--delete-data", "--yes"])
        .write_stdin("")
        .assert()
        .code(2);
    assert_eq!(enabled_jobs(&td), ["daily"]);
    assert!(data(&td).join("kronloop.db").is_file());
}
