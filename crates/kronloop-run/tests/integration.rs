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

#[cfg(unix)]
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
#[cfg(unix)]
fn codex_job_runs_codex_with_exec_args() {
    runtime_run("codex", false, false, false);
}
#[test]
#[cfg(unix)]
fn gemini_job_runs_gemini() {
    runtime_run("gemini", false, false, false);
}
#[test]
#[cfg(unix)]
fn missing_codex_exits_127_with_name() {
    runtime_run("codex", true, false, false);
}
#[test]
#[cfg(unix)]
fn codex_job_with_tools_logs_ignored_line() {
    runtime_run("codex", false, true, false);
}
#[test]
#[cfg(unix)]
fn codex_kronbot_memory_revision_recorded() {
    runtime_run("codex", false, false, true);
}
