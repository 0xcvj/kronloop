//! Owner notifications for memory events. Local reporting remains available
//! through health even when the notifier has no delivery target.
//!
//! Channels: `none` (the default: nothing leaves the box), `desktop` (a
//! native notification through the OS tool: `notify-send` on Linux,
//! `osascript` on macOS; Windows is not supported yet) and `webhook` (a
//! plain-text POST through `curl` to the URL in the secret
//! [`ALERT_URL_SECRET`], for servers: ntfy and most chat webhooks take it).
//! No channel needs the app: alerts fire from the runner, often from a
//! scheduler unit while the app is closed.

use crate::{CoreError, CoreResult};
use std::ffi::OsString;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Settings key of the owner notifier.
pub const NOTIFIER_KEY: &str = "memory.notifier";
/// The channels the owner can choose.
pub const NOTIFIER_CHOICES: &[&str] = &["none", "desktop", "webhook"];
pub const NOTIFIER_DEFAULT: &str = "none";
/// The secret that holds the webhook channel's URL. An ntfy topic URL is a
/// secret (anyone who knows it can read the alerts), so it never goes in
/// settings, and no output prints it.
pub const ALERT_URL_SECRET: &str = "KRONLOOP_ALERT_URL";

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

/// A plain-text POST of the event's text to a URL, through `curl` (the
/// workspace has no HTTP client with TLS). The URL and the body reach curl on
/// stdin as a config file, never on the command line, so the URL never shows
/// in the process list; no error text contains it.
pub struct WebhookNotifier {
    url: String,
    /// `PATH` for the `curl` lookup; `None` uses this process's `PATH`.
    path: Option<OsString>,
}

impl WebhookNotifier {
    pub fn new(url: impl Into<String>) -> WebhookNotifier {
        WebhookNotifier {
            url: url.into(),
            path: None,
        }
    }

    /// Looks `curl` up in `path` instead of this process's `PATH`.
    pub fn with_path(url: impl Into<String>, path: impl Into<OsString>) -> WebhookNotifier {
        WebhookNotifier {
            url: url.into(),
            path: Some(path.into()),
        }
    }
}

/// Quotes `value` for a curl config file line (`key = "value"`).
fn curl_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The curl config the webhook channel sends on stdin: the URL and the body.
pub fn webhook_config(url: &str, body: &str) -> String {
    format!(
        "url = {}\ndata-raw = {}\n",
        curl_quote(url),
        curl_quote(body)
    )
}

/// `text` with every copy of `url` replaced, so an error never shows it.
fn redact(text: &str, url: &str) -> String {
    if url.is_empty() {
        return text.to_string();
    }
    text.replace(url, "<alert url>")
}

