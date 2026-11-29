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
    after_help = "Run `kronloopctl <command> --help` for details and examples, e.g. `kronloopctl kronbot --help`.\n\n\
Exit codes:\n  \
0   success\n  \
1   doctor/setup: a check failed; import: something was skipped; export: something was left out; memory health: a bot at level Warn\n  \
2   runtime error (database, file, scheduler, job not found, `job run-now` when the runner fails)\n  \
3   memory health: a bot at level Error\n  \
64  usage error (an unknown flag or missing argument, a bad value such as a cron line, a missing --yes, a change refused inside a run, no --json output)\n\
The runner (kronloop-run) exits 5 when a run of the same job is still going."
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
    /// Kronbot memory (layout 2): show, edit, review, upgrade, quarantine, restore, health.
    #[command(
        long_about = "Kronbot memory (layout 2).\n\n\
A layout 2 bot keeps its memory as small files (playbook, skills, projects, \
decisions, facts, people) plus notes and proposals. Every change is a revision \
you can list, trust or revert. Owner writes here take the bot's lock; while a \
run holds it the command waits up to 30 seconds, then gives up with the reason. \
None of the write commands work from inside a run.",
        after_help = "Examples:\n  \
kronloopctl memory upgrade --bot threads-writer\n  \
kronloopctl memory show --bot threads-writer --context --job daily-threads\n  \
kronloopctl memory edit --bot threads-writer skills/hooks.md --set-file hooks.md\n  \
kronloopctl memory proposals --bot threads-writer --approve <ID>\n  \
kronloopctl memory health"
    )]
    Memory {
        #[command(subcommand)]
        cmd: MemoryCmd,
    },
    /// Manage scheduled jobs: list, add, update, enable/disable, run now, delete.
    Job {
        #[command(subcommand)]
        action: JobCmd,
    },
    /// Repair drifted scheduler units (re-render with the current runner path)
    /// and backfill run rows for exec-layer failures the runner never recorded.
    Reconcile,
    /// First run on a desktop or a server: choose where secrets are kept,
    /// then check everything (`doctor`).
    #[command(
        long_about = "First run on a desktop or a server.\n\n\
Choose where job secrets are kept (the system keyring, or a secrets file for \
servers nobody logs into), learn how to keep Claude Code logged in for \
unattended runs, then run `doctor`. Running it again is safe: it shows the \
current store and asks before changing it. Without a terminal it needs \
--secrets (and --yes to change the store). It exits like `doctor`: 1 when a \
check fails.",
        after_help = "Examples:\n  \
kronloopctl setup\n  \
kronloopctl setup --secrets file --move --yes"
    )]
    Setup(SetupArgs),
    /// Check everything a scheduled job needs. Read-only; exit 1 when a check fails.
    #[command(
        long_about = "Check everything a scheduled job needs.\n\n\
One line per check (ok, info, warn, fail); every problem comes with the \
command that fixes it. Claude Code is checked the way scheduled jobs see it: \
with the scheduler's PATH and HOME only, not your shell's environment. Doctor \
never changes anything. Exit 0 when nothing fails, 1 when something does.",
        after_help = "Examples:\n  \
kronloopctl doctor\n  \
kronloopctl doctor --json"
    )]
    Doctor,
    /// Remove Kronloop's scheduler units and timers; the data folder stays unless --delete-data.
    #[command(
        long_about = "Remove Kronloop's scheduler units and timers for your user.\n\n\
Every Kronloop timer and service is stopped and removed through the scheduler. \
Enabled jobs are switched off in the database, so nothing claims to be \
scheduled; their settings and history stay. The data folder is kept unless \
--delete-data, which asks you to type `delete` on a terminal (without one it \
needs --yes). It prints the command that removes the program itself. Refused \
inside a run.",
        after_help = "Examples:\n  \
kronloopctl uninstall\n  \
kronloopctl uninstall --yes\n  \
kronloopctl uninstall --delete-data --yes"
    )]
    Uninstall(UninstallArgs),
    /// "Full access, ask first": answer held actions and manage the rules.
    #[command(
        long_about = "Full access, ask first.\n\n\
A job with ask first on runs Claude Code with full access; actions that match \
a rule (delete folders, push to git, …) wait here until you allow or deny them. \
Allowing, denying, running again and rule changes don't work from inside a run.",
        after_help = "Examples:\n  \
kronloopctl ask list\n  \
kronloopctl ask allow <ID>\n  \
kronloopctl ask rules --add-pattern \"terraform apply\"\n  \
kronloopctl ask again <ID>"
    )]
    Ask {
        #[command(subcommand)]
        cmd: AskCmd,
    },
    /// Job secrets: list names, set, delete, and choose the store.
    #[command(
        long_about = "Job secrets.\n\n\
Secrets live in the system keyring (desktop; unlocked when you log in) or in \
a secrets file in the data folder (servers nobody logs into; mode 0600, only \
your user can read it). The store is a setting: `secret backend` shows or \
changes it. Values are never printed and never taken from the command line: \
`secret set` reads stdin, or asks with a hidden prompt on a terminal. Set, \
delete and backend changes don't work from inside a run.",
        after_help = "Examples:\n  \
kronloopctl secret list\n  \
kronloopctl secret set GITHUB_TOKEN < token.txt\n  \
kronloopctl secret delete GITHUB_TOKEN --yes\n  \
kronloopctl secret backend file --move --yes"
    )]
    Secret {
        #[command(subcommand)]
        cmd: SecretCmd,
    },
    /// Write jobs (and the Kronbots they use) to a file, to import on another machine.
    #[command(
        long_about = "Write jobs and their Kronbots to a JSON file (mode 0600).\n\n\
The file holds each job's settings and prompt, and each Kronbot's settings, \
instructions, working style and current memory. It never holds secret values: \
env values whose name is a secret are left out and listed. Kronbots on layout 2 \
memory can't be moved yet; they and their jobs are left out and listed.",
        after_help = "Examples:\n  \
kronloopctl export -o jobs.json\n  \
kronloopctl export -o one.json --job metrics-daily\n  \
kronloopctl export -o enabled.json --enabled-only"
    )]
    Export(ExportArgs),
    /// Import jobs and Kronbots from an `export` file. Jobs arrive disabled.
    #[command(
        long_about = "Import jobs and Kronbots from a file written by `kronloopctl export`.\n\n\
Jobs arrive disabled (unless --enable), so nothing runs on two machines at \
once. A name or slug that already exists here is skipped, never overwritten. \
Paths are not rewritten. A checklist follows: missing secrets, paths that \
don't exist here, and what isn't copied. Exit code 0 = everything imported, \
1 = something was skipped.",
        after_help = "Examples:\n  \
kronloopctl import jobs.json --dry-run\n  \
kronloopctl import jobs.json"
    )]
    Import(ImportArgs),
    /// Recent runs, newest first; `runs prune` deletes old run logs.
    #[command(
        long_about = "Recent runs, newest first: id, job, trigger, start, duration, exit code \
and status.\n\n\
Run logs older than `runs retention` days (default 90; 0 = forever) are deleted \
at the end of each run of their job, and by `runs prune`. The newest 20 runs of \
each job always keep their logs, and run rows always stay.",
        after_help = "Examples:\n  \
kronloopctl runs\n  \
kronloopctl runs --job metrics-daily --limit 5\n  \
kronloopctl runs prune --dry-run\n  \
kronloopctl runs retention 30"
    )]
    Runs(crate::commands::runs::RunsArgs),
    /// Print a run's log (already masked). No follow mode.
    #[command(after_help = "Examples:\n  \
