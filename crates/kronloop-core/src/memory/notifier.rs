//! Owner notifications for memory events. Local reporting remains available
//! through health even when the notifier has no delivery target.
//!
//! Channels: `none` (the default: nothing leaves the box) and `desktop` (a
//! native notification through the OS tool: `notify-send` on Linux,
//! `osascript` on macOS; Windows is not supported yet). The desktop channel
//! never needs the app: alerts fire from the runner, often from a scheduler
//! unit while the app is closed.

use crate::{CoreError, CoreResult};
use std::ffi::OsString;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Settings key of the owner notifier.
pub const NOTIFIER_KEY: &str = "memory.notifier";
/// The channels the owner can choose.
pub const NOTIFIER_CHOICES: &[&str] = &["none", "desktop"];
pub const NOTIFIER_DEFAULT: &str = "none";

/// The app name a desktop notification carries.
const APP_NAME: &str = "Kronloop";
/// A notification tool that has not returned by then is stopped.
const TOOL_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifyKind {
    Reminder,
    Alert,
    Question,
    Proposal,
}

impl NotifyKind {
    pub fn label(self) -> &'static str {
        match self {
            NotifyKind::Reminder => "Reminder",
            NotifyKind::Alert => "Alert",
            NotifyKind::Question => "Question",
            NotifyKind::Proposal => "Proposal",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotifyEvent {
    pub kind: NotifyKind,
    pub bot_id: Option<String>,
    /// The bot's name for people to read (part of the notification title).
    pub bot_name: Option<String>,
    pub text: String,
    pub dedupe_id: String,
}

impl NotifyEvent {
    /// Short kind plus bot name: "Alert: Release Assistant".
    pub fn title(&self) -> String {
        match &self.bot_name {
            Some(name) if !name.trim().is_empty() => format!("{}: {name}", self.kind.label()),
            _ => self.kind.label().to_string(),
        }
    }
}

pub trait Notifier: Send + Sync {
    fn notify(&self, event: &NotifyEvent) -> CoreResult<()>;
}

pub struct NoneNotifier;

impl Notifier for NoneNotifier {
    fn notify(&self, _event: &NotifyEvent) -> CoreResult<()> {
        Ok(())
    }
}

/// A native desktop notification through the OS tool. The tool gets its
/// arguments one by one, never through a shell.
#[derive(Debug, Default)]
pub struct DesktopNotifier {
    /// `PATH` for the tool lookup; `None` uses this process's `PATH`.
    path: Option<OsString>,
}

impl DesktopNotifier {
    pub fn new() -> DesktopNotifier {
        DesktopNotifier { path: None }
    }

    /// Looks the tool up in `path` instead of this process's `PATH`.
    pub fn with_path(path: impl Into<OsString>) -> DesktopNotifier {
        DesktopNotifier {
            path: Some(path.into()),
        }
    }
}

/// The program and arguments that show `event` on `os` (as in
/// `std::env::consts::OS`).
pub fn desktop_command(os: &str, event: &NotifyEvent) -> CoreResult<(&'static str, Vec<String>)> {
    let (title, body) = (event.title(), event.text.clone());
    match os {
        "macos" => Ok((
            "osascript",
            // The texts reach AppleScript as `argv`, never inside the script
            // source, so no quote or backslash in them can change the script.
            vec![
                "-e".into(),
                "on run argv".into(),
                "-e".into(),
                "display notification (item 2 of argv) with title (item 1 of argv)".into(),
                "-e".into(),
                "end run".into(),
                title,
                body,
            ],
        )),
        "windows" => Err(CoreError::Config(
            "desktop notifications are not supported on Windows yet".into(),
        )),
        _ => Ok((
            "notify-send",
            vec![
                "--app-name".into(),
                APP_NAME.into(),
                "--".into(),
                title,
                body,
            ],
        )),
    }
}

/// The program and arguments of an ask-first notification with two
/// buttons, Deny and Allow once, that gives up after `give_up_s` seconds.
/// The tool prints the choice: Linux `deny` / `allow` (empty: dismissed or
/// expired), macOS `button returned:Allow once` (or `gave up:true`).
/// The texts are arguments, never part of a shell line or script source.
pub fn ask_command(
    os: &str,
    title: &str,
    body: &str,
    give_up_s: u64,
) -> CoreResult<(&'static str, Vec<String>)> {
    let give_up_s = give_up_s.max(1);
    match os {
        "macos" => Ok((
            "osascript",
            vec![
                "-e".into(),
                "on run argv".into(),
                "-e".into(),
                format!(
                    "display dialog (item 2 of argv) with title (item 1 of argv) \
                     buttons {{\"Deny\",\"Allow once\"}} default button \"Deny\" \
                     giving up after {give_up_s}"
                ),
                "-e".into(),
                "end run".into(),
                title.into(),
                body.into(),
            ],
        )),
        "windows" => Err(CoreError::Config(
            "ask-first notifications are not supported yet on Windows".into(),
        )),
        _ => Ok((
            "notify-send",
            vec![
                format!("--app-name={APP_NAME}"),
                "--wait".into(),
                "--action=deny=Deny".into(),
                "--action=allow=Allow once".into(),
                format!("--expire-time={}", give_up_s.saturating_mul(1000)),
                "--".into(),
                title.into(),
                body.into(),
            ],
        )),
    }
}

impl Notifier for DesktopNotifier {
    fn notify(&self, event: &NotifyEvent) -> CoreResult<()> {
        let (program, args) = desktop_command(std::env::consts::OS, event)?;
        let mut cmd = Command::new(program);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if let Some(path) = &self.path {
            cmd.env("PATH", path);
        }
        let mut child = cmd.spawn().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                CoreError::Config(format!(
                    "`{program}` was not found: install it to get desktop alerts"
                ))
            } else {
                CoreError::Internal(format!("`{program}` did not start: {e}"))
            }
        })?;
        let started = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if started.elapsed() > TOOL_TIMEOUT {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CoreError::Internal(format!(
                    "`{program}` did not finish within {} s",
                    TOOL_TIMEOUT.as_secs()
                )));
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        if status.success() {
            return Ok(());
        }
        let mut stderr = String::new();
        if let Some(mut pipe) = child.stderr.take() {
            let _ = pipe.read_to_string(&mut stderr);
        }
        let stderr = stderr.trim();
        let code = status
            .code()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "a signal".into());
        Err(CoreError::Internal(if stderr.is_empty() {
            format!("`{program}` failed (exit {code})")
        } else {
            format!("`{program}` failed (exit {code}): {stderr}")
        }))
    }
}

