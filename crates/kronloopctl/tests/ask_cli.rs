//! `kronloopctl ask …` and `job add/update --ask-first` driven as the real
//! binary against a temp data dir. Requests the hook would write are set up
//! through `kronloop_core` on the same data dir. No model call anywhere.

use assert_cmd::Command;
use kronloop_core::ask::store::{AskDecision, AskRequest, AskState, NewAsk};
use kronloop_core::db::Repo;
use kronloop_core::paths::Dirs;
use kronloop_core::run::Trigger;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Output;
use tempfile::TempDir;

mod support;

fn cmd(td: &TempDir) -> Command {
    let mut c = Command::cargo_bin("kronloopctl").unwrap();
    setup(&mut c, td);
    c
}

fn setup(c: &mut Command, td: &TempDir) {
    c.env("KRONLOOP_DATA_DIR", td.path())
        .env_remove("KRONLOOP_RUN_ID")
        .env("KRONLOOP_FAKE_TZ_OFFSET_MIN", "60");
    support::fake_env(c, td);
}

fn run(td: &TempDir, args: &[&str]) -> Output {
    cmd(td).args(args).output().unwrap()
}

fn text(out: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Runs, asserts success, returns stdout.
fn ok_text(td: &TempDir, args: &[&str]) -> String {
    let out = run(td, args);
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{args:?} failed: {stdout}\n{stderr}");
    stdout
}

/// Runs with `--json`, asserts success, returns the parsed stdout.
fn ok(td: &TempDir, args: &[&str]) -> Value {
    let out = cmd(td).arg("--json").args(args).output().unwrap();
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{args:?} failed: {stdout}\n{stderr}");
    serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"))
}

fn dirs(td: &TempDir) -> Dirs {
    let d = td.path().to_path_buf();
    Dirs {
        data: d.clone(),
        prompts: d.join("prompts"),
        logs: d.join("logs"),
        runs: d.join("runs"),
        backups: d.join("backups"),
        kronbots: d.join("kronbots"),
    }
}

fn core<T>(td: &TempDir, f: impl AsyncFnOnce(&Repo, &Dirs) -> T) -> T {
    let dirs = dirs(td);
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let repo = Repo::open_file(&dirs.db_path()).await.unwrap();
        f(&repo, &dirs).await
    })
}

/// A disabled plain job with one running run. Returns (job id, run id).
async fn job_with_run(repo: &Repo, dirs: &Dirs, name: &str) -> (String, String) {
    let new: kronloop_core::job::NewJob = serde_json::from_value(serde_json::json!({
        "name": name, "cron": "0 * * * *", "prompt_body": "x", "enabled": false
    }))
    .unwrap();
    let job = repo.create_job(dirs, new).await.unwrap();
    let run = repo
        .start_run(dirs, &job.id, Trigger::Scheduled)
        .await
        .unwrap();
    (job.id, run.id)
}

async fn ask(repo: &Repo, run_id: &str, input: &str) -> AskRequest {
    repo.ask_create(&NewAsk {
        run_id: run_id.into(),
        kronbot_id: None,
        chat_turn_id: None,
        tool: "Bash".into(),
        input: input.into(),
        input_hash: format!("hash-{input}"),
        rule_key: "delete_folders".into(),
        cwd: None,
        deadline_at: None,
    })
    .await
    .unwrap()
}

/// One pending request on a running run. Returns its id.
fn pending(td: &TempDir) -> String {
    core(td, async |repo, d| {
        let (_, run) = job_with_run(repo, d, "j").await;
        ask(repo, &run, "rm -rf build").await.id
    })
}

fn state_of(td: &TempDir, id: &str) -> (AskState, Option<String>) {
    let id = id.to_string();
    core(td, async move |repo, _| {
        let r = repo.ask_get(&id).await.unwrap().unwrap();
        (r.state, r.decided_by)
    })
}

#[test]
fn ask_list_shows_pending_in_device_time() {
    let td = tempfile::tempdir().unwrap();
    let id = pending(&td);
    let created = state_created(&td, &id);
    // KRONLOOP_FAKE_TZ_OFFSET_MIN=60: device time is UTC+01:00.
    let zone = chrono::FixedOffset::east_opt(3600).unwrap();
    let local = chrono::TimeZone::timestamp_millis_opt(&zone, created)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
    assert!(local.ends_with("+01:00"), "{local}");

    let out = ok_text(&td, &["ask", "list"]);
    assert!(out.contains(&id), "{out}");
    assert!(out.contains(&local), "device time {local} missing: {out}");
    assert!(out.contains("Delete folders"), "{out}");
    assert!(out.contains("rm -rf build"), "{out}");

    let list = ok(&td, &["ask", "list"]);
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["id"], id.as_str());
    assert_eq!(list[0]["state"], "pending");

    // Decided requests leave the list.
    ok_text(&td, &["ask", "deny", &id]);
    assert!(ok(&td, &["ask", "list"]).as_array().unwrap().is_empty());
    assert!(ok_text(&td, &["ask", "list"]).contains("No requests waiting"));
}

