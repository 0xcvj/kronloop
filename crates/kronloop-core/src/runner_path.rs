use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum RunnerLocation {
    Found(PathBuf),
    Missing { expected: PathBuf },
}

pub fn locate_runner(exe: &Path, dev_target: Option<&Path>) -> RunnerLocation {
    let name = if cfg!(windows) {
        "kronloop-run.exe"
    } else {
        "kronloop-run"
    };
    let expected = exe.parent().unwrap_or_else(|| Path::new(".")).join(name);
    if expected.is_file() {
        return RunnerLocation::Found(expected);
    }
    if let Some(dev) = dev_target {
        let candidate = dev.join(name);
        if candidate.is_file() {
            return RunnerLocation::Found(candidate);
        }
    }
    RunnerLocation::Missing { expected }
}

pub fn locate_runner_default() -> std::io::Result<RunnerLocation> {
    // The cargo target fallback is for `cargo run` / `tauri dev` only. Release
    // builds resolve the exe sibling alone, so a binary planted at the build
    // machine's target path can never be installed into scheduler entries.
    let dev = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug");
    let dev_target = if cfg!(debug_assertions) {
        Some(dev.as_path())
    } else {
        None
    };
    Ok(locate_runner(&std::env::current_exe()?, dev_target))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn name() -> &'static str {
        if cfg!(windows) {
            "kronloop-run.exe"
        } else {
            "kronloop-run"
        }
    }
    #[test]
    fn found_next_to_exe() {
        let dir = tempfile::tempdir().unwrap();
        let sibling = dir.path().join(name());
        std::fs::write(&sibling, "").unwrap();
        assert_eq!(
            locate_runner(&dir.path().join("app"), None),
            RunnerLocation::Found(sibling)
        );
    }
    #[test]
    fn falls_back_to_dev_target() {
        let dir = tempfile::tempdir().unwrap();
        let dev = tempfile::tempdir().unwrap();
        let runner = dev.path().join(name());
        std::fs::write(&runner, "").unwrap();
        assert_eq!(
            locate_runner(&dir.path().join("app"), Some(dev.path())),
            RunnerLocation::Found(runner)
        );
    }
    #[test]
    fn missing_reports_sibling_as_expected() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            locate_runner(&dir.path().join("app"), None),
            RunnerLocation::Missing {
                expected: dir.path().join(name())
            }
        );
    }
}
