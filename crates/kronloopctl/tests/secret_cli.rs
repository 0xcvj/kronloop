//! `kronloopctl secret …` in a temp data dir. The keyring store is always the
//! debug-only stand-in file (`KRONLOOP_TEST_KEYRING_FILE`), so these tests
//! never reach the real keyring.
#![cfg(all(unix, debug_assertions))]

mod support;

use assert_cmd::Command;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use tempfile::TempDir;

fn data(td: &TempDir) -> PathBuf {
    td.path().join("data")
}

fn stand_in(td: &TempDir) -> PathBuf {
    td.path().join("fake-keyring.json")
}

fn ctl(td: &TempDir) -> Command {
    let mut c = Command::cargo_bin("kronloopctl").unwrap();
    support::fake_env(&mut c, td);
    c.env("KRONLOOP_TEST_KEYRING_FILE", stand_in(td))
        .env("KRONLOOP_DATA_DIR", data(td))
        .env_remove("KRONLOOP_RUN_ID")
        .env("KRONLOOP_AGENT", "secret-test");
    c
}

fn read_json(path: &std::path::Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn db(td: &TempDir) -> rusqlite::Connection {
    rusqlite::Connection::open(data(td).join("kronloop.db")).unwrap()
}

fn list_json(td: &TempDir) -> serde_json::Value {
    let out = ctl(td)
        .args(["--json", "secret", "list"])
        .assert()
        .success();
    serde_json::from_slice(&out.get_output().stdout).unwrap()
}

#[test]
fn set_list_delete_on_the_file_store() {
    let td = tempfile::tempdir().unwrap();
    ctl(&td)
        .args(["secret", "backend", "file", "--yes"])
        .assert()
        .success();
    ctl(&td)
        .args(["secret", "backend"])
        .assert()
        .success()
        .stdout(predicates::str::starts_with("file ("));

    ctl(&td)
        .args(["secret", "set", "GITHUB_TOKEN"])
        .write_stdin("ghp_value\n")
        .assert()
        .success();
    let file = data(&td).join("secrets.json");
    assert_eq!(
        read_json(&file)["GITHUB_TOKEN"],
        "ghp_value",
        "final newline stripped"
    );
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert!(!stand_in(&td).exists(), "the keyring store was not used");

    // A name with no value yet: in the list as missing.
    db(&td)
        .execute(
            "INSERT INTO known_secret_keys(name, created_at) VALUES('NTFY_TOPIC', 0)",
            [],
        )
        .unwrap();
    let listed = list_json(&td);
    assert_eq!(listed["store"], "file");
    let rows = listed["secrets"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["name"], "GITHUB_TOKEN");
    assert_eq!(rows[0]["state"], "set");
    assert_eq!(rows[1]["state"], "missing");
    let human = ctl(&td).args(["secret", "list"]).assert().success();
    let text = String::from_utf8(human.get_output().stdout.clone()).unwrap();
    assert!(text.contains("GITHUB_TOKEN  set"), "{text}");
    assert!(!text.contains("ghp_value"), "a value was printed");

    // The set row: CLI context with the agent, no value.
    let (ctx, detail): (String, String) = db(&td)
        .query_row(
            "SELECT context_kind, detail FROM audit_log \
             WHERE action='set' AND key_name='GITHUB_TOKEN'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(ctx, "cli");
    let detail: serde_json::Value = serde_json::from_str(&detail).unwrap();
    assert_eq!(detail["cli_agent"], "secret-test");
    assert_eq!(detail["variant"], "create");

    // Delete needs --yes without a terminal.
    ctl(&td)
        .args(["secret", "delete", "GITHUB_TOKEN"])
        .assert()
        .code(64);
    ctl(&td)
        .args(["secret", "delete", "GITHUB_TOKEN", "-y"])
        .assert()
        .success();
    assert!(read_json(&file).get("GITHUB_TOKEN").is_none());
    let names: Vec<String> = list_json(&td)["secrets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(names, vec!["NTFY_TOPIC"], "the deleted name is forgotten");
}

#[test]
fn set_refuses_empty_names_values_and_runs() {
    let td = tempfile::tempdir().unwrap();
    ctl(&td)
        .args(["secret", "set", "EMPTY"])
        .write_stdin("\n")
        .assert()
        .code(64);
    ctl(&td)
        .args(["secret", "set", "  "])
        .write_stdin("x")
        .assert()
        .code(64);
    ctl(&td)
        .args(["secret", "set", "IN_RUN"])
        .env("KRONLOOP_RUN_ID", "run-1")
        .write_stdin("x")
        .assert()
        .code(64)
        .stderr(predicates::str::contains("refused inside a run"));
    ctl(&td)
        .args(["secret", "backend", "file", "--yes"])
        .env("KRONLOOP_RUN_ID", "run-1")
        .assert()
        .code(64);
    // Nothing was stored anywhere.
    assert!(!stand_in(&td).exists());
    assert!(!data(&td).join("secrets.json").exists());
    assert!(list_json(&td)["secrets"].as_array().unwrap().is_empty());
}

#[test]
fn backend_move_copies_and_keeps_the_old_store() {
    let td = tempfile::tempdir().unwrap();
    // Default store = keyring (the stand-in file here).
    ctl(&td)
        .args(["secret", "backend"])
        .assert()
        .success()
        .stdout("system keyring\n");
    ctl(&td)
        .args(["secret", "set", "A_TOKEN"])
        .write_stdin("alpha")
        .assert()
        .success();
    db(&td)
        .execute(
            "INSERT INTO known_secret_keys(name, created_at) VALUES('B_MISSING', 0)",
            [],
        )
        .unwrap();
    assert_eq!(read_json(&stand_in(&td))["A_TOKEN"], "alpha");

    // Without --yes (no terminal): refused, nothing changes.
    ctl(&td)
        .args(["secret", "backend", "file", "--move"])
        .assert()
        .code(64);
    ctl(&td)
        .args(["secret", "backend"])
        .assert()
        .stdout("system keyring\n");

    let out = ctl(&td)
        .args(["secret", "backend", "file", "--move", "--yes"])
        .assert()
        .success();
    let text = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    assert!(text.contains("copied: A_TOKEN"), "{text}");
    assert!(text.contains("not copied: B_MISSING"), "{text}");
    assert!(text.contains("Restart the Kronloop app"), "{text}");
    assert_eq!(
        read_json(&data(&td).join("secrets.json"))["A_TOKEN"],
        "alpha"
    );
    assert_eq!(
        read_json(&stand_in(&td))["A_TOKEN"],
        "alpha",
        "nothing deleted from the old store"
    );
    let listed = list_json(&td);
    assert_eq!(listed["store"], "file");
    assert_eq!(listed["secrets"][0]["state"], "set");

    // One switch row with both store names and the agent, never a value.
    let detail: String = db(&td)
        .query_row(
            "SELECT detail FROM audit_log WHERE action='secrets_backend' AND context_kind='cli'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!detail.contains("alpha"));
    let detail: serde_json::Value = serde_json::from_str(&detail).unwrap();
    assert_eq!(detail["from"], "keyring");
    assert_eq!(detail["to"], "file");
    assert_eq!(detail["cli_agent"], "secret-test");

    // Same store again: nothing to do.
    ctl(&td)
        .args(["secret", "backend", "file", "--yes"])
        .assert()
        .success()
        .stdout(predicates::str::starts_with("already using the file"));
}

#[test]
fn a_shared_secrets_file_is_refused() {
    let td = tempfile::tempdir().unwrap();
    ctl(&td)
        .args(["secret", "backend", "file", "--yes"])
        .assert()
        .success();
    let file = data(&td).join("secrets.json");
    std::fs::write(&file, "{}").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    ctl(&td)
        .args(["secret", "set", "X"])
        .write_stdin("v")
        .assert()
        .code(2)
        .stderr(predicates::str::contains("run chmod 600"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{}");
}
