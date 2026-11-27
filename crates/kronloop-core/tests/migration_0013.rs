use kronloop_core::db::Repo;
use kronloop_core::memory::trust::TrustPolicy;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

/// VULN-003: bots on the old default `standard` become `strict`.
#[tokio::test]
async fn migration_0013_turns_standard_into_strict() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("v12.db");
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
        .filter(|m| m.version <= 12)
        .cloned()
        .collect::<Vec<_>>()
        .into();
    old.run(&pool).await.unwrap();
    // One bot on the column default, one written as standard, one strict.
    sqlx::query(
        "INSERT INTO kronbots(id,name,slug,avatar_color,created_at,updated_at)
         VALUES('b1','One','one','#000000',1,1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO kronbots(id,name,slug,avatar_color,created_at,updated_at,memory_trust_policy)
         VALUES('b2','Two','two','#000000',1,1,'standard'),
               ('b3','Three','three','#000000',1,1,'strict')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let before: String =
        sqlx::query_scalar("SELECT memory_trust_policy FROM kronbots WHERE id='b1'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(before, "standard");
    pool.close().await;

    let repo = Repo::open_file(&path).await.unwrap();
    assert_eq!(
        repo.settings_get("schema_version")
            .await
            .unwrap()
            .as_deref(),
        Some("13")
    );
    for id in ["b1", "b2", "b3"] {
        assert_eq!(
            repo.memory_settings(id).await.unwrap().trust_policy,
            TrustPolicy::Strict,
            "{id}"
        );
    }
    // The owner can still choose standard afterwards, and it sticks.
    repo.set_trust_policy("b1", TrustPolicy::Standard)
        .await
        .unwrap();
    assert_eq!(
        repo.memory_settings("b1").await.unwrap().trust_policy,
        TrustPolicy::Standard
    );
}
