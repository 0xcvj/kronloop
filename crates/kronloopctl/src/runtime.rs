use kronloop_core::audit::{AuditContext, AuditSink, SqliteAuditSink};
use kronloop_core::db::Repo;
use kronloop_core::job_install::JobInstaller;
use kronloop_core::paths::Dirs;
use kronloop_scheduler::SchedulerDriver;
use std::path::PathBuf;
use std::sync::Arc;

/// Newtype that bridges `kronloop_scheduler::SchedulerDriver` → `kronloop_core::JobInstaller`.
/// Lives here (not in kronloop-core) to avoid a circular crate dependency.
pub(crate) struct SchedulerInstaller<'a>(pub &'a dyn SchedulerDriver);

impl<'a> JobInstaller for SchedulerInstaller<'a> {
    fn install(
        &self,
        job: &kronloop_core::job::Job,
        runner_path: &std::path::Path,
    ) -> anyhow::Result<()> {
        self.0.install(job, runner_path)
    }
}

pub struct Runtime {
    pub repo: Repo,
    pub dirs: Dirs,
    pub scheduler: Box<dyn SchedulerDriver>,
    pub audit_sink: Arc<dyn AuditSink>,
    pub ctx: AuditContext,
    pub kronloopctl_path: PathBuf,
    pub runner_path: PathBuf,
}

impl Runtime {
    pub async fn bootstrap(
        data_dir_override: Option<PathBuf>,
        agent: String,
    ) -> anyhow::Result<Self> {
        let dirs = match data_dir_override {
            Some(d) => Dirs {
                data: d.clone(),
                prompts: d.join("prompts"),
                logs: d.join("logs"),
                runs: d.join("runs"),
                backups: d.join("backups"),
                kronbots: d.join("kronbots"),
            },
            None => Dirs::resolve()?,
        };
        dirs.ensure()?;
        let repo = Repo::open_file(&dirs.db_path()).await?;
        let scheduler = kronloop_scheduler::default_driver()?;
        let audit_sink: Arc<dyn AuditSink> = Arc::new(SqliteAuditSink::new(repo.pool.clone()));
        let ctx = AuditContext::Cli { agent };
        let kronloopctl_path = std::env::current_exe()?;
        let runner_path = resolve_runner_path()?;
        Ok(Self {
            repo,
            dirs,
            scheduler,
            audit_sink,
            ctx,
            kronloopctl_path,
            runner_path,
        })
    }
}

fn resolve_runner_path() -> anyhow::Result<PathBuf> {
    // Sibling to our binary first (production install).
    if let Ok(here) = std::env::current_exe() {
        if let Some(parent) = here.parent() {
            let candidate = parent.join("kronloop-run");
            if candidate.exists() {
                return Ok(candidate);
            }
        }
    }
    // Cargo workspace fallback for `cargo run` / dev builds.
    let workspace_target = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/debug/kronloop-run");
    if workspace_target.exists() {
        return Ok(workspace_target);
    }
    anyhow::bail!(
        "cannot locate kronloop-run binary; install it next to kronloopctl or build the workspace"
    )
}
