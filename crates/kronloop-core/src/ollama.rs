//! Claude Code on a local model through Ollama.
//!
//! Kronloop doesn't call `ollama launch claude`; it starts the same `claude`
//! command as a subscription run and gives the child the env that
//! `ollama launch` would (spec §4.2), plus its own no-traffic switch. This
//! module owns that list, the names a local run reserves, and the model list
//! call (`GET /api/tags`).

use std::time::Duration;

/// The only Ollama host Kronloop talks to.
pub const OLLAMA_BASE_URL: &str = "http://127.0.0.1:11434";
const OLLAMA_ADDR: &str = "127.0.0.1:11434";

/// Variables set to the empty string on a local run, so no cloud provider
/// switch from the user's environment survives.
const EMPTY_PROVIDER_SWITCHES: &[&str] = &[
    "CLAUDE_CODE_USE_ANTHROPIC_AWS",
    "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_USE_GATEWAY",
    "CLAUDE_CODE_USE_MANTLE",
    "CLAUDE_CODE_USE_VERTEX",
];

/// The env of a local run, in order. Copied from Ollama 0.40.17
/// `ollama launch claude --model <m>` (captured 2026-11-28 with a fake
/// `claude` on `PATH`), plus Kronloop's
/// `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` so a local run sends nothing
/// to Anthropic.
pub fn local_env(model: &str) -> Vec<(&'static str, String)> {
    let mut env = vec![
        ("ANTHROPIC_BASE_URL", OLLAMA_BASE_URL.to_string()),
        ("ANTHROPIC_AUTH_TOKEN", "ollama".to_string()),
        ("ANTHROPIC_API_KEY", String::new()),
        ("ANTHROPIC_DEFAULT_OPUS_MODEL", model.to_string()),
        ("ANTHROPIC_DEFAULT_SONNET_MODEL", model.to_string()),
        ("ANTHROPIC_DEFAULT_HAIKU_MODEL", model.to_string()),
        ("CLAUDE_CODE_SUBAGENT_MODEL", model.to_string()),
        ("CLAUDE_CODE_ATTRIBUTION_HEADER", "0".to_string()),
        ("CLAUDE_CODE_AUTO_MODE_SERVER", "0".to_string()),
        ("CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY", "1".to_string()),
        ("CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST", "1".to_string()),
        ("CLAUDE_CODE_TOTAL_TOKENS_REMINDER", "off".to_string()),
    ];
    env.extend(EMPTY_PROVIDER_SWITCHES.iter().map(|k| (*k, String::new())));
    env.push(("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1".to_string()));
    env
}

/// Names a local run sets or removes itself: never taken from the host or a
/// job's own env. `CLAUDE_CONFIG_DIR` is not one (Claude keeps its config
/// folder).
pub fn is_reserved_for_local(name: &str) -> bool {
    name.starts_with("ANTHROPIC_")
        || name.starts_with("CLAUDE_CODE_USE_")
        || name == "CLAUDE_CODE_OAUTH_TOKEN"
        || local_env("").iter().any(|(k, _)| *k == name)
}

/// [`local_env`] as a JSON object, for the `env` block of `--settings`
/// (flag settings beat the user's `settings.json`).
pub fn settings_env(model: &str) -> serde_json::Map<String, serde_json::Value> {
    local_env(model)
        .into_iter()
        .map(|(k, v)| (k.to_string(), serde_json::Value::String(v)))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OllamaError {
    /// Nothing answered on the Ollama port in time.
    NotRunning,
    /// Something answered, but not with a model list.
    BadResponse(String),
}

impl std::fmt::Display for OllamaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotRunning => f.write_str("Ollama is not running"),
            Self::BadResponse(detail) => write!(f, "Ollama: {detail}"),
        }
    }
}

impl std::error::Error for OllamaError {}

/// Largest `/api/tags` body read; a longer answer is a bad response.
const MAX_BODY: u64 = 256 * 1024;