kronloopctl logs <RUN_ID>\n  \
kronloopctl logs --job metrics-daily --tail 50")]
    Logs(crate::commands::runs::LogsArgs),
    /// Where failure alerts go: a webhook (ntfy, chat), desktop notifications, or none.
    #[command(
        long_about = "Where failure alerts go.\n\n\
A job run that fails (non-zero exit, timeout, deferred for a locked secret \
store, refused) sends one alert; a run that succeeds never does. `webhook` \
POSTs plain text (works with ntfy and most chat webhooks); its URL is kept as \
the secret KRONLOOP_ALERT_URL in the secret store, never in settings, and is \
never printed. A failed alert is written to the run log and never fails the run. \
Changes don't work from inside a run.",
        after_help = "Examples:\n  \
echo https://ntfy.sh/<your-topic> | kronloopctl alerts set webhook\n  \
kronloopctl alerts test\n  \
kronloopctl alerts show\n  \
kronloopctl alerts set none"
    )]
    Alerts {
        #[command(subcommand)]
        cmd: crate::commands::alerts::AlertsCmd,
    },
}

#[derive(Debug, clap::Args)]
pub struct ExportArgs {
    /// The file to write.
    #[arg(short = 'o', long = "output", value_name = "FILE")]
    pub output: PathBuf,
    /// Export only this job (name or id); repeatable. None = every job.
    #[arg(long = "job", value_name = "NAME")]
    pub jobs: Vec<String>,
    /// Also export this Kronbot (slug); repeatable. A job's Kronbot is always added.
    #[arg(long = "kronbot", value_name = "SLUG")]
    pub kronbots: Vec<String>,
    /// Only jobs that are enabled.
    #[arg(long)]
    pub enabled_only: bool,
    /// Overwrite the file if it exists.
    #[arg(long)]
    pub force: bool,
}

