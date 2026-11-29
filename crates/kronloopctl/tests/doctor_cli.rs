//! `kronloopctl doctor` and `kronloopctl setup` in a temp data dir.
//!
//! Hermetic: the unit PATH is the debug-only `KRONLOOP_TEST_UNIT_PATH`
//! (`%h/.local/bin` plus a folder of fakes), so the real `claude`,
//! `loginctl`, `bwrap` and `socat` are never found; the keyring store is the
//! stand-in file (`KRONLOOP_TEST_KEYRING_FILE`); the scheduler is the fake
//! `systemctl` from `support`.
#![cfg(all(target_os = "linux", debug_assertions))]

mod support;

use assert_cmd::Command;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

fn data(td: &TempDir) -> PathBuf {
    td.path().join("data")
}

fn home(td: &TempDir) -> PathBuf {
    td.path().join("home")
}

/// Fakes found only through the unit PATH.
fn unit_bin(td: &TempDir) -> PathBuf {
    let bin = td.path().join("unitbin");
    std::fs::create_dir_all(&bin).unwrap();
    bin
}

fn script(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A fake `claude` at `path`: logged in when `$HOME/logged-in` exists (the
/// stored login) or `CLAUDE_CODE_OAUTH_TOKEN` is set; never a model call.
fn fake_claude(path: &Path) {
    script(
        path,
        r#"case "$1" in
--version) echo "9.9.9 (Claude Code)" ;;
auth)
  if [ -n "$CLAUDE_CODE_OAUTH_TOKEN" ]; then
    echo '{"loggedIn":true,"authMethod":"oauth_token","loginExpiresAt":null}'
  elif [ -f "$HOME/logged-in" ]; then
    echo '{"loggedIn":true,"email":"x@example.com","loginExpiresAt":"2026-12-04T13:13:46.728Z"}'
  else
    echo '{"loggedIn":false,"authMethod":"none"}'
  fi ;;
*) echo "unexpected call: $*" >&2; exit 9 ;;
esac
"#,
    );
}

/// `claude` in `~/.local/bin` (on the unit PATH through `%h`), logged in.
fn claude_on_unit_path(td: &TempDir) {
    fake_claude(&home(td).join(".local/bin/claude"));
    std::fs::write(home(td).join("logged-in"), "").unwrap();
}

fn fake_loginctl(td: &TempDir, linger: &str) {
    script(
        &unit_bin(td).join("loginctl"),
        &format!(
            "[ \"$1 $2 $3 $4\" = \"show-user tester -p Linger\" ] || exit 7\necho Linger={linger}\n"
        ),
    );
}

fn ctl(td: &TempDir) -> Command {
    let mut c = Command::cargo_bin("kronloopctl").unwrap();
    support::fake_env(&mut c, td);
    c.env(
        "KRONLOOP_TEST_KEYRING_FILE",
        td.path().join("fake-keyring.json"),
    )
    .env("KRONLOOP_DATA_DIR", data(td))
    .env(
        "KRONLOOP_TEST_UNIT_PATH",
        format!("%h/.local/bin:{}", unit_bin(td).display()),
    )
    .env("USER", "tester")
    .env("KRONLOOP_FAKE_TZ_OFFSET_MIN", "60")
    .env_remove("CLAUDE_CODE_OAUTH_TOKEN")
    .env_remove("KRONLOOP_RUN_ID")
    .env("KRONLOOP_AGENT", "doctor-test");
    c
}

fn db(td: &TempDir) -> rusqlite::Connection {
    rusqlite::Connection::open(data(td).join("kronloop.db")).unwrap()
}

