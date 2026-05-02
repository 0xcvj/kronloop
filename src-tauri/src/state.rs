use relay_core::{
    db::Repo,
    paths::Dirs,
    secrets::{KeyringBackend, SecretBackend},
};
use relay_scheduler::SchedulerDriver;
use std::path::PathBuf;
use std::sync::Arc;

pub struct AppState {
    pub repo: Repo,
    pub dirs: Dirs,
    pub scheduler: Box<dyn SchedulerDriver>,
    pub runner_path: PathBuf,
    pub secrets: Arc<dyn SecretBackend>,
}

impl AppState {
    pub async fn initialize() -> anyhow::Result<Self> {
        let dirs = Dirs::resolve()?;
        dirs.ensure()?;
        let repo = Repo::open_file(&dirs.db_path()).await?;
        let scheduler = relay_scheduler::default_driver()?;
        let runner_path = resolve_runner_path()?;
        let secrets: Arc<dyn SecretBackend> = Arc::new(KeyringBackend::new());
        Ok(Self {
            repo,
            dirs,
            scheduler,
            runner_path,
            secrets,
        })
    }
}

/// Locate the `relay-run` sidecar as placed by Tauri's externalBin
/// (next to the main executable); falls back to the cargo build output
/// for `cargo run` / `tauri dev`.
pub(crate) fn resolve_runner_path() -> anyhow::Result<PathBuf> {
    let name = if cfg!(windows) {
        "relay-run.exe"
    } else {
        "relay-run"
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
        "relay-run sidecar not found at {}; scheduled runs will fail until it is built/bundled",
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
            "relay-run.exe"
        } else {
            "relay-run"
        };

        let resolved = resolve_runner_path().expect("resolve_runner_path");
        assert!(resolved.is_absolute());
        assert_eq!(resolved.file_name().and_then(|s| s.to_str()), Some(name));
    }
}
