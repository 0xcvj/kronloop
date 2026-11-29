//! The `kronloopctl export` / `import` file format and the helpers both use.
//!
//! The file never holds a secret value: env values whose name is a secret are
//! dropped at export, and secrets travel only by name (`secret_keys`).
use kronloop_core::job::{EnvMode, JobKind, MemoryAccess};
use kronloop_core::runtime::RuntimeSpec;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const FORMAT: &str = "kronloop-export";
pub const VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportFile {
    pub format: String,
    pub version: u32,
    /// The Kronloop version that wrote the file.
    pub kronloop: String,
    /// Unix seconds.
    pub exported_at: i64,
    pub source: Source,
    #[serde(default)]
    pub kronbots: Vec<ExportKronbot>,
    #[serde(default)]
    pub jobs: Vec<ExportJob>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Source {
    pub os: String,
    pub home: String,
    #[serde(default)]
    pub host: String,
    /// IANA name (`Europe/Amsterdam`) when known, else the UTC offset (`UTC+01:00`).
    #[serde(default)]
    pub timezone: String,
}

/// A Kronbot by slug: every field `kronbot create` / `update` can set, its
/// instructions, working style and current memory (layout 1: MEMORY.md).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportKronbot {
    pub slug: String,
    pub name: String,
    pub role: String,
    pub instructions: String,
    pub working_style: String,
    pub default_runtime: Option<RuntimeSpec>,
    pub default_model: Option<String>,
    pub default_tools: Option<Vec<String>>,
    #[serde(default)]
    pub default_secret_keys: Vec<String>,
    pub default_cwd: Option<String>,
    pub memory_enabled: bool,
    pub memory_char_limit: i64,
    /// `standard` or `strict`.
    pub trust_policy: String,
    /// MEMORY.md as it is now ("" = empty).
    #[serde(default)]
    pub memory: String,
}

/// Every `Job` field except `id`, `prompt_path`, `created_at`, `updated_at`,
/// `deleted_at`; `kronbot_id` is replaced by the bot's slug.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportJob {
    #[serde(default)]
    pub kind: JobKind,
    #[serde(default)]
    pub memory_access: MemoryAccess,
    #[serde(default)]
    pub env_mode: EnvMode,
    pub name: String,
    pub cron: String,
    pub enabled: bool,
    pub runtime: Option<RuntimeSpec>,
    pub model: Option<String>,
    pub cwd: Option<String>,
    pub allowed_tools: Option<Vec<String>>,
    pub mcp: Option<Vec<String>>,
    pub env: Option<BTreeMap<String, String>>,
    pub timeout_sec: i64,
    pub dangerously_skip_permissions: bool,
    pub post_run_hook: Option<String>,
    #[serde(default)]
    pub secret_keys: Vec<String>,
    pub run_once: bool,
    #[serde(default)]
    pub ask_first: bool,
    #[serde(default)]
    pub boxed: bool,
    #[serde(default)]
    pub box_folders: Vec<String>,
    /// The prompt file's text.
    pub prompt: String,
    /// The Kronbot's slug, or null.
    pub kronbot: Option<String>,
    /// Absolute (or `~/`) paths the job needs, for the import checklist.
    #[serde(default)]
    pub references: Vec<String>,
}

/// This machine's time zone: `TZ`, `/etc/timezone`, the `/etc/localtime`
/// link target, else the UTC offset now.
pub fn local_timezone() -> String {
    if let Ok(tz) = std::env::var("TZ") {
        let tz = tz.trim().trim_start_matches(':');
        if !tz.is_empty() {
            return tz.to_string();
        }
    }
    if let Ok(text) = std::fs::read_to_string("/etc/timezone") {
        let tz = text.trim();
        if !tz.is_empty() {
            return tz.to_string();
        }
    }
    if let Ok(target) = std::fs::read_link("/etc/localtime") {
        let target = target.to_string_lossy().into_owned();
        if let Some((_, name)) = target.split_once("zoneinfo/") {
            if !name.is_empty() {
                return name.to_string();
            }
        }
    }
    format!("UTC{}", chrono::Local::now().format("%:z"))
}

/// This machine's host name ("unknown" when it can't be read).
pub fn host_name() -> String {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        // SAFETY: the buffer is valid for its length; gethostname writes at
        // most that many bytes.
        let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
        if rc == 0 {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            let name = String::from_utf8_lossy(&buf[..end]).trim().to_string();
            if !name.is_empty() {
                return name;
            }
        }
    }
    std::env::var("HOSTNAME")
        .ok()
        .filter(|h| !h.trim().is_empty())
        .unwrap_or_else(|| "unknown".into())
}

