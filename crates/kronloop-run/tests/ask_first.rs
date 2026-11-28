//! "Full access, ask first" in the runner (plan Task 4): the hook mode
//! (`kronloop-run --ask-first`, fed JSON on stdin like Claude Code does), the
//! runner's clean-up and "run again, allow this once" (the fake-claude
//! fixture calls the hook command from its `--settings`), and the watcher
//! with a fake notification tool. A temp data dir; no model call; no real
//! `notify-send`; no real wait over 2 s.
//!
//! The tests share process environment variables (the in-process hook reads
//! them), so they run one at a time (`SERIAL`).
#![cfg(unix)]

use kronloop_core::ask::matcher::{input_hash, ToolCall};
use kronloop_core::ask::store::{AskDecision, AskRequest, AskState, NewAsk};
use kronloop_core::db::Repo;
use kronloop_core::job::{EnvMode, Job, NewJob};
use kronloop_core::memory::notifier::NOTIFIER_KEY;
use kronloop_core::paths::Dirs;
use kronloop_core::run::{Run, Trigger};
use kronloop_run::ask_hook::{
    self, deny_json, REFUSED_BY_OWNER, REFUSED_COULD_NOT_CHECK, REFUSED_TOO_LITTLE_TIME,
};
use kronloop_run::ask_watch::{Watch, WatchConfig};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const PUSH: &str = r#"{"session_id":"s","transcript_path":"/tmp/t","cwd":"/tmp","prompt_id":"p","hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"git push origin main"}}"#;
const LS: &str = r#"{"session_id":"s","cwd":"/tmp","hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"ls -la"}}"#;

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_kronloop-run"))
}

fn fixture() -> PathBuf {
    let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.pop();
    p.pop();
    p.join("tests/fixtures/fake-claude/fake-claude.sh")
}

fn reset_env() {
    for key in [
        "KRONLOOP_RUN_ID",
        "KRONLOOP_FAKE_NOW_MS",
        ask_hook::HOOK_TIMEOUT_ENV,
    ] {
        std::env::remove_var(key);
    }
}

struct H {
    _serial: tokio::sync::MutexGuard<'static, ()>,
    tmp: tempfile::TempDir,
    dirs: Dirs,
    repo: Repo,
}

async fn h() -> H {
    let serial = SERIAL.lock().await;
    reset_env();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    let dirs = Dirs {
        data: root.clone(),
        prompts: root.join("prompts"),
        logs: root.join("logs"),
        runs: root.join("runs"),
        backups: root.join("backups"),
        kronbots: root.join("kronbots"),
    };
    dirs.ensure().unwrap();
    std::env::set_var("KRONLOOP_DATA_DIR", &root);
    let repo = Repo::open_file(&dirs.db_path()).await.unwrap();
    H {
        _serial: serial,
        tmp,
        dirs,
        repo,
    }
}

impl H {
    fn root(&self) -> &Path {
        self.tmp.path()
    }

    /// A plain Claude job with "Full access, ask first", inherit env.
    async fn job(&self, name: &str, timeout_sec: i64) -> Job {
        self.repo
            .create_job(
                &self.dirs,
                NewJob {
                    env_mode: Some(EnvMode::Inherit),
                    name: name.into(),
                    cron: "0 3 * * *".into(),
                    prompt_body: "Do the round".into(),
                    enabled: true,
                    model: None,
                    cwd: None,
                    allowed_tools: None,
                    mcp: None,
                    env: None,
                    timeout_sec: Some(timeout_sec),
                    dangerously_skip_permissions: false,
                    post_run_hook: None,
                    secret_keys: vec![],
                    run_once: false,
                    kronbot_id: None,
                    runtime: None,
                    ask_first: Some(true),
                    boxed: None,
                    box_folders: None,
                },
            )
            .await
            .unwrap()
    }

    async fn run_row(&self, job: &Job) -> Run {
        self.repo
            .start_run(&self.dirs, &job.id, Trigger::Manual)
            .await
            .unwrap()
    }

    /// `kronloop-run --ask-first` with `input` on stdin, started now.
    fn hook(&self, run_id: Option<&str>, input: &str, envs: &[(&str, String)]) -> Child {
        let mut cmd = Command::new(bin());
        cmd.arg("--ask-first")
            .env("KRONLOOP_DATA_DIR", self.root())
            .env_remove("KRONLOOP_RUN_ID")
            .env_remove("KRONLOOP_FAKE_NOW_MS")
            .env_remove(ask_hook::HOOK_TIMEOUT_ENV)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(id) = run_id {
            cmd.env("KRONLOOP_RUN_ID", id);
        }
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child
    }

    fn hook_output(&self, run_id: Option<&str>, input: &str) -> Output {
        self.hook(run_id, input, &[]).wait_with_output().unwrap()
    }

    async fn asks(&self, run_id: &str) -> Vec<AskRequest> {
        self.repo.ask_list_for_run(run_id).await.unwrap()
    }

