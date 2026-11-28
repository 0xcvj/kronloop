use crate::{CoreError, CoreResult};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The CLI a job or Kronbot runs on.
///
/// Stored as a lowercase string. `Codex` exists in every build so old rows
/// parse; without the `codex` feature it is refused at run time. Kinds this
/// build no longer runs (`gemini`, or any string it doesn't know) read into
/// [`RuntimeKind::Retired`] instead of failing, so job and bot lists still load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeKind {
    Claude,
    Codex,
    Retired(RetiredRuntime),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetiredRuntime {
    Gemini,
    Unknown,
}

impl RuntimeKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Retired(RetiredRuntime::Gemini) => "gemini",
            Self::Retired(RetiredRuntime::Unknown) => "unknown",
        }
    }
}

impl Serialize for RuntimeKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for RuntimeKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Ok(match s.as_str() {
            "claude" => Self::Claude,
            "codex" => Self::Codex,
            "gemini" => Self::Retired(RetiredRuntime::Gemini),
            _ => Self::Retired(RetiredRuntime::Unknown),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LocalProvider {
    Ollama,
    /// Only ever worked through Codex `--oss`; accepted only with the `codex`
    /// feature on a Codex runtime. Kept so old rows parse.
    Lmstudio,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeSpec {
    pub kind: RuntimeKind,
    #[serde(default)]
    pub codex_profile: Option<String>,
    #[serde(default)]
    pub local_provider: Option<LocalProvider>,
}

impl RuntimeSpec {
    /// Claude Code on the subscription.
    pub fn claude() -> Self {
        Self {
            kind: RuntimeKind::Claude,
            codex_profile: None,
            local_provider: None,
        }
    }

    /// Claude Code on a local model served by Ollama.
    pub fn ollama() -> Self {
        Self {
            kind: RuntimeKind::Claude,
            codex_profile: None,
            local_provider: Some(LocalProvider::Ollama),
        }
    }

    /// Claude Code on a local Ollama model (gets the `ollama::local_env`).
    pub fn is_local(&self) -> bool {
        self.kind == RuntimeKind::Claude && self.local_provider == Some(LocalProvider::Ollama)
    }
}

impl RuntimeKind {
    pub fn binary(self) -> &'static str {
        self.as_str()
    }
}

/// Why this build won't run a runtime spec.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unsupported {
    /// `gemini`, `codex`, `lmstudio` or `unknown` (the `runtime_unsupported:`
    /// detail of a refused run).
    pub detail: &'static str,
    /// The line shown to the user.
    pub message: &'static str,
}

const GEMINI: Unsupported = Unsupported {
    detail: "gemini",
    message: "Gemini is no longer supported",
};
#[cfg(not(feature = "codex"))]
const CODEX: Unsupported = Unsupported {
    detail: "codex",
    message: "Codex is not available in this build",
};
const LMSTUDIO: Unsupported = Unsupported {
    detail: "lmstudio",
    message: "LM Studio is not supported; use ollama",
};
const UNKNOWN: Unsupported = Unsupported {
    detail: "unknown",
    message: "This runtime is not supported",
};

/// Whether this build can run `spec`. Every entry point (save, run, health)
/// asks this one check.
pub fn runtime_support(spec: &RuntimeSpec) -> Result<(), Unsupported> {
    match spec.kind {
        RuntimeKind::Retired(RetiredRuntime::Gemini) => return Err(GEMINI),
        RuntimeKind::Retired(RetiredRuntime::Unknown) => return Err(UNKNOWN),
        #[cfg(not(feature = "codex"))]
        RuntimeKind::Codex => return Err(CODEX),
        _ => {}
    }
    if spec.local_provider == Some(LocalProvider::Lmstudio)
        && (!cfg!(feature = "codex") || spec.kind != RuntimeKind::Codex)
    {
        return Err(LMSTUDIO);
    }
    Ok(())
}

/// Same CLI and same local provider: the rule for inheriting a Kronbot's
/// default model, so a subscription model never lands on a local job and
/// the other way round.
pub fn same_runtime(a: &RuntimeSpec, b: &RuntimeSpec) -> bool {
    a.kind == b.kind && a.local_provider == b.local_provider
}

/// The runtime kinds this build can save and run.
pub fn supported_runtimes() -> &'static [&'static str] {
    #[cfg(feature = "codex")]
    {
        &["claude", "codex"]
    }
    #[cfg(not(feature = "codex"))]
    {
        &["claude"]
    }
}

