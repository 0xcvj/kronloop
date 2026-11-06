use assert_cmd::Command;
use serde_json::Value;
use tempfile::TempDir;

fn ctl(td: &TempDir, args: &[&str]) -> Value {
    let out = Command::cargo_bin("kronloopctl")
        .unwrap()
        .env("KRONLOOP_DATA_DIR", td.path())
        .arg("--json")
        .args(args)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    if out.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&out).unwrap()
    }
}

#[test]
fn create_list_show_delete() {
    let td = tempfile::tempdir().unwrap();
    let instructions = td.path().join("instructions.md");
    std::fs::write(&instructions, "Write clearly.").unwrap();
    let bot = ctl(
        &td,
        &[
            "kronbot",
            "create",
            "--name",
            "Threads Writer",
            "--role",
            "Writer",
            "--instructions-file",
            instructions.to_str().unwrap(),
            "--model",
            "haiku",
        ],
    );
    assert_eq!(bot["slug"], "threads-writer");
    assert_eq!(bot["instructions"], "Write clearly.");
    assert_eq!(ctl(&td, &["kronbot", "list"])[0]["id"], bot["id"]);
    assert_eq!(ctl(&td, &["kronbot", "show", "threads-writer"]), bot);
    ctl(&td, &["kronbot", "delete", "threads-writer"]);
    assert_eq!(ctl(&td, &["kronbot", "list"]), serde_json::json!([]));
    Command::cargo_bin("kronloopctl")
        .unwrap()
        .env("KRONLOOP_DATA_DIR", td.path())
        .args(["kronbot", "show", "threads-writer"])
        .assert()
        .code(2);
}

#[test]
fn job_update_kronbot_none_clears() {
    let td = tempfile::tempdir().unwrap();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "Do work").unwrap();
    let bot = ctl(&td, &["kronbot", "create", "--name", "Writer"]);
    ctl(
        &td,
        &[
            "job",
            "add",
            "--name",
            "daily",
            "--cron",
            "0 9 * * *",
            "--prompt-file",
            prompt.to_str().unwrap(),
            "--enabled",
            "false",
        ],
    );
    assert_eq!(
        ctl(&td, &["job", "update", "daily", "--kronbot", "writer"])["kronbot_id"],
        bot["id"]
    );
    ctl(&td, &["job", "update", "daily", "--name", "daily"]);
    assert_eq!(ctl(&td, &["job", "get", "daily"])["kronbot_id"], bot["id"]);
    assert!(ctl(&td, &["job", "update", "daily", "--kronbot", "none"])["kronbot_id"].is_null());
    Command::cargo_bin("kronloopctl")
        .unwrap()
        .env("KRONLOOP_DATA_DIR", td.path())
        .args(["job", "update", "daily", "--kronbot", "missing"])
        .assert()
        .code(2);
}
