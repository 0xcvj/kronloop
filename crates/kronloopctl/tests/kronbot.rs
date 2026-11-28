use assert_cmd::Command;
use serde_json::Value;
use std::process::Output;
use tempfile::TempDir;

mod support;

/// `kronloopctl` on the temp data dir with the fake scheduler.
fn cmd(td: &TempDir) -> Command {
    let mut c = Command::cargo_bin("kronloopctl").unwrap();
    c.env("KRONLOOP_DATA_DIR", td.path())
        .env_remove("KRONLOOP_RUN_ID");
    support::fake_env(&mut c, td);
    c
}

/// Runs without `--json`; the caller checks the outcome.
fn run(td: &TempDir, args: &[&str]) -> Output {
    cmd(td).args(args).output().unwrap()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn ctl(td: &TempDir, args: &[&str]) -> Value {
    let out = cmd(td)
        .arg("--json")
        .args(args)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    if out.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&out).unwrap()
    }
}

#[test]
fn create_list_show_delete() {
    let td = tempfile::tempdir().unwrap();
    let instructions = td.path().join("instructions.md");
    std::fs::write(&instructions, "Write clearly.").unwrap();
    let bot = ctl(
        &td,
        &[
            "kronbot",
            "create",
            "--name",
            "Threads Writer",
            "--role",
            "Writer",
            "--instructions-file",
            instructions.to_str().unwrap(),
            "--model",
            "haiku",
        ],
    );
    assert_eq!(bot["slug"], "threads-writer");
    assert_eq!(bot["instructions"], "Write clearly.");
    assert_eq!(ctl(&td, &["kronbot", "list"])[0]["id"], bot["id"]);
    assert_eq!(ctl(&td, &["kronbot", "show", "threads-writer"]), bot);
    ctl(&td, &["kronbot", "delete", "threads-writer"]);
    assert_eq!(ctl(&td, &["kronbot", "list"]), serde_json::json!([]));
    Command::cargo_bin("kronloopctl")
        .unwrap()
        .env("KRONLOOP_DATA_DIR", td.path())
        .args(["kronbot", "show", "threads-writer"])
        .assert()
        .code(2);
}

#[test]
fn job_update_kronbot_none_clears() {
    let td = tempfile::tempdir().unwrap();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "Do work").unwrap();
    let bot = ctl(&td, &["kronbot", "create", "--name", "Writer"]);
    ctl(
        &td,
        &[
            "job",
            "add",
            "--name",
            "daily",
            "--cron",
            "0 9 * * *",
            "--prompt-file",
            prompt.to_str().unwrap(),
            "--enabled",
            "false",
        ],
    );
    assert_eq!(
        ctl(&td, &["job", "update", "daily", "--kronbot", "writer"])["kronbot_id"],
        bot["id"]
    );
    ctl(&td, &["job", "update", "daily", "--name", "daily"]);
    assert_eq!(ctl(&td, &["job", "get", "daily"])["kronbot_id"], bot["id"]);
    assert!(ctl(&td, &["job", "update", "daily", "--kronbot", "none"])["kronbot_id"].is_null());
    Command::cargo_bin("kronloopctl")
        .unwrap()
        .env("KRONLOOP_DATA_DIR", td.path())
        .args(["job", "update", "daily", "--kronbot", "missing"])
        .assert()
        .code(2);
}

#[test]
fn memory_revisions_and_revert() {
    let td = tempfile::tempdir().unwrap();
    let bot = ctl(&td, &["kronbot", "create", "--name", "Writer"]);
    let root = td.path();
    let dirs = kronloop_core::paths::Dirs {
        data: root.into(),
        prompts: root.join("prompts"),
        logs: root.join("logs"),
        runs: root.join("runs"),
        backups: root.join("backups"),
        kronbots: root.join("kronbots"),
    };
    let rt = tokio::runtime::Runtime::new().unwrap();
    let revision = rt.block_on(async {
        let repo = kronloop_core::db::Repo::open_file(&dirs.db_path())
            .await
            .unwrap();
        repo.write_memory_manual(&dirs, bot["id"].as_str().unwrap(), "short posts\n")
            .await
            .unwrap()
            .unwrap()
    });
    Command::cargo_bin("kronloopctl")
        .unwrap()
        .env("KRONLOOP_DATA_DIR", td.path())
        .args(["kronbot", "memory", "writer"])
        .assert()
        .success()
        .stdout("short posts\n");
    let revs = ctl(&td, &["kronbot", "memory", "writer", "--revisions"]);
    assert_eq!(revs[0]["id"], revision.id);
    assert_eq!(revs[0]["source"], "manual");
    ctl(&td, &["kronbot", "create", "--name", "Other"]);
    Command::cargo_bin("kronloopctl")
        .unwrap()
        .env("KRONLOOP_DATA_DIR", td.path())
        .args(["kronbot", "memory", "other", "--revert", &revision.id])
        .assert()
        .failure();
    ctl(
        &td,
        &["kronbot", "memory", "writer", "--revert", &revision.id],
    );
    Command::cargo_bin("kronloopctl")
        .unwrap()
        .env("KRONLOOP_DATA_DIR", td.path())
        .args(["kronbot", "memory", "writer"])
        .assert()
        .success()
        .stdout("");
    assert_eq!(
        ctl(&td, &["kronbot", "memory", "writer", "--revisions"])[0]["source"],
        "revert"
    );
}

