use assert_cmd::Command;
use tempfile::tempdir;

#[test]
fn job_list_shows_created_jobs() {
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
            "lj-1",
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
            "job",
            "list",
        ])
        .assert()
        .success();

    let stdout = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let arr = v.as_array().unwrap();
    assert!(arr.iter().any(|j| j["name"] == "lj-1"));
}

#[test]
fn job_list_hides_system_jobs() {
    use rusqlite::Connection;
    let td = tempdir().unwrap();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "body").unwrap();

    for name in ["user-job", "sys-job"] {
        Command::cargo_bin("kronloopctl")
            .unwrap()
            .args([
                "--data-dir",
                td.path().to_str().unwrap(),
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
    }

    // Promote one job to a system kind directly (the CLI never creates these).
    let conn = Connection::open(td.path().join("kronloop.db")).unwrap();
    conn.execute(
        "UPDATE jobs SET kind = 'consolidation' WHERE name = 'sys-job'",
        [],
    )
    .unwrap();
    drop(conn);

    // Default list hides the system job.
    let out = Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "--json",
            "job",
            "list",
        ])
        .assert()
        .success();
    let v: serde_json::Value =
        serde_json::from_str(&String::from_utf8(out.get_output().stdout.clone()).unwrap()).unwrap();
    let arr = v.as_array().unwrap();
    assert!(arr.iter().any(|j| j["name"] == "user-job"));
    assert!(
        !arr.iter().any(|j| j["name"] == "sys-job"),
        "system jobs hidden by default"
    );

    // `--all` reveals it.
    let out = Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "--json",
            "job",
            "list",
            "--all",
        ])
        .assert()
        .success();
    let v: serde_json::Value =
        serde_json::from_str(&String::from_utf8(out.get_output().stdout.clone()).unwrap()).unwrap();
    let arr = v.as_array().unwrap();
    assert!(
        arr.iter().any(|j| j["name"] == "sys-job"),
        "--all shows system jobs"
    );
}
