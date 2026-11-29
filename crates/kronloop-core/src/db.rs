use crate::errors::{CoreError, CoreResult};
use crate::job::{EnvMode, Job, JobKind, JobPatch, NewJob};
use crate::paths::Dirs;
use crate::run::{Disposition, HeatmapDay, Run, RunFilters, RunOrigin, Trigger};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use sqlx::ConnectOptions;
use std::path::Path;
use std::str::FromStr;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Checks a boxed job's extra folders against this data folder and the
/// owner's home folder. An empty list needs neither.
fn check_box_folders_in(folders: &[String], dirs: &Dirs) -> CoreResult<()> {
    if folders.is_empty() {
        return Ok(());
    }
    let home = directories::UserDirs::new()
        .map(|u| u.home_dir().to_path_buf())
        .ok_or_else(|| CoreError::Config("no home dir".into()))?;
    crate::schema::check_box_folders(folders, &dirs.data, &home)
}

/// Save-time runtime rules for a job (spec §4.1, §4.9): the runtime it runs
/// on (its own, else its bot's, else Claude) must be one this build runs; a
/// local spec needs a model (the job's, or the bot's when the runtimes match);
/// and a local job's own env can't set the names Kronloop sets for local
/// models. Returns the effective spec.
fn check_job_runtime(
    runtime: Option<&crate::runtime::RuntimeSpec>,
    bot: Option<&crate::kronbot::Kronbot>,
    model: Option<&str>,
    env: Option<&std::collections::BTreeMap<String, String>>,
) -> CoreResult<crate::runtime::RuntimeSpec> {
    use crate::runtime::{same_runtime, validate_local_model, validate_runtime, RuntimeSpec};
    let effective = crate::kronbot::invocation::effective_runtime_of(runtime, bot);
    validate_runtime(&effective)?;
    if effective.is_local() {
        let bot_model = bot
            .filter(|b| {
                let bot_spec = b
                    .default_runtime
                    .clone()
                    .unwrap_or_else(RuntimeSpec::claude);
                same_runtime(&bot_spec, &effective)
            })
            .and_then(|b| b.default_model.as_deref());
        let model = model.filter(|m| !m.is_empty()).or(bot_model);
        validate_local_model(&effective, model)?;
        if let Some(key) = env
            .into_iter()
            .flat_map(|e| e.keys())
            .find(|k| crate::ollama::is_reserved_for_local(k))
        {
            return Err(CoreError::Validation {
                field: "env".into(),
                message: format!("{key} is set by Kronloop for local models"),
            });
        }
    }
    Ok(effective)
}