#[test]
fn create_with_settings_then_update_and_clear() {
    let td = tempfile::tempdir().unwrap();
    let style = td.path().join("style.md");
    std::fs::write(&style, "Short sentences.").unwrap();
    let bot = ctl(
        &td,
        &[
            "kronbot",
            "create",
            "--name",
            "Inbox Triage",
            "--working-style-file",
            style.to_str().unwrap(),
            "--tools",
            "Read, Bash",
            "--secrets",
            "GITHUB_TOKEN,NTFY_TOPIC",
            "--cwd",
            "/tmp",
            "--memory",
            "off",
            "--memory-limit",
            "2000",
        ],
    );
    assert_eq!(bot["working_style"], "Short sentences.");
    assert_eq!(bot["default_tools"], serde_json::json!(["Read", "Bash"]));
    assert_eq!(
        bot["default_secret_keys"],
        serde_json::json!(["GITHUB_TOKEN", "NTFY_TOPIC"])
    );
    assert_eq!(bot["default_cwd"], "/tmp");
    assert_eq!(bot["memory_enabled"], false);
    assert_eq!(bot["memory_char_limit"], 2000);

    let up = ctl(
        &td,
        &[
            "kronbot",
            "update",
            "inbox-triage",
            "--role",
            "Sorter",
            "--model",
            "haiku",
            "--tools",
            "none",
            "--secrets",
            "none",
            "--cwd",
            "none",
            "--memory",
            "on",
        ],
    );
    assert_eq!(up["role"], "Sorter");
    assert_eq!(up["default_model"], "haiku");
    assert_eq!(up["default_tools"], Value::Null);
    assert_eq!(up["default_secret_keys"], serde_json::json!([]));
    assert_eq!(up["default_cwd"], Value::Null);
    assert_eq!(up["memory_enabled"], true);
    // Untouched fields are preserved.
    assert_eq!(up["working_style"], "Short sentences.");
    assert_eq!(up["memory_char_limit"], 2000);
    // Clearing the model.
    assert_eq!(
        ctl(
            &td,
            &["kronbot", "update", "inbox-triage", "--model", "none"]
        )["default_model"],
        Value::Null
    );
}

