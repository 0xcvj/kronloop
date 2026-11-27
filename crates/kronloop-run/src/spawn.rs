use crate::log_writer::{Stream, TimestampingWriter};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

pub struct SpawnSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: BTreeMap<String, String>,
    pub log_path: PathBuf,
    pub timeout: Duration,
    /// Opt in only for memory-enabled bot runs; plain jobs keep inherited
    /// stdin, group membership and their existing direct-child timeout policy.
    pub manage_process_group: bool,
    /// `clean` env mode: clear the child's inherited environment before
    /// applying `env`, so only the allowlist (Appendix H.3) reaches the CLI.
    pub clear_env: bool,
    pub stdin: Option<String>,
    pub on_spawn: Option<Box<dyn FnOnce(i32) + Send>>,
}

pub struct SpawnOutcome {
    pub exit_code: i32,
    pub timed_out: bool,
    pub duration_ms: i64,
}

pub async fn spawn_and_stream(spec: SpawnSpec) -> anyhow::Result<SpawnOutcome> {
    spawn_and_stream_masked(spec, Vec::new()).await
}

/// [`spawn_and_stream`], with `masks` (the secret values injected into the
/// child's env) written to the log as `***`.
pub async fn spawn_and_stream_masked(
    spec: SpawnSpec,
    masks: Vec<String>,
) -> anyhow::Result<SpawnOutcome> {
    let start = std::time::Instant::now();
    // Open the log and register signal listeners before creating the child.
    let mut writer = TimestampingWriter::open(&spec.log_path)
        .await?
        .with_masks(masks);
    #[cfg(unix)]
    if spec.manage_process_group {
        install_shutdown_handlers()?;
    }
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if spec.stdin.is_some() {
            Stdio::piped()
        } else if spec.manage_process_group {
            Stdio::null()
        } else {
            Stdio::inherit()
        })
        .kill_on_drop(true);
    #[cfg(unix)]
    if spec.manage_process_group {
        cmd.process_group(0);
    }
    if let Some(cwd) = &spec.cwd {
        cmd.current_dir(cwd);
    }
    if spec.clear_env {
        cmd.env_clear();
    }
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    #[cfg(windows)]
    let job = if spec.manage_process_group {
        // CREATE_SUSPENDED closes the spawn/assignment race for descendants.
        cmd.creation_flags(0x0000_0004);
        Some(crate::timeout::windows_job::Job::new()?)
    } else {
        None
    };
    let mut child = cmd.spawn()?;
    let pgid = child.id().expect("spawned child has pid") as i32;
    #[cfg(windows)]
    if let Some(job) = &job {
        if let Err(error) = job.assign_and_resume(&child) {
            let _ = child.kill().await;
            return Err(error.into());
        }
    }
    if let Some(on_spawn) = spec.on_spawn {
        on_spawn(pgid);
    }
    let input_task = spec.stdin.map(|input| {
        let mut stdin = child.stdin.take().expect("piped stdin");
        tokio::spawn(async move { stdin.write_all(input.as_bytes()).await })
    });
    let stdout = child.stdout.take().expect("piped");
    let stderr = child.stderr.take().expect("piped");
    let mut out_reader = BufReader::new(stdout).lines();
    let mut err_reader = BufReader::new(stderr).lines();
    let deadline = tokio::time::Instant::now() + spec.timeout;
    let mut out_open = true;
    let mut err_open = true;
    let result: anyhow::Result<(i32, bool)> = async {
        loop {
            tokio::select! {
                // Waiting for the child is independent of pipe EOF: a grandchild
                // may inherit a pipe, or the CLI may close its pipes then hang.
                status = child.wait() => break Ok((status?.code().unwrap_or(-1), false)),
                _ = tokio::time::sleep_until(deadline) => break Ok((124, true)),
                code = shutdown_signal(), if spec.manage_process_group => break Ok((code, false)),
                line = out_reader.next_line(), if out_open => match line? {
                    Some(mut l) => { l.push('\n'); writer.write_line(l.as_bytes(), Stream::Stdout).await?; }
                    None => out_open = false,
                },
                line = err_reader.next_line(), if err_open => match line? {
                    Some(mut l) => { l.push('\n'); writer.write_line(l.as_bytes(), Stream::Stderr).await?; }
                    None => err_open = false,
                },
            }
        }
    }.await;

    // All managed paths, including streaming/wait errors, pass through group
    // cleanup. Plain jobs retain the old direct-child termination policy.
    if spec.manage_process_group {
        #[cfg(unix)]
        crate::timeout::stop_group(pgid, Duration::from_secs(10)).await;
        #[cfg(windows)]
        if let Some(job) = &job {
            job.stop().await?;
        }
        // A signalling error or an unreapable child must not hold the locks
        // indefinitely after the bounded group stop has finished.
        let _ = tokio::time::timeout(crate::timeout::GROUP_KILL_WAIT, child.wait()).await;
    } else {
        if matches!(result, Ok((_, true))) {
            crate::timeout::terminate_then_kill(&mut child, Duration::from_secs(10)).await;
        } else if result.is_err() {
            let _ = child.kill().await;
        }
        let _ = child.wait().await;
    }
    if let Some(input_task) = input_task {
        input_task.abort();
        let _ = input_task.await;
    }
    let (exit_code, timed_out) = result?;
    // A daemon can escape the CLI group while retaining a pipe descriptor.
    // Drain buffered output from both streams, but never wait indefinitely for
    // that unrelated process to close them. The CLI's exit status is final.
    let drain = async {
        while out_open || err_open {
            tokio::select! {
                line = out_reader.next_line(), if out_open => match line? {
                    Some(mut line) => { line.push('\n'); writer.write_line(line.as_bytes(), Stream::Stdout).await?; }
                    None => out_open = false,
                },
                line = err_reader.next_line(), if err_open => match line? {
                    Some(mut line) => { line.push('\n'); writer.write_line(line.as_bytes(), Stream::Stderr).await?; }
                    None => err_open = false,
                },
            }
        }
        Ok::<(), std::io::Error>(())
    };
    if let Ok(result) = tokio::time::timeout(Duration::from_secs(1), drain).await {
        result?;
    }
    Ok(SpawnOutcome {
        exit_code,
        timed_out,
        duration_ms: start.elapsed().as_millis() as i64,
    })
}

