//! Kronbot changes made through kronloopctl write the same audit rows as the
//! desktop app: same action names, the `cli` context, the bot id, and the
//! changed field names without secret or memory text.
mod support;

use assert_cmd::Command;
use rusqlite::Connection;
use serde_json::Value;
use tempfile::TempDir;

fn ctl(td: &TempDir, args: &[&str]) -> Value {
    let mut c = Command::cargo_bin("kronloopctl").unwrap();
    support::fake_env(&mut c, td);
    let out = c
        .env("KRONLOOP_DATA_DIR", td.path())
        .env_remove("KRONLOOP_RUN_ID")
        .args(["--agent", "audit-test", "--json"])
        .args(args)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    serde_json::from_slice(&out).unwrap_or(Value::Null)
}

/// `(context_kind, detail)` of every row with this action, oldest first.
fn rows(td: &TempDir, action: &str) -> Vec<(String, Value)> {
    let conn = Connection::open(td.path().join("kronloop.db")).unwrap();
    let mut stmt = conn
        .prepare("SELECT context_kind, detail FROM audit_log WHERE action = ?1 ORDER BY id")
        .unwrap();
    stmt.query_map([action], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })
    .unwrap()
    .map(|r| {
        let (kind, detail) = r.unwrap();
        (kind, serde_json::from_str(&detail).unwrap())
    })
    .collect()
}

fn only_row(td: &TempDir, action: &str, bot_id: &Value) -> Value {
    let found = rows(td, action);
    assert_eq!(found.len(), 1, "one {action} row, got {found:?}");
    let (kind, detail) = found.into_iter().next().unwrap();
    assert_eq!(kind, "cli");
    assert_eq!(detail["kronbot_id"], *bot_id);
    assert_eq!(detail["cli_agent"], "audit-test");
    detail
}

fn create(td: &TempDir) -> Value {
    ctl(
        td,
        &[
            "kronbot",
            "create",
            "--name",
            "Writer",
            "--secrets",
            "SECRET_NAME_A",
        ],
    )
}

#[test]
fn create_writes_kronbot_create_row() {
    let td = tempfile::tempdir().unwrap();
    let bot = create(&td);
    let detail = only_row(&td, "kronbot_create", &bot["id"]);
    assert_eq!(detail["extra"]["slug"], "writer");
}

#[test]
fn update_writes_kronbot_update_row_with_field_names_only() {
    let td = tempfile::tempdir().unwrap();
    let bot = create(&td);
    ctl(
        &td,
        &[
            "kronbot",
            "update",
            "writer",
            "--model",
            "haiku",
            "--secrets",
            "SECRET_NAME_B",
        ],
    );
    let detail = only_row(&td, "kronbot_update", &bot["id"]);
    assert_eq!(
        detail["extra"]["fields"],
        serde_json::json!(["default_model", "default_secret_keys"])
    );
    assert!(!detail.to_string().contains("SECRET_NAME"));
    // A no-op update writes no row.
    ctl(&td, &["kronbot", "update", "writer", "--model", "haiku"]);
    assert_eq!(rows(&td, "kronbot_update").len(), 1);
}

#[test]
fn delete_writes_kronbot_delete_row() {
    let td = tempfile::tempdir().unwrap();
    let bot = create(&td);
    ctl(&td, &["kronbot", "delete", "writer"]);
    let detail = only_row(&td, "kronbot_delete", &bot["id"]);
    assert_eq!(detail["extra"]["name"], "Writer");
}

#[test]
fn memory_set_and_revert_write_rows_without_memory_text() {
    let td = tempfile::tempdir().unwrap();
    let bot = create(&td);
    let file = td.path().join("memory.md");
    std::fs::write(&file, "- private memory line\n").unwrap();
    let set = ctl(
        &td,
        &[
            "kronbot",
            "memory",
            "writer",
            "--set-file",
            file.to_str().unwrap(),
        ],
    );
    let detail = only_row(&td, "kronbot_memory_set", &bot["id"]);
    assert_eq!(detail["extra"]["revision_id"], set["id"]);
    assert!(!detail.to_string().contains("private memory"));

    let set_id = set["id"].as_str().unwrap();
    let revert = ctl(&td, &["kronbot", "memory", "writer", "--revert", set_id]);
    let detail = only_row(&td, "kronbot_memory_revert", &bot["id"]);
    assert_eq!(detail["extra"]["revision_id"], revert["id"]);
    assert_eq!(detail["extra"]["target_revision_id"], set["id"]);
}

#[test]
fn job_update_with_kronbot_writes_job_update_row() {
    let td = tempfile::tempdir().unwrap();
    create(&td);
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "Do work").unwrap();
    let job = ctl(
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
    ctl(&td, &["job", "update", "daily", "--kronbot", "writer"]);
    let found = rows(&td, "job_update");
    assert_eq!(found.len(), 1, "{found:?}");
    let (kind, detail) = &found[0];
    assert_eq!(kind, "cli");
    assert_eq!(detail["job_id"], job["id"]);
    assert_eq!(detail["cli_agent"], "audit-test");
    assert_eq!(detail["extra"]["fields"], serde_json::json!(["kronbot_id"]));
}
