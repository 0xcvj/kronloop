use crate::{CoreError, CoreResult};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeKind {
    Claude,
    Codex,
    Gemini,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LocalProvider {
    Ollama,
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

impl RuntimeKind {
    pub fn binary(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Gemini => "gemini",
        }
    }
}

pub fn validate_runtime(spec: &RuntimeSpec) -> CoreResult<()> {
    let invalid = |message: &str| CoreError::Validation {
        field: "runtime".into(),
        message: message.into(),
    };
    if spec.kind != RuntimeKind::Codex
        && (spec.codex_profile.is_some() || spec.local_provider.is_some())
    {
        return Err(invalid(
            "codex_profile and local_provider require the Codex runtime",
        ));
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
    }
    fn spec(kind: RuntimeKind, profile: Option<&str>) -> RuntimeSpec {
        RuntimeSpec {
            kind,
            codex_profile: profile.map(str::to_owned),
            local_provider: None,
        }
    }
    #[test]
    fn profile_only_with_codex() {
        for kind in [RuntimeKind::Claude, RuntimeKind::Gemini] {
            assert!(
                matches!(validate_runtime(&spec(kind, Some("qwen"))), Err(CoreError::Validation {field,..}) if field == "runtime")
            );
            let mut s = spec(kind, None);
            s.local_provider = Some(LocalProvider::Ollama);
            assert!(
                matches!(validate_runtime(&s), Err(CoreError::Validation {field,..}) if field == "runtime")
            );
        }
    }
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
        assert_eq!(RuntimeKind::Gemini.binary(), "gemini");
    }
}