/// Refuses a channel the owner cannot choose.
pub fn validate_notifier_setting(value: &str) -> CoreResult<()> {
    if NOTIFIER_CHOICES.contains(&value) {
        return Ok(());
    }
    Err(CoreError::Validation {
        field: "notifier".into(),
        message: format!(
            "unknown notifier `{value}`: choose one of {}",
            NOTIFIER_CHOICES.join(", ")
        ),
    })
}

/// `desktop` gives the desktop channel; `none`, missing or anything else
/// gives none.
pub fn notifier_from_settings(value: Option<&str>) -> Box<dyn Notifier> {
    match value {
        Some("desktop") => Box::new(DesktopNotifier::new()),
        _ => Box::new(NoneNotifier),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event() -> NotifyEvent {
        NotifyEvent {
            kind: NotifyKind::Alert,
            bot_id: Some("bot".into()),
            bot_name: Some("Release Assistant".into()),
            text: "Release Assistant: 3 failed sleeps in a row".into(),
            dedupe_id: "alert-1".into(),
        }
    }

    /// A fake `notify-send` in a temp dir that writes its args, one a line.
    #[cfg(unix)]
    fn fake_tool(exit: i32) -> (tempfile::TempDir, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("args.txt");
        let script = format!(
            "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\" >> '{}'; done\necho 'no bus' >&2\nexit {exit}\n",
            out.display()
        );
        let tool = dir.path().join("notify-send");
        std::fs::write(&tool, script).unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        (dir, out)
    }

    #[test]
    fn none_notifier_sends_nothing() {
        let event = event();
        for value in [None, Some("none"), Some("unsupported")] {
            notifier_from_settings(value).notify(&event).unwrap();
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn desktop_notifier_passes_app_name_title_and_body_as_args() {
        let (dir, out) = fake_tool(0);
        DesktopNotifier::with_path(dir.path())
            .notify(&event())
            .unwrap();
        let args = std::fs::read_to_string(out).unwrap();
        assert_eq!(
            args.lines().collect::<Vec<_>>(),
            [
                "--app-name",
                "Kronloop",
                "--",
                "Alert: Release Assistant",
                "Release Assistant: 3 failed sleeps in a row"
            ]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn desktop_notifier_missing_tool_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let err = DesktopNotifier::with_path(dir.path())
            .notify(&event())
            .unwrap_err()
            .to_string();
        assert!(err.contains("`notify-send` was not found"), "{err}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn desktop_notifier_nonzero_exit_is_an_error_with_stderr() {
        let (dir, _) = fake_tool(3);
        let err = DesktopNotifier::with_path(dir.path())
            .notify(&event())
            .unwrap_err()
            .to_string();
        assert!(err.contains("exit 3") && err.contains("no bus"), "{err}");
    }

    #[test]
    fn macos_texts_go_in_as_argv_not_script_source() {
        let mut e = event();
        e.text = "say \"hi\" \\ end run".into();
        let (program, args) = desktop_command("macos", &e).unwrap();
        assert_eq!(program, "osascript");
        assert_eq!(args[6], "Alert: Release Assistant");
        assert_eq!(args[7], "say \"hi\" \\ end run");
        assert!(args[..6].iter().all(|a| !a.contains("hi")));
    }

    #[test]
    fn windows_is_not_supported_yet() {
        let err = desktop_command("windows", &event())
            .unwrap_err()
            .to_string();
        assert!(err.contains("not supported on Windows yet"), "{err}");
    }

    #[test]
    fn ask_command_linux_has_two_actions() {
        let (program, args) =
            ask_command("linux", "Writer wants to push", "git push", 540).unwrap();
        assert_eq!(program, "notify-send");
        assert_eq!(
            args,
            [
                "--app-name=Kronloop",
                "--wait",
                "--action=deny=Deny",
                "--action=allow=Allow once",
                "--expire-time=540000",
                "--",
                "Writer wants to push",
                "git push"
            ]
        );
    }

    #[test]
    fn ask_command_macos_uses_dialog_buttons() {
        let (program, args) =
            ask_command("macos", "Writer wants to push", "say \"hi\" end run", 90).unwrap();
        assert_eq!(program, "osascript");
        assert!(args[3].starts_with("display dialog (item 2 of argv)"));
        assert!(args[3].contains(r#"buttons {"Deny","Allow once"} default button "Deny""#));
        assert!(args[3].ends_with("giving up after 90"));
        assert_eq!(args[6], "Writer wants to push");
        assert_eq!(args[7], "say \"hi\" end run");
        assert!(args[..6].iter().all(|a| !a.contains("hi")));
    }

    #[test]
    fn ask_command_windows_refused() {
        let err = ask_command("windows", "t", "b", 60)
            .unwrap_err()
            .to_string();
        assert!(err.contains("not supported yet"), "{err}");
    }

    #[test]
    fn notifier_setting_refuses_unknown_values() {
        validate_notifier_setting("none").unwrap();
        validate_notifier_setting("desktop").unwrap();
        let err = validate_notifier_setting("telegram")
            .unwrap_err()
            .to_string();
        assert!(err.contains("unknown notifier `telegram`"), "{err}");
    }
}
