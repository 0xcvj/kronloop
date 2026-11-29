//! Core domain types and persistence for Relay.

pub mod errors;
pub mod health;

pub use errors::{CoreError, CoreResult};

pub mod ask;
pub mod audit;
pub mod box_probe;
pub mod cron;
pub mod db;
pub mod env_mode;
pub mod job;
pub mod job_install;
pub mod kronbot;
pub mod lock;
pub mod memory;
pub mod ollama;
pub mod paths;
pub mod run;
pub mod run_logs;
pub mod runner_path;
pub mod runtime;
pub mod schema;
pub mod secrets;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_json_roundtrip() {
        let j = job::Job {
            kind: crate::job::JobKind::User,
            memory_access: crate::job::MemoryAccess::Write,
            env_mode: crate::job::EnvMode::Inherit,
            id: "01JFABCDEF".into(),
            name: "daily".into(),
            cron: "0 9 * * *".into(),
            prompt_path: "~/.relay/prompts/x.md".into(),
            enabled: true,
            runtime: None,
            model: Some("claude-sonnet-4-6".into()),
            cwd: None,
            allowed_tools: Some(vec!["Bash".into(), "Read".into()]),
            mcp: None,
            env: None,
            timeout_sec: 600,
            dangerously_skip_permissions: false,
            post_run_hook: None,
            secret_keys: vec![],
            run_once: false,
            kronbot_id: None,
            deleted_at: None,
            created_at: 1_700_000_000_000,
            updated_at: 1_700_000_000_000,
            ask_first: false,
            boxed: false,
            box_folders: vec![],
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
        assert_eq!(v.as_deref(), Some("16"));
    }

    #[test]
    fn paths_override_via_env() {
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("KRONLOOP_DATA_DIR", tmp.path());
        let dirs = paths::Dirs::resolve().unwrap();
        assert_eq!(dirs.data, tmp.path());
        assert!(dirs.logs.starts_with(tmp.path()));
        assert!(dirs.prompts.starts_with(tmp.path()));
        std::env::remove_var("KRONLOOP_DATA_DIR");
    }

    #[tokio::test]
    async fn repo_create_and_get_job() {
        let repo = db::Repo::open_in_memory().await.unwrap();
        let new = job::NewJob {
            env_mode: None,
            name: "nightly".into(),
            cron: "0 3 * * *".into(),
            prompt_body: "run the nightly thing".into(),
            enabled: true,
            model: None,
            cwd: None,
            allowed_tools: None,
            mcp: None,
            env: None,
            timeout_sec: Some(300),
            dangerously_skip_permissions: false,
            post_run_hook: None,
            secret_keys: vec![],
            run_once: false,
            kronbot_id: None,
            runtime: None,
            ask_first: None,
            boxed: None,
            box_folders: None,
        };
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("KRONLOOP_DATA_DIR", tmp.path());
        let dirs = paths::Dirs::resolve().unwrap();
        dirs.ensure().unwrap();

        let j = repo.create_job(&dirs, new).await.unwrap();
        assert_eq!(j.name, "nightly");
        assert_eq!(j.timeout_sec, 300);

        let j2 = repo.get_job(&j.id).await.unwrap();
        assert_eq!(j2, j);

        let jobs = repo.list_jobs(false).await.unwrap();
        assert_eq!(jobs.len(), 1);

        std::env::remove_var("KRONLOOP_DATA_DIR");
    }

