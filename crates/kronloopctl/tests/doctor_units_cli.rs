//! `kronloopctl doctor`: the scheduler check calls the systemd user manager
//! (S4), and enabled jobs' units on disk are compared with what this version
//! writes (P3).
//!
//! Hermetic like `doctor_cli`: the fake `systemctl` from `support`, the unit
//! folder under a temp `XDG_CONFIG_HOME`, the stand-in keyring file, and a
//! unit PATH with nothing on it (no real `claude` or `loginctl`).
#![cfg(all(target_os = "linux", debug_assertions))]

mod support;

use assert_cmd::Command;
use std::path::PathBuf;
use tempfile::TempDir;

fn unit_dir(td: &TempDir) -> PathBuf {
    td.path().join("config/systemd/user")
}

fn ctl(td: &TempDir) -> Command {
    let mut c = Command::cargo_bin("kronloopctl").unwrap();
    support::fake_env(&mut c, td);
    let empty = td.path().join("unitbin");
    std::fs::create_dir_all(&empty).unwrap();
    c.env(
        "KRONLOOP_TEST_KEYRING_FILE",
        td.path().join("fake-keyring.json"),
    )
    .env("KRONLOOP_DATA_DIR", td.path().join("data"))
    .env("KRONLOOP_TEST_UNIT_PATH", &empty)
    .env("USER", "tester")
    .env_remove("CLAUDE_CODE_OAUTH_TOKEN")
    .env_remove("KRONLOOP_RUN_ID")
    .env("KRONLOOP_AGENT", "doctor-units-test");
    c
}

fn doctor(td: &TempDir, fail: bool) -> serde_json::Value {
    let mut c = ctl(td);
    if fail {
        c.env("FAKE_SYSTEMD_FAIL", "1");
    }
    let out = c
        .args(["--json", "doctor"])
        .write_stdin("")
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stdout)))
}

fn lines<'a>(report: &'a serde_json::Value, id: &str) -> Vec<&'a serde_json::Value> {
    report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["check"] == id)
        .collect()
}

fn add_enabled_job(td: &TempDir, name: &str) {
    let prompt = td.path().join(format!("{name}.md"));
    std::fs::write(&prompt, "say hi").unwrap();
    ctl(td)
        .args(["job", "add", "--name", name, "--cron", "0 * * * *"])
        .arg("--prompt-file")
        .arg(&prompt)
        .assert()
        .success();
}

fn unit_file(td: &TempDir, name: &str, ext: &str) -> PathBuf {
    std::fs::read_dir(unit_dir(td))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            let f = p.file_name().unwrap().to_string_lossy();
            f.starts_with(&format!("kronloop-{name}-")) && f.ends_with(ext)
        })
        .unwrap_or_else(|| panic!("no {name} {ext} unit"))
}

#[test]
fn scheduler_check_calls_the_user_manager() {
    let td = tempfile::tempdir().unwrap();
    let report = doctor(&td, false);
    let sched = lines(&report, "scheduler");
    assert_eq!(sched.len(), 1, "{report:#}");
    assert_eq!(sched[0]["level"], "ok", "{report:#}");
    assert!(
        support::systemd_log(&td)
            .iter()
            .any(|l| l == "systemctl --user show-environment"),
        "{:?}",
        support::systemd_log(&td)
    );
}

#[test]
fn scheduler_check_fails_when_the_user_manager_does_not_answer() {
    let td = tempfile::tempdir().unwrap();
    // The unit folder is readable; only the manager call fails.
    std::fs::create_dir_all(unit_dir(&td)).unwrap();
    let report = doctor(&td, true);
    let sched = lines(&report, "scheduler");
    assert_eq!(sched.len(), 1, "{report:#}");
    assert_eq!(sched[0]["level"], "fail", "{report:#}");
    let message = sched[0]["message"].as_str().unwrap();
    assert!(message.contains("fake systemctl failure"), "{message}");
    assert!(sched[0]["fix"]
        .as_str()
        .unwrap()
        .starts_with("systemctl --user status"));
    assert_eq!(report["ok"], false);
}

#[test]
fn no_unit_line_without_enabled_jobs() {
    let td = tempfile::tempdir().unwrap();
    assert!(lines(&doctor(&td, false), "job_unit").is_empty());
}

#[test]
fn drifted_and_missing_units_warn_with_reconcile_and_reconcile_clears_them() {
    let td = tempfile::tempdir().unwrap();
    add_enabled_job(&td, "daily");
    add_enabled_job(&td, "hourly");

    let report = doctor(&td, false);
    let units = lines(&report, "job_unit");
    assert_eq!(units.len(), 1, "{report:#}");
    assert_eq!(units[0]["level"], "ok");

    // An older version wrote another service; a timer went missing.
    let svc = unit_file(&td, "daily", ".service");
    let old = std::fs::read_to_string(&svc)
        .unwrap()
        .replace("ExecStart=", "ExecStart=/old/relay-run #");
    std::fs::write(&svc, &old).unwrap();
    std::fs::remove_file(unit_file(&td, "hourly", ".timer")).unwrap();

    let report = doctor(&td, false);
    let mut units = lines(&report, "job_unit");
    units.sort_by_key(|c| c["job"].as_str().unwrap().to_string());
    assert_eq!(units.len(), 2, "{report:#}");
    for c in &units {
        assert_eq!(c["level"], "warn", "{c}");
        assert_eq!(c["fix"], "kronloopctl reconcile");
    }
    assert_eq!(units[0]["job"], "daily");
    assert!(units[0]["message"]
        .as_str()
        .unwrap()
        .contains("differs from what this version writes"));
    assert_eq!(units[1]["job"], "hourly");
    assert!(units[1]["message"].as_str().unwrap().contains("is missing"));
    // Read-only: doctor left the old file alone.
    assert_eq!(std::fs::read_to_string(&svc).unwrap(), old);

    ctl(&td).arg("reconcile").assert().success();
    let report = doctor(&td, false);
    let units = lines(&report, "job_unit");
    assert_eq!(units.len(), 1, "{report:#}");
    assert_eq!(units[0]["level"], "ok", "{report:#}");
}
