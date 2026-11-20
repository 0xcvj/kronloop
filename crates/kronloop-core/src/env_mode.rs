//! Child-process environment for an agent run.
//!
//! `inherit` passes the runner's whole environment through (plus the job's own
//! `env`), exactly as kronloop did before layout 2. `clean` passes only the
//! allowlist of spec Appendix H.3: a fixed set of host variables (and `LC_*`
//! by prefix), the sign-in variables of the one runtime in use, and the job's
//! own `env` on top — so a bot CLI cannot inherit the gateway's Telegram
//! token, the keyring's D-Bus address, an SSH agent socket or another
//! runtime's API key.

use std::collections::BTreeMap;

use crate::job::EnvMode;
use crate::runtime::RuntimeKind;

/// Marker the runner sets on every agent child so in-run surfaces (identity
/// edits, `set-file`) can refuse to run as if they were the owner.
pub const RUN_ID_VAR: &str = "KRONLOOP_RUN_ID";

/// D-Bus session bus address forced on every `clean` child. `XDG_RUNTIME_DIR`
/// stays on the allowlist, and D-Bus clients fall back to
/// `$XDG_RUNTIME_DIR/bus` when the address is unset, which would reach the
/// session bus (and the keyring). A dead address stops that fallback.
const CLEAN_DBUS_ADDRESS: &str = "disabled:";

/// Host variables passed through in `clean` mode by exact name. `LC_*` is
/// matched by prefix in [`child_env`], not listed here.
const CLEAN_ALLOWLIST: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "TZ",
    "TERM",
    "TMPDIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_RUNTIME_DIR",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    // A path, not a secret: an in-run `kronloopctl` must reach the same data
    // dir as its runner (a preview's own data dir, a test's temp dir).
    "KRONLOOP_DATA_DIR",
];

/// Sign-in variables of a single runtime. In `clean` mode only the ones of the
/// runtime actually in use are passed; the others are dropped so a bot on one
/// provider never sees another provider's key.
fn signin_vars(runtime: RuntimeKind) -> &'static [&'static str] {
    match runtime {
        RuntimeKind::Claude => &[
            "ANTHROPIC_API_KEY",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDE_CONFIG_DIR",
        ],
        RuntimeKind::Codex => &["OPENAI_API_KEY", "CODEX_HOME"],
        RuntimeKind::Gemini => &["GEMINI_API_KEY"],
    }
}