/// `job add` (disabled), then enabled straight in the database so no unit
/// is installed; returns its prompt path.
fn add_job(td: &TempDir, name: &str) -> String {
    let prompt = td.path().join(format!("{name}.md"));
    std::fs::write(&prompt, "say hi").unwrap();
    ctl(td)
        .args(["job", "add", "--name", name, "--cron", "0 * * * *"])
        .arg("--prompt-file")
        .arg(&prompt)
        .args(["--enabled", "false"])
        .assert()
        .success();
    let conn = db(td);
    conn.execute("UPDATE jobs SET enabled = 1 WHERE name = ?1", [name])
        .unwrap();
    conn.query_row(
        "SELECT prompt_path FROM jobs WHERE name = ?1",
        [name],
        |r| r.get(0),
    )
    .unwrap()
}

fn set_secret(td: &TempDir, name: &str, value: &str) {
    ctl(td)
        .args(["secret", "set", name])
        .write_stdin(format!("{value}\n"))
        .assert()
        .success();
}

/// `doctor --json`: (exit code, report).
fn doctor_json(td: &TempDir) -> (i32, serde_json::Value) {
    let out = ctl(td)
        .args(["--json", "doctor"])
        .write_stdin("")
        .output()
        .unwrap();
    let report = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stdout)));
    (out.status.code().unwrap(), report)
}

fn checks<'a>(report: &'a serde_json::Value, id: &str) -> Vec<&'a serde_json::Value> {
    report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["check"] == id)
        .collect()
}

fn one<'a>(report: &'a serde_json::Value, id: &str) -> &'a serde_json::Value {
    let found = checks(report, id);
    assert_eq!(found.len(), 1, "one `{id}` line in {report:#}");
    found[0]
}

#[test]
fn doctor_reports_each_job_problem_and_exits_1() {
    let td = tempfile::tempdir().unwrap();
    claude_on_unit_path(&td);
    fake_loginctl(&td, "yes");
    let prompt = add_job(&td, "broken");
    add_job(&td, "fine");
    std::fs::remove_file(&prompt).unwrap();
    let hook = td.path().join("no-such-hook.sh");
    db(&td)
        .execute(
            "UPDATE jobs SET cwd = ?1, post_run_hook = ?2, secret_keys = '[\"NTFY_TOPIC\"]' \
             WHERE name = 'broken'",
            [
                td.path().join("no-such-folder").to_str().unwrap(),
                hook.to_str().unwrap(),
            ],
        )
        .unwrap();

    let out = ctl(&td).arg("doctor").write_stdin("").assert().code(1);
    let text = String::from_utf8_lossy(&out.get_output().stdout).into_owned();
    for needle in [
        "fail  broken: prompt file",
        "fail  broken: working folder",
        "fail  broken: after-run hook",
        "fail  broken: secret NTFY_TOPIC is not set",
        "fix: kronloopctl secret set NTFY_TOPIC",
        "ok    fine: ready",
        "4 problem(s) to fix",
    ] {
        assert!(text.contains(needle), "missing `{needle}` in:\n{text}");
    }

    let (code, report) = doctor_json(&td);
    assert_eq!(code, 1);
    assert_eq!(report["ok"], false);
    for id in ["job_prompt", "job_cwd", "job_hook", "job_secret"] {
        let c = one(&report, id);
        assert_eq!(c["level"], "fail", "{c}");
        assert_eq!(c["job"], "broken");
        assert!(c["fix"].is_string(), "{c}");
    }
    assert_eq!(one(&report, "job")["job"], "fine");
}

