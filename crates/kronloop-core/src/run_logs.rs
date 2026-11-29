//! Run log retention: old run log files are deleted, run rows stay.
//!
//! The setting [`RETENTION_KEY`] holds a number of days (default
//! [`RETENTION_DEFAULT_DAYS`]; `0` keeps every log). The newest
//! [`KEEP_LAST_RUNS`] runs of each job always keep their log, however old.
//! Only finished runs lose their log, and only a file that is the run's own
//! log in the data dir's `logs/` folder (`<run id>.log`) is ever deleted.

use crate::db::Repo;
use crate::paths::Dirs;
use crate::{CoreError, CoreResult};
use std::path::{Path, PathBuf};

/// Settings key: days a run log is kept.
pub const RETENTION_KEY: &str = "runs.log_retention_days";
pub const RETENTION_DEFAULT_DAYS: u32 = 90;
/// The newest runs of each job that always keep their log.
pub const KEEP_LAST_RUNS: usize = 20;
const DAY_MS: i64 = 86_400_000;

/// `0` or a whole number of days.
pub fn parse_retention(value: &str) -> CoreResult<u32> {
    value
        .trim()
        .parse::<u32>()
        .map_err(|_| CoreError::Validation {
            field: RETENTION_KEY.into(),
            message: format!("`{value}` is not a whole number of days (0 = keep forever)"),
        })
}

/// The retention in days (`0` = keep forever).
pub async fn retention_days(repo: &Repo) -> CoreResult<u32> {
    match repo.settings_get(RETENTION_KEY).await? {
        None => Ok(RETENTION_DEFAULT_DAYS),
        Some(v) => parse_retention(&v),
    }
}

