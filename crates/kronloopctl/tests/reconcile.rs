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
