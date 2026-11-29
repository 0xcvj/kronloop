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

/// `job add` (disabled) with `--secrets`, then `env` set straight in the db.
fn job_with_env(td: &TempDir, name: &str, secrets: &str, env: serde_json::Value) {
    let prompt = td.path().join(format!("{name}.md"));
    std::fs::write(&prompt, "body").unwrap();
    ctl(td)
        .args(["job", "add", "--name", name, "--cron", "0 * * * *"])
        .arg("--prompt-file")
        .arg(&prompt)
        .args(["--enabled", "false", "--secrets", secrets])
        .assert()
        .success();
    db(td)
        .execute(
            "UPDATE jobs SET env = ?1 WHERE name = ?2",
            [env.to_string(), name.to_string()],
        )
        .unwrap();
}

/// `(env, secret_keys)` of a job, as stored.
fn job_row(td: &TempDir, name: &str) -> (serde_json::Value, serde_json::Value) {
    let (env, keys): (Option<String>, String) = db(td)
        .query_row(
            "SELECT env, secret_keys FROM jobs WHERE name = ?1",
            [name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    (
        env.map(|e| serde_json::from_str(&e).unwrap())
            .unwrap_or(serde_json::Value::Null),
        serde_json::from_str(&keys).unwrap(),
    )
}

#[test]
fn adopt_moves_secret_values_out_of_the_job_env() {
    let td = tempfile::tempdir().unwrap();
    ctl(&td)
        .args(["secret", "backend", "file", "--yes"])
        .assert()
        .success();
    db(&td)
        .execute(
            "INSERT INTO known_secret_keys(name, created_at) VALUES('GITHUB_TOKEN', 0)",
            [],
        )
        .unwrap();
    job_with_env(
        &td,
        "metrics-daily",
        "NTFY_TOPIC",
        serde_json::json!({
            "GITHUB_TOKEN": "ghp-adopt-value",
            "NTFY_TOPIC": "topic-adopt-value",
            "PLAIN": "keep-me",
        }),
    );
    let before = job_row(&td, "metrics-daily");

    // No terminal and no --yes: refused, nothing moves.
    ctl(&td)
        .args(["secret", "adopt", "metrics-daily"])
        .assert()
        .code(64);
    // Refused inside a run, even with --yes.
    ctl(&td)
        .args(["secret", "adopt", "metrics-daily", "--yes"])
        .env("KRONLOOP_RUN_ID", "run-1")
        .assert()
        .code(64)
        .stderr(predicates::str::contains("refused inside a run"));
    assert_eq!(job_row(&td, "metrics-daily"), before);
    assert!(!data(&td).join("secrets.json").exists());

    let out = ctl(&td)
        .args(["secret", "adopt", "metrics-daily", "--yes"])
        .assert()
        .success();
    let text = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    let err = String::from_utf8(out.get_output().stderr.clone()).unwrap();
    assert!(
        text.contains("moved GITHUB_TOKEN from metrics-daily"),
        "{text}"
    );
    assert!(
        text.contains("moved NTFY_TOPIC from metrics-daily"),
        "{text}"
    );
    for value in ["ghp-adopt-value", "topic-adopt-value"] {
        assert!(
            !text.contains(value) && !err.contains(value),
            "a value was printed"
        );
    }

    let store = read_json(&data(&td).join("secrets.json"));
    assert_eq!(store["GITHUB_TOKEN"], "ghp-adopt-value");
    assert_eq!(store["NTFY_TOPIC"], "topic-adopt-value");
    let (env, keys) = job_row(&td, "metrics-daily");
    assert_eq!(env, serde_json::json!({ "PLAIN": "keep-me" }));
    assert_eq!(keys, serde_json::json!(["NTFY_TOPIC", "GITHUB_TOKEN"]));

    // One job_update audit row, CLI context.
    let (ctx, detail): (String, String) = db(&td)
        .query_row(
            "SELECT context_kind, detail FROM audit_log WHERE action = 'job_update'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(ctx, "cli");
    let detail: serde_json::Value = serde_json::from_str(&detail).unwrap();
    assert_eq!(
        detail["extra"]["fields"],
        serde_json::json!(["env", "secret_keys"])
    );
    // And the app's `allow_list_change` row for the added name (after the
    // one `job add --secrets` wrote).
    let rows: i64 = db(&td)
        .query_row(
            "SELECT COUNT(*) FROM audit_log WHERE action = 'allow_list_change'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rows, 2);
    let (ctx, detail): (String, String) = db(&td)
        .query_row(
            "SELECT context_kind, detail FROM audit_log WHERE action = 'allow_list_change' \
             ORDER BY id DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(ctx, "cli");
    let detail: serde_json::Value = serde_json::from_str(&detail).unwrap();
    assert_eq!(detail["old"], serde_json::json!(["NTFY_TOPIC"]));
    assert_eq!(
        detail["new"],
        serde_json::json!(["NTFY_TOPIC", "GITHUB_TOKEN"])
    );
    assert_eq!(detail["cli_agent"], "secret-test");

    // Again: nothing left to move.
    ctl(&td)
        .args(["secret", "adopt", "--all", "--yes"])
        .assert()
        .success()
        .stdout(predicates::str::contains("nothing to move"));
}

#[test]
fn adopt_keeps_a_value_that_differs_and_a_failed_write_changes_nothing() {
    let td = tempfile::tempdir().unwrap();
    ctl(&td)
        .args(["secret", "backend", "file", "--yes"])
        .assert()
        .success();
    ctl(&td)
        .args(["secret", "set", "SHARED"])
        .write_stdin("in-the-store")
        .assert()
        .success();
    job_with_env(
        &td,
        "first",
        "SHARED,OWN",
        serde_json::json!({ "SHARED": "different", "OWN": "own-value" }),
    );

    let out = ctl(&td)
        .args(["--json", "secret", "adopt", "first", "--yes"])
        .assert()
        .success();
    let v: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(v["store"], "file");
    assert_eq!(v["jobs"][0]["moved"], serde_json::json!(["OWN"]));
    assert_eq!(v["jobs"][0]["kept"][0]["name"], "SHARED");
    let store = read_json(&data(&td).join("secrets.json"));
    assert_eq!(store["SHARED"], "in-the-store", "never overwritten");
    assert_eq!(
        job_row(&td, "first").0,
        serde_json::json!({ "SHARED": "different" })
    );

    // A store that can't be written: the job stays as it was.
    job_with_env(
        &td,
        "second",
        "NEW_ONE",
        serde_json::json!({ "NEW_ONE": "new-value" }),
    );
    let before = job_row(&td, "second");
    let file = data(&td).join("secrets.json");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let out = ctl(&td)
        .args(["secret", "adopt", "second", "--yes"])
        .assert()
        .code(2);
    let text = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    assert!(text.contains("second: unchanged"), "{text}");
    assert_eq!(job_row(&td, "second"), before);
}

/// A pseudo-terminal: (master, slave). The slave is a real terminal, so the
/// hidden prompt runs as it does for a person, without one on the test.
fn pty() -> (std::os::fd::OwnedFd, std::os::fd::OwnedFd) {
    use std::os::fd::FromRawFd;
    // SAFETY: plain libc pty calls; every result is checked, and each fd is
    // owned exactly once.
    unsafe {
        let master = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
        assert!(master >= 0, "posix_openpt");
        assert_eq!(libc::grantpt(master), 0);
        assert_eq!(libc::unlockpt(master), 0);
        let name = libc::ptsname(master);
        assert!(!name.is_null());
        let slave = libc::open(name, libc::O_RDWR | libc::O_NOCTTY);
        assert!(slave >= 0, "open slave");
        (
            std::os::fd::OwnedFd::from_raw_fd(master),
            std::os::fd::OwnedFd::from_raw_fd(slave),
        )
    }
}

fn echo_on(fd: &std::os::fd::OwnedFd) -> bool {
    use std::os::fd::AsRawFd;
    let mut term: libc::termios = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::tcgetattr(fd.as_raw_fd(), &mut term) }, 0);
    term.c_lflag & libc::ECHO != 0
}

#[test]
fn ctrl_c_in_the_hidden_prompt_restores_echo_and_exits_130() {
    use std::io::Read;
    let td = tempfile::tempdir().unwrap();
    ctl(&td)
        .args(["secret", "backend", "file", "--yes"])
        .assert()
        .success();

    let (_master, slave) = pty();
    assert!(echo_on(&slave));
    let mut cmd = std::process::Command::new(assert_cmd::cargo::cargo_bin("kronloopctl"));
    cmd.env("PATH", support::fake_systemd(&td))
        .env("XDG_CONFIG_HOME", td.path().join("config"))
        .env("HOME", td.path().join("home"))
        .env("KRONLOOP_TEST_KEYRING_FILE", stand_in(&td))
        .env("KRONLOOP_DATA_DIR", data(&td))
        .env_remove("KRONLOOP_RUN_ID")
        .env_remove("FAKE_SYSTEMD_FAIL")
        .env("KRONLOOP_AGENT", "secret-test")
        .args(["secret", "set", "API_KEY"])
        .stdin(std::process::Stdio::from(slave.try_clone().unwrap()))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().unwrap();

    // The prompt is printed once the handler is armed and echo is off.
    let mut stderr = child.stderr.take().unwrap();
    let mut seen = Vec::new();
    let mut buf = [0u8; 256];
    while !String::from_utf8_lossy(&seen).contains("Value for API_KEY: ") {
        let n = stderr.read(&mut buf).unwrap();
        assert!(n > 0, "no prompt: {}", String::from_utf8_lossy(&seen));
        seen.extend_from_slice(&buf[..n]);
    }
    assert!(
        !echo_on(&slave),
        "echo should be off while the prompt is open"
    );

    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(130), "status {status:?}");
    assert!(echo_on(&slave), "echo must be back on after Ctrl-C");
    assert_eq!(list_json(&td)["secrets"].as_array().map(Vec::len), Some(0));
}
