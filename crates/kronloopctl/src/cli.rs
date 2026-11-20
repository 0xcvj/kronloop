use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "kronloopctl",
    version,
    about = "Kronloop CLI: manage scheduled agent CLI jobs and Kronbots",
    long_about = "Kronloop CLI: manage scheduled agent CLI jobs and Kronbots.\n\n\
Works on the same database and OS scheduler as the Kronloop app, so anything \
you change here shows up in the app and fires on schedule without opening it.",
    after_help = "Run `kronloopctl <command> --help` for details and examples, e.g. `kronloopctl kronbot --help`."
)]
pub struct Cli {
    /// Audit-log agent name (default: cli). Recorded in AuditContext::Cli.
    #[arg(long, global = true, default_value = "cli", env = "KRONLOOP_AGENT")]
    pub agent: String,

    /// Override the data dir. Defaults to the same dir the Kronloop app uses.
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
    /// Manage Kronbots: named agent workers with instructions and memory.
    #[command(
        long_about = "Manage Kronbots.\n\n\
A Kronbot is a named agent worker: instructions, a working style, default \
settings (model, tools, secrets) and a long-term memory. Assign jobs to it with \
`kronloopctl job update <job> --kronbot <slug>`; those jobs then run as the bot, \
read its memory first, and may update it. Every memory change is a revision you \
can list and revert. Jobs without a Kronbot run exactly as before.",
        after_help = "Examples:\n  \
kronloopctl kronbot create --name \"Threads Writer\" --role \"Drafts posts\" --instructions-file writer.md\n  \
kronloopctl job update daily-threads --kronbot threads-writer\n  \
kronloopctl kronbot memory threads-writer --revisions"
    )]
    Kronbot {
        #[command(subcommand)]
        cmd: KronbotCmd,
    },
    /// Manage scheduled jobs: list, add, update, enable/disable, run now, delete.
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

/// Runtime flags shared by jobs and Kronbots.
#[derive(Debug, Default, clap::Args)]
pub struct RuntimeArgs {
    /// Agent CLI: claude (default), codex or gemini. A job can override its Kronbot.
    #[arg(long, value_parser = ["claude", "codex", "gemini"])]
    pub runtime: Option<String>,
    /// Codex profile from ~/.codex/config.toml, or `none` to clear it.
    #[arg(long, value_name = "NAME|none")]
    pub codex_profile: Option<String>,
    /// Run a local model through Codex, or `none` to clear it.
    #[arg(long, value_parser = ["ollama", "lmstudio", "none"])]
    pub local_provider: Option<String>,
}

#[derive(Debug, clap::Args)]
pub struct JobAdd {
    #[command(flatten)]
    pub runtime: RuntimeArgs,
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
    /// Include system jobs (consolidation and due-check) that are hidden by default.
    #[arg(long)]
    pub all: bool,
}

#[derive(Debug, clap::Args)]
pub struct JobGet {
    /// Job id or name.
    pub ident: String,
}

#[derive(Debug, clap::Args)]
pub struct JobUpdate {
    #[command(flatten)]
    pub runtime: RuntimeArgs,
    /// Assign this job to a Kronbot (its slug), or `none` to make it a plain job again.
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
    /// Child-process environment: `inherit` the host env, or a `clean` allowlist.
    #[arg(long, value_parser = ["inherit", "clean"])]
    pub env_mode: Option<String>,
    /// Memory access for a Kronbot job: `write` (default) or `read` (read-only; takes a shared lock).
    #[arg(long, value_parser = ["write", "read"])]
    pub memory_access: Option<String>,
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
    /// List Kronbots (slug, name, role).
    List,
    /// Show one Kronbot's full profile and defaults.
    Show {
        /// Kronbot slug (from `kronbot list`) or id.
        slug: String,
        /// List identity revisions (name/role/instructions/working-style history), newest first.
        #[arg(long)]
        identity_revisions: bool,
    },
    /// Create a Kronbot.
    Create(KronbotCreate),
    /// Change a Kronbot's profile or defaults. Only the flags you pass change.
    Update(KronbotUpdate),
    /// Delete a Kronbot. Its jobs keep running as plain jobs; its memory folder is kept.
    Delete {
        /// Kronbot slug (from `kronbot list`) or id.
        slug: String,
    },
    /// Print a Kronbot's memory, or list/revert/replace it, or show its run history.
    Memory(KronbotMemory),
}