#[derive(Debug, clap::Args)]
pub struct ImportArgs {
    /// The file written by `kronloopctl export`.
    pub file: PathBuf,
    /// Print the checklist and change nothing.
    #[arg(long)]
    pub dry_run: bool,
    /// Enable the imported jobs (default: they arrive disabled).
    #[arg(long)]
    pub enable: bool,
}

#[derive(Debug, Subcommand)]
pub enum SecretCmd {
    /// Known secret names and whether each is set in the store in use
    /// ("set", "missing", "store locked"). Never values.
    List,
    /// Set a secret. The value comes from stdin, or a hidden prompt on a
    /// terminal; never from the command line. An empty value is refused.
    Set {
        /// Secret name, e.g. GITHUB_TOKEN.
        name: String,
    },
    /// Delete a secret from the store in use and forget its name.
    Delete {
        /// Secret name.
        name: String,
        /// Don't ask (needed when stdin is not a terminal).
        #[arg(long, short)]
        yes: bool,
    },
    /// Move secret values out of a job's environment (`jobs.env`) into the
    /// store in use; the job then gets them as secrets. Never prints values.
    #[command(
        long_about = "Move secret values out of a job's environment into the store in use.\n\n\
For every env key whose name is a secret (the job's secrets, its Kronbot's \
default secrets, or a known secret name) and that holds a value: the value \
is written to the store, the key is removed from the job's environment and \
added to the job's secrets. When the store already holds a different value \
for that name, the key is left where it is. A job whose store write fails is \
left unchanged. Doesn't work from inside a run.",
        after_help = "Examples:\n  \
kronloopctl secret adopt metrics-daily\n  \
kronloopctl secret adopt --all --yes"
    )]
    Adopt {
        /// The job (name or id).
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        job: Option<String>,
        /// Every job.
        #[arg(long)]
        all: bool,
        /// Don't ask (needed when stdin is not a terminal).
        #[arg(long, short)]
        yes: bool,
    },
    /// Show the store in use, or switch it (`keyring` or `file`).
    Backend {
        /// The store to switch to; none = print the store in use.
        #[arg(value_parser = ["keyring", "file"])]
        store: Option<String>,
        /// Copy every known secret from the old store to the new one.
        /// Nothing is deleted from the old store.
        #[arg(long = "move")]
        move_secrets: bool,
        /// Don't ask (needed when stdin is not a terminal).
        #[arg(long, short)]
        yes: bool,
    },
}

