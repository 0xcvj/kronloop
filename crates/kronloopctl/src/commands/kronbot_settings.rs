//! Shared parsing for `kronbot create` / `kronbot update` flags.
use crate::cli::KronbotSettings;
use std::io::Read as _;
use std::path::Path;

/// Read a file, or stdin when the path is `-`.
pub fn read_text(path: &Path) -> anyhow::Result<String> {
    if path.as_os_str() == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s)?;
        Ok(s)
    } else {
        Ok(std::fs::read_to_string(path)?)
    }
}

/// `none` → Some(None) (clear); value → Some(Some(v)); absent → None (keep).
pub fn clearable(v: &Option<String>) -> Option<Option<String>> {
    v.as_ref()
        .map(|s| if s == "none" { None } else { Some(s.clone()) })
}

/// Comma list; `none` clears. Empty items are dropped.
pub fn list(v: &Option<String>) -> Option<Option<Vec<String>>> {
    clearable(v).map(|o| {
        o.map(|s| {
            s.split(',')
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .map(str::to_owned)
                .collect()
        })
    })
}

pub fn memory_flag(s: &KronbotSettings) -> Option<bool> {
    s.memory.as_deref().map(|v| v == "on")
}

/// `--trust-policy` (clap already limits it to `standard` / `strict`).
pub fn trust_policy(
    s: &KronbotSettings,
) -> anyhow::Result<Option<kronloop_core::memory::trust::TrustPolicy>> {
    s.trust_policy
        .as_deref()
        .map(|v| {
            kronloop_core::memory::trust::TrustPolicy::parse(v)
                .ok_or_else(|| anyhow::anyhow!("--trust-policy must be standard or strict"))
        })
        .transpose()
}

/// Resolve only explicitly supplied flags; update retains the existing Codex options.
pub fn runtime_patch(
    args: &crate::cli::RuntimeArgs,
    existing: Option<&kronloop_core::runtime::RuntimeSpec>,
) -> anyhow::Result<Option<Option<kronloop_core::runtime::RuntimeSpec>>> {
    use kronloop_core::runtime::{LocalProvider, RuntimeKind, RuntimeSpec};
    if args.runtime.is_none() && args.codex_profile.is_none() && args.local_provider.is_none() {
        return Ok(None);
    }
    let kind = match args.runtime.as_deref() {
        Some("codex") => RuntimeKind::Codex,
        Some("gemini") => RuntimeKind::Retired(kronloop_core::runtime::RetiredRuntime::Gemini),
        Some("claude") => RuntimeKind::Claude,
        _ => existing.map_or(RuntimeKind::Claude, |s| s.kind),
    };
    if kind != RuntimeKind::Codex && (args.codex_profile.is_some() || args.local_provider.is_some())
    {
        return Err(clap::Error::raw(clap::error::ErrorKind::ArgumentConflict,
            "--codex-profile / --local-provider require --runtime codex (or an existing Codex runtime on update)").into());
    }
    if kind == RuntimeKind::Claude {
        return Ok(Some(None));
    }
    let mut spec = existing
        .filter(|s| s.kind == kind)
        .cloned()
        .unwrap_or(RuntimeSpec {
            kind,
            codex_profile: None,
            local_provider: None,
        });
    if let Some(profile) = &args.codex_profile {
        spec.codex_profile = (profile != "none").then(|| profile.clone());
    }
    if let Some(provider) = &args.local_provider {
        spec.local_provider = match provider.as_str() {
            "ollama" => Some(LocalProvider::Ollama),
            "lmstudio" => Some(LocalProvider::Lmstudio),
            _ => None,
        };
    }
    kronloop_core::runtime::validate_runtime(&spec)?;
    Ok(Some(Some(spec)))
}