pub fn validate_runtime(spec: &RuntimeSpec) -> CoreResult<()> {
    let invalid = |message: &str| CoreError::Validation {
        field: "runtime".into(),
        message: message.into(),
    };
    runtime_support(spec).map_err(|u| invalid(u.message))?;
    if spec.kind != RuntimeKind::Codex && spec.codex_profile.is_some() {
        return Err(invalid("codex_profile requires the Codex runtime"));
    }
    if let Some(profile) = &spec.codex_profile {
        if !(1..=64).contains(&profile.len())
            || !profile
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err(invalid(
                "codex_profile must contain 1–64 letters, digits, `-` or `_`",
            ));
        }
    }
    Ok(())
}

/// A local spec needs a model name (the Ollama model to run).
pub fn validate_local_model(spec: &RuntimeSpec, model: Option<&str>) -> CoreResult<()> {
    if spec.is_local() && model.is_none_or(str::is_empty) {
        return Err(CoreError::Validation {
            field: "model".into(),
            message: "A local model needs a model name".into(),
        });
    }
    Ok(())
}

pub fn validate_model(field: &str, model: &str) -> CoreResult<()> {
    if model.starts_with('-') || model.chars().any(char::is_whitespace) {
        return Err(CoreError::Validation {
            field: field.into(),
            message: "must not start with `-` or contain whitespace".into(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CoreError;
    #[test]
    fn runtime_spec_json_roundtrip() {
        let json =
            serde_json::json!({"kind":"codex","codex_profile":"qwen","local_provider":"ollama"});
        let spec: RuntimeSpec = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(serde_json::to_value(spec).unwrap(), json);
        let local =
            serde_json::json!({"kind":"claude","codex_profile":null,"local_provider":"ollama"});
        assert_eq!(serde_json::to_value(RuntimeSpec::ollama()).unwrap(), local);
    }
    #[test]
    fn retired_kinds_parse_and_roundtrip() {
        let gemini: RuntimeSpec = serde_json::from_str(r#"{"kind":"gemini"}"#).unwrap();
        assert_eq!(gemini.kind, RuntimeKind::Retired(RetiredRuntime::Gemini));
        assert_eq!(serde_json::to_value(gemini).unwrap()["kind"], "gemini");
        let foo: RuntimeSpec = serde_json::from_str(r#"{"kind":"foo"}"#).unwrap();
        assert_eq!(foo.kind, RuntimeKind::Retired(RetiredRuntime::Unknown));
        assert_eq!(serde_json::to_value(foo).unwrap()["kind"], "unknown");
        let lm: RuntimeSpec =
            serde_json::from_str(r#"{"kind":"codex","local_provider":"lmstudio"}"#).unwrap();
        assert_eq!(lm.kind, RuntimeKind::Codex);
        assert_eq!(lm.local_provider, Some(LocalProvider::Lmstudio));
        // A bare kind (consolidation_runtime style) parses too.
        let k: RuntimeKind = serde_json::from_str(r#""gemini""#).unwrap();
        assert_eq!(k, RuntimeKind::Retired(RetiredRuntime::Gemini));
        assert!(serde_json::from_str::<RuntimeKind>("3").is_err());
    }
    fn spec(kind: RuntimeKind, profile: Option<&str>) -> RuntimeSpec {
        RuntimeSpec {
            kind,
            codex_profile: profile.map(str::to_owned),
            local_provider: None,
        }
    }
    fn message(spec: &RuntimeSpec) -> String {
        match validate_runtime(spec) {
            Err(CoreError::Validation { field, message }) if field == "runtime" => message,
            other => panic!("expected a runtime validation error, got {other:?}"),
        }
    }
    #[test]
    fn support_check() {
        let gemini = spec(RuntimeKind::Retired(RetiredRuntime::Gemini), None);
        let u = runtime_support(&gemini).unwrap_err();
        assert_eq!(u.detail, "gemini");
        assert_eq!(u.message, "Gemini is no longer supported");
        assert_eq!(message(&gemini), "Gemini is no longer supported");
        let unknown = spec(RuntimeKind::Retired(RetiredRuntime::Unknown), None);
        assert_eq!(runtime_support(&unknown).unwrap_err().detail, "unknown");
        assert_eq!(message(&unknown), "This runtime is not supported");
        #[cfg(not(feature = "codex"))]
        {
            let codex = spec(RuntimeKind::Codex, None);
            let u = runtime_support(&codex).unwrap_err();
            assert_eq!(u.detail, "codex");
            assert_eq!(u.message, "Codex is not available in this build");
        }
        let mut lm = RuntimeSpec::claude();
        lm.local_provider = Some(LocalProvider::Lmstudio);
        let u = runtime_support(&lm).unwrap_err();
        assert_eq!(u.detail, "lmstudio");
        assert_eq!(u.message, "LM Studio is not supported; use ollama");
        runtime_support(&RuntimeSpec::ollama()).unwrap();
        runtime_support(&RuntimeSpec::claude()).unwrap();
        validate_runtime(&RuntimeSpec::ollama()).unwrap();
        validate_runtime(&RuntimeSpec::claude()).unwrap();
    }
    #[cfg(feature = "codex")]
    #[test]
    fn support_check_with_codex_feature() {
        runtime_support(&spec(RuntimeKind::Codex, None)).unwrap();
        let mut lm = spec(RuntimeKind::Codex, None);
        lm.local_provider = Some(LocalProvider::Lmstudio);
        runtime_support(&lm).unwrap();
        lm.local_provider = Some(LocalProvider::Ollama);
        validate_runtime(&lm).unwrap();
        assert_eq!(supported_runtimes(), ["claude", "codex"]);
    }
    #[cfg(not(feature = "codex"))]
    #[test]
    fn supported_runtimes_default_build() {
        assert_eq!(supported_runtimes(), ["claude"]);
    }
    #[test]
    fn local_needs_model() {
        for model in [None, Some("")] {
            assert!(
                matches!(validate_local_model(&RuntimeSpec::ollama(), model), Err(CoreError::Validation {field, message}) if field == "model" && message == "A local model needs a model name")
            );
        }
        validate_local_model(&RuntimeSpec::ollama(), Some("qwen3:4b")).unwrap();
        validate_local_model(&RuntimeSpec::claude(), None).unwrap();
    }
    #[test]
    fn same_runtime_matches_kind_and_provider() {
        assert!(same_runtime(&RuntimeSpec::claude(), &RuntimeSpec::claude()));
        assert!(same_runtime(&RuntimeSpec::ollama(), &RuntimeSpec::ollama()));
        assert!(!same_runtime(
            &RuntimeSpec::claude(),
            &RuntimeSpec::ollama()
        ));
        assert!(!same_runtime(
            &RuntimeSpec::claude(),
            &spec(RuntimeKind::Codex, None)
        ));
        assert!(RuntimeSpec::ollama().is_local());
        assert!(!RuntimeSpec::claude().is_local());
        let mut codex_ollama = spec(RuntimeKind::Codex, None);
        codex_ollama.local_provider = Some(LocalProvider::Ollama);
        assert!(!codex_ollama.is_local());
    }
    #[test]
    fn profile_only_with_codex() {
        assert_eq!(
            message(&spec(RuntimeKind::Claude, Some("qwen"))),
            "codex_profile requires the Codex runtime"
        );
    }
    #[cfg(feature = "codex")]
    #[test]
    fn profile_charset() {
        for p in ["a b", "x;y", "", &"a".repeat(65), "é"] {
            assert!(validate_runtime(&spec(RuntimeKind::Codex, Some(p))).is_err());
        }
        for p in ["open-router_1", &"a".repeat(64)] {
            validate_runtime(&spec(RuntimeKind::Codex, Some(p))).unwrap();
        }
    }
    #[test]
    fn model_starting_with_dash_rejected() {
        for field in ["model", "default_model"] {
            for m in [
                "--dangerously-bypass-approvals-and-sandbox",
                "gpt 5",
                "gpt\t5",
                "gpt\n5",
            ] {
                assert!(
                    matches!(validate_model(field, m), Err(CoreError::Validation {field: f,..}) if f == field)
                );
            }
            validate_model(field, "qwen3:4b").unwrap();
        }
    }
    #[test]
    fn runtime_binary_names() {
        assert_eq!(RuntimeKind::Claude.binary(), "claude");
        assert_eq!(RuntimeKind::Codex.binary(), "codex");
    }
}
