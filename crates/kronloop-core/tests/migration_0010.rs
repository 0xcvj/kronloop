use kronloop_core::{db::Repo, job::EnvMode, paths::Dirs};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;

#[derive(Debug, PartialEq, Eq, sqlx::FromRow)]
struct RunSnapshot {
    id: String,
    job_id: String,
    kronbot_id: Option<String>,
    disposition: String,
    trigger: String,
    started_at: i64,
    ended_at: Option<i64>,
    exit_code: Option<i32>,
    duration_ms: Option<i64>,
    tokens_in: Option<i64>,
    tokens_out: Option<i64>,
    timed_out: bool,
    log_path: String,
}

#[derive(Debug, PartialEq, Eq, sqlx::FromRow)]
struct RevisionSnapshot {
    id: String,
    kronbot_id: String,
    run_id: Option<String>,
    source: String,
    file: String,
    before_hash: Option<String>,
    after_hash: Option<String>,
    snapshot_path: String,
    diff: String,
    over_limit: bool,
    created_at: i64,
}

async fn counts(pool: &SqlitePool) -> (i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM runs), (SELECT COUNT(*) FROM kronbot_memory_revisions)",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn legacy_runs(pool: &SqlitePool) -> Vec<RunSnapshot> {
    sqlx::query_as("SELECT r.*, j.kronbot_id, 'executed' AS disposition FROM runs r LEFT JOIN jobs j ON j.id=r.job_id ORDER BY r.id")
        .fetch_all(pool).await.unwrap()
}

async fn legacy_revisions(pool: &SqlitePool) -> Vec<RevisionSnapshot> {
    sqlx::query_as("SELECT *, over_budget AS over_limit FROM kronbot_memory_revisions ORDER BY id")
        .fetch_all(pool)
        .await
        .unwrap()
}

fn dirs(root: &std::path::Path) -> Dirs {
    Dirs {
        data: root.into(),
        prompts: root.join("prompts"),
        logs: root.join("logs"),
        runs: root.join("runs"),
        backups: root.join("backups"),
        kronbots: root.join("kronbots"),
    }
}

async fn v9_fixture(path: &std::path::Path) -> SqlitePool {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await
        .unwrap();
    let mut old = sqlx::migrate!("./migrations");
    old.migrations = old
        .migrations
        .iter()
        .filter(|m| m.version <= 9)
        .cloned()
        .collect::<Vec<_>>()
        .into();
    old.run(&pool).await.unwrap();
    sqlx::query("INSERT INTO kronbots(id,name,slug,avatar_color,created_at,updated_at) VALUES('bot','Bot','bot','#CC3300',1,1)")
        .execute(&pool).await.unwrap();
    for i in 0..3 {
        sqlx::query("INSERT INTO jobs(id,name,cron,prompt_path,kronbot_id,created_at,updated_at) VALUES(?,?,'* * * * *','old.md',?,1,1)")
            .bind(format!("job-{i}")).bind(format!("job-{i}"))
            .bind(if i == 2 { None } else { Some("bot") }).execute(&pool).await.unwrap();
    }
    // Five original runs, one plain-job run, and one genuinely in-flight run.
    // Vary timestamps, exit codes, counters, and paths to catch swapped or reset columns.
    for i in 0..7 {
        let started = 10_000 + i * 1_000;
        let ended = (i != 6).then_some(started + 100 + i);
        let exit_code = (i != 6).then_some(i - 2);
        let job = if i == 5 { 2 } else { i % 2 };
        sqlx::query("INSERT INTO runs(id,job_id,trigger,started_at,ended_at,exit_code,duration_ms,tokens_in,tokens_out,timed_out,log_path) VALUES(?,?,?,?,?,?,?,?,?,?,?)")
            .bind(format!("run-{i}")).bind(format!("job-{job}"))
            .bind(if i % 2 == 0 { "scheduled" } else { "manual" })
            .bind(started).bind(ended).bind(exit_code).bind(ended.map(|end| end - started))
            .bind(1_000 + i).bind(2_000 + i).bind(i == 2).bind(format!("run-{i}.log"))
            .execute(&pool).await.unwrap();
    }
    for (i, source) in [(0, "manual"), (1, "run")] {
        sqlx::query("INSERT INTO kronbot_memory_revisions(id,kronbot_id,run_id,source,file,before_hash,after_hash,snapshot_path,diff,over_budget,created_at) VALUES(?,'bot',?,?,'MEMORY.md',?,?,?,?,?,?)")
            .bind(format!("rev-{i}")).bind(format!("run-{i}")).bind(source)
            .bind((i == 1).then(|| format!("before-hash-{i}")))
            .bind((i == 0).then(|| format!("after-hash-{i}")))
            .bind(format!("snapshot-{i}"))
            .bind(format!("--- before-{i}\n+++ after-{i}\n-old-{i}\n+new-{i}\n"))
            .bind(i).bind(1_001 + i).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO audit_log(ts,action,context_kind,job_id,run_id,detail,success) VALUES(1,'fixture','job_run',?,?,?,1)")
            .bind(format!("job-{i}")).bind(format!("run-{i}")).bind(format!("audit-{i}")).execute(&pool).await.unwrap();
    }
    pool
}

