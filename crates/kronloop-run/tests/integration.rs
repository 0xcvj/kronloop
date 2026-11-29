use sha2::Digest as _;
use std::process::Command;

fn bin() -> std::path::PathBuf {
    let mut p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.pop();
    p.pop();
    p.push("target");
    p.push(if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    });
    p.push("kronloop-run");
    p
}

fn fixture_fake_claude_dir() -> std::path::PathBuf {
    let mut p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.pop();
    p.pop();
    p.push("tests");
    p.push("fixtures");
    p.push("fake-claude");
    p
}

fn fixture_fake_hook_path() -> std::path::PathBuf {
    let mut p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.pop();
    p.pop();
    p.push("tests");
    p.push("fixtures");
    p.push("fake-hook");
    p.push("fake-hook.sh");
    p
}

/// Build a directory with a `claude` symlink pointing at the fake-claude fixture
/// and return a PATH string that includes it plus system bin dirs (so bash, etc.
/// are findable when shebang scripts run).
#[cfg(unix)]
fn make_test_path(tmp: &std::path::Path) -> String {
    let fake_dir = fixture_fake_claude_dir();
    let bin_dir = tmp.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let link = bin_dir.join("claude");
    if !link.exists() {
        std::os::unix::fs::symlink(fake_dir.join("fake-claude.sh"), &link).unwrap();
    }
    format!("{}:/usr/bin:/bin", bin_dir.display())
}

fn bootstrap(
    dir: &std::path::Path,
    name: &str,
    cron: &str,
    prompt: &str,
    timeout: i64,
    post_run_hook: Option<&str>,
    env_json: Option<&str>,
) {
    let migrations_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("kronloop-core/migrations");
    let migration_specs: &[(i64, &str, &str)] = &[
        (1, "init", "0001_init.sql"),
        (2, "skip_permissions", "0002_skip_permissions.sql"),
        (3, "post_run_hook", "0003_post_run_hook.sql"),
    ];

    let conn = rusqlite::Connection::open(dir.join("kronloop.db")).unwrap();

    // Apply all migrations so the test INSERT can reference all columns.
    for (_v, _desc, file) in migration_specs {
        let path = migrations_dir.join(file);
        let body = std::fs::read_to_string(&path).unwrap();
        conn.execute_batch(&body).unwrap();
    }

    // Populate _sqlx_migrations so sqlx doesn't try to re-apply the migrations.
    // sqlx checksum = SHA-384 of the raw migration file bytes.
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS _sqlx_migrations (\
            version         INTEGER NOT NULL PRIMARY KEY,\
            description     TEXT NOT NULL,\
            installed_on    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%S','now')),\
            success         BOOLEAN NOT NULL,\
            checksum        BLOB NOT NULL,\
            execution_time  INTEGER NOT NULL\
        )",
    )
    .unwrap();
    for (v, desc, file) in migration_specs {
        let bytes = std::fs::read(migrations_dir.join(file)).unwrap();
        let checksum = sha2::Sha384::digest(&bytes).to_vec();
        conn.execute(
            "INSERT OR IGNORE INTO _sqlx_migrations(version, description, success, checksum, execution_time) \
             VALUES(?1,?2,1,?3,0)",
            rusqlite::params![*v, *desc, checksum],
        ).unwrap();
    }

    std::fs::create_dir_all(dir.join("prompts")).unwrap();
    std::fs::write(dir.join(format!("prompts/{name}-id.md")), prompt).unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO jobs(id,name,cron,prompt_path,enabled,timeout_sec,env,post_run_hook,created_at,updated_at) \
         VALUES(?1,?2,?3,?4,1,?5,?6,?7,?8,?8)",
        rusqlite::params![
            format!("{name}-id"),
            name,
            cron,
            dir.join(format!("prompts/{name}-id.md"))
                .to_string_lossy()
                .to_string(),
            timeout,
            env_json,
            post_run_hook,
            now,
        ],
    )
    .unwrap();
}

#[test]
fn job_not_found_exits_2() {
    let tmp = tempfile::tempdir().unwrap();
    let out = Command::new(bin())
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", fixture_fake_claude_dir())
        .arg("does-not-exist")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn missing_claude_exits_127_and_logs_path() {
    let tmp = tempfile::tempdir().unwrap();
    bootstrap(tmp.path(), "job1", "* * * * *", "hi", 60, None, None);
    let out = Command::new(bin())
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", "")
        .arg("job1")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(127));
    let logs: Vec<_> = std::fs::read_dir(tmp.path().join("logs"))
        .unwrap()
        .collect();
    assert!(!logs.is_empty());
    let contents = std::fs::read_to_string(logs[0].as_ref().unwrap().path()).unwrap();
    assert!(contents.contains("PATH="));
}

#[test]
fn happy_path_exits_0_and_writes_log() {
    let tmp = tempfile::tempdir().unwrap();
    bootstrap(tmp.path(), "job2", "* * * * *", "hi", 60, None, None);
    let fake_dir = fixture_fake_claude_dir();
    let bin_dir = tmp.path().join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(fake_dir.join("fake-claude.sh"), bin_dir.join("claude")).unwrap();
    #[cfg(windows)]
    std::fs::copy(fake_dir.join("fake-claude.cmd"), bin_dir.join("claude.cmd")).unwrap();

    // Include system dirs so bash is findable when the shebang script runs.
    let test_path = format!("{}:/usr/bin:/bin", bin_dir.display());
    let out = Command::new(bin())
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &test_path)
        .env("FAKE_CLAUDE_STDOUT", "hello from fake")
        .arg("job2")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let logs: Vec<_> = std::fs::read_dir(tmp.path().join("logs"))
        .unwrap()
        .collect();
    let contents = std::fs::read_to_string(logs[0].as_ref().unwrap().path()).unwrap();
    assert!(contents.contains("hello from fake"));
}

#[test]
fn concurrent_second_run_exits_5() {
    let tmp = tempfile::tempdir().unwrap();
    bootstrap(tmp.path(), "job3", "* * * * *", "hi", 60, None, None);
    let fake_dir = fixture_fake_claude_dir();
    let bin_dir = tmp.path().join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(fake_dir.join("fake-claude.sh"), bin_dir.join("claude")).unwrap();
    #[cfg(windows)]
    std::fs::copy(fake_dir.join("fake-claude.cmd"), bin_dir.join("claude.cmd")).unwrap();

    // Include system dirs so bash is findable when the shebang script runs.
    let test_path = format!("{}:/usr/bin:/bin", bin_dir.display());
    let first = Command::new(bin())
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &test_path)
        .env("FAKE_CLAUDE_SLEEP", "2")
        .arg("job3")
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let second = Command::new(bin())
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &test_path)
        .arg("job3")
        .output()
        .unwrap();
    assert_eq!(second.status.code(), Some(5));
    let _ = first.wait_with_output();
}

#[test]
fn post_run_hook_fires_with_correct_argv_and_inherits_env() {
    let tmp = tempfile::tempdir().unwrap();
    let sink = tmp.path().join("hook-sink.txt");
    let hook = fixture_fake_hook_path();

    let env_json = serde_json::json!({
        "NTFY_TOPIC": "test-topic-abc",
        "FAKE_HOOK_SINK": sink.to_string_lossy(),
    })
    .to_string();

    bootstrap(
        tmp.path(),
        "hooked",
        "* * * * *",
        "noop",
        60,
        Some(hook.to_string_lossy().as_ref()),
        Some(&env_json),
    );

    let test_path = make_test_path(tmp.path());
    let out = Command::new(bin())
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &test_path)
        .env("FAKE_CLAUDE_EXIT", "0")
        .arg("hooked")
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let body = std::fs::read_to_string(&sink).expect("hook sink not written");
    assert!(body.contains("name=hooked"), "argv name: {body}");
    assert!(body.contains("rc=0"), "argv rc: {body}");
    assert!(
        body.contains("NTFY_TOPIC=test-topic-abc"),
        "env inherit: {body}"
    );
}

