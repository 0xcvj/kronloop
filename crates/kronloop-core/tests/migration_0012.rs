use kronloop_core::db::Repo;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

#[tokio::test]
async fn migration_0012_preserves_existing_bots_and_sets_sleep_defaults() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("v11.db");
    let pool = SqlitePoolOptions::new()
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true),
        )
        .await
        .unwrap();
    let mut old = sqlx::migrate!("./migrations");
    old.migrations = old
        .iter()
        .filter(|m| m.version <= 11)
        .cloned()
        .collect::<Vec<_>>()
        .into();
    old.run(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO kronbots(id,name,slug,avatar_color,created_at,updated_at,memory_layout)
         VALUES('b1','Bot','bot','#000000',1,1,2)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO memory_entities(scope,id,kind,path,content_hash)
         VALUES('bot:b1','fct-first','fact','facts/first.md','existing')",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    let repo = Repo::open_file(&path).await.unwrap();
    assert_eq!(
        repo.settings_get("schema_version")
            .await
            .unwrap()
            .as_deref(),
        Some("12")
    );
    let settings: (
        i64,
        String,
        String,
        Option<String>,
        Option<String>,
        i64,
        i64,
        String,
    ) = sqlx::query_as(
        "SELECT memory_layout,consolidation_cron,consolidation_mode,consolidation_runtime,
                    consolidation_model,upkeep_invocations_per_day,upkeep_seconds_per_day,
                    priming_check_cron FROM kronbots WHERE id='b1'",
    )
    .fetch_one(&repo.pool)
    .await
    .unwrap();
    assert_eq!(
        settings,
        (
            2,
            "0 22 * * *".into(),
            "full".into(),
            None,
            None,
            4,
            1320,
            "0 14 * * 0".into()
        )
    );
    let hash: String =
        sqlx::query_scalar("SELECT content_hash FROM memory_entities WHERE id='fct-first'")
            .fetch_one(&repo.pool)
            .await
            .unwrap();
    assert_eq!(hash, "existing");
    for table in [
        "memory_snapshots",
        "memory_consolidations",
        "memory_conflicts",
        "memory_test_questions",
        "memory_test_runs",
        "memory_test_results",
    ] {
        let found: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type='table' AND name=?)",
        )
        .bind(table)
        .fetch_one(&repo.pool)
        .await
        .unwrap();
        assert!(found, "missing table {table}");
    }

    let err = sqlx::query("UPDATE kronbots SET consolidation_mode='off' WHERE id='b1'")
        .execute(&repo.pool)
        .await
        .unwrap_err();
    assert!(err.as_database_error().unwrap().is_check_violation());
}
