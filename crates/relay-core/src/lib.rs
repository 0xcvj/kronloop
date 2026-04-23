//! Core domain types and persistence for Relay.

pub mod errors;

pub use errors::{CoreError, CoreResult};

pub mod cron;
pub mod db;
pub mod job;
pub mod paths;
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

    #[test]
    fn cron_parses_valid_five_field() {
        assert!(cron::validate_expression("47 9 * * *").is_ok());
        assert!(cron::validate_expression("0 0 1 1 0").is_ok());
    }

    #[test]
    fn cron_rejects_subminute_like_garbage() {
        assert!(cron::validate_expression("not a cron").is_err());
        assert!(cron::validate_expression("").is_err());
        assert!(cron::validate_expression("* * *").is_err());
    }

    #[test]
    fn cron_next_fire_from_fixed_instant() {
        use chrono::{TimeZone, Utc};
        let anchor = Utc.with_ymd_and_hms(2026, 4, 24, 8, 0, 0).unwrap();
        let next = cron::next_fire_after("30 9 * * *", anchor).unwrap();
        let expected = Utc.with_ymd_and_hms(2026, 4, 24, 9, 30, 0).unwrap();
        assert_eq!(next, expected);
    }

    #[tokio::test]
    async fn repo_opens_and_migrates_in_memory() {
        let repo = db::Repo::open_in_memory().await.unwrap();
        let v = repo.settings_get("schema_version").await.unwrap();
        assert_eq!(v.as_deref(), Some("1"));
    }

    #[test]
    fn paths_override_via_env() {
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("RELAY_DATA_DIR", tmp.path());
        let dirs = paths::Dirs::resolve().unwrap();
        assert_eq!(dirs.data, tmp.path());
        assert!(dirs.logs.starts_with(tmp.path()));
        assert!(dirs.prompts.starts_with(tmp.path()));
        std::env::remove_var("RELAY_DATA_DIR");
    }
}
