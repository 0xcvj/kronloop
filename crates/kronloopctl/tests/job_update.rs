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
