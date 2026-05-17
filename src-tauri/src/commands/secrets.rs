use crate::commands::jobs::ApiError;
use crate::state::AppState;
use relay_core::secrets::SecretBackend;
use serde::Deserialize;

#[tauri::command]
pub async fn list_secret_names(state: tauri::State<'_, AppState>) -> Result<Vec<String>, ApiError> {
    Ok(state.repo.list_known_secret_names().await?)
}

#[tauri::command]
pub async fn get_secret(
    state: tauri::State<'_, AppState>,
    name: String,
) -> Result<Option<String>, ApiError> {
    let ctx = relay_core::audit::AuditContext::UiReveal {
        session_id: state.session_id,
    };
    state
        .secrets
        .get_with_context(&name, &ctx)
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })
}

#[derive(Debug, Deserialize)]
pub struct SetSecretArgs {
    pub name: String,
    pub value: String,
}

#[tauri::command]
pub async fn set_secret(
    state: tauri::State<'_, AppState>,
    args: SetSecretArgs,
) -> Result<(), ApiError> {
    if args.name.trim().is_empty() {
        return Err(ApiError::Validation {
            field: "name".into(),
            message: "must not be empty".into(),
        });
    }
    let ctx = relay_core::audit::AuditContext::UiEdit {
        session_id: state.session_id,
    };
    state
        .secrets
        .set_with_context(&args.name, &args.value, &ctx)
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?;
    state.repo.record_known_secret_name(&args.name).await?;
    Ok(())
}

#[tauri::command]
pub async fn delete_secret(
    state: tauri::State<'_, AppState>,
    name: String,
) -> Result<(), ApiError> {
    let ctx = relay_core::audit::AuditContext::UiEdit {
        session_id: state.session_id,
    };
    state
        .secrets
        .delete_with_context(&name, &ctx)
        .map_err(|e| ApiError::Internal {
            message: e.to_string(),
        })?;
    state.repo.forget_known_secret_name(&name).await?;
    Ok(())
}

#[derive(Debug, Deserialize)]
pub struct ImportEnvFileArgs {
    pub path: String,
}

/// Reads a KEY=VALUE env file (skipping blanks and `#`-prefixed comments)
/// and writes each entry to keyring + known_secret_keys. Source file is
/// left untouched. Returns the number of secrets imported.
#[tauri::command]
pub async fn import_env_file(
    state: tauri::State<'_, AppState>,
    args: ImportEnvFileArgs,
) -> Result<u32, ApiError> {
    let contents = std::fs::read_to_string(&args.path).map_err(|e| ApiError::Validation {
        field: "path".into(),
        message: format!("read failed: {e}"),
    })?;
    let ctx = relay_core::audit::AuditContext::Import {
        source: format!("env_file:{}", args.path),
    };
    let mut count = 0u32;
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim();
        // Strip optional surrounding quotes from value.
        let value = v.trim().trim_matches(|c| c == '"' || c == '\'');
        if key.is_empty() {
            continue;
        }
        state
            .secrets
            .set_with_context(key, value, &ctx)
            .map_err(|e| ApiError::Internal {
                message: e.to_string(),
            })?;
        state.repo.record_known_secret_name(key).await?;
        count += 1;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    // Pure parsing helper extracted so we can test without a Tauri State
    // and without touching the keyring.
    fn parse_env_lines(contents: &str) -> Vec<(String, String)> {
        contents
            .lines()
            .filter_map(|line| {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    return None;
                }
                let (k, v) = trimmed.split_once('=')?;
                let key = k.trim().to_string();
                let value = v.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
                if key.is_empty() {
                    return None;
                }
                Some((key, value))
            })
            .collect()
    }

    #[test]
    fn skips_blank_and_comment_lines() {
        let input =
            "# leading comment\n\nGITHUB_TOKEN=abc\n   # indented comment\nNTFY_TOPIC=xyz\n";
        let parsed = parse_env_lines(input);
        assert_eq!(
            parsed,
            vec![
                ("GITHUB_TOKEN".to_string(), "abc".to_string()),
                ("NTFY_TOPIC".to_string(), "xyz".to_string()),
            ]
        );
    }

    #[test]
    fn strips_surrounding_quotes() {
        let parsed = parse_env_lines("DOUBLE=\"hello\"\nSINGLE='world'\n");
        assert_eq!(parsed[0].1, "hello");
        assert_eq!(parsed[1].1, "world");
    }

    #[test]
    fn reveal_get_produces_ui_reveal_row() {
        use relay_core::audit::{AuditContext, AuditSink, AuditingBackend, InMemoryAuditSink};
        use relay_core::secrets::{InMemoryBackend, SecretBackend};
        use std::sync::Arc;
        use uuid::Uuid;

        let inner_sink = Arc::new(InMemoryAuditSink::new());
        let sink_dyn: Arc<dyn AuditSink> = inner_sink.clone();
        let backend = AuditingBackend::new(
            InMemoryBackend::new(),
            sink_dyn,
            Box::new(|_| false),
        );
        backend
            .set_with_context("K", "v", &AuditContext::Unknown)
            .unwrap();
        let session_id = Uuid::new_v4();
        let ctx = AuditContext::UiReveal { session_id };
        let _ = backend.get_with_context("K", &ctx).unwrap();
        let events = inner_sink.events();
        assert_eq!(events.last().unwrap().context.kind_str(), "ui_reveal");
    }

    #[test]
    fn import_context_emits_one_row_per_key_with_shared_source() {
        use relay_core::audit::{AuditContext, AuditSink, AuditingBackend, InMemoryAuditSink};
        use relay_core::secrets::{InMemoryBackend, SecretBackend};
        use std::sync::Arc;

        let inner_sink = Arc::new(InMemoryAuditSink::new());
        let sink_dyn: Arc<dyn AuditSink> = inner_sink.clone();
        let backend = AuditingBackend::new(
            InMemoryBackend::new(),
            sink_dyn,
            Box::new(|_| false),
        );
        let ctx = AuditContext::Import {
            source: "env_file:/tmp/.env".into(),
        };
        backend.set_with_context("K1", "v1", &ctx).unwrap();
        backend.set_with_context("K2", "v2", &ctx).unwrap();
        let events = inner_sink.events();
        assert_eq!(events.len(), 2);
        for e in &events {
            assert_eq!(e.context.kind_str(), "import");
        }
    }
}
