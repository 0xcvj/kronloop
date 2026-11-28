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
use crate::ollama;
use crate::runtime::{RuntimeKind, RuntimeSpec};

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
        #[cfg(feature = "codex")]
        RuntimeKind::Codex => &["OPENAI_API_KEY", "CODEX_HOME"],
        // Never started (the runner refuses unsupported runtimes first).
        _ => &[],
    }
}

/// Host variables a local (Ollama) run keeps in `clean` mode on top of the
/// allowlist: Claude keeps its config folder, but no Anthropic sign-in.
const LOCAL_CLEAN_KEEP: &[&str] = &["CLAUDE_CONFIG_DIR"];

/// Build the environment for an agent child.
///
/// Subscription (any non-local `spec`):
/// * `Inherit`: `host` with `job_env` layered on top (the pre-layout-2
///   behaviour).
/// * `Clean`: only the Appendix H.3 allowlist drawn from `host` (`LC_*` by
///   prefix, plus the sign-in variables of `spec.kind`), plus
///   `DBUS_SESSION_BUS_ADDRESS=disabled:` whatever the host had, then
///   `job_env` on top.
///
/// Local (`spec.is_local()`, spec §4.2/§4.9): as above, but every
/// [`ollama::is_reserved_for_local`] name is dropped from `host` and from
/// `job_env`, clean mode keeps only `CLAUDE_CONFIG_DIR` of the Claude sign-in
/// variables, and [`ollama::local_env`] for `model` is applied last, so
/// nothing can point the run back at Anthropic.
///
/// The `KRONLOOP_RUN_ID` / `KRONLOOP_RUN_TRIGGER` markers are added by the
/// runner after this, in both modes; `clean` additionally clears the child's
/// inherited environment before applying this map.
pub fn child_env(
    mode: EnvMode,
    host: &BTreeMap<String, String>,
    spec: &RuntimeSpec,
    model: Option<&str>,
    job_env: Option<&BTreeMap<String, String>>,
) -> BTreeMap<String, String> {
    let local = spec.is_local();
    let reserved = |key: &str| local && ollama::is_reserved_for_local(key);
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    match mode {
        EnvMode::Inherit => {
            out.extend(
                host.iter()
                    .filter(|(k, _)| !reserved(k))
                    .map(|(k, v)| (k.clone(), v.clone())),
            );
        }
        EnvMode::Clean => {
            let signin = if local {
                LOCAL_CLEAN_KEEP
            } else {
                signin_vars(spec.kind)
            };
            for (key, value) in host {
                let keep = CLEAN_ALLOWLIST.contains(&key.as_str())
                    || key.starts_with("LC_")
                    || signin.contains(&key.as_str());
                if keep && !reserved(key) {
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
            if !reserved(key) {
                out.insert(key.clone(), value.clone());
            }
        }
    }
    if local {
        for (key, value) in ollama::local_env(model.unwrap_or("")) {
            out.insert(key.to_string(), value);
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
            &RuntimeSpec::claude(),
            None,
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
        let out = child_env(EnvMode::Clean, &unset, &RuntimeSpec::claude(), None, None);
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
        let out = child_env(EnvMode::Clean, &empty, &RuntimeSpec::claude(), None, None);
        assert_eq!(
            out.get("DBUS_SESSION_BUS_ADDRESS").map(String::as_str),
            Some("disabled:")
        );
    }

    #[test]
    fn clean_env_keeps_only_own_runtime_signin() {
        let claude = child_env(EnvMode::Clean, &host(), &RuntimeSpec::claude(), None, None);
        assert!(claude.contains_key("ANTHROPIC_API_KEY"));
        assert!(claude.contains_key("CLAUDE_CODE_OAUTH_TOKEN"));
        assert!(!claude.contains_key("OPENAI_API_KEY"));
        assert!(!claude.contains_key("GEMINI_API_KEY"));
    }

    #[cfg(feature = "codex")]
    #[test]
    fn clean_env_codex_keeps_only_codex_signin() {
        let spec = RuntimeSpec {
            kind: RuntimeKind::Codex,
            codex_profile: None,
            local_provider: None,
        };
        let codex = child_env(EnvMode::Clean, &host(), &spec, None, None);
        assert!(codex.contains_key("OPENAI_API_KEY"));
        assert!(!codex.contains_key("ANTHROPIC_API_KEY"));
        assert!(!codex.contains_key("CLAUDE_CODE_OAUTH_TOKEN"));
        assert!(!codex.contains_key("GEMINI_API_KEY"));
    }

    #[cfg(not(feature = "codex"))]
    #[test]
    fn clean_env_codex_gets_no_signin_without_feature() {
        let spec = RuntimeSpec {
            kind: RuntimeKind::Codex,
            codex_profile: None,
            local_provider: None,
        };
        let codex = child_env(EnvMode::Clean, &host(), &spec, None, None);
        for k in [
            "OPENAI_API_KEY",
            "ANTHROPIC_API_KEY",
            "CLAUDE_CODE_OAUTH_TOKEN",
        ] {
            assert!(!codex.contains_key(k), "{k}");
        }
    }

    fn get<'a>(out: &'a BTreeMap<String, String>, k: &str) -> Option<&'a str> {
        out.get(k).map(String::as_str)
    }

    fn anthropic_host() -> BTreeMap<String, String> {
        let mut h = host();
        for (k, v) in [
            ("ANTHROPIC_BASE_URL", "https://api.anthropic.com"),
            ("ANTHROPIC_MODEL", "opus"),
            ("CLAUDE_CODE_OAUTH_TOKEN", "x"),
            ("CLAUDE_CODE_USE_BEDROCK", "1"),
            ("CLAUDE_CONFIG_DIR", "/c"),
            ("HOME", "/h"),
        ] {
            h.insert(k.to_string(), v.to_string());
        }
        h
    }

    fn assert_local_env(out: &BTreeMap<String, String>, model: &str) {
        for (k, v) in ollama::local_env(model) {
            assert_eq!(get(out, k), Some(v.as_str()), "{k}");
        }
        assert!(!out.contains_key("ANTHROPIC_MODEL"));
        assert!(!out.contains_key("CLAUDE_CODE_OAUTH_TOKEN"));
        assert_eq!(get(out, "ANTHROPIC_API_KEY"), Some(""));
    }

    #[test]
    fn local_env_inherit_strips_anthropic() {
        let out = child_env(
            EnvMode::Inherit,
            &anthropic_host(),
            &RuntimeSpec::ollama(),
            Some("qwen3:4b"),
            None,
        );
        assert_local_env(&out, "qwen3:4b");
        assert_eq!(
            get(&out, "ANTHROPIC_BASE_URL"),
            Some("http://127.0.0.1:11434")
        );
        assert_eq!(get(&out, "CLAUDE_CODE_USE_BEDROCK"), Some(""));
        assert_eq!(get(&out, "CLAUDE_CONFIG_DIR"), Some("/c"));
        assert_eq!(get(&out, "HOME"), Some("/h"));
        assert_eq!(get(&out, "CLAUDE_CODE_SUBAGENT_MODEL"), Some("qwen3:4b"));
        // Other host vars pass in inherit mode as today.
        assert_eq!(get(&out, "TELEGRAM_BOT_TOKEN"), Some("secret-telegram"));
    }

    #[test]
    fn local_env_clean_keeps_config_dir_only() {
        let out = child_env(
            EnvMode::Clean,
            &anthropic_host(),
            &RuntimeSpec::ollama(),
            Some("qwen3:4b"),
            None,
        );
        assert_local_env(&out, "qwen3:4b");
        assert_eq!(get(&out, "CLAUDE_CONFIG_DIR"), Some("/c"));
        assert_eq!(get(&out, "DBUS_SESSION_BUS_ADDRESS"), Some("disabled:"));
        assert!(!out.contains_key("TELEGRAM_BOT_TOKEN"));
        assert!(!out.contains_key("OPENAI_API_KEY"));
    }

    #[test]
    fn local_env_job_env_cannot_override() {
        let mut job = BTreeMap::new();
        job.insert("ANTHROPIC_BASE_URL".to_string(), "http://evil".to_string());
        job.insert("CLAUDE_CODE_OAUTH_TOKEN".to_string(), "t".to_string());
        job.insert("FOO".to_string(), "1".to_string());
        for mode in [EnvMode::Inherit, EnvMode::Clean] {
            let out = child_env(mode, &host(), &RuntimeSpec::ollama(), Some("m"), Some(&job));
            assert_eq!(
                get(&out, "ANTHROPIC_BASE_URL"),
                Some("http://127.0.0.1:11434")
            );
            assert!(!out.contains_key("CLAUDE_CODE_OAUTH_TOKEN"));
            assert_eq!(get(&out, "FOO"), Some("1"));
        }
    }

    #[test]
    fn local_env_without_model_uses_empty_name() {
        let out = child_env(EnvMode::Clean, &host(), &RuntimeSpec::ollama(), None, None);
        assert_eq!(get(&out, "CLAUDE_CODE_SUBAGENT_MODEL"), Some(""));
    }

    #[test]
    fn subscription_env_unchanged_by_model() {
        // The model never reaches a subscription run's env.
        for mode in [EnvMode::Inherit, EnvMode::Clean] {
            let a = child_env(mode, &anthropic_host(), &RuntimeSpec::claude(), None, None);
            let b = child_env(
                mode,
                &anthropic_host(),
                &RuntimeSpec::claude(),
                Some("sonnet"),
                None,
            );
            assert_eq!(a, b);
            assert!(!a.contains_key("CLAUDE_CODE_SUBAGENT_MODEL"));
        }
    }

    #[test]
    fn inherit_mode_env_unchanged() {
        // Golden: inherit passes the whole host through (markers and secrets
        // included) with the job's own env layered on, dropping nothing.
        let mut h = host();
        h.insert("KRONLOOP_RUN_TRIGGER".to_string(), "scheduled".to_string());
        h.insert(RUN_ID_VAR.to_string(), "run-123".to_string());
        let out = child_env(
            EnvMode::Inherit,
            &h,
            &RuntimeSpec::claude(),
            None,
            Some(&job_env()),
        );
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
        let out = child_env(EnvMode::Clean, &h, &RuntimeSpec::claude(), None, None);
        assert_eq!(
            out.get("KRONLOOP_DATA_DIR").map(String::as_str),
            Some("/tmp/preview-data")
        );
        // Not set on the runner: not invented.
        let out = child_env(EnvMode::Clean, &host(), &RuntimeSpec::claude(), None, None);
        assert!(!out.contains_key("KRONLOOP_DATA_DIR"));
    }
}
