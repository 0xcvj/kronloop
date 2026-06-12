use assert_cmd::Command;
use rusqlite::Connection;
use tempfile::tempdir;

/// Build a dir with a `claude` symlink pointing at the fake-claude fixture and
/// return a PATH that includes it plus system bin dirs.
#[cfg(unix)]
fn make_test_path(tmp: &std::path::Path) -> String {
    let mut fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    fixture.pop();
    fixture.pop();
    fixture.push("tests/fixtures/fake-claude/fake-claude.sh");
    let bin_dir = tmp.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let link = bin_dir.join("claude");
    if !link.exists() {
        std::os::unix::fs::symlink(&fixture, &link).unwrap();
    }
    format!("{}:/usr/bin:/bin", bin_dir.display())
}

/// Regression test for the exit-64 bug: `job run-now` used to invoke
/// `kronloop-run --job-id <uuid>` while the runner only accepted a positional
/// job name, so every manual CLI run died in the runner's usage() path.
/// Now the runner accepts `--job-id` and the run completes and is recorded.
#[cfg(unix)]
#[test]
fn run_now_executes_job_and_records_manual_run() {
    let td = tempdir().unwrap();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "say hi").unwrap();

    // Disabled so `job add` never touches the real systemd user units.
    Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "job",
            "add",
            "--name",
            "rn",
            "--cron",
            "0 * * * *",
            "--prompt-file",
            prompt.to_str().unwrap(),
            "--enabled",
            "false",
        ])
        .assert()
        .success();

    let path_env = make_test_path(td.path());
    Command::cargo_bin("kronloopctl")
        .unwrap()
        .env("PATH", &path_env)
        .env("FAKE_CLAUDE_STDOUT", "hello from fake claude")
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "job",
            "run-now",
            "rn",
        ])
        .assert()
        .success();

    let conn = Connection::open(td.path().join("kronloop.db")).unwrap();
    let (trigger, exit_code): (String, i64) = conn
        .query_row("SELECT trigger, exit_code FROM runs LIMIT 1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .expect("run-now must record a run row");
    assert_eq!(trigger, "manual", "CLI run-now runs are manual");
    assert_eq!(exit_code, 0);
}