fn state_created(td: &TempDir, id: &str) -> i64 {
    let id = id.to_string();
    core(td, async move |repo, _| {
        repo.ask_get(&id).await.unwrap().unwrap().created_at
    })
}

#[test]
fn ask_allow_then_deny_says_already_answered() {
    let td = tempfile::tempdir().unwrap();
    let id = pending(&td);

    let out = ok_text(&td, &["ask", "allow", &id]);
    assert!(out.contains("Allowed"), "{out}");
    assert_eq!(
        state_of(&td, &id),
        (AskState::Allowed, Some("cli".to_string()))
    );

    let out = run(&td, &["ask", "deny", &id]);
    assert!(out.status.success(), "{:?}", text(&out));
    assert!(
        text(&out).0.contains("Already answered"),
        "{:?}",
        text(&out)
    );
    assert_eq!(state_of(&td, &id).0, AskState::Allowed);

    let v = ok(&td, &["ask", "deny", &id]);
    assert_eq!(v["outcome"], "already_decided");
    assert_eq!(v["request"]["state"], "allowed");

    // An unknown id is an error, not "already answered".
    let out = run(&td, &["ask", "allow", "no-such-id"]);
    assert!(!out.status.success());
    assert!(text(&out).1.contains("no-such-id"), "{:?}", text(&out));
}

#[test]
fn ask_allow_refused_in_run() {
    let td = tempfile::tempdir().unwrap();
    let id = pending(&td);
    for args in [
        vec!["ask", "allow", id.as_str()],
        vec!["ask", "deny", id.as_str()],
        vec!["ask", "again", id.as_str()],
        vec!["ask", "rules", "--disable", "push_git"],
        vec!["ask", "rules", "--add-pattern", "terraform apply"],
    ] {
        let out = cmd(&td)
            .env("KRONLOOP_RUN_ID", "run-1")
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(64), "{args:?}: {:?}", text(&out));
        assert!(text(&out).1.contains("inside a run"), "{:?}", text(&out));
    }
    assert_eq!(state_of(&td, &id), (AskState::Pending, None));
    let rules = ok(&td, &["ask", "rules"]);
    assert_eq!(rules.as_array().unwrap().len(), 6);
    assert!(rules
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["enabled"] == true));

    // Reading stays allowed inside a run.
    let out = cmd(&td)
        .env("KRONLOOP_RUN_ID", "run-1")
        .args(["ask", "list"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{:?}", text(&out));
}

#[test]
fn ask_rules_add_and_remove_pattern() {
    let td = tempfile::tempdir().unwrap();
    let rules = ok(&td, &["ask", "rules", "--add-pattern", "terraform apply"]);
    let rules = rules.as_array().unwrap();
    assert_eq!(rules.len(), 7);
    let custom = &rules[6];
    assert_eq!(custom["pattern"], "terraform apply");
    assert_eq!(custom["enabled"], true);
    let key = custom["key"].as_str().unwrap().to_string();
    assert!(key.starts_with("custom:"), "{key}");

    let out = ok_text(&td, &["ask", "rules"]);
    assert!(out.contains("terraform apply"), "{out}");
    assert!(out.contains("Delete folders"), "{out}");

    ok_text(&td, &["ask", "rules", "--disable", "push_git"]);
    let rules = ok(&td, &["ask", "rules"]);
    assert_eq!(rules[1]["key"], "push_git");
    assert_eq!(rules[1]["enabled"], false);
    ok_text(&td, &["ask", "rules", "--enable", "push_git"]);
    assert_eq!(ok(&td, &["ask", "rules"])[1]["enabled"], true);

    let rules = ok(&td, &["ask", "rules", "--remove", &key]);
    assert_eq!(rules.as_array().unwrap().len(), 6);
    assert!(!ok_text(&td, &["ask", "rules"]).contains("terraform apply"));
}

#[test]
fn ask_rules_cannot_remove_builtin() {
    let td = tempfile::tempdir().unwrap();
    let out = run(&td, &["ask", "rules", "--remove", "delete_folders"]);
    assert_eq!(out.status.code(), Some(64), "{:?}", text(&out));
    assert!(
        text(&out).1.contains("built-in rules can be turned off"),
        "{:?}",
        text(&out)
    );
    let rules = ok(&td, &["ask", "rules"]);
    assert_eq!(rules.as_array().unwrap().len(), 6);
    assert_eq!(rules[0]["key"], "delete_folders");

    let out = run(&td, &["ask", "rules", "--enable", "no_such_rule"]);
    assert_eq!(out.status.code(), Some(64), "{:?}", text(&out));
}

#[test]
fn job_add_ask_first_on_codex_refused() {
    let td = tempfile::tempdir().unwrap();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "say hi").unwrap();
    let p = prompt.to_str().unwrap();
    let add = |name: &str, extra: &[&str]| {
        let mut args = vec![
            "job",
            "add",
            "--name",
            name,
            "--cron",
            "0 * * * *",
            "--prompt-file",
            p,
            "--enabled",
            "false",
        ];
        args.extend_from_slice(extra);
        run(&td, &args)
    };

    // With Codex built in, ask-first is refused on it; without it, Codex
    // itself is. Either way nothing is saved.
    let refusal = if cfg!(feature = "codex") {
        "Full access, ask first needs Claude Code."
    } else {
        "Codex is not available in this build"
    };
    let out = add("cx", &["--runtime", "codex", "--ask-first", "on"]);
    assert_eq!(out.status.code(), Some(64), "{:?}", text(&out));
    assert!(text(&out).1.contains(refusal), "{:?}", text(&out));
    // Refused before anything was saved.
    assert!(ok(&td, &["job", "list"]).as_array().unwrap().is_empty());

    // On Claude it saves, and `job get` / `job list` carry the field.
    let out = add("cl", &["--ask-first", "on"]);
    assert!(out.status.success(), "{:?}", text(&out));
    assert_eq!(ok(&td, &["job", "get", "cl"])["ask_first"], true);
    assert_eq!(ok(&td, &["job", "list"])[0]["ask_first"], true);

    // Switching the runtime of an ask-first job to Codex is refused too.
    let out = run(&td, &["job", "update", "cl", "--runtime", "codex"]);
    assert_eq!(out.status.code(), Some(64), "{:?}", text(&out));
    assert!(text(&out).1.contains(refusal), "{:?}", text(&out));
    assert_eq!(ok(&td, &["job", "get", "cl"])["ask_first"], true);
    let v = ok(&td, &["job", "update", "cl", "--ask-first", "off"]);
    assert_eq!(v["ask_first"], false);
    assert_eq!(ok(&td, &["job", "list"])[0]["ask_first"], false);
}