/// Build the environment for an agent child.
///
/// * `Inherit`: `host` with `job_env` layered on top (the pre-layout-2
///   behaviour).
/// * `Clean`: only the Appendix H.3 allowlist drawn from `host` (`LC_*` by
///   prefix, plus the sign-in variables of `runtime`), plus
///   `DBUS_SESSION_BUS_ADDRESS=disabled:` whatever the host had, then
///   `job_env` on top.
///
/// The `KRONLOOP_RUN_ID` / `KRONLOOP_RUN_TRIGGER` markers are added by the
/// runner after this, in both modes; `clean` additionally clears the child's
/// inherited environment before applying this map.
pub fn child_env(
    mode: EnvMode,
    host: &BTreeMap<String, String>,
    runtime: RuntimeKind,
    job_env: Option<&BTreeMap<String, String>>,
) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    match mode {
        EnvMode::Inherit => {
            out.extend(host.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        EnvMode::Clean => {
            let signin = signin_vars(runtime);
            for (key, value) in host {
                let keep = CLEAN_ALLOWLIST.contains(&key.as_str())
                    || key.starts_with("LC_")
                    || signin.contains(&key.as_str());
                if keep {
                    out.insert(key.clone(), value.clone());
                }
            }
            out.insert(
                "DBUS_SESSION_BUS_ADDRESS".to_string(),
                CLEAN_DBUS_ADDRESS.to_string(),
            );
        }
    }
    if let Some(job_env) = job_env {
        for (key, value) in job_env {
            out.insert(key.clone(), value.clone());
        }
    }
    out
}

/// True when this process is an agent run child (the runner set
/// [`RUN_ID_VAR`]). Identity-field edits are refused while this holds; the
/// refusal itself is wired in Task 5.
pub fn in_run() -> bool {
    std::env::var_os(RUN_ID_VAR).is_some_and(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::RuntimeKind;

    fn host() -> BTreeMap<String, String> {
        let mut h = BTreeMap::new();
        for (k, v) in [
            ("PATH", "/usr/bin:/bin"),
            ("HOME", "/home/bot"),
            ("USER", "bot"),
            ("LANG", "en_US.UTF-8"),
            ("LC_ALL", "en_US.UTF-8"),
            ("LC_TIME", "nl_NL.UTF-8"),
            ("TZ", "UTC"),
            ("TELEGRAM_BOT_TOKEN", "secret-telegram"),
            ("SSH_AUTH_SOCK", "/run/user/1000/ssh"),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
            ("OPENAI_API_KEY", "sk-openai"),
            ("ANTHROPIC_API_KEY", "sk-anthropic"),
            ("CLAUDE_CODE_OAUTH_TOKEN", "oauth-claude"),
            ("GEMINI_API_KEY", "gkey"),
        ] {
            h.insert(k.to_string(), v.to_string());
        }
        h
    }

    fn job_env() -> BTreeMap<String, String> {
        let mut j = BTreeMap::new();
        j.insert("MY_JOB_VAR".to_string(), "job-value".to_string());
        j
    }

    #[test]
    fn clean_env_drops_host_secrets_keeps_path_home() {
        let out = child_env(
            EnvMode::Clean,
            &host(),
            RuntimeKind::Claude,
            Some(&job_env()),
        );
        for dropped in ["TELEGRAM_BOT_TOKEN", "SSH_AUTH_SOCK", "OPENAI_API_KEY"] {
            assert!(
                !out.contains_key(dropped),
                "{dropped} leaked into clean env"
            );
        }
        // The host bus address is replaced by a dead one, so D-Bus clients
        // never fall back to $XDG_RUNTIME_DIR/bus.
        assert_eq!(
            out.get("DBUS_SESSION_BUS_ADDRESS").map(String::as_str),
            Some("disabled:")
        );
        assert_eq!(out.get("PATH").map(String::as_str), Some("/usr/bin:/bin"));
        assert_eq!(out.get("HOME").map(String::as_str), Some("/home/bot"));
        assert_eq!(out.get("LC_ALL").map(String::as_str), Some("en_US.UTF-8"));
        assert_eq!(out.get("MY_JOB_VAR").map(String::as_str), Some("job-value"));
        assert_eq!(
            out.get("ANTHROPIC_API_KEY").map(String::as_str),
            Some("sk-anthropic")
        );
    }

    #[test]
    fn clean_env_disables_dbus_when_host_has_none_or_empty() {
        let mut unset = host();
        unset.remove("DBUS_SESSION_BUS_ADDRESS");
        unset.insert("XDG_RUNTIME_DIR".to_string(), "/run/user/1000".to_string());
        let out = child_env(EnvMode::Clean, &unset, RuntimeKind::Claude, None);
        assert_eq!(
            out.get("DBUS_SESSION_BUS_ADDRESS").map(String::as_str),
            Some("disabled:")
        );
        assert_eq!(
            out.get("XDG_RUNTIME_DIR").map(String::as_str),
            Some("/run/user/1000")
        );

        let mut empty = host();
        empty.insert("DBUS_SESSION_BUS_ADDRESS".to_string(), String::new());
        let out = child_env(EnvMode::Clean, &empty, RuntimeKind::Codex, None);
        assert_eq!(
            out.get("DBUS_SESSION_BUS_ADDRESS").map(String::as_str),
            Some("disabled:")
        );
    }

    #[test]
    fn clean_env_keeps_only_own_runtime_signin() {
        let claude = child_env(EnvMode::Clean, &host(), RuntimeKind::Claude, None);
        assert!(claude.contains_key("ANTHROPIC_API_KEY"));
        assert!(claude.contains_key("CLAUDE_CODE_OAUTH_TOKEN"));
        assert!(!claude.contains_key("OPENAI_API_KEY"));
        assert!(!claude.contains_key("GEMINI_API_KEY"));

        let codex = child_env(EnvMode::Clean, &host(), RuntimeKind::Codex, None);
        assert!(codex.contains_key("OPENAI_API_KEY"));
        assert!(!codex.contains_key("ANTHROPIC_API_KEY"));
        assert!(!codex.contains_key("CLAUDE_CODE_OAUTH_TOKEN"));
        assert!(!codex.contains_key("GEMINI_API_KEY"));

        let gemini = child_env(EnvMode::Clean, &host(), RuntimeKind::Gemini, None);
        assert!(gemini.contains_key("GEMINI_API_KEY"));
        assert!(!gemini.contains_key("ANTHROPIC_API_KEY"));
        assert!(!gemini.contains_key("OPENAI_API_KEY"));
    }

    #[test]
    fn inherit_mode_env_unchanged() {
        // Golden: inherit passes the whole host through (markers and secrets
        // included) with the job's own env layered on, dropping nothing.
        let mut h = host();
        h.insert("KRONLOOP_RUN_TRIGGER".to_string(), "scheduled".to_string());
        h.insert(RUN_ID_VAR.to_string(), "run-123".to_string());
        let out = child_env(EnvMode::Inherit, &h, RuntimeKind::Claude, Some(&job_env()));
        let mut expected = h.clone();
        for (k, v) in job_env() {
            expected.insert(k, v);
        }
        assert_eq!(out, expected);
    }

    #[test]
    fn clean_env_passes_runner_data_dir() {
        let mut h = host();
        h.insert(
            "KRONLOOP_DATA_DIR".to_string(),
            "/tmp/preview-data".to_string(),
        );
        let out = child_env(EnvMode::Clean, &h, RuntimeKind::Claude, None);
        assert_eq!(
            out.get("KRONLOOP_DATA_DIR").map(String::as_str),
            Some("/tmp/preview-data")
        );
        // Not set on the runner: not invented.
        let out = child_env(EnvMode::Clean, &host(), RuntimeKind::Claude, None);
        assert!(!out.contains_key("KRONLOOP_DATA_DIR"));
    }
}