#[test]
fn post_run_hook_missing_binary_does_not_fail_run() {
    let tmp = tempfile::tempdir().unwrap();
    bootstrap(
        tmp.path(),
        "missing-hook",
        "* * * * *",
        "noop",
        60,
        Some("/nonexistent/path/to/hook"),
        None,
    );

    let test_path = make_test_path(tmp.path());
    let out = Command::new(bin())
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &test_path)
        .env("FAKE_CLAUDE_EXIT", "0")
        .arg("missing-hook")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn post_run_hook_timeout_does_not_fail_run() {
    let tmp = tempfile::tempdir().unwrap();
    let hook = fixture_fake_hook_path();
    let env_json = serde_json::json!({ "FAKE_HOOK_SLEEP": "60" }).to_string();
    bootstrap(
        tmp.path(),
        "slow-hook",
        "* * * * *",
        "noop",
        60,
        Some(hook.to_string_lossy().as_ref()),
        Some(&env_json),
    );

    let test_path = make_test_path(tmp.path());
    let start = std::time::Instant::now();
    let out = Command::new(bin())
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &test_path)
        .env("FAKE_CLAUDE_EXIT", "0")
        .arg("slow-hook")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let elapsed = start.elapsed();
    assert!(
        elapsed < std::time::Duration::from_secs(50),
        "hook should be killed by HOOK_TIMEOUT+grace, not run to completion. Elapsed: {elapsed:?}"
    );
}

#[cfg(unix)]
fn run_kronbot_job(deleted: bool) {
    let tmp = tempfile::tempdir().unwrap();
    bootstrap(tmp.path(), "bot-job", "* * * * *", "task", 60, None, None);
    // Let the runner migrate the bootstrap DB before attaching a Kronbot.
    let path = make_test_path(tmp.path());
    assert!(Command::new(bin())
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &path)
        .arg("bot-job")
        .status()
        .unwrap()
        .success());
    let conn = rusqlite::Connection::open(tmp.path().join("kronloop.db")).unwrap();
    conn.execute("INSERT INTO kronbots(id,name,slug,avatar_color,created_at,updated_at,deleted_at) VALUES('bot','Writer','writer','#CC3300',0,0,?1)", [if deleted {Some(1)} else {None}]).unwrap();
    conn.execute("UPDATE jobs SET kronbot_id='bot'", [])
        .unwrap();
    let sink = tmp.path().join("argv");
    let out = Command::new(bin())
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &path)
        .env("FAKE_CLAUDE_ARGV_SINK", &sink)
        .arg("bot-job")
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let bytes = std::fs::read(sink).unwrap();
    let args: Vec<_> = bytes
        .split(|b| *b == 0)
        .filter(|b| !b.is_empty())
        .map(|b| String::from_utf8(b.to_vec()).unwrap())
        .collect();
    if deleted {
        assert!(!args.contains(&"--agent".into()));
        let logs = std::fs::read_dir(tmp.path().join("logs"))
            .unwrap()
            .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
            .collect::<String>();
        assert_eq!(
            logs.matches("kronbot bot not found; running as a plain job")
                .count(),
            1
        );
    } else {
        assert!(args.windows(2).any(|a| a == ["--agent", "writer"]));
        assert!(args.contains(&"--add-dir".into()));
    }
}
#[test]
#[cfg(unix)]
fn kronbot_job_passes_agent_flags() {
    run_kronbot_job(false);
}
#[test]
#[cfg(unix)]
fn deleted_kronbot_runs_as_plain_job() {
    run_kronbot_job(true);
}