/// Settings shared by `create` and `update`. For `update`, `none` clears a value.
#[derive(Debug, clap::Args)]
pub struct KronbotSettings {
    #[command(flatten)]
    pub runtime: RuntimeArgs,
    /// Markdown file with how the bot should work (tone, format); `-` reads stdin.
    #[arg(long, value_name = "PATH")]
    pub working_style_file: Option<PathBuf>,
    /// Default allowed tools for its jobs, comma-separated (e.g. `Read,Bash`), or `none`. A job's own tools win.
    #[arg(long, value_name = "A,B")]
    pub tools: Option<String>,
    /// Keyring secret names its jobs get, comma-separated, or `none`. Names only, never values.
    #[arg(long, value_name = "NAME,NAME")]
    pub secrets: Option<String>,
    /// Working directory for chats with the bot, or `none`. Jobs keep their own cwd.
    #[arg(long, value_name = "DIR")]
    pub cwd: Option<String>,
    /// Turn long-term memory on or off (default: on).
    #[arg(long, value_parser = ["on", "off"])]
    pub memory: Option<String>,
    /// Size budget for MEMORY.md in characters, 500–20000 (default: 4000). Over budget is flagged, never cut.
    #[arg(long, value_name = "CHARS")]
    pub memory_limit: Option<i64>,
}

#[derive(Debug, clap::Args)]
#[command(after_help = "Examples:\n  \
kronloopctl kronbot create --name \"Threads Writer\" --role \"Drafts daily posts\" \\\n      \
--instructions-file writer.md --model sonnet --tools Read,Write\n  \
echo \"Sort my inbox notes into the right log.\" | kronloopctl kronbot create --name \"Inbox Triage\" --instructions-file -")]
pub struct KronbotCreate {
    /// Display name. The slug (used in other commands) is derived from it, e.g. "Threads Writer" → threads-writer.
    #[arg(long)]
    pub name: String,
    /// One-line description of what the bot is for.
    #[arg(long, default_value = "")]
    pub role: String,
    /// Markdown file with the bot's instructions (its system prompt); `-` reads stdin.
    #[arg(long, value_name = "PATH")]
    pub instructions_file: Option<PathBuf>,
    /// Default runtime model for its jobs (e.g. `sonnet`, `opus`). A job's own model wins.
    #[arg(long)]
    pub model: Option<String>,
    #[command(flatten)]
    pub settings: KronbotSettings,
}

#[derive(Debug, clap::Args)]
#[command(after_help = "Examples:\n  \
kronloopctl kronbot update threads-writer --instructions-file writer-v2.md\n  \
kronloopctl kronbot update threads-writer --model none --memory-limit 6000")]
pub struct KronbotUpdate {
    /// Kronbot slug (from `kronbot list`) or id.
    pub slug: String,
    /// New display name (the slug stays the same).
    #[arg(long)]
    pub name: Option<String>,
    /// New one-line description.
    #[arg(long)]
    pub role: Option<String>,
    /// Replace the instructions with this markdown file; `-` reads stdin.
    #[arg(long, value_name = "PATH")]
    pub instructions_file: Option<PathBuf>,
    /// Default runtime model, or `none` to clear it.
    #[arg(long)]
    pub model: Option<String>,
    #[command(flatten)]
    pub settings: KronbotSettings,
}

#[derive(Debug, clap::Args)]
#[command(group(clap::ArgGroup::new("memory_action").args(["revisions", "revert", "set_file", "history"]).multiple(false)))]
#[command(
    long_about = "Print a Kronbot's memory (MEMORY.md), or work with its revisions.\n\n\
With no flag it prints MEMORY.md. Pass at most one of the flags below. Every \
change (by a run, by hand, or a revert) is stored as a revision with a diff.",
    after_help = "Examples:\n  \
kronloopctl kronbot memory threads-writer\n  \
kronloopctl kronbot memory threads-writer --revisions\n  \
kronloopctl kronbot memory threads-writer --revert <REV_ID>\n  \
kronloopctl kronbot memory threads-writer --set-file notes.md"
)]
pub struct KronbotMemory {
    /// Kronbot slug (from `kronbot list`) or id.
    pub slug: String,
    /// List memory revisions, newest first: id, source (run/manual/revert), time, over-budget flag.
    #[arg(long)]
    pub revisions: bool,
    /// Restore MEMORY.md to how it was before this revision. Later changes are undone too; the revert itself is recorded.
    #[arg(long, value_name = "REV_ID")]
    pub revert: Option<String>,
    /// Replace MEMORY.md with this file (`-` reads stdin). Recorded as a manual revision.
    #[arg(long, value_name = "PATH")]
    pub set_file: Option<PathBuf>,
    /// Print HISTORY.md: one line per run (date, job, exit code, duration), newest first.
    #[arg(long)]
    pub history: bool,
}
