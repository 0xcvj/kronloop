use crate::log_writer::{Stream, TimestampingWriter};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

pub struct SpawnSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: BTreeMap<String, String>,
    pub log_path: PathBuf,
    pub timeout: Duration,
}

pub struct SpawnOutcome {
    pub exit_code: i32,
    pub timed_out: bool,
    pub duration_ms: i64,
}

pub async fn spawn_and_stream(spec: SpawnSpec) -> anyhow::Result<SpawnOutcome> {
    let start = std::time::Instant::now();
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(cwd) = &spec.cwd {
        cmd.current_dir(cwd);
    }
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }

    let mut child = cmd.spawn()?;
    let stdout = child.stdout.take().expect("piped");
    let stderr = child.stderr.take().expect("piped");
    let mut writer = TimestampingWriter::open(&spec.log_path).await?;
    let mut out_reader = BufReader::new(stdout).lines();
    let mut err_reader = BufReader::new(stderr).lines();

    let deadline = tokio::time::Instant::now() + spec.timeout;
    let mut timed_out = false;
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                timed_out = true;
                break;
            }
            line = out_reader.next_line() => match line? {
                Some(mut l) => { l.push('\n'); writer.write_line(l.as_bytes(), Stream::Stdout).await?; }
                None => {
                    while let Some(mut l) = err_reader.next_line().await? {
                        l.push('\n');
                        writer.write_line(l.as_bytes(), Stream::Stderr).await?;
                    }
                    break;
                }
            },
            line = err_reader.next_line() => match line? {
                Some(mut l) => { l.push('\n'); writer.write_line(l.as_bytes(), Stream::Stderr).await?; }
                None => {
                    while let Some(mut l) = out_reader.next_line().await? {
                        l.push('\n');
                        writer.write_line(l.as_bytes(), Stream::Stdout).await?;
                    }
                    break;
                }
            },
        }
    }

    let exit_code = if timed_out {
        crate::timeout::terminate_then_kill(&mut child, std::time::Duration::from_secs(10)).await;
        124
    } else {
        let status = child.wait().await?;
        status.code().unwrap_or(-1)
    };

    Ok(SpawnOutcome {
        exit_code,
        timed_out,
        duration_ms: start.elapsed().as_millis() as i64,
    })
}
