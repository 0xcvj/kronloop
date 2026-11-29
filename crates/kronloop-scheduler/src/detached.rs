//! Start a runner as its own unit, detached from the caller (plan Task 21).
//!
//! A sleep started by a due-check must outlive the due-check's own unit
//! (timeout 120 s) and must not be stopped with it.

use crate::driver::CommandRunner;
use std::path::Path;

/// Which scheduler backs this host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverKind {
    Systemd,
    Launchd,
    Cron,
    TaskScheduler,
}

impl DriverKind {
    /// The driver [`crate::default_driver`] picks on this platform.
    pub fn current() -> DriverKind {
        if cfg!(target_os = "linux") {
            DriverKind::Systemd
        } else if cfg!(target_os = "macos") {
            DriverKind::Launchd
        } else if cfg!(target_os = "windows") {
            DriverKind::TaskScheduler
        } else {
            DriverKind::Cron
        }
    }
}

/// Variables a detached runner needs from its starter: a systemd transient
/// unit does not inherit the caller's environment.
const PASSED_VARS: [&str; 2] = ["PATH", "KRONLOOP_DATA_DIR"];

/// systemd: `systemd-run --user --collect --unit <unit_name>
/// [--setenv=PATH=… --setenv=KRONLOOP_DATA_DIR=…] <runner_path> <args…>`.
/// Other drivers: a process in its own process group (Unix) or a detached
/// process group (Windows), stdio to the null device, not waited for.
pub fn start_detached<R: CommandRunner>(
    runner: &R,
    kind: DriverKind,
    runner_path: &Path,
    unit_name: &str,
    args: &[&str],
) -> anyhow::Result<()> {
    if kind == DriverKind::Systemd {
        let runner_path = runner_path.to_string_lossy().into_owned();
        let env: Vec<String> = PASSED_VARS
            .iter()
            .filter_map(|k| std::env::var(k).ok().map(|v| format!("--setenv={k}={v}")))
            .collect();
        let mut argv: Vec<&str> = vec!["--user", "--collect", "--unit", unit_name];
        argv.extend(env.iter().map(String::as_str));
        argv.push(&runner_path);
        argv.extend_from_slice(args);
        let out = runner.run("systemd-run", &argv, None)?;
        if out.code != 0 {
            anyhow::bail!(
                "systemd-run for {unit_name} failed ({}): {}",
                out.code,
                out.stderr.trim()
            );
        }
        return Ok(());
    }
    spawn_own_group(runner_path, args)
}

fn spawn_own_group(runner_path: &Path, args: &[&str]) -> anyhow::Result<()> {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(runner_path);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    // Not waited for: the child runs on after this process exits.
    let _child = cmd.spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::CmdOutput;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Fake {
        calls: Mutex<Vec<Vec<String>>>,
        code: i32,
    }

    impl CommandRunner for Fake {
        fn run(&self, program: &str, args: &[&str], _: Option<&str>) -> anyhow::Result<CmdOutput> {
            let mut call = vec![program.to_string()];
            call.extend(args.iter().map(|a| a.to_string()));
            self.calls.lock().unwrap().push(call);
            Ok(CmdOutput {
                stdout: String::new(),
                stderr: "nope".into(),
                code: self.code,
            })
        }
    }

    #[test]
    fn detached_systemd_starts_a_collected_user_unit() {
        let fake = Fake::default();
        start_detached(
            &fake,
            DriverKind::Systemd,
            Path::new("/opt/kronloop-run"),
            "kronloop-sleep-writer-20261124T2200",
            &["--consolidate", "bot-1"],
        )
        .unwrap();
        let calls = fake.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let call = &calls[0];
        assert_eq!(
            call[..5],
            [
                "systemd-run",
                "--user",
                "--collect",
                "--unit",
                "kronloop-sleep-writer-20261124T2200"
            ]
        );
        let tail = &call[call.len() - 3..];
        assert_eq!(tail, ["/opt/kronloop-run", "--consolidate", "bot-1"]);
        assert!(call[5..call.len() - 3]
            .iter()
            .all(|a| a.starts_with("--setenv=")));
    }

    #[test]
    fn detached_systemd_failure_is_an_error() {
        let fake = Fake {
            code: 1,
            ..Fake::default()
        };
        let err = start_detached(
            &fake,
            DriverKind::Systemd,
            Path::new("/opt/kronloop-run"),
            "kronloop-sleep-x",
            &[],
        )
        .unwrap_err();
        assert!(err.to_string().contains("kronloop-sleep-x"));
    }

    #[cfg(unix)]
    #[test]
    fn detached_other_drivers_spawn_without_the_runner() {
        let fake = Fake::default();
        // `/bin/sh` exists on Linux and macOS; `/bin/true` is missing on macOS.
        start_detached(
            &fake,
            DriverKind::Cron,
            Path::new("/bin/sh"),
            "unused",
            &["-c", "exit 0"],
        )
        .unwrap();
        assert!(fake.calls.lock().unwrap().is_empty());
    }
}
