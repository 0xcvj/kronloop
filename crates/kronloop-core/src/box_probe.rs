//! Can this machine box a bot's shell (spec §4.5)? The runner asks before a
//! boxed run and never starts the CLI on a no; health shows the same answer.
//! It lives in core so health can ask too; `kronloop-run` re-exports it.

/// Debug builds only: `ok` or `fail:<reason>` instead of the real probe.
pub const PROBE_ENV: &str = "KRONLOOP_BOX_PROBE";

/// How long the Linux probe may take.
#[cfg(target_os = "linux")]
const PROBE_CAP: std::time::Duration = std::time::Duration::from_secs(5);

/// `Ok` when the box can start here; `Err` says why not.
/// Linux: the `bwrap` call Claude Code makes (user and network namespaces),
/// at most 5 s. macOS: `/usr/bin/sandbox-exec` exists. Elsewhere: no box.
pub fn probe() -> Result<(), String> {
    #[cfg(debug_assertions)]
    if let Ok(value) = std::env::var(PROBE_ENV) {
        if value == "ok" {
            return Ok(());
        }
        if let Some(reason) = value.strip_prefix("fail:") {
            return Err(reason.to_string());
        }
    }
    real_probe()
}

#[cfg(target_os = "linux")]
fn real_probe() -> Result<(), String> {
    bwrap_probe("bwrap", PROBE_CAP)
}

#[cfg(target_os = "macos")]
fn real_probe() -> Result<(), String> {
    if std::path::Path::new("/usr/bin/sandbox-exec").is_file() {
        Ok(())
    } else {
        Err("sandbox-exec not found".into())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn real_probe() -> Result<(), String> {
    Err("bots can't be boxed on this system".into())
}

/// Runs `program --ro-bind / / --dev /dev --proc /proc --unshare-user
/// --unshare-net true`, killed after `cap`.
#[cfg(target_os = "linux")]
fn bwrap_probe(program: &str, cap: std::time::Duration) -> Result<(), String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let mut child = Command::new(program)
        .args([
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--unshare-user",
            "--unshare-net",
            "true",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => "bubblewrap (bwrap) not found".to_string(),
            _ => format!("bwrap could not start: {error}"),
        })?;
    let until = std::time::Instant::now() + cap;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() >= until => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("bwrap took longer than {} s", cap.as_secs()));
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(20)),
            Err(error) => return Err(format!("bwrap could not be checked: {error}")),
        }
    };
    if status.success() {
        return Ok(());
    }
    let mut stderr = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_string(&mut stderr);
    }
    let first = stderr.lines().map(str::trim).find(|l| !l.is_empty());
    Err(match (first, status.code()) {
        (Some(line), _) => line.to_string(),
        (None, Some(code)) => format!("bwrap exited with code {code}"),
        (None, None) => "bwrap was stopped by a signal".to_string(),
    })
}

/// The run log and health text for a failed probe.
pub fn unavailable_text(reason: &str) -> String {
    if cfg!(target_os = "linux") {
        format!("Box unavailable: {reason}. Add bubblewrap's AppArmor profile (code.claude.com/docs/en/sandboxing) or install bubblewrap.")
    } else {
        format!("Box unavailable: {reason}.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_are_exact() {
        if cfg!(target_os = "macos") {
            assert_eq!(
                unavailable_text("sandbox-exec not found"),
                "Box unavailable: sandbox-exec not found."
            );
        }
        if cfg!(target_os = "linux") {
            assert_eq!(
                unavailable_text("no userns"),
                "Box unavailable: no userns. Add bubblewrap's AppArmor profile (code.claude.com/docs/en/sandboxing) or install bubblewrap."
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn missing_bwrap_is_an_error() {
        let err = bwrap_probe("/nonexistent/kronloop-test-bwrap", PROBE_CAP).unwrap_err();
        assert_eq!(err, "bubblewrap (bwrap) not found");
        // A program that fails: its exit is the reason.
        let err = bwrap_probe("false", PROBE_CAP).unwrap_err();
        assert_eq!(err, "bwrap exited with code 1");
    }

    /// The real `bwrap`; skipped where it isn't installed.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "runs the real bwrap"]
    fn real_bwrap_probe_answers() {
        if std::process::Command::new("bwrap")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }
        // Either answer is fine; it must come back within the cap.
        let started = std::time::Instant::now();
        let _ = bwrap_probe("bwrap", PROBE_CAP);
        assert!(started.elapsed() < PROBE_CAP + std::time::Duration::from_secs(1));
    }
}
