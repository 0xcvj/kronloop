use kronloop_core::db::Repo;

async fn table_exists(repo: &Repo, name: &str) -> bool {
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sqlite_master WHERE type IN ('table','view') AND name=?1",
    )
    .bind(name)
    .fetch_one(&repo.pool)
    .await
    .unwrap();
    n == 1
}

async fn column_exists(repo: &Repo, table: &str, column: &str) -> bool {
    let n: i64 = sqlx::query_scalar(&format!(
        "SELECT count(*) FROM pragma_table_info('{table}') WHERE name=?1"
    ))
    .bind(column)
    .fetch_one(&repo.pool)
    .await
    .unwrap();
    n == 1
}

#[tokio::test]
async fn migration_0011_tables_exist() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = Repo::open_file(&tmp.path().join("k.db")).await.unwrap();
    assert_eq!(
        repo.settings_get("schema_version")
            .await
            .unwrap()
            .as_deref(),
        Some("12")
    );
    for table in [
        "memory_entities",
        "memory_facts",
        "memory_links",
        "memory_use_events",
        "memory_skill_outcomes",
        "memory_notes",
        "memory_proposals",
        "context_references",
        "owner_profile_revisions",
        "memory_known_hosts",
        "memory_seen_hosts",
        "memory_check_stats",
        "memory_fts",
    ] {
        assert!(table_exists(&repo, table).await, "missing table {table}");
    }
    for (table, column) in [
        ("kronbots", "memory_budget_chars"),
        ("kronbots", "memory_trust_policy"),
        ("kronbots", "legacy_block"),
        ("kronbots", "auto_quarantine_strikes"),
        ("jobs", "project_id"),
        ("jobs", "pinned_ids"),
        ("memory_entities", "source_trust"),
        ("memory_entities", "aliases"),
        ("memory_entities", "applies_to"),
        ("memory_entities", "created_at"),
    ] {
        assert!(
            column_exists(&repo, table, column).await,
            "missing column {table}.{column}"
        );
    }
    let line_type: String =
        sqlx::query_scalar("SELECT type FROM pragma_table_info('memory_links') WHERE name='line'")
            .fetch_one(&repo.pool)
            .await
            .unwrap();
    assert_eq!(line_type, "INTEGER");
    assert_eq!(
        repo.settings_get("notifier").await.unwrap().as_deref(),
        Some("none")
    );

    // memory_fts is a real FTS5 table: insert and match one row.
    sqlx::query(
        "INSERT INTO memory_fts(scope, entity_id, path, heading, title, aliases, text) \
         VALUES('bot:b1','dec-telegram-first-3c1a','decisions/telegram.md','Why', \
         'Telegram first','telegram-gateway','Telegram before desktop chat')",
    )
    .execute(&repo.pool)
    .await
    .unwrap();
    let hit: String =
        sqlx::query_scalar("SELECT entity_id FROM memory_fts WHERE memory_fts MATCH 'desktop'")
            .fetch_one(&repo.pool)
            .await
            .unwrap();
    assert_eq!(hit, "dec-telegram-first-3c1a");
}

#[tokio::test]
async fn migration_0011_defaults_on_existing_bot() {
    let repo = Repo::open_in_memory().await.unwrap();
    sqlx::query(
        "INSERT INTO kronbots(id,name,slug,avatar_color,created_at,updated_at) \
         VALUES('b1','Bot','bot','#000000',1,1)",
    )
    .execute(&repo.pool)
    .await
    .unwrap();
    let row: (i64, String, i64, Option<String>) = sqlx::query_as(
        "SELECT memory_budget_chars, memory_trust_policy, legacy_block, auto_quarantine_strikes \
         FROM kronbots WHERE id='b1'",
    )
    .fetch_one(&repo.pool)
    .await
    .unwrap();
    assert_eq!(row, (16_000, "standard".into(), 0, None));
}
