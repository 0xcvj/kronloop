use crate::errors::{CoreError, CoreResult};
use crate::job::{Job, JobPatch, NewJob};
use crate::paths::Dirs;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use sqlx::ConnectOptions;
use std::path::Path;
use std::str::FromStr;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

#[derive(Debug, Clone)]
pub struct Repo {
    pub(crate) pool: SqlitePool,
}

impl Repo {
    pub async fn open_file(path: &Path) -> CoreResult<Self> {
        let opts = SqliteConnectOptions::from_str(&format!(
            "sqlite://{}?mode=rwc",
            path.display()
        ))?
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
        let opts = SqliteConnectOptions::from_str("sqlite::memory:")?
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await?;
        MIGRATOR.run(&pool).await?;
        Ok(Self { pool })
    }

    pub async fn settings_get(&self, key: &str) -> CoreResult<Option<String>> {
        let row: Option<(String,)> =
            sqlx::query_as("SELECT value FROM settings WHERE key = ?1")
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

    pub async fn create_job(&self, dirs: &Dirs, new: NewJob) -> CoreResult<Job> {
        let id = uuid::Uuid::now_v7().to_string();
        let now = chrono::Utc::now().timestamp_millis();
        let prompt_path = dirs.prompt_path(&id);

        if self.get_job_by_name(&new.name).await?.is_some() {
            return Err(CoreError::DuplicateName(new.name));
        }

        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO jobs (id, name, cron, prompt_path, enabled, model, cwd, \
             allowed_tools, mcp, env, timeout_sec, created_at, updated_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
        )
        .bind(&id)
        .bind(&new.name)
        .bind(&new.cron)
        .bind(prompt_path.to_string_lossy().to_string())
        .bind(new.enabled as i64)
        .bind(new.model.as_deref())
        .bind(new.cwd.as_deref())
        .bind(new.allowed_tools.as_ref().map(|v| serde_json::to_string(v).unwrap()))
        .bind(new.mcp.as_ref().map(|v| serde_json::to_string(v).unwrap()))
        .bind(new.env.as_ref().map(|v| serde_json::to_string(v).unwrap()))
        .bind(new.timeout_sec.unwrap_or(600))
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
             deleted_at, created_at, updated_at FROM jobs WHERE id = ?1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| CoreError::JobNotFound(id.into()))
    }

    pub async fn get_job_by_name(&self, name: &str) -> CoreResult<Option<Job>> {
        let row: Option<Job> = sqlx::query_as::<_, Job>(
            "SELECT id, name, cron, prompt_path, \
             CAST(enabled AS BOOLEAN) AS enabled, \
             model, cwd, allowed_tools, mcp, env, timeout_sec, \
             deleted_at, created_at, updated_at FROM jobs WHERE name = ?1",
        )
        .bind(name)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    pub async fn list_jobs(&self, include_deleted: bool) -> CoreResult<Vec<Job>> {
        let sql = if include_deleted {
            "SELECT id, name, cron, prompt_path, CAST(enabled AS BOOLEAN) AS enabled, \
             model, cwd, allowed_tools, mcp, env, timeout_sec, deleted_at, created_at, updated_at \
             FROM jobs ORDER BY created_at DESC"
        } else {
            "SELECT id, name, cron, prompt_path, CAST(enabled AS BOOLEAN) AS enabled, \
             model, cwd, allowed_tools, mcp, env, timeout_sec, deleted_at, created_at, updated_at \
             FROM jobs WHERE deleted_at IS NULL ORDER BY created_at DESC"
        };
        let rows: Vec<Job> = sqlx::query_as::<_, Job>(sql).fetch_all(&self.pool).await?;
        Ok(rows)
    }

    pub async fn update_job(
        &self,
        dirs: &Dirs,
        id: &str,
        patch: JobPatch,
    ) -> CoreResult<Job> {
        let current = self.get_job(id).await?;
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

        if name != current.name {
            if self.get_job_by_name(&name).await?.is_some() {
                return Err(CoreError::DuplicateName(name));
            }
        }

        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "UPDATE jobs SET name=?1, cron=?2, enabled=?3, model=?4, cwd=?5, \
             allowed_tools=?6, mcp=?7, env=?8, timeout_sec=?9, updated_at=?10 WHERE id=?11",
        )
        .bind(&name)
        .bind(&cron)
        .bind(enabled as i64)
        .bind(model.as_deref())
        .bind(cwd.as_deref())
        .bind(allowed_tools.as_ref().map(|v| serde_json::to_string(v).unwrap()))
        .bind(mcp.as_ref().map(|v| serde_json::to_string(v).unwrap()))
        .bind(env.as_ref().map(|v| serde_json::to_string(v).unwrap()))
        .bind(timeout_sec)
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

    pub async fn soft_delete_job(&self, dirs: &Dirs, id: &str) -> CoreResult<()> {
        let now = chrono::Utc::now().timestamp_millis();
        sqlx::query(
            "UPDATE jobs SET enabled = 0, deleted_at = ?1, updated_at = ?1 WHERE id = ?2",
        )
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
}
