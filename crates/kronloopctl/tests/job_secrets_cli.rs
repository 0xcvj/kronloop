//! `job add` / `job update --secrets` in a temp data dir with the fake
//! scheduler on PATH. Names only: no secret value is ever involved.
#![cfg(unix)]

mod support;

use assert_cmd::Command;
use tempfile::TempDir;

fn ctl(td: &TempDir) -> Command {
    let mut c = Command::cargo_bin("kronloopctl").unwrap();
    support::fake_env(&mut c, td);
    c.env("KRONLOOP_DATA_DIR", td.path().join("data"))
        .env_remove("KRONLOOP_RUN_ID");
    c
}

fn add(td: &TempDir, name: &str, extra: &[&str]) -> std::process::Output {
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "body").unwrap();
    let mut args = vec![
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
    ];
    args.extend_from_slice(extra);
    ctl(td).args(&args).output().unwrap()
}

fn secret_keys(td: &TempDir, name: &str) -> serde_json::Value {
    let out = ctl(td)
        .args(["--json", "job", "get", name])
        .assert()
        .success();
    let v: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    v["secret_keys"].clone()
}

#[test]
fn add_with_secrets_stores_the_names() {
    let td = tempfile::tempdir().unwrap();
    let out = add(
        &td,
        "s-add",
        &["--secrets", "GITHUB_TOKEN, NTFY_TOPIC,GITHUB_TOKEN"],
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        secret_keys(&td, "s-add"),
        serde_json::json!(["GITHUB_TOKEN", "NTFY_TOPIC"])
    );
}

#[test]
fn add_without_secrets_has_none() {
    let td = tempfile::tempdir().unwrap();
    let o = add(&td, "s-plain", &[]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(secret_keys(&td, "s-plain"), serde_json::json!([]));
}

#[test]
fn add_with_an_empty_name_is_a_usage_error_and_adds_nothing() {
    let td = tempfile::tempdir().unwrap();
    let out = add(&td, "s-bad", &["--secrets", "GITHUB_TOKEN,,X"]);
    assert_eq!(out.status.code(), Some(64), "{out:?}");
    ctl(&td).args(["job", "get", "s-bad"]).assert().failure();
}

#[test]
fn update_sets_and_none_clears() {
    let td = tempfile::tempdir().unwrap();
    assert!(add(&td, "s-upd", &[]).status.success());
    ctl(&td)
        .args(["job", "update", "s-upd", "--secrets", "A_KEY,B_KEY"])
        .assert()
        .success()
        .stdout(predicates::str::contains("secret_keys"));
    assert_eq!(
        secret_keys(&td, "s-upd"),
        serde_json::json!(["A_KEY", "B_KEY"])
    );
    ctl(&td)
        .args(["job", "update", "s-upd", "--secrets", "none"])
        .assert()
        .success();
    assert_eq!(secret_keys(&td, "s-upd"), serde_json::json!([]));
}

#[test]
fn update_with_a_blank_name_is_refused() {
    let td = tempfile::tempdir().unwrap();
    assert!(add(&td, "s-blank", &["--secrets", "KEEP_ME"])
        .status
        .success());
    ctl(&td)
        .args(["job", "update", "s-blank", "--secrets", " "])
        .assert()
        .code(64);
    assert_eq!(secret_keys(&td, "s-blank"), serde_json::json!(["KEEP_ME"]));
}