/// Which runs a prune looks at.
#[derive(Debug, Clone, Copy)]
pub enum PruneScope<'a> {
    All,
    /// One job's runs (the end-of-run prune).
    Job(&'a str),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PrunedLog {
    pub run_id: String,
    pub job_id: Option<String>,
    pub path: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PruneReport {
    pub retention_days: u32,
    pub dry_run: bool,
    /// The logs deleted (or, on a dry run, that would be).
    pub removed: Vec<PrunedLog>,
    pub bytes: u64,
    /// Logs that should have gone but could not be deleted: (path, reason).
    pub failed: Vec<(String, String)>,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    job_id: Option<String>,
    started_at: i64,
    ended_at: Option<i64>,
    log_path: String,
}

/// Deletes the logs older than the retention (by the run's start), except
/// the newest [`KEEP_LAST_RUNS`] runs of each job. Runs without a job form
/// one group of their own. `dry_run` lists them and deletes nothing.
pub async fn prune_logs(
    repo: &Repo,
    dirs: &Dirs,
    scope: PruneScope<'_>,
    now_ms: i64,
    dry_run: bool,
) -> CoreResult<PruneReport> {
    let days = retention_days(repo).await?;
    let mut report = PruneReport {
        retention_days: days,
        dry_run,
        removed: Vec::new(),
        bytes: 0,
        failed: Vec::new(),
    };
    if days == 0 {
        return Ok(report);
    }
    let cutoff = now_ms - i64::from(days) * DAY_MS;
    let select = "SELECT id, job_id, started_at, ended_at, log_path FROM runs";
    let rows: Vec<Row> = match scope {
        PruneScope::All => {
            sqlx::query_as(&format!(
                "{select} ORDER BY job_id, started_at DESC, id DESC"
            ))
            .fetch_all(&repo.pool)
            .await?
        }
        PruneScope::Job(job_id) => {
            sqlx::query_as(&format!(
                "{select} WHERE job_id = ?1 ORDER BY started_at DESC, id DESC"
            ))
            .bind(job_id)
            .fetch_all(&repo.pool)
            .await?
        }
    };
    let logs_dir = std::fs::canonicalize(&dirs.logs).unwrap_or_else(|_| dirs.logs.clone());
    let mut group: Option<Option<String>> = None;
    let mut rank = 0usize;
    for row in rows {
        if group.as_ref() != Some(&row.job_id) {
            group = Some(row.job_id.clone());
            rank = 0;
        }
        rank += 1;
        if rank <= KEEP_LAST_RUNS || row.ended_at.is_none() || row.started_at >= cutoff {
            continue;
        }
        let Some(path) = own_log(&logs_dir, &row.id, &row.log_path) else {
            continue;
        };
        let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if !dry_run {
            if let Err(e) = std::fs::remove_file(&path) {
                report
                    .failed
                    .push((path.display().to_string(), e.to_string()));
                continue;
            }
        }
        report.bytes += bytes;
        report.removed.push(PrunedLog {
            run_id: row.id,
            job_id: row.job_id,
            path: path.display().to_string(),
            bytes,
        });
    }
    Ok(report)
}

/// The run's log file when it exists and is `<logs dir>/<run id>.log`; any
/// other path in the row is never touched.
fn own_log(logs_dir: &Path, run_id: &str, log_path: &str) -> Option<PathBuf> {
    let path = Path::new(log_path);
    if path.file_name()? != std::ffi::OsStr::new(&format!("{run_id}.log")) {
        return None;
    }
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let parent = std::fs::canonicalize(path.parent()?).ok()?;
    (parent == logs_dir).then(|| path.to_path_buf())
}

/// Whether a run's missing log was removed by retention: the run is older
/// than the retention (and retention is on).
pub fn removed_by_retention(started_at: i64, retention_days: u32, now_ms: i64) -> bool {
    retention_days > 0 && started_at < now_ms - i64::from(retention_days) * DAY_MS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::Trigger;

    async fn fx() -> (tempfile::TempDir, Dirs, Repo) {
        let root = tempfile::tempdir().unwrap();
        let r = root.path();
        let dirs = Dirs {
            data: r.into(),
            prompts: r.join("prompts"),
            logs: r.join("logs"),
            runs: r.join("runs"),
            backups: r.join("backups"),
            kronbots: r.join("kronbots"),
        };
        dirs.ensure().unwrap();
        let repo = Repo::open_file(&dirs.db_path()).await.unwrap();
        (root, dirs, repo)
    }

    async fn job(repo: &Repo, name: &str) -> String {
        let id = format!("{name}-id");
        let now = chrono::Utc::now().timestamp_millis();
        sqlx::query(
            "INSERT INTO jobs(id,name,cron,prompt_path,enabled,timeout_sec,created_at,updated_at) \
             VALUES(?1,?2,'* * * * *','/nowhere',1,60,?3,?3)",
        )
        .bind(&id)
        .bind(name)
        .bind(now)
        .execute(&repo.pool)
        .await
        .unwrap();
        id
    }

    /// `n` finished runs of `job_id`, one a day ending today, oldest first,
    /// each with a log file. Returns their ids, oldest first.
    async fn runs(repo: &Repo, dirs: &Dirs, job_id: &str, n: i64, now: i64) -> Vec<String> {
        let mut ids = Vec::new();
        for i in 0..n {
            let run = repo
                .start_run(dirs, job_id, Trigger::Scheduled)
                .await
                .unwrap();
            let started = now - (n - 1 - i) * DAY_MS;
            sqlx::query("UPDATE runs SET started_at=?1, ended_at=?1, exit_code=0 WHERE id=?2")
                .bind(started)
                .bind(&run.id)
                .execute(&repo.pool)
                .await
                .unwrap();
            std::fs::write(&run.log_path, "log\n").unwrap();
            ids.push(run.id);
        }
        ids
    }

    fn exists(dirs: &Dirs, id: &str) -> bool {
        dirs.log_path(id).exists()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn prune_keeps_the_last_20_and_drops_older_logs() {
        let (_root, dirs, repo) = fx().await;
        let now = chrono::Utc::now().timestamp_millis();
        let a = job(&repo, "a").await;
        let b = job(&repo, "b").await;
        // 30 runs a day apart: with 10 days of retention the 20 oldest are
        // past it, but only the 10 outside the newest 20 may go.
        repo.settings_set(RETENTION_KEY, "10").await.unwrap();
        let ids = runs(&repo, &dirs, &a, 30, now).await;
        // Job b: 5 old runs, all inside its newest 20: kept.
        let b_ids = runs(&repo, &dirs, &b, 5, now - 100 * DAY_MS).await;

        let dry = prune_logs(&repo, &dirs, PruneScope::All, now, true)
            .await
            .unwrap();
        assert_eq!(dry.removed.len(), 10);
        assert!(dry.dry_run);
        assert!(
            ids.iter().all(|id| exists(&dirs, id)),
            "dry run deletes nothing"
        );

        let report = prune_logs(&repo, &dirs, PruneScope::All, now, false)
            .await
            .unwrap();
        assert_eq!(report.removed.len(), 10);
        assert_eq!(report.bytes, 40);
        for (i, id) in ids.iter().enumerate() {
            assert_eq!(exists(&dirs, id), i >= 10, "run {i}");
        }
        assert!(b_ids.iter().all(|id| exists(&dirs, id)));
        // The rows stay.
        let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM runs")
            .fetch_one(&repo.pool)
            .await
            .unwrap();
        assert_eq!(rows, 35);
        // A second prune finds nothing left to do.
        let again = prune_logs(&repo, &dirs, PruneScope::All, now, false)
            .await
            .unwrap();
        assert!(again.removed.is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn prune_one_job_zero_keeps_forever_and_foreign_paths_are_left() {
        let (root, dirs, repo) = fx().await;
        let now = chrono::Utc::now().timestamp_millis();
        let a = job(&repo, "a").await;
        let b = job(&repo, "b").await;
        let a_ids = runs(&repo, &dirs, &a, 25, now - 200 * DAY_MS).await;
        let b_ids = runs(&repo, &dirs, &b, 25, now - 200 * DAY_MS).await;

        repo.settings_set(RETENTION_KEY, "0").await.unwrap();
        let report = prune_logs(&repo, &dirs, PruneScope::All, now, false)
            .await
            .unwrap();
        assert!(report.removed.is_empty(), "0 keeps forever");

        // Default (90 days): job a only.
        sqlx::query("DELETE FROM settings WHERE key=?1")
            .bind(RETENTION_KEY)
            .execute(&repo.pool)
            .await
            .unwrap();
        // A row whose log path points outside logs/ is never touched.
        let outside = root.path().join("keep-me.log");
        std::fs::write(&outside, "x").unwrap();
        sqlx::query("UPDATE runs SET log_path=?1 WHERE id=?2")
            .bind(outside.to_string_lossy().to_string())
            .bind(&a_ids[0])
            .execute(&repo.pool)
            .await
            .unwrap();
        let report = prune_logs(&repo, &dirs, PruneScope::Job(&a), now, false)
            .await
            .unwrap();
        assert_eq!(report.retention_days, 90);
        assert_eq!(report.removed.len(), 4, "{:?}", report.removed);
        assert!(outside.exists());
        assert!(b_ids.iter().all(|id| exists(&dirs, id)));
    }

    #[test]
    fn retention_values() {
        assert_eq!(parse_retention("0").unwrap(), 0);
        assert_eq!(parse_retention(" 30 ").unwrap(), 30);
        assert!(parse_retention("-1").is_err());
        assert!(parse_retention("ten").is_err());
        let now = 1_000 * DAY_MS;
        assert!(removed_by_retention(now - 91 * DAY_MS, 90, now));
        assert!(!removed_by_retention(now - 89 * DAY_MS, 90, now));
        assert!(!removed_by_retention(0, 0, now));
    }
}
