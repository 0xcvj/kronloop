mod hook;
mod lock;
mod log_writer;
mod spawn;
mod timeout;

use anyhow::{Context, Result};
use kronloop_core::{db::Repo, paths::Dirs, run::Trigger};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

const EXIT_DB_UNAVAILABLE: u8 = 1;
const EXIT_JOB_NOT_FOUND: u8 = 2;
const EXIT_PROMPT_MISSING: u8 = 3;
#[allow(dead_code)]
const EXIT_LOG_UNWRITABLE: u8 = 4;
const EXIT_ALREADY_RUNNING: u8 = 5;
const EXIT_CLAUDE_NOT_FOUND: u8 = 127;

fn usage() -> ! {
    eprintln!("usage: kronloop-run <job-name>");
    std::process::exit(64);
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "kronloop_run=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();

    let args: Vec<String> = std::env::args().collect();
    if args.len() != 2 {
        usage();
    }
    let job_name = &args[1];

    match run(job_name).await {
        Ok(code) => ExitCode::from(code as u8),
        Err(e) => {
            eprintln!("kronloop-run error: {e:#}");
            ExitCode::from(101)
        }
    }
}

async fn run(job_name: &str) -> Result<i32> {
    let dirs = Dirs::resolve().context("resolve data dir")?;
    dirs.ensure().context("create data dirs")?;

    let db_path = dirs.db_path();
    let repo = match tokio::time::timeout(Duration::from_secs(5), Repo::open_file(&db_path)).await {
        Ok(Ok(r)) => r,
        _ => {
            let path = dirs.data.join(format!(
                "logs/orphan-{}.log",
                chrono::Utc::now().format("%Y%m%dT%H%M%S")
            ));
            let _ = std::fs::create_dir_all(path.parent().unwrap());
            let _ = std::fs::write(&path, format!("DB unreachable: {}\n", db_path.display()));
            return Ok(EXIT_DB_UNAVAILABLE as i32);
        }
    };

    let job = match repo.get_job_by_name(job_name).await? {
        Some(j) => j,
        None => {
            let path = dirs.data.join(format!(
                "logs/orphan-{}.log",
                chrono::Utc::now().format("%Y%m%dT%H%M%S")
            ));
            let _ = std::fs::write(&path, format!("Job not found: {job_name}\n"));
            return Ok(EXIT_JOB_NOT_FOUND as i32);
        }
    };

    let prompt_path = PathBuf::from(&job.prompt_path);
    if !prompt_path.exists() {
        let run_row = repo.start_run(&dirs, &job.id, Trigger::Scheduled).await?;
        let mut w = log_writer::TimestampingWriter::open(&PathBuf::from(run_row.log_path.clone()))
            .await
            .map_err(|_| anyhow::anyhow!("log write failed"))?;
        let _ = w
            .write_line(
                format!("prompt file missing: {}\n", prompt_path.display()).as_bytes(),
                log_writer::Stream::Stderr,
            )
            .await;
        repo.finish_run(
            &run_row.id,
            EXIT_PROMPT_MISSING as i32,
            0,
            false,
            None,
            None,
        )
        .await?;
        return Ok(EXIT_PROMPT_MISSING as i32);
    }

    let lock_path = dirs.lock_path(&job.id);
    let _lock = match lock::JobLock::try_acquire(&lock_path)? {
        Some(l) => l,
        None => return Ok(EXIT_ALREADY_RUNNING as i32),
    };

    let trigger = match std::env::var("KRONLOOP_RUN_TRIGGER").as_deref() {
        Ok("manual") => Trigger::Manual,
        _ => Trigger::Scheduled,
    };
    let run_row = repo.start_run(&dirs, &job.id, trigger).await?;
    let log_path = PathBuf::from(&run_row.log_path);

    let claude = match which_claude() {
        Some(p) => p,
        None => {
            let mut w = log_writer::TimestampingWriter::open(&log_path)
                .await
                .map_err(|_| anyhow::anyhow!("log open failed"))?;
            let path_env = std::env::var("PATH").unwrap_or_default();
            let _ = w
                .write_line(
                    format!("`claude` not found. PATH={path_env}\n").as_bytes(),
                    log_writer::Stream::Stderr,
                )
                .await;
            repo.finish_run(
                &run_row.id,
                EXIT_CLAUDE_NOT_FOUND as i32,
                0,
                false,
                None,
                None,
            )
            .await?;
            return Ok(EXIT_CLAUDE_NOT_FOUND as i32);
        }
    };

    let prompt = std::fs::read_to_string(&prompt_path).context("read prompt")?;
    let mut args: Vec<String> = vec!["-p".into(), prompt];
    if let Some(m) = &job.model {
        args.push("--model".into());
        args.push(m.clone());
    }
    if let Some(tools) = &job.allowed_tools {
        args.push("--allowed-tools".into());
        args.push(tools.join(","));
    }
    if job.dangerously_skip_permissions {
        args.push("--dangerously-skip-permissions".into());
    }

    let mut env: BTreeMap<String, String> = std::env::vars().collect();
    if let Some(extra) = &job.env {
        for (k, v) in extra {
            env.insert(k.clone(), v.clone());
        }
    }

    if !job.secret_keys.is_empty() {
        use kronloop_core::audit::{AuditSink, AuditingBackend, SqliteAuditSink};
        use std::sync::Arc;

        let raw_sink: Arc<dyn AuditSink> = Arc::new(SqliteAuditSink::new(repo.pool.clone()));
        // kronloop-run is a sidecar process with no AppHandle, so we use the raw sink
        // (no EmittingAuditSink wrapper). Audit rows are still persisted; the live
        // `audit_event_appended` Tauri event only fires for in-process writes.
        // For known_lookup: kronloop-run never writes secrets — only reads — so the
        // `create` vs `update` distinction is irrelevant here. Always-false is safe.
        let backend = AuditingBackend::new(
            kronloop_core::secrets::KeyringBackend::new(),
            raw_sink,
            Box::new(|_| false),
        );
        let ctx = kronloop_core::audit::AuditContext::JobRun {
            job_id: job.id.clone(),
            run_id: run_row.id.clone(),
        };
        inject_secrets(&mut env, &job.secret_keys, &backend, &ctx);
    }

    let outcome = spawn::spawn_and_stream(spawn::SpawnSpec {
        program: claude,
        args,
        cwd: job.cwd.as_ref().map(PathBuf::from),
        env,
        log_path: log_path.clone(),
        timeout: Duration::from_secs(job.timeout_sec as u64),
    })
    .await?;

    repo.finish_run(
        &run_row.id,
        outcome.exit_code,
        outcome.duration_ms,
        outcome.timed_out,
        None,
        None,
    )
    .await?;

    if let Some(hook_path) = job.post_run_hook.as_deref() {
        let duration_sec = (outcome.duration_ms / 1000).max(0) as u64;
        let hook_env: BTreeMap<String, String> = job
            .env
            .as_ref()
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default();
        hook::run(
            std::path::Path::new(hook_path),
            &job.name,
            outcome.exit_code,
            &log_path,
            duration_sec,
            &hook_env,
        )
        .await;
    }

    Ok(outcome.exit_code)
}