    /// The run's first request once it exists (at most 2 s).
    async fn wait_pending(&self, run_id: &str) -> AskRequest {
        let until = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(row) = self
                .asks(run_id)
                .await
                .into_iter()
                .find(|r| r.state == AskState::Pending)
            {
                return row;
            }
            assert!(Instant::now() < until, "no pending request");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The `claude` on PATH: the fixture, with `script` sourced inside it.
    fn claude_path(&self, script: &str) -> String {
        let bin = self.root().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(self.root().join("model.sh"), script).unwrap();
        let wrapper = format!(
            "#!/usr/bin/env bash\nexport FAKE_CLAUDE_SCRIPT='{}'\nexec '{}' \"$@\"\n",
            self.root().join("model.sh").display(),
            fixture().display()
        );
        let claude = bin.join("claude");
        std::fs::write(&claude, wrapper).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        format!("{}:/usr/bin:/bin", bin.display())
    }

    /// Runs the job through the runner binary.
    fn run_job(&self, job: &Job, extra: &[&str], path: &str, envs: &[(&str, &str)]) -> Output {
        let mut cmd = Command::new(bin());
        cmd.env("KRONLOOP_DATA_DIR", self.root())
            .env("PATH", path)
            .env_remove("KRONLOOP_RUN_ID")
            .env_remove("KRONLOOP_FAKE_NOW_MS")
            .env_remove(ask_hook::HOOK_TIMEOUT_ENV)
            .args(["--job-id", &job.id])
            .args(extra);
        for (k, v) in envs {
            cmd.env(k, v);
        }
        cmd.output().unwrap()
    }

    async fn last_run(&self, job: &Job) -> Run {
        let runs = self
            .repo
            .list_runs(kronloop_core::run::RunFilters {
                job_id: Some(job.id.clone()),
                ..Default::default()
            })
            .await
            .unwrap();
        runs.into_iter().max_by_key(|r| r.started_at).unwrap()
    }
}

/// The fixture calls the hook command it finds in `--settings` with the
/// JSON in `$CALL`, writing its stdout to `$OUT.<n>`.
const CALL_HOOK: &str = r#"
settings=
prev=
for a in "$@"; do
  if [ "$prev" = "--settings" ]; then settings="$a"; fi
  prev="$a"
done
hook=$(printf '%s' "$settings" | sed -E 's/.*"command":"([^"]*)".*/\1/')
call_hook() { printf '%s' "$CALL" | eval "$hook"; }
"#;

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[tokio::test]
async fn no_match_allows_silently() {
    let h = h().await;
    let job = h.job("quiet", 600).await;
    let run = h.run_row(&job).await;
    let out = h.hook_output(Some(&run.id), LS);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(stdout(&out), "");
    assert!(h.asks(&run.id).await.is_empty());
}

#[tokio::test]
async fn match_creates_pending_and_waits_then_allow() {
    let h = h().await;
    let job = h.job("pusher", 600).await;
    let run = h.run_row(&job).await;
    let child = h.hook(Some(&run.id), PUSH, &[]);
    let row = h.wait_pending(&run.id).await;
    assert_eq!(row.tool, "Bash");
    assert_eq!(row.rule_key, "push_git");
    assert_eq!(row.runtime, "claude");
    assert_eq!(row.cwd.as_deref(), Some("/tmp"));
    assert!(row.input.contains("git push origin main"), "{}", row.input);
    tokio::time::sleep(Duration::from_millis(200)).await;
    h.repo
        .ask_decide(&row.id, AskDecision::Allowed, "app")
        .await
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(stdout(&out), "");
    let log = std::fs::read_to_string(&run.log_path).unwrap();
    assert!(
        log.contains("ask first: git push origin main  (rule: Push to git)"),
        "{log}"
    );
    assert!(log.contains("ask first: allowed by app"), "{log}");
}

#[tokio::test]
async fn deny_prints_reason() {
    let h = h().await;
    let job = h.job("pusher", 600).await;
    let run = h.run_row(&job).await;
    let child = h.hook(Some(&run.id), PUSH, &[]);
    let row = h.wait_pending(&run.id).await;
    h.repo
        .ask_decide(&row.id, AskDecision::Denied, "cli")
        .await
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        stdout(&out),
        r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"Refused by your owner."}}"#
    );
    let log = std::fs::read_to_string(&run.log_path).unwrap();
    assert!(log.contains("ask first: denied by cli"), "{log}");
}

#[tokio::test]
async fn deadline_capped_by_job_time_left() {
    let h = h().await;
    let job = h.job("short", 600).await;
    let run = h.run_row(&job).await;
    let now = (run.started_at + 300_000).to_string();
    let child = h.hook(Some(&run.id), PUSH, &[("KRONLOOP_FAKE_NOW_MS", now)]);
    let row = h.wait_pending(&run.id).await;
    assert_eq!(row.deadline_at, Some(run.started_at + 540_000));
    h.repo
        .ask_decide(&row.id, AskDecision::Denied, "app")
        .await
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(stdout(&out), deny_json(REFUSED_BY_OWNER));
}

#[tokio::test]
async fn too_little_time_refuses_at_once() {
    let h = h().await;
    let job = h.job("short", 600).await;
    let run = h.run_row(&job).await;
    // 90 s left.
    let now = (run.started_at + 510_000).to_string();
    let started = Instant::now();
    let out = h
        .hook(Some(&run.id), PUSH, &[("KRONLOOP_FAKE_NOW_MS", now)])
        .wait_with_output()
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(
        stdout(&out),
        deny_json("Refused: the job has too little time left to ask.")
    );
    assert_eq!(
        REFUSED_TOO_LITTLE_TIME,
        "Refused: the job has too little time left to ask."
    );
    let rows = h.asks(&run.id).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].state, AskState::TimedOut);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timeout_refuses_with_minutes() {
    let h = h().await;
    let job = h.job("long", 3600).await;
    let run = h.run_row(&job).await;
    // In process: the test moves the fake clock while the hook waits.
    std::env::set_var("KRONLOOP_RUN_ID", &run.id);
    std::env::set_var("KRONLOOP_FAKE_NOW_MS", run.started_at.to_string());
    let task = tokio::spawn(async { ask_hook::answer(PUSH.as_bytes()).await });
    let row = h.wait_pending(&run.id).await;
    assert_eq!(row.deadline_at, Some(run.started_at + 900_000));
    std::env::set_var(
        "KRONLOOP_FAKE_NOW_MS",
        (run.started_at + 901_000).to_string(),
    );
    let out = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
    reset_env();
    assert_eq!(out, deny_json("Refused: no answer within 15 minutes."));
    let row = h.repo.ask_get(&row.id).await.unwrap().unwrap();
    assert_eq!(row.state, AskState::TimedOut);
    assert_eq!(row.decided_by.as_deref(), Some("timeout"));
}

