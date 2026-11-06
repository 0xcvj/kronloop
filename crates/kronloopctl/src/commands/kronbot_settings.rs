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
