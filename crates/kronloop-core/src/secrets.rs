use std::collections::HashMap;
use std::sync::Mutex;

use crate::audit::AuditContext;

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    /// The secret store itself could not be reached or is locked (e.g. the
    /// keyring platform is down, or the credential store is locked after a
    /// reboot). Distinct from [`SecretError::Backend`]: callers may defer a
    /// run on this, but not on a merely malformed or ambiguous entry.
    #[error("backend unavailable: {0}")]
    Unavailable(String),
    #[error("backend error: {0}")]
    Backend(String),
    #[error("secret `{0}` not found")]
    NotFound(String),
}

impl SecretError {
    /// True only when the store could not be reached or was locked — the case
    /// that defers a run (spec §12.2). A malformed or ambiguous entry is a
    /// `Backend` error and does not defer.
    pub fn is_backend_unavailable(&self) -> bool {
        matches!(self, SecretError::Unavailable(_))
    }
}

pub type SecretResult<T> = Result<T, SecretError>;

/// Storage abstraction for API keys / tokens. The production impl talks to the
/// OS keyring; tests use `InMemoryBackend`.
pub trait SecretBackend: Send + Sync {
    fn set_with_context(&self, name: &str, value: &str, ctx: &AuditContext) -> SecretResult<()>;

    fn get_with_context(&self, name: &str, ctx: &AuditContext) -> SecretResult<Option<String>>;

    fn delete_with_context(&self, name: &str, ctx: &AuditContext) -> SecretResult<()>;

    /// Stores `value` under `name`. Overwrites any existing entry.
    fn set(&self, name: &str, value: &str) -> SecretResult<()> {
        self.set_with_context(name, value, &AuditContext::Unknown)
    }

    /// Returns the value, or `None` if no entry exists.
    fn get(&self, name: &str) -> SecretResult<Option<String>> {
        self.get_with_context(name, &AuditContext::Unknown)
    }

    /// Removes the entry. No-op if it didn't exist.
    fn delete(&self, name: &str) -> SecretResult<()> {
        self.delete_with_context(name, &AuditContext::Unknown)
    }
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
    fn set_with_context(&self, name: &str, value: &str, _ctx: &AuditContext) -> SecretResult<()> {
        self.inner
            .lock()
            .map_err(|e| SecretError::Backend(e.to_string()))?
            .insert(name.to_string(), value.to_string());
        Ok(())
    }

    fn get_with_context(&self, name: &str, _ctx: &AuditContext) -> SecretResult<Option<String>> {
        Ok(self
            .inner
            .lock()
            .map_err(|e| SecretError::Backend(e.to_string()))?
            .get(name)
            .cloned())
    }

    fn delete_with_context(&self, name: &str, _ctx: &AuditContext) -> SecretResult<()> {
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
        Self {
            service: "relay-secrets".to_string(),
        }
    }

    /// For tests and staging builds that want a separate namespace.
    pub fn with_service(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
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
    fn set_with_context(&self, name: &str, value: &str, _ctx: &AuditContext) -> SecretResult<()> {
        self.entry(name)?
            .set_password(value)
            .map_err(|e| SecretError::Backend(format!("set({name}): {e}")))
    }

    fn get_with_context(&self, name: &str, _ctx: &AuditContext) -> SecretResult<Option<String>> {
        match self.entry(name)?.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            // The store is down or locked — a run may defer on this.
            Err(e @ (keyring::Error::PlatformFailure(_) | keyring::Error::NoStorageAccess(_))) => {
                Err(SecretError::Unavailable(format!("get({name}): {e}")))
            }
            // A malformed, too-long, invalid or ambiguous entry: the store is
            // reachable, the entry is the problem. Keep prior behaviour (the
            // run proceeds without the secret), never defer.
            Err(e) => Err(SecretError::Backend(format!("get({name}): {e}"))),
        }
    }

    fn delete_with_context(&self, name: &str, _ctx: &AuditContext) -> SecretResult<()> {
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

    #[test]
    fn default_get_calls_get_with_context_unknown() {
        use crate::audit::AuditContext;

        struct Spy {
            inner: InMemoryBackend,
            ctx_seen: Mutex<Option<String>>,
        }

        impl SecretBackend for Spy {
            fn set_with_context(
                &self,
                name: &str,
                value: &str,
                _ctx: &AuditContext,
            ) -> SecretResult<()> {
                self.inner.set(name, value)
            }
            fn get_with_context(
                &self,
                name: &str,
                ctx: &AuditContext,
            ) -> SecretResult<Option<String>> {
                *self.ctx_seen.lock().unwrap() = Some(ctx.kind_str().to_string());
                self.inner.get(name)
            }
            fn delete_with_context(&self, name: &str, _ctx: &AuditContext) -> SecretResult<()> {
                self.inner.delete(name)
            }
        }

        let spy = Spy {
            inner: InMemoryBackend::new(),
            ctx_seen: Mutex::new(None),
        };
        spy.set("K", "v").unwrap();
        let _ = spy.get("K").unwrap();
        assert_eq!(spy.ctx_seen.lock().unwrap().as_deref(), Some("unknown"));
    }

    /// Round-trip through the real OS keyring. Skipped in CI / when no keyring
    /// is available (e.g. headless container) — `set()` returns Backend(...) and
    /// the test reports skip rather than failing. Run locally with a desktop
    /// session to actually exercise the path.
    #[test]
    fn keyring_roundtrip_when_available() {
        let backend = KeyringBackend::with_service("relay-secrets-test");
        let key = format!("KRONLOOP_TEST_{}", std::process::id());
        match backend.set(&key, "abc123") {
            Ok(()) => {
                let got = backend.get(&key).expect("get after set");
                assert_eq!(got.as_deref(), Some("abc123"));
                backend.delete(&key).expect("cleanup");
                assert!(backend.get(&key).expect("get after delete").is_none());
            }
            Err(SecretError::Backend(msg)) => {
                eprintln!("skipping keyring test (no backend available): {msg}");
            }
            Err(other) => panic!("unexpected error: {other:?}"),
        }
    }
}