#[test]
fn memory_set_file_records_manual_revision_and_history_prints() {
    let td = tempfile::tempdir().unwrap();
    ctl(&td, &["kronbot", "create", "--name", "Writer"]);
    let mem = td.path().join("mem.md");
    std::fs::write(&mem, "- prefers short posts\n").unwrap();
    let rev = ctl(
        &td,
        &[
            "kronbot",
            "memory",
            "writer",
            "--set-file",
            mem.to_str().unwrap(),
        ],
    );
    assert_eq!(rev["source"], "manual");
    let revs = ctl(&td, &["kronbot", "memory", "writer", "--revisions"]);
    assert_eq!(revs.as_array().unwrap().len(), 1);
    let out = Command::cargo_bin("kronloopctl")
        .unwrap()
        .env("KRONLOOP_DATA_DIR", td.path())
        .args(["kronbot", "memory", "writer"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert_eq!(String::from_utf8(out).unwrap(), "- prefers short posts\n");
    Command::cargo_bin("kronloopctl")
        .unwrap()
        .env("KRONLOOP_DATA_DIR", td.path())
        .args(["kronbot", "memory", "writer", "--history"])
        .assert()
        .success();
    // Actions are mutually exclusive.
    Command::cargo_bin("kronloopctl")
        .unwrap()
        .env("KRONLOOP_DATA_DIR", td.path())
        .args(["kronbot", "memory", "writer", "--history", "--revisions"])
        .assert()
        .failure();
}

#[cfg(feature = "codex")]
#[test]
fn job_add_with_codex_local() {
    let td = tempfile::tempdir().unwrap();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "Work").unwrap();
    ctl(
        &td,
        &[
            "job",
            "add",
            "--name",
            "local",
            "--cron",
            "0 9 * * *",
            "--prompt-file",
            prompt.to_str().unwrap(),
            "--enabled",
            "false",
            "--runtime",
            "codex",
            "--local-provider",
            "ollama",
            "--model",
            "qwen3:4b",
        ],
    );
    let job = ctl(&td, &["job", "get", "local"]);
    assert_eq!(job["runtime"]["kind"], "codex");
    assert_eq!(job["runtime"]["local_provider"], "ollama");
    assert_eq!(
        ctl(&td, &["job", "update", "local", "--codex-profile", "work"])["runtime"]
            ["codex_profile"],
        "work"
    );
}

#[cfg(feature = "codex")]
#[test]
fn kronbot_update_runtime_none_clears() {
    let td = tempfile::tempdir().unwrap();
    ctl(
        &td,
        &[
            "kronbot",
            "create",
            "--name",
            "Writer",
            "--runtime",
            "codex",
            "--codex-profile",
            "work",
        ],
    );
    let bot = ctl(
        &td,
        &["kronbot", "update", "writer", "--codex-profile", "none"],
    );
    assert_eq!(bot["default_runtime"]["kind"], "codex");
    assert!(bot["default_runtime"]["codex_profile"].is_null());
    assert!(
        ctl(&td, &["kronbot", "update", "writer", "--runtime", "claude"])["default_runtime"]
            .is_null()
    );
}

#[cfg(feature = "codex")]
#[test]
fn codex_profile_requires_codex_runtime() {
    let td = tempfile::tempdir().unwrap();
    let output = Command::cargo_bin("kronloopctl")
        .unwrap()
        .env("KRONLOOP_DATA_DIR", td.path())
        .args([
            "kronbot",
            "create",
            "--name",
            "Bad",
            "--codex-profile",
            "work",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("--codex-profile requires --runtime codex"));
    assert_eq!(ctl(&td, &["kronbot", "list"]), serde_json::json!([]));
}

#[cfg(feature = "codex")]
#[test]
fn runtime_options_preserve_clear_and_switch() {
    let td = tempfile::tempdir().unwrap();
    ctl(
        &td,
        &[
            "kronbot",
            "create",
            "--name",
            "Writer",
            "--runtime",
            "codex",
            "--codex-profile",
            "work",
            "--local-provider",
            "ollama",
        ],
    );
    let bot = ctl(
        &td,
        &["kronbot", "update", "writer", "--local-provider", "none"],
    );
    assert_eq!(bot["default_runtime"]["codex_profile"], "work");
    assert!(bot["default_runtime"]["local_provider"].is_null());
    // Gemini is refused and the row stays as it was.
    let out = run(&td, &["kronbot", "update", "writer", "--runtime", "gemini"]);
    assert_eq!(out.status.code(), Some(64), "{}", stderr(&out));
    assert!(stderr(&out).contains("Gemini is no longer supported"));
    assert_eq!(ctl(&td, &["kronbot", "show", "writer"]), bot);
}

#[cfg(feature = "codex")]
#[test]
fn job_runtime_claude_overrides_codex_kronbot() {
    let td = tempfile::tempdir().unwrap();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "Work").unwrap();
    ctl(
        &td,
        &[
            "kronbot",
            "create",
            "--name",
            "Writer",
            "--runtime",
            "codex",
        ],
    );
    ctl(
        &td,
        &[
            "job",
            "add",
            "--name",
            "daily",
            "--cron",
            "0 9 * * *",
            "--prompt-file",
            prompt.to_str().unwrap(),
            "--enabled",
            "false",
        ],
    );
    ctl(&td, &["job", "update", "daily", "--kronbot", "writer"]);
    assert_eq!(
        ctl(&td, &["job", "update", "daily", "--codex-profile", "work"])["runtime"]["kind"],
        "codex"
    );
    let job = ctl(&td, &["job", "update", "daily", "--runtime", "claude"]);
    assert_eq!(job["runtime"]["kind"], "claude");
}

#[test]
fn identity_update_refused_inside_run() {
    let td = tempfile::tempdir().unwrap();
    let instructions = td.path().join("instructions.md");
    std::fs::write(&instructions, "Write clearly.").unwrap();
    ctl(
        &td,
        &[
            "kronbot",
            "create",
            "--name",
            "Writer Bot",
            "--role",
            "Writer",
            "--instructions-file",
            instructions.to_str().unwrap(),
        ],
    );

    // Inside a run (KRONLOOP_RUN_ID set) an identity edit must be refused.
    Command::cargo_bin("kronloopctl")
        .unwrap()
        .env("KRONLOOP_DATA_DIR", td.path())
        .env("KRONLOOP_RUN_ID", "run-abc")
        .args(["kronbot", "update", "writer-bot", "--name", "Hijacked"])
        .assert()
        .failure();

    // The row is unchanged.
    let bot = ctl(&td, &["kronbot", "show", "writer-bot"]);
    assert_eq!(bot["name"], "Writer Bot");

    // Outside a run the same edit succeeds.
    Command::cargo_bin("kronloopctl")
        .unwrap()
        .env("KRONLOOP_DATA_DIR", td.path())
        .args(["kronbot", "update", "writer-bot", "--name", "Renamed Bot"])
        .assert()
        .success();
    let bot = ctl(&td, &["kronbot", "show", "writer-bot"]);
    assert_eq!(bot["name"], "Renamed Bot");
}

#[test]
fn kronbot_show_identity_revisions_lists_changes() {
    let td = tempfile::tempdir().unwrap();
    let instructions = td.path().join("instructions.md");
    std::fs::write(&instructions, "Write clearly.").unwrap();
    ctl(
        &td,
        &[
            "kronbot",
            "create",
            "--name",
            "Rev Bot",
            "--role",
            "Writer",
            "--instructions-file",
            instructions.to_str().unwrap(),
        ],
    );
    ctl(&td, &["kronbot", "update", "rev-bot", "--role", "Editor"]);

    let revs = ctl(&td, &["kronbot", "show", "rev-bot", "--identity-revisions"]);
    let arr = revs
        .as_array()
        .expect("identity revisions are a JSON array");
    assert!(!arr.is_empty(), "role change recorded an identity revision");
    assert!(arr.iter().all(|r| r["kronbot_id"].is_string()));
}

fn add_job(td: &TempDir, name: &str, extra: &[&str]) -> Value {
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "Work").unwrap();
    let mut args = vec![
        "job",
        "add",
        "--name",
        name,
        "--cron",
        "0 9 * * *",
        "--prompt-file",
        prompt.to_str().unwrap(),
        "--enabled",
        "false",
    ];
    args.extend_from_slice(extra);
    ctl(td, &args)
}

