mod support;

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

/// With the fake scheduler: `disable` and `delete` always uninstall.
fn ctl(td: &tempfile::TempDir, args: &[&str]) -> std::process::Output {
    let mut c = Command::cargo_bin("kronloopctl").unwrap();
    support::fake_env(&mut c, td);
    c.args(["--data-dir", td.path().to_str().unwrap()])
        .args(args)
        .env_remove("KRONLOOP_RUN_ID")
        .output()
        .unwrap()
}

/// Commands with no JSON output refuse `--json` with a usage error and do
/// nothing.
#[test]
fn json_on_a_command_without_json_output_exits_64() {
    let td = data_dir();
    let file = td.path().join("out.json");
    for args in [
        vec!["--json", "job", "run-now", "ec-1"],
        vec!["--json", "export", "-o", file.to_str().unwrap()],
        vec!["--json", "import", file.to_str().unwrap()],
        vec!["--json", "ask", "again", "nope"],
    ] {
        let out = ctl(&td, &args);
        assert_eq!(out.status.code(), Some(64), "{args:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("has no --json output"),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    assert!(!file.exists(), "export wrote nothing");
}

/// enable/disable/delete print one JSON object with `--json`.
#[test]
fn toggle_and_delete_print_json() {
    let td = data_dir();
    let json = |args: &[&str]| -> serde_json::Value {
        let out = ctl(&td, args);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    };
    // Already disabled: no scheduler call, `changed` false.
    let v = json(&["--json", "job", "disable", "ec-1"]);
    assert_eq!(v["name"], "ec-1");
    assert_eq!(v["enabled"], false);
    let v = json(&["--json", "job", "delete", "ec-1", "--yes"]);
    assert_eq!(v["name"], "ec-1");
    assert_eq!(v["deleted"], true);
}

/// The parser's own errors are usage errors (64); `--help` and `--version`
/// still exit 0.
#[test]
fn parser_errors_exit_64_help_and_version_exit_0() {
    let td = data_dir();
    for args in [
        vec!["--bogus-flag"],
        vec!["job", "get"],
        vec!["job", "frobnicate"],
        vec!["secret", "backend", "nope"],
    ] {
        let out = ctl(&td, &args);
        assert_eq!(
            out.status.code(),
            Some(64),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!out.stderr.is_empty(), "{args:?}: the parser says why");
    }
    for args in [vec!["--help"], vec!["--version"], vec!["job", "--help"]] {
        let out = ctl(&td, &args);
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        assert!(!out.stdout.is_empty(), "{args:?}");
    }
    let help = String::from_utf8(ctl(&td, &["--help"]).stdout).unwrap();
    assert!(help.contains("Exit codes:"), "{help}");
    assert!(help.contains("64  usage error (an unknown flag"), "{help}");
}
