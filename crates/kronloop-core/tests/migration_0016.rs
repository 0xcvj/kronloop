use kronloop_core::db::Repo;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

/// Boxed spec B6: jobs that exist before 0016 stay unboxed with no extra
/// folders, and run exactly as before.
#[tokio::test]
async fn migration_0016_adds_boxed_columns() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("v15.db");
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
        .filter(|m| m.version <= 15)
        .cloned()
        .collect::<Vec<_>>()
        .into();
    old.run(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO jobs(id,name,cron,prompt_path,enabled,timeout_sec,created_at,updated_at,ask_first)
         VALUES('j1','old-asker','* * * * *','/p/j1.md',1,60,1,1,1),
               ('j2','old-plain','* * * * *','/p/j2.md',1,60,1,1,0)",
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
        Some("16")
    );
    for id in ["j1", "j2"] {
        let job = repo.get_job(id).await.unwrap();
        assert!(!job.boxed, "{id}");
        assert!(job.box_folders.is_empty(), "{id}");
    }
    assert!(repo.get_job("j1").await.unwrap().ask_first);
    let raw: Vec<(i64, String)> = sqlx::query_as("SELECT boxed, box_folders FROM jobs ORDER BY id")
        .fetch_all(&repo.pool)
        .await
        .unwrap();
    assert_eq!(raw, vec![(0, "[]".to_string()), (0, "[]".to_string())]);
}