/// `$HOME` ("" when unset).
pub fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

/// Absolute or `~/` paths in a prompt, by a simple pattern: a word that
/// starts with `~/`, or with `/` (not `//`) and has at least two segments
/// (`/a/b`). Quotes, brackets and trailing punctuation are trimmed. URLs
/// (`scheme://`), a lone `/`, one-segment words (`/x`, `/x/`, slash
/// commands) and regex-like words (`\`, `^`, `$`) are not paths.
pub fn prompt_paths(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in text.split(|c: char| c.is_whitespace() || "\"'`()<>[]{},;|".contains(c)) {
        let word = word.trim_end_matches(['.', ':', '!', '?']);
        if is_prompt_path(word) && !out.iter().any(|p| p == word) {
            out.push(word.to_string());
        }
    }
    out
}

fn is_prompt_path(word: &str) -> bool {
    if word.contains("://") || word.contains(['\\', '^', '$']) {
        return false;
    }
    if let Some(rest) = word.strip_prefix("~/") {
        return !rest.is_empty();
    }
    if !word.starts_with('/') || word.starts_with("//") {
        return false;
    }
    word.split('/').filter(|s| !s.is_empty()).count() >= 2
}

/// A reference as a path on this machine (`~/` against this `$HOME`).
pub fn expand(reference: &str) -> PathBuf {
    match reference.strip_prefix("~/") {
        Some(rest) => Path::new(&home()).join(rest),
        None => PathBuf::from(reference),
    }
}

/// Write `text` to `path` with mode 0600 (Unix): a new temp file in the same
/// folder, then a rename. Refuses an existing file unless `force`.
pub fn write_private(path: &Path, text: &str, force: bool) -> anyhow::Result<()> {
    use std::io::Write as _;
    if !force && std::fs::symlink_metadata(path).is_ok() {
        return Err(anyhow::Error::new(crate::exit::UsageError::new(format!(
            "{} already exists; pass --force to overwrite it",
            path.display()
        ))));
    }
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "export".into());
    let tmp = dir.join(format!(".{file_name}.tmp-{}", std::process::id()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let result = (|| -> std::io::Result<()> {
        let mut f = opts.open(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(anyhow::anyhow!("writing {}: {e}", path.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_paths_finds_absolute_and_home_paths() {
        let text = "Read /home/a/notes.md and `~/scripts/run.sh`, then (see /etc/x).\n\
                    Not https://example.com/a or // comment or / alone.";
        assert_eq!(
            prompt_paths(text),
            vec!["/home/a/notes.md", "~/scripts/run.sh", "/etc/x"]
        );
    }

    #[test]
    fn prompt_paths_on_real_looking_prompt_lines() {
        let cases: &[(&str, &[&str])] = &[
            // A space ends the word: the pattern cannot see a path with
            // spaces whole (a known limit, unchanged).
            (
                "Read ~/Obsidian/obsidian-brain/2 - Live Logs/ACTIONS_LOG.md first.",
                &["~/Obsidian/obsidian-brain/2"],
            ),
            (
                "Write the summary to /home/jace/notes/daily.md.",
                &["/home/jace/notes/daily.md"],
            ),
            (
                "Post it to https://ntfy.sh/my-topic/x and see http://localhost:8080/api/v1.",
                &[],
            ),
            ("Fetch file:///home/jace/report.html for the layout.", &[]),
            ("Use the docs at <https://docs.example.com/a/b>.", &[]),
            ("Split the path on / and keep the last part.", &[]),
            ("Run /compact when the context is long, or /help.", &[]),
            ("Match lines with /error/ or /^WARN.*$/ and /\\d+/.", &[]),
            (
                "Logs live in /var/log/kronloop/, backups in /data/backups.",
                &["/var/log/kronloop/", "/data/backups"],
            ),
            (
                "Check (/etc/ssh/sshd_config) and \"~/.config/app/settings.json\"!",
                &["/etc/ssh/sshd_config", "~/.config/app/settings.json"],
            ),
            ("Is /srv/www/index.html there?", &["/srv/www/index.html"]),
            ("Only ~/ itself, nothing after it.", &[]),
            ("Same file twice: /a/b.md and /a/b.md: once.", &["/a/b.md"]),
            ("A share: //server/share/x is not a local path.", &[]),
        ];
        for (line, want) in cases {
            assert_eq!(&prompt_paths(line), want, "line: {line}");
        }
    }
}
