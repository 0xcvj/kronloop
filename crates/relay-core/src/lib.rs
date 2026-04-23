//! Core domain types and persistence for Relay.

pub mod errors;

pub use errors::{CoreError, CoreResult};

pub mod job;
pub mod run;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_json_roundtrip() {
        let j = job::Job {
            id: "01JFABCDEF".into(),
            name: "daily".into(),
            cron: "0 9 * * *".into(),
            prompt_path: "~/.relay/prompts/x.md".into(),
            enabled: true,
            model: Some("claude-sonnet-4-6".into()),
            cwd: None,
            allowed_tools: Some(vec!["Bash".into(), "Read".into()]),
            mcp: None,
            env: None,
            timeout_sec: 600,
            deleted_at: None,
            created_at: 1_700_000_000_000,
            updated_at: 1_700_000_000_000,
        };
        let s = serde_json::to_string(&j).unwrap();
        let j2: job::Job = serde_json::from_str(&s).unwrap();
        assert_eq!(j, j2);
    }
}