#[test]
fn doctor_all_ok_exits_0_with_json_shape() {
    let td = tempfile::tempdir().unwrap();
    claude_on_unit_path(&td);
    fake_loginctl(&td, "yes");
    let (code, report) = doctor_json(&td);
    assert_eq!(code, 0, "{report:#}");
    assert_eq!(report["ok"], true);
    assert_eq!(
        report["unit_path"],
        format!(
            "{}/.local/bin:{}",
            home(&td).display(),
            unit_bin(&td).display()
        )
    );
    let list = report["checks"].as_array().unwrap();
    for c in list {
        let keys: Vec<&String> = c.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["check", "fix", "job", "level", "message"], "{c}");
        assert!(["ok", "info", "warn", "fail"].contains(&c["level"].as_str().unwrap()));
    }
    for id in [
        "claude",
        "claude_login",
        "scheduler",
        "linger",
        "secrets",
        "data",
    ] {
        assert_eq!(one(&report, id)["level"], "ok", "{report:#}");
    }
    let claude = one(&report, "claude")["message"].as_str().unwrap();
    assert!(claude.contains("9.9.9"), "{claude}");
    // The expiry from `claude auth status --json`, in device time.
    let login = one(&report, "claude_login")["message"].as_str().unwrap();
    assert!(
        login.ends_with("the login ends 2026-12-04T14:13:46+01:00"),
        "{login}"
    );
    assert!(
        !login.contains("example.com"),
        "no account details: {login}"
    );
}

#[test]
fn claude_is_looked_up_on_the_unit_path_not_the_shell_path() {
    // On the unit PATH only (`~/.local/bin`): found.
    let td = tempfile::tempdir().unwrap();
    claude_on_unit_path(&td);
    fake_loginctl(&td, "yes");
    let (_, report) = doctor_json(&td);
    assert_eq!(one(&report, "claude")["level"], "ok");

    // On the shell PATH only: not found, with the link command as the fix.
    let td = tempfile::tempdir().unwrap();
    fake_loginctl(&td, "yes");
    let shell_bin = support::fake_systemd(&td);
    fake_claude(&shell_bin.join("claude"));
    std::fs::create_dir_all(home(&td)).unwrap();
    std::fs::write(home(&td).join("logged-in"), "").unwrap();
    let (code, report) = doctor_json(&td);
    assert_eq!(code, 1);
    let c = one(&report, "claude");
    assert_eq!(c["level"], "fail");
    let fix = c["fix"].as_str().unwrap();
    assert!(
        fix.contains(&format!("ln -s {}", shell_bin.join("claude").display())),
        "{fix}"
    );
    assert!(checks(&report, "claude_login").is_empty());
}

#[test]
fn a_token_in_the_shell_does_not_count_as_a_login() {
    let td = tempfile::tempdir().unwrap();
    fake_claude(&home(&td).join(".local/bin/claude"));
    fake_loginctl(&td, "yes");
    let out = ctl(&td)
        .args(["--json", "doctor"])
        .env("CLAUDE_CODE_OAUTH_TOKEN", "from-bashrc")
        .write_stdin("")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let login = one(&report, "claude_login");
    assert_eq!(login["level"], "fail", "{login}");
    assert!(login["fix"].as_str().unwrap().contains("claude"));
}

#[test]
fn linger_off_fails_and_on_is_ok() {
    let td = tempfile::tempdir().unwrap();
    claude_on_unit_path(&td);
    fake_loginctl(&td, "no");
    let (code, report) = doctor_json(&td);
    assert_eq!(code, 1);
    let linger = one(&report, "linger");
    assert_eq!(linger["level"], "fail");
    assert_eq!(linger["fix"], "sudo loginctl enable-linger tester");
    assert!(linger["message"]
        .as_str()
        .unwrap()
        .contains("jobs stop when you log out"));

    fake_loginctl(&td, "yes");
    let (code, report) = doctor_json(&td);
    assert_eq!(code, 0, "{report:#}");
    assert_eq!(one(&report, "linger")["level"], "ok");
}

#[test]
fn missing_loginctl_skips_the_linger_check() {
    let td = tempfile::tempdir().unwrap();
    claude_on_unit_path(&td);
    let (code, report) = doctor_json(&td);
    assert_eq!(code, 0, "{report:#}");
    assert_eq!(one(&report, "linger")["level"], "info");
}