/// The installed Ollama models (`GET /api/tags`), sorted by name.
pub async fn list_models(timeout: Duration) -> Result<Vec<String>, OllamaError> {
    list_models_at(OLLAMA_ADDR, timeout).await
}

/// [`list_models`] against `addr` (tests point it at a local listener;
/// public only so other crates' tests can).
#[doc(hidden)]
pub async fn list_models_at(
    addr: &str,
    timeout: Duration,
) -> Result<Vec<String>, OllamaError> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let deadline = tokio::time::Instant::now() + timeout;
    let mut stream =
        match tokio::time::timeout_at(deadline, tokio::net::TcpStream::connect(addr)).await {
            Ok(Ok(stream)) => stream,
            _ => return Err(OllamaError::NotRunning),
        };
    let read = async {
        stream
            .write_all(b"GET /api/tags HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n")
            .await?;
        let mut response = Vec::new();
        // One byte past the cap (plus room for the head) tells "too long"
        // apart from "exactly at the cap".
        (&mut stream)
            .take(MAX_BODY + 8 * 1024 + 1)
            .read_to_end(&mut response)
            .await?;
        Ok::<_, std::io::Error>(response)
    };
    let response = match tokio::time::timeout_at(deadline, read).await {
        Ok(Ok(response)) => response,
        Ok(Err(e)) => return Err(OllamaError::BadResponse(format!("read failed: {e}"))),
        // Connected but no full answer in time: treated like no Ollama.
        Err(_) => return Err(OllamaError::NotRunning),
    };
    parse_tags_response(&response)
}

