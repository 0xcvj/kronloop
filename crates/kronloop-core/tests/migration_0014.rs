use kronloop_core::db::Repo;
use kronloop_core::memory::trust::TrustPolicy;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

/// A11: every bot that 0013 put on `strict` is back on `standard` (no owner
/// could have chosen strict: there was no setter).
#[tokio::test]
async fn migration_0014_turns_strict_back_to_standard() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("v13.db");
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
        .filter(|m| m.version <= 13)
        .cloned()
        .collect::<Vec<_>>()
        .into();
    old.run(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO kronbots(id,name,slug,avatar_color,created_at,updated_at,memory_trust_policy)
         VALUES('b1','One','one','#000000',1,1,'strict'),
               ('b2','Two','two','#000000',1,1,'standard')",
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
        Some("15")
    );
    for id in ["b1", "b2"] {
        assert_eq!(
            repo.memory_settings(id).await.unwrap().trust_policy,
            TrustPolicy::Standard,
            "{id}"
        );
    }
    // The owner can put one bot on strict afterwards, and it sticks.
    repo.set_trust_policy("b1", TrustPolicy::Strict)
        .await
        .unwrap();
    assert_eq!(
        repo.memory_settings("b1").await.unwrap().trust_policy,
        TrustPolicy::Strict
    );
    assert_eq!(
        repo.memory_settings("b2").await.unwrap().trust_policy,
        TrustPolicy::Standard
    );
}