#[test]
fn api_key_secret_warns_and_token_jobs_are_listed() {
    let td = tempfile::tempdir().unwrap();
    claude_on_unit_path(&td);
    fake_loginctl(&td, "yes");
    add_job(&td, "billing");
    add_job(&td, "tokened");
    add_job(&td, "plain");
    set_secret(&td, "ANTHROPIC_API_KEY", "sk-test");
    set_secret(&td, "CLAUDE_CODE_OAUTH_TOKEN", "tok-test");
    let conn = db(&td);
    conn.execute(
        "UPDATE jobs SET secret_keys = '[\"ANTHROPIC_API_KEY\",\"GH\"]' WHERE name = 'billing'",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE jobs SET secret_keys = '[\"CLAUDE_CODE_OAUTH_TOKEN\"]' WHERE name = 'tokened'",
        [],
    )
    .unwrap();
    set_secret(&td, "GH", "gh-test");

    let (code, report) = doctor_json(&td);
    assert_eq!(code, 0, "warnings and info don't fail: {report:#}");
    let warn = one(&report, "job_api_key");
    assert_eq!(warn["level"], "warn");
    assert_eq!(warn["job"], "billing");
    assert_eq!(warn["fix"], "kronloopctl job update billing --secrets GH");

    // E4: jobs on the stored login get an info line; the token job doesn't.
    let mut infos: Vec<&str> = checks(&report, "job_token")
        .iter()
        .map(|c| {
            assert_eq!(c["level"], "info");
            c["job"].as_str().unwrap()
        })
        .collect();
    infos.sort_unstable();
    assert_eq!(infos, ["billing", "plain"]);
    let plain = checks(&report, "job_token")
        .into_iter()
        .find(|c| c["job"] == "plain")
        .unwrap();
    assert!(plain["fix"]
        .as_str()
        .unwrap()
        .starts_with("kronloopctl job update plain --secrets CLAUDE_CODE_OAUTH_TOKEN"));
    let billing = checks(&report, "job_token")
        .into_iter()
        .find(|c| c["job"] == "billing")
        .unwrap();
    assert!(billing["fix"]
        .as_str()
        .unwrap()
        .starts_with("kronloopctl job update billing --secrets GH,CLAUDE_CODE_OAUTH_TOKEN "));
    // The token itself is checked with the unit env plus the token.
    assert_eq!(one(&report, "claude_token")["level"], "ok");
}

#[test]
fn boxed_jobs_need_bwrap_and_socat_on_the_unit_path() {
    let td = tempfile::tempdir().unwrap();
    claude_on_unit_path(&td);
    fake_loginctl(&td, "yes");
    add_job(&td, "boxy");
    db(&td)
        .execute("UPDATE jobs SET boxed = 1, ask_first = 1", [])
        .unwrap();
    let (_, report) = doctor_json(&td);
    let tools = checks(&report, "box_tools");
    assert_eq!(tools.len(), 2, "{report:#}");
    assert!(tools.iter().all(|c| c["level"] == "warn"));

    script(&unit_bin(&td).join("bwrap"), "exit 0\n");
    script(&unit_bin(&td).join("socat"), "exit 0\n");
    let (_, report) = doctor_json(&td);
    assert_eq!(one(&report, "box_tools")["level"], "ok");
}

fn store(td: &TempDir) -> Option<String> {
    db(td)
        .query_row(
            "SELECT value FROM settings WHERE key = 'secrets_backend'",
            [],
            |r| r.get(0),
        )
        .ok()
}

