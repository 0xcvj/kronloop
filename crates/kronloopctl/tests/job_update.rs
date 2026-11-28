use assert_cmd::Command;
use tempfile::tempdir;

#[test]
fn update_changes_cron() {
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
            "upd-1",
            "--cron",
            "0 * * * *",
            "--prompt-file",
            prompt.to_str().unwrap(),
            "--enabled",
            "false",
        ])
        .assert()
        .success();

    Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "job",
            "update",
            "upd-1",
            "--cron",
            "15 * * * *",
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
            "upd-1",
        ])
        .assert()
        .success();
    let v: serde_json::Value =
        serde_json::from_str(&String::from_utf8(out.get_output().stdout.clone()).unwrap()).unwrap();
    assert_eq!(v["cron"], "15 * * * *");
}

#[test]
fn update_with_no_fields_fails() {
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
            "upd-2",
            "--cron",
            "0 * * * *",
            "--prompt-file",
            prompt.to_str().unwrap(),
            "--enabled",
            "false",
        ])
        .assert()
        .success();

    Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "job",
            "update",
            "upd-2",
        ])
        .assert()
        .failure();
}

#[test]
fn job_update_env_mode_roundtrip() {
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
            "env-1",
            "--cron",
            "0 * * * *",
            "--prompt-file",
            prompt.to_str().unwrap(),
            "--enabled",
            "false",
        ])
        .assert()
        .success();

    // New jobs default to clean env (NewJob env_mode None -> Clean).
    let out = Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "--json",
            "job",
            "get",
            "env-1",
        ])
        .assert()
        .success();
    let v: serde_json::Value =
        serde_json::from_str(&String::from_utf8(out.get_output().stdout.clone()).unwrap()).unwrap();
    assert_eq!(v["env_mode"], "clean");
    assert_eq!(v["memory_access"], "write");

    Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "job",
            "update",
            "env-1",
            "--env-mode",
            "inherit",
            "--memory-access",
            "read",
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
            "env-1",
        ])
        .assert()
        .success();
    let v: serde_json::Value =
        serde_json::from_str(&String::from_utf8(out.get_output().stdout.clone()).unwrap()).unwrap();
    assert_eq!(v["env_mode"], "inherit");
    assert_eq!(v["memory_access"], "read");

    // Human-readable `job get` prints both fields.
    let out = Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "job",
            "get",
            "env-1",
        ])
        .assert()
        .success();
    let text = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    assert!(
        text.contains("env_mode:"),
        "job get should print env_mode: {text}"
    );
    assert!(text.contains("inherit"));
    assert!(text.contains("memory_access:"));
    assert!(text.contains("read"));

    // An unknown value is refused by clap.
    Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "job",
            "update",
            "env-1",
            "--env-mode",
            "bogus",
        ])
        .assert()
        .failure();
}

mod support;

fn ctl_out(td: &tempfile::TempDir, args: &[&str]) -> std::process::Output {
    let mut c = Command::cargo_bin("kronloopctl").unwrap();
    c.env("KRONLOOP_DATA_DIR", td.path())
        .env_remove("KRONLOOP_RUN_ID");
    support::fake_env(&mut c, td);
    c.args(args).output().unwrap()
}

fn ctl_json(td: &tempfile::TempDir, args: &[&str]) -> serde_json::Value {
    let mut all = vec!["--json"];
    all.extend_from_slice(args);
    let out = ctl_out(td, &all);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

/// A disabled subscription job named `j`.
fn plain_job(td: &tempfile::TempDir) {
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "body").unwrap();
    ctl_json(
        td,
        &[
            "job",
            "add",
            "--name",
            "j",
            "--cron",
            "0 * * * *",
            "--prompt-file",
            prompt.to_str().unwrap(),
            "--enabled",
            "false",
        ],
    );
}

fn refused(out: &std::process::Output, line: &str) {
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(64), "{err}");
    assert!(err.contains(line), "{err}");
}

#[test]
fn job_update_local_provider_ollama_needs_model() {
    let td = tempdir().unwrap();
    plain_job(&td);
    let out = ctl_out(&td, &["job", "update", "j", "--local-provider", "ollama"]);
    refused(&out, "A local model needs a model name");
    assert!(ctl_json(&td, &["job", "get", "j"])["runtime"].is_null());
}

#[test]
fn job_update_local_provider_ollama_with_model() {
    let td = tempdir().unwrap();
    plain_job(&td);
    let v = ctl_json(
        &td,
        &[
            "job",
            "update",
            "j",
            "--local-provider",
            "ollama",
            "--model",
            "qwen3:4b",
        ],
    );
    assert_eq!(
        v["runtime"],
        serde_json::json!({"kind": "claude", "codex_profile": null, "local_provider": "ollama"})
    );
    assert_eq!(v["model"], "qwen3:4b");
}

#[test]
fn job_update_local_provider_none_is_explicit_claude() {
    let td = tempdir().unwrap();
    plain_job(&td);
    ctl_json(
        &td,
        &[
            "job",
            "update",
            "j",
            "--local-provider",
            "ollama",
            "--model",
            "qwen3:4b",
        ],
    );
    let v = ctl_json(&td, &["job", "update", "j", "--local-provider", "none"]);
    assert_eq!(
        v["runtime"],
        serde_json::json!({"kind": "claude", "codex_profile": null, "local_provider": null})
    );
}

#[test]
fn job_update_lmstudio_refused() {
    let td = tempdir().unwrap();
    plain_job(&td);
    let out = ctl_out(
        &td,
        &[
            "job",
            "update",
            "j",
            "--local-provider",
            "lmstudio",
            "--model",
            "qwen3:4b",
        ],
    );
    refused(&out, "LM Studio is not supported; use ollama");
    assert!(ctl_json(&td, &["job", "get", "j"])["runtime"].is_null());
}

#[test]
fn job_update_runtime_gemini_refused() {
    let td = tempdir().unwrap();
    plain_job(&td);
    let out = ctl_out(&td, &["job", "update", "j", "--runtime", "gemini"]);
    refused(&out, "Gemini is no longer supported");
}
