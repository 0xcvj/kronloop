//! What this build can run, and the installed Ollama models, for the editor.
use std::time::Duration;

/// How long the model list may take before Ollama counts as not running.
const OLLAMA_TIMEOUT: Duration = Duration::from_secs(2);

/// The runtime kinds this build runs (`["claude"]`, plus `"codex"` with the
/// `codex` feature). The UI shows Codex options only when the list has it.
#[tauri::command]
pub async fn supported_runtimes() -> Vec<String> {
    kronloop_core::runtime::supported_runtimes()
        .iter()
        .map(|s| s.to_string())
        .collect()
}

/// The installed Ollama models, sorted. "Ollama is not running" when nothing
/// answers on the Ollama port.
#[tauri::command]
pub async fn ollama_models() -> Result<Vec<String>, String> {
    to_result(kronloop_core::ollama::list_models(OLLAMA_TIMEOUT).await)
}

fn to_result(
    r: Result<Vec<String>, kronloop_core::ollama::OllamaError>,
) -> Result<Vec<String>, String> {
    r.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn supported_runtimes_default_build() {
        let expected: Vec<String> = if cfg!(feature = "codex") {
            vec!["claude".into(), "codex".into()]
        } else {
            vec!["claude".into()]
        };
        assert_eq!(supported_runtimes().await, expected);
    }

    #[tokio::test]
    async fn ollama_models_not_running() {
        // A port that was free a moment ago: nothing answers there.
        let addr = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().to_string()
        };
        let r = to_result(
            kronloop_core::ollama::list_models_at(&addr, Duration::from_millis(500)).await,
        );
        assert_eq!(r, Err("Ollama is not running".to_string()));
    }
}