impl Notifier for WebhookNotifier {
    fn notify(&self, event: &NotifyEvent) -> CoreResult<()> {
        use std::io::Write;
        let url = self.url.trim();
        if url.is_empty() {
            return Err(CoreError::Config(format!(
                "the webhook URL (secret {ALERT_URL_SECRET}) is empty: run `kronloopctl alerts set webhook`"
            )));
        }
        let secs = TOOL_TIMEOUT.as_secs().to_string();
        let mut cmd = Command::new("curl");
        cmd.args([
            "--silent",
            "--show-error",
            "--fail",
            "--max-time",
            secs.as_str(),
            "--proto",
            "=http,https",
            "--header",
            "Content-Type: text/plain; charset=utf-8",
            "--output",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
            "--config",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
        if let Some(path) = &self.path {
            cmd.env("PATH", path);
        }
        let mut child = cmd.spawn().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                CoreError::Config("`curl` was not found: install it to get webhook alerts".into())
            } else {
                CoreError::Internal(format!("`curl` did not start: {e}"))
            }
        })?;
        if let Some(mut stdin) = child.stdin.take() {
            // A write error shows up as curl's own failure below.
            let _ = stdin.write_all(webhook_config(url, &event.text).as_bytes());
        }
        let started = Instant::now();
        // curl stops itself at --max-time; this is the backstop.
        let limit = TOOL_TIMEOUT + Duration::from_secs(2);
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if started.elapsed() > limit {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CoreError::Internal(format!(
                    "the webhook did not answer within {} s",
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
        let stderr = redact(stderr.trim(), url);
        let code = status
            .code()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "a signal".into());
        Err(CoreError::Internal(if stderr.is_empty() {
            format!("the webhook POST failed (curl exit {code})")
        } else {
            format!("the webhook POST failed (curl exit {code}): {stderr}")
        }))
    }
}

/// The webhook channel without a usable URL: every alert is this error.
struct UnusableWebhook(String);

impl Notifier for UnusableWebhook {
    fn notify(&self, _event: &NotifyEvent) -> CoreResult<()> {
        Err(CoreError::Config(self.0.clone()))
    }
}

/// The webhook URL from the store in use, read through the audited backend
/// with `ctx`. The read runs off this thread with a 5 s limit (a locked
/// keyring can block). The error never contains the URL.
pub async fn read_alert_url(
    repo: &crate::db::Repo,
    dirs: &crate::paths::Dirs,
    ctx: &crate::audit::AuditContext,
) -> CoreResult<String> {
    use crate::audit::{AuditSink, AuditingBackend, SqliteAuditSink};
    use crate::secrets::SecretBackend;
    let store = crate::secrets::open_backend(repo, dirs).await?;
    let sink: std::sync::Arc<dyn AuditSink> =
        std::sync::Arc::new(SqliteAuditSink::new(repo.pool.clone()));
    let backend = AuditingBackend::new(store, sink, Box::new(|_| true));
    let ctx = ctx.clone();
    let read =
        tokio::task::spawn_blocking(move || backend.get_with_context(ALERT_URL_SECRET, &ctx));
    let fix = "run `kronloopctl alerts set webhook`";
    match tokio::time::timeout(Duration::from_secs(5), read).await {
        Err(_) => Err(CoreError::Config(format!(
            "the secret store did not answer within 5 s for {ALERT_URL_SECRET}"
        ))),
        Ok(Err(e)) => Err(CoreError::Internal(format!(
            "reading {ALERT_URL_SECRET}: {e}"
        ))),
        Ok(Ok(Ok(Some(url)))) if !url.trim().is_empty() => Ok(url.trim().to_string()),
        Ok(Ok(Ok(_))) => Err(CoreError::Config(format!(
            "the webhook channel has no URL (secret {ALERT_URL_SECRET} is missing): {fix}"
        ))),
        Ok(Ok(Err(e))) => Err(CoreError::Config(format!(
            "{ALERT_URL_SECRET} can't be read from the secret store ({e}): {fix}"
        ))),
    }
}

/// The notifier of `channel` with everything it needs: for `webhook`, the
/// URL from the store in use (read with `ctx`); a URL that can't be read
/// gives a notifier whose every alert fails with the reason.
pub async fn open_notifier(
    repo: &crate::db::Repo,
    dirs: &crate::paths::Dirs,
    channel: Option<&str>,
    ctx: &crate::audit::AuditContext,
) -> Box<dyn Notifier> {
    if channel == Some("webhook") {
        return match read_alert_url(repo, dirs, ctx).await {
            Ok(url) => Box::new(WebhookNotifier::new(url)),
            Err(e) => Box::new(UnusableWebhook(e.to_string())),
        };
    }
    notifier_from_settings(channel)
}

/// This machine's name, for alert texts ("Kronloop on grndlab: …").
pub fn host_name() -> String {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        // SAFETY: the buffer is valid for its length; gethostname writes a
        // NUL-terminated name into it (truncated if too long).
        let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
        if rc == 0 {
            let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
            let name = String::from_utf8_lossy(&buf[..end]).trim().to_string();
            if !name.is_empty() {
                return name;
            }
        }
    }
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "this machine".into())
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
/// gives none. `webhook` needs its URL from the secret store: this gives a
/// notifier that fails with the fix, so callers that can reach the store use
/// [`open_notifier`].
pub fn notifier_from_settings(value: Option<&str>) -> Box<dyn Notifier> {
    match value {
        Some("desktop") => Box::new(DesktopNotifier::new()),
        Some("webhook") => Box::new(UnusableWebhook(
            "the webhook channel is sent from the runner and the CLI: test it with \
             `kronloopctl alerts test`"
                .into(),
        )),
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

    /// A one-shot HTTP server on 127.0.0.1: answers `status` to the first
    /// request and hands back the raw request.
    #[cfg(unix)]
    fn one_shot_server(status: &'static str) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/kronloop-topic", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&req);
                if let Some(head_end) = text.find("\r\n\r\n") {
                    let len = text[..head_end]
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    if req.len() >= head_end + 4 + len {
                        break;
                    }
                }
            }
            let _ = stream.write_all(
                format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            );
            String::from_utf8_lossy(&req).into_owned()
        });
        (url, handle)
    }

    #[cfg(unix)]
    #[test]
    fn webhook_posts_the_text_as_plain_text() {
        let (url, server) = one_shot_server("200 OK");
        let mut e = event();
        e.text = "Kronloop on box: job \"x\" failed\nline two \\ end".into();
        WebhookNotifier::new(url).notify(&e).unwrap();
        let req = server.join().unwrap();
        assert!(req.starts_with("POST /kronloop-topic "), "{req}");
        assert!(
            req.to_ascii_lowercase()
                .contains("content-type: text/plain; charset=utf-8"),
            "{req}"
        );
        assert!(
            req.ends_with("Kronloop on box: job \"x\" failed\nline two \\ end"),
            "{req}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn webhook_failure_is_an_error_without_the_url() {
        let (url, server) = one_shot_server("500 Internal Server Error");
        let err = WebhookNotifier::new(url.clone())
            .notify(&event())
            .unwrap_err()
            .to_string();
        server.join().unwrap();
        assert!(err.contains("webhook POST failed"), "{err}");
        assert!(!err.contains("kronloop-topic"), "{err}");
        // Nothing listens: connection refused, still no URL in the text.
        let closed = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://{}/secret-topic", l.local_addr().unwrap())
        };
        let err = WebhookNotifier::new(closed)
            .notify(&event())
            .unwrap_err()
            .to_string();
        assert!(err.contains("webhook POST failed"), "{err}");
        assert!(!err.contains("secret-topic"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn webhook_without_curl_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let err = WebhookNotifier::with_path("http://127.0.0.1:9/x", dir.path())
            .notify(&event())
            .unwrap_err()
            .to_string();
        assert!(err.contains("`curl` was not found"), "{err}");
    }

    #[test]
    fn webhook_config_quotes_url_and_body() {
        assert_eq!(
            webhook_config("https://ntfy.sh/a\"b", "x\\y\nz\t"),
            "url = \"https://ntfy.sh/a\\\"b\"\ndata-raw = \"x\\\\y\\nz\\t\"\n"
        );
    }

    #[test]
    fn webhook_from_settings_alone_has_no_url() {
        let err = notifier_from_settings(Some("webhook"))
            .notify(&event())
            .unwrap_err()
            .to_string();
        assert!(err.contains("kronloopctl alerts test"), "{err}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn read_alert_url_from_the_file_store() {
        let root = tempfile::tempdir().unwrap();
        let r = root.path();
        let dirs = crate::paths::Dirs {
            data: r.into(),
            prompts: r.join("prompts"),
            logs: r.join("logs"),
            runs: r.join("runs"),
            backups: r.join("backups"),
            kronbots: r.join("kronbots"),
        };
        dirs.ensure().unwrap();
        let repo = crate::db::Repo::open_file(&dirs.db_path()).await.unwrap();
        repo.settings_set(crate::secrets::STORE_SETTING, "file")
            .await
            .unwrap();
        let ctx = crate::audit::AuditContext::Unknown;
        let err = read_alert_url(&repo, &dirs, &ctx)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("kronloopctl alerts set webhook"), "{err}");
        let store = crate::secrets::open_backend(&repo, &dirs).await.unwrap();
        store
            .set(ALERT_URL_SECRET, " https://ntfy.example/t \n")
            .unwrap();
        assert_eq!(
            read_alert_url(&repo, &dirs, &ctx).await.unwrap(),
            "https://ntfy.example/t"
        );
    }

    #[test]
    fn host_name_is_never_empty() {
        assert!(!host_name().trim().is_empty());
    }

    #[test]
    fn notifier_setting_refuses_unknown_values() {
        validate_notifier_setting("none").unwrap();
        validate_notifier_setting("desktop").unwrap();
        validate_notifier_setting("webhook").unwrap();
        let err = validate_notifier_setting("telegram")
            .unwrap_err()
            .to_string();
        assert!(err.contains("unknown notifier `telegram`"), "{err}");
    }
}
