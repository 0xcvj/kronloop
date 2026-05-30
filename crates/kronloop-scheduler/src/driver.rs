use anyhow::Result;
use kronloop_core::job::Job;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledEntry {
    pub job_uuid: String,
    pub name: String,
    pub cron: String,
}

pub trait SchedulerDriver: Send + Sync {
    fn install(&self, job: &Job, runner_path: &Path) -> Result<()>;
    fn uninstall(&self, job_uuid: &str) -> Result<()>;
    fn list(&self) -> Result<Vec<InstalledEntry>>;
    fn is_installed(&self, job_uuid: &str) -> Result<bool> {
        Ok(self.list()?.iter().any(|e| e.job_uuid == job_uuid))
    }
}

/// Abstraction over `std::process::Command` so tests can supply fake output.
pub trait CommandRunner: Send + Sync {
    fn run(&self, program: &str, args: &[&str], stdin: Option<&str>) -> Result<CmdOutput>;
}

#[derive(Debug, Clone)]
pub struct CmdOutput {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
}

pub struct RealCommandRunner;
impl CommandRunner for RealCommandRunner {
    fn run(&self, program: &str, args: &[&str], stdin: Option<&str>) -> Result<CmdOutput> {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let mut cmd = Command::new(program);
        cmd.args(args);
        if stdin.is_some() {
            cmd.stdin(Stdio::piped());
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn()?;
        if let Some(s) = stdin {
            child.stdin.as_mut().unwrap().write_all(s.as_bytes())?;
        }
        let out = child.wait_with_output()?;
        Ok(CmdOutput {
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            code: out.status.code().unwrap_or(-1),
        })
    }
}
