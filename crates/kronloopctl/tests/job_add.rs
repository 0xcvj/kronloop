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