#[derive(Debug, clap::Args)]
pub struct SetupArgs {
    /// Where to keep job secrets; without it, setup asks on a terminal.
    #[arg(long, value_parser = ["keyring", "file"])]
    pub secrets: Option<String>,
    /// Copy every known secret to the new store when the store changes.
    #[arg(long = "move")]
    pub move_secrets: bool,
    /// Don't ask before changing the store (needed without a terminal).
    #[arg(long, short)]
    pub yes: bool,
}

#[derive(Debug, clap::Args)]
pub struct UninstallArgs {
    /// Also delete the data folder (jobs, prompts, run logs, Kronbots, the secrets file).
    #[arg(long)]
    pub delete_data: bool,
    /// Don't ask before removing the units (needed without a terminal).
    #[arg(long, short)]
    pub yes: bool,
}

#[derive(Debug, Subcommand)]
pub enum AskCmd {
    /// Requests waiting for an answer, newest first (times in device time).
    List,
    /// Allow a waiting request once.
    Allow {
        /// Request id (from `ask list`).
        id: String,
    },
    /// Deny a waiting request.
    Deny {
        /// Request id (from `ask list`).
        id: String,
    },
    /// List the rules; with a flag, change them first.
    Rules(AskRules),
    /// Run the request's job again now and allow that exact action once
    /// (only for a request that was refused or timed out).
    Again {
        /// Request id (from the run's log or `--json` output).
        id: String,
    },
}

#[derive(Debug, clap::Args)]
pub struct AskRules {
    /// Turn a rule on (key from `ask rules`).
    #[arg(long, value_name = "KEY")]
    pub enable: Option<String>,
    /// Turn a rule off (key from `ask rules`).
    #[arg(long, value_name = "KEY")]
    pub disable: Option<String>,
    /// Add an own rule: a command prefix such as `terraform apply`.
    #[arg(long, value_name = "TEXT")]
    pub add_pattern: Option<String>,
    /// Remove an own rule (`custom:…`); built-in rules can only be turned off.
    #[arg(long, value_name = "KEY")]
    pub remove: Option<String>,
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
    /// Agent CLI: claude (Claude Code, the default). A job can override its
    /// Kronbot; `inherit` clears a job's own choice so it runs like its Kronbot.
    #[arg(long, value_parser = runtime_values())]
    pub runtime: Option<String>,
    /// Codex profile from ~/.codex/config.toml, or `none` to clear it.
    #[cfg(feature = "codex")]
    #[arg(long, value_name = "NAME|none")]
    pub codex_profile: Option<String>,
    /// Run Claude Code on a local model through Ollama (`--model` names it),
    /// or `none` for the subscription.
    #[arg(long, value_parser = local_provider_values())]
    pub local_provider: Option<String>,
}

/// `--runtime` values. `codex` (without the `codex` feature) and `gemini` are
/// accepted but hidden, so they get Kronloop's own message, not clap's.
fn runtime_values() -> clap::builder::PossibleValuesParser {
    use clap::builder::PossibleValue;
    clap::builder::PossibleValuesParser::new([
        PossibleValue::new("claude"),
        PossibleValue::new("codex").hide(!cfg!(feature = "codex")),
        PossibleValue::new("gemini").hide(true),
        PossibleValue::new("inherit"),
    ])
}

/// `--local-provider` values; `lmstudio` is hidden unless Codex is built in.
fn local_provider_values() -> clap::builder::PossibleValuesParser {
    use clap::builder::PossibleValue;
    clap::builder::PossibleValuesParser::new([
        PossibleValue::new("ollama"),
        PossibleValue::new("lmstudio").hide(!cfg!(feature = "codex")),
        PossibleValue::new("none"),
    ])
}

impl RuntimeArgs {
    /// Whether any runtime flag was given.
    pub fn any(&self) -> bool {
        self.runtime.is_some() || self.local_provider.is_some() || self.codex_profile().is_some()
    }

