use relay_core::{db::Repo, paths::Dirs};
use relay_scheduler::SchedulerDriver;
use std::path::PathBuf;
use tauri::{path::BaseDirectory, Manager};

pub struct AppState {
    pub repo: Repo,
    pub dirs: Dirs,
    pub scheduler: Box<dyn SchedulerDriver>,
    pub runner_path: PathBuf,
}

impl AppState {
    pub async fn initialize<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> anyhow::Result<Self> {
        let dirs = Dirs::resolve()?;
        dirs.ensure()?;
        let repo = Repo::open_file(&dirs.db_path()).await?;
        let scheduler = relay_scheduler::default_driver()?;
        let runner_path = resolve_runner_path(app)?;
        Ok(Self {
            repo,
            dirs,
            scheduler,
            runner_path,
        })
    }
}

/// Resolve the absolute path of the `relay-run` sidecar.
///
/// In packaged Tauri 2.x builds, binaries listed in `bundle.externalBin` are
/// placed next to the main executable across all platforms (deb/AppImage/
/// app bundle/MSI). We try the Tauri resource resolver first (so the logic
/// tracks Tauri's placement decisions), then fall back to a path computed
/// from `current_exe()` — which is correct for both packaged installs and
/// `cargo run`/`tauri dev` (where `relay-run` sits next to `relay` in
/// `target/<profile>/`).
pub(crate) fn resolve_runner_path<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> anyhow::Result<PathBuf> {
    let name = if cfg!(windows) {
        "relay-run.exe"
    } else {
        "relay-run"
    };

    // Preferred: ask Tauri where bundled resources live. On packaged builds
    // this points into the install root; sidecars from `externalBin` live
    // adjacent to the main binary, which on most platforms is the same
    // location the Resource BaseDirectory resolves against.
    if let Ok(p) = app.path().resolve(name, BaseDirectory::Resource) {
        if p.exists() {
            return Ok(p);
        }
    }

    // Fallback (and the canonical location for Tauri sidecars on all
    // desktop targets): next to the main executable.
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
    #[test]
    fn resolve_runner_path_returns_exe_sibling_in_dev() {
        // In the cargo-test harness, `current_exe()` points at a test binary
        // inside `target/debug/deps/`. We can't construct a real AppHandle
        // here, so we assert the lower-level sibling-path logic directly:
        // the same fallback `resolve_runner_path` uses.
        let exe = std::env::current_exe().expect("current_exe");
        let parent = exe.parent().expect("exe has parent");
        let name = if cfg!(windows) {
            "relay-run.exe"
        } else {
            "relay-run"
        };
        let candidate = parent.join(name);

        // The fallback MUST produce an absolute path with the right file
        // name; existence depends on whether `cargo build -p relay-run` has
        // run in this workspace, which we don't enforce here.
        assert!(candidate.is_absolute());
        assert_eq!(candidate.file_name().and_then(|s| s.to_str()), Some(name));
    }
}