#[cfg(unix)]
static SHUTDOWN_SIGNAL: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

#[cfg(unix)]
extern "C" fn record_shutdown(signal: i32) {
    // An atomic store is async-signal-safe; no allocation, locks or IO here.
    SHUTDOWN_SIGNAL.store(signal, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(unix)]
fn install_shutdown_handlers() -> anyhow::Result<()> {
    use nix::sys::signal::{sigaction, SaFlags, SigAction, SigHandler, SigSet, Signal};
    static INSTALLED: std::sync::OnceLock<Result<(), nix::errno::Errno>> =
        std::sync::OnceLock::new();
    let result = INSTALLED.get_or_init(|| {
        let action = SigAction::new(
            SigHandler::Handler(record_shutdown),
            SaFlags::SA_RESTART,
            SigSet::empty(),
        );
        // SAFETY: record_shutdown only performs a lock-free atomic store.
        unsafe {
            sigaction(Signal::SIGTERM, &action)?;
            sigaction(Signal::SIGINT, &action)?;
        }
        Ok(())
    });
    (*result).map_err(Into::into)
}

async fn shutdown_signal() -> i32 {
    #[cfg(unix)]
    loop {
        let signal = SHUTDOWN_SIGNAL.load(std::sync::atomic::Ordering::Relaxed);
        if signal != 0 {
            return 128 + signal;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    #[cfg(windows)]
    {
        let _ = tokio::signal::ctrl_c().await;
        130
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn shell_spec(tmp: &tempfile::TempDir, script: &str) -> SpawnSpec {
        SpawnSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: None,
            env: BTreeMap::new(),
            log_path: tmp.path().join("run.log"),
            timeout: Duration::from_millis(150),
            manage_process_group: true,
            clear_env: false,
            stdin: None,
            on_spawn: None,
        }
    }

    #[tokio::test]
    async fn closed_pipes_do_not_bypass_timeout() {
        let tmp = tempfile::tempdir().unwrap();
        let outcome = spawn_and_stream(shell_spec(&tmp, "exec 1>&- 2>&-; sleep 60"))
            .await
            .unwrap();
        assert_eq!(outcome.exit_code, 124);
        assert!(outcome.timed_out);
    }

    #[tokio::test]
    async fn stream_error_stops_group_before_return() {
        use std::sync::{
            atomic::{AtomicI32, Ordering},
            Arc,
        };
        let tmp = tempfile::tempdir().unwrap();
        let pgid = Arc::new(AtomicI32::new(0));
        let callback_pgid = Arc::clone(&pgid);
        let mut spec = shell_spec(&tmp, "printf '\\377\\n'; sleep 60");
        spec.on_spawn = Some(Box::new(move |id| {
            callback_pgid.store(id, Ordering::Relaxed)
        }));
        assert!(spawn_and_stream(spec).await.is_err());
        assert!(!crate::timeout::group_alive(pgid.load(Ordering::Relaxed)));
    }

    #[tokio::test]
    async fn post_exit_drain_preserves_buffered_stdout_and_stderr() {
        let tmp = tempfile::tempdir().unwrap();
        let mut spec = shell_spec(&tmp, "i=0; while [ \"$i\" -lt 256 ]; do printf 'stdout-%s\\n' \"$i\"; printf 'stderr-%s\\n' \"$i\" >&2; i=$((i + 1)); done");
        spec.timeout = Duration::from_secs(5);
        let outcome = spawn_and_stream(spec).await.unwrap();
        assert_eq!(outcome.exit_code, 0);
        let log = std::fs::read_to_string(tmp.path().join("run.log")).unwrap();
        for i in 0..256 {
            assert!(log.contains(&format!("stdout-{i}\n")));
            assert!(log.contains(&format!("stderr-{i}\n")));
        }
    }

    #[tokio::test]
    async fn injected_secret_printed_by_child_is_masked_in_log() {
        let tmp = tempfile::tempdir().unwrap();
        let mut spec = shell_spec(&tmp, "echo \"out $API_TOKEN\"; echo \"err $API_TOKEN\" >&2");
        spec.timeout = Duration::from_secs(5);
        spec.env
            .insert("API_TOKEN".into(), "sk-live-0123456789abcdef".into());
        let outcome = spawn_and_stream_masked(spec, vec!["sk-live-0123456789abcdef".into()])
            .await
            .unwrap();
        assert_eq!(outcome.exit_code, 0);
        let log = std::fs::read_to_string(tmp.path().join("run.log")).unwrap();
        assert!(!log.contains("sk-live-0123456789abcdef"), "{log}");
        assert!(log.contains("OUT out ***\n"), "{log}");
        assert!(log.contains("ERR err ***\n"), "{log}");
    }

    #[tokio::test]
    async fn stdin_is_written_and_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let mut spec = shell_spec(&tmp, "cat");
        spec.stdin = Some("the complete prompt\n".into());
        spec.timeout = Duration::from_secs(5);
        let outcome = spawn_and_stream(spec).await.unwrap();
        assert_eq!(outcome.exit_code, 0);
        assert!(std::fs::read_to_string(tmp.path().join("run.log"))
            .unwrap()
            .contains("the complete prompt"));
    }
}