    /// `--codex-profile` (always `None` without the `codex` feature).
    pub fn codex_profile(&self) -> Option<&str> {
        #[cfg(feature = "codex")]
        {
            self.codex_profile.as_deref()
        }
        #[cfg(not(feature = "codex"))]
        {
            None
        }
    }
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
    /// Same as `--permissions`: `on` = `full` (a boxed job stays boxed), `off` = `tools`.
    #[arg(long, value_parser = ["on", "off"])]
    pub ask_first: Option<String>,
    /// What the job may do: `boxed` (Boxed, ask first), `full` (Full access,
    /// ask first), `tools` (Tool list) or `skip` (Skip all checks).
    /// Boxed and Full access need Claude Code.
    #[arg(long, value_parser = ["boxed", "full", "tools", "skip"], conflicts_with = "ask_first")]
    pub permissions: Option<String>,
    /// Folders a boxed job may change besides its working folder: full paths,
    /// comma-separated, or `none` to clear the list.
    #[arg(long, value_delimiter = ',')]
    pub folders: Option<Vec<String>>,
    /// Secret names the job gets as environment variables, comma-separated
    /// (e.g. `GITHUB_TOKEN,NTFY_TOPIC`), or `none` to clear the list. Names
    /// only; set the values with `kronloopctl secret set`.
    #[arg(long, value_name = "NAME,NAME|none")]
    pub secrets: Option<String>,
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
    /// Same as `--permissions`: `on` = `full` (a boxed job stays boxed), `off` = `tools`.
    #[arg(long, value_parser = ["on", "off"])]
    pub ask_first: Option<String>,
    /// What the job may do: `boxed` (Boxed, ask first), `full` (Full access,
    /// ask first), `tools` (Tool list) or `skip` (Skip all checks).
    /// Boxed and Full access need Claude Code.
    #[arg(long, value_parser = ["boxed", "full", "tools", "skip"], conflicts_with = "ask_first")]
    pub permissions: Option<String>,
    /// Folders a boxed job may change besides its working folder: full paths,
    /// comma-separated, or `none` to clear the list.
    #[arg(long, value_delimiter = ',')]
    pub folders: Option<Vec<String>>,
    /// Secret names the job gets as environment variables, comma-separated
    /// (e.g. `GITHUB_TOKEN,NTFY_TOPIC`), or `none` to clear the list. Names
    /// only; set the values with `kronloopctl secret set`.
    #[arg(long, value_name = "NAME,NAME|none")]
    pub secrets: Option<String>,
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
    /// Memory edits by the bot (default: standard). `standard`: skill and playbook edits go live,
    /// held when the instruction check fires or the run read web content. `strict`: skill,
    /// playbook and instruction edits wait for your review.
    #[arg(long, value_parser = ["standard", "strict"])]
    pub trust_policy: Option<String>,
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
kronloopctl kronbot update threads-writer --model none --memory-limit 6000\n  \
kronloopctl kronbot update threads-writer --trust-policy strict")]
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

#[derive(Debug, Subcommand)]
pub enum MemoryCmd {
    /// Print a bot's memory: its entries, one entry, the folder tree, or what the next run loads.
    Show(MemShow),
    /// List what one entry links to and what links to it.
    Related(MemRelated),
    /// Replace one knowledge file as the owner (owner revision; refused over the per-file limit).
    Edit(MemEdit),
    /// List a bot's notes, newest first (all, pending, in conflict or quarantined).
    Notes(MemNotes),
    /// Add an owner note (rank owner, at most 500 characters).
    Note(MemNote),
    /// List memory revisions, or revert one (`revisions --bot <slug> revert <REV>`).
    Revisions(MemRevisions),
    /// The review list (labelled revisions and open proposals), or trust / revert / clear a host.
    Review(MemReview),
    /// List the bot's first-seen hosts (not cleared yet); clear one with `review --clear-host`.
    Hosts(MemBot),
    /// Try once more to put back files a run's commit could not (also after three failed tries).
    Recover(MemBot),
    /// List open proposals, or approve / reject one.
    Proposals(MemProposals),
    /// The owner profile every bot loads: show it, or replace it.
    Owner {
        #[command(subcommand)]
        cmd: OwnerCmd,
    },
    /// Move a bot from MEMORY.md to layout 2 folders (no model call; reversible with `downgrade`).
    Upgrade(MemUpgrade),
    /// Put a layout 2 bot back on MEMORY.md and HISTORY.md (layout 2 files stay where they are).
    Downgrade(MemBot),
    /// Quarantine a bot: its runs keep going but change nothing until you release it.
    Quarantine(MemQuarantine),
    /// Release a quarantined bot (clears its strikes).
    Release(MemBot),
    /// Bring every knowledge file back to how it was at a time (prints the time that undoes it).
    Restore(MemRestore),
    /// Memory health per bot. Exit code: 0 ok, 1 needs a look, 3 error or quarantined; 2 means the command failed.
    Health(MemHealth),
    /// Rebuild the index of a bot's memory from its files.
    Index {
        #[command(subcommand)]
        cmd: IndexCmd,
    },
    /// Show or set the memory settings: Claude's memory block and the alert channel (no flag: print them).
    Config(MemConfig),
    /// Send one test alert through the configured channel (`memory config --notifier`).
    NotifyTest,
    /// Start a sleep now as its own scheduler unit (prints the unit), or print its work list.
    Sleep(MemSleep),
    /// List a bot's sleeps, newest first: id, trigger, state, start, figures.
    Sleeps(MemSleeps),
    /// Show one sleep: state, figures and the revisions it wrote, with diffs.
    SleepShow(MemSleepId),
    /// Revert a completed sleep (files back, notes pending again); later-changed files are conflicts.
    SleepRevert(MemSleepId),
    /// Apply a held sleep; refused as superseded when a file changed since it was held.
    SleepApply(MemSleepId),
    /// Discard a held sleep; nothing goes live.
    SleepDiscard(MemSleepId),
    /// Set the bot's nightly sleep time (HH:MM, 24 h) and install its schedule again.
    SleepTime(MemSleepTime),
    /// Install the bot's missing sleep schedule (for a bot upgraded before upgrades installed it).
    SleepInstall(MemBot),
    /// The memory test: questions, import and export, runs and history.
    Test {
        #[command(subcommand)]
        cmd: TestCmd,
    },
}

#[derive(Debug, clap::Args)]
pub struct MemSleep {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
    /// Part A and layer 1 only: no model call, no upkeep budget used.
    #[arg(long, conflicts_with = "dry_run")]
    pub mechanical_only: bool,
    /// Start nothing: print the work part A would hand to the model now.
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, clap::Args)]
pub struct MemSleeps {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
    /// At most this many, newest first.
    #[arg(long, default_value_t = 20)]
    pub limit: i64,
}

