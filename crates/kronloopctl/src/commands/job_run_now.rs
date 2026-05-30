use crate::cli::JobRunNow;
use crate::commands::resolve::job_by_ident;
use crate::runtime::Runtime;
use std::process::{Command, Stdio};

pub async fn run(rt: &Runtime, args: JobRunNow) -> anyhow::Result<()> {
    let j = job_by_ident(&rt.repo, &args.ident).await?;
    let status = Command::new(&rt.runner_path)
        .args(["--job-id", &j.id])
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()?;
    if !status.success() {
        anyhow::bail!("relay-run exited with {}", status);
    }
    Ok(())
}
