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

/// What the runtime flags ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeChoice {
    /// `--runtime inherit`: no own runtime (`null`): a job runs like its
    /// Kronbot, a Kronbot on the default (Claude Code, subscription).
    Inherit,
    /// `--runtime claude` alone: Claude Code on the subscription, stored as
    /// `null` where that already means the subscription.
    Subscription,
    /// Stored as given (a local spec, Codex, or an explicit subscription from
    /// `--local-provider none`).
    Spec(kronloop_core::runtime::RuntimeSpec),
}

impl RuntimeChoice {
    /// The value for a Kronbot's `default_runtime`.
    pub fn for_bot(self) -> Option<kronloop_core::runtime::RuntimeSpec> {
        match self {
            Self::Inherit | Self::Subscription => None,
            Self::Spec(spec) => Some(spec),
        }
    }

    /// The value for a job's `runtime`. `null` inherits the bot's runtime, so
    /// the subscription is written out when the bot runs something else.
    pub fn for_job(
        self,
        inherited: Option<&kronloop_core::runtime::RuntimeSpec>,
    ) -> Option<kronloop_core::runtime::RuntimeSpec> {
        use kronloop_core::runtime::RuntimeSpec;
        match self {
            Self::Inherit => None,
            Self::Subscription => inherited
                .is_some_and(|s| *s != RuntimeSpec::claude())
                .then(RuntimeSpec::claude),
            Self::Spec(spec) => Some(spec),
        }
    }
}

fn usage(message: &str) -> anyhow::Error {
    anyhow::Error::new(crate::exit::UsageError::new(message))
}

/// Resolve only explicitly supplied flags; update retains the existing Codex
/// options. `existing` is the runtime the job or bot runs on now.
pub fn runtime_patch(
    args: &crate::cli::RuntimeArgs,
    existing: Option<&kronloop_core::runtime::RuntimeSpec>,
) -> anyhow::Result<Option<RuntimeChoice>> {
    use kronloop_core::runtime::{validate_runtime, LocalProvider, RuntimeKind, RuntimeSpec};
    if !args.any() {
        return Ok(None);
    }
    let bare = |kind| RuntimeSpec {
        kind,
        codex_profile: None,
        local_provider: None,
    };
    let kind = match args.runtime.as_deref() {
        Some("inherit") => {
            if args.local_provider.is_some() || args.codex_profile().is_some() {
                return Err(usage(
                    "--runtime inherit can't be combined with --local-provider or --codex-profile",
                ));
            }
            return Ok(Some(RuntimeChoice::Inherit));
        }
        Some("codex") => RuntimeKind::Codex,
        Some("gemini") => RuntimeKind::Retired(kronloop_core::runtime::RetiredRuntime::Gemini),
        Some(_) => RuntimeKind::Claude,
        None => existing.map_or(RuntimeKind::Claude, |s| s.kind),
    };
    // A kind this build can't run gets its own message ("Gemini is no longer
    // supported", "Codex is not available in this build") before anything else.
    validate_runtime(&bare(kind))?;
    if kind != RuntimeKind::Codex && args.codex_profile().is_some() {
        return Err(usage(
            "--codex-profile requires --runtime codex (or an existing Codex runtime on update)",
        ));
    }
    let provider = match args.local_provider.as_deref() {
        Some("ollama") => Some(Some(LocalProvider::Ollama)),
        Some("lmstudio") => Some(Some(LocalProvider::Lmstudio)),
        Some(_) => Some(None),
        None => None,
    };
    let mut spec = if kind == RuntimeKind::Claude && args.runtime.is_some() {
        // `--runtime claude` starts from the subscription.
        bare(kind)
    } else {
        existing
            .filter(|s| s.kind == kind)
            .cloned()
            .unwrap_or_else(|| bare(kind))
    };
    if let Some(profile) = args.codex_profile() {
        spec.codex_profile = (profile != "none").then(|| profile.to_string());
    }
    if let Some(provider) = provider {
        spec.local_provider = provider;
    }
    validate_runtime(&spec)?;
    if kind == RuntimeKind::Claude && provider.is_none() && spec == RuntimeSpec::claude() {
        return Ok(Some(RuntimeChoice::Subscription));
    }
    Ok(Some(RuntimeChoice::Spec(spec)))
}

/// One line naming the runtime: "Claude Code (subscription)", "Claude Code ·
/// Ollama · <model>", or why this build won't run it.
pub fn runtime_label(spec: &kronloop_core::runtime::RuntimeSpec, model: Option<&str>) -> String {
    use kronloop_core::runtime::{runtime_support, LocalProvider, RuntimeKind};
    if let Err(unsupported) = runtime_support(spec) {
        return unsupported.message.to_string();
    }
    let model = model.filter(|m| !m.is_empty());
    let cli = if spec.kind == RuntimeKind::Codex {
        "Codex"
    } else {
        "Claude Code"
    };
    match (spec.local_provider, model) {
        (Some(p), m) => {
            let provider = match p {
                LocalProvider::Ollama => "Ollama",
                LocalProvider::Lmstudio => "LM Studio",
            };
            match m {
                Some(m) => format!("{cli} · {provider} · {m}"),
                None => format!("{cli} · {provider}"),
            }
        }
        (None, _) if spec.kind == RuntimeKind::Claude => format!("{cli} (subscription)"),
        (None, _) => cli.to_string(),
    }
}

/// [`runtime_label`] for a job: its own runtime, else its Kronbot's; its own
/// model, else the bot's default model when the runtimes match.
pub fn job_runtime_label(
    job: &kronloop_core::job::Job,
    bot: Option<&kronloop_core::kronbot::Kronbot>,
) -> String {
    use kronloop_core::runtime::{same_runtime, RuntimeSpec};
    let spec = kronloop_core::kronbot::invocation::effective_runtime_of(job.runtime.as_ref(), bot);
    let bot_model = bot
        .filter(|b| {
            let bot_spec = b
                .default_runtime
                .clone()
                .unwrap_or_else(RuntimeSpec::claude);
            same_runtime(&bot_spec, &spec)
        })
        .and_then(|b| b.default_model.as_deref());
    let model = job.model.as_deref().filter(|m| !m.is_empty()).or(bot_model);
    runtime_label(&spec, model)
}