fn which_claude() -> Option<PathBuf> {
    which::which("claude").ok()
}

fn inject_secrets(
    env: &mut BTreeMap<String, String>,
    secret_keys: &[String],
    backend: &dyn kronloop_core::secrets::SecretBackend,
    ctx: &kronloop_core::audit::AuditContext,
) {
    for key_name in secret_keys {
        match backend.get_with_context(key_name, ctx) {
            Ok(Some(value)) => {
                env.insert(key_name.clone(), value);
            }
            Ok(None) => {
                tracing::warn!(
                    "secret `{}`: not present in keyring; job will run without it",
                    key_name
                );
            }
            Err(e) => {
                tracing::warn!("secret `{}`: keyring fetch failed: {:#}", key_name, e);
            }
        }
    }
}

#[cfg(test)]
mod spawn_tests {
    use super::spawn::*;
    use std::path::PathBuf;

    fn fixture_sh() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/fake-claude/fake-claude.sh")
    }

    #[tokio::test]
    async fn spawn_captures_stdout_stderr_and_exit() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("run.log");
        let mut env = std::collections::BTreeMap::new();
        env.insert("FAKE_CLAUDE_STDOUT".into(), "hello world".into());
        env.insert("FAKE_CLAUDE_STDERR".into(), "a warning".into());
        env.insert("FAKE_CLAUDE_EXIT".into(), "7".into());

        let outcome = spawn_and_stream(SpawnSpec {
            program: fixture_sh(),
            args: vec!["-p".into(), "noop".into()],
            cwd: None,
            env,
            log_path: log.clone(),
            timeout: std::time::Duration::from_secs(5),
        })
        .await
        .unwrap();

        assert_eq!(outcome.exit_code, 7);
        assert!(!outcome.timed_out);
        let body = std::fs::read_to_string(&log).unwrap();
        assert!(body.contains("hello world"));
        assert!(body.contains("a warning"));
    }
}

#[cfg(test)]
mod timeout_tests {
    use super::spawn::*;
    use std::path::PathBuf;
    use std::time::Duration;