    #[tokio::test]
    async fn repo_dangerously_skip_permissions_roundtrip() {
        let repo = db::Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("KRONLOOP_DATA_DIR", tmp.path());
        let dirs = paths::Dirs::resolve().unwrap();
        dirs.ensure().unwrap();

        let j = repo
            .create_job(
                &dirs,
                job::NewJob {
                    env_mode: None,
                    name: "unattended".into(),
                    cron: "0 0 * * *".into(),
                    prompt_body: "x".into(),
                    enabled: true,
                    model: None,
                    cwd: None,
                    allowed_tools: None,
                    mcp: None,
                    env: None,
                    timeout_sec: None,
                    dangerously_skip_permissions: true,
                    post_run_hook: None,
                    secret_keys: vec![],
                    run_once: false,
                    kronbot_id: None,
                    runtime: None,
                    ask_first: None,
                    boxed: None,
                    box_folders: None,
                },
            )
            .await
            .unwrap();
        assert!(j.dangerously_skip_permissions);
        let fetched = repo.get_job(&j.id).await.unwrap();
        assert!(fetched.dangerously_skip_permissions);

        let updated = repo
            .update_job(
                &dirs,
                &j.id,
                job::JobPatch {
                    dangerously_skip_permissions: Some(false),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(!updated.dangerously_skip_permissions);

        // Omitting the field on patch preserves the prior value.
        let preserved = repo
            .update_job(
                &dirs,
                &j.id,
                job::JobPatch {
                    name: Some("renamed".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(!preserved.dangerously_skip_permissions);

        std::env::remove_var("KRONLOOP_DATA_DIR");
    }

    #[tokio::test]
    async fn repo_post_run_hook_roundtrip() {
        let repo = db::Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("KRONLOOP_DATA_DIR", tmp.path());
        let dirs = paths::Dirs::resolve().unwrap();
        dirs.ensure().unwrap();

        let j = repo
            .create_job(
                &dirs,
                job::NewJob {
                    env_mode: None,
                    name: "with-hook".into(),
                    cron: "0 0 * * *".into(),
                    prompt_body: "x".into(),
                    enabled: true,
                    model: None,
                    cwd: None,
                    allowed_tools: None,
                    mcp: None,
                    env: None,
                    timeout_sec: None,
                    dangerously_skip_permissions: false,
                    post_run_hook: Some("/usr/local/bin/notify".into()),
                    secret_keys: vec![],
                    run_once: false,
                    kronbot_id: None,
                    runtime: None,
                    ask_first: None,
                    boxed: None,
                    box_folders: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(j.post_run_hook.as_deref(), Some("/usr/local/bin/notify"));

        let fetched = repo.get_job(&j.id).await.unwrap();
        assert_eq!(
            fetched.post_run_hook.as_deref(),
            Some("/usr/local/bin/notify")
        );

        let cleared = repo
            .update_job(
                &dirs,
                &j.id,
                job::JobPatch {
                    post_run_hook: Some(None),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(cleared.post_run_hook, None);

        let reset = repo
            .update_job(
                &dirs,
                &j.id,
                job::JobPatch {
                    post_run_hook: Some(Some("/opt/hook".into())),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(reset.post_run_hook.as_deref(), Some("/opt/hook"));

        let preserved = repo
            .update_job(
                &dirs,
                &j.id,
                job::JobPatch {
                    name: Some("renamed-with-hook".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(preserved.post_run_hook.as_deref(), Some("/opt/hook"));

        std::env::remove_var("KRONLOOP_DATA_DIR");
    }

    #[tokio::test]
    async fn repo_duplicate_name_rejected() {
        let repo = db::Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("KRONLOOP_DATA_DIR", tmp.path());
        let dirs = paths::Dirs::resolve().unwrap();
        dirs.ensure().unwrap();

        let make = |name: &str| job::NewJob {
            env_mode: None,
            name: name.into(),
            cron: "* * * * *".into(),
            prompt_body: "x".into(),
            enabled: true,
            model: None,
            cwd: None,
            allowed_tools: None,
            mcp: None,
            env: None,
            timeout_sec: None,
            dangerously_skip_permissions: false,
            post_run_hook: None,
            secret_keys: vec![],
            run_once: false,
            kronbot_id: None,
            runtime: None,
            ask_first: None,
            boxed: None,
            box_folders: None,
        };
        repo.create_job(&dirs, make("dup")).await.unwrap();
        let err = repo.create_job(&dirs, make("dup")).await.unwrap_err();
        assert!(matches!(err, CoreError::DuplicateName(_)));
        std::env::remove_var("KRONLOOP_DATA_DIR");
    }

    #[tokio::test]
    async fn repo_recreate_after_soft_delete_succeeds() {
        // Deleting a job soft-deletes it (sets deleted_at). Re-creating one
        // with the same name must succeed because the UNIQUE on name is now
        // partial — `WHERE deleted_at IS NULL`.
        let repo = db::Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("KRONLOOP_DATA_DIR", tmp.path());
        let dirs = paths::Dirs::resolve().unwrap();
        dirs.ensure().unwrap();

        let make = |name: &str| job::NewJob {
            env_mode: None,
            name: name.into(),
            cron: "* * * * *".into(),
            prompt_body: "x".into(),
            enabled: true,
            model: None,
            cwd: None,
            allowed_tools: None,
            mcp: None,
            env: None,
            timeout_sec: None,
            dangerously_skip_permissions: false,
            post_run_hook: None,
            secret_keys: vec![],
            run_once: false,
            kronbot_id: None,
            runtime: None,
            ask_first: None,
            boxed: None,
            box_folders: None,
        };
        let first = repo.create_job(&dirs, make("recyclable")).await.unwrap();
        repo.soft_delete_job(&dirs, &first.id).await.unwrap();
        // Same name, fresh row — must not be rejected as a duplicate.
        let second = repo.create_job(&dirs, make("recyclable")).await.unwrap();
        assert_ne!(first.id, second.id);
        std::env::remove_var("KRONLOOP_DATA_DIR");
    }

    #[tokio::test]
    async fn repo_run_lifecycle() {
        let repo = db::Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("KRONLOOP_DATA_DIR", tmp.path());
        let dirs = paths::Dirs::resolve().unwrap();
        dirs.ensure().unwrap();

        let job = repo
            .create_job(
                &dirs,
                job::NewJob {
                    env_mode: None,
                    name: "r".into(),
                    cron: "* * * * *".into(),
                    prompt_body: "x".into(),
                    enabled: true,
                    model: None,
                    cwd: None,
                    allowed_tools: None,
                    mcp: None,
                    env: None,
                    timeout_sec: None,
                    dangerously_skip_permissions: false,
                    post_run_hook: None,
                    secret_keys: vec![],
                    run_once: false,
                    kronbot_id: None,
                    runtime: None,
                    ask_first: None,
                    boxed: None,
                    box_folders: None,
                },
            )
            .await
            .unwrap();

        let run = repo
            .start_run(&dirs, &job.id, run::Trigger::Manual)
            .await
            .unwrap();
        assert!(run.ended_at.is_none());
        assert!(run.exit_code.is_none());

        repo.finish_run(&run.id, 0, 1234, false, None, None)
            .await
            .unwrap();
        let done = repo.get_run(&run.id).await.unwrap();
        assert_eq!(done.exit_code, Some(0));
        assert_eq!(done.duration_ms, Some(1234));

        let rows = repo
            .list_runs(run::RunFilters {
                job_id: Some(job.id.clone()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        std::env::remove_var("KRONLOOP_DATA_DIR");
    }

    #[test]
    fn schema_valid_new_job() {
        let nj = job::NewJob {
            env_mode: None,
            name: "ok".into(),
            cron: "0 9 * * *".into(),
            prompt_body: "hello".into(),
            enabled: true,
            model: None,
            cwd: None,
            allowed_tools: None,
            mcp: None,
            env: None,
            timeout_sec: None,
            dangerously_skip_permissions: false,
            post_run_hook: None,
            secret_keys: vec![],
            run_once: false,
            kronbot_id: None,
            runtime: None,
            ask_first: None,
            boxed: None,
            box_folders: None,
        };
        schema::validate_new(&nj).unwrap();
    }

    #[test]
    fn schema_rejects_empty_name() {
        let nj = job::NewJob {
            env_mode: None,
            name: "".into(),
            cron: "* * * * *".into(),
            prompt_body: "x".into(),
            enabled: true,
            model: None,
            cwd: None,
            allowed_tools: None,
            mcp: None,
            env: None,
            timeout_sec: None,
            dangerously_skip_permissions: false,
            post_run_hook: None,
            secret_keys: vec![],
            run_once: false,
            kronbot_id: None,
            runtime: None,
            ask_first: None,
            boxed: None,
            box_folders: None,
        };
        let err = schema::validate_new(&nj).unwrap_err();
        assert!(matches!(err, CoreError::Validation { ref field, .. } if field == "name"));
    }

    #[test]
    fn schema_rejects_bad_cron() {
        let nj = job::NewJob {
            env_mode: None,
            name: "a".into(),
            cron: "not a cron".into(),
            prompt_body: "x".into(),
            enabled: true,
            model: None,
            cwd: None,
            allowed_tools: None,
            mcp: None,
            env: None,
            timeout_sec: None,
            dangerously_skip_permissions: false,
            post_run_hook: None,
            secret_keys: vec![],
            run_once: false,
            kronbot_id: None,
            runtime: None,
            ask_first: None,
            boxed: None,
            box_folders: None,
        };
        let err = schema::validate_new(&nj).unwrap_err();
        assert!(matches!(err, CoreError::Validation { ref field, .. } if field == "cron"));
    }

    #[test]
    fn schema_rejects_empty_prompt() {
        let nj = job::NewJob {
            env_mode: None,
            name: "a".into(),
            cron: "* * * * *".into(),
            prompt_body: "   ".into(),
            enabled: true,
            model: None,
            cwd: None,
            allowed_tools: None,
            mcp: None,
            env: None,
            timeout_sec: None,
            dangerously_skip_permissions: false,
            post_run_hook: None,
            secret_keys: vec![],
            run_once: false,
            kronbot_id: None,
            runtime: None,
            ask_first: None,
            boxed: None,
            box_folders: None,
        };
        let err = schema::validate_new(&nj).unwrap_err();
        assert!(matches!(err, CoreError::Validation { ref field, .. } if field == "prompt_body"));
    }

    #[tokio::test]
    async fn update_rejects_shell_metachar_in_name() {
        let repo = db::Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("KRONLOOP_DATA_DIR", tmp.path());
        let dirs = paths::Dirs::resolve().unwrap();
        dirs.ensure().unwrap();

        let j = repo
            .create_job(
                &dirs,
                job::NewJob {
                    env_mode: None,
                    name: "good".into(),
                    cron: "* * * * *".into(),
                    prompt_body: "x".into(),
                    enabled: true,
                    model: None,
                    cwd: None,
                    allowed_tools: None,
                    mcp: None,
                    env: None,
                    timeout_sec: None,
                    dangerously_skip_permissions: false,
                    post_run_hook: None,
                    secret_keys: vec![],
                    run_once: false,
                    kronbot_id: None,
                    runtime: None,
                    ask_first: None,
                    boxed: None,
                    box_folders: None,
                },
            )
            .await
            .unwrap();

        let bad = job::JobPatch {
            name: Some("bad; rm -rf /".into()),
            ..Default::default()
        };
        let err = repo.update_job(&dirs, &j.id, bad).await.unwrap_err();
        assert!(matches!(err, CoreError::Validation { ref field, .. } if field == "name"));
        std::env::remove_var("KRONLOOP_DATA_DIR");
    }

    #[tokio::test]
    async fn update_rejects_bad_cron_via_patch() {
        let repo = db::Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("KRONLOOP_DATA_DIR", tmp.path());
        let dirs = paths::Dirs::resolve().unwrap();
        dirs.ensure().unwrap();

        let j = repo
            .create_job(
                &dirs,
                job::NewJob {
                    env_mode: None,
                    name: "good".into(),
                    cron: "* * * * *".into(),
                    prompt_body: "x".into(),
                    enabled: true,
                    model: None,
                    cwd: None,
                    allowed_tools: None,
                    mcp: None,
                    env: None,
                    timeout_sec: None,
                    dangerously_skip_permissions: false,
                    post_run_hook: None,
                    secret_keys: vec![],
                    run_once: false,
                    kronbot_id: None,
                    runtime: None,
                    ask_first: None,
                    boxed: None,
                    box_folders: None,
                },
            )
            .await
            .unwrap();

        let err = repo
            .update_job(
                &dirs,
                &j.id,
                job::JobPatch {
                    cron: Some("not a cron".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::Validation { ref field, .. } if field == "cron"));
        std::env::remove_var("KRONLOOP_DATA_DIR");
    }

    #[tokio::test]
    async fn update_rejects_out_of_range_timeout() {
        let repo = db::Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("KRONLOOP_DATA_DIR", tmp.path());
        let dirs = paths::Dirs::resolve().unwrap();
        dirs.ensure().unwrap();

        let j = repo
            .create_job(
                &dirs,
                job::NewJob {
                    env_mode: None,
                    name: "good".into(),
                    cron: "* * * * *".into(),
                    prompt_body: "x".into(),
                    enabled: true,
                    model: None,
                    cwd: None,
                    allowed_tools: None,
                    mcp: None,
                    env: None,
                    timeout_sec: None,
                    dangerously_skip_permissions: false,
                    post_run_hook: None,
                    secret_keys: vec![],
                    run_once: false,
                    kronbot_id: None,
                    runtime: None,
                    ask_first: None,
                    boxed: None,
                    box_folders: None,
                },
            )
            .await
            .unwrap();

        let err = repo
            .update_job(
                &dirs,
                &j.id,
                job::JobPatch {
                    timeout_sec: Some(999_999),
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::Validation { ref field, .. } if field == "timeout_sec"));
        std::env::remove_var("KRONLOOP_DATA_DIR");
    }

    #[tokio::test]
    async fn update_accepts_valid_rename() {
        let repo = db::Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("KRONLOOP_DATA_DIR", tmp.path());
        let dirs = paths::Dirs::resolve().unwrap();
        dirs.ensure().unwrap();

        let j = repo
            .create_job(
                &dirs,
                job::NewJob {
                    env_mode: None,
                    name: "good".into(),
                    cron: "* * * * *".into(),
                    prompt_body: "x".into(),
                    enabled: true,
                    model: None,
                    cwd: None,
                    allowed_tools: None,
                    mcp: None,
                    env: None,
                    timeout_sec: None,
                    dangerously_skip_permissions: false,
                    post_run_hook: None,
                    secret_keys: vec![],
                    run_once: false,
                    kronbot_id: None,
                    runtime: None,
                    ask_first: None,
                    boxed: None,
                    box_folders: None,
                },
            )
            .await
            .unwrap();

        let updated = repo
            .update_job(
                &dirs,
                &j.id,
                job::JobPatch {
                    name: Some("renamed-ok".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(updated.name, "renamed-ok");
        std::env::remove_var("KRONLOOP_DATA_DIR");
    }

    #[tokio::test]
    async fn job_secret_keys_roundtrip() {
        let repo = db::Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("KRONLOOP_DATA_DIR", tmp.path());
        let dirs = paths::Dirs::resolve().unwrap();
        dirs.ensure().unwrap();

        let new = job::NewJob {
            env_mode: None,
            name: "with-secrets".into(),
            cron: "0 9 * * *".into(),
            prompt_body: "do thing".into(),
            enabled: true,
            model: None,
            cwd: None,
            allowed_tools: None,
            mcp: None,
            env: None,
            timeout_sec: None,
            dangerously_skip_permissions: false,
            post_run_hook: None,
            secret_keys: vec!["GITHUB_TOKEN".into(), "NTFY_TOPIC".into()],
            run_once: false,
            kronbot_id: None,
            runtime: None,
            ask_first: None,
            boxed: None,
            box_folders: None,
        };
        let job = repo.create_job(&dirs, new).await.unwrap();
        assert_eq!(job.secret_keys, vec!["GITHUB_TOKEN", "NTFY_TOPIC"]);

        let got = repo.get_job(&job.id).await.unwrap();
        assert_eq!(got.secret_keys, vec!["GITHUB_TOKEN", "NTFY_TOPIC"]);

        std::env::remove_var("KRONLOOP_DATA_DIR");
    }

    #[tokio::test]
    async fn known_secret_names_crud() {
        let repo = db::Repo::open_in_memory().await.unwrap();
        assert!(repo.list_known_secret_names().await.unwrap().is_empty());

        repo.record_known_secret_name("GITHUB_TOKEN").await.unwrap();
        repo.record_known_secret_name("NTFY_TOPIC").await.unwrap();
        repo.record_known_secret_name("GITHUB_TOKEN").await.unwrap(); // idempotent
        let listed = repo.list_known_secret_names().await.unwrap();
        assert_eq!(listed, vec!["GITHUB_TOKEN", "NTFY_TOPIC"]);

        repo.forget_known_secret_name("GITHUB_TOKEN").await.unwrap();
        assert_eq!(
            repo.list_known_secret_names().await.unwrap(),
            vec!["NTFY_TOPIC"]
        );

        // Forgetting a name that was never recorded is a no-op.
        repo.forget_known_secret_name("NEVER_EXISTED")
            .await
            .unwrap();
    }
}

#[cfg(test)]
mod migration_tests {
    use crate::db::Repo;
    #[tokio::test]
    async fn migration_0008_tables_exist() {
        let r = Repo::open_in_memory().await.unwrap();
        for name in ["kronbots", "kronbot_memory_revisions"] {
            let n: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?",
            )
            .bind(name)
            .fetch_one(&r.pool)
            .await
            .unwrap();
            assert_eq!(n, 1);
        }
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pragma_table_info('jobs') WHERE name='kronbot_id'",
        )
        .fetch_one(&r.pool)
        .await
        .unwrap();
        assert_eq!(n, 1);
    }
    #[tokio::test]
    async fn migration_0008_on_v051_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("old.db");
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                sqlx::sqlite::SqliteConnectOptions::new()
                    .filename(&path)
                    .create_if_missing(true),
            )
            .await
            .unwrap();
        let mut old = sqlx::migrate!("./migrations");
        old.migrations = old
            .migrations
            .iter()
            .filter(|m| m.version <= 7)
            .cloned()
            .collect::<Vec<_>>()
            .into();
        old.run(&pool).await.unwrap();
        sqlx::query("INSERT INTO jobs(id,name,cron,prompt_path,created_at,updated_at) VALUES('old','old','* * * * *','old.md',1,1)")
            .execute(&pool).await.unwrap();
        pool.close().await;
        let r = Repo::open_file(&path).await.unwrap();
        let row: (String, Option<String>) =
            sqlx::query_as("SELECT name,kronbot_id FROM jobs WHERE id='old'")
                .fetch_one(&r.pool)
                .await
                .unwrap();
        assert_eq!(row, ("old".into(), None));
    }
}