#[test]
fn setup_without_a_terminal_switches_with_flags_and_runs_doctor() {
    let td = tempfile::tempdir().unwrap();
    claude_on_unit_path(&td);
    fake_loginctl(&td, "yes");

    // No terminal, no flags: refused, nothing changed.
    ctl(&td).arg("setup").write_stdin("").assert().code(64);
    // A store but no --yes: refused, nothing changed.
    ctl(&td)
        .args(["setup", "--secrets", "file"])
        .write_stdin("")
        .assert()
        .code(64);
    assert_eq!(store(&td), None);

    let out = ctl(&td)
        .args(["setup", "--secrets", "file", "--yes"])
        .write_stdin("")
        .assert()
        .success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).into_owned();
    assert_eq!(store(&td).as_deref(), Some("file"));
    for needle in [
        "only your user can read it",
        "not root",
        "secret store: file (",
        "claude setup-token",
        "kronloopctl secret set CLAUDE_CODE_OAUTH_TOKEN",
        "Checking (kronloopctl doctor):",
        "ok    Secret store: file ",
        // Alerts are off and no job has a post-run hook: the one warning.
        "warn  Alerts: off",
        "No failures, 1 warning(s).",
        "kronloopctl import <FILE>",
    ] {
        assert!(text.contains(needle), "missing `{needle}` in:\n{text}");
    }
}

#[test]
fn setup_twice_is_safe() {
    let td = tempfile::tempdir().unwrap();
    claude_on_unit_path(&td);
    fake_loginctl(&td, "yes");
    set_secret(&td, "NTFY_TOPIC", "topic");
    ctl(&td)
        .args(["setup", "--secrets", "file", "--move", "--yes"])
        .write_stdin("")
        .assert()
        .success();
    let secrets: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(data(&td).join("secrets.json")).unwrap())
            .unwrap();
    assert_eq!(secrets["NTFY_TOPIC"], "topic");

    // Again, same store, no --yes needed: nothing changes.
    let out = ctl(&td)
        .args(["setup", "--secrets", "file"])
        .write_stdin("")
        .assert()
        .success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).into_owned();
    assert!(text.contains("Keeping the file ("), "{text}");
    assert_eq!(store(&td).as_deref(), Some("file"));
    let switches: i64 = db(&td)
        .query_row(
            "SELECT COUNT(*) FROM audit_log WHERE action = 'secrets_backend'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(switches, 1, "one switch, not two");
}

#[test]
fn a_secrets_file_others_can_read_fails() {
    let td = tempfile::tempdir().unwrap();
    claude_on_unit_path(&td);
    fake_loginctl(&td, "yes");
    ctl(&td)
        .args(["secret", "backend", "file", "--yes"])
        .write_stdin("")
        .assert()
        .success();
    set_secret(&td, "NTFY_TOPIC", "topic");
    let file = data(&td).join("secrets.json");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let (code, report) = doctor_json(&td);
    assert_eq!(code, 1);
    let c = one(&report, "secrets");
    assert_eq!(c["level"], "fail");
    assert_eq!(c["fix"], format!("chmod 600 {}", file.display()));
}

#[test]
fn secret_value_in_job_env_warns_with_adopt_fix() {
    let td = tempfile::tempdir().unwrap();
    claude_on_unit_path(&td);
    fake_loginctl(&td, "yes");
    add_job(&td, "leaky");
    add_job(&td, "tidy");
    set_secret(&td, "GITHUB_TOKEN", "ghp-in-store");
    let conn = db(&td);
    conn.execute(
        "UPDATE jobs SET env = '{\"GITHUB_TOKEN\":\"ghp-plain-value\",\"PLAIN\":\"x\"}' \
         WHERE name = 'leaky'",
        [],
    )
    .unwrap();
    // A non-secret env key is no reason to warn.
    conn.execute(
        "UPDATE jobs SET env = '{\"PLAIN\":\"x\"}' WHERE name = 'tidy'",
        [],
    )
    .unwrap();

    let (code, report) = doctor_json(&td);
    assert_eq!(code, 0, "a warning doesn't fail: {report:#}");
    let warn = one(&report, "job_env_secret");
    assert_eq!(warn["level"], "warn");
    assert_eq!(warn["job"], "leaky");
    assert_eq!(warn["fix"], "kronloopctl secret adopt leaky");
    assert!(warn["message"].as_str().unwrap().contains("GITHUB_TOKEN"));
    let raw = report.to_string();
    assert!(!raw.contains("ghp-plain-value"), "a value was printed");
}