#[tokio::test]
async fn migration_0010_keeps_runs_revisions_and_links() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("v9.db");
    let old = v9_fixture(&path).await;
    let before_counts = counts(&old).await;
    let before_runs = legacy_runs(&old).await;
    let before_revisions = legacy_revisions(&old).await;
    old.close().await;
    let repo = Repo::open_file(&path).await.unwrap();
    assert_eq!(
        repo.settings_get("schema_version")
            .await
            .unwrap()
            .as_deref(),
        Some("14")
    );
    for (table, expected) in [
        ("jobs", 3),
        ("runs", 7),
        ("kronbot_memory_revisions", 2),
        ("audit_log", 2),
    ] {
        let count: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(&repo.pool)
            .await
            .unwrap();
        assert_eq!(count, expected, "{table}");
    }
    assert_eq!(repo.get_kronbot("bot").await.unwrap().memory_layout, 1);
    let inflight_index: String = sqlx::query_scalar(
        "SELECT sql FROM sqlite_master WHERE type='index' AND name='idx_runs_inflight'",
    )
    .fetch_one(&repo.pool)
    .await
    .unwrap();
    assert!(inflight_index.contains("runs(started_at) WHERE ended_at IS NULL"));
    let foreign_key_columns: Vec<(String,)> =
        sqlx::query_as("SELECT \"from\" FROM pragma_foreign_key_list('runs') ORDER BY \"from\"")
            .fetch_all(&repo.pool)
            .await
            .unwrap();
    assert_eq!(
        foreign_key_columns,
        vec![("job_id".into(),), ("kronbot_id".into(),)]
    );
    assert_eq!(counts(&repo.pool).await, before_counts);
    let runs: Vec<RunSnapshot> = sqlx::query_as("SELECT * FROM runs ORDER BY id")
        .fetch_all(&repo.pool)
        .await
        .unwrap();
    assert_eq!(runs, before_runs);
    assert_eq!(
        runs.iter()
            .find(|run| run.id == "run-5")
            .unwrap()
            .kronbot_id,
        None
    );
    let revisions: Vec<RevisionSnapshot> =
        sqlx::query_as("SELECT * FROM kronbot_memory_revisions ORDER BY id")
            .fetch_all(&repo.pool)
            .await
            .unwrap();
    assert_eq!(revisions, before_revisions);
    // An unfinished legacy run stays open and executed, never deferred.
    let open = repo.list_open_runs().await.unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].id, "run-6");
    assert_eq!(open[0].ended_at, None);
    assert_eq!(open[0].exit_code, None);
    assert_eq!(
        open[0].disposition,
        kronloop_core::run::Disposition::Executed
    );
    let deferred: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM runs WHERE disposition LIKE 'deferred_%'")
            .fetch_one(&repo.pool)
            .await
            .unwrap();
    assert_eq!(deferred, 0);
    type MigratedRevision = (String, String, String, String, String, String, String, i64);
    let revisions: Vec<MigratedRevision> = sqlx::query_as("SELECT id,run_id,file,scope,author,rank,source_trust,over_limit FROM kronbot_memory_revisions ORDER BY id")
        .fetch_all(&repo.pool).await.unwrap();
    assert_eq!(
        revisions,
        vec![
            (
                "rev-0".into(),
                "run-0".into(),
                "MEMORY.md".into(),
                "bot".into(),
                "owner".into(),
                "owner".into(),
                "owner".into(),
                0
            ),
            (
                "rev-1".into(),
                "run-1".into(),
                "MEMORY.md".into(),
                "bot".into(),
                "bot".into(),
                "bot".into(),
                "exposed".into(),
                1
            ),
        ]
    );
    let audits: Vec<(i64, String, String, String)> =
        sqlx::query_as("SELECT id,job_id,run_id,detail FROM audit_log ORDER BY id")
            .fetch_all(&repo.pool)
            .await
            .unwrap();
    assert_eq!(
        audits,
        vec![
            (1, "job-0".into(), "run-0".into(), "audit-0".into()),
            (2, "job-1".into(), "run-1".into(), "audit-1".into())
        ]
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("PRAGMA foreign_keys")
            .fetch_one(&repo.pool)
            .await
            .unwrap(),
        1
    );
    assert!(sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(&repo.pool)
        .await
        .unwrap()
        .is_empty());
    // The renamed foreign key must still point at runs, with SET NULL semantics.
    sqlx::query("DELETE FROM runs WHERE id='run-0'")
        .execute(&repo.pool)
        .await
        .unwrap();
    let link: Option<String> =
        sqlx::query_scalar("SELECT run_id FROM kronbot_memory_revisions WHERE id='rev-0'")
            .fetch_one(&repo.pool)
            .await
            .unwrap();
    assert_eq!(link, None);
}