fn local_bot(td: &TempDir) -> Value {
    ctl(
        td,
        &[
            "kronbot",
            "create",
            "--name",
            "Writer",
            "--local-provider",
            "ollama",
            "--model",
            "qwen3:4b",
        ],
    )
}

#[test]
fn job_add_with_ollama() {
    let td = tempfile::tempdir().unwrap();
    add_job(
        &td,
        "local",
        &["--local-provider", "ollama", "--model", "qwen3:4b"],
    );
    let job = ctl(&td, &["job", "get", "local"]);
    assert_eq!(
        job["runtime"],
        serde_json::json!({"kind": "claude", "codex_profile": null, "local_provider": "ollama"})
    );
    assert_eq!(job["model"], "qwen3:4b");
}

#[test]
fn kronbot_runtime_claude_clears_ollama() {
    let td = tempfile::tempdir().unwrap();
    let bot = local_bot(&td);
    assert_eq!(bot["default_runtime"]["kind"], "claude");
    assert_eq!(bot["default_runtime"]["local_provider"], "ollama");
    let bot = ctl(&td, &["kronbot", "update", "writer", "--runtime", "claude"]);
    assert!(bot["default_runtime"].is_null());
}

#[test]
fn ollama_options_clear_and_refuse_switch() {
    let td = tempfile::tempdir().unwrap();
    local_bot(&td);
    // `none` is the subscription, written out.
    let bot = ctl(
        &td,
        &["kronbot", "update", "writer", "--local-provider", "none"],
    );
    assert_eq!(bot["default_runtime"]["kind"], "claude");
    assert!(bot["default_runtime"]["local_provider"].is_null());
    // Gemini and (in this build) Codex are refused; the row stays as it was.
    let out = run(&td, &["kronbot", "update", "writer", "--runtime", "gemini"]);
    assert_eq!(out.status.code(), Some(64), "{}", stderr(&out));
    assert!(stderr(&out).contains("Gemini is no longer supported"));
    #[cfg(not(feature = "codex"))]
    {
        let out = run(&td, &["kronbot", "update", "writer", "--runtime", "codex"]);
        assert_eq!(out.status.code(), Some(64), "{}", stderr(&out));
        assert!(stderr(&out).contains("Codex is not available in this build"));
    }
    assert_eq!(ctl(&td, &["kronbot", "show", "writer"]), bot);
}

