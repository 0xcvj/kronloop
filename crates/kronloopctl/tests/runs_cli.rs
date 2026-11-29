//! `kronloopctl runs`, `logs`, `runs prune` and `runs retention` in a temp
//! data dir with the fake scheduler on PATH. Run rows are written straight
//! into the database; no runner is started.
#![cfg(unix)]

mod support;

use assert_cmd::Command;
use std::path::PathBuf;
use tempfile::TempDir;

const DAY: i64 = 86_400_000;

fn data(td: &TempDir) -> PathBuf {
    td.path().join("data")
}

fn ctl(td: &TempDir) -> Command {
    let mut c = Command::cargo_bin("kronloopctl").unwrap();
    support::fake_env(&mut c, td);
    c.env("KRONLOOP_DATA_DIR", data(td))
        .env_remove("KRONLOOP_RUN_ID");
    c
}

fn add_job(td: &TempDir, name: &str) -> String {
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "body").unwrap();
    ctl(td)
        .args([
            "job",
            "add",
            "--name",
            name,
            "--cron",
            "0 * * * *",
            "--prompt-file",
            prompt.to_str().unwrap(),
            "--enabled",
            "false",
        ])
        .assert()
        .success();
    db(td)
        .query_row("SELECT id FROM jobs WHERE name=?1", [name], |r| r.get(0))
        .unwrap()
}

fn db(td: &TempDir) -> rusqlite::Connection {
    rusqlite::Connection::open(data(td).join("kronloop.db")).unwrap()
}

/// A finished run of `job_id` that started `age_days` ago, with a log file.
fn add_run(td: &TempDir, job_id: &str, n: i64, age_days: i64, exit: i64) -> String {
    let id = format!("0190a8c2-0000-7000-8000-{n:012}");
    let log = data(td).join("logs").join(format!("{id}.log"));
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    std::fs::write(&log, format!("line one of {n}\nline two\nline three\n")).unwrap();
    let started = chrono::Utc::now().timestamp_millis() - age_days * DAY + n;
    db(td)
        .execute(
            "INSERT INTO runs(id,job_id,trigger,started_at,ended_at,exit_code,duration_ms,log_path) \
             VALUES(?1,?2,'scheduled',?3,?4,?5,1500,?6)",
            rusqlite::params![id, job_id, started, started + 1500, exit, log.to_string_lossy()],
        )
        .unwrap();
    id
}

fn stdout(out: &assert_cmd::assert::Assert) -> String {
    String::from_utf8_lossy(&out.get_output().stdout).into_owned()
}

#[test]
fn runs_lists_newest_first_as_text_and_json() {
    let td = tempfile::tempdir().unwrap();
    let a = add_job(&td, "alpha");
    let b = add_job(&td, "beta");
    let old = add_run(&td, &a, 1, 2, 0);
    let new = add_run(&td, &b, 2, 1, 3);

    let text = stdout(&ctl(&td).arg("runs").assert().success());
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].starts_with("ID"), "{text}");
    assert!(lines[0].contains("STATUS"), "{text}");
    assert!(
        lines[1].starts_with(&new) && lines[1].contains("beta"),
        "{text}"
    );
    assert!(
        lines[1].ends_with("failed") && lines[1].contains("1.5s"),
        "{text}"
    );
    assert!(
        lines[2].starts_with(&old) && lines[2].ends_with("ok"),
        "{text}"
    );

    let out = ctl(&td)
        .args(["--json", "runs", "--job", "alpha"])
        .assert()
        .success();
    let rows: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], old);
    assert_eq!(rows[0]["job"], "alpha");
    assert_eq!(rows[0]["trigger"], "scheduled");
    assert_eq!(rows[0]["exit_code"], 0);
    assert_eq!(rows[0]["status"], "ok");
    assert_eq!(rows[0]["duration_ms"], 1500);

    let out = ctl(&td)
        .args(["--json", "runs", "--limit", "1"])
        .assert()
        .success();
    let rows: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["id"], new);

    ctl(&td)
        .args(["runs", "--job", "nope"])
        .assert()
        .failure()
        .code(2);
}

#[test]
fn logs_prints_by_id_or_job_with_tail() {
    let td = tempfile::tempdir().unwrap();
    let a = add_job(&td, "alpha");
    let first = add_run(&td, &a, 1, 2, 0);
    add_run(&td, &a, 2, 1, 0);

    let text = stdout(&ctl(&td).args(["logs", &first]).assert().success());
    assert_eq!(text, "line one of 1\nline two\nline three\n");
    let text = stdout(
        &ctl(&td)
            .args(["logs", "--job", "alpha", "--tail", "2"])
            .assert()
            .success(),
    );
    assert_eq!(text, "line two\nline three\n");
    let text = stdout(&ctl(&td).args(["logs", "--job", "alpha"]).assert().success());
    assert!(
        text.starts_with("line one of 2\n"),
        "the newest run: {text}"
    );
    // No id and no --job: usage error; --json is refused.
    ctl(&td).arg("logs").assert().failure().code(64);
    ctl(&td)
        .args(["--json", "logs", &first])
        .assert()
        .failure()
        .code(64);
}

#[test]
fn prune_keeps_the_last_20_dry_run_deletes_nothing_and_logs_says_removed() {
    let td = tempfile::tempdir().unwrap();
    let a = add_job(&td, "alpha");
    // 25 runs, all 200 days old: the 5 oldest are outside the newest 20.
    let ids: Vec<String> = (0..25).map(|n| add_run(&td, &a, n, 200, 0)).collect();
    let log = |id: &str| data(&td).join("logs").join(format!("{id}.log"));

    let text = stdout(
        &ctl(&td)
            .args(["runs", "prune", "--dry-run"])
            .assert()
            .success(),
    );
    assert!(
        text.contains("would remove 5 run log(s)") && text.contains("older than 90 days"),
        "{text}"
    );
    assert!(
        ids.iter().all(|id| log(id).exists()),
        "dry run deletes nothing"
    );

    let out = ctl(&td)
        .args(["--json", "runs", "prune"])
        .assert()
        .success();
    let report: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(report["removed"].as_array().unwrap().len(), 5);
    assert_eq!(report["retention_days"], 90);
    for (i, id) in ids.iter().enumerate() {
        assert_eq!(log(id).exists(), i >= 5, "run {i}");
    }
    let rows: i64 = db(&td)
        .query_row("SELECT COUNT(*) FROM runs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 25, "run rows stay");

    let text = stdout(&ctl(&td).args(["logs", &ids[0]]).assert().success());
    assert_eq!(text, "log removed (older than 90 days)\n");

    // Retention 0 keeps everything; a bad value is a usage error.
    let text = stdout(&ctl(&td).args(["runs", "retention", "0"]).assert().success());
    assert!(text.contains("runs.log_retention_days = 0"), "{text}");
    ctl(&td)
        .args(["runs", "retention", "ten"])
        .assert()
        .failure()
        .code(64);
    let text = stdout(&ctl(&td).args(["runs", "prune"]).assert().success());
    assert!(text.contains("every log is kept"), "{text}");
    // Pruning is refused inside a run; a dry run is not.
    ctl(&td)
        .env("KRONLOOP_RUN_ID", "some-run")
        .args(["runs", "prune"])
        .assert()
        .failure()
        .code(64);
}