#[tokio::test]
async fn migration_0010_copy_keeps_run_without_matching_job() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("orphan-v9.db");
    let old = v9_fixture(&path).await;
    // A missing parent is already invalid v9 data. Disable FK enforcement only
    // to construct that historical fixture; production migrations keep it on.
    sqlx::query("PRAGMA foreign_keys=OFF")
        .execute(&old)
        .await
        .unwrap();
    sqlx::query("INSERT INTO runs(id,job_id,trigger,started_at,ended_at,exit_code,log_path) VALUES('run-without-job','missing-job','manual',99999,100001,42,'orphan.log')")
        .execute(&old).await.unwrap();
    sqlx::query("UPDATE kronbot_memory_revisions SET run_id='run-without-job' WHERE id='rev-1'")
        .execute(&old)
        .await
        .unwrap();
    let before_counts = counts(&old).await;
    let before_runs = legacy_runs(&old).await;
    let before_revisions = legacy_revisions(&old).await;
    old.close().await;

    // The real migration must reject the invalid job FK and roll back safely.
    // LEFT JOIN cannot repair a missing job while preserving that foreign key.
    let error = Repo::open_file(&path).await.unwrap_err();
    assert!(
        error.to_string().contains("FOREIGN KEY constraint failed"),
        "{error}"
    );
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .foreign_keys(false),
        )
        .await
        .unwrap();
    assert_eq!(counts(&pool).await, before_counts);
    assert_eq!(legacy_runs(&pool).await, before_runs);
    assert_eq!(legacy_revisions(&pool).await, before_revisions);
    let version: String =
        sqlx::query_scalar("SELECT value FROM settings WHERE key='schema_version'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(version, "9");

    // Exercise the actual copy SQL without FK enforcement to distinguish
    // copying every row from silently dropping the missing-job run.
    let (copy_sql, _) = include_str!("../migrations/0010_foundations.sql")
        .split_once("CREATE TABLE kronbot_memory_revisions_new")
        .unwrap();
    sqlx::raw_sql(copy_sql).execute(&pool).await.unwrap();
    let copied: Vec<RunSnapshot> = sqlx::query_as("SELECT * FROM runs_new ORDER BY id")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(copied, before_runs);
    let orphan = copied
        .iter()
        .find(|run| run.id == "run-without-job")
        .unwrap();
    assert_eq!(orphan.job_id, "missing-job");
    assert_eq!(orphan.kronbot_id, None);
}

#[tokio::test]
async fn run_origin_check_rejects_two_origins() {
    let repo = Repo::open_in_memory().await.unwrap();
    // Valid single-origin control: this must succeed before testing rejection.
    sqlx::query("INSERT INTO runs(id,trigger,consolidation_id,started_at,log_path) VALUES('valid','consolidation','c',1,'log')")
        .execute(&repo.pool).await.unwrap();
    for sql in [
        "INSERT INTO runs(id,trigger,consolidation_id,test_run_id,started_at,log_path) VALUES('two','consolidation','c','t',1,'log')",
        "INSERT INTO runs(id,trigger,started_at,log_path) VALUES('missing','scheduled',1,'log')",
    ] {
        let err = sqlx::query(sql).execute(&repo.pool).await.unwrap_err();
        assert!(matches!(err, sqlx::Error::Database(ref e) if e.is_check_violation()), "{err}");
    }
}

#[tokio::test]
async fn new_job_defaults_to_clean_env_existing_stay_inherit() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("v9.db");
    v9_fixture(&path).await.close().await;
    let repo = Repo::open_file(&path).await.unwrap();
    for job in repo.list_jobs(false).await.unwrap() {
        assert_eq!(job.env_mode, EnvMode::Inherit);
        assert_eq!(job.kind, kronloop_core::job::JobKind::User);
        assert_eq!(job.memory_access, kronloop_core::job::MemoryAccess::Write);
    }
    let input = serde_json::json!({"name":"new", "cron":"* * * * *", "prompt_body":"hello", "enabled":true});
    let job = repo
        .create_job(
            &dirs(tmp.path()),
            serde_json::from_value(input.clone()).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(job.env_mode, EnvMode::Clean);
    let mut input = input;
    input["name"] = "explicit".into();
    input["env_mode"] = "inherit".into();
    let job = repo
        .create_job(&dirs(tmp.path()), serde_json::from_value(input).unwrap())
        .await
        .unwrap();
    assert_eq!(job.env_mode, EnvMode::Inherit);
}