fn parse_tags_response(response: &[u8]) -> Result<Vec<String>, OllamaError> {
    let bad = |m: &str| Err(OllamaError::BadResponse(m.to_string()));
    let Some(split) = response.windows(4).position(|w| w == b"\r\n\r\n") else {
        return bad("could not read the model list");
    };
    let head = String::from_utf8_lossy(&response[..split]);
    let status_ok = head.starts_with("HTTP/1.")
        && head
            .lines()
            .next()
            .is_some_and(|line| line.split_whitespace().nth(1) == Some("200"));
    if !status_ok {
        let line = head.lines().next().unwrap_or("").trim();
        return Err(OllamaError::BadResponse(format!(
            "unexpected answer: {line}"
        )));
    }
    let body = &response[split + 4..];
    if body.len() as u64 > MAX_BODY {
        return bad("model list too long");
    }
    #[derive(serde::Deserialize)]
    struct Tags {
        models: Vec<Model>,
    }
    #[derive(serde::Deserialize)]
    struct Model {
        name: String,
    }
    let tags: Tags = match serde_json::from_slice(body) {
        Ok(tags) => tags,
        Err(_) => return bad("could not read the model list"),
    };
    let mut names: Vec<String> = tags.models.into_iter().map(|m| m.name).collect();
    names.sort();
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn local_env_exact() {
        let expected: Vec<(&str, &str)> = vec![
            ("ANTHROPIC_BASE_URL", "http://127.0.0.1:11434"),
            ("ANTHROPIC_AUTH_TOKEN", "ollama"),
            ("ANTHROPIC_API_KEY", ""),
            ("ANTHROPIC_DEFAULT_OPUS_MODEL", "m"),
            ("ANTHROPIC_DEFAULT_SONNET_MODEL", "m"),
            ("ANTHROPIC_DEFAULT_HAIKU_MODEL", "m"),
            ("CLAUDE_CODE_SUBAGENT_MODEL", "m"),
            ("CLAUDE_CODE_ATTRIBUTION_HEADER", "0"),
            ("CLAUDE_CODE_AUTO_MODE_SERVER", "0"),
            ("CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY", "1"),
            ("CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST", "1"),
            ("CLAUDE_CODE_TOTAL_TOKENS_REMINDER", "off"),
            ("CLAUDE_CODE_USE_ANTHROPIC_AWS", ""),
            ("CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD", ""),
            ("CLAUDE_CODE_USE_BEDROCK", ""),
            ("CLAUDE_CODE_USE_FOUNDRY", ""),
            ("CLAUDE_CODE_USE_GATEWAY", ""),
            ("CLAUDE_CODE_USE_MANTLE", ""),
            ("CLAUDE_CODE_USE_VERTEX", ""),
            ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
        ];
        let got = local_env("m");
        let got: Vec<(&str, &str)> = got.iter().map(|(k, v)| (*k, v.as_str())).collect();
        assert_eq!(got, expected);
        let settings = settings_env("m");
        assert_eq!(settings.len(), expected.len());
        assert_eq!(settings["CLAUDE_CODE_SUBAGENT_MODEL"], "m");
    }

    #[test]
    fn reserved_names() {
        for name in [
            "ANTHROPIC_MODEL",
            "ANTHROPIC_CUSTOM_HEADERS",
            "ANTHROPIC_SMALL_FAST_MODEL",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDE_CODE_SUBAGENT_MODEL",
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
        ] {
            assert!(is_reserved_for_local(name), "{name}");
        }
        for name in ["CLAUDE_CONFIG_DIR", "HOME", "PATH"] {
            assert!(!is_reserved_for_local(name), "{name}");
        }
    }

    /// Serve `response` once on a fresh local port; returns the address.
    async fn serve_once(response: Vec<u8>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await;
            let _ = sock.write_all(&response).await;
            let _ = sock.shutdown().await;
        });
        addr
    }

    fn http(status: &str, body: &[u8]) -> Vec<u8> {
        let mut r = format!(
            "HTTP/1.0 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
        .into_bytes();
        r.extend_from_slice(body);
        r
    }

    const T: Duration = Duration::from_secs(2);

    #[tokio::test]
    async fn list_models_good_body_sorted() {
        let body = br#"{"models":[{"name":"qwen3:4b","size":1},{"name":"bonsai-2:9b"}]}"#;
        let addr = serve_once(http("200 OK", body)).await;
        assert_eq!(
            list_models_at(&addr, T).await.unwrap(),
            vec!["bonsai-2:9b".to_string(), "qwen3:4b".to_string()]
        );
    }

    #[tokio::test]
    async fn list_models_refused_is_not_running() {
        // Bind then drop: nothing listens on this port any more.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        drop(listener);
        assert_eq!(list_models_at(&addr, T).await, Err(OllamaError::NotRunning));
    }

    #[tokio::test]
    async fn list_models_500_is_bad_response() {
        let addr = serve_once(http("500 Internal Server Error", b"{}")).await;
        assert!(matches!(
            list_models_at(&addr, T).await,
            Err(OllamaError::BadResponse(_))
        ));
    }

    #[tokio::test]
    async fn list_models_truncated_json_is_bad_response() {
        let addr = serve_once(http("200 OK", br#"{"models":"#)).await;
        assert!(matches!(
            list_models_at(&addr, T).await,
            Err(OllamaError::BadResponse(_))
        ));
    }

    #[tokio::test]
    async fn list_models_huge_body_is_bad_response_in_time() {
        let mut body = br#"{"models":[{"name":""#.to_vec();
        body.extend(std::iter::repeat_n(b'a', 1024 * 1024));
        body.extend_from_slice(br#""}]}"#);
        let addr = serve_once(http("200 OK", &body)).await;
        let started = std::time::Instant::now();
        assert!(matches!(
            list_models_at(&addr, T).await,
            Err(OllamaError::BadResponse(_))
        ));
        assert!(started.elapsed() < T + Duration::from_millis(500));
    }

    #[tokio::test]
    async fn list_models_silent_server_times_out() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let hold = tokio::spawn(async move {
            let (_sock, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let started = std::time::Instant::now();
        let r = list_models_at(&addr, Duration::from_millis(300)).await;
        assert_eq!(r, Err(OllamaError::NotRunning));
        assert!(started.elapsed() < Duration::from_secs(2));
        hold.abort();
    }
}