/// `kronloopctl` linked into its own folder with a fake `kronloop-run` next
/// to it (the runner is found as the binary's sibling). The fake writes its
/// argv, one argument a line, to `<td>/runner-argv.txt`.
fn ctl_with_fake_runner(td: &TempDir) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = td.path().join("ctlbin");
    std::fs::create_dir_all(&bin).unwrap();
    let real = assert_cmd::cargo::cargo_bin("kronloopctl");
    let ctl = bin.join("kronloopctl");
    if std::fs::hard_link(&real, &ctl).is_err() {
        std::fs::copy(&real, &ctl).unwrap();
    }
    let argv = td.path().join("runner-argv.txt");
    let runner = bin.join("kronloop-run");
    std::fs::write(
        &runner,
        format!(
            "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\" >> '{}'; done\necho \"trigger=$KRONLOOP_RUN_TRIGGER\" >> '{}'\nexit 0\n",
            argv.display(),
            argv.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&runner, std::fs::Permissions::from_mode(0o755)).unwrap();
    ctl
}

fn runner_argv(td: &TempDir) -> Vec<String> {
    std::fs::read_to_string(td.path().join("runner-argv.txt"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn ctl(td: &TempDir, ctl: &Path, args: &[&str]) -> Output {
    let mut c = Command::new(ctl);
    setup(&mut c, td);
    c.args(args).output().unwrap()
}

#[test]
fn ask_again_starts_job_with_preallow() {
    let td = tempfile::tempdir().unwrap();
    let ctl_path = ctl_with_fake_runner(&td);
    let (job_id, denied, timed_out, waiting) = core(&td, async |repo, d| {
        let (job_id, run) = job_with_run(repo, d, "again").await;
        let denied = ask(repo, &run, "rm -rf a").await.id;
        let timed_out = ask(repo, &run, "rm -rf b").await.id;
        let waiting = ask(repo, &run, "rm -rf c").await.id;
        repo.ask_decide(&denied, AskDecision::Denied, "app")
            .await
            .unwrap();
        repo.ask_decide(&timed_out, AskDecision::TimedOut, "timeout")
            .await
            .unwrap();
        (job_id, denied, timed_out, waiting)
    });

    // A pending request is refused with the reason; nothing starts.
    let out = ctl(&td, &ctl_path, &["ask", "again", &waiting]);
    assert_eq!(out.status.code(), Some(64), "{:?}", text(&out));
    assert!(
        text(&out).1.contains("refused or timed out"),
        "{:?}",
        text(&out)
    );
    assert!(runner_argv(&td).is_empty());

    let out = ctl(&td, &ctl_path, &["ask", "again", &denied]);
    assert!(out.status.success(), "{:?}", text(&out));
    assert_eq!(
        runner_argv(&td),
        vec![
            "--job-id".to_string(),
            job_id.clone(),
            "--preallow".to_string(),
            denied.clone(),
            "trigger=manual".to_string(),
        ]
    );

    std::fs::remove_file(td.path().join("runner-argv.txt")).unwrap();
    let out = ctl(&td, &ctl_path, &["ask", "again", &timed_out]);
    assert!(out.status.success(), "{:?}", text(&out));
    assert_eq!(
        runner_argv(&td)[..4],
        [
            "--job-id".to_string(),
            job_id,
            "--preallow".to_string(),
            timed_out
        ]
    );
    // The fake scheduler was never asked to start anything.
    assert!(support::systemd_log(&td).is_empty());
}
