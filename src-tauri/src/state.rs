use relay_core::{db::Repo, paths::Dirs};
use relay_scheduler::SchedulerDriver;

pub struct AppState {
    pub repo: Repo,
    pub dirs: Dirs,
    pub scheduler: Box<dyn SchedulerDriver>,
    pub runner_path: std::path::PathBuf,
}

impl AppState {
    pub async fn initialize() -> anyhow::Result<Self> {
        let dirs = Dirs::resolve()?;
        dirs.ensure()?;
        let repo = Repo::open_file(&dirs.db_path()).await?;
        let scheduler = relay_scheduler::default_driver()?;
        // Dev: binary in target/debug. Packaged: will be set by tauri.conf.json `resources`.
        let runner_path = std::env::current_exe()?
            .parent()
            .map(|p| {
                p.join(if cfg!(windows) {
                    "relay-run.exe"
                } else {
                    "relay-run"
                })
            })
            .unwrap_or_else(|| std::path::PathBuf::from("relay-run"));
        Ok(Self {
            repo,
            dirs,
            scheduler,
            runner_path,
        })
    }
}
