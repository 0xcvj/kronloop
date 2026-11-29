use kronloop_core::{
    audit::{AuditSink, AuditingBackend, SqliteAuditSink},
    db::Repo,
    job_install::JobInstaller,
    paths::Dirs,
    secrets::SecretBackend,
};
use kronloop_scheduler::SchedulerDriver;

/// Newtype that bridges `kronloop_scheduler::SchedulerDriver` → `kronloop_core::JobInstaller`.
/// Lives here (not in kronloop-core) to avoid a circular crate dependency.
pub(crate) struct SchedulerInstaller<'a>(pub &'a dyn SchedulerDriver);

impl JobInstaller for SchedulerInstaller<'_> {
    fn install(
        &self,
        job: &kronloop_core::job::Job,
        runner_path: &std::path::Path,
    ) -> anyhow::Result<()> {
        self.0.install(job, runner_path)
    }
    fn uninstall(&self, job_id: &str) -> anyhow::Result<()> {
        self.0.uninstall(job_id)
    }
}
use std::path::PathBuf;
use std::sync::Arc;
use uuid::Uuid;

pub struct AppState {
    pub repo: Repo,
    pub dirs: Dirs,
    pub scheduler: Box<dyn SchedulerDriver>,
    pub runner_path: PathBuf,
    /// The store chosen by `secrets_backend`, read once at startup.
    pub secrets: Arc<AuditingBackend<Box<dyn SecretBackend>>>,
    pub audit_sink: Arc<dyn AuditSink>,
    pub session_id: Uuid,
}

impl AppState {
    pub async fn initialize(app: tauri::AppHandle) -> anyhow::Result<Self> {
        let dirs = Dirs::resolve()?;
        dirs.ensure()?;
        let repo = Repo::open_file(&dirs.db_path()).await?;
        let scheduler = kronloop_scheduler::default_driver()?;
        let runner_path = match kronloop_core::runner_path::locate_runner_default()? {
            kronloop_core::runner_path::RunnerLocation::Found(path) => path,
            kronloop_core::runner_path::RunnerLocation::Missing { expected } => {
                tracing::warn!(
                    "kronloop-run sidecar not found at {}; scheduled runs will fail until it is built/bundled",
                    expected.display()
                );
                expected
            }
        };

        let raw_sink: Arc<dyn AuditSink> = Arc::new(SqliteAuditSink::new(repo.pool.clone()));
        let audit_sink: Arc<dyn AuditSink> = Arc::new(
            crate::commands::audit::EmittingAuditSink::new(raw_sink, app.clone()),
        );

        let secrets = Arc::new(AuditingBackend::new(
            kronloop_core::secrets::open_backend(&repo, &dirs).await?,
            audit_sink.clone(),
            kronloop_core::secrets::known_name_lookup(repo.pool.clone()),
        ));

        Ok(Self {
            repo,
            dirs,
            scheduler,
            runner_path,
            secrets,
            audit_sink,
            session_id: Uuid::new_v4(),
        })
    }
}
