use assert_cmd::Command;
use tempfile::tempdir;

fn data_dir() -> tempfile::TempDir {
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
            "ec-1",
            "--cron",
            "0 * * * *",
            "--prompt-file",
            prompt.to_str().unwrap(),
            "--enabled",
            "false",
        ])
        .assert()
        .success();
    td
}

#[test]
fn delete_without_yes_exits_64() {
    let td = data_dir();
    let out = Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "job",
            "delete",
            "ec-1",
        ])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(64),
        "stdout/stderr: {} / {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn update_with_no_fields_exits_64() {
    let td = data_dir();
    let out = Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "job",
            "update",
            "ec-1",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(64));
}

#[test]
fn unknown_ident_exits_2() {
    let td = data_dir();
    let out = Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "job",
            "get",
            "does-not-exist",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn invalid_cron_exits_64() {
    // Add with a bogus cron expression.
    let td = tempdir().unwrap();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "body").unwrap();
    let out = Command::cargo_bin("kronloopctl")
        .unwrap()
        .args([
            "--data-dir",
            td.path().to_str().unwrap(),
            "job",
            "add",
            "--name",
            "bad-cron",
            "--cron",
            "this is not a cron expression",
            "--prompt-file",
            prompt.to_str().unwrap(),
            "--enabled",
            "false",
        ])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(64),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}
