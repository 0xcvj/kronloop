use assert_cmd::Command;
use tempfile::tempdir;

#[test]
fn job_get_by_name() {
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
            "g-1",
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
            "get",
            "g-1",
        ])
        .assert()
        .success();
    let stdout = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(v["name"], "g-1");
}

/// Secret-named env values print as `<secret>` in `job get --json` and in
/// `job update --json`; other env values print as they are.
#[test]
fn job_get_masks_secret_named_env_values() {
    let td = tempdir().unwrap();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "body").unwrap();
    let ctl = |args: &[&str]| {
        let mut c = Command::cargo_bin("kronloopctl").unwrap();
        c.args(["--data-dir", td.path().to_str().unwrap()])
            .args(args)
            .env_remove("KRONLOOP_RUN_ID");
        c
    };
    ctl(&[
        "job",
        "add",
        "--name",
        "m-1",
        "--cron",
        "0 * * * *",
        "--prompt-file",
        prompt.to_str().unwrap(),
        "--enabled",
        "false",
        "--secrets",
        "OWN_TOKEN",
    ])
    .assert()
    .success();
    let conn = rusqlite::Connection::open(td.path().join("kronloop.db")).unwrap();
    conn.execute(
        "INSERT INTO known_secret_keys(name, created_at) VALUES('KNOWN_KEY', 0)",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE jobs SET env = '{\"OWN_TOKEN\":\"own-value\",\"KNOWN_KEY\":\"known-value\",\"PLAIN\":\"plain-value\"}' \
         WHERE name = 'm-1'",
        [],
    )
    .unwrap();

    let out = ctl(&["--json", "job", "get", "m-1"]).assert().success();
    let raw = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(v["env"]["OWN_TOKEN"], "<secret>");
    assert_eq!(v["env"]["KNOWN_KEY"], "<secret>");
    assert_eq!(v["env"]["PLAIN"], "plain-value");
    assert!(
        !raw.contains("own-value") && !raw.contains("known-value"),
        "{raw}"
    );

    let out = ctl(&["--json", "job", "update", "m-1", "--timeout-sec", "60"])
        .assert()
        .success();
    let raw = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(v["env"]["OWN_TOKEN"], "<secret>");
    assert_eq!(v["env"]["PLAIN"], "plain-value");
    assert!(
        !raw.contains("own-value") && !raw.contains("known-value"),
        "{raw}"
    );

    // The stored values are untouched.
    let env: String = conn
        .query_row("SELECT env FROM jobs WHERE name = 'm-1'", [], |r| r.get(0))
        .unwrap();
    assert!(env.contains("own-value"), "{env}");
}