#[test]
fn job_runtime_claude_overrides_ollama_kronbot() {
    let td = tempfile::tempdir().unwrap();
    local_bot(&td);
    add_job(&td, "daily", &[]);
    let job = ctl(&td, &["job", "update", "daily", "--kronbot", "writer"]);
    assert!(job["runtime"].is_null());
    // The bot runs local, so the subscription is written out on the job.
    let job = ctl(&td, &["job", "update", "daily", "--runtime", "claude"]);
    assert_eq!(job["runtime"]["kind"], "claude");
    assert!(job["runtime"]["local_provider"].is_null());
    // `inherit` goes back to the bot's runtime.
    let job = ctl(&td, &["job", "update", "daily", "--runtime", "inherit"]);
    assert!(job["runtime"].is_null());
}

#[test]
fn kronbot_update_local_needs_default_model() {
    let td = tempfile::tempdir().unwrap();
    ctl(&td, &["kronbot", "create", "--name", "Writer"]);
    let out = run(
        &td,
        &["kronbot", "update", "writer", "--local-provider", "ollama"],
    );
    assert_eq!(out.status.code(), Some(64), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("A local model needs a model name"),
        "{}",
        stderr(&out)
    );
    assert!(ctl(&td, &["kronbot", "show", "writer"])["default_runtime"].is_null());
    let bot = ctl(
        &td,
        &[
            "kronbot",
            "update",
            "writer",
            "--local-provider",
            "ollama",
            "--model",
            "qwen3:4b",
        ],
    );
    assert_eq!(bot["default_runtime"]["local_provider"], "ollama");
}

#[test]
fn job_get_text_shows_ollama_model() {
    let td = tempfile::tempdir().unwrap();
    add_job(
        &td,
        "local",
        &["--local-provider", "ollama", "--model", "qwen3:4b"],
    );
    add_job(&td, "plain", &[]);
    let text = |args: &[&str]| {
        let out = run(&td, args);
        assert!(out.status.success(), "{}", stderr(&out));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let local = text(&["job", "get", "local"]);
    assert!(
        local.contains("Runtime:     Claude Code · Ollama · qwen3:4b"),
        "{local}"
    );
    let plain = text(&["job", "get", "plain"]);
    assert!(
        plain.contains("Runtime:     Claude Code (subscription)"),
        "{plain}"
    );

    // A job under a local bot shows the bot's model.
    local_bot(&td);
    ctl(&td, &["job", "update", "plain", "--kronbot", "writer"]);
    let plain = text(&["job", "get", "plain"]);
    assert!(
        plain.contains("Runtime:     Claude Code · Ollama · qwen3:4b"),
        "{plain}"
    );
    let show = text(&["kronbot", "show", "writer"]);
    assert!(
        show.contains("Runtime: Claude Code · Ollama · qwen3:4b"),
        "{show}"
    );

    // A retired row still loads and says why it won't run.
    let db = rusqlite::Connection::open(td.path().join("kronloop.db")).unwrap();
    db.execute(
        "UPDATE kronbots SET default_runtime = '{\"kind\":\"gemini\"}'",
        [],
    )
    .unwrap();
    drop(db);
    let show = text(&["kronbot", "show", "writer"]);
    assert!(
        show.contains("Runtime: Gemini is no longer supported"),
        "{show}"
    );
    let plain = text(&["job", "get", "plain"]);
    assert!(
        plain.contains("Runtime:     Gemini is no longer supported"),
        "{plain}"
    );
}