    fn fixture_sh() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/fake-claude/fake-claude.sh")
    }

    #[tokio::test]
    async fn timeout_produces_124() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("run.log");
        let mut env = std::collections::BTreeMap::new();
        env.insert("FAKE_CLAUDE_SLEEP".into(), "10".into());

        let outcome = spawn_and_stream(SpawnSpec {
            program: fixture_sh(),
            args: vec![],
            cwd: None,
            env,
            log_path: log,
            timeout: Duration::from_millis(300),
        })
        .await
        .unwrap();
        assert!(outcome.timed_out);
        assert_eq!(outcome.exit_code, 124);
    }
}

#[cfg(test)]
mod tests {
    use super::log_writer::*;
    use std::io::Read;

    #[tokio::test]
    async fn writer_prefixes_timestamps_per_line() {
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let path = tmp.path().to_path_buf();
        let mut w = TimestampingWriter::open(&path).await.unwrap();
        w.write_line(b"hello\n", Stream::Stdout).await.unwrap();
        w.write_line(b"oops\n", Stream::Stderr).await.unwrap();
        drop(w);

        let mut s = String::new();
        std::fs::File::open(&path)
            .unwrap()
            .read_to_string(&mut s)
            .unwrap();
        let lines: Vec<&str> = s.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("OUT") && lines[0].contains("hello"));
        assert!(lines[1].contains("ERR") && lines[1].contains("oops"));
    }

    #[test]
    fn inject_secrets_adds_present_keys() {
        use kronloop_core::audit::AuditContext;
        use kronloop_core::secrets::{InMemoryBackend, SecretBackend};

        let backend = InMemoryBackend::new();
        backend
            .set_with_context("GITHUB_TOKEN", "abc", &AuditContext::Unknown)
            .unwrap();
        let mut env = std::collections::BTreeMap::new();
        let ctx = AuditContext::JobRun {
            job_id: "j1".into(),
            run_id: "r1".into(),
        };
        super::inject_secrets(&mut env, &["GITHUB_TOKEN".into()], &backend, &ctx);
        assert_eq!(env.get("GITHUB_TOKEN").map(String::as_str), Some("abc"));
    }

    #[test]
    fn inject_secrets_skips_missing_keys_without_failing() {
        use kronloop_core::audit::AuditContext;
        use kronloop_core::secrets::InMemoryBackend;

        let backend = InMemoryBackend::new();
        let mut env = std::collections::BTreeMap::new();
        let ctx = AuditContext::JobRun {
            job_id: "j1".into(),
            run_id: "r1".into(),
        };
        super::inject_secrets(&mut env, &["GITHUB_TOKEN".into()], &backend, &ctx);
        assert!(!env.contains_key("GITHUB_TOKEN"));
    }

    #[test]
    fn inject_secrets_through_auditing_backend_produces_job_run_rows() {
        use kronloop_core::audit::{AuditContext, AuditSink, AuditingBackend, InMemoryAuditSink};
        use kronloop_core::secrets::{InMemoryBackend, SecretBackend};
        use std::sync::Arc;

        let inner_sink = Arc::new(InMemoryAuditSink::new());
        let sink: Arc<dyn AuditSink> = inner_sink.clone();
        let inner_backend = InMemoryBackend::new();
        inner_backend
            .set_with_context("GITHUB_TOKEN", "abc", &AuditContext::Unknown)
            .unwrap();
        inner_backend
            .set_with_context("THREADS_ACCESS_TOKEN", "def", &AuditContext::Unknown)
            .unwrap();
        let backend = AuditingBackend::new(inner_backend, sink, Box::new(|_| false));

        let mut env = std::collections::BTreeMap::new();
        let ctx = AuditContext::JobRun {
            job_id: "job-1".into(),
            run_id: "run-1".into(),
        };
        super::inject_secrets(
            &mut env,
            &["GITHUB_TOKEN".into(), "THREADS_ACCESS_TOKEN".into()],
            &backend,
            &ctx,
        );

        // env is populated
        assert_eq!(env.len(), 2);

        // 2 setup `set` events from the priming, then 2 `get` events from injection
        let events = inner_sink.events();
        let get_events: Vec<_> = events.iter().filter(|e| e.action == "get").collect();
        assert_eq!(get_events.len(), 2);
        for ev in &get_events {
            assert!(ev.success);
            assert_eq!(ev.context.kind_str(), "job_run");
            match &ev.context {
                AuditContext::JobRun { job_id, run_id } => {
                    assert_eq!(job_id, "job-1");
                    assert_eq!(run_id, "run-1");
                }
                _ => panic!("expected JobRun context"),
            }
        }
    }
}
