use assert_cmd::Command;
use tempfile::tempdir;

#[test]
fn job_add_writes_row_and_prints_id() {
    let td = tempdir().unwrap();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "test prompt body").unwrap();

    let assert = Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "--agent",
            "test-agent",
            "--json",
            "job",
            "add",
            "--name",
            "test-one",
            "--cron",
            "0 * * * *",
            "--prompt-file",
            prompt.to_str().unwrap(),
            "--enabled",
            "false",
        ])
        .assert()
        .success();

    let out = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
    assert_eq!(parsed["name"], "test-one");
    assert!(parsed["id"].as_str().is_some());
    assert_eq!(parsed["enabled"], false);
}

mod support;

/// `job add` (disabled, hourly) with the fake scheduler and extra flags.
fn add_with(td: &tempfile::TempDir, extra: &[&str]) -> std::process::Output {
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "say hi").unwrap();
    let mut c = Command::cargo_bin("kronloopctl").unwrap();
    c.env("KRONLOOP_DATA_DIR", td.path())
        .env_remove("KRONLOOP_RUN_ID");
    support::fake_env(&mut c, td);
    c.args([
        "job",
        "add",
        "--name",
        "rt",
        "--cron",
        "0 * * * *",
        "--prompt-file",
        prompt.to_str().unwrap(),
        "--enabled",
        "false",
    ])
    .args(extra)
    .output()
    .unwrap()
}

fn no_jobs(td: &tempfile::TempDir) -> bool {
    let mut c = Command::cargo_bin("kronloopctl").unwrap();
    c.env("KRONLOOP_DATA_DIR", td.path());
    support::fake_env(&mut c, td);
    let out = c.args(["--json", "job", "list"]).output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    v.as_array().unwrap().is_empty()
}

#[test]
fn job_add_runtime_gemini_refused() {
    let td = tempdir().unwrap();
    let out = add_with(&td, &["--runtime", "gemini"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(64), "{err}");
    assert!(err.contains("Gemini is no longer supported"), "{err}");
    assert!(no_jobs(&td));
}

#[cfg(not(feature = "codex"))]
#[test]
fn job_add_runtime_codex_refused() {
    let td = tempdir().unwrap();
    let out = add_with(&td, &["--runtime", "codex"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(64), "{err}");
    assert!(
        err.contains("Codex is not available in this build"),
        "{err}"
    );
    assert!(no_jobs(&td));
}

#[test]
fn job_add_local_provider_ollama_needs_model() {
    let td = tempdir().unwrap();
    let out = add_with(&td, &["--local-provider", "ollama"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(64), "{err}");
    assert!(err.contains("A local model needs a model name"), "{err}");
    assert!(no_jobs(&td));
}