#[tokio::test]
async fn hook_answers_deny_before_its_own_timeout() {
    let h = h().await;
    let job = h.job("long", 3600).await;
    let run = h.run_row(&job).await;
    // Hook timeout 2 s: margin min(30 s, 2 s / 4) = 0.5 s → answer at 1.5 s.
    let started = Instant::now();
    let out = h
        .hook(
            Some(&run.id),
            PUSH,
            &[(ask_hook::HOOK_TIMEOUT_ENV, "2".to_string())],
        )
        .wait_with_output()
        .unwrap();
    let took = started.elapsed();
    assert!(took < Duration::from_secs(2), "{took:?}");
    assert!(took >= Duration::from_millis(1400), "{took:?}");
    assert_eq!(
        stdout(&out),
        deny_json("Refused: no answer within 1 minute.")
    );
    let rows = h.asks(&run.id).await;
    assert_eq!(rows[0].state, AskState::TimedOut);
}

#[tokio::test]
async fn missing_run_id_denies() {
    let h = h().await;
    let out = h.hook_output(None, PUSH);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(stdout(&out), deny_json(REFUSED_COULD_NOT_CHECK));
    // Not even a harmless call is allowed without a run.
    let out = h.hook_output(None, LS);
    assert_eq!(stdout(&out), deny_json(REFUSED_COULD_NOT_CHECK));
    assert_eq!(
        REFUSED_COULD_NOT_CHECK,
        "Refused: Kronloop could not check this action."
    );
}

#[tokio::test]
async fn bad_json_denies() {
    let h = h().await;
    let job = h.job("pusher", 600).await;
    let run = h.run_row(&job).await;
    for input in ["not json", "{}", r#"{"tool_input":{"command":"ls"}}"#] {
        let out = h.hook_output(Some(&run.id), input);
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(stdout(&out), deny_json(REFUSED_COULD_NOT_CHECK), "{input}");
    }
    // An unknown run is no run.
    let out = h.hook_output(Some("no-such-run"), PUSH);
    assert_eq!(stdout(&out), deny_json(REFUSED_COULD_NOT_CHECK));
}

#[tokio::test]
async fn preallowed_allows_once() {
    let h = h().await;
    let job = h.job("pusher", 600).await;
    // The earlier run: the push was refused.
    let first = h.run_row(&job).await;
    let call = ToolCall::from_hook_json(&serde_json::from_str(PUSH).unwrap()).unwrap();
    let refused = h
        .repo
        .ask_create(&NewAsk {
            run_id: first.id.clone(),
            kronbot_id: None,
            chat_turn_id: None,
            tool: "Bash".into(),
            input: "git push origin main".into(),
            input_hash: input_hash(&call),
            rule_key: "push_git".into(),
            cwd: None,
            deadline_at: None,
        })
        .await
        .unwrap();
    h.repo
        .ask_decide(&refused.id, AskDecision::Denied, "app")
        .await
        .unwrap();
    h.repo
        .finish_run(&first.id, 0, 10, false, None, None)
        .await
        .unwrap();

    // Run again, allow this once: the fixture makes the same call twice.
    let out1 = h.root().join("out1");
    let out2 = h.root().join("out2");
    let script = format!(
        "{CALL_HOOK}\ncall_hook > '{}'\ncall_hook > '{}'\n",
        out1.display(),
        out2.display()
    );
    let path = h.claude_path(&script);
    let out = h.run_job(
        &job,
        &["--preallow", &refused.id],
        &path,
        &[("CALL", PUSH), (ask_hook::HOOK_TIMEOUT_ENV, "2")],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let run = h.last_run(&job).await;
    assert_ne!(run.id, first.id);
    assert_eq!(std::fs::read_to_string(&out1).unwrap().trim(), "");
    // The second identical call asked (and timed out on the short hook).
    assert_eq!(
        std::fs::read_to_string(&out2).unwrap().trim(),
        deny_json("Refused: no answer within 1 minute.")
    );
    let rows = h.asks(&run.id).await;
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0].state, AskState::Allowed);
    assert_eq!(rows[0].decided_by.as_deref(), Some("preallowed"));
    assert_eq!(rows[1].state, AskState::TimedOut);
    let log = std::fs::read_to_string(&run.log_path).unwrap();
    assert!(log.contains("ask first: allowed once"), "{log}");
}

#[tokio::test]
async fn runner_cancels_pending_on_exit() {
    let h = h().await;
    let job = h.job("leaver", 600).await;
    let out_file = h.root().join("hook-out");
    // The CLI leaves while its hook still waits.
    let script = format!(
        "{CALL_HOOK}\n( call_hook > '{}' 2>/dev/null & )\nsleep 1\n",
        out_file.display()
    );
    let path = h.claude_path(&script);
    let out = h.run_job(
        &job,
        &[],
        &path,
        &[("CALL", PUSH), (ask_hook::HOOK_TIMEOUT_ENV, "4")],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let run = h.last_run(&job).await;
    let rows = h.asks(&run.id).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].state, AskState::Cancelled);
    assert_eq!(rows[0].decided_by.as_deref(), Some("run_ended"));
    let log = std::fs::read_to_string(&run.log_path).unwrap();
    assert!(
        log.contains("ask first: cancelled (run ended): git push origin main"),
        "{log}"
    );
}