#[derive(Debug, clap::Args)]
pub struct MemSleepId {
    /// Sleep id (from `memory sleeps`).
    pub id: String,
}

#[derive(Debug, clap::Args)]
pub struct MemSleepTime {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
    /// The new time, HH:MM in 24 hours (e.g. 22:30).
    pub time: String,
}

#[derive(Debug, Subcommand)]
pub enum TestCmd {
    /// Import a question file (spec format); one line per block. Exit non-zero when a block was rejected.
    Import(TestImport),
    /// Write the active owner questions in the import format, for editing.
    Export(TestExport),
    /// Let the bot's runtime draft questions (one upkeep invocation, memory read-only).
    Draft(TestDraft),
    /// Run the memory test now and print its scores.
    Run(TestRun),
    /// Past test runs with their score per category, newest first.
    History(MemBot),
    /// List the bot's questions.
    List(TestList),
    /// Add one owner question.
    Add(TestAdd),
    /// Replace one question with a reworded one (the old one is retired).
    Edit(TestEdit),
    /// Retire one question.
    Retire(TestRetire),
}

#[derive(Debug, clap::Args)]
pub struct TestImport {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
    /// The question file.
    pub file: PathBuf,
    /// Check every block and write nothing.
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, clap::Args)]
pub struct TestExport {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
    /// Where to write (default: <data dir>/owner/test-drafts/<slug>-export-<date>.md).
    #[arg(long, value_name = "FILE")]
    pub out: Option<PathBuf>,
}

