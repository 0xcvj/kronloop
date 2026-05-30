use kronloop_core::{
    audit::{AuditSink, AuditingBackend, SqliteAuditSink},
    db::Repo,
    job_install::JobInstaller,
    paths::Dirs,
    secrets::KeyringBackend,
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
}
use std::path::PathBuf;
use std::sync::Arc;
use uuid::Uuid;

pub struct AppState {
    pub repo: Repo,
    pub dirs: Dirs,
    pub scheduler: Box<dyn SchedulerDriver>,
    pub runner_path: PathBuf,
    pub secrets: Arc<AuditingBackend<KeyringBackend>>,
    pub audit_sink: Arc<dyn AuditSink>,
    pub session_id: Uuid,
}

impl AppState {
    pub async fn initialize(app: tauri::AppHandle) -> anyhow::Result<Self> {
        let dirs = Dirs::resolve()?;
        dirs.ensure()?;
        let repo = Repo::open_file(&dirs.db_path()).await?;
        let scheduler = kronloop_scheduler::default_driver()?;
        let runner_path = resolve_runner_path()?;

        let raw_sink: Arc<dyn AuditSink> = Arc::new(SqliteAuditSink::new(repo.pool.clone()));
        let audit_sink: Arc<dyn AuditSink> = Arc::new(
            crate::commands::audit::EmittingAuditSink::new(raw_sink, app.clone()),
        );

        let pool = repo.pool.clone();
        let known_lookup: Box<dyn Fn(&str) -> bool + Send + Sync> = Box::new(move |name: &str| {
            let pool = pool.clone();
            let name = name.to_string();
            tokio::task::block_in_place(|| {
                tokio::runtime::Handle::current().block_on(async move {
                    sqlx::query_scalar::<_, i64>(
                        "SELECT COUNT(*) FROM known_secret_keys WHERE name = ?",
                    )
                    .bind(&name)
                    .fetch_one(&pool)
                    .await
                    .map(|c| c > 0)
                    .unwrap_or(false)
                })
            })
        });

        let secrets = Arc::new(AuditingBackend::new(
            KeyringBackend::new(),
            audit_sink.clone(),
            known_lookup,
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

/// Locate the `kronloop-run` sidecar as placed by Tauri's externalBin
/// (next to the main executable); falls back to the cargo build output
/// for `cargo run` / `tauri dev`.
pub(crate) fn resolve_runner_path() -> anyhow::Result<PathBuf> {
    let name = if cfg!(windows) {
        "kronloop-run.exe"
    } else {
        "kronloop-run"
    };

    let exe = std::env::current_exe()?;
    let parent = exe
        .parent()
        .ok_or_else(|| anyhow::anyhow!("current_exe has no parent"))?;
    let candidate = parent.join(name);
    if candidate.exists() {
        return Ok(candidate);
    }

    // Last-chance fallback: return the `current_exe` sibling path anyway so
    // the app boots; install attempts will surface a clear error when cron/
    // launchd/schtasks rejects the missing file. This matches the historical
    // behavior and avoids panicking at startup during `cargo run` scenarios
    // where the sibling binary has not yet been built.
    tracing::warn!(
        "kronloop-run sidecar not found at {}; scheduled runs will fail until it is built/bundled",
        candidate.display()
    );
    Ok(candidate)
}

#[cfg(test)]
mod tests {
    use super::resolve_runner_path;

    #[test]
    fn resolve_runner_path_returns_exe_sibling_in_dev() {
        // In the cargo-test harness, `current_exe()` points at a test binary
        // inside `target/debug/deps/`. The resolver returns the sibling path
        // regardless of whether the file exists (last-chance fallback), so we
        // assert the path shape.
        let name = if cfg!(windows) {
            "kronloop-run.exe"
        } else {
            "kronloop-run"
        };

        let resolved = resolve_runner_path().expect("resolve_runner_path");
        assert!(resolved.is_absolute());
        assert_eq!(resolved.file_name().and_then(|s| s.to_str()), Some(name));
    }
}
