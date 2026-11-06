use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(name = "kronloopctl", about = "Kronloop CLI — manage scheduled jobs")]
pub struct Cli {
    /// Audit-log agent name (default: cli). Recorded in AuditContext::Cli.
    #[arg(long, global = true, default_value = "cli", env = "KRONLOOP_AGENT")]
    pub agent: String,

    /// Override the platform data dir. Defaults to the same dir Relay/Kronloop GUI uses.
    #[arg(long, global = true, env = "KRONLOOP_DATA_DIR")]
    pub data_dir: Option<PathBuf>,

    /// Emit JSON instead of human-readable output where supported.
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Cmd,
}

#[derive(Debug, Subcommand)]
pub enum Cmd {
    /// Kronbot identity management.
    Kronbot {
        #[command(subcommand)]
        cmd: KronbotCmd,
    },
    /// Job management.
    Job {
        #[command(subcommand)]
        action: JobCmd,
    },
    /// Repair drifted scheduler units (re-render with the current runner path)
    /// and backfill run rows for exec-layer failures the runner never recorded.
    Reconcile,
}

#[derive(Debug, Subcommand)]
pub enum JobCmd {
    Add(JobAdd),
    List(JobList),
    Get(JobGet),
    Update(JobUpdate),
    Delete(JobDelete),
    Enable(JobToggle),
    Disable(JobToggle),
    RunNow(JobRunNow),
}

#[derive(Debug, clap::Args)]
pub struct JobAdd {
    #[arg(long)]
    pub name: String,
    #[arg(long)]
    pub cron: String,
    /// Path to the prompt body file. Use `-` for stdin.
    #[arg(long)]
    pub prompt_file: PathBuf,
    #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
    pub enabled: bool,
    /// Fire once and auto-disable. Sets post_run_hook to call `job disable`.
    #[arg(long)]
    pub once: bool,
    #[arg(long)]
    pub model: Option<String>,
    #[arg(long)]
    pub cwd: Option<PathBuf>,
    #[arg(long = "allowed-tool")]
    pub allowed_tool: Vec<String>,
    #[arg(long)]
    pub timeout_sec: Option<i64>,
}

#[derive(Debug, clap::Args)]
pub struct JobList {
    #[arg(long)]
    pub enabled_only: bool,
}

#[derive(Debug, clap::Args)]
pub struct JobGet {
    /// Job id or name.
    pub ident: String,
}

#[derive(Debug, clap::Args)]
pub struct JobUpdate {
    /// Kronbot slug, or `none` to clear the assignment.
    #[arg(long)]
    pub kronbot: Option<String>,
    pub ident: String,
    #[arg(long)]
    pub name: Option<String>,
    #[arg(long)]
    pub cron: Option<String>,
    #[arg(long)]
    pub prompt_file: Option<PathBuf>,
    #[arg(long)]
    pub model: Option<String>,
    #[arg(long)]
    pub cwd: Option<PathBuf>,
    #[arg(long)]
    pub timeout_sec: Option<i64>,
}

#[derive(Debug, clap::Args)]
pub struct JobDelete {
    pub ident: String,
    #[arg(long, short)]
    pub yes: bool,
}

#[derive(Debug, clap::Args)]
pub struct JobToggle {
    pub ident: String,
}

#[derive(Debug, clap::Args)]
pub struct JobRunNow {
    pub ident: String,
}

#[derive(Debug, Subcommand)]
pub enum KronbotCmd {
    Memory(KronbotMemory),
    List,
    Show { slug: String },
    Create(KronbotCreate),
    Delete { slug: String },
}

#[derive(Debug, clap::Args)]
pub struct KronbotCreate {
    #[arg(long)]
    pub name: String,
    #[arg(long, default_value = "")]
    pub role: String,
    #[arg(long)]
    pub instructions_file: Option<PathBuf>,
    #[arg(long)]
    pub model: Option<String>,
}

#[derive(Debug, clap::Args)]
pub struct KronbotMemory {
    pub slug: String,
    #[arg(long, conflicts_with = "revert")]
    pub revisions: bool,
    #[arg(long)]
    pub revert: Option<String>,
}