#[derive(Debug, clap::Args)]
pub struct TestDraft {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
    /// About this many questions.
    #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u32).range(1..=30))]
    pub count: u32,
}

#[derive(Debug, clap::Args)]
pub struct TestRun {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
    /// 1: Rust only, no model, result now. 2: layer 1, then the model answers (its own unit; uses 1–2 of the bot's daily upkeep runs).
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=2))]
    pub layer: u8,
}

#[derive(Debug, clap::Args)]
pub struct TestList {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
    /// Only questions with this status.
    #[arg(long, value_parser = ["active", "stale", "needs_confirm", "retired"])]
    pub status: Option<String>,
}

/// The fields of one question, as in the import format.
#[derive(Debug, clap::Args)]
pub struct QuestionArgs {
    /// single_fact | multi_source | temporal | update | abstention
    #[arg(long)]
    pub category: String,
    #[arg(long, default_value = "en", value_parser = ["en", "nl"])]
    pub lang: String,
    #[arg(long)]
    pub question: String,
    #[arg(long)]
    pub answer: String,
    /// `;`-separated terms the answer must contain (default: taken from the answer).
    #[arg(long)]
    pub must_contain: Option<String>,
    /// Memory ids that hold the answer (repeat or comma-separate); none for abstention.
    #[arg(long = "source", value_delimiter = ',')]
    pub sources: Vec<String>,
}

#[derive(Debug, clap::Args)]
pub struct TestAdd {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
    #[command(flatten)]
    pub q: QuestionArgs,
}

#[derive(Debug, clap::Args)]
pub struct TestEdit {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
    /// The question id to replace (from `memory test list`).
    pub id: String,
    #[command(flatten)]
    pub q: QuestionArgs,
}

#[derive(Debug, clap::Args)]
pub struct TestRetire {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
    /// The question id (from `memory test list`).
    pub id: String,
}

#[derive(Debug, clap::Args)]
pub struct MemBot {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
}

#[derive(Debug, clap::Args)]
#[command(group(clap::ArgGroup::new("show_mode").args(["context", "tree", "target"]).multiple(false)))]
pub struct MemShow {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
    /// Print what the next run loads: every block with its size, why each primed file is in, and the total.
    #[arg(long)]
    pub context: bool,
    /// With --context: preview for this job (id or name), primed on its prompt.
    #[arg(long, requires = "context")]
    pub job: Option<String>,
    /// Print the memory folder as a tree of kinds and entries.
    #[arg(long)]
    pub tree: bool,
    /// Print one entry: its id or its path under memory/ (e.g. skills/hooks.md).
    pub target: Option<String>,
}

#[derive(Debug, clap::Args)]
pub struct MemRelated {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
    /// The entry id.
    pub id: String,
}

#[derive(Debug, clap::Args)]
pub struct MemEdit {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
    /// The entry id, or a path under memory/ (a new path creates the file).
    pub target: String,
    /// The full new file, frontmatter included; `-` reads stdin.
    #[arg(long, value_name = "PATH")]
    pub set_file: PathBuf,
}

#[derive(Debug, clap::Args)]
#[command(group(clap::ArgGroup::new("note_state").args(["pending", "conflicts", "quarantined"]).multiple(false)))]
pub struct MemNotes {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
    /// Only notes waiting to be filed.
    #[arg(long)]
    pub pending: bool,
    /// Only notes that conflict with what memory says.
    #[arg(long)]
    pub conflicts: bool,
    /// Only notes set aside (token-shaped text, or written while quarantined).
    #[arg(long)]
    pub quarantined: bool,
}

#[derive(Debug, clap::Args)]
pub struct MemNote {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
    /// The note text (at most 500 characters); `-` reads stdin.
    #[arg(long, value_name = "PATH")]
    pub file: PathBuf,
}

