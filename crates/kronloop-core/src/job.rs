use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
pub enum JobKind {
    #[default]
    User,
    Consolidation,
    DueCheck,
    Reminder,
    FollowUp,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
pub enum MemoryAccess {
    #[default]
    Write,
    Read,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
pub enum EnvMode {
    #[default]
    Inherit,
    Clean,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct Job {
    #[serde(default)]
    pub kind: JobKind,
    #[serde(default)]
    pub memory_access: MemoryAccess,
    #[serde(default)]
    pub env_mode: EnvMode,
    pub id: String,
    pub name: String,
    pub cron: String,
    pub prompt_path: String,
    pub enabled: bool,
    #[sqlx(json(nullable))]
    pub runtime: Option<crate::runtime::RuntimeSpec>,
    pub model: Option<String>,
    pub cwd: Option<String>,
    /// JSON-encoded `Vec<String>` when stored in SQLite; decoded here.
    #[sqlx(json(nullable))]
    pub allowed_tools: Option<Vec<String>>,
    #[sqlx(json(nullable))]
    pub mcp: Option<Vec<String>>,
    #[sqlx(json(nullable))]
    pub env: Option<std::collections::BTreeMap<String, String>>,
    pub timeout_sec: i64,
    pub dangerously_skip_permissions: bool,
    pub post_run_hook: Option<String>,
    #[sqlx(json)]
    pub secret_keys: Vec<String>,
    pub run_once: bool,
    pub kronbot_id: Option<String>,
    /// "Full access, ask first": Claude Code runs with full access and the
    /// Kronloop hook holds risky actions for the owner. Claude only.
    #[serde(default)]
    pub ask_first: bool,
    /// "Boxed, ask first": Claude Code runs in its own sandbox; commands write
    /// only in the job's folders. Needs `ask_first`, Claude, Linux or macOS.
    #[serde(default)]
    pub boxed: bool,
    /// Extra folders a boxed job may change, besides its working folder.
    /// JSON-encoded `Vec<String>` when stored in SQLite.
    #[sqlx(json)]
    #[serde(default)]
    pub box_folders: Vec<String>,
    pub deleted_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Job {
    /// The folder a run of this job works in: its working folder, or, for a
    /// Kronbot job that leaves it unset, its bot's own folder
    /// (`kronbots/<id>/`). `None` only for a job with neither. The one rule
    /// the runner, the box and the ask-first hook all follow; `jobs.cwd`
    /// itself is never changed.
    pub fn run_cwd(&self, dirs: &crate::paths::Dirs) -> Option<String> {
        self.cwd.clone().or_else(|| {
            self.kronbot_id
                .as_deref()
                .map(|id| dirs.kronbot_dir(id).to_string_lossy().into_owned())
        })
    }

    /// This job with [`Job::run_cwd`] as its working folder, for one run.
    pub fn with_run_cwd(self, dirs: &crate::paths::Dirs) -> Job {
        Job {
            cwd: self.run_cwd(dirs),
            ..self
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewJob {
    pub env_mode: Option<EnvMode>,
    pub name: String,
    pub cron: String,
    pub prompt_body: String,
    pub enabled: bool,
    pub model: Option<String>,
    pub cwd: Option<String>,
    pub allowed_tools: Option<Vec<String>>,
    pub mcp: Option<Vec<String>>,
    pub env: Option<std::collections::BTreeMap<String, String>>,
    pub timeout_sec: Option<i64>,
    #[serde(default)]
    pub dangerously_skip_permissions: bool,
    pub post_run_hook: Option<String>,
    #[serde(default)]
    pub secret_keys: Vec<String>,
    #[serde(default)]
    pub run_once: bool,
    #[serde(default)]
    pub kronbot_id: Option<String>,
    #[serde(default)]
    pub runtime: Option<crate::runtime::RuntimeSpec>,
    /// `None` = the default: on for a Kronbot job whose effective runtime is
    /// Claude, off otherwise.
    #[serde(default)]
    pub ask_first: Option<bool>,
    /// `None` = the default: on for a Kronbot job on Claude that asks first,
    /// on Linux and macOS; off otherwise.
    #[serde(default)]
    pub boxed: Option<bool>,
    #[serde(default)]
    pub box_folders: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct JobPatch {
    pub memory_access: Option<MemoryAccess>,
    pub env_mode: Option<EnvMode>,
    pub name: Option<String>,
    pub cron: Option<String>,
    pub prompt_body: Option<String>,
    pub enabled: Option<bool>,
    pub runtime: Option<Option<crate::runtime::RuntimeSpec>>,
    pub model: Option<Option<String>>,
    pub cwd: Option<Option<String>>,
    pub allowed_tools: Option<Option<Vec<String>>>,
    pub mcp: Option<Option<Vec<String>>>,
    pub env: Option<Option<std::collections::BTreeMap<String, String>>>,
    pub timeout_sec: Option<i64>,
    pub dangerously_skip_permissions: Option<bool>,
    pub post_run_hook: Option<Option<String>>,
    pub secret_keys: Option<Vec<String>>,
    pub run_once: Option<bool>,
    pub kronbot_id: Option<Option<String>>,
    pub ask_first: Option<bool>,
    pub boxed: Option<bool>,
    pub box_folders: Option<Vec<String>>,
}
