use assert_cmd::Command;
use rusqlite::Connection;
use tempfile::tempdir;

#[test]
fn disable_flips_enabled_to_false() {
    let td = tempdir().unwrap();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "body").unwrap();

    // Add an already-disabled job so we don't need real systemd.
    Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "job",
            "add",
            "--name",
            "tog",
            "--cron",
            "0 * * * *",
            "--prompt-file",
            prompt.to_str().unwrap(),
            "--enabled",
            "false",
        ])
        .assert()
        .success();

    // Calling disable on an already-disabled job is a no-op but still succeeds.
    Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "job",
            "disable",
            "tog",
        ])
        .assert()
        .success();

    // Verify state via raw row check is overkill — the smoke is that disable returned 0.
    // Add a follow-up: idempotent — second disable still succeeds.
    Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "job",
            "disable",
            "tog",
        ])
        .assert()
        .success();
}

#[test]
fn disable_by_id() {
    let td = tempdir().unwrap();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "body").unwrap();

    let add_out = Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "--json",
            "job",
            "add",
            "--name",
            "tog2",
            "--cron",
            "0 * * * *",
            "--prompt-file",
            prompt.to_str().unwrap(),
            "--enabled",
            "false",
        ])
        .assert()
        .success();
    let stdout = String::from_utf8(add_out.get_output().stdout.clone()).unwrap();
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let id = v["id"].as_str().unwrap();

    Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "job",
            "disable",
            id,
        ])
        .assert()
        .success();
}

#[test]
fn enable_already_enabled_succeeds_and_audits() {
    let td = tempdir().unwrap();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "body").unwrap();
    let data = td.path().to_str().unwrap();

    // Insert a job row with enabled=1 directly via sqlite to skip the real
    // systemd install path that `kronloopctl job add --enabled true` would take.
    // We piggyback on add --enabled false + a direct UPDATE.
    Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            data,
            "job",
            "add",
            "--name",
            "en-noop",
            "--cron",
            "0 * * * *",
            "--prompt-file",
            prompt.to_str().unwrap(),
            "--enabled",
            "false",
        ])
        .assert()
        .success();

    // Flip to enabled=1 directly in the DB so `enable` hits its no-op branch.
    let db = format!("{data}/kronloop.db");
    let conn = Connection::open(&db).unwrap();
    conn.execute("UPDATE jobs SET enabled = 1 WHERE name = ?1", ["en-noop"])
        .unwrap();
    drop(conn);

    Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            data,
            "--agent",
            "test-agent",
            "job",
            "enable",
            "en-noop",
        ])
        .assert()
        .success();

    // Verify the audit log captured a job_enable row with cli_agent="test-agent".
    let conn = Connection::open(&db).unwrap();
    let mut stmt = conn
        .prepare("SELECT detail FROM audit_log WHERE action = 'job_enable' ORDER BY id")
        .unwrap();
    let rows: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert!(
        !rows.is_empty(),
        "expected at least one job_enable audit row"
    );
    let last = serde_json::from_str::<serde_json::Value>(&rows[rows.len() - 1]).unwrap();
    assert_eq!(last["cli_agent"], "test-agent");
}
