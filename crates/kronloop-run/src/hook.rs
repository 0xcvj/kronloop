// crates/kronloop-run/src/hook.rs
//
// Best-effort post-run hook invocation. Hook problems must NEVER mutate
// runs.exit_code — that field is owned exclusively by the claude process.

use crate::log_writer::{Stream, TimestampingWriter};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

const HOOK_TIMEOUT: Duration = Duration::from_secs(30);
const HOOK_KILL_GRACE: Duration = Duration::from_secs(10);

/// Run the post-run hook. Errors are logged into the run log and swallowed.
///
/// `env_extras` are layered on top of the inherited process env so the hook
/// sees the same job-level overrides (NTFY_TOPIC, etc.) as the claude run did.
/// `masks` are the run's secret values: every line the hook writes to the run
/// log goes through the same masking as the CLI's output.
pub async fn run(
    hook: &Path,
    job_name: &str,
    rc: i32,
    log_path: &Path,
    duration_sec: u64,
    env_extras: &BTreeMap<String, String>,
    masks: &[String],
) {
    if !hook.exists() {
        append(log_path, &format!("hook not found: {}\n", hook.display())).await;
        return;
    }

    let mut cmd = Command::new(hook);
    cmd.arg(job_name)
        .arg(rc.to_string())
        .arg(log_path)
        .arg(duration_sec.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .kill_on_drop(true);
    for (k, v) in env_extras {
        cmd.env(k, v);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            append(log_path, &format!("hook spawn failed: {e}\n")).await;
            return;
        }
    };

    let stdout = child.stdout.take().expect("piped");
    let stderr = child.stderr.take().expect("piped");
    let mut out_reader = BufReader::new(stdout).lines();
    let mut err_reader = BufReader::new(stderr).lines();

    let writer_path = log_path.to_path_buf();
    let masks = masks.to_vec();
    let stream_task = tokio::spawn(async move {
        let mut writer = match TimestampingWriter::open(&writer_path).await {
            Ok(w) => w.with_masks(masks),
            Err(_) => return,
        };
        loop {
            tokio::select! {
                line = out_reader.next_line() => match line {
                    Ok(Some(mut l)) => { l.push('\n'); let _ = writer.write_line(l.as_bytes(), Stream::Stdout).await; }
                    _ => break,
                },
                line = err_reader.next_line() => match line {
                    Ok(Some(mut l)) => { l.push('\n'); let _ = writer.write_line(l.as_bytes(), Stream::Stderr).await; }
                    _ => break,
                },
            }
        }
        // Drain any remaining lines after one stream closes.
        while let Ok(Some(mut l)) = out_reader.next_line().await {
            l.push('\n');
            let _ = writer.write_line(l.as_bytes(), Stream::Stdout).await;
        }
        while let Ok(Some(mut l)) = err_reader.next_line().await {
            l.push('\n');
            let _ = writer.write_line(l.as_bytes(), Stream::Stderr).await;
        }
    });

    let wait_result = tokio::time::timeout(HOOK_TIMEOUT, child.wait()).await;

    // In the timeout branch, child must be terminated before awaiting stream_task — otherwise the readers won't hit EOF.
    match wait_result {
        Ok(Ok(status)) => {
            let _ = stream_task.await;
            let code = status.code().unwrap_or(-1);
            if code != 0 {
                append(log_path, &format!("hook exited rc={code}\n")).await;
            }
        }
        Ok(Err(e)) => {
            let _ = stream_task.await;
            append(log_path, &format!("hook wait error: {e}\n")).await;
        }
        Err(_) => {
            crate::timeout::terminate_then_kill(&mut child, HOOK_KILL_GRACE).await;
            // Abort the stream task: a misbehaving hook may have spawned children
            // (e.g. `sleep`) that inherit our pipe FDs. Without abort, the readers
            // never hit EOF and stream_task.await blocks for the orphan's lifetime.
            stream_task.abort();
            let _ = stream_task.await;
            append(log_path, "hook timed out\n").await;
        }
    }
}

async fn append(log_path: &Path, msg: &str) {
    if let Ok(mut writer) = TimestampingWriter::open(log_path).await {
        let _ = writer.write_line(msg.as_bytes(), Stream::Kronloop).await;
    }
}
