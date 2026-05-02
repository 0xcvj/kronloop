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
}
