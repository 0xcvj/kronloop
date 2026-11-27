use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};

/// A file database migrated up to `version` (later migrations left out).
async fn migrated_to(path: &std::path::Path, version: i64) -> SqlitePool {
    let pool = SqlitePoolOptions::new()
        .connect_with(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true),
        )
        .await
        .unwrap();
    let mut m = sqlx::migrate!("./migrations");
    m.migrations = m
        .iter()
        .filter(|m| m.version <= version)
        .cloned()
        .collect::<Vec<_>>()
        .into();
    m.run(&pool).await.unwrap();
    pool
}

/// VULN-003: bots on the old default `standard` become `strict`. Checked
/// with migration 0013 as the last one: 0014 turns them back (A11).
#[tokio::test]
async fn migration_0013_turns_standard_into_strict() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("v12.db");
    let pool = migrated_to(&path, 12).await;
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

    let pool = migrated_to(&path, 13).await;
    let version: String =
        sqlx::query_scalar("SELECT value FROM settings WHERE key='schema_version'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(version, "13");
    for id in ["b1", "b2", "b3"] {
        let policy: String =
            sqlx::query_scalar("SELECT memory_trust_policy FROM kronbots WHERE id=?1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(policy, "strict", "{id}");
    }
}