#[cfg(unix)]
fn memory_audit_run(content: &str, suspect: bool) {
    let tmp = tempfile::tempdir().unwrap();
    bootstrap(
        tmp.path(),
        "memory-job",
        "* * * * *",
        "remember",
        60,
        None,
        None,
    );
    let path = make_test_path(tmp.path());
    assert!(Command::new(bin())
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &path)
        .arg("memory-job")
        .status()
        .unwrap()
        .success());
    let conn = rusqlite::Connection::open(tmp.path().join("kronloop.db")).unwrap();
    conn.execute("INSERT INTO kronbots(id,name,slug,avatar_color,created_at,updated_at) VALUES('bot','Writer','writer','#CC3300',0,0)", []).unwrap();
    conn.execute("UPDATE jobs SET kronbot_id='bot'", [])
        .unwrap();
    let memory = tmp.path().join("kronbots/bot/memory/MEMORY.md");
    let out = Command::new(bin())
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &path)
        .env("FAKE_CLAUDE_WRITE_FILE", &memory)
        .env("FAKE_CLAUDE_WRITE_CONTENT", content)
        .arg("memory-job")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let (id, run_id, source, diff): (String, String, String, String) = conn
        .query_row(
            "SELECT id,run_id,source,diff FROM kronbot_memory_revisions",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(source, "run");
    assert!(diff.contains(content.lines().next().unwrap()));
    let detail: String = conn
        .query_row(
            "SELECT detail FROM audit_log WHERE action='kronbot_memory_changed'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let detail: serde_json::Value = serde_json::from_str(&detail).unwrap();
    assert_eq!(detail["revision_id"], id);
    assert_eq!(detail["run_id"], run_id);
    assert_eq!(detail["kronbot_id"], "bot");
    assert_eq!(detail["over_budget"], false);
    let count: i64 = conn
        .query_row(
            "SELECT count(*) FROM audit_log WHERE action='kronbot_memory_secret_suspect'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, i64::from(suspect));
    if suspect {
        let detail: String = conn
            .query_row(
                "SELECT detail FROM audit_log WHERE action='kronbot_memory_secret_suspect'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!detail.contains("ghp_"));
        let detail: serde_json::Value = serde_json::from_str(&detail).unwrap();
        assert_eq!(detail["line_numbers"], serde_json::json!([2]));
        assert_eq!(detail["revision_id"], id);
    }
    assert_eq!(std::fs::read_to_string(memory).unwrap(), content);
    let history =
        std::fs::read_to_string(tmp.path().join("kronbots/bot/memory/HISTORY.md")).unwrap();
    assert!(history.contains(" · memory-job · exit 0 · "));
}
#[test]
#[cfg(unix)]
fn run_with_memory_change_audits_event() {
    memory_audit_run("prefers short posts\n", false);
}
#[test]
#[cfg(unix)]
fn token_shaped_memory_line_audits_warning() {
    memory_audit_run(
        "preferences\nghp_abcdefghijklmnopqrstuvwxyz0123456789\n",
        true,
    );
}

#[cfg(all(unix, feature = "codex"))]
fn runtime_run(kind: &str, missing: bool, tools: bool, memory: bool) {
    let tmp = tempfile::tempdir().unwrap();
    bootstrap(
        tmp.path(),
        "runtime-job",
        "* * * * *",
        "task",
        60,
        None,
        None,
    );
    let path = make_test_path(tmp.path());
    // Apply the remaining migrations before setting runtime columns.
    assert!(Command::new(bin())
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &path)
        .arg("runtime-job")
        .status()
        .unwrap()
        .success());
    std::fs::remove_file(tmp.path().join("bin/claude")).unwrap();
    let conn = rusqlite::Connection::open(tmp.path().join("kronloop.db")).unwrap();
    conn.execute(
        "UPDATE jobs SET runtime=?1, allowed_tools=?2",
        rusqlite::params![
            serde_json::json!({"kind":kind}).to_string(),
            if tools { Some("[\"Read\"]") } else { None }
        ],
    )
    .unwrap();
    if memory {
        conn.execute("INSERT INTO kronbots(id,name,slug,avatar_color,created_at,updated_at) VALUES('bot','Writer','writer','#CC3300',0,0)", []).unwrap();
        conn.execute("UPDATE jobs SET kronbot_id='bot'", [])
            .unwrap();
    }
    if !missing {
        std::os::unix::fs::symlink(
            fixture_fake_claude_dir().join("fake-claude.sh"),
            tmp.path().join("bin").join(kind),
        )
        .unwrap();
    }
    let sink = tmp.path().join("argv");
    let mut command = Command::new(bin());
    command
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &path)
        .env("FAKE_CLAUDE_ARGV_SINK", &sink)
        .arg("runtime-job");
    if memory {
        command
            .env(
                "FAKE_CLAUDE_WRITE_FILE",
                tmp.path().join("kronbots/bot/memory/MEMORY.md"),
            )
            .env("FAKE_CLAUDE_WRITE_CONTENT", "prefers short posts\n");
    }
    let out = command.output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(if missing { 127 } else { 0 }),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let logs = std::fs::read_dir(tmp.path().join("logs"))
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .collect::<String>();
    if missing {
        assert!(
            logs.contains(&format!("`{kind}` not found. PATH=")),
            "{logs}"
        );
        assert!(!sink.exists());
        return;
    }
    let bytes = std::fs::read(sink).unwrap();
    let args: Vec<_> = bytes
        .split(|b| *b == 0)
        .filter(|b| !b.is_empty())
        .map(|b| String::from_utf8(b.to_vec()).unwrap())
        .collect();
    if kind == "codex" {
        assert_eq!(&args[..2], ["exec", "--skip-git-repo-check"]);
    } else {
        assert_eq!(args.last().unwrap(), "--prompt=task");
    }
    assert_eq!(
        logs.matches(&format!(
            "runtime {kind}: allowed tools can't be enforced (Claude Code only); running read-only"
        ))
        .count(),
        usize::from(tools)
    );
    if memory {
        let count: i64 = conn
            .query_row(
                "SELECT count(*) FROM kronbot_memory_revisions WHERE source='run'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
        let history =
            std::fs::read_to_string(tmp.path().join("kronbots/bot/memory/HISTORY.md")).unwrap();
        assert!(history.contains(" · runtime-job · exit 0 · "));
    }
}
#[test]
#[cfg(all(unix, feature = "codex"))]
fn codex_job_runs_codex_with_exec_args() {
    runtime_run("codex", false, false, false);
}
#[test]
#[cfg(all(unix, feature = "codex"))]
fn missing_codex_exits_127_with_name() {
    runtime_run("codex", true, false, false);
}
#[test]
#[cfg(all(unix, feature = "codex"))]
fn codex_job_with_tools_logs_ignored_line() {
    runtime_run("codex", false, true, false);
}
#[test]
#[cfg(all(unix, feature = "codex"))]
fn codex_kronbot_memory_revision_recorded() {
    runtime_run("codex", false, false, true);
}

/// A job row (runtime set by SQL, as an old row would be) run once with the
/// fake claude on PATH. Returns (exit code, the last run's disposition and
/// detail, its log, the argv the fake saw if it started).
#[cfg(unix)]
fn run_with_runtime(
    job_runtime: Option<&str>,
    bot_runtime: Option<&str>,
    model: Option<&str>,
    job_env: Option<&str>,
    host: &[(&str, &str)],
) -> (i32, String, Option<String>, String, Option<Vec<String>>) {
    let tmp = tempfile::tempdir().unwrap();
    bootstrap(tmp.path(), "rt-job", "* * * * *", "task", 60, None, None);
    let path = make_test_path(tmp.path());
    migrate_via_first_run(tmp.path(), "rt-job", &path);
    let conn = rusqlite::Connection::open(tmp.path().join("kronloop.db")).unwrap();
    conn.execute(
        "UPDATE jobs SET runtime=?1, model=?2, env=?3, allowed_tools=NULL",
        rusqlite::params![job_runtime, model, job_env],
    )
    .unwrap();
    if let Some(bot_runtime) = bot_runtime {
        conn.execute(
            "INSERT INTO kronbots(id,name,slug,avatar_color,default_runtime,created_at,updated_at) \
             VALUES('bot','Writer','writer','#CC3300',?1,0,0)",
            [bot_runtime],
        )
        .unwrap();
        conn.execute("UPDATE jobs SET kronbot_id='bot'", [])
            .unwrap();
    }
    let sink = tmp.path().join("argv");
    let mut command = Command::new(bin());
    command
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &path)
        .env("FAKE_CLAUDE_ARGV_SINK", &sink);
    for (k, v) in host {
        command.env(k, v);
    }
    let out = command.arg("rt-job").output().unwrap();
    let (disposition, detail, log_path): (String, Option<String>, String) = conn
        .query_row(
            "SELECT disposition, disposition_detail, log_path FROM runs \
             ORDER BY started_at DESC, rowid DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    let log = std::fs::read_to_string(log_path).unwrap_or_default();
    let argv = std::fs::read(&sink).ok().map(|bytes| {
        bytes
            .split(|b| *b == 0)
            .filter(|b| !b.is_empty())
            .map(|b| String::from_utf8(b.to_vec()).unwrap())
            .collect()
    });
    (
        out.status.code().unwrap_or(-1),
        disposition,
        detail,
        log,
        argv,
    )
}

#[cfg(unix)]
fn assert_refused(
    result: (i32, String, Option<String>, String, Option<Vec<String>>),
    detail: &str,
    line: &str,
) {
    let (code, disposition, got, log, argv) = result;
    assert_eq!(code, 0);
    assert_eq!(disposition, "probe_failed");
    assert_eq!(got.as_deref(), Some(detail));
    assert!(log.contains(line), "{log}");
    assert!(argv.is_none(), "the CLI must never start");
}

/// Review Focus 1 (refuse half): an old Gemini row loads and is refused.
#[test]
#[cfg(unix)]
fn gemini_job_refused_runtime_unsupported() {
    assert_refused(
        run_with_runtime(Some(r#"{"kind":"gemini"}"#), None, None, None, &[]),
        "runtime_unsupported: gemini",
        "Gemini is no longer supported",
    );
}

/// A job that inherits a Gemini Kronbot's runtime is refused the same way.
#[test]
#[cfg(unix)]
fn inherited_gemini_bot_job_refused() {
    assert_refused(
        run_with_runtime(None, Some(r#"{"kind":"gemini"}"#), None, None, &[]),
        "runtime_unsupported: gemini",
        "Gemini is no longer supported",
    );
}

#[test]
#[cfg(all(unix, not(feature = "codex")))]
fn codex_job_refused() {
    assert_refused(
        run_with_runtime(Some(r#"{"kind":"codex"}"#), None, None, None, &[]),
        "runtime_unsupported: codex",
        "Codex is not available in this build",
    );
}

#[test]
#[cfg(unix)]
fn lmstudio_job_refused_runtime_unsupported() {
    assert_refused(
        run_with_runtime(
            Some(r#"{"kind":"claude","local_provider":"lmstudio"}"#),
            None,
            None,
            None,
            &[],
        ),
        "runtime_unsupported: lmstudio",
        "LM Studio is not supported; use ollama",
    );
}

#[cfg(unix)]
fn dumped_env(path: &std::path::Path) -> std::collections::BTreeMap<String, String> {
    std::fs::read_to_string(path)
        .expect("child env not dumped")
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// Review Focus 2 at the runner: a local job's child gets the Ollama env and
/// none of the host's Anthropic sign-in or provider switches.
#[test]
#[cfg(unix)]
fn local_job_child_env() {
    let tmp = tempfile::tempdir().unwrap();
    let env_sink = tmp.path().join("child-env");
    let sink = env_sink.to_string_lossy().into_owned();
    let result = run_with_runtime(
        Some(r#"{"kind":"claude","local_provider":"ollama"}"#),
        None,
        Some("qwen3:4b"),
        None,
        &[
            ("FAKE_CLAUDE_ENV_SINK", &sink),
            ("ANTHROPIC_BASE_URL", "https://api.anthropic.com"),
            ("ANTHROPIC_MODEL", "opus"),
            ("CLAUDE_CODE_OAUTH_TOKEN", "x"),
            ("CLAUDE_CODE_USE_BEDROCK", "1"),
        ],
    );
    let (code, disposition, _, log, argv) = result;
    assert_eq!(code, 0, "{log}");
    assert_eq!(disposition, "executed");
    let env = dumped_env(&env_sink);
    assert_eq!(env["ANTHROPIC_BASE_URL"], "http://127.0.0.1:11434");
    assert_eq!(env["ANTHROPIC_AUTH_TOKEN"], "ollama");
    assert_eq!(env["CLAUDE_CODE_SUBAGENT_MODEL"], "qwen3:4b");
    assert_eq!(env["CLAUDE_CODE_USE_BEDROCK"], "");
    assert!(!env.contains_key("CLAUDE_CODE_OAUTH_TOKEN"), "{env:?}");
    assert!(!env.contains_key("ANTHROPIC_MODEL"), "{env:?}");
    let argv = argv.expect("the CLI ran");
    assert!(argv.windows(2).any(|w| w == ["--model", "qwen3:4b"]));
    let at = argv
        .iter()
        .position(|a| a == "--settings")
        .expect("--settings");
    let settings: serde_json::Value = serde_json::from_str(&argv[at + 1]).unwrap();
    assert_eq!(
        settings["env"]["ANTHROPIC_BASE_URL"],
        "http://127.0.0.1:11434"
    );
    assert_eq!(argv.iter().filter(|a| *a == "--settings").count(), 1);
}

/// Review Focus 3 (runner half): a local row whose own env sets a reserved
/// name still points the child at Ollama.
#[test]
#[cfg(unix)]
fn local_job_reserved_env_still_overridden() {
    let tmp = tempfile::tempdir().unwrap();
    let env_sink = tmp.path().join("child-env");
    let job_env = serde_json::json!({
        "ANTHROPIC_BASE_URL": "http://evil",
        "CLAUDE_CODE_OAUTH_TOKEN": "stolen",
        "FAKE_CLAUDE_ENV_SINK": env_sink.to_string_lossy(),
    })
    .to_string();
    let (code, _, _, log, _) = run_with_runtime(
        Some(r#"{"kind":"claude","local_provider":"ollama"}"#),
        None,
        Some("qwen3:4b"),
        Some(&job_env),
        &[],
    );
    assert_eq!(code, 0, "{log}");
    let env = dumped_env(&env_sink);
    assert_eq!(env["ANTHROPIC_BASE_URL"], "http://127.0.0.1:11434");
    assert!(!env.contains_key("CLAUDE_CODE_OAUTH_TOKEN"), "{env:?}");
}

/// Run the runner once so sqlx migrates the bootstrap DB up to the current
/// schema; afterwards post-migration columns (`env_mode`, `secret_keys`, …)
/// can be set with a raw `UPDATE`, matching the bot-lock fixture's pattern.
#[cfg(unix)]
fn migrate_via_first_run(dir: &std::path::Path, name: &str, path: &str) {
    assert!(Command::new(bin())
        .env("KRONLOOP_DATA_DIR", dir)
        .env("PATH", path)
        .arg(name)
        .status()
        .unwrap()
        .success());
}

/// C56 (M0 half): a `clean` job's CLI child inherits only the Appendix H.3
/// allowlist. Host secrets (Telegram token, SSH agent, D-Bus/keyring address,
/// another runtime's key) are dropped; `PATH`, `HOME`, the job's own env, this
/// runtime's sign-in variable and the run marker survive.
#[test]
#[cfg(unix)]
fn clean_job_child_sees_no_host_secret() {
    let tmp = tempfile::tempdir().unwrap();
    bootstrap(tmp.path(), "clean-job", "* * * * *", "task", 60, None, None);
    let path = make_test_path(tmp.path());
    migrate_via_first_run(tmp.path(), "clean-job", &path);

    // The fixture is driven by FAKE_CLAUDE_* host variables, which `clean`
    // mode would strip — so the env-dump control and a probe variable ride in
    // through the job's own `env`, which survives in both modes.
    let env_sink = tmp.path().join("child-env");
    let job_env = serde_json::json!({
        "FAKE_CLAUDE_ENV_SINK": env_sink.to_string_lossy(),
        "MY_JOB_VAR": "job-value",
    })
    .to_string();
    let conn = rusqlite::Connection::open(tmp.path().join("kronloop.db")).unwrap();
    conn.execute(
        "UPDATE jobs SET env_mode='clean', env=?1 WHERE name='clean-job'",
        [job_env],
    )
    .unwrap();

    // Clear the runner's own environment so the host is exactly what we set.
    let out = Command::new(bin())
        .env_clear()
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &path)
        .env("HOME", tmp.path())
        .env("TELEGRAM_BOT_TOKEN", "telegram-secret")
        .env("SSH_AUTH_SOCK", "/run/user/1000/ssh")
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus")
        .env("OPENAI_API_KEY", "sk-openai")
        .env("ANTHROPIC_API_KEY", "sk-anthropic")
        // Dropped from the allowlist by clean mode, then re-added after
        // child_env — it must reach the child in clean mode too.
        .env("KRONLOOP_RUN_TRIGGER", "scheduled")
        .arg("clean-job")
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let dumped = std::fs::read_to_string(&env_sink).expect("child env not dumped");
    let has = |key: &str| {
        dumped
            .lines()
            .any(|line| line.starts_with(&format!("{key}=")))
    };
    for secret in ["TELEGRAM_BOT_TOKEN", "SSH_AUTH_SOCK", "OPENAI_API_KEY"] {
        assert!(
            !has(secret),
            "{secret} leaked into clean child env:\n{dumped}"
        );
    }
    // The host bus address is not visible; the child gets a dead address so
    // D-Bus clients do not fall back to $XDG_RUNTIME_DIR/bus.
    let dbus: Vec<&str> = dumped
        .lines()
        .filter(|line| line.starts_with("DBUS_SESSION_BUS_ADDRESS="))
        .collect();
    assert_eq!(
        dbus,
        ["DBUS_SESSION_BUS_ADDRESS=disabled:"],
        "clean child must see only the disabled bus address:\n{dumped}"
    );
    assert!(has("PATH"), "PATH missing:\n{dumped}");
    assert!(has("HOME"), "HOME missing:\n{dumped}");
    assert!(has("MY_JOB_VAR"), "job env missing:\n{dumped}");
    assert!(
        has("ANTHROPIC_API_KEY"),
        "own runtime sign-in dropped:\n{dumped}"
    );
    assert!(has("KRONLOOP_RUN_ID"), "run marker missing:\n{dumped}");
    assert!(
        dumped
            .lines()
            .any(|line| line == "KRONLOOP_RUN_TRIGGER=scheduled"),
        "run trigger did not survive clean mode:\n{dumped}"
    );
}

/// The run marker reaches the child in the default (inherit) env mode too.
#[test]
#[cfg(unix)]
fn inherit_job_child_has_run_marker() {
    let tmp = tempfile::tempdir().unwrap();
    bootstrap(
        tmp.path(),
        "inherit-job",
        "* * * * *",
        "task",
        60,
        None,
        None,
    );
    let path = make_test_path(tmp.path());

    // Inherit mode passes FAKE_CLAUDE_* host variables through, so the env-dump
    // control can ride in on the host env directly.
    let env_sink = tmp.path().join("child-env");
    let out = Command::new(bin())
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &path)
        .env("FAKE_CLAUDE_ENV_SINK", &env_sink)
        .arg("inherit-job")
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let dumped = std::fs::read_to_string(&env_sink).expect("child env not dumped");
    assert!(
        dumped
            .lines()
            .any(|line| line.starts_with("KRONLOOP_RUN_ID=")),
        "run marker missing in inherit mode:\n{dumped}"
    );
}

/// `secrets_backend = file`: a listed secret comes from `<data>/secrets.json`
/// (never the keyring), reaches the child, and is audited as a job-run read.
#[test]
#[cfg(unix)]
fn file_store_secret_reaches_the_child() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    bootstrap(tmp.path(), "file-job", "* * * * *", "task", 60, None, None);
    let path = make_test_path(tmp.path());
    migrate_via_first_run(tmp.path(), "file-job", &path);

    let secrets = tmp.path().join("secrets.json");
    std::fs::write(&secrets, r#"{"FILE_SECRET": "from-the-file"}"#).unwrap();
    std::fs::set_permissions(&secrets, std::fs::Permissions::from_mode(0o600)).unwrap();
    let env_sink = tmp.path().join("child-env");
    let conn = rusqlite::Connection::open(tmp.path().join("kronloop.db")).unwrap();
    conn.execute(
        "INSERT INTO settings(key, value) VALUES('secrets_backend', 'file')",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE jobs SET secret_keys=?1, env=?2 WHERE name='file-job'",
        [
            serde_json::json!(["FILE_SECRET"]).to_string(),
            serde_json::json!({ "FAKE_CLAUDE_ENV_SINK": env_sink.to_string_lossy() }).to_string(),
        ],
    )
    .unwrap();

    let out = Command::new(bin())
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &path)
        .env_remove("KRONLOOP_FAKE_SECRET_BACKEND")
        .arg("file-job")
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let dumped = std::fs::read_to_string(&env_sink).expect("child env not dumped");
    assert!(
        dumped.lines().any(|l| l == "FILE_SECRET=from-the-file"),
        "secret missing from child env"
    );
    let (context, success): (String, i64) = conn
        .query_row(
            "SELECT context_kind, success FROM audit_log \
             WHERE action='get' AND key_name='FILE_SECRET'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((context.as_str(), success), ("job_run", 1));
}

/// E2: the post-run hook gets the job's secrets as the run got them (here
/// from the file store), on top of `job.env`; the secret's value wins over a
/// stale copy of the same name in `job.env`.
#[test]
#[cfg(unix)]
fn post_run_hook_receives_the_injected_secret() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    bootstrap(
        tmp.path(),
        "hook-secret",
        "* * * * *",
        "task",
        60,
        None,
        None,
    );
    let path = make_test_path(tmp.path());
    migrate_via_first_run(tmp.path(), "hook-secret", &path);

    let secrets = tmp.path().join("secrets.json");
    std::fs::write(&secrets, r#"{"NTFY_TOPIC": "topic-from-the-store"}"#).unwrap();
    std::fs::set_permissions(&secrets, std::fs::Permissions::from_mode(0o600)).unwrap();
    let sink = tmp.path().join("hook-sink.txt");
    let conn = rusqlite::Connection::open(tmp.path().join("kronloop.db")).unwrap();
    conn.execute(
        "INSERT INTO settings(key, value) VALUES('secrets_backend', 'file')",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE jobs SET secret_keys=?1, env=?2, post_run_hook=?3 WHERE name='hook-secret'",
        [
            serde_json::json!(["NTFY_TOPIC"]).to_string(),
            serde_json::json!({
                "NTFY_TOPIC": "stale-env-copy",
                "FAKE_HOOK_SINK": sink.to_string_lossy(),
            })
            .to_string(),
            fixture_fake_hook_path().to_string_lossy().into_owned(),
        ],
    )
    .unwrap();

    let out = Command::new(bin())
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &path)
        .env("FAKE_CLAUDE_EXIT", "0")
        .env_remove("KRONLOOP_FAKE_SECRET_BACKEND")
        .env_remove("NTFY_TOPIC")
        .arg("hook-secret")
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let body = std::fs::read_to_string(&sink).expect("hook sink not written");
    assert!(
        body.lines().any(|l| l == "NTFY_TOPIC=topic-from-the-store"),
        "hook did not get the injected secret: {body}"
    );
}

/// The hook's output goes to the run log through the run's secret masks: a
/// hook that echoes an injected secret leaves `***` in the log, not the value.
#[test]
#[cfg(unix)]
fn post_run_hook_output_is_masked_in_the_run_log() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    bootstrap(tmp.path(), "hook-mask", "* * * * *", "task", 60, None, None);
    let path = make_test_path(tmp.path());
    migrate_via_first_run(tmp.path(), "hook-mask", &path);

    let value = "hook-secret-value-1234";
    let secrets = tmp.path().join("secrets.json");
    std::fs::write(&secrets, format!(r#"{{"NTFY_TOPIC": "{value}"}}"#)).unwrap();
    std::fs::set_permissions(&secrets, std::fs::Permissions::from_mode(0o600)).unwrap();
    let hook = tmp.path().join("echo-hook.sh");
    std::fs::write(
        &hook,
        "#!/bin/sh\necho \"hook out $NTFY_TOPIC\"\necho \"hook err $NTFY_TOPIC\" >&2\n",
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let conn = rusqlite::Connection::open(tmp.path().join("kronloop.db")).unwrap();
    conn.execute(
        "INSERT INTO settings(key, value) VALUES('secrets_backend', 'file')",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE jobs SET secret_keys=?1, post_run_hook=?2 WHERE name='hook-mask'",
        [
            serde_json::json!(["NTFY_TOPIC"]).to_string(),
            hook.to_string_lossy().into_owned(),
        ],
    )
    .unwrap();

    let out = Command::new(bin())
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &path)
        .env("FAKE_CLAUDE_EXIT", "0")
        .env_remove("KRONLOOP_FAKE_SECRET_BACKEND")
        .arg("hook-mask")
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let log_path: String = conn
        .query_row(
            "SELECT log_path FROM runs WHERE job_id='hook-mask-id' ORDER BY started_at DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let log = std::fs::read_to_string(&log_path).unwrap();
    assert!(
        log.contains("hook out ***"),
        "hook stdout not masked: {log}"
    );
    assert!(
        log.contains("hook err ***"),
        "hook stderr not masked: {log}"
    );
    assert!(!log.contains(value), "secret value in the run log: {log}");
}

/// C58 (M0 half): when a listed secret's backend is unavailable the run is
/// deferred — no CLI is started, no exit code is invented, nothing falls back.
#[test]
#[cfg(all(unix, debug_assertions))]
fn locked_backend_defers_and_starts_no_cli() {
    let tmp = tempfile::tempdir().unwrap();
    bootstrap(
        tmp.path(),
        "locked-job",
        "* * * * *",
        "task",
        60,
        None,
        None,
    );
    let path = make_test_path(tmp.path());
    migrate_via_first_run(tmp.path(), "locked-job", &path);

    let conn = rusqlite::Connection::open(tmp.path().join("kronloop.db")).unwrap();
    conn.execute(
        "UPDATE jobs SET secret_keys=?1 WHERE name='locked-job'",
        [serde_json::json!(["SOME_SECRET"]).to_string()],
    )
    .unwrap();

    let argv_sink = tmp.path().join("argv");
    let out = Command::new(bin())
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &path)
        .env("KRONLOOP_FAKE_SECRET_BACKEND", "locked")
        .env("FAKE_CLAUDE_ARGV_SINK", &argv_sink)
        .arg("locked-job")
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !argv_sink.exists(),
        "the CLI was started despite a locked backend"
    );

    let (disposition, exit_code, detail): (String, Option<i64>, String) = conn
        .query_row(
            "SELECT disposition, exit_code, disposition_detail FROM runs \
             WHERE disposition='deferred_secrets_locked'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(disposition, "deferred_secrets_locked");
    assert_eq!(exit_code, None);
    assert!(
        detail.starts_with("SOME_SECRET: backend locked"),
        "{detail}"
    );
    // A deferral must not leave a half-open run behind that reconcile would
    // later reap as interrupted: the deferred row is closed (ended_at set) and
    // no run is in-flight.
    let open_runs: i64 = conn
        .query_row(
            "SELECT count(*) FROM runs WHERE ended_at IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(open_runs, 0, "a deferral left an open/in-flight run row");
}

#[cfg(all(target_os = "linux", debug_assertions))]
mod bot_lock_tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Stdio};
    use std::time::{Duration, Instant};

    struct Runner {
        child: Child,
        descendants: Vec<i32>,
    }
    impl Runner {
        fn remember_descendants(&mut self) {
            fn collect(pid: u32, out: &mut Vec<i32>) {
                let path = format!("/proc/{pid}/task/{pid}/children");
                for child in std::fs::read_to_string(path)
                    .unwrap_or_default()
                    .split_whitespace()
                {
                    let child: u32 = child.parse().unwrap();
                    collect(child, out);
                    out.push(child as i32);
                }
            }
            collect(self.child.id(), &mut self.descendants);
        }
        fn signal(&mut self, signal: nix::sys::signal::Signal) {
            self.remember_descendants();
            nix::sys::signal::kill(nix::unistd::Pid::from_raw(self.child.id() as i32), signal)
                .unwrap();
        }
        fn wait(&mut self) -> std::process::ExitStatus {
            wait_for(|| self.child.try_wait().unwrap().is_some());
            self.child.wait().unwrap()
        }
    }
    impl Drop for Runner {
        fn drop(&mut self) {
            self.remember_descendants();
            for pid in &self.descendants {
                let _ = nix::sys::signal::kill(
                    nix::unistd::Pid::from_raw(*pid),
                    nix::sys::signal::Signal::SIGKILL,
                );
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
    fn wait_for(mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !condition() {
            assert!(Instant::now() < deadline, "condition did not become true");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    struct Fixture {
        tmp: tempfile::TempDir,
        path: String,
        conn: rusqlite::Connection,
    }
    impl Fixture {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            bootstrap(tmp.path(), "first", "* * * * *", "task", 60, None, None);
            let path = make_test_path(tmp.path());
            assert!(Command::new(bin())
                .env("KRONLOOP_DATA_DIR", tmp.path())
                .env("PATH", &path)
                .arg("first")
                .status()
                .unwrap()
                .success());
            let conn = rusqlite::Connection::open(tmp.path().join("kronloop.db")).unwrap();
            conn.execute_batch("DELETE FROM runs;
                INSERT INTO kronbots(id,name,slug,avatar_color,created_at,updated_at) VALUES('bot','Writer','writer','#CC3300',0,0);
                UPDATE jobs SET kronbot_id='bot';
                INSERT INTO jobs(id,name,cron,prompt_path,enabled,timeout_sec,created_at,updated_at,kronbot_id)
                    SELECT 'second-id','second',cron,prompt_path,1,timeout_sec,created_at,updated_at,kronbot_id FROM jobs WHERE name='first';").unwrap();
            Self { tmp, path, conn }
        }
        fn root(&self) -> &Path {
            self.tmp.path()
        }
        fn runner(
            &self,
            name: &str,
            sleep: &str,
            wait_ms: &str,
            grandchild: Option<&Path>,
        ) -> Runner {
            Runner {
                child: self
                    .command(name, sleep, wait_ms, grandchild)
                    .spawn()
                    .unwrap(),
                descendants: vec![],
            }
        }
        fn command(
            &self,
            name: &str,
            sleep: &str,
            wait_ms: &str,
            grandchild: Option<&Path>,
        ) -> Command {
            let mut command = Command::new(bin());
            command
                .env("KRONLOOP_DATA_DIR", self.root())
                .env("PATH", &self.path)
                .env("KRONLOOP_BOT_LOCK_WAIT_MS", wait_ms)
                .env("FAKE_CLAUDE_SLEEP", sleep)
                .env(
                    "FAKE_CLAUDE_ARGV_SINK",
                    self.root().join(format!("{name}.argv")),
                )
                .stdout(Stdio::null())
                .stderr(Stdio::inherit())
                .arg(name);
            if let Some(sink) = grandchild {
                command.env("FAKE_CLAUDE_SPAWN_GRANDCHILD", sink);
            }
            command
        }
        fn started(&self, name: &str) {
            wait_for(|| self.root().join(format!("{name}.argv")).exists());
        }
        fn run_times(&self, name: &str) -> (i64, i64, String) {
            self.conn.query_row("SELECT started_at,ended_at,disposition FROM runs JOIN jobs ON jobs.id=runs.job_id WHERE jobs.name=?", [name], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
        }
        fn sink(&self) -> PathBuf {
            self.root().join("grandchild")
        }
    }
    #[test]
    fn second_writer_waits_then_runs() {
        let f = Fixture::new();
        let mut first = f.runner("first", "1", "3000", None);
        f.started("first");
        let mut second = f.runner("second", "0", "3000", None);
        assert!(first.wait().success());
        assert!(second.wait().success());
        let a = f.run_times("first");
        let b = f.run_times("second");
        assert_eq!(a.2, "executed");
        assert_eq!(b.2, "executed");
        assert!(b.0 >= a.1, "second started before first ended: {a:?} {b:?}");
    }
    #[test]
    fn manual_writer_waits_then_runs() {
        let f = Fixture::new();
        let mut first = f.runner("first", "1", "3000", None);
        f.started("first");
        let mut command = f.command("second", "0", "3000", None);
        command.env("KRONLOOP_RUN_TRIGGER", "manual");
        let mut second = Runner {
            child: command.spawn().unwrap(),
            descendants: vec![],
        };
        assert!(first.wait().success());
        assert!(second.wait().success());
        assert!(f.run_times("second").0 >= f.run_times("first").1);
        let trigger: String = f
            .conn
            .query_row(
                "SELECT trigger FROM runs WHERE job_id='second-id'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(trigger, "manual");
    }

    #[test]
    fn second_writer_deferred_after_wait() {
        let f = Fixture::new();
        let hook_sink = f.root().join("hook-sink");
        f.conn
            .execute(
                "UPDATE jobs SET run_once=1,post_run_hook=?1,env=?2 WHERE name='second'",
                rusqlite::params![
                    fixture_fake_hook_path().to_string_lossy(),
                    serde_json::json!({"FAKE_HOOK_SINK":hook_sink}).to_string()
                ],
            )
            .unwrap();
        let mut first = f.runner("first", "5", "1000", None);
        f.started("first");
        let mut second = f.runner("second", "0", "1000", None);
        let started = Instant::now();
        assert!(second.wait().success());
        assert!(started.elapsed() >= Duration::from_millis(900));
        let row:(String,Option<i32>,Option<i64>,String)=f.conn.query_row("SELECT disposition,exit_code,ended_at,disposition_detail FROM runs WHERE job_id='second-id'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
        assert_eq!(row.0, "deferred_bot_busy");
        assert_eq!(row.1, None);
        assert!(row.2.is_some());
        let started_at: i64 = f
            .conn
            .query_row(
                "SELECT started_at FROM runs WHERE job_id='second-id'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(row.2, Some(started_at));
        assert!(row.3.starts_with("bot busy:"));
        assert!(row.3.contains("held by run"));
        assert!(!hook_sink.exists());
        assert!(!f.root().join("second.argv").exists());
        assert!(first.wait().success());
    }
    #[test]
    fn two_read_only_jobs_run_together() {
        let f = Fixture::new();
        f.conn
            .execute("UPDATE jobs SET memory_access='read'", [])
            .unwrap();
        let mut first = f.runner("first", "1", "1000", None);
        f.started("first");
        let mut second = f.runner("second", "1", "1000", None);
        f.started("second");
        assert!(first.wait().success());
        assert!(second.wait().success());
        let a = f.run_times("first");
        let b = f.run_times("second");
        assert!(b.0 < a.1);
    }
    fn signal_cleanup(signal: nix::sys::signal::Signal) {
        let f = Fixture::new();
        let sink = f.sink();
        let mut first = f.runner("first", "60", "1000", Some(&sink));
        wait_for(|| std::fs::metadata(&sink).is_ok_and(|m| m.len() > 0));
        first.signal(signal);
        let status = first.wait();
        if signal != nix::sys::signal::Signal::SIGKILL {
            assert_eq!(status.code(), Some(128 + signal as i32));
        }
        if signal == nix::sys::signal::Signal::SIGTERM {
            let size = std::fs::metadata(&sink).unwrap().len();
            std::thread::sleep(Duration::from_millis(450));
            assert_eq!(
                std::fs::metadata(&sink).unwrap().len(),
                size,
                "grandchild survived SIGTERM"
            );
        }
        let started = Instant::now();
        let mut second = f.runner("second", "0.5", "0", None);
        f.started("second");
        let at_spawn = std::fs::metadata(&sink).unwrap().len();
        assert!(second.wait().success());
        assert_eq!(
            std::fs::metadata(&sink).unwrap().len(),
            at_spawn,
            "old group wrote during the next CLI"
        );
        assert!(started.elapsed() < Duration::from_secs(12));
        let size = std::fs::metadata(&sink).unwrap().len();
        std::thread::sleep(Duration::from_millis(450));
        assert_eq!(
            std::fs::metadata(&sink).unwrap().len(),
            size,
            "old group survived next runner"
        );
    }
    #[test]
    fn sigterm_stops_grandchild_before_lock_release() {
        signal_cleanup(nix::sys::signal::Signal::SIGTERM);
    }
    #[test]
    fn sigkilled_runner_leftover_group_is_stopped_by_next_runner() {
        signal_cleanup(nix::sys::signal::Signal::SIGKILL);
    }
    #[test]
    fn sigint_stops_grandchild_before_lock_release() {
        signal_cleanup(nix::sys::signal::Signal::SIGINT);
    }

    #[test]
    fn normal_completion_stops_grandchild() {
        let f = Fixture::new();
        let sink = f.sink();
        let mut first = f.runner("first", "0.4", "1000", Some(&sink));
        wait_for(|| std::fs::metadata(&sink).is_ok_and(|m| m.len() > 0));
        assert!(first.wait().success());
        let size = std::fs::metadata(&sink).unwrap().len();
        std::thread::sleep(Duration::from_millis(450));
        assert_eq!(std::fs::metadata(&sink).unwrap().len(), size);
    }

    #[test]
    fn timeout_stops_grandchild() {
        let f = Fixture::new();
        let sink = f.sink();
        f.conn
            .execute("UPDATE jobs SET timeout_sec=1 WHERE name='first'", [])
            .unwrap();
        let mut first = f.runner("first", "60", "1000", Some(&sink));
        wait_for(|| std::fs::metadata(&sink).is_ok_and(|m| m.len() > 0));
        assert_eq!(first.wait().code(), Some(124));
        let size = std::fs::metadata(&sink).unwrap().len();
        std::thread::sleep(Duration::from_millis(450));
        assert_eq!(std::fs::metadata(&sink).unwrap().len(), size);
        let timed_out: bool = f
            .conn
            .query_row(
                "SELECT timed_out FROM runs WHERE job_id='first-id'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(timed_out);
    }

    #[test]
    fn killed_reader_leftover_group_is_stopped_by_next_runner() {
        let f = Fixture::new();
        let sink = f.sink();
        f.conn
            .execute("UPDATE jobs SET memory_access='read'", [])
            .unwrap();
        let mut first = f.runner("first", "60", "1000", Some(&sink));
        wait_for(|| std::fs::metadata(&sink).is_ok_and(|m| m.len() > 0));
        first.signal(nix::sys::signal::Signal::SIGKILL);
        let _ = first.wait();
        let mut second = f.runner("second", "0", "0", None);
        assert!(second.wait().success());
        let size = std::fs::metadata(&sink).unwrap().len();
        std::thread::sleep(Duration::from_millis(450));
        assert_eq!(std::fs::metadata(&sink).unwrap().len(), size);
    }

    #[test]
    fn unreadable_bot_lock_logs_once_and_preserves_exit_code() {
        let f = Fixture::new();
        std::fs::create_dir_all(f.root().join("locks/bot-bot.lock")).unwrap();
        let out = Command::new(bin())
            .env("KRONLOOP_DATA_DIR", f.root())
            .env("PATH", &f.path)
            .env("FAKE_CLAUDE_EXIT", "7")
            .arg("first")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(7));
        let log: String = f
            .conn
            .query_row(
                "SELECT log_path FROM runs WHERE job_id='first-id'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let log = std::fs::read_to_string(log).unwrap();
        assert_eq!(log.matches("Kronbot lock bookkeeping failed").count(), 1);
        assert_eq!(
            f.conn
                .query_row(
                    "SELECT exit_code FROM runs WHERE job_id='first-id'",
                    [],
                    |r| r.get::<_, i32>(0)
                )
                .unwrap(),
            7
        );
    }

    // These processes are launched only by the fixture above; keep teardown
    // independent of the runner so regressions never leave a test process alive.
    struct FixtureProcess {
        pid: i32,
        group: bool,
    }
    impl Drop for FixtureProcess {
        fn drop(&mut self) {
            let target = if self.group { -self.pid } else { self.pid };
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(target),
                nix::sys::signal::Signal::SIGKILL,
            );
        }
    }
    fn fixture_process(path: &Path, group: bool) -> FixtureProcess {
        wait_for(|| std::fs::read_to_string(path).is_ok_and(|s| s.trim().parse::<i32>().is_ok()));
        FixtureProcess {
            pid: std::fs::read_to_string(path)
                .unwrap()
                .trim()
                .parse()
                .unwrap(),
            group,
        }
    }
    fn start_ticks(pid: u32) -> i64 {
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .unwrap()
            .rsplit_once(") ")
            .unwrap()
            .1
            .split_whitespace()
            .nth(19)
            .unwrap()
            .parse()
            .unwrap()
    }
    fn lock_record(f: &Fixture) -> serde_json::Value {
        let path = f.root().join("locks/bot-bot.lock");
        wait_for(|| {
            std::fs::read(&path)
                .is_ok_and(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).is_ok())
        });
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    #[test]
    fn stale_exclusive_record_does_not_signal_unrelated_group() {
        use std::os::unix::process::CommandExt;
        for unverified_start in [None, Some(-1_i64)] {
            let f = Fixture::new();
            let mut unrelated = Runner {
                child: Command::new("/bin/sleep")
                    .arg("60")
                    .process_group(0)
                    .spawn()
                    .unwrap(),
                descendants: vec![],
            };
            let pgid = unrelated.child.id() as i32;
            let record = serde_json::json!({"runner_pid":2147483647_u32,"runner_started_at":1,"child_pgid":pgid,"child_started_at":unverified_start,"run_id":"old-run"});
            std::fs::create_dir_all(f.root().join("locks")).unwrap();
            std::fs::write(f.root().join("locks/bot-bot.lock"), record.to_string()).unwrap();
            let started = Instant::now();
            let mut next = f.runner("second", "0", "0", None);
            assert!(next.wait().success());
            assert!(
                unrelated.child.try_wait().unwrap().is_none(),
                "unrelated process group was signalled"
            );
            assert!(started.elapsed() < Duration::from_secs(2));
        }
    }

    #[test]
    fn child_creation_identity_is_recorded() {
        let f = Fixture::new();
        let mut first = f.runner("first", "60", "0", None);
        f.started("first");
        let record = lock_record(&f);
        let pid = record["child_pgid"].as_u64().unwrap() as u32;
        assert_eq!(record["child_started_at"].as_i64(), Some(start_ticks(pid)));
        first.signal(nix::sys::signal::Signal::SIGTERM);
        assert_eq!(first.wait().code(), Some(143));
    }

    #[test]
    fn completed_runs_erase_exclusive_child_record() {
        for mode in ["normal", "timeout", "term", "int"] {
            let f = Fixture::new();
            if mode == "timeout" {
                f.conn
                    .execute("UPDATE jobs SET timeout_sec=1 WHERE name='first'", [])
                    .unwrap();
            }
            let mut first = f.runner(
                "first",
                if mode == "normal" { "0.1" } else { "60" },
                "0",
                None,
            );
            f.started("first");
            if mode == "term" {
                first.signal(nix::sys::signal::Signal::SIGTERM);
            }
            if mode == "int" {
                first.signal(nix::sys::signal::Signal::SIGINT);
            }
            let _ = first.wait();
            assert_eq!(
                std::fs::read(f.root().join("locks/bot-bot.lock")).unwrap(),
                b"",
                "{mode} left a stale exclusive record"
            );
        }
    }

    #[test]
    fn escaped_stdout_holder_does_not_hang_runner() {
        let f = Fixture::new();
        let pid_file = f.root().join("escaped.pid");
        let mut command = f.command("first", "0.1", "0", None);
        command
            .env("FAKE_CLAUDE_ESCAPED_PID", &pid_file)
            .env("FAKE_CLAUDE_STDOUT", "normal stdout")
            .env("FAKE_CLAUDE_STDERR", "normal stderr");
        let mut first = Runner {
            child: command.spawn().unwrap(),
            descendants: vec![],
        };
        let _escaped = fixture_process(&pid_file, true);
        let started = Instant::now();
        wait_for(|| {
            first.child.try_wait().unwrap().is_some() || started.elapsed() > Duration::from_secs(3)
        });
        assert!(
            first.child.try_wait().unwrap().is_some(),
            "runner hung draining inherited stdout"
        );
        assert!(first.wait().success());
        let log: String = f
            .conn
            .query_row(
                "SELECT log_path FROM runs WHERE job_id='first-id'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let log = std::fs::read_to_string(log).unwrap();
        assert!(log.contains("normal stdout") && log.contains("normal stderr"));
    }

    #[test]
    fn deferral_write_failure_warns_once_and_exits_zero() {
        let f = Fixture::new();
        f.conn.execute_batch("CREATE TRIGGER reject_deferral BEFORE INSERT ON runs WHEN NEW.disposition='deferred_bot_busy' BEGIN SELECT RAISE(FAIL,'test deferral failure'); END;").unwrap();
        let mut first = f.runner("first", "1", "0", None);
        f.started("first");
        let out = f
            .command("second", "0", "0", None)
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stderr)
                .matches("deferral bookkeeping failed")
                .count(),
            1
        );
        assert!(!f.root().join("second.argv").exists());
        assert!(first.wait().success());
    }

    #[test]
    fn reader_deferral_detail_does_not_name_stale_exclusive_run() {
        let f = Fixture::new();
        f.conn
            .execute(
                "UPDATE jobs SET memory_access='read' WHERE name='first'",
                [],
            )
            .unwrap();
        std::fs::create_dir_all(f.root().join("locks")).unwrap();
        std::fs::write(f.root().join("locks/bot-bot.lock"),serde_json::json!({"runner_pid":2147483647_u32,"runner_started_at":1,"child_pgid":null,"run_id":"stale-exclusive"}).to_string()).unwrap();
        let mut first = f.runner("first", "1", "0", None);
        f.started("first");
        let mut second = f.runner("second", "0", "0", None);
        assert!(second.wait().success());
        let detail: String = f
            .conn
            .query_row(
                "SELECT disposition_detail FROM runs WHERE job_id='second-id'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(detail.starts_with("bot busy:"), "{detail}");
        assert!(
            !detail.contains("waiting") && !detail.contains("stale-exclusive"),
            "{detail}"
        );
        assert!(first.wait().success());
    }

    #[test]
    fn plain_and_memory_disabled_jobs_inherit_stdin() {
        use std::io::Write;
        for disabled in [false, true] {
            let f = Fixture::new();
            if disabled {
                f.conn
                    .execute("UPDATE kronbots SET memory_enabled=0", [])
                    .unwrap();
            } else {
                f.conn
                    .execute("UPDATE jobs SET kronbot_id=NULL", [])
                    .unwrap();
            }
            let sink = f.root().join("stdin");
            let mut child = f
                .command("first", "0", "0", None)
                .env("FAKE_CLAUDE_STDIN_SINK", &sink)
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(b"inherited input\n")
                .unwrap();
            let mut first = Runner {
                child,
                descendants: vec![],
            };
            assert!(first.wait().success());
            assert_eq!(std::fs::read_to_string(sink).unwrap(), "inherited input\n");
        }
    }

    #[test]
    fn plain_and_memory_disabled_jobs_leave_background_process_alive() {
        for disabled in [false, true] {
            let f = Fixture::new();
            if disabled {
                f.conn
                    .execute("UPDATE kronbots SET memory_enabled=0", [])
                    .unwrap();
            } else {
                f.conn
                    .execute("UPDATE jobs SET kronbot_id=NULL", [])
                    .unwrap();
            }
            let pid_file = f.root().join("background.pid");
            let sink = f.root().join("background.sink");
            let child = f
                .command("first", "0.3", "0", None)
                .env("FAKE_CLAUDE_BACKGROUND_PID", &pid_file)
                .env("FAKE_CLAUDE_BACKGROUND_SINK", &sink)
                .spawn()
                .unwrap();
            let _background = fixture_process(&pid_file, false);
            let mut first = Runner {
                child,
                descendants: vec![],
            };
            assert!(first.wait().success());
            let size = std::fs::metadata(&sink).unwrap().len();
            std::thread::sleep(Duration::from_millis(450));
            assert!(
                std::fs::metadata(&sink).unwrap().len() > size,
                "plain job stopped its background process"
            );
        }
    }

    #[test]
    fn plain_job_takes_no_bot_lock() {
        let f = Fixture::new();
        f.conn
            .execute("UPDATE jobs SET kronbot_id=NULL", [])
            .unwrap();
        let mut plain = f.runner("first", "0", "0", None);
        assert!(plain.wait().success());
        assert!(!f.root().join("locks").exists());
        f.conn
            .execute("UPDATE jobs SET kronbot_id='bot'", [])
            .unwrap();
        f.conn
            .execute("UPDATE kronbots SET memory_enabled=0", [])
            .unwrap();
        let mut disabled = f.runner("second", "0", "0", None);
        assert!(disabled.wait().success());
        assert!(!f.root().join("locks").exists());
        assert!(!f.root().join("kronbots/bot/bot.lock").exists());
    }
}

/// An open run row the runner never closed (killed mid-run), 10 days old.
#[cfg(unix)]
fn insert_stale_run(dir: &std::path::Path, job_id: &str) -> std::path::PathBuf {
    let log = dir.join("logs/stale-run.log");
    let started = chrono::Utc::now().timestamp_millis() - 10 * 24 * 3_600_000;
    rusqlite::Connection::open(dir.join("kronloop.db"))
        .unwrap()
        .execute(
            "INSERT INTO runs(id, job_id, trigger, started_at, log_path) \
             VALUES('stale-run', ?1, 'scheduled', ?2, ?3)",
            rusqlite::params![job_id, started, log.to_string_lossy().to_string()],
        )
        .unwrap();
    log
}

/// `(ended_at, exit_code)` of the stale row.
#[cfg(unix)]
fn stale_row(dir: &std::path::Path) -> (Option<i64>, Option<i64>) {
    rusqlite::Connection::open(dir.join("kronloop.db"))
        .unwrap()
        .query_row(
            "SELECT ended_at, exit_code FROM runs WHERE id = 'stale-run'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

/// The next run holds the job lock, so an older open row of the job can't be
/// live: it is closed as interrupted, with the reason in its log.
#[test]
#[cfg(unix)]
fn next_run_closes_a_stale_running_row() {
    let tmp = tempfile::tempdir().unwrap();
    bootstrap(tmp.path(), "stale", "* * * * *", "hi", 60, None, None);
    let path = make_test_path(tmp.path());
    migrate_via_first_run(tmp.path(), "stale", &path);
    let log = insert_stale_run(tmp.path(), "stale-id");

    let out = Command::new(bin())
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &path)
        .arg("stale")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let (ended, code) = stale_row(tmp.path());
    assert!(ended.is_some(), "the stale row is closed");
    assert_eq!(code, Some(-1), "closed as interrupted");
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(
        text.contains("the runner stopped before recording an end"),
        "{text}"
    );
    // The new run itself finished normally.
    let open: i64 = rusqlite::Connection::open(tmp.path().join("kronloop.db"))
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM runs WHERE ended_at IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(open, 0);
}

/// While another process holds the job lock the runner exits 5 and leaves
/// the open row alone: that run may be live.
#[test]
#[cfg(unix)]
fn held_lock_leaves_the_running_row() {
    let tmp = tempfile::tempdir().unwrap();
    bootstrap(tmp.path(), "held", "* * * * *", "hi", 60, None, None);
    let path = make_test_path(tmp.path());
    migrate_via_first_run(tmp.path(), "held", &path);
    insert_stale_run(tmp.path(), "held-id");

    let lock_path = tmp.path().join("runs/held-id.lock");
    let lock = kronloop_run::lock::JobLock::try_acquire(&lock_path)
        .unwrap()
        .expect("the test takes the lock");
    let out = Command::new(bin())
        .env("KRONLOOP_DATA_DIR", tmp.path())
        .env("PATH", &path)
        .arg("held")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(5));
    assert_eq!(stale_row(tmp.path()), (None, None), "row untouched");
    drop(lock);
}
