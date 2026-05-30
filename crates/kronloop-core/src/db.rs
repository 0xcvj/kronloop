use crate::errors::{CoreError, CoreResult};
use crate::job::{Job, JobPatch, NewJob};
use crate::paths::Dirs;
use crate::run::{HeatmapDay, Run, RunFilters, Trigger};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use sqlx::ConnectOptions;
use std::path::Path;
use std::str::FromStr;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

#[derive(Debug, Clone)]
pub struct Repo {
    pub pool: SqlitePool,
}

impl Repo {
    pub async fn open_file(path: &Path) -> CoreResult<Self> {
        let opts =
            SqliteConnectOptions::from_str(&format!("sqlite://{}?mode=rwc", path.display()))?
                .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
                .synchronous(sqlx::sqlite::SqliteSynchronous::Normal)
                .busy_timeout(std::time::Duration::from_secs(5))
                .foreign_keys(true)
                .disable_statement_logging();
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(opts)
            .await?;
        MIGRATOR.run(&pool).await?;
        Ok(Self { pool })
    }

    pub async fn open_in_memory() -> CoreResult<Self> {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:")?.foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await?;
        MIGRATOR.run(&pool).await?;
        Ok(Self { pool })
    }

    pub async fn settings_get(&self, key: &str) -> CoreResult<Option<String>> {
        let row: Option<(String,)> = sqlx::query_as("SELECT value FROM settings WHERE key = ?1")
            .bind(key)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|(v,)| v))
    }

    pub async fn settings_set(&self, key: &str, value: &str) -> CoreResult<()> {
        sqlx::query(
            "INSERT INTO settings(key, value) VALUES(?1, ?2) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(key)
        .bind(value)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Returns all known secret names sorted ascending. Used by the Editor
    /// to render checkbox rows and by Settings to render the secrets list.
    pub async fn list_known_secret_names(&self) -> CoreResult<Vec<String>> {
        let rows: Vec<(String,)> =
            sqlx::query_as("SELECT name FROM known_secret_keys ORDER BY name ASC")
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.into_iter().map(|(n,)| n).collect())
    }

    /// Inserts `name` if not already present. Idempotent — re-recording a
    /// known name is a no-op (used during env-file import).
    pub async fn record_known_secret_name(&self, name: &str) -> CoreResult<()> {
        let now = chrono::Utc::now().timestamp_millis();
        sqlx::query(
            "INSERT INTO known_secret_keys(name, created_at) VALUES(?1, ?2) \
             ON CONFLICT(name) DO NOTHING",
        )
        .bind(name)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Removes `name` from the catalogue. The actual keyring entry must be
    /// deleted by the caller via `SecretBackend::delete`.
    pub async fn forget_known_secret_name(&self, name: &str) -> CoreResult<()> {
        sqlx::query("DELETE FROM known_secret_keys WHERE name = ?1")
            .bind(name)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn create_job(&self, dirs: &Dirs, new: NewJob) -> CoreResult<Job> {
        crate::schema::validate_new(&new)?;
        let id = uuid::Uuid::now_v7().to_string();
        let now = chrono::Utc::now().timestamp_millis();
        let prompt_path = dirs.prompt_path(&id);

        if self.get_job_by_name(&new.name).await?.is_some() {
            return Err(CoreError::DuplicateName(new.name));
        }

        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO jobs (id, name, cron, prompt_path, enabled, model, cwd, \
             allowed_tools, mcp, env, timeout_sec, dangerously_skip_permissions, \
             post_run_hook, secret_keys, run_once, created_at, updated_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
        )
        .bind(&id)
        .bind(&new.name)
        .bind(&new.cron)
        .bind(prompt_path.to_string_lossy().to_string())
        .bind(new.enabled as i64)
        .bind(new.model.as_deref())
        .bind(new.cwd.as_deref())
        .bind(
            new.allowed_tools
                .as_ref()
                .map(|v| serde_json::to_string(v).unwrap()),
        )
        .bind(new.mcp.as_ref().map(|v| serde_json::to_string(v).unwrap()))
        .bind(new.env.as_ref().map(|v| serde_json::to_string(v).unwrap()))
        .bind(new.timeout_sec.unwrap_or(600))
        .bind(new.dangerously_skip_permissions as i64)
        .bind(new.post_run_hook.as_deref())
        .bind(serde_json::to_string(&new.secret_keys).unwrap())
        .bind(new.run_once as i64)
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await?;

        std::fs::create_dir_all(prompt_path.parent().unwrap())?;
        std::fs::write(&prompt_path, &new.prompt_body)?;
        tx.commit().await?;

        self.get_job(&id).await
    }

    pub async fn get_job(&self, id: &str) -> CoreResult<Job> {
        let row: Option<Job> = sqlx::query_as::<_, Job>(
            "SELECT id, name, cron, prompt_path, \
             CAST(enabled AS BOOLEAN) AS enabled, \
             model, cwd, allowed_tools, mcp, env, timeout_sec, \
             CAST(dangerously_skip_permissions AS BOOLEAN) AS dangerously_skip_permissions, \
             post_run_hook, secret_keys, \
             CAST(run_once AS BOOLEAN) AS run_once, \
             deleted_at, created_at, updated_at FROM jobs WHERE id = ?1 AND deleted_at IS NULL",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| CoreError::JobNotFound(id.into()))
    }

    pub async fn get_job_by_name(&self, name: &str) -> CoreResult<Option<Job>> {
        // Soft-deleted rows are excluded so that (a) duplicate-name checks in
        // create_job/update_job don't block recycling a name and (b) kronloop-run
        // refuses to execute a job that was deleted.
        let row: Option<Job> = sqlx::query_as::<_, Job>(
            "SELECT id, name, cron, prompt_path, \
             CAST(enabled AS BOOLEAN) AS enabled, \
             model, cwd, allowed_tools, mcp, env, timeout_sec, \
             CAST(dangerously_skip_permissions AS BOOLEAN) AS dangerously_skip_permissions, \
             post_run_hook, secret_keys, \
             CAST(run_once AS BOOLEAN) AS run_once, \
             deleted_at, created_at, updated_at \
             FROM jobs WHERE name = ?1 AND deleted_at IS NULL",
        )
        .bind(name)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    pub async fn list_jobs(&self, include_deleted: bool) -> CoreResult<Vec<Job>> {
        let sql = if include_deleted {
            "SELECT id, name, cron, prompt_path, CAST(enabled AS BOOLEAN) AS enabled, \
             model, cwd, allowed_tools, mcp, env, timeout_sec, \
             CAST(dangerously_skip_permissions AS BOOLEAN) AS dangerously_skip_permissions, \
             post_run_hook, secret_keys, \
             CAST(run_once AS BOOLEAN) AS run_once, \
             deleted_at, created_at, updated_at FROM jobs ORDER BY created_at DESC"
        } else {
            "SELECT id, name, cron, prompt_path, CAST(enabled AS BOOLEAN) AS enabled, \
             model, cwd, allowed_tools, mcp, env, timeout_sec, \
             CAST(dangerously_skip_permissions AS BOOLEAN) AS dangerously_skip_permissions, \
             post_run_hook, secret_keys, \
             CAST(run_once AS BOOLEAN) AS run_once, \
             deleted_at, created_at, updated_at FROM jobs WHERE deleted_at IS NULL ORDER BY created_at DESC"
        };
        let rows: Vec<Job> = sqlx::query_as::<_, Job>(sql).fetch_all(&self.pool).await?;
        Ok(rows)
    }

    pub async fn update_job(&self, dirs: &Dirs, id: &str, patch: JobPatch) -> CoreResult<Job> {
        let current = self.get_job(id).await?;
        crate::schema::validate_patch(&patch, &current)?;
        let now = chrono::Utc::now().timestamp_millis();

        let name = patch.name.unwrap_or(current.name.clone());
        let cron = patch.cron.unwrap_or(current.cron.clone());
        let enabled = patch.enabled.unwrap_or(current.enabled);
        let model = patch.model.unwrap_or(current.model.clone());
        let cwd = patch.cwd.unwrap_or(current.cwd.clone());
        let allowed_tools = patch.allowed_tools.unwrap_or(current.allowed_tools.clone());
        let mcp = patch.mcp.unwrap_or(current.mcp.clone());
        let env = patch.env.unwrap_or(current.env.clone());
        let timeout_sec = patch.timeout_sec.unwrap_or(current.timeout_sec);
        let dangerously_skip_permissions = patch
            .dangerously_skip_permissions
            .unwrap_or(current.dangerously_skip_permissions);
        let post_run_hook = patch.post_run_hook.unwrap_or(current.post_run_hook.clone());
        let secret_keys = patch.secret_keys.unwrap_or(current.secret_keys.clone());
        let run_once = patch.run_once.unwrap_or(current.run_once);

        if name != current.name && self.get_job_by_name(&name).await?.is_some() {
            return Err(CoreError::DuplicateName(name));
        }

        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "UPDATE jobs SET name=?1, cron=?2, enabled=?3, model=?4, cwd=?5, \
             allowed_tools=?6, mcp=?7, env=?8, timeout_sec=?9, \
             dangerously_skip_permissions=?10, post_run_hook=?11, secret_keys=?12, \
             run_once=?13, updated_at=?14 WHERE id=?15",
        )
        .bind(&name)
        .bind(&cron)
        .bind(enabled as i64)
        .bind(model.as_deref())
        .bind(cwd.as_deref())
        .bind(
            allowed_tools
                .as_ref()
                .map(|v| serde_json::to_string(v).unwrap()),
        )
        .bind(mcp.as_ref().map(|v| serde_json::to_string(v).unwrap()))
        .bind(env.as_ref().map(|v| serde_json::to_string(v).unwrap()))
        .bind(timeout_sec)
        .bind(dangerously_skip_permissions as i64)
        .bind(post_run_hook.as_deref())
        .bind(serde_json::to_string(&secret_keys).unwrap())
        .bind(run_once as i64)
        .bind(now)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        if let Some(body) = patch.prompt_body {
            std::fs::write(dirs.prompt_path(id), body)?;
        }
        tx.commit().await?;
        self.get_job(id).await
    }

    /// Hard-delete a job row (no soft-delete column toggle). Used by the
    /// install-failure rollback path. Does not touch the prompt file.
    pub async fn hard_delete_job(&self, id: &str) -> CoreResult<()> {
        sqlx::query("DELETE FROM jobs WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn soft_delete_job(&self, dirs: &Dirs, id: &str) -> CoreResult<()> {
        let now = chrono::Utc::now().timestamp_millis();
        sqlx::query("UPDATE jobs SET enabled = 0, deleted_at = ?1, updated_at = ?1 WHERE id = ?2")
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;

        let src = dirs.prompt_path(id);
        if src.exists() {
            let dst = dirs.archive_prompt_path(id);
            std::fs::create_dir_all(dst.parent().unwrap())?;
            std::fs::rename(src, dst)?;
        }
        Ok(())
    }

    pub async fn start_run(&self, dirs: &Dirs, job_id: &str, trigger: Trigger) -> CoreResult<Run> {
        let id = uuid::Uuid::now_v7().to_string();
        let started = chrono::Utc::now().timestamp_millis();
        let log_path = dirs.log_path(&id);
        let trigger_str = match trigger {
            Trigger::Scheduled => "scheduled",
            Trigger::Manual => "manual",
        };
        sqlx::query(
            "INSERT INTO runs (id, job_id, trigger, started_at, log_path, timed_out) \
             VALUES (?1,?2,?3,?4,?5,0)",
        )
        .bind(&id)
        .bind(job_id)
        .bind(trigger_str)
        .bind(started)
        .bind(log_path.to_string_lossy().to_string())
        .execute(&self.pool)
        .await?;
        self.get_run(&id).await
    }

    pub async fn finish_run(
        &self,
        run_id: &str,
        exit_code: i32,
        duration_ms: i64,
        timed_out: bool,
        tokens_in: Option<i64>,
        tokens_out: Option<i64>,
    ) -> CoreResult<()> {
        let ended = chrono::Utc::now().timestamp_millis();
        sqlx::query(
            "UPDATE runs SET ended_at=?1, exit_code=?2, duration_ms=?3, \
             timed_out=?4, tokens_in=?5, tokens_out=?6 WHERE id=?7",
        )
        .bind(ended)
        .bind(exit_code)
        .bind(duration_ms)
        .bind(timed_out as i64)
        .bind(tokens_in)
        .bind(tokens_out)
        .bind(run_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_run(&self, id: &str) -> CoreResult<Run> {
        let row: Option<Run> = sqlx::query_as::<_, Run>(
            "SELECT id, job_id, trigger, started_at, ended_at, exit_code, \
             duration_ms, tokens_in, tokens_out, \
             CAST(timed_out AS BOOLEAN) AS timed_out, log_path FROM runs WHERE id = ?1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| CoreError::RunNotFound(id.into()))
    }

    pub async fn list_runs(&self, f: RunFilters) -> CoreResult<Vec<Run>> {
        let mut sql = String::from(
            "SELECT id, job_id, trigger, started_at, ended_at, exit_code, \
             duration_ms, tokens_in, tokens_out, CAST(timed_out AS BOOLEAN) AS timed_out, \
             log_path FROM runs WHERE 1=1",
        );
        if let Some(j) = &f.job_id {
            sql.push_str(&format!(" AND job_id = '{}'", j.replace('\'', "''")));
        }
        if let Some(s) = f.since {
            sql.push_str(&format!(" AND started_at >= {s}"));
        }
        if let Some(u) = f.until {
            sql.push_str(&format!(" AND started_at <= {u}"));
        }
        if f.only_failed {
            sql.push_str(" AND exit_code IS NOT NULL AND exit_code != 0");
        }
        sql.push_str(&format!(
            " ORDER BY started_at DESC LIMIT {} OFFSET {}",
            f.limit.clamp(1, 1000),
            f.offset.max(0)
        ));
        let rows: Vec<Run> = sqlx::query_as::<_, Run>(&sql).fetch_all(&self.pool).await?;
        Ok(rows)
    }

    pub async fn heatmap(&self, days: i64) -> CoreResult<Vec<HeatmapDay>> {
        let since = chrono::Utc::now().timestamp_millis() - days * 86_400_000;
        let rows: Vec<HeatmapDay> = sqlx::query_as::<_, HeatmapDay>(
            "SELECT strftime('%Y-%m-%d', started_at/1000, 'unixepoch') AS day, \
             COUNT(*) AS total, \
             SUM(CASE WHEN exit_code != 0 THEN 1 ELSE 0 END) AS failures \
             FROM runs WHERE started_at >= ?1 \
             GROUP BY day ORDER BY day DESC",
        )
        .bind(since)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    pub async fn reap_orphan_runs(&self, older_than_ms: i64) -> CoreResult<u64> {
        let cutoff = chrono::Utc::now().timestamp_millis() - older_than_ms;
        let res = sqlx::query(
            "UPDATE runs SET ended_at = ?1, exit_code = -1 \
             WHERE exit_code IS NULL AND started_at < ?2",
        )
        .bind(chrono::Utc::now().timestamp_millis())
        .bind(cutoff)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn audit_log_table_exists_after_migration() {
        let repo = Repo::open_in_memory().await.unwrap();
        let row: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM audit_log")
            .fetch_one(&repo.pool)
            .await
            .expect("audit_log table should exist after migrations");
        assert_eq!(row.0, 0);
    }
}