/// A fake `notify-send` that logs its title per call, waits `delay`, then
/// prints `choice`.
fn fake_notifier(dir: &Path, delay: &str, choice: &str) -> PathBuf {
    let bin = dir.join("notify-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let calls = dir.join("notify-calls.txt");
    let script = format!(
        "#!/bin/sh\nfor a in \"$@\"; do last2=\"$last1\"; last1=\"$a\"; done\nprintf '%s\\n' \"$last2\" >> '{}'\nsleep {delay}\nprintf '{choice}\\n'\n",
        calls.display()
    );
    let tool = bin.join("notify-send");
    std::fs::write(&tool, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

fn notify_calls(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("notify-calls.txt"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

async fn pending(h: &H, run: &Run, command: &str) -> AskRequest {
    let call = ToolCall::from_hook_json(&serde_json::json!({
        "tool_name": "Bash", "tool_input": {"command": command}
    }))
    .unwrap();
    h.repo
        .ask_create(&NewAsk {
            run_id: run.id.clone(),
            kronbot_id: None,
            chat_turn_id: None,
            tool: "Bash".into(),
            input: command.into(),
            input_hash: input_hash(&call),
            rule_key: "push_git".into(),
            cwd: None,
            deadline_at: Some(kronloop_core::memory::sleep::now_ms() + 600_000),
        })
        .await
        .unwrap()
}

fn watch_config(run: &Run, path: PathBuf) -> WatchConfig {
    WatchConfig {
        run_id: run.id.clone(),
        bot_name: "Writer".into(),
        os: "linux",
        path: Some(format!("{}:/usr/bin:/bin", path.display()).into()),
        poll: Duration::from_millis(100),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn notification_after_app_decision_changes_nothing() {
    let h = h().await;
    h.repo.settings_set(NOTIFIER_KEY, "desktop").await.unwrap();
    let job = h.job("pusher", 600).await;
    let run = h.run_row(&job).await;
    let row = pending(&h, &run, "git push").await;
    let bin = fake_notifier(h.root(), "0.3", "allow");
    let watch = Watch::start(h.repo.clone(), watch_config(&run, bin))
        .await
        .expect("watcher");
    // The notification is up; the owner answers in the app first.
    let until = Instant::now() + Duration::from_secs(2);
    while notify_calls(h.root()).is_empty() {
        assert!(Instant::now() < until, "no notification");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    h.repo
        .ask_decide(&row.id, AskDecision::Denied, "app")
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(700)).await;
    watch.stop().await;
    let row = h.repo.ask_get(&row.id).await.unwrap().unwrap();
    assert_eq!(row.state, AskState::Denied);
    assert_eq!(row.decided_by.as_deref(), Some("app"));

    // A notification answered first decides, by "notification".
    let other = pending(&h, &run, "git push --force").await;
    let bin = fake_notifier(h.root(), "0", "allow");
    let watch = Watch::start(h.repo.clone(), watch_config(&run, bin))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    watch.stop().await;
    let other = h.repo.ask_get(&other.id).await.unwrap().unwrap();
    assert_eq!(other.state, AskState::Allowed);
    assert_eq!(other.decided_by.as_deref(), Some("notification"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watcher_notifies_once_per_request() {
    let h = h().await;
    let job = h.job("pusher", 600).await;
    let run = h.run_row(&job).await;
    pending(&h, &run, "git push").await;
    pending(&h, &run, "git push --tags").await;
    // Notifier `none`: no watcher, nothing shown.
    let bin = fake_notifier(h.root(), "0", "");
    assert!(
        Watch::start(h.repo.clone(), watch_config(&run, bin.clone()))
            .await
            .is_none()
    );
    assert!(notify_calls(h.root()).is_empty());

    h.repo.settings_set(NOTIFIER_KEY, "desktop").await.unwrap();
    let watch = Watch::start(h.repo.clone(), watch_config(&run, bin))
        .await
        .unwrap();
    // Several polls; the dismissed notifications are not shown again.
    tokio::time::sleep(Duration::from_millis(600)).await;
    watch.stop().await;
    let calls = notify_calls(h.root());
    assert_eq!(
        calls,
        [
            "Writer wants to push to a remote",
            "Writer wants to push to a remote"
        ]
    );
    for row in h.asks(&run.id).await {
        assert_eq!(row.state, AskState::Pending);
    }
}

/// A request of an earlier, finished run of `job`, left in `state`
/// (`None`: pending).
async fn earlier_request(h: &H, job: &Job, state: Option<AskDecision>) -> AskRequest {
    let run = h.run_row(job).await;
    let row = pending(h, &run, "git push origin main").await;
    if let Some(decision) = state {
        h.repo.ask_decide(&row.id, decision, "app").await.unwrap();
    }
    h.repo
        .finish_run(&run.id, 0, 10, false, None, None)
        .await
        .unwrap();
    row
}

async fn run_count(h: &H, job: &Job) -> usize {
    h.repo
        .list_runs(kronloop_core::run::RunFilters {
            job_id: Some(job.id.clone()),
            ..Default::default()
        })
        .await
        .unwrap()
        .len()
}

#[tokio::test]
async fn preallow_refused_inside_a_run() {
    let h = h().await;
    let job = h.job("pusher", 600).await;
    let refused = earlier_request(&h, &job, Some(AskDecision::Denied)).await;
    let path = h.claude_path("");
    let before = run_count(&h, &job).await;
    let out = h.run_job(
        &job,
        &["--preallow", &refused.id],
        &path,
        &[("KRONLOOP_RUN_ID", "some-run")],
    );
    assert_eq!(out.status.code(), Some(7), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("--preallow is refused inside a run"));
    assert_eq!(run_count(&h, &job).await, before, "no run row");
}

#[tokio::test]
async fn preallow_refused_for_allowed_or_pending_request() {
    let h = h().await;
    let job = h.job("pusher", 600).await;
    let other_job = h.job("other", 600).await;
    let allowed = earlier_request(&h, &job, Some(AskDecision::Allowed)).await;
    let waiting = earlier_request(&h, &job, None).await;
    let elsewhere = earlier_request(&h, &other_job, Some(AskDecision::Denied)).await;
    let path = h.claude_path("");
    let before = run_count(&h, &job).await;
    for (id, why) in [
        (allowed.id.as_str(), "only a refused or unanswered request"),
        (waiting.id.as_str(), "only a refused or unanswered request"),
        (elsewhere.id.as_str(), "belongs to another job"),
        ("no-such-request", "no such request"),
    ] {
        let out = h.run_job(&job, &["--preallow", id], &path, &[]);
        assert_eq!(out.status.code(), Some(7), "{out:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(why), "{err}");
    }
    assert_eq!(run_count(&h, &job).await, before, "no run row");
    // A timed-out request qualifies.
    let timed_out = earlier_request(&h, &job, Some(AskDecision::TimedOut)).await;
    let out = h.run_job(&job, &["--preallow", &timed_out.id], &path, &[]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
}

#[tokio::test]
async fn preallow_used_once() {
    let h = h().await;
    let job = h.job("pusher", 600).await;
    // A redo that never makes the call: the allowance stays on that run.
    let unused = earlier_request(&h, &job, Some(AskDecision::Denied)).await;
    let idle = h.claude_path("");
    let out = h.run_job(&job, &["--preallow", &unused.id], &idle, &[]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let out = h.run_job(&job, &["--preallow", &unused.id], &idle, &[]);
    assert_eq!(out.status.code(), Some(7), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("already allowed once"));

    // A redo that used it: refused the second time too.
    let used = earlier_request(&h, &job, Some(AskDecision::Denied)).await;
    let calls = h.claude_path(&format!("{CALL_HOOK}\ncall_hook > /dev/null\n"));
    let out = h.run_job(&job, &["--preallow", &used.id], &calls, &[("CALL", PUSH)]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let run = h.last_run(&job).await;
    let rows = h.asks(&run.id).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].decided_by.as_deref(), Some("preallowed"));
    let before = run_count(&h, &job).await;
    let out = h.run_job(&job, &["--preallow", &used.id], &calls, &[("CALL", PUSH)]);
    assert_eq!(out.status.code(), Some(7), "{out:?}");
    assert_eq!(run_count(&h, &job).await, before);
}

// ---- Boxed runs (boxed plan Task 3) ----

/// A home folder and a working folder for boxed jobs (in the temp folder,
/// which the box may write anyway), and a folder outside every write root
/// (the build's own temp folder, not under `/tmp`).
struct BoxDirs {
    _tmp: tempfile::TempDir,
    _outside: tempfile::TempDir,
    home: PathBuf,
    work: PathBuf,
    outside: PathBuf,
}

fn box_dirs() -> BoxDirs {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let work = tmp.path().join("work");
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(home.join(".ssh/id_rsa"), "key").unwrap();
    let outside = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    BoxDirs {
        home: std::fs::canonicalize(&home).unwrap(),
        work: std::fs::canonicalize(&work).unwrap(),
        outside: std::fs::canonicalize(outside.path()).unwrap(),
        _tmp: tmp,
        _outside: outside,
    }
}

impl H {
    /// A Kronbot job with "Boxed, ask first" in `work`, inherit env.
    async fn boxed_job(&self, name: &str, work: &Path) -> Job {
        self.boxed_job_in(name, Some(work)).await
    }

    /// [`H::boxed_job`] with any working folder, or none (its bot's folder).
    async fn boxed_job_in(&self, name: &str, work: Option<&Path>) -> Job {
        let bot = self
            .repo
            .create_kronbot(
                &self.dirs,
                kronloop_core::kronbot::NewKronbot {
                    name: format!("{name} bot"),
                    role: "".into(),
                    instructions: "Help.".into(),
                    working_style: "".into(),
                    default_runtime: None,
                    default_model: None,
                    default_tools: None,
                    default_secret_keys: vec![],
                    default_cwd: None,
                    memory_enabled: Some(false),
                    memory_char_limit: None,
                },
            )
            .await
            .unwrap();
        let job = self
            .repo
            .create_job(
                &self.dirs,
                NewJob {
                    env_mode: Some(EnvMode::Inherit),
                    name: name.into(),
                    cron: "0 3 * * *".into(),
                    prompt_body: "Do the round".into(),
                    enabled: true,
                    model: None,
                    cwd: work.map(|w| w.to_string_lossy().into_owned()),
                    allowed_tools: None,
                    mcp: None,
                    env: None,
                    timeout_sec: Some(600),
                    dangerously_skip_permissions: false,
                    post_run_hook: None,
                    secret_keys: vec![],
                    run_once: false,
                    kronbot_id: Some(bot.id.clone()),
                    runtime: None,
                    ask_first: None,
                    boxed: None,
                    box_folders: None,
                },
            )
            .await
            .unwrap();
        assert!(job.ask_first && job.boxed, "{job:?}");
        job
    }
}

fn hook_json(tool: &str, cwd: &Path, input: serde_json::Value) -> String {
    serde_json::json!({
        "session_id": "s",
        "cwd": cwd,
        "hook_event_name": "PreToolUse",
        "tool_name": tool,
        "tool_input": input,
    })
    .to_string()
}

#[tokio::test]
async fn boxed_run_refused_when_probe_fails() {
    let h = h().await;
    let b = box_dirs();
    let job = h.boxed_job("boxed", &b.work).await;
    let marker = h.root().join("claude-started");
    let path = h.claude_path(&format!("touch '{}'\n", marker.display()));
    let home = b.home.to_string_lossy().into_owned();
    let out = h.run_job(
        &job,
        &[],
        &path,
        &[("HOME", &home), ("KRONLOOP_BOX_PROBE", "fail:x")],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(!marker.exists(), "the CLI must never start");
    let run = h.last_run(&job).await;
    assert_eq!(
        run.disposition,
        kronloop_core::run::Disposition::ProbeFailed
    );
    assert_eq!(
        run.disposition_detail.as_deref(),
        Some("box_unavailable: x")
    );
    let log = std::fs::read_to_string(&run.log_path).unwrap();
    assert!(
        log.contains(&kronloop_run::box_probe::unavailable_text("x")),
        "{log}"
    );
}

#[tokio::test]
async fn boxed_run_passes_the_sandbox_settings() {
    let h = h().await;
    let b = box_dirs();
    let job = h.boxed_job("boxed", &b.work).await;
    let seen = h.root().join("settings.json");
    let path = h.claude_path(&format!(
        "{CALL_HOOK}\nprintf '%s' \"$settings\" > '{}'\n",
        seen.display()
    ));
    let home = b.home.to_string_lossy().into_owned();
    let out = h.run_job(
        &job,
        &[],
        &path,
        &[("HOME", &home), ("KRONLOOP_BOX_PROBE", "ok")],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let settings: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&seen).unwrap()).unwrap();
    let sandbox = &settings["sandbox"];
    assert_eq!(sandbox["enabled"], true);
    assert_eq!(sandbox["failIfUnavailable"], true);
    let allow: Vec<&str> = sandbox["filesystem"]["allowWrite"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(allow[0], b.work.to_str().unwrap());
    let bot_dir =
        std::fs::canonicalize(h.dirs.kronbot_dir(job.kronbot_id.as_deref().unwrap())).unwrap();
    assert_eq!(allow[1], bot_dir.to_str().unwrap());
    let deny: Vec<&str> = sandbox["filesystem"]["denyRead"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(
        deny.contains(&b.home.join(".ssh").to_str().unwrap()),
        "{deny:?}"
    );
}

/// A Kronbot job without a working folder works in its bot's folder: the
/// CLI starts there, the box may write there, and the hook treats a write
/// there as inside its folders. `jobs.cwd` stays empty.
#[tokio::test]
async fn boxed_job_without_cwd_works_in_its_bot_folder() {
    let h = h().await;
    let b = box_dirs();
    let job = h.boxed_job_in("botdir", None).await;
    assert_eq!(job.cwd, None);
    let bot_dir =
        std::fs::canonicalize(h.dirs.kronbot_dir(job.kronbot_id.as_deref().unwrap())).unwrap();
    let seen = h.root().join("settings.json");
    let pwd = h.root().join("pwd");
    let path = h.claude_path(&format!(
        "{CALL_HOOK}\nprintf '%s' \"$settings\" > '{}'\npwd -P > '{}'\n",
        seen.display(),
        pwd.display()
    ));
    let home = b.home.to_string_lossy().into_owned();
    let out = h.run_job(
        &job,
        &[],
        &path,
        &[("HOME", &home), ("KRONLOOP_BOX_PROBE", "ok")],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        std::fs::read_to_string(&pwd).unwrap().trim(),
        bot_dir.to_str().unwrap(),
        "spawn cwd"
    );
    let settings: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&seen).unwrap()).unwrap();
    let allow: Vec<&str> = settings["sandbox"]["filesystem"]["allowWrite"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(allow[0], bot_dir.to_str().unwrap(), "{allow:?}");

    // The hook: a write in the bot's folder is inside, one outside asks.
    let run = h.run_row(&job).await;
    let inside = hook_json(
        "Write",
        &bot_dir,
        serde_json::json!({ "file_path": bot_dir.join("a.txt"), "content": "hi" }),
    );
    let out = h
        .hook(Some(&run.id), &inside, &[("HOME", home.clone())])
        .wait_with_output()
        .unwrap();
    assert_eq!(stdout(&out), "");
    assert!(h.asks(&run.id).await.is_empty());
    let outside = hook_json(
        "Write",
        &bot_dir,
        serde_json::json!({ "file_path": b.outside.join("notes.txt"), "content": "hi" }),
    );
    let child = h.hook(Some(&run.id), &outside, &[("HOME", home.clone())]);
    let row = h.wait_pending(&run.id).await;
    assert_eq!(row.rule_key, "outside_folders");
    h.repo
        .ask_decide(&row.id, AskDecision::Denied, "app")
        .await
        .unwrap();
    child.wait_with_output().unwrap();
    assert_eq!(h.repo.get_job(&job.id).await.unwrap().cwd, None);
}

#[tokio::test]
async fn hook_off_limits_read_denied() {
    let h = h().await;
    let b = box_dirs();
    let job = h.boxed_job("boxed", &b.work).await;
    let run = h.run_row(&job).await;
    let key = b.home.join(".ssh/id_rsa");
    let input = hook_json("Read", &b.work, serde_json::json!({ "file_path": key }));
    let out = h
        .hook(
            Some(&run.id),
            &input,
            &[("HOME", b.home.to_string_lossy().into())],
        )
        .wait_with_output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        stdout(&out),
        deny_json("Refused: that file is off limits to bots.")
    );
    assert_eq!(
        ask_hook::REFUSED_OFF_LIMITS,
        "Refused: that file is off limits to bots."
    );
    assert!(h.asks(&run.id).await.is_empty());
    let log = std::fs::read_to_string(&run.log_path).unwrap();
    assert_eq!(
        log.lines().filter(|l| l.contains("off limits")).count(),
        1,
        "{log}"
    );
    assert!(log.contains(key.to_str().unwrap()), "{log}");
}

#[tokio::test]
async fn hook_outside_folders_asks() {
    let h = h().await;
    let b = box_dirs();
    let job = h.boxed_job("boxed", &b.work).await;
    let run = h.run_row(&job).await;
    let target = b.outside.join("notes.txt");
    let input = hook_json(
        "Write",
        &b.work,
        serde_json::json!({ "file_path": target, "content": "hi" }),
    );
    let child = h.hook(
        Some(&run.id),
        &input,
        &[("HOME", b.home.to_string_lossy().into())],
    );
    let row = h.wait_pending(&run.id).await;
    assert_eq!(row.rule_key, "outside_folders");
    assert_eq!(row.tool, "Write");
    assert_eq!(row.input, target.to_str().unwrap());
    h.repo
        .ask_decide(&row.id, AskDecision::Denied, "app")
        .await
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(stdout(&out), deny_json(REFUSED_BY_OWNER));
    let log = std::fs::read_to_string(&run.log_path).unwrap();
    assert!(
        log.contains(&format!(
            "ask first: {}  (rule: Write outside its folders)",
            target.display()
        )),
        "{log}"
    );
    // A write inside the working folder: no ask.
    let inside = hook_json(
        "Write",
        &b.work,
        serde_json::json!({ "file_path": b.work.join("a.txt"), "content": "hi" }),
    );
    let out = h
        .hook(
            Some(&run.id),
            &inside,
            &[("HOME", b.home.to_string_lossy().into())],
        )
        .wait_with_output()
        .unwrap();
    assert_eq!(stdout(&out), "");
    assert_eq!(h.asks(&run.id).await.len(), 1);
}

/// A git hook inside the job's own folder has its own reason, not
/// "outside its folders".
#[tokio::test]
async fn hook_protected_name_inside_asks() {
    let h = h().await;
    let b = box_dirs();
    let job = h.boxed_job("boxed", &b.work).await;
    let run = h.run_row(&job).await;
    let target = b.work.join(".git/hooks/x");
    let input = hook_json(
        "Write",
        &b.work,
        serde_json::json!({ "file_path": target, "content": "hi" }),
    );
    let child = h.hook(
        Some(&run.id),
        &input,
        &[("HOME", b.home.to_string_lossy().into())],
    );
    let row = h.wait_pending(&run.id).await;
    assert_eq!(row.rule_key, "protected_name");
    assert_eq!(row.input, target.to_str().unwrap());
    h.repo
        .ask_decide(&row.id, AskDecision::Denied, "app")
        .await
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(stdout(&out), deny_json(REFUSED_BY_OWNER));
    let log = std::fs::read_to_string(&run.log_path).unwrap();
    assert!(
        log.contains(&format!(
            "KRL ask first: {}  (rule: Change git or tool settings)",
            target.display()
        )),
        "{log}"
    );
    assert!(log.contains("KRL ask first: denied by app"), "{log}");
    assert!(!log.contains("ERR"), "{log}");
}

#[tokio::test]
async fn hook_escape_asks_before_matcher() {
    let h = h().await;
    let b = box_dirs();
    let job = h.boxed_job("boxed", &b.work).await;
    let run = h.run_row(&job).await;
    let input = hook_json(
        "Bash",
        &b.work,
        serde_json::json!({ "command": "git push origin main", "dangerouslyDisableSandbox": true }),
    );
    let child = h.hook(
        Some(&run.id),
        &input,
        &[("HOME", b.home.to_string_lossy().into())],
    );
    let row = h.wait_pending(&run.id).await;
    assert_eq!(row.rule_key, "outside_box");
    assert_eq!(row.input, "git push origin main");
    h.repo
        .ask_decide(&row.id, AskDecision::Allowed, "app")
        .await
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(stdout(&out), "");
    // One card only: the push rule did not ask as well.
    assert_eq!(h.asks(&run.id).await.len(), 1);
    let log = std::fs::read_to_string(&run.log_path).unwrap();
    assert!(
        log.contains("ask first: git push origin main  (rule: Run outside its box)"),
        "{log}"
    );
    // Inside the box, the push still meets the ask-first matcher.
    let boxed_push = hook_json(
        "Bash",
        &b.work,
        serde_json::json!({ "command": "git push origin main" }),
    );
    let child = h.hook(
        Some(&run.id),
        &boxed_push,
        &[("HOME", b.home.to_string_lossy().into())],
    );
    let until = Instant::now() + Duration::from_secs(2);
    let row = loop {
        if let Some(r) = h
            .asks(&run.id)
            .await
            .into_iter()
            .find(|r| r.state == AskState::Pending)
        {
            break r;
        }
        assert!(Instant::now() < until, "no pending request");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(row.rule_key, "push_git");
    h.repo
        .ask_decide(&row.id, AskDecision::Denied, "app")
        .await
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(stdout(&out), deny_json(REFUSED_BY_OWNER));
}

#[tokio::test]
async fn hook_box_checks_skip_unboxed_jobs() {
    let h = h().await;
    let b = box_dirs();
    // A plain ask-first job (not boxed).
    let job = h.job("unboxed", 600).await;
    assert!(job.ask_first && !job.boxed);
    let run = h.run_row(&job).await;
    let home = b.home.to_string_lossy().into_owned();
    for input in [
        hook_json(
            "Write",
            &b.work,
            serde_json::json!({ "file_path": b.outside.join("notes.txt"), "content": "hi" }),
        ),
        hook_json(
            "Read",
            &b.work,
            serde_json::json!({ "file_path": b.home.join(".ssh/id_rsa") }),
        ),
        hook_json(
            "Bash",
            &b.work,
            serde_json::json!({ "command": "ls", "dangerouslyDisableSandbox": true }),
        ),
    ] {
        let out = h
            .hook(Some(&run.id), &input, &[("HOME", home.clone())])
            .wait_with_output()
            .unwrap();
        assert_eq!(stdout(&out), "", "{input}");
    }
    assert!(h.asks(&run.id).await.is_empty());
}

#[tokio::test]
async fn hook_escape_too_long_is_refused() {
    let h = h().await;
    let b = box_dirs();
    let job = h.boxed_job("boxed", &b.work).await;
    let run = h.run_row(&job).await;
    let home = b.home.to_string_lossy().into_owned();
    // One character over the card: refused at once, no row, one log line.
    let long = format!("echo {}", "a".repeat(496));
    assert_eq!(long.chars().count(), 501);
    let input = hook_json(
        "Bash",
        &b.work,
        serde_json::json!({ "command": long, "dangerouslyDisableSandbox": true }),
    );
    let out = h
        .hook(Some(&run.id), &input, &[("HOME", home.clone())])
        .wait_with_output()
        .unwrap();
    assert_eq!(
        stdout(&out),
        deny_json(
            "Refused: that command is too long to show for approval. Split it into shorter steps."
        )
    );
    assert_eq!(
        ask_hook::REFUSED_COMMAND_TOO_LONG,
        "Refused: that command is too long to show for approval. Split it into shorter steps."
    );
    assert!(h.asks(&run.id).await.is_empty());
    let log = std::fs::read_to_string(&run.log_path).unwrap();
    assert_eq!(
        log.lines().filter(|l| l.contains("too long")).count(),
        1,
        "{log}"
    );
    // Exactly at the limit: it asks, and the card shows the whole command.
    let fits = format!("echo {}", "b".repeat(495));
    assert_eq!(fits.chars().count(), 500);
    let input = hook_json(
        "Bash",
        &b.work,
        serde_json::json!({ "command": fits, "dangerouslyDisableSandbox": true }),
    );
    let child = h.hook(Some(&run.id), &input, &[("HOME", home)]);
    let row = h.wait_pending(&run.id).await;
    assert_eq!(row.rule_key, "outside_box");
    assert_eq!(row.input, fits);
    assert!(!row.input.contains('…'));
    h.repo
        .ask_decide(&row.id, AskDecision::Denied, "app")
        .await
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(stdout(&out), deny_json(REFUSED_BY_OWNER));
}

#[tokio::test]
async fn boxed_run_refused_when_cwd_not_allowed() {
    let h = h().await;
    let b = box_dirs();
    let marker = h.root().join("claude-started");
    let path = h.claude_path(&format!("touch '{}'\n", marker.display()));
    let home = b.home.to_string_lossy().into_owned();
    let envs = [("HOME", home.as_str()), ("KRONLOOP_BOX_PROBE", "ok")];
    let sql = |q: &str, id: &str| {
        let conn = rusqlite::Connection::open(h.dirs.db_path()).unwrap();
        conn.execute(q, [id]).unwrap();
    };

    // The working folder was deleted after the job was saved.
    let gone = b.home.parent().unwrap().join("gone");
    std::fs::create_dir_all(&gone).unwrap();
    let job = h.boxed_job("gone", &gone).await;
    std::fs::remove_dir(&gone).unwrap();
    let out = h.run_job(&job, &[], &path, &envs);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(!marker.exists(), "the CLI must never start");
    let run = h.last_run(&job).await;
    assert_eq!(
        run.disposition,
        kronloop_core::run::Disposition::ProbeFailed
    );
    let why = format!("{}: that folder doesn't exist", gone.display());
    assert_eq!(
        run.disposition_detail.as_deref(),
        Some(format!("box_unavailable: working folder not allowed: {why}").as_str())
    );
    let log = std::fs::read_to_string(&run.log_path).unwrap();
    assert!(
        log.contains(&format!(
            "Box unavailable: the working folder is not allowed ({why})."
        )),
        "{log}"
    );
    assert!(!log.contains("bubblewrap"), "{log}");

    // A job saved before the rule, working in the home folder.
    let job = h.boxed_job("home", &b.work).await;
    sql(
        &format!("UPDATE jobs SET cwd='{}' WHERE id=?1", b.home.display()),
        &job.id,
    );
    let out = h.run_job(&job, &[], &path, &envs);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(!marker.exists());
    let run = h.last_run(&job).await;
    assert_eq!(
        run.disposition,
        kronloop_core::run::Disposition::ProbeFailed
    );
    assert!(
        run.disposition_detail
            .as_deref()
            .unwrap()
            .ends_with("your home folder can't be a bot's folder"),
        "{:?}",
        run.disposition_detail
    );

    // A plain boxed job with no working folder.
    let job = h.boxed_job("plain", &b.work).await;
    sql(
        "UPDATE jobs SET cwd=NULL, kronbot_id=NULL WHERE id=?1",
        &job.id,
    );
    let out = h.run_job(&job, &[], &path, &envs);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(!marker.exists());
    let run = h.last_run(&job).await;
    assert_eq!(
        run.disposition_detail.as_deref(),
        Some("box_unavailable: the job has no working folder")
    );
    let log = std::fs::read_to_string(&run.log_path).unwrap();
    assert!(
        log.contains("Box unavailable: the job has no working folder."),
        "{log}"
    );
    assert!(!log.contains("bubblewrap"), "{log}");
}

#[tokio::test]
async fn boxed_run_refused_when_box_folder_not_allowed() {
    let h = h().await;
    let b = box_dirs();
    let job = h.boxed_job("folders", &b.work).await;
    let site = b.home.parent().unwrap().join("site");
    std::fs::create_dir_all(&site).unwrap();
    let job = h
        .repo
        .update_job(
            &h.dirs,
            &job.id,
            kronloop_core::job::JobPatch {
                box_folders: Some(vec![site.to_string_lossy().into_owned()]),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    // After the save, the folder is swapped for a symlink to home.
    std::fs::remove_dir(&site).unwrap();
    std::os::unix::fs::symlink(&b.home, &site).unwrap();
    let marker = h.root().join("claude-started");
    let path = h.claude_path(&format!("touch '{}'\n", marker.display()));
    let home = b.home.to_string_lossy().into_owned();
    let out = h.run_job(
        &job,
        &[],
        &path,
        &[("HOME", home.as_str()), ("KRONLOOP_BOX_PROBE", "ok")],
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(!marker.exists(), "the CLI must never start");
    let run = h.last_run(&job).await;
    assert_eq!(
        run.disposition,
        kronloop_core::run::Disposition::ProbeFailed
    );
    let why = format!(
        "{}: your home folder can't be a bot's folder",
        site.display()
    );
    assert_eq!(
        run.disposition_detail.as_deref(),
        Some(format!("box_unavailable: folder not allowed: {why}").as_str())
    );
    let log = std::fs::read_to_string(&run.log_path).unwrap();
    assert!(
        log.contains(&format!(
            "Box unavailable: a folder it may change is not allowed ({why})."
        )),
        "{log}"
    );
    assert!(!log.contains("bubblewrap"), "{log}");
}