/// A boxed job's working folder (see `schema::check_boxed_cwd`).
fn check_boxed_cwd_in(
    boxed: bool,
    cwd: Option<&str>,
    kronbot_id: Option<&str>,
    dirs: &Dirs,
) -> CoreResult<()> {
    if !boxed {
        return Ok(());
    }
    let home = crate::paths::home_dir()?;
    let bot_dir = kronbot_id.map(|id| dirs.kronbot_dir(id));
    crate::schema::check_boxed_cwd(cwd, bot_dir.as_deref(), &dirs.data, &home)
}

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
        crate::memory::fts5_self_test(&pool).await?;
        Ok(Self { pool })
    }

    pub async fn open_in_memory() -> CoreResult<Self> {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:")?.foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await?;
        MIGRATOR.run(&pool).await?;
        crate::memory::fts5_self_test(&pool).await?;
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

    pub async fn create_job(&self, dirs: &Dirs, mut new: NewJob) -> CoreResult<Job> {
        crate::schema::validate_new(&new)?;
        new.cron = crate::cron::normalize_expression(&new.cron)?;
        let bot = self.job_bot(new.kronbot_id.as_deref()).await?;
        let runtime_kind = check_job_runtime(
            new.runtime.as_ref(),
            bot.as_ref(),
            new.model.as_deref(),
            new.env.as_ref(),
        )?
        .kind;
        // A new Kronbot job on Claude asks first unless the owner chose otherwise.
        let ask_first = new.ask_first.unwrap_or(
            new.kronbot_id.is_some()
                && runtime_kind == crate::runtime::RuntimeKind::Claude
                && !new.dangerously_skip_permissions,
        );
        crate::schema::check_ask_first(ask_first, new.dangerously_skip_permissions, runtime_kind)?;
        // ... and runs in its box, on Linux and macOS.
        let boxed = new.boxed.unwrap_or(
            new.kronbot_id.is_some()
                && runtime_kind == crate::runtime::RuntimeKind::Claude
                && !cfg!(windows)
                && ask_first,
        );
        crate::schema::check_boxed(boxed, ask_first, runtime_kind)?;
        check_boxed_cwd_in(boxed, new.cwd.as_deref(), new.kronbot_id.as_deref(), dirs)?;
        let box_folders = new.box_folders.clone().unwrap_or_default();
        check_box_folders_in(&box_folders, dirs)?;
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
             post_run_hook, secret_keys, run_once, created_at, updated_at, env_mode, \
             kronbot_id, runtime, ask_first, boxed, box_folders) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23)",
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
        .bind(new.env_mode.unwrap_or(EnvMode::Clean))
        .bind(new.kronbot_id.as_deref())
        .bind(
            new.runtime
                .as_ref()
                .map(|v| serde_json::to_string(v).unwrap()),
        )
        .bind(ask_first as i64)
        .bind(boxed as i64)
        .bind(serde_json::to_string(&box_folders).unwrap())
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
             CAST(ask_first AS BOOLEAN) AS ask_first, \
             CAST(boxed AS BOOLEAN) AS boxed, box_folders, \
             runtime, kronbot_id, kind, memory_access, env_mode, deleted_at, created_at, updated_at FROM jobs WHERE id = ?1 AND deleted_at IS NULL",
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
             CAST(ask_first AS BOOLEAN) AS ask_first, \
             CAST(boxed AS BOOLEAN) AS boxed, box_folders, \
             runtime, kronbot_id, kind, memory_access, env_mode, deleted_at, created_at, updated_at \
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
             CAST(ask_first AS BOOLEAN) AS ask_first, \
             CAST(boxed AS BOOLEAN) AS boxed, box_folders, \
             runtime, kronbot_id, kind, memory_access, env_mode, deleted_at, created_at, updated_at FROM jobs ORDER BY created_at DESC"
        } else {
            "SELECT id, name, cron, prompt_path, CAST(enabled AS BOOLEAN) AS enabled, \
             model, cwd, allowed_tools, mcp, env, timeout_sec, \
             CAST(dangerously_skip_permissions AS BOOLEAN) AS dangerously_skip_permissions, \
             post_run_hook, secret_keys, \
             CAST(run_once AS BOOLEAN) AS run_once, \
             CAST(ask_first AS BOOLEAN) AS ask_first, \
             CAST(boxed AS BOOLEAN) AS boxed, box_folders, \
             runtime, kronbot_id, kind, memory_access, env_mode, deleted_at, created_at, updated_at FROM jobs WHERE deleted_at IS NULL ORDER BY created_at DESC"
        };
        let rows: Vec<Job> = sqlx::query_as::<_, Job>(sql).fetch_all(&self.pool).await?;
        Ok(rows)
    }

    pub async fn update_job(&self, dirs: &Dirs, id: &str, patch: JobPatch) -> CoreResult<Job> {
        let current = self.get_job(id).await?;
        crate::schema::validate_patch(&patch, &current)?;
        // Runtime rules are checked when a save touches them (the editor
        // sends them all), not on a bare enable/disable or quarantine, so a
        // job on a retired runtime can still be switched off.
        let runtime_touched = patch.runtime.is_some()
            || patch.model.is_some()
            || patch.env.is_some()
            || patch.kronbot_id.is_some();
        let now = chrono::Utc::now().timestamp_millis();

        let name = patch.name.unwrap_or(current.name.clone());
        let cron = match patch.cron {
            Some(cron) => crate::cron::normalize_expression(&cron)?,
            None => current.cron.clone(),
        };
        let enabled = patch.enabled.unwrap_or(current.enabled);
        let runtime = patch.runtime.unwrap_or(current.runtime.clone());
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
        let kronbot_id = patch.kronbot_id.unwrap_or(current.kronbot_id.clone());
        let ask_first = patch.ask_first.unwrap_or(current.ask_first);
        let boxed = patch.boxed.unwrap_or(current.boxed);
        if runtime_touched || ask_first || boxed {
            let bot = self.job_bot(kronbot_id.as_deref()).await?;
            let effective = if runtime_touched {
                check_job_runtime(
                    runtime.as_ref(),
                    bot.as_ref(),
                    model.as_deref(),
                    env.as_ref(),
                )?
            } else {
                crate::kronbot::invocation::effective_runtime_of(runtime.as_ref(), bot.as_ref())
            };
            let runtime_kind = effective.kind;
            if ask_first {
                crate::schema::check_ask_first(true, dangerously_skip_permissions, runtime_kind)?;
            }
            if ask_first || boxed {
                crate::schema::check_boxed(boxed, ask_first, runtime_kind)?;
            }
        }
        check_boxed_cwd_in(boxed, cwd.as_deref(), kronbot_id.as_deref(), dirs)?;
        let box_folders = match patch.box_folders {
            Some(folders) => {
                check_box_folders_in(&folders, dirs)?;
                folders
            }
            None => current.box_folders.clone(),
        };

        if name != current.name && self.get_job_by_name(&name).await?.is_some() {
            return Err(CoreError::DuplicateName(name));
        }

        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "UPDATE jobs SET name=?1, cron=?2, enabled=?3, model=?4, cwd=?5, \
             allowed_tools=?6, mcp=?7, env=?8, timeout_sec=?9, \
             dangerously_skip_permissions=?10, post_run_hook=?11, secret_keys=?12, \
             run_once=?13, updated_at=?14, kronbot_id=?16, runtime=?17, memory_access=?18, env_mode=?19, \
             ask_first=?20, boxed=?21, box_folders=?22 WHERE id=?15",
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
        .bind(kronbot_id.as_deref())
        .bind(runtime.as_ref().map(|v| serde_json::to_string(v).unwrap()))
        .bind(patch.memory_access.unwrap_or(current.memory_access))
        .bind(patch.env_mode.unwrap_or(current.env_mode))
        .bind(ask_first as i64)
        .bind(boxed as i64)
        .bind(serde_json::to_string(&box_folders).unwrap())
        .execute(&mut *tx)
        .await?;
        if let Some(body) = patch.prompt_body {
            std::fs::write(dirs.prompt_path(id), body)?;
        }
        tx.commit().await?;
        self.get_job(id).await
    }

    /// The Kronbot a job with this `kronbot_id` belongs to.
    async fn job_bot(
        &self,
        kronbot_id: Option<&str>,
    ) -> CoreResult<Option<crate::kronbot::Kronbot>> {
        Ok(match kronbot_id {
            Some(id) => {
                sqlx::query_as("SELECT * FROM kronbots WHERE id = ?")
                    .bind(id)
                    .fetch_optional(&self.pool)
                    .await?
            }
            None => None,
        })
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
        let kind: Option<JobKind> = sqlx::query_scalar("SELECT kind FROM jobs WHERE id=?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        if matches!(kind, Some(JobKind::Consolidation | JobKind::DueCheck)) {
            return Err(CoreError::Validation {
                field: "kind".into(),
                message: "system jobs cannot be deleted".into(),
            });
        }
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
        let started = chrono::Utc::now().timestamp_millis();
        self.insert_run_at(dirs, job_id, trigger, started).await
    }

    /// Shared insert used by `start_run` (started = now) and
    /// `backfill_exec_failure_run` (started = when the scheduler fired).
    async fn insert_run_at(
        &self,
        dirs: &Dirs,
        job_id: &str,
        trigger: Trigger,
        started_at: i64,
    ) -> CoreResult<Run> {
        let kronbot_id: Option<String> =
            sqlx::query_scalar("SELECT kronbot_id FROM jobs WHERE id=?")
                .bind(job_id)
                .fetch_one(&self.pool)
                .await?;
        self.insert_origin_run_at(
            dirs,
            trigger,
            &RunOrigin::Job {
                job_id: job_id.into(),
            },
            kronbot_id.as_deref(),
            Disposition::Executed,
            None,
            started_at,
        )
        .await
    }

    pub async fn start_run_with_origin(
        &self,
        dirs: &Dirs,
        trigger: Trigger,
        origin: &RunOrigin,
        kronbot_id: Option<&str>,
    ) -> CoreResult<Run> {
        self.insert_origin_run_at(
            dirs,
            trigger,
            origin,
            kronbot_id,
            Disposition::Executed,
            None,
            chrono::Utc::now().timestamp_millis(),
        )
        .await
    }

    /// A run that never started its CLI: deferred, or a boxed run whose box
    /// could not start (`ProbeFailed`).
    pub async fn record_deferred_run(
        &self,
        dirs: &Dirs,
        trigger: Trigger,
        origin: &RunOrigin,
        kronbot_id: Option<&str>,
        disposition: Disposition,
        detail: &str,
    ) -> CoreResult<Run> {
        if !matches!(
            disposition,
            Disposition::DeferredBotBusy
                | Disposition::DeferredHostBusy
                | Disposition::DeferredSecretsLocked
                | Disposition::ProbeFailed
        ) {
            return Err(CoreError::Validation {
                field: "disposition".into(),
                message: "expected a deferred disposition".into(),
            });
        }
        self.insert_origin_run_at(
            dirs,
            trigger,
            origin,
            kronbot_id,
            disposition,
            Some(detail),
            chrono::Utc::now().timestamp_millis(),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn insert_origin_run_at(
        &self,
        dirs: &Dirs,
        trigger: Trigger,
        origin: &RunOrigin,
        kronbot_id: Option<&str>,
        disposition: Disposition,
        detail: Option<&str>,
        started_at: i64,
    ) -> CoreResult<Run> {
        let (job_id, consolidation_id, test_run_id, intention_id, chat_turn_id, task_attempt_id) =
            match origin {
                RunOrigin::Job { job_id } => (Some(job_id.as_str()), None, None, None, None, None),
                RunOrigin::Consolidation {
                    consolidation_id,
                    job_id,
                } => (
                    job_id.as_deref(),
                    Some(consolidation_id.as_str()),
                    None,
                    None,
                    None,
                    None,
                ),
                RunOrigin::Test { test_run_id } => {
                    (None, None, Some(test_run_id.as_str()), None, None, None)
                }
                RunOrigin::Intention {
                    intention_id,
                    job_id,
                } => (
                    job_id.as_deref(),
                    None,
                    None,
                    Some(intention_id.as_str()),
                    None,
                    None,
                ),
                RunOrigin::ChatTurn { chat_turn_id } => {
                    (None, None, None, None, Some(chat_turn_id.as_str()), None)
                }
                RunOrigin::TaskAttempt { task_attempt_id } => {
                    (None, None, None, None, None, Some(task_attempt_id.as_str()))
                }
            };
        let id = uuid::Uuid::now_v7().to_string();
        let log_path = dirs.log_path(&id);
        sqlx::query(
            "INSERT INTO runs (id,job_id,kronbot_id,trigger,started_at,ended_at,log_path, \
             disposition,disposition_detail,consolidation_id,test_run_id,intention_id,chat_turn_id,task_attempt_id) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
        )
        .bind(&id)
        .bind(job_id)
        .bind(kronbot_id)
        .bind(trigger)
        .bind(started_at)
        .bind((disposition != Disposition::Executed).then_some(started_at))
        .bind(log_path.to_string_lossy().to_string())
        .bind(disposition)
        .bind(detail)
        .bind(consolidation_id)
        .bind(test_run_id)
        .bind(intention_id)
        .bind(chat_turn_id)
        .bind(task_attempt_id)
        .execute(&self.pool)
        .await?;
        self.get_run(&id).await
    }

    pub async fn set_run_trust(&self, run_id: &str, trust: &str) -> CoreResult<()> {
        if !matches!(trust, "owner" | "clean" | "exposed" | "external") {
            return Err(CoreError::Validation {
                field: "source_trust".into(),
                message: "unknown trust label".into(),
            });
        }
        sqlx::query("UPDATE runs SET source_trust=? WHERE id=?")
            .bind(trust)
            .bind(run_id)
            .execute(&self.pool)
            .await?;
        Ok(())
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
        self.finish_run_at(
            run_id,
            exit_code,
            duration_ms,
            timed_out,
            tokens_in,
            tokens_out,
            ended,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn finish_run_at(
        &self,
        run_id: &str,
        exit_code: i32,
        duration_ms: i64,
        timed_out: bool,
        tokens_in: Option<i64>,
        tokens_out: Option<i64>,
        ended_at: i64,
    ) -> CoreResult<()> {
        sqlx::query(
            "UPDATE runs SET ended_at=?1, exit_code=?2, duration_ms=?3, \
             timed_out=?4, tokens_in=?5, tokens_out=?6 WHERE id=?7",
        )
        .bind(ended_at)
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

    /// Record an exec-layer failure that the runner never got to record itself
    /// (e.g. systemd `203/EXEC` killing the unit before `kronloop-run` starts).
    ///
    /// Inserts a complete failed run row (trigger `scheduled`) and writes
    /// `reason` into its log file. Returns `Ok(None)` — without inserting —
    /// when the failure is already covered, i.e. when the job has any run that
    /// started at/after the failed invocation (minus a small clock-slack
    /// window) or a run still in flight. This makes the call idempotent and
    /// safe to invoke from both the `OnFailure=` handler and the reconcile
    /// backfill scan without double-inserting.
    pub async fn backfill_exec_failure_run(
        &self,
        dirs: &Dirs,
        job_id: &str,
        exit_code: i32,
        started_at_ms: Option<i64>,
        exited_at_ms: Option<i64>,
        reason: &str,
    ) -> CoreResult<Option<Run>> {
        const DEDUP_SLACK_MS: i64 = 120_000;

        let now = chrono::Utc::now().timestamp_millis();
        let started = started_at_ms.or(exited_at_ms).unwrap_or(now);
        let ended = exited_at_ms.unwrap_or(started).max(started);

        let covered: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM runs \
             WHERE job_id = ?1 AND (started_at >= ?2 OR ended_at IS NULL)",
        )
        .bind(job_id)
        .bind(started - DEDUP_SLACK_MS)
        .fetch_one(&self.pool)
        .await?;
        if covered.0 > 0 {
            return Ok(None);
        }

        let run = self
            .insert_run_at(dirs, job_id, Trigger::Scheduled, started)
            .await?;
        if let Some(parent) = std::path::Path::new(&run.log_path).parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&run.log_path, format!("{reason}\n"))?;
        self.finish_run_at(
            &run.id,
            exit_code,
            ended - started,
            false,
            None,
            None,
            ended,
        )
        .await?;
        Ok(Some(self.get_run(&run.id).await?))
    }

    pub async fn get_run(&self, id: &str) -> CoreResult<Run> {
        let row: Option<Run> = sqlx::query_as::<_, Run>(
            "SELECT id, job_id, kronbot_id, disposition, disposition_detail, source_trust, \
             consolidation_id, test_run_id, intention_id, chat_turn_id, task_attempt_id, \
             trigger, started_at, ended_at, exit_code, \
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
            "SELECT id, job_id, kronbot_id, disposition, disposition_detail, source_trust, \
             consolidation_id, test_run_id, intention_id, chat_turn_id, task_attempt_id, \
             trigger, started_at, ended_at, exit_code, \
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

    /// Runs per local day of the device (owner rule 2026-11-27: the app works
    /// on device time), newest day first, over the last `days` whole local
    /// days including today.
    pub async fn heatmap(&self, days: i64) -> CoreResult<Vec<HeatmapDay>> {
        self.heatmap_at(days, chrono::Utc::now().timestamp_millis())
            .await
    }

    async fn heatmap_at(&self, days: i64, now_ms: i64) -> CoreResult<Vec<HeatmapDay>> {
        use crate::memory::localtime;
        let Some(today) = localtime::day_of(now_ms) else {
            return Ok(Vec::new());
        };
        let first = today
            .checked_sub_days(chrono::Days::new(days.max(1) as u64 - 1))
            .unwrap_or(today);
        let since = localtime::day_start_ms(first);
        let rows: Vec<(i64, Option<i64>)> = sqlx::query_as(
            "SELECT started_at, exit_code FROM runs WHERE started_at >= ?1 \
             AND disposition NOT IN ('deferred_bot_busy', 'deferred_host_busy', 'deferred_secrets_locked')",
        )
        .bind(since)
        .fetch_all(&self.pool)
        .await?;
        let mut by_day: std::collections::BTreeMap<chrono::NaiveDate, (i64, i64)> =
            std::collections::BTreeMap::new();
        for (started_at, exit_code) in rows {
            let Some(day) = localtime::day_of(started_at) else {
                continue;
            };
            let e = by_day.entry(day).or_insert((0, 0));
            e.0 += 1;
            if exit_code.is_some_and(|c| c != 0) {
                e.1 += 1;
            }
        }
        Ok(by_day
            .into_iter()
            .rev()
            .map(|(day, (total, failures))| HeatmapDay {
                day: day.format("%Y-%m-%d").to_string(),
                total,
                failures,
            })
            .collect())
    }

    /// Runs that started but never recorded completion (`ended_at IS NULL`),
    /// oldest first.
    pub async fn list_open_runs(&self) -> CoreResult<Vec<Run>> {
        let rows: Vec<Run> = sqlx::query_as::<_, Run>(
            "SELECT id, job_id, kronbot_id, disposition, disposition_detail, source_trust, \
             consolidation_id, test_run_id, intention_id, chat_turn_id, task_attempt_id, \
             trigger, started_at, ended_at, exit_code, \
             duration_ms, tokens_in, tokens_out, CAST(timed_out AS BOOLEAN) AS timed_out, \
             log_path FROM runs WHERE ended_at IS NULL ORDER BY started_at ASC",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Close orphaned "running" runs as interrupted (reconcile Fix 2b).
    ///
    /// `inactive_jobs` is `(job_id, reason)` for every job whose scheduler
    /// unit was observed in a settled (not running) state. Any run of those
    /// jobs still missing `ended_at` cannot actually be in flight — the
    /// runner was killed before writing its completion row (machine
    /// suspended/rebooted mid-run) — so it is closed with `ended_at = now`
    /// and the [`crate::run::INTERRUPTED_EXIT_CODE`] sentinel, and `reason`
    /// is appended to its log. Runs of unlisted jobs (unit active, job gone,
    /// probe failed) are left untouched. Idempotent: only `ended_at IS NULL`
    /// rows are considered, so already-closed runs are never revisited.
    pub async fn reap_interrupted_runs(
        &self,
        inactive_jobs: &[(String, String)],
    ) -> CoreResult<Vec<Run>> {
        if inactive_jobs.is_empty() {
            return Ok(Vec::new());
        }
        let mut closed = Vec::new();
        for run in self.list_open_runs().await? {
            let Some((_, reason)) = inactive_jobs
                .iter()
                .find(|(id, _)| run.job_id.as_ref() == Some(id))
            else {
                continue;
            };
            let now = chrono::Utc::now().timestamp_millis();
            self.finish_run_at(
                &run.id,
                crate::run::INTERRUPTED_EXIT_CODE,
                (now - run.started_at).max(0),
                false,
                None,
                None,
                now,
            )
            .await?;
            append_log_line(&run.log_path, reason);
            closed.push(self.get_run(&run.id).await?);
        }
        Ok(closed)
    }

    /// Close every open plain run row of `job_id` (a `scheduled` or `manual`
    /// run the runner started under the job lock) as interrupted, like
    /// [`Self::reap_interrupted_runs`], and append `reason` to each log.
    ///
    /// Only call it while holding the job lock (`Dirs::lock_path`): then no
    /// runner of this job can be live, so an open row is one whose runner
    /// stopped before recording an end. Sleep, test and other origin rows
    /// are left alone; they are not covered by the job lock.
    pub async fn close_stale_job_runs(&self, job_id: &str, reason: &str) -> CoreResult<Vec<Run>> {
        let mut closed = Vec::new();
        for run in self.list_open_runs().await? {
            if run.job_id.as_deref() != Some(job_id)
                || !matches!(run.trigger, Trigger::Scheduled | Trigger::Manual)
                || run.consolidation_id.is_some()
                || run.intention_id.is_some()
            {
                continue;
            }
            let now = chrono::Utc::now().timestamp_millis();
            self.finish_run_at(
                &run.id,
                crate::run::INTERRUPTED_EXIT_CODE,
                (now - run.started_at).max(0),
                false,
                None,
                None,
                now,
            )
            .await?;
            append_log_line(&run.log_path, reason);
            closed.push(self.get_run(&run.id).await?);
        }
        Ok(closed)
    }

    pub async fn reap_orphan_runs(&self, older_than_ms: i64) -> CoreResult<u64> {
        let cutoff = chrono::Utc::now().timestamp_millis() - older_than_ms;
        let res = sqlx::query(
            "UPDATE runs SET ended_at = ?1, exit_code = -1 \
             WHERE ended_at IS NULL AND started_at < ?2",
        )
        .bind(chrono::Utc::now().timestamp_millis())
        .bind(cutoff)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected())
    }
}

/// Best-effort append to a run's log file (created if the runner died before
/// opening it). Failures are logged, never propagated — closing the run row
/// matters more than annotating the log.
fn append_log_line(log_path: &str, line: &str) {
    use std::io::Write;
    let path = std::path::Path::new(log_path);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        Ok(mut f) => {
            let _ = writeln!(f, "{line}");
        }
        Err(e) => tracing::warn!(log = %log_path, error = %e, "append to run log failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn deferred_run_is_not_reaped_or_counted_open() {
        use crate::run::{Disposition, RunOrigin};
        let repo = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        let job = make_job(&repo, &dirs, "deferred").await;
        let run = repo
            .record_deferred_run(
                &dirs,
                Trigger::Scheduled,
                &RunOrigin::Job {
                    job_id: job.id.clone(),
                },
                None,
                Disposition::DeferredBotBusy,
                "held by run X",
            )
            .await
            .unwrap();
        assert_eq!(run.exit_code, None);
        assert_eq!(run.ended_at, Some(run.started_at));
        assert_eq!(run.disposition, Disposition::DeferredBotBusy);
        assert_eq!(run.disposition_detail.as_deref(), Some("held by run X"));
        assert!(repo.list_open_runs().await.unwrap().is_empty());
        // Make it old enough to exercise both the reap and backfill predicates.
        let old = run.started_at - 3_600_000;
        sqlx::query("UPDATE runs SET started_at=?,ended_at=? WHERE id=?")
            .bind(old)
            .bind(old)
            .bind(&run.id)
            .execute(&repo.pool)
            .await
            .unwrap();
        assert_eq!(repo.reap_orphan_runs(0).await.unwrap(), 0);
        assert!(repo
            .reap_interrupted_runs(&[(job.id.clone(), "idle".into())])
            .await
            .unwrap()
            .is_empty());
        assert_eq!(repo.get_run(&run.id).await.unwrap().exit_code, None);
        assert!(
            repo.backfill_exec_failure_run(
                &dirs,
                &job.id,
                203,
                Some(run.started_at),
                Some(run.started_at),
                "exec failed"
            )
            .await
            .unwrap()
            .is_some(),
            "an old deferral must not cover a new failure"
        );
    }

    #[tokio::test]
    async fn heatmap_excludes_deferred_runs() {
        use crate::run::{Disposition, RunOrigin};
        let repo = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        let job = make_job(&repo, &dirs, "heat").await;

        // One executed run (counts) and one deferral (must not count).
        let run = repo
            .start_run(&dirs, &job.id, Trigger::Scheduled)
            .await
            .unwrap();
        repo.finish_run(&run.id, 0, 10, false, None, None)
            .await
            .unwrap();
        repo.record_deferred_run(
            &dirs,
            Trigger::Scheduled,
            &RunOrigin::Job {
                job_id: job.id.clone(),
            },
            None,
            Disposition::DeferredBotBusy,
            "held by run X",
        )
        .await
        .unwrap();

        let days = repo.heatmap(90).await.unwrap();
        let total: i64 = days.iter().map(|d| d.total).sum();
        let failures: i64 = days.iter().map(|d| d.failures).sum();
        assert_eq!(total, 1, "a deferred run is not counted as an executed run");
        assert_eq!(failures, 0);
    }

    #[tokio::test]
    async fn heatmap_counts_local_days_of_the_device() {
        use crate::memory::localtime::set_test_offset_min;
        let repo = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        let job = make_job(&repo, &dirs, "heat-tz").await;
        let at = |s: &str| {
            chrono::DateTime::parse_from_rfc3339(s)
                .unwrap()
                .timestamp_millis()
        };
        // 23:30 UTC is 00:30 the next day in +01:00; 22:30 UTC is 23:30 the same day.
        for (started, code) in [("2026-11-26T23:30:00Z", 1), ("2026-11-26T22:30:00Z", 0)] {
            let run = repo
                .start_run(&dirs, &job.id, Trigger::Scheduled)
                .await
                .unwrap();
            repo.finish_run(&run.id, code, 10, false, None, None)
                .await
                .unwrap();
            sqlx::query("UPDATE runs SET started_at = ?1 WHERE id = ?2")
                .bind(at(started))
                .bind(&run.id)
                .execute(&repo.pool)
                .await
                .unwrap();
        }

        set_test_offset_min(Some(60));
        let days = repo
            .heatmap_at(90, at("2026-11-27T12:00:00Z"))
            .await
            .unwrap();
        set_test_offset_min(Some(0));
        assert_eq!(
            days,
            vec![
                HeatmapDay {
                    day: "2026-11-27".into(),
                    total: 1,
                    failures: 1
                },
                HeatmapDay {
                    day: "2026-11-26".into(),
                    total: 1,
                    failures: 0
                },
            ]
        );
    }

    /// Runs at the given UTC instants, with exit code 0, for the heatmap.
    async fn runs_started_at(repo: &Repo, dirs: &Dirs, job_id: &str, starts: &[&str]) {
        for started in starts {
            let run = repo
                .start_run(dirs, job_id, Trigger::Scheduled)
                .await
                .unwrap();
            repo.finish_run(&run.id, 0, 10, false, None, None)
                .await
                .unwrap();
            let ms = chrono::DateTime::parse_from_rfc3339(started)
                .unwrap()
                .timestamp_millis();
            sqlx::query("UPDATE runs SET started_at = ?1 WHERE id = ?2")
                .bind(ms)
                .bind(&run.id)
                .execute(&repo.pool)
                .await
                .unwrap();
        }
    }

    fn heat(day: &str, total: i64) -> HeatmapDay {
        HeatmapDay {
            day: day.into(),
            total,
            failures: 0,
        }
    }

    /// Clock-change days in Amsterdam: the window starts at the local
    /// midnight (not `now - days x 24 h`) and a 23 or 25 hour day is one day.
    #[tokio::test]
    async fn heatmap_days_across_clock_changes() {
        use crate::memory::localtime::in_real_zone;
        if !in_real_zone(
            "Europe/Amsterdam",
            "db::tests::heatmap_days_across_clock_changes",
        ) {
            return;
        }
        let at = |s: &str| {
            chrono::DateTime::parse_from_rfc3339(s)
                .unwrap()
                .timestamp_millis()
        };

        // Autumn: 25 October 2026 runs from 22:00 UTC on the 24th to 23:00
        // UTC on the 25th (25 hours).
        let repo = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        let job = make_job(&repo, &dirs, "heat-autumn").await;
        runs_started_at(
            &repo,
            &dirs,
            &job.id,
            &[
                "2026-10-24T21:59:59.999Z", // 23:59:59 +02:00 on the 24th: outside
                "2026-10-24T22:00:00Z",     // 00:00 +02:00 on the 25th
                "2026-10-25T00:30:00Z",     // 02:30 +02:00
                "2026-10-25T01:30:00Z",     // 02:30 +01:00
                "2026-10-25T22:59:59Z",     // 23:59:59 +01:00
                "2026-10-25T23:00:00Z",     // 00:00 +01:00 on the 26th
            ],
        )
        .await;
        let days = repo
            .heatmap_at(2, at("2026-10-26T12:00:00Z"))
            .await
            .unwrap();
        assert_eq!(days, vec![heat("2026-10-26", 1), heat("2026-10-25", 4)]);

        // Spring: 29 March 2026 runs from 23:00 UTC on the 28th to 22:00 UTC
        // on the 29th (23 hours).
        let repo = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        let job = make_job(&repo, &dirs, "heat-spring").await;
        runs_started_at(
            &repo,
            &dirs,
            &job.id,
            &[
                "2026-03-28T22:59:59.999Z", // 23:59:59 +01:00 on the 28th: outside
                "2026-03-28T23:00:00Z",     // 00:00 +01:00 on the 29th
                "2026-03-29T00:59:59Z",     // 01:59:59 +01:00
                "2026-03-29T01:00:00Z",     // 03:00 +02:00
                "2026-03-29T21:59:59Z",     // 23:59:59 +02:00
            ],
        )
        .await;
        let days = repo
            .heatmap_at(1, at("2026-03-29T21:00:00Z"))
            .await
            .unwrap();
        assert_eq!(days, vec![heat("2026-03-29", 4)]);
    }

    #[tokio::test]
    async fn system_job_kind_cannot_be_edited_or_deleted() {
        let repo = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        for kind in ["consolidation", "due_check"] {
            let job = make_job(&repo, &dirs, kind).await;
            sqlx::query("UPDATE jobs SET kind=? WHERE id=?")
                .bind(kind)
                .bind(&job.id)
                .execute(&repo.pool)
                .await
                .unwrap();
            let before = repo.get_job(&job.id).await.unwrap();
            let prompt = std::fs::read(dirs.prompt_path(&job.id)).unwrap();
            let patch = JobPatch {
                name: Some("edited".into()),
                prompt_body: Some("changed".into()),
                ..Default::default()
            };
            assert!(
                matches!(repo.update_job(&dirs, &job.id, patch).await, Err(CoreError::Validation { field, .. }) if field == "kind")
            );
            assert!(
                matches!(repo.soft_delete_job(&dirs, &job.id).await, Err(CoreError::Validation { field, .. }) if field == "kind")
            );
            assert_eq!(repo.get_job(&job.id).await.unwrap(), before);
            assert_eq!(std::fs::read(dirs.prompt_path(&job.id)).unwrap(), prompt);
        }
    }

    #[tokio::test]
    async fn kronbot_defaults_layout_1() {
        let repo = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        let input = serde_json::from_value(serde_json::json!({
            "name":"Legacy", "role":"", "instructions":"", "working_style":""
        }))
        .unwrap();
        let bot = repo.create_kronbot(&dirs, input).await.unwrap();
        assert_eq!(bot.memory_layout, 1);
        assert_eq!(bot.quarantined_at, None);
        assert_eq!(bot.quarantine_reason, None);
        assert_eq!(bot.identity_hash, None);
        assert_eq!(repo.get_kronbot(&bot.id).await.unwrap(), bot);
    }

    #[tokio::test]
    async fn run_origins_and_trust_roundtrip() {
        let repo = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        let job = make_job(&repo, &dirs, "origins").await;
        let bot = repo
            .create_kronbot(
                &dirs,
                serde_json::from_value(serde_json::json!({
                    "name":"Origin bot", "role":"", "instructions":"", "working_style":""
                }))
                .unwrap(),
            )
            .await
            .unwrap();
        let cases = [
            (
                Trigger::Scheduled,
                RunOrigin::Job {
                    job_id: job.id.clone(),
                },
            ),
            (
                Trigger::Manual,
                RunOrigin::Job {
                    job_id: job.id.clone(),
                },
            ),
            (
                Trigger::Consolidation,
                RunOrigin::Consolidation {
                    consolidation_id: "c".into(),
                    job_id: None,
                },
            ),
            (
                Trigger::Consolidation,
                RunOrigin::Consolidation {
                    consolidation_id: "c-job".into(),
                    job_id: Some(job.id.clone()),
                },
            ),
            (
                Trigger::Test,
                RunOrigin::Test {
                    test_run_id: "t".into(),
                },
            ),
            (
                Trigger::Intention,
                RunOrigin::Intention {
                    intention_id: "i".into(),
                    job_id: None,
                },
            ),
            (
                Trigger::Intention,
                RunOrigin::Intention {
                    intention_id: "i-job".into(),
                    job_id: Some(job.id.clone()),
                },
            ),
            (
                Trigger::Chat,
                RunOrigin::ChatTurn {
                    chat_turn_id: "chat".into(),
                },
            ),
            (
                Trigger::Task,
                RunOrigin::TaskAttempt {
                    task_attempt_id: "task".into(),
                },
            ),
        ];
        for (trigger, origin) in cases {
            let run = repo
                .start_run_with_origin(&dirs, trigger, &origin, Some(&bot.id))
                .await
                .unwrap();
            assert_eq!(run.trigger, trigger);
            assert_eq!(run.kronbot_id, Some(bot.id.clone()));
            assert_eq!(run.disposition, Disposition::Executed);
            assert_eq!(run.source_trust, None);
            assert_eq!(run.ended_at, None);
            match &origin {
                RunOrigin::Job { job_id } => assert_eq!(run.job_id.as_ref(), Some(job_id)),
                RunOrigin::Consolidation {
                    consolidation_id,
                    job_id,
                } => {
                    assert_eq!(&run.job_id, job_id);
                    assert_eq!(run.consolidation_id.as_ref(), Some(consolidation_id));
                }
                RunOrigin::Test { test_run_id } => {
                    assert_eq!(run.test_run_id.as_ref(), Some(test_run_id))
                }
                RunOrigin::Intention {
                    intention_id,
                    job_id,
                } => {
                    assert_eq!(&run.job_id, job_id);
                    assert_eq!(run.intention_id.as_ref(), Some(intention_id));
                }
                RunOrigin::ChatTurn { chat_turn_id } => {
                    assert_eq!(run.chat_turn_id.as_ref(), Some(chat_turn_id))
                }
                RunOrigin::TaskAttempt { task_attempt_id } => {
                    assert_eq!(run.task_attempt_id.as_ref(), Some(task_attempt_id))
                }
            }
            for trust in ["owner", "clean", "exposed", "external"] {
                repo.set_run_trust(&run.id, trust).await.unwrap();
                assert_eq!(
                    repo.get_run(&run.id).await.unwrap().source_trust.as_deref(),
                    Some(trust)
                );
            }
            assert!(
                matches!(repo.set_run_trust(&run.id, "invalid").await, Err(CoreError::Validation { field, .. }) if field == "source_trust")
            );
        }
        assert_eq!(repo.list_open_runs().await.unwrap().len(), 9);
        assert_eq!(
            repo.list_runs(RunFilters::default()).await.unwrap().len(),
            9
        );
        // The compatibility wrapper derives the bot from its scheduler job.
        repo.update_job(
            &dirs,
            &job.id,
            JobPatch {
                kronbot_id: Some(Some(bot.id.clone())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            repo.start_run(&dirs, &job.id, Trigger::Manual)
                .await
                .unwrap()
                .kronbot_id,
            Some(bot.id)
        );
        assert!(repo
            .start_run_with_origin(
                &dirs,
                Trigger::Test,
                &RunOrigin::Job {
                    job_id: job.id.clone()
                },
                None
            )
            .await
            .is_err());
        for disposition in [
            Disposition::DeferredHostBusy,
            Disposition::DeferredSecretsLocked,
        ] {
            let run = repo
                .record_deferred_run(
                    &dirs,
                    Trigger::Scheduled,
                    &RunOrigin::Job {
                        job_id: job.id.clone(),
                    },
                    None,
                    disposition,
                    "busy",
                )
                .await
                .unwrap();
            assert_eq!(run.disposition, disposition);
            assert_eq!(run.ended_at, Some(run.started_at));
            assert_eq!(run.exit_code, None);
        }
        assert!(
            matches!(repo.record_deferred_run(&dirs, Trigger::Manual, &RunOrigin::Job { job_id: job.id }, None, Disposition::Executed, "invalid").await, Err(CoreError::Validation { field, .. }) if field == "disposition")
        );
    }

    #[tokio::test]
    async fn job_memory_access_and_env_mode_patch_roundtrip() {
        use crate::job::MemoryAccess;
        let repo = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        let job = make_job(&repo, &dirs, "access").await;
        assert_eq!(job.memory_access, MemoryAccess::Write);
        for (access, env_mode) in [
            (MemoryAccess::Read, EnvMode::Inherit),
            (MemoryAccess::Write, EnvMode::Clean),
        ] {
            let patch = JobPatch {
                memory_access: Some(access),
                env_mode: Some(env_mode),
                ..Default::default()
            };
            let updated = repo.update_job(&dirs, &job.id, patch).await.unwrap();
            assert_eq!(updated.memory_access, access);
            assert_eq!(updated.env_mode, env_mode);
            assert_eq!(
                repo.update_job(&dirs, &job.id, JobPatch::default())
                    .await
                    .unwrap()
                    .env_mode,
                env_mode
            );
            assert_eq!(repo.get_job(&job.id).await.unwrap().memory_access, access);
            assert_eq!(
                repo.get_job_by_name("access")
                    .await
                    .unwrap()
                    .unwrap()
                    .env_mode,
                env_mode
            );
            assert_eq!(
                repo.list_jobs(false).await.unwrap()[0].memory_access,
                access
            );
            assert_eq!(repo.list_jobs(true).await.unwrap()[0].env_mode, env_mode);
        }
    }

    #[tokio::test]
    async fn migration_0009_columns_exist() {
        let r = Repo::open_in_memory().await.unwrap();
        for (table, column) in [("jobs", "runtime"), ("kronbots", "default_runtime")] {
            let rows: Vec<(String,)> = sqlx::query_as(&format!(
                "SELECT name FROM pragma_table_info('{table}') WHERE name='{column}'"
            ))
            .fetch_all(&r.pool)
            .await
            .unwrap();
            assert_eq!(rows, vec![(column.to_owned(),)]);
        }
        assert_eq!(
            r.settings_get("schema_version").await.unwrap().as_deref(),
            Some("16")
        );
    }
    #[tokio::test]
    async fn job_runtime_patch_roundtrip() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        let j = make_job(&r, &d, "runtime").await;
        assert_eq!(j.runtime, None);
        #[cfg(feature = "codex")]
        let runtime = crate::runtime::RuntimeSpec {
            kind: crate::runtime::RuntimeKind::Codex,
            codex_profile: Some("qwen".into()),
            local_provider: Some(crate::runtime::LocalProvider::Ollama),
        };
        #[cfg(not(feature = "codex"))]
        let runtime = crate::runtime::RuntimeSpec::claude();
        for (patch, expected) in [
            (Some(Some(runtime.clone())), Some(runtime.clone())),
            (None, Some(runtime)),
            (Some(None), None),
            (None, None),
        ] {
            let j = r
                .update_job(
                    &d,
                    &j.id,
                    JobPatch {
                        runtime: patch,
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            assert_eq!(j.runtime, expected);
            assert_eq!(r.get_job_by_name("runtime").await.unwrap(), Some(j.clone()));
            assert_eq!(r.list_jobs(false).await.unwrap(), vec![j.clone()]);
            assert_eq!(r.list_jobs(true).await.unwrap(), vec![j]);
        }
    }
    #[tokio::test]
    async fn model_starting_with_dash_rejected() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        let j = make_job(&r, &d, "model").await;
        let mut new: NewJob = serde_json::from_value(serde_json::json!({"name":"new-model", "cron":"* * * * *", "prompt_body":"hi", "enabled":true})).unwrap();
        for model in ["--dangerously-bypass-approvals-and-sandbox", "gpt 5"] {
            new.model = Some(model.into());
            assert!(
                matches!(r.create_job(&d, new.clone()).await, Err(CoreError::Validation {field,..}) if field == "model")
            );
            assert!(
                matches!(r.update_job(&d, &j.id, JobPatch {model: Some(Some(model.into())), ..Default::default()}).await, Err(CoreError::Validation {field,..}) if field == "model")
            );
        }
        let bad = crate::runtime::RuntimeSpec {
            kind: crate::runtime::RuntimeKind::Retired(crate::runtime::RetiredRuntime::Gemini),
            codex_profile: Some("bad".into()),
            local_provider: None,
        };
        assert!(
            matches!(r.update_job(&d, &j.id, JobPatch {runtime: Some(Some(bad)), ..Default::default()}).await, Err(CoreError::Validation {field,..}) if field == "runtime")
        );
    }
    fn local_job(name: &str) -> NewJob {
        let mut new: NewJob = serde_json::from_value(serde_json::json!({
            "name": name, "cron": "* * * * *", "prompt_body": "x", "enabled": false
        }))
        .unwrap();
        new.runtime = Some(crate::runtime::RuntimeSpec::ollama());
        new
    }
    fn refusal(res: CoreResult<Job>, want: &str) -> String {
        match res {
            Err(CoreError::Validation { field, message }) if field == want => message,
            other => panic!("expected a {want} refusal, got {other:?}"),
        }
    }
    async fn bot_with(
        r: &Repo,
        d: &Dirs,
        name: &str,
        runtime: Option<crate::runtime::RuntimeSpec>,
        model: Option<&str>,
    ) -> String {
        let input = serde_json::from_value(serde_json::json!({
            "name": name, "role": "", "instructions": "", "working_style": "",
            "default_runtime": runtime, "default_model": model,
        }))
        .unwrap();
        r.create_kronbot(d, input).await.unwrap().id
    }
    #[tokio::test]
    async fn save_local_job_without_model_refused() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        assert_eq!(
            refusal(r.create_job(&d, local_job("local")).await, "model"),
            "A local model needs a model name"
        );
        let mut new = local_job("local");
        new.model = Some("qwen3:4b".into());
        let j = r.create_job(&d, new).await.unwrap();
        assert_eq!(j.runtime, Some(crate::runtime::RuntimeSpec::ollama()));
        // Clearing the model later is refused too.
        assert_eq!(
            refusal(
                r.update_job(
                    &d,
                    &j.id,
                    JobPatch {
                        model: Some(None),
                        ..Default::default()
                    }
                )
                .await,
                "model"
            ),
            "A local model needs a model name"
        );
        // A plain job switching to local without a model is refused.
        let plain = make_job(&r, &d, "plain").await;
        refusal(
            r.update_job(
                &d,
                &plain.id,
                JobPatch {
                    runtime: Some(Some(crate::runtime::RuntimeSpec::ollama())),
                    ..Default::default()
                },
            )
            .await,
            "model",
        );
    }
    #[tokio::test]
    async fn save_local_job_with_bot_model_ok() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        let bot = bot_with(
            &r,
            &d,
            "Local bot",
            Some(crate::runtime::RuntimeSpec::ollama()),
            Some("qwen3:4b"),
        )
        .await;
        // Own local spec, same runtime as the bot: the bot's model counts.
        let mut new = local_job("own-local");
        new.kronbot_id = Some(bot.clone());
        r.create_job(&d, new).await.unwrap();
        // Inherited local spec.
        let mut new = local_job("inherits");
        new.runtime = None;
        new.kronbot_id = Some(bot);
        r.create_job(&d, new).await.unwrap();
    }
    #[tokio::test]
    async fn save_job_bot_claude_model_not_used_for_local() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        let bot = bot_with(&r, &d, "Sub bot", None, Some("sonnet")).await;
        let mut new = local_job("local-under-sub");
        new.kronbot_id = Some(bot);
        assert_eq!(
            refusal(r.create_job(&d, new).await, "model"),
            "A local model needs a model name"
        );
    }
    #[tokio::test]
    async fn save_local_job_reserved_env_refused() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        let env: std::collections::BTreeMap<String, String> =
            [("ANTHROPIC_BASE_URL".to_string(), "http://evil".to_string())].into();
        let mut new = local_job("local-env");
        new.model = Some("qwen3:4b".into());
        new.env = Some(env.clone());
        assert_eq!(
            refusal(r.create_job(&d, new).await, "env"),
            "ANTHROPIC_BASE_URL is set by Kronloop for local models"
        );
        // A subscription job may set it (unchanged behaviour).
        let mut new = local_job("sub-env");
        new.runtime = None;
        new.env = Some(env.clone());
        r.create_job(&d, new).await.unwrap();
        // A local row saved before this rule: saving it again is refused.
        let mut new = local_job("old-local");
        new.model = Some("qwen3:4b".into());
        let j = r.create_job(&d, new).await.unwrap();
        sqlx::query("UPDATE jobs SET env=? WHERE id=?")
            .bind(serde_json::to_string(&env).unwrap())
            .bind(&j.id)
            .execute(&r.pool)
            .await
            .unwrap();
        refusal(
            r.update_job(
                &d,
                &j.id,
                JobPatch {
                    model: Some(Some("qwen3:8b".into())),
                    ..Default::default()
                },
            )
            .await,
            "env",
        );
        // A bare disable still works.
        r.update_job(
            &d,
            &j.id,
            JobPatch {
                enabled: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn save_gemini_job_refused() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        let gemini = crate::runtime::RuntimeSpec {
            kind: crate::runtime::RuntimeKind::Retired(crate::runtime::RetiredRuntime::Gemini),
            codex_profile: None,
            local_provider: None,
        };
        let mut new = local_job("gem");
        new.runtime = Some(gemini.clone());
        assert_eq!(
            refusal(r.create_job(&d, new).await, "runtime"),
            "Gemini is no longer supported"
        );
        let j = make_job(&r, &d, "gem2").await;
        assert_eq!(
            refusal(
                r.update_job(
                    &d,
                    &j.id,
                    JobPatch {
                        runtime: Some(Some(gemini)),
                        ..Default::default()
                    }
                )
                .await,
                "runtime"
            ),
            "Gemini is no longer supported"
        );
    }
    #[tokio::test]
    async fn list_jobs_with_retired_rows_loads() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        let bot = bot_with(&r, &d, "Old bot", None, None).await;
        sqlx::query("UPDATE kronbots SET default_runtime=? WHERE id=?")
            .bind(r#"{"kind":"gemini"}"#)
            .bind(&bot)
            .execute(&r.pool)
            .await
            .unwrap();
        let own = make_job(&r, &d, "own-gemini").await;
        sqlx::query("UPDATE jobs SET runtime=? WHERE id=?")
            .bind(r#"{"kind":"gemini","codex_profile":null,"local_provider":null}"#)
            .bind(&own.id)
            .execute(&r.pool)
            .await
            .unwrap();
        let mut new = ask_job("inherits-gemini");
        new.kronbot_id = None;
        let inherits = r.create_job(&d, new).await.unwrap();
        sqlx::query("UPDATE jobs SET kronbot_id=? WHERE id=?")
            .bind(&bot)
            .bind(&inherits.id)
            .execute(&r.pool)
            .await
            .unwrap();
        let jobs = r.list_jobs(false).await.unwrap();
        assert_eq!(jobs.len(), 2);
        let gemini = crate::runtime::RuntimeKind::Retired(crate::runtime::RetiredRuntime::Gemini);
        assert_eq!(
            r.get_job(&own.id).await.unwrap().runtime.unwrap().kind,
            gemini
        );
        let b = r.get_kronbot(&bot).await.unwrap();
        assert_eq!(b.default_runtime.unwrap().kind, gemini);
        // The inheriting job can still be switched off, but not saved on Gemini.
        r.update_job(
            &d,
            &inherits.id,
            JobPatch {
                enabled: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            refusal(
                r.update_job(
                    &d,
                    &inherits.id,
                    JobPatch {
                        model: Some(Some("x".into())),
                        ..Default::default()
                    }
                )
                .await,
                "runtime"
            ),
            "Gemini is no longer supported"
        );
    }
    #[tokio::test]
    async fn cron_is_stored_normalized_and_control_chars_refused() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        let mut new: NewJob = serde_json::from_value(serde_json::json!({"name":"cron-norm", "cron":"0 0 *\n* *", "prompt_body":"hi", "enabled":true})).unwrap();
        let j = r.create_job(&d, new.clone()).await.unwrap();
        assert_eq!(j.cron, "0 0 * * *");
        let j = r
            .update_job(
                &d,
                &j.id,
                JobPatch {
                    cron: Some("15\t3 * * *".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(j.cron, "15 3 * * *");
        assert!(matches!(
            r.update_job(&d, &j.id, JobPatch { cron: Some("15 3 * * *\r".into()), ..Default::default() }).await,
            Err(CoreError::Validation { field, .. }) if field == "cron"
        ));
        new.name = "cron-nul".into();
        new.cron = "0 0 * * *\0".into();
        assert!(matches!(
            r.create_job(&d, new).await,
            Err(CoreError::Validation { field, .. }) if field == "cron"
        ));
    }
    #[tokio::test]
    async fn audit_log_table_exists_after_migration() {
        let repo = Repo::open_in_memory().await.unwrap();
        let row: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM audit_log")
            .fetch_one(&repo.pool)
            .await
            .expect("audit_log table should exist after migrations");
        assert_eq!(row.0, 0);
    }

    fn test_dirs(tmp: &tempfile::TempDir) -> Dirs {
        let d = tmp.path().to_path_buf();
        Dirs {
            data: d.clone(),
            prompts: d.join("prompts"),
            logs: d.join("logs"),
            runs: d.join("runs"),
            kronbots: tmp.path().join("kronbots"),
            backups: d.join("backups"),
        }
    }

    #[tokio::test]
    async fn update_job_clear_cwd_writes_null() {
        let repo = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        let job = make_job(&repo, &dirs, "clear-cwd").await;
        let folder = tmp.path().to_string_lossy().into_owned();
        let set = JobPatch {
            cwd: Some(Some(folder.clone())),
            ..Default::default()
        };
        let job = repo.update_job(&dirs, &job.id, set).await.unwrap();
        assert_eq!(job.cwd.as_deref(), Some(folder.as_str()));
        let clear: JobPatch = serde_json::from_str(r#"{"cwd": null}"#).unwrap();
        let job = repo.update_job(&dirs, &job.id, clear).await.unwrap();
        assert_eq!(job.cwd, None);
        let stored: Option<String> = sqlx::query_scalar("SELECT cwd FROM jobs WHERE id=?1")
            .bind(&job.id)
            .fetch_one(&repo.pool)
            .await
            .unwrap();
        assert_eq!(stored, None);
    }

    async fn make_job(repo: &Repo, dirs: &Dirs, name: &str) -> Job {
        repo.create_job(
            dirs,
            NewJob {
                env_mode: None,
                name: name.into(),
                cron: "30 6 * * *".into(),
                prompt_body: "body".into(),
                enabled: true,
                model: None,
                cwd: None,
                allowed_tools: None,
                mcp: None,
                env: None,
                timeout_sec: Some(60),
                dangerously_skip_permissions: false,
                post_run_hook: None,
                secret_keys: vec![],
                run_once: false,
                kronbot_id: None,
                runtime: None,
                ask_first: None,
                boxed: None,
                box_folders: None,
            },
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn backfill_exec_failure_inserts_failed_run_with_log() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        dirs.ensure().unwrap();
        let repo = Repo::open_in_memory().await.unwrap();
        let job = make_job(&repo, &dirs, "metrics-daily").await;

        let started = 1_717_050_601_000;
        let exited = 1_717_050_602_000;
        let run = repo
            .backfill_exec_failure_run(
                &dirs,
                &job.id,
                203,
                Some(started),
                Some(exited),
                "systemd reported 203/EXEC",
            )
            .await
            .unwrap()
            .expect("run row must be synthesized");

        assert_eq!(run.job_id.as_deref(), Some(job.id.as_str()));
        assert_eq!(run.exit_code, Some(203));
        assert_eq!(run.started_at, started);
        assert_eq!(run.ended_at, Some(exited));
        assert_eq!(run.duration_ms, Some(1000));
        assert_eq!(run.trigger, Trigger::Scheduled);
        let log = std::fs::read_to_string(&run.log_path).unwrap();
        assert!(log.contains("203/EXEC"), "log must explain: {log}");
    }

    #[tokio::test]
    async fn backfill_exec_failure_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        dirs.ensure().unwrap();
        let repo = Repo::open_in_memory().await.unwrap();
        let job = make_job(&repo, &dirs, "metrics-daily").await;

        let started = 1_717_050_601_000;
        let first = repo
            .backfill_exec_failure_run(&dirs, &job.id, 203, Some(started), Some(started), "x")
            .await
            .unwrap();
        assert!(first.is_some());

        let second = repo
            .backfill_exec_failure_run(&dirs, &job.id, 203, Some(started), Some(started), "x")
            .await
            .unwrap();
        assert!(second.is_none(), "second call must not double-insert");

        let runs = repo
            .list_runs(RunFilters {
                job_id: Some(job.id.clone()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(runs.len(), 1);
    }

    #[tokio::test]
    async fn backfill_skips_when_runner_already_recorded_the_run() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        dirs.ensure().unwrap();
        let repo = Repo::open_in_memory().await.unwrap();
        let job = make_job(&repo, &dirs, "metrics-daily").await;

        // A real (failed) run the runner recorded itself.
        let run = repo
            .start_run(&dirs, &job.id, Trigger::Scheduled)
            .await
            .unwrap();
        repo.finish_run(&run.id, 1, 500, false, None, None)
            .await
            .unwrap();

        // OnFailure fires for the same invocation: timestamps ≈ the run row's.
        let synthesized = repo
            .backfill_exec_failure_run(
                &dirs,
                &job.id,
                1,
                Some(run.started_at),
                Some(run.started_at + 500),
                "x",
            )
            .await
            .unwrap();
        assert!(synthesized.is_none(), "covered failure must not duplicate");
    }

    #[tokio::test]
    async fn backfill_skips_when_a_run_is_still_in_flight() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        dirs.ensure().unwrap();
        let repo = Repo::open_in_memory().await.unwrap();
        let job = make_job(&repo, &dirs, "metrics-daily").await;

        // Long-running run started well outside the dedup slack window…
        let old_start = chrono::Utc::now().timestamp_millis() - 3_600_000;
        sqlx::query("UPDATE runs SET started_at = ?1 WHERE id = ?2")
            .bind(old_start)
            .bind(
                &repo
                    .start_run(&dirs, &job.id, Trigger::Scheduled)
                    .await
                    .unwrap()
                    .id,
            )
            .execute(&repo.pool)
            .await
            .unwrap();

        // …and a skipped fire (kronloop-run exits 5/already-running, unit
        // fails, OnFailure fires). The in-flight run must suppress backfill.
        let now = chrono::Utc::now().timestamp_millis();
        let synthesized = repo
            .backfill_exec_failure_run(&dirs, &job.id, 5, Some(now), Some(now), "x")
            .await
            .unwrap();
        assert!(synthesized.is_none());
    }

    // ---- orphaned-"running"-run reaping (Fix 2b) ----

    #[tokio::test]
    async fn reap_interrupted_closes_open_run_with_interrupted_marker() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        dirs.ensure().unwrap();
        let repo = Repo::open_in_memory().await.unwrap();
        let job = make_job(&repo, &dirs, "threads-classify").await;

        // Runner SIGKILLed mid-run: row exists, completion never written.
        let orphan = repo
            .start_run(&dirs, &job.id, Trigger::Scheduled)
            .await
            .unwrap();
        assert!(orphan.ended_at.is_none());

        let before = chrono::Utc::now().timestamp_millis();
        let closed = repo
            .reap_interrupted_runs(&[(job.id.clone(), "interrupted by reconcile".into())])
            .await
            .unwrap();
        let after = chrono::Utc::now().timestamp_millis();

        assert_eq!(closed.len(), 1);
        let run = &closed[0];
        assert_eq!(run.id, orphan.id);
        assert_eq!(run.exit_code, Some(crate::run::INTERRUPTED_EXIT_CODE));
        let ended = run.ended_at.expect("must be closed");
        assert!(ended >= before && ended <= after);
        assert!(!run.timed_out);
        let log = std::fs::read_to_string(&run.log_path).unwrap();
        assert!(
            log.contains("interrupted by reconcile"),
            "log must explain the close: {log}"
        );
    }

    #[tokio::test]
    async fn reap_interrupted_leaves_runs_of_unlisted_jobs_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        dirs.ensure().unwrap();
        let repo = Repo::open_in_memory().await.unwrap();
        let idle = make_job(&repo, &dirs, "idle-job").await;
        let busy = make_job(&repo, &dirs, "busy-job").await;

        let orphan = repo
            .start_run(&dirs, &idle.id, Trigger::Scheduled)
            .await
            .unwrap();
        // busy-job's unit is still active: it must NOT be in the inactive
        // list and its open run must stay open.
        let in_flight = repo
            .start_run(&dirs, &busy.id, Trigger::Scheduled)
            .await
            .unwrap();

        let closed = repo
            .reap_interrupted_runs(&[(idle.id.clone(), "interrupted".into())])
            .await
            .unwrap();

        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].id, orphan.id);
        let still_open = repo.get_run(&in_flight.id).await.unwrap();
        assert!(still_open.ended_at.is_none(), "in-flight run was touched");
        assert!(still_open.exit_code.is_none());
    }

    #[tokio::test]
    async fn reap_interrupted_is_idempotent_and_skips_finished_runs() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        dirs.ensure().unwrap();
        let repo = Repo::open_in_memory().await.unwrap();
        let job = make_job(&repo, &dirs, "comments-digest").await;

        // A clean, completed run must never be revisited.
        let ok = repo
            .start_run(&dirs, &job.id, Trigger::Scheduled)
            .await
            .unwrap();
        repo.finish_run(&ok.id, 0, 500, false, None, None)
            .await
            .unwrap();

        let orphan = repo
            .start_run(&dirs, &job.id, Trigger::Scheduled)
            .await
            .unwrap();

        let inactive = vec![(job.id.clone(), "interrupted".into())];
        let first = repo.reap_interrupted_runs(&inactive).await.unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].id, orphan.id);
        let first_ended = first[0].ended_at.unwrap();

        // Second reconcile pass: nothing left to close, nothing re-touched.
        let second = repo.reap_interrupted_runs(&inactive).await.unwrap();
        assert!(second.is_empty(), "second pass must close nothing");
        let unchanged = repo.get_run(&orphan.id).await.unwrap();
        assert_eq!(unchanged.ended_at, Some(first_ended));
        assert_eq!(unchanged.exit_code, Some(crate::run::INTERRUPTED_EXIT_CODE));
        let ok_after = repo.get_run(&ok.id).await.unwrap();
        assert_eq!(ok_after.exit_code, Some(0), "clean run must keep exit 0");
    }

    #[tokio::test]
    async fn list_open_runs_returns_only_unfinished_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        dirs.ensure().unwrap();
        let repo = Repo::open_in_memory().await.unwrap();
        let job = make_job(&repo, &dirs, "metrics-daily").await;

        let done = repo
            .start_run(&dirs, &job.id, Trigger::Scheduled)
            .await
            .unwrap();
        repo.finish_run(&done.id, 0, 100, false, None, None)
            .await
            .unwrap();
        let open = repo
            .start_run(&dirs, &job.id, Trigger::Scheduled)
            .await
            .unwrap();

        let open_runs = repo.list_open_runs().await.unwrap();
        assert_eq!(open_runs.len(), 1);
        assert_eq!(open_runs[0].id, open.id);
    }

    #[tokio::test]
    async fn backfill_with_unknown_timestamps_uses_now() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(&tmp);
        dirs.ensure().unwrap();
        let repo = Repo::open_in_memory().await.unwrap();
        let job = make_job(&repo, &dirs, "metrics-daily").await;

        let before = chrono::Utc::now().timestamp_millis();
        let run = repo
            .backfill_exec_failure_run(&dirs, &job.id, -1, None, None, "x")
            .await
            .unwrap()
            .expect("synthesized even without timestamps");
        let after = chrono::Utc::now().timestamp_millis();
        assert!(run.started_at >= before && run.started_at <= after);
        assert_eq!(run.exit_code, Some(-1));
    }

    fn spec(kind: crate::runtime::RuntimeKind) -> crate::runtime::RuntimeSpec {
        crate::runtime::RuntimeSpec {
            kind,
            codex_profile: None,
            local_provider: None,
        }
    }

    async fn ask_bot(repo: &Repo, dirs: &Dirs, name: &str, runtime: Option<&str>) -> String {
        let input = serde_json::from_value(serde_json::json!({
            "name": name, "role": "", "instructions": "", "working_style": "",
            "default_runtime": runtime.map(|k| serde_json::json!({"kind": k})),
        }))
        .unwrap();
        repo.create_kronbot(dirs, input).await.unwrap().id
    }

    fn ask_job(name: &str) -> NewJob {
        serde_json::from_value(serde_json::json!({
            "name": name, "cron": "* * * * *", "prompt_body": "x", "enabled": false
        }))
        .unwrap()
    }

    fn ask_first_refusal(res: CoreResult<Job>) -> String {
        match res {
            Err(CoreError::Validation { field, message }) if field == "ask_first" => message,
            other => panic!("expected an ask_first refusal, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn new_kronbot_job_defaults_to_ask_first() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        let bot = ask_bot(&r, &d, "Asker", None).await;
        for (name, runtime) in [
            ("bot-default", None),
            (
                "bot-claude",
                Some(spec(crate::runtime::RuntimeKind::Claude)),
            ),
        ] {
            let mut new = ask_job(name);
            new.kronbot_id = Some(bot.clone());
            new.runtime = runtime.clone();
            assert_eq!(new.ask_first, None);
            let j = r.create_job(&d, new).await.unwrap();
            assert!(j.ask_first, "{name}");
            assert_eq!(j.kronbot_id.as_deref(), Some(bot.as_str()));
            assert_eq!(j.runtime, runtime);
            assert_eq!(r.get_job(&j.id).await.unwrap(), j);
        }
        // The owner can still choose otherwise when creating.
        let mut new = ask_job("bot-tools");
        new.kronbot_id = Some(bot.clone());
        new.ask_first = Some(false);
        assert!(!r.create_job(&d, new).await.unwrap().ask_first);
    }

    #[tokio::test]
    async fn plain_job_defaults_to_no_ask_first() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        let plain = r.create_job(&d, ask_job("plain")).await.unwrap();
        assert!(!plain.ask_first);
        assert_eq!(plain.kronbot_id, None);
        assert_eq!(plain.runtime, None);
        // Attaching a bot later never switches an existing job.
        let bot = ask_bot(&r, &d, "Later", None).await;
        let attached = r
            .update_job(
                &d,
                &plain.id,
                JobPatch {
                    kronbot_id: Some(Some(bot.clone())),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(!attached.ask_first);
        // A bot job on another runtime keeps the tool list.
        #[cfg(feature = "codex")]
        {
            let codex_bot = ask_bot(&r, &d, "Codexer", Some("codex")).await;
            let mut new = ask_job("codex-bot-job");
            new.kronbot_id = Some(codex_bot);
            assert!(!r.create_job(&d, new).await.unwrap().ask_first);
        }
        // The owner switches by hand, and back.
        let on = r
            .update_job(
                &d,
                &plain.id,
                JobPatch {
                    ask_first: Some(true),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(on.ask_first);
        let kept = r
            .update_job(
                &d,
                &plain.id,
                JobPatch {
                    name: Some("renamed".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(kept.ask_first);
        let off = r
            .update_job(
                &d,
                &plain.id,
                JobPatch {
                    ask_first: Some(false),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(!off.ask_first);
    }

    #[tokio::test]
    async fn ask_first_with_skip_permissions_is_refused() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        const MSG: &str = "Full access, ask first can't be combined with Skip all checks.";
        let mut new = ask_job("both");
        new.ask_first = Some(true);
        new.dangerously_skip_permissions = true;
        assert_eq!(ask_first_refusal(r.create_job(&d, new).await), MSG);
        // A bot job that skips checks is not defaulted into a refusal.
        let bot = ask_bot(&r, &d, "Skipper", None).await;
        let mut new = ask_job("bot-skip");
        new.kronbot_id = Some(bot);
        new.dangerously_skip_permissions = true;
        let skip = r.create_job(&d, new).await.unwrap();
        assert!(!skip.ask_first);
        assert_eq!(
            ask_first_refusal(
                r.update_job(
                    &d,
                    &skip.id,
                    JobPatch {
                        ask_first: Some(true),
                        ..Default::default()
                    },
                )
                .await
            ),
            MSG
        );
        let mut new = ask_job("asker");
        new.ask_first = Some(true);
        let asker = r.create_job(&d, new).await.unwrap();
        assert_eq!(
            ask_first_refusal(
                r.update_job(
                    &d,
                    &asker.id,
                    JobPatch {
                        dangerously_skip_permissions: Some(true),
                        ..Default::default()
                    },
                )
                .await
            ),
            MSG
        );
        assert!(r.get_job(&asker.id).await.unwrap().ask_first);
    }

    #[cfg(feature = "codex")]
    #[tokio::test]
    async fn ask_first_on_codex_is_refused() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        const MSG: &str = "Full access, ask first needs Claude Code.";
        let mut new = ask_job("codex");
        new.runtime = Some(spec(crate::runtime::RuntimeKind::Codex));
        new.ask_first = Some(true);
        assert_eq!(ask_first_refusal(r.create_job(&d, new).await), MSG);
        // The bot's runtime counts when the job has none of its own.
        let codex_bot = ask_bot(&r, &d, "Codex bot", Some("codex")).await;
        let mut new = ask_job("codex-bot");
        new.kronbot_id = Some(codex_bot.clone());
        new.ask_first = Some(true);
        assert_eq!(ask_first_refusal(r.create_job(&d, new).await), MSG);
        // The job's own Claude runtime wins over the bot's.
        let mut new = ask_job("claude-on-codex-bot");
        new.kronbot_id = Some(codex_bot.clone());
        new.runtime = Some(spec(crate::runtime::RuntimeKind::Claude));
        let j = r.create_job(&d, new).await.unwrap();
        assert!(j.ask_first);
        for patch in [
            JobPatch {
                runtime: Some(Some(spec(crate::runtime::RuntimeKind::Codex))),
                ..Default::default()
            },
            JobPatch {
                runtime: Some(None),
                ..Default::default()
            },
        ] {
            assert_eq!(ask_first_refusal(r.update_job(&d, &j.id, patch).await), MSG);
        }
        assert!(r.get_job(&j.id).await.unwrap().ask_first);
    }

    fn field_refusal(res: CoreResult<Job>, want: &str) -> String {
        match res {
            Err(CoreError::Validation { field, message }) if field == want => message,
            other => panic!("expected a {want} refusal, got {other:?}"),
        }
    }

    #[cfg(not(windows))]
    #[tokio::test]
    async fn new_kronbot_job_defaults_to_boxed() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        let bot = ask_bot(&r, &d, "Boxer", None).await;
        for (name, runtime) in [
            ("bot-default", None),
            (
                "bot-claude",
                Some(spec(crate::runtime::RuntimeKind::Claude)),
            ),
        ] {
            let mut new = ask_job(name);
            new.kronbot_id = Some(bot.clone());
            new.runtime = runtime;
            assert_eq!(new.boxed, None);
            let j = r.create_job(&d, new).await.unwrap();
            assert!(j.boxed, "{name}");
            assert!(j.ask_first, "{name}");
            assert!(j.box_folders.is_empty(), "{name}");
            assert_eq!(r.get_job(&j.id).await.unwrap(), j);
        }
        // Full access, ask first: the owner turns the box off.
        let mut new = ask_job("bot-full");
        new.kronbot_id = Some(bot.clone());
        new.boxed = Some(false);
        let full = r.create_job(&d, new).await.unwrap();
        assert!(!full.boxed);
        assert!(full.ask_first);
        // Tool list: no ask first means no box.
        let mut new = ask_job("bot-tools");
        new.kronbot_id = Some(bot.clone());
        new.ask_first = Some(false);
        let tools = r.create_job(&d, new).await.unwrap();
        assert!(!tools.boxed);
        // Skip all checks: no ask first, so no box.
        let mut new = ask_job("bot-skip");
        new.kronbot_id = Some(bot);
        new.dangerously_skip_permissions = true;
        assert!(!r.create_job(&d, new).await.unwrap().boxed);
    }

    #[cfg(not(windows))]
    #[tokio::test]
    async fn boxed_job_cwd_home_refused() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        let bot = ask_bot(&r, &d, "Homer", None).await;
        let home = crate::paths::home_dir().unwrap();
        let mut new = ask_job("home-cwd");
        new.kronbot_id = Some(bot);
        new.cwd = Some(home.to_string_lossy().into_owned());
        let msg = field_refusal(r.create_job(&d, new).await, "cwd");
        assert!(
            msg.contains("your home folder can't be a bot's folder."),
            "{msg}"
        );
    }

    #[cfg(not(windows))]
    #[tokio::test]
    async fn boxed_job_cwd_root_refused() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        let bot = ask_bot(&r, &d, "Rooter", None).await;
        let mut new = ask_job("root-cwd");
        new.kronbot_id = Some(bot.clone());
        new.cwd = Some("/".into());
        let msg = field_refusal(r.create_job(&d, new).await, "cwd");
        assert!(msg.contains("the whole disk"), "{msg}");
        // An unboxed job keeps any folder.
        let mut new = ask_job("root-cwd-unboxed");
        new.kronbot_id = Some(bot);
        new.cwd = Some("/".into());
        new.boxed = Some(false);
        assert!(!r.create_job(&d, new).await.unwrap().boxed);
    }

    #[cfg(not(windows))]
    #[tokio::test]
    async fn boxed_job_cwd_ok() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        let work = tempfile::tempdir().unwrap();
        let work_s = work.path().to_string_lossy().into_owned();
        let bot = ask_bot(&r, &d, "Worker", None).await;
        let mut new = ask_job("work-cwd");
        new.kronbot_id = Some(bot.clone());
        new.cwd = Some(work_s.clone());
        let j = r.create_job(&d, new).await.unwrap();
        assert!(j.boxed);
        // A Kronbot job may leave it unset (its bot's folder is used).
        let mut new = ask_job("no-cwd");
        new.kronbot_id = Some(bot);
        assert!(r.create_job(&d, new).await.unwrap().boxed);
        // A plain boxed job needs one.
        let mut new = ask_job("plain-no-cwd");
        new.boxed = Some(true);
        new.ask_first = Some(true);
        assert_eq!(
            field_refusal(r.create_job(&d, new).await, "cwd"),
            "A boxed job needs a working folder."
        );
        // Update: checked on the merged values.
        let refused = r
            .update_job(
                &d,
                &j.id,
                JobPatch {
                    cwd: Some(Some("/".into())),
                    ..Default::default()
                },
            )
            .await;
        field_refusal(refused, "cwd");
        let unboxed = r
            .update_job(
                &d,
                &j.id,
                JobPatch {
                    boxed: Some(false),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let to_root = r
            .update_job(
                &d,
                &unboxed.id,
                JobPatch {
                    cwd: Some(Some("/".into())),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        // Boxing it again with that folder is refused.
        let reboxed = r
            .update_job(
                &d,
                &to_root.id,
                JobPatch {
                    boxed: Some(true),
                    ..Default::default()
                },
            )
            .await;
        field_refusal(reboxed, "cwd");
    }

    /// A boxed job of `bot` working in `cwd`.
    #[cfg(not(windows))]
    fn bot_job_in(name: &str, bot: &str, cwd: &std::path::Path) -> NewJob {
        let mut new = ask_job(name);
        new.kronbot_id = Some(bot.into());
        new.cwd = Some(cwd.to_string_lossy().into_owned());
        new
    }

    #[cfg(not(windows))]
    #[tokio::test]
    async fn boxed_job_cwd_in_own_bot_folder_ok() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        let bot = ask_bot(&r, &d, "Owner", None).await;
        let work = d.kronbot_dir(&bot).join("work");
        std::fs::create_dir_all(&work).unwrap();
        let j = r
            .create_job(&d, bot_job_in("own-work", &bot, &work))
            .await
            .unwrap();
        assert!(j.boxed);
        // The bot's folder itself too.
        let own = d.kronbot_dir(&bot);
        assert!(
            r.create_job(&d, bot_job_in("own", &bot, &own))
                .await
                .unwrap()
                .boxed
        );
        // The rest of the data folder stays refused.
        std::fs::create_dir_all(&d.logs).unwrap();
        let msg = field_refusal(
            r.create_job(&d, bot_job_in("data", &bot, &d.logs)).await,
            "cwd",
        );
        assert!(msg.contains("data folder"), "{msg}");
    }

    #[cfg(not(windows))]
    #[tokio::test]
    async fn boxed_job_cwd_in_other_bot_folder_refused() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        let mine = ask_bot(&r, &d, "Mine", None).await;
        let other = ask_bot(&r, &d, "Other", None).await;
        let work = d.kronbot_dir(&other).join("work");
        std::fs::create_dir_all(&work).unwrap();
        let msg = field_refusal(
            r.create_job(&d, bot_job_in("theirs", &mine, &work)).await,
            "cwd",
        );
        assert!(msg.contains("data folder"), "{msg}");
        // A plain boxed job never gets a bot folder.
        let mut new = bot_job_in("plain", &other, &work);
        new.kronbot_id = None;
        new.boxed = Some(true);
        new.ask_first = Some(true);
        field_refusal(r.create_job(&d, new).await, "cwd");
    }

    #[cfg(not(windows))]
    #[tokio::test]
    async fn boxed_job_cwd_in_snapshots_refused() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        let bot = ask_bot(&r, &d, "Snapper", None).await;
        let snaps = d.kronbot_snapshots_dir(&bot);
        let inside = snaps.join("s1");
        std::fs::create_dir_all(&inside).unwrap();
        for cwd in [&snaps, &inside] {
            let msg = field_refusal(
                r.create_job(&d, bot_job_in("snaps", &bot, cwd)).await,
                "cwd",
            );
            assert!(msg.contains("data folder"), "{msg}");
        }
    }

    #[tokio::test]
    async fn plain_job_defaults_to_not_boxed() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        let plain = r.create_job(&d, ask_job("plain")).await.unwrap();
        assert!(!plain.boxed);
        assert!(plain.box_folders.is_empty());
        // A plain job that asks first is not boxed by default either.
        let mut new = ask_job("plain-asker");
        new.ask_first = Some(true);
        assert!(!r.create_job(&d, new).await.unwrap().boxed);
        // A bot job on another runtime is never boxed by default.
        #[cfg(feature = "codex")]
        {
            let codex_bot = ask_bot(&r, &d, "Codexer", Some("codex")).await;
            let mut new = ask_job("codex-bot-job");
            new.kronbot_id = Some(codex_bot);
            assert!(!r.create_job(&d, new).await.unwrap().boxed);
        }
        // Attaching a bot later never switches an existing job.
        let bot = ask_bot(&r, &d, "Later", None).await;
        let attached = r
            .update_job(
                &d,
                &plain.id,
                JobPatch {
                    kronbot_id: Some(Some(bot)),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(!attached.boxed);
    }

    #[cfg(not(windows))]
    #[tokio::test]
    async fn boxed_requires_ask_first() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        const MSG: &str = "Boxed needs ask first.";
        let mut new = ask_job("box-no-ask");
        new.boxed = Some(true);
        new.ask_first = Some(false);
        assert_eq!(field_refusal(r.create_job(&d, new).await, "boxed"), MSG);
        // A plain job does not ask first by default, so boxing it alone is refused.
        let mut new = ask_job("plain-box");
        new.boxed = Some(true);
        assert_eq!(field_refusal(r.create_job(&d, new).await, "boxed"), MSG);
        // Both on (with a working folder): accepted.
        let mut new = ask_job("box-ask");
        new.boxed = Some(true);
        new.ask_first = Some(true);
        let work = tempfile::tempdir().unwrap();
        new.cwd = Some(work.path().to_string_lossy().into_owned());
        let j = r.create_job(&d, new).await.unwrap();
        assert!(j.boxed && j.ask_first);
        // Turning ask first off on a boxed job is refused on the merged values.
        assert_eq!(
            field_refusal(
                r.update_job(
                    &d,
                    &j.id,
                    JobPatch {
                        ask_first: Some(false),
                        ..Default::default()
                    },
                )
                .await,
                "boxed"
            ),
            MSG
        );
        // Both off together (Tool list): accepted.
        let off = r
            .update_job(
                &d,
                &j.id,
                JobPatch {
                    ask_first: Some(false),
                    boxed: Some(false),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(!off.boxed && !off.ask_first);
        // Boxing a job that doesn't ask first is refused.
        assert_eq!(
            field_refusal(
                r.update_job(
                    &d,
                    &j.id,
                    JobPatch {
                        boxed: Some(true),
                        ..Default::default()
                    },
                )
                .await,
                "boxed"
            ),
            MSG
        );
        assert!(!r.get_job(&j.id).await.unwrap().boxed);
    }

    #[cfg(feature = "codex")]
    #[cfg(not(windows))]
    #[tokio::test]
    async fn boxed_on_codex_refused() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        const MSG: &str = "Boxed needs Claude Code.";
        let mut new = ask_job("codex");
        new.runtime = Some(spec(crate::runtime::RuntimeKind::Codex));
        new.boxed = Some(true);
        assert_eq!(field_refusal(r.create_job(&d, new).await, "boxed"), MSG);
        // The bot's runtime counts when the job has none of its own.
        let codex_bot = ask_bot(&r, &d, "Codex bot", Some("codex")).await;
        let mut new = ask_job("codex-bot");
        new.kronbot_id = Some(codex_bot.clone());
        new.boxed = Some(true);
        assert_eq!(field_refusal(r.create_job(&d, new).await, "boxed"), MSG);
        // A boxed job on Claude can't move to Codex while staying boxed. Ask
        // first refuses first (it needs Claude Code too); with ask first
        // already off the box gives its own reason.
        let mut new = ask_job("claude-boxed");
        new.kronbot_id = Some(codex_bot);
        new.runtime = Some(spec(crate::runtime::RuntimeKind::Claude));
        let j = r.create_job(&d, new).await.unwrap();
        assert!(j.boxed);
        assert_eq!(
            field_refusal(
                r.update_job(
                    &d,
                    &j.id,
                    JobPatch {
                        runtime: Some(Some(spec(crate::runtime::RuntimeKind::Codex))),
                        ask_first: Some(false),
                        ..Default::default()
                    },
                )
                .await,
                "boxed"
            ),
            MSG
        );
        assert!(r.get_job(&j.id).await.unwrap().boxed);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn boxed_on_windows_refused() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        let bot = ask_bot(&r, &d, "Winbot", None).await;
        let mut new = ask_job("win-default");
        new.kronbot_id = Some(bot);
        let j = r.create_job(&d, new).await.unwrap();
        assert!(!j.boxed);
        assert!(j.ask_first);
        let mut new = ask_job("win-boxed");
        new.ask_first = Some(true);
        new.boxed = Some(true);
        assert_eq!(
            field_refusal(r.create_job(&d, new).await, "boxed"),
            "Boxed needs Linux or macOS."
        );
    }

    #[tokio::test]
    async fn box_folders_round_trip() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = test_dirs(&tmp);
        let work = tempfile::tempdir().unwrap();
        let a = work.path().join("a");
        let b = work.path().join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let a = a.to_string_lossy().to_string();
        let b = b.to_string_lossy().to_string();

        let mut new = ask_job("folders");
        new.box_folders = Some(vec![a.clone()]);
        let j = r.create_job(&d, new).await.unwrap();
        assert_eq!(j.box_folders, vec![a.clone()]);
        assert_eq!(r.get_job(&j.id).await.unwrap().box_folders, vec![a.clone()]);

        let two = r
            .update_job(
                &d,
                &j.id,
                JobPatch {
                    box_folders: Some(vec![a.clone(), b.clone()]),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(two.box_folders, vec![a.clone(), b.clone()]);
        // Untouched by an unrelated change.
        let kept = r
            .update_job(
                &d,
                &j.id,
                JobPatch {
                    name: Some("folders-renamed".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(kept.box_folders, vec![a.clone(), b.clone()]);
        // A refused folder leaves the list as it was.
        field_refusal(
            r.update_job(
                &d,
                &j.id,
                JobPatch {
                    box_folders: Some(vec!["rel/dir".into()]),
                    ..Default::default()
                },
            )
            .await,
            "box_folders",
        );
        // The data folder is refused at create too.
        let mut new = ask_job("folders-data");
        new.box_folders = Some(vec![d.data.to_string_lossy().to_string()]);
        field_refusal(r.create_job(&d, new).await, "box_folders");
        // Cleared.
        let cleared = r
            .update_job(
                &d,
                &j.id,
                JobPatch {
                    box_folders: Some(vec![]),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(cleared.box_folders.is_empty());
        assert!(r.get_job(&j.id).await.unwrap().box_folders.is_empty());
    }
}