#[derive(Debug, clap::Args)]
pub struct MemRevisions {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
    /// Only revisions that overrode an owner-ranked entry.
    #[arg(long)]
    pub overrides: bool,
    #[command(subcommand)]
    pub action: Option<RevisionsAction>,
}

#[derive(Debug, Subcommand)]
pub enum RevisionsAction {
    /// Put the file back as it was before this revision (a new revision; a file changed since is a conflict).
    Revert {
        /// Revision id (from `memory revisions`).
        rev: String,
    },
}

#[derive(Debug, clap::Args)]
#[command(group(clap::ArgGroup::new("review_action").args(["trust", "revert", "clear_host"]).multiple(false)))]
pub struct MemReview {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
    /// Trust this revision: clears its label; the hosts it wrote become known.
    #[arg(long, value_name = "REV")]
    pub trust: Option<String>,
    /// Revert this revision (as `memory revisions revert`).
    #[arg(long, value_name = "REV")]
    pub revert: Option<String>,
    /// Mark a first-seen host as known for this bot.
    #[arg(long, value_name = "HOST")]
    pub clear_host: Option<String>,
}

#[derive(Debug, clap::Args)]
#[command(group(clap::ArgGroup::new("proposal_action").args(["approve", "reject"]).multiple(false)))]
pub struct MemProposals {
    /// Only this bot's proposals (slug or id). Default: every bot.
    #[arg(long)]
    pub bot: Option<String>,
    /// Apply this proposal as an owner revision (superseded if a file changed since it was held).
    #[arg(long, value_name = "ID")]
    pub approve: Option<String>,
    /// Reject this proposal; nothing is written.
    #[arg(long, value_name = "ID")]
    pub reject: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum OwnerCmd {
    /// Print the approved owner profile and its character count.
    Show,
    /// Replace the owner profile (at most 1,500 characters).
    Edit {
        /// The new profile; `-` reads stdin.
        #[arg(long, value_name = "PATH")]
        set_file: PathBuf,
    },
}

#[derive(Debug, clap::Args)]
pub struct MemUpgrade {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
    /// Instead of upgrading: stop loading the legacy MEMORY.md block of an upgraded bot.
    #[arg(long)]
    pub dismiss_legacy: bool,
}

#[derive(Debug, clap::Args)]
pub struct MemQuarantine {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
    /// Also disable the bot's jobs and remove their scheduler units.
    #[arg(long)]
    pub stop_jobs: bool,
    /// Why (kept with the quarantine and shown in health).
    #[arg(long, default_value = "quarantined by the owner")]
    pub reason: String,
}

#[derive(Debug, clap::Args)]
pub struct MemRestore {
    /// Kronbot slug (from `kronbot list`) or id.
    #[arg(long)]
    pub bot: String,
    /// The time to go back to, RFC 3339 (e.g. 2026-11-20T09:00:00Z).
    #[arg(long, value_name = "TIME")]
    pub at: String,
}

#[derive(Debug, clap::Args)]
pub struct MemHealth {
    /// Only this bot (slug or id). Default: every bot.
    #[arg(long)]
    pub bot: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum IndexCmd {
    /// Drop and rebuild the bot's index rows and index.md from its files.
    Rebuild(MemBot),
}

#[derive(Debug, clap::Args)]
pub struct MemConfig {
    /// How Claude gets the memory block: `file` (--append-system-prompt-file, default) or `arg`.
    #[arg(long, value_parser = ["file", "arg"])]
    pub claude_block: Option<String>,
    /// Pin Claude's settings sources on clean runs: `on` (default) or `off` (no run is clean then).
    #[arg(long, value_parser = ["on", "off"])]
    pub claude_pin: Option<String>,
    /// Where owner alerts go: `none` (default, status bar and CLI only) or `desktop` (a native notification).
    #[arg(long, value_parser = ["none", "desktop"])]
    pub notifier: Option<String>,
}
