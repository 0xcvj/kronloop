use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("backend error: {0}")]
    Backend(String),
    #[error("secret `{0}` not found")]
    NotFound(String),
}

pub type SecretResult<T> = Result<T, SecretError>;

/// Storage abstraction for API keys / tokens. The production impl talks to the
/// OS keyring; tests use `InMemoryBackend`.
pub trait SecretBackend: Send + Sync {
    /// Stores `value` under `name`. Overwrites any existing entry.
    fn set(&self, name: &str, value: &str) -> SecretResult<()>;
    /// Returns the value, or `None` if no entry exists.
    fn get(&self, name: &str) -> SecretResult<Option<String>>;
    /// Removes the entry. No-op if it didn't exist.
    fn delete(&self, name: &str) -> SecretResult<()>;
}

/// In-memory backend for tests. Thread-safe.
#[derive(Debug, Default)]
pub struct InMemoryBackend {
    inner: Mutex<HashMap<String, String>>,
}

impl InMemoryBackend {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretBackend for InMemoryBackend {
    fn set(&self, name: &str, value: &str) -> SecretResult<()> {
        self.inner
            .lock()
            .map_err(|e| SecretError::Backend(e.to_string()))?
            .insert(name.to_string(), value.to_string());
        Ok(())
    }

    fn get(&self, name: &str) -> SecretResult<Option<String>> {
        Ok(self
            .inner
            .lock()
            .map_err(|e| SecretError::Backend(e.to_string()))?
            .get(name)
            .cloned())
    }

    fn delete(&self, name: &str) -> SecretResult<()> {
        self.inner
            .lock()
            .map_err(|e| SecretError::Backend(e.to_string()))?
            .remove(name);
        Ok(())
    }
}

/// Production backend backed by the OS keyring (Secret Service on Linux,
/// Keychain on macOS, Credential Manager on Windows) via the `keyring` crate.
#[derive(Debug, Clone)]
pub struct KeyringBackend {
    service: String,
}

impl KeyringBackend {
    /// Standard production constructor — service name is `"relay-secrets"`.
    pub fn new() -> Self {
        Self { service: "relay-secrets".to_string() }
    }

    /// For tests and staging builds that want a separate namespace.
    pub fn with_service(service: impl Into<String>) -> Self {
        Self { service: service.into() }
    }

    fn entry(&self, name: &str) -> SecretResult<keyring::Entry> {
        keyring::Entry::new(&self.service, name)
            .map_err(|e| SecretError::Backend(format!("entry({name}): {e}")))
    }
}

impl Default for KeyringBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl SecretBackend for KeyringBackend {
    fn set(&self, name: &str, value: &str) -> SecretResult<()> {
        self.entry(name)?
            .set_password(value)
            .map_err(|e| SecretError::Backend(format!("set({name}): {e}")))
    }

    fn get(&self, name: &str) -> SecretResult<Option<String>> {
        match self.entry(name)?.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(SecretError::Backend(format!("get({name}): {e}"))),
        }
    }

    fn delete(&self, name: &str) -> SecretResult<()> {
        match self.entry(name)?.delete_credential() {
            Ok(()) => Ok(()),
            Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(SecretError::Backend(format!("delete({name}): {e}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_memory_set_get_roundtrip() {
        let backend = InMemoryBackend::new();
        backend.set("KEY", "value").unwrap();
        assert_eq!(backend.get("KEY").unwrap().as_deref(), Some("value"));
    }

    #[test]
    fn in_memory_get_missing_returns_none() {
        let backend = InMemoryBackend::new();
        assert!(backend.get("MISSING").unwrap().is_none());
    }

    #[test]
    fn in_memory_set_overwrites() {
        let backend = InMemoryBackend::new();
        backend.set("KEY", "first").unwrap();
        backend.set("KEY", "second").unwrap();
        assert_eq!(backend.get("KEY").unwrap().as_deref(), Some("second"));
    }

    #[test]
    fn in_memory_delete_removes_entry() {
        let backend = InMemoryBackend::new();
        backend.set("KEY", "value").unwrap();
        backend.delete("KEY").unwrap();
        assert!(backend.get("KEY").unwrap().is_none());
    }

    #[test]
    fn in_memory_delete_missing_is_noop() {
        let backend = InMemoryBackend::new();
        backend.delete("NEVER").unwrap();
    }

    /// Round-trip through the real OS keyring. Skipped in CI / when no keyring
    /// is available (e.g. headless container) — `set()` returns Backend(...) and
    /// the test reports skip rather than failing. Also skipped when the keyring
    /// uses the in-process mock (no features / no DBus session), which succeeds
    /// for `set` but returns `None` on `get` because each `Entry::new` creates a
    /// fresh mock with no shared state. Run locally with a desktop session and
    /// the appropriate keyring feature enabled to fully exercise this path.
    #[test]
    fn keyring_roundtrip_when_available() {
        let backend = KeyringBackend::with_service("relay-secrets-test");
        let key = format!("RELAY_TEST_{}", std::process::id());
        match backend.set(&key, "abc123") {
            Ok(()) => {
                let got = backend.get(&key).expect("get after set");
                match got.as_deref() {
                    Some("abc123") => {
                        backend.delete(&key).expect("cleanup");
                        assert!(backend.get(&key).expect("get after delete").is_none());
                    }
                    None => {
                        // The keyring mock (used when no platform feature is enabled)
                        // creates a new in-memory credential per Entry::new call, so
                        // set() and get() don't share state. This is expected in CI /
                        // builds without a real keyring feature.
                        eprintln!(
                            "skipping keyring test (mock backend: set/get use separate \
                             in-memory credentials; enable a platform feature for a real test)"
                        );
                    }
                    other => panic!("unexpected value after set: {other:?}"),
                }
            }
            Err(SecretError::Backend(msg)) => {
                eprintln!("skipping keyring test (no backend available): {msg}");
            }
            Err(other) => panic!("unexpected error: {other:?}"),
        }
    }
}
