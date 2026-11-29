mod support;

use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::tempdir;

// Note: tests here only cover data dirs with no *enabled* jobs, because an
// enabled job would make the reconcile touch the developer's real
// ~/.config/systemd/user units. Drift repair and the failure scan are covered
// by unit tests in kronloop-scheduler with a mocked systemctl.

#[test]
fn reconcile_succeeds_on_empty_install() {
    let td = tempdir().unwrap();
    Command::cargo_bin("kronloopctl")
        .unwrap()
        .args(["--data-dir", td.path().to_str().unwrap(), "reconcile"])
        .assert()
        .success()
        .stdout(predicate::str::contains("all scheduler units up to date"));
}

#[test]
fn reconcile_skips_disabled_jobs_and_reports_json() {
    let td = tempdir().unwrap();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "body").unwrap();

    Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "job",
            "add",
            "--name",
            "rec",
            "--cron",
            "0 * * * *",
            "--prompt-file",
            prompt.to_str().unwrap(),
            "--enabled",
            "false",
        ])
        .assert()
        .success();

    let out = Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "--json",
            "reconcile",
        ])
        .assert()
        .success();
    let body: serde_json::Value =
        serde_json::from_slice(&out.get_output().stdout).expect("json output");
    assert_eq!(body["repaired"].as_array().unwrap().len(), 0);
    assert_eq!(body["backfilled_runs"].as_array().unwrap().len(), 0);
    assert_eq!(
        body["interrupted_runs"].as_array().unwrap().len(),
        0,
        "orphan-run reap must be surfaced in --json output"
    );
    assert_eq!(body["errors"].as_array().unwrap().len(), 0);
}

/// A disabled job (no unit to look at) with an open run row; returns the id.
fn disabled_job_with_open_run(td: &tempfile::TempDir) -> String {
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "body").unwrap();
    let out = Command::cargo_bin("kronloopctl")
        .unwrap()
        .args(["--data-dir", td.path().to_str().unwrap(), "--json"])
        .args([
            "job",
            "add",
            "--name",
            "weekly-reminder",
            "--cron",
            "0 9 * * 5",
        ])
        .arg("--prompt-file")
        .arg(&prompt)
        .args(["--enabled", "false"])
        .assert()
        .success();
    let v: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let id = v["id"].as_str().unwrap().to_string();
    let started = 1_763_550_000_000_i64; // 19 Nov 2025: long gone
    rusqlite::Connection::open(td.path().join("kronloop.db"))
        .unwrap()
        .execute(
            "INSERT INTO runs(id, job_id, trigger, started_at, log_path) \
             VALUES('stuck-run', ?1, 'manual', ?2, ?3)",
            rusqlite::params![
                id,
                started,
                td.path()
                    .join("logs/stuck-run.log")
                    .to_string_lossy()
                    .to_string()
            ],
        )
        .unwrap();
    id
}

fn stuck_ended_at(td: &tempfile::TempDir) -> Option<i64> {
    rusqlite::Connection::open(td.path().join("kronloop.db"))
        .unwrap()
        .query_row(
            "SELECT ended_at FROM runs WHERE id = 'stuck-run'",
            [],
            |r| r.get(0),
        )
        .unwrap()
}

fn reconcile_json(td: &tempfile::TempDir) -> serde_json::Value {
    let mut c = Command::cargo_bin("kronloopctl").unwrap();
    support::fake_env(&mut c, td);
    let out = c
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "--json",
            "reconcile",
        ])
        .assert()
        .success();
    serde_json::from_slice(&out.get_output().stdout).unwrap()
}

#[test]
fn reconcile_closes_a_stuck_run_of_a_disabled_job_when_its_lock_is_free() {
    let td = tempdir().unwrap();
    disabled_job_with_open_run(&td);
    let body = reconcile_json(&td);
    let closed = body["interrupted_runs"].as_array().unwrap();
    assert_eq!(closed.len(), 1, "{body:#}");
    assert_eq!(closed[0]["run_id"], "stuck-run");
    assert_eq!(closed[0]["job"], "weekly-reminder");
    assert!(stuck_ended_at(&td).is_some());
    let log = std::fs::read_to_string(td.path().join("logs/stuck-run.log")).unwrap();
    assert!(log.contains("closed by `kronloopctl reconcile`"), "{log}");
}

#[test]
fn reconcile_leaves_a_run_whose_job_lock_is_held() {
    let td = tempdir().unwrap();
    let id = disabled_job_with_open_run(&td);
    let lock = kronloop_run::lock::JobLock::try_acquire(
        &td.path().join("runs").join(format!("{id}.lock")),
    )
    .unwrap()
    .expect("the test takes the lock");
    let body = reconcile_json(&td);
    assert!(
        body["interrupted_runs"].as_array().unwrap().is_empty(),
        "{body:#}"
    );
    assert_eq!(stuck_ended_at(&td), None, "row untouched");
    drop(lock);
}
