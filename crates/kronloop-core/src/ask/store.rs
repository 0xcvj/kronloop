//! Storage for "Full access, ask first": the rules the hook checks and every
//! request it holds. A decision is one compare-and-swap on `state = 'pending'`,
//! so the first answer wins and the second sees `AlreadyDecided`.

use crate::db::Repo;
use crate::errors::{CoreError, CoreResult};
use serde::Serialize;

/// The built-in rules, in the order the matcher checks them.
pub const BUILTIN_RULE_KEYS: [&str; 6] = [
    "delete_folders",
    "push_git",
    "send_messages",
    "spend_money",
    "run_as_admin",
    "install_software",
];

const CUSTOM_PREFIX: &str = "custom:";
const PATTERN_MAX_CHARS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct StoredRule {
    pub key: String,
    pub enabled: bool,
    pub pattern: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
pub enum AskState {
    Pending,
    Allowed,
    Denied,
    TimedOut,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AskDecision {
    Allowed,
    Denied,
    TimedOut,
    Cancelled,
}

impl AskDecision {
    /// The stored `state` this decision writes.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::Denied => "denied",
            Self::TimedOut => "timed_out",
            Self::Cancelled => "cancelled",
        }
    }
}

/// One `ask_requests` row; times are epoch ms.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct AskRequest {
    pub id: String,
    pub run_id: String,
    pub kronbot_id: Option<String>,
    pub chat_turn_id: Option<String>,
    pub runtime: String,
    pub tool: String,
    pub input: String,
    pub input_hash: String,
    pub rule_key: String,
    pub cwd: Option<String>,
    pub state: AskState,
    pub created_at: i64,
    pub deadline_at: Option<i64>,
    pub decided_at: Option<i64>,
    pub decided_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAsk {
    pub run_id: String,
    pub kronbot_id: Option<String>,
    pub chat_turn_id: Option<String>,
    pub tool: String,
    /// What the card shows, secrets already masked by the caller.
    pub input: String,
    pub input_hash: String,
    pub rule_key: String,
    pub cwd: Option<String>,
    pub deadline_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecideOutcome {
    /// This call moved the request out of `pending`.
    Decided(AskRequest),
    /// Someone answered first; the row as they left it.
    AlreadyDecided(AskRequest),
    NotFound,
}

const ASK_COLUMNS: &str = "id, run_id, kronbot_id, chat_turn_id, runtime, tool, input, \
     input_hash, rule_key, cwd, state, created_at, deadline_at, decided_at, decided_by";

fn invalid(field: &str, message: &str) -> CoreError {
    CoreError::Validation {
        field: field.into(),
        message: message.into(),
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

impl Repo {
    /// Built-in rules in matcher order, then own patterns oldest first.
    pub async fn ask_rules_list(&self) -> CoreResult<Vec<StoredRule>> {
        Ok(sqlx::query_as(
            "SELECT key, CAST(enabled AS BOOLEAN) AS enabled, pattern FROM ask_rules \
             ORDER BY CASE key \
               WHEN 'delete_folders' THEN 0 WHEN 'push_git' THEN 1 \
               WHEN 'send_messages' THEN 2 WHEN 'spend_money' THEN 3 \
               WHEN 'run_as_admin' THEN 4 WHEN 'install_software' THEN 5 \
               ELSE 6 END, created_at, key",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn ask_rule_set_enabled(&self, key: &str, enabled: bool) -> CoreResult<()> {
        let done = sqlx::query("UPDATE ask_rules SET enabled = ?, updated_at = ? WHERE key = ?")
            .bind(enabled as i64)
            .bind(now_ms())
            .bind(key)
            .execute(&self.pool)
            .await?;
        if done.rows_affected() == 0 {
            return Err(invalid("key", "no such rule"));
        }
        Ok(())
    }

    /// An own rule: a command prefix, 1–200 characters, no control characters.
    pub async fn ask_rule_add_pattern(&self, pattern: &str) -> CoreResult<StoredRule> {
        let pattern = pattern.trim();
        if pattern.is_empty() {
            return Err(invalid("pattern", "cannot be empty"));
        }
        if pattern.chars().count() > PATTERN_MAX_CHARS {
            return Err(invalid("pattern", "max 200 characters"));
        }
        if pattern.chars().any(char::is_control) {
            return Err(invalid("pattern", "no line breaks or control characters"));
        }
        let key = format!("{CUSTOM_PREFIX}{}", uuid::Uuid::now_v7());
        let now = now_ms();
        sqlx::query(
            "INSERT INTO ask_rules (key, enabled, pattern, created_at, updated_at) \
             VALUES (?, 1, ?, ?, ?)",
        )
        .bind(&key)
        .bind(pattern)
        .bind(now)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(StoredRule {
            key,
            enabled: true,
            pattern: Some(pattern.to_owned()),
        })
    }

    /// Removes an own rule; built-in rules can only be turned off.
    pub async fn ask_rule_remove(&self, key: &str) -> CoreResult<()> {
        if !key.starts_with(CUSTOM_PREFIX) {
            return Err(invalid(
                "key",
                "built-in rules can be turned off, not removed",
            ));
        }
        let done = sqlx::query("DELETE FROM ask_rules WHERE key = ?")
            .bind(key)
            .execute(&self.pool)
            .await?;
        if done.rows_affected() == 0 {
            return Err(invalid("key", "no such rule"));
        }
        Ok(())
    }

    /// Writes a pending request. `runtime` is the effective runtime of the
    /// run's job, `claude` when the run has no job.
    pub async fn ask_create(&self, new: &NewAsk) -> CoreResult<AskRequest> {
        let job_id: Option<String> = sqlx::query_scalar("SELECT job_id FROM runs WHERE id = ?")
            .bind(&new.run_id)
            .fetch_optional(&self.pool)
            .await?
            .flatten();
        let runtime = match job_id {
            Some(job_id) => {
                let job: Option<crate::job::Job> = self.get_job(&job_id).await.ok();
                let bot = match job.as_ref().and_then(|j| j.kronbot_id.as_deref()) {
                    Some(bot_id) => {
                        sqlx::query_as::<_, crate::kronbot::Kronbot>(
                            "SELECT * FROM kronbots WHERE id = ?",
                        )
                        .bind(bot_id)
                        .fetch_optional(&self.pool)
                        .await?
                    }
                    None => None,
                };
                job.map(|j| crate::kronbot::invocation::effective_runtime(&j, bot.as_ref()).kind)
                    .unwrap_or(crate::runtime::RuntimeKind::Claude)
            }
            None => crate::runtime::RuntimeKind::Claude,
        };
        let id = uuid::Uuid::now_v7().to_string();
        sqlx::query(
            "INSERT INTO ask_requests (id, run_id, kronbot_id, chat_turn_id, runtime, tool, input, \
             input_hash, rule_key, cwd, state, created_at, deadline_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?, ?)",
        )
        .bind(&id)
        .bind(&new.run_id)
        .bind(new.kronbot_id.as_deref())
        .bind(new.chat_turn_id.as_deref())
        .bind(runtime.binary())
        .bind(&new.tool)
        .bind(&new.input)
        .bind(&new.input_hash)
        .bind(&new.rule_key)
        .bind(new.cwd.as_deref())
        .bind(now_ms())
        .bind(new.deadline_at)
        .execute(&self.pool)
        .await?;
        self.ask_get(&id)
            .await?
            .ok_or_else(|| CoreError::Internal(format!("ask request {id} vanished")))
    }

    /// First answer wins: one compare-and-swap on `state = 'pending'`, with
    /// the audit row in the same transaction.
    pub async fn ask_decide(
        &self,
        id: &str,
        decision: AskDecision,
        by: &str,
    ) -> CoreResult<DecideOutcome> {
        let now = now_ms();
        let mut tx = self.pool.begin().await?;
        let won: Option<(String, String)> = sqlx::query_as(
            "UPDATE ask_requests SET state = ?, decided_at = ?, decided_by = ? \
             WHERE id = ? AND state = 'pending' RETURNING rule_key, run_id",
        )
        .bind(decision.as_str())
        .bind(now)
        .bind(by)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some((rule_key, run_id)) = &won {
            crate::audit::ask_events::record_ask_decided(
                &mut tx,
                id,
                rule_key,
                run_id,
                decision.as_str(),
                by,
                now,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(match (won, self.ask_get(id).await?) {
            (Some(_), Some(row)) => DecideOutcome::Decided(row),
            (None, Some(row)) => DecideOutcome::AlreadyDecided(row),
            (_, None) => DecideOutcome::NotFound,
        })
    }

    pub async fn ask_get(&self, id: &str) -> CoreResult<Option<AskRequest>> {
        Ok(sqlx::query_as(&format!(
            "SELECT {ASK_COLUMNS} FROM ask_requests WHERE id = ?"
        ))
        .bind(id)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// Every pending request, newest first.
    pub async fn ask_list_pending(&self) -> CoreResult<Vec<AskRequest>> {
        Ok(sqlx::query_as(&format!(
            "SELECT {ASK_COLUMNS} FROM ask_requests WHERE state = 'pending' \
             ORDER BY created_at DESC, id DESC"
        ))
        .fetch_all(&self.pool)
        .await?)
    }

    /// Every request of one run, oldest first.
    pub async fn ask_list_for_run(&self, run_id: &str) -> CoreResult<Vec<AskRequest>> {
        Ok(sqlx::query_as(&format!(
            "SELECT {ASK_COLUMNS} FROM ask_requests WHERE run_id = ? ORDER BY created_at, id"
        ))
        .bind(run_id)
        .fetch_all(&self.pool)
        .await?)
    }

    /// The run ended: its pending requests become `cancelled`.
    pub async fn ask_cancel_pending_for_run(&self, run_id: &str, by: &str) -> CoreResult<u64> {
        self.ask_cancel_where("run_id = ?", Some(run_id), by).await
    }

    /// Pending requests whose run is no longer running (`ended_at` set)
    /// become `cancelled`; called at runner and app start-up.
    pub async fn ask_cancel_orphans(&self) -> CoreResult<u64> {
        self.ask_cancel_where(
            "NOT EXISTS (SELECT 1 FROM runs r WHERE r.id = ask_requests.run_id \
             AND r.ended_at IS NULL)",
            None,
            "stop",
        )
        .await
    }

    async fn ask_cancel_where(
        &self,
        filter: &str,
        run_id: Option<&str>,
        by: &str,
    ) -> CoreResult<u64> {
        let now = now_ms();
        let mut tx = self.pool.begin().await?;
        let sql = format!(
            "UPDATE ask_requests SET state = 'cancelled', decided_at = ?, decided_by = ? \
             WHERE state = 'pending' AND {filter} RETURNING id, rule_key, run_id"
        );
        let mut query = sqlx::query_as::<_, (String, String, String)>(&sql)
            .bind(now)
            .bind(by);
        if let Some(run_id) = run_id {
            query = query.bind(run_id);
        }
        let rows = query.fetch_all(&mut *tx).await?;
        for (id, rule_key, run_id) in &rows {
            crate::audit::ask_events::record_ask_decided(
                &mut tx,
                id,
                rule_key,
                run_id,
                AskDecision::Cancelled.as_str(),
                by,
                now,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(rows.len() as u64)
    }

    /// May `ask_id` start a "Run again, allow this once" of `job_id`
    /// (spec §4.6)? Only a `denied` or `timed_out` request of that job that
    /// has not been used for a redo yet. Used means: a run carries it as
    /// `preallowed_ask_id` (a redo not consumed yet), or a request of the
    /// same job with the same input hash, created at or after it, was
    /// allowed by `preallowed` (the redo used it; `take_preallowed` clears
    /// the column). The second test may also refuse an identical earlier
    /// request; it never allows a second use.
    pub async fn ask_check_preallow(&self, ask_id: &str, job_id: &str) -> CoreResult<()> {
        let found: Option<(AskState, Option<String>, String, i64)> = sqlx::query_as(
            "SELECT a.state, r.job_id, a.input_hash, a.created_at FROM ask_requests a \
             LEFT JOIN runs r ON r.id = a.run_id WHERE a.id = ?",
        )
        .bind(ask_id)
        .fetch_optional(&self.pool)
        .await?;
        let Some((state, ask_job, hash, created_at)) = found else {
            return Err(invalid("preallow", "no such request"));
        };
        if ask_job.as_deref() != Some(job_id) {
            return Err(invalid("preallow", "the request belongs to another job"));
        }
        if !matches!(state, AskState::Denied | AskState::TimedOut) {
            return Err(invalid(
                "preallow",
                "only a refused or unanswered request can be allowed once",
            ));
        }
        let used: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM runs WHERE preallowed_ask_id = ?1) \
             OR EXISTS (SELECT 1 FROM ask_requests a JOIN runs r ON r.id = a.run_id \
               WHERE a.decided_by = 'preallowed' AND a.input_hash = ?2 \
               AND a.created_at >= ?3 AND r.job_id = ?4)",
        )
        .bind(ask_id)
        .bind(&hash)
        .bind(created_at)
        .bind(job_id)
        .fetch_one(&self.pool)
        .await?;
        if used {
            return Err(invalid(
                "preallow",
                "this request was already allowed once in a run again",
            ));
        }
        Ok(())
    }

    /// Sets `runs.preallowed_ask_id` after [`Repo::ask_check_preallow`].
    pub async fn set_run_preallowed(&self, run_id: &str, ask_id: &str) -> CoreResult<()> {
        let job_id: Option<String> = sqlx::query_scalar("SELECT job_id FROM runs WHERE id = ?")
            .bind(run_id)
            .fetch_optional(&self.pool)
            .await?
            .flatten();
        let Some(job_id) = job_id else {
            return Err(invalid("preallow", "no such job run"));
        };
        self.ask_check_preallow(ask_id, &job_id).await?;
        sqlx::query("UPDATE runs SET preallowed_ask_id = ? WHERE id = ?")
            .bind(ask_id)
            .bind(run_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// "Run again, allow this once": true when this run was started with a
    /// pre-allowed request whose input hash matches, and clears it so the
    /// allowance is used once.
    pub async fn take_preallowed(&self, run_id: &str, input_hash: &str) -> CoreResult<bool> {
        let done = sqlx::query(
            "UPDATE runs SET preallowed_ask_id = NULL WHERE id = ? AND preallowed_ask_id IN \
             (SELECT id FROM ask_requests WHERE input_hash = ?)",
        )
        .bind(run_id)
        .bind(input_hash)
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Repo;
    use crate::paths::Dirs;
    use crate::run::Trigger;

    fn dirs(tmp: &tempfile::TempDir) -> Dirs {
        let d = tmp.path().to_path_buf();
        Dirs {
            data: d.clone(),
            prompts: d.join("prompts"),
            logs: d.join("logs"),
            runs: d.join("runs"),
            kronbots: d.join("kronbots"),
            backups: d.join("backups"),
        }
    }

    async fn job_run(repo: &Repo, d: &Dirs, name: &str) -> String {
        let new: crate::job::NewJob = serde_json::from_value(serde_json::json!({
            "name": name, "cron": "* * * * *", "prompt_body": "x", "enabled": false
        }))
        .unwrap();
        let job = repo.create_job(d, new).await.unwrap();
        repo.start_run(d, &job.id, Trigger::Manual)
            .await
            .unwrap()
            .id
    }

    fn new_ask(run_id: &str, hash: &str) -> NewAsk {
        NewAsk {
            run_id: run_id.into(),
            kronbot_id: None,
            chat_turn_id: None,
            tool: "Bash".into(),
            input: "git push".into(),
            input_hash: hash.into(),
            rule_key: "push_git".into(),
            cwd: Some("/tmp".into()),
            deadline_at: Some(1_000),
        }
    }

    async fn audit_rows(repo: &Repo) -> Vec<serde_json::Value> {
        let rows: Vec<(String,)> =
            sqlx::query_as("SELECT detail FROM audit_log WHERE action='ask.decided' ORDER BY id")
                .fetch_all(&repo.pool)
                .await
                .unwrap();
        rows.into_iter()
            .map(|(d,)| serde_json::from_str(&d).unwrap())
            .collect()
    }

    #[tokio::test]
    async fn migration_0015_seeds_six_enabled_rules() {
        let repo = Repo::open_in_memory().await.unwrap();
        let rules = repo.ask_rules_list().await.unwrap();
        let keys: Vec<&str> = rules.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, BUILTIN_RULE_KEYS);
        assert!(rules.iter().all(|r| r.enabled && r.pattern.is_none()));
        assert_eq!(
            repo.settings_get("schema_version")
                .await
                .unwrap()
                .as_deref(),
            Some("15")
        );
        for (table, column) in [("jobs", "ask_first"), ("runs", "preallowed_ask_id")] {
            let n: i64 = sqlx::query_scalar(&format!(
                "SELECT count(*) FROM pragma_table_info('{table}') WHERE name='{column}'"
            ))
            .fetch_one(&repo.pool)
            .await
            .unwrap();
            assert_eq!(n, 1, "{table}.{column}");
        }
    }

    #[tokio::test]
    async fn second_decision_is_already_decided() {
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(&tmp);
        let repo = Repo::open_in_memory().await.unwrap();
        let run_id = job_run(&repo, &d, "j").await;
        let ask = repo.ask_create(&new_ask(&run_id, "h")).await.unwrap();
        assert_eq!(ask.state, AskState::Pending);
        assert_eq!(ask.runtime, "claude");
        assert!(repo
            .ask_list_pending()
            .await
            .unwrap()
            .iter()
            .any(|a| a.id == ask.id));

        let first = repo
            .ask_decide(&ask.id, AskDecision::Allowed, "notification")
            .await
            .unwrap();
        let DecideOutcome::Decided(row) = first else {
            panic!("first answer must win: {first:?}");
        };
        assert_eq!(row.state, AskState::Allowed);
        assert_eq!(row.decided_by.as_deref(), Some("notification"));
        assert!(row.decided_at.is_some());

        let second = repo
            .ask_decide(&ask.id, AskDecision::Denied, "app")
            .await
            .unwrap();
        let DecideOutcome::AlreadyDecided(row) = second else {
            panic!("second answer must see already decided: {second:?}");
        };
        assert_eq!(row.state, AskState::Allowed);
        assert_eq!(row.decided_by.as_deref(), Some("notification"));
        assert!(repo.ask_list_pending().await.unwrap().is_empty());

        let audit = audit_rows(&repo).await;
        assert_eq!(audit.len(), 1, "only the winning decision is audited");
        assert_eq!(audit[0]["request_id"], ask.id);
        assert_eq!(audit[0]["rule_key"], "push_git");
        assert_eq!(audit[0]["run_id"], run_id);
        assert_eq!(audit[0]["decision"], "allowed");
        assert_eq!(audit[0]["by"], "notification");
    }

    #[tokio::test]
    async fn decide_unknown_id_is_not_found() {
        let repo = Repo::open_in_memory().await.unwrap();
        let out = repo
            .ask_decide("nope", AskDecision::Denied, "cli")
            .await
            .unwrap();
        assert!(matches!(out, DecideOutcome::NotFound));
        assert!(audit_rows(&repo).await.is_empty());
    }

    #[tokio::test]
    async fn cancel_pending_for_run_leaves_decided_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(&tmp);
        let repo = Repo::open_in_memory().await.unwrap();
        let run_id = job_run(&repo, &d, "j").await;
        let other_run = job_run(&repo, &d, "k").await;
        let decided = repo.ask_create(&new_ask(&run_id, "a")).await.unwrap();
        repo.ask_decide(&decided.id, AskDecision::Denied, "app")
            .await
            .unwrap();
        let pending = repo.ask_create(&new_ask(&run_id, "b")).await.unwrap();
        let elsewhere = repo.ask_create(&new_ask(&other_run, "c")).await.unwrap();

        assert_eq!(
            repo.ask_cancel_pending_for_run(&run_id, "stop")
                .await
                .unwrap(),
            1
        );
        let get = |id: String| {
            let repo = repo.clone();
            async move { repo.ask_get(&id).await.unwrap().unwrap() }
        };
        assert_eq!(get(decided.id.clone()).await.state, AskState::Denied);
        let cancelled = get(pending.id.clone()).await;
        assert_eq!(cancelled.state, AskState::Cancelled);
        assert_eq!(cancelled.decided_by.as_deref(), Some("stop"));
        assert_eq!(get(elsewhere.id.clone()).await.state, AskState::Pending);
        let for_run = repo.ask_list_for_run(&run_id).await.unwrap();
        assert_eq!(for_run.len(), 2);

        let audit = audit_rows(&repo).await;
        assert_eq!(audit.len(), 2);
        assert_eq!(audit[1]["request_id"], pending.id);
        assert_eq!(audit[1]["decision"], "cancelled");
        assert_eq!(audit[1]["by"], "stop");
    }

    #[tokio::test]
    async fn cancel_orphans_only_touches_runs_not_running() {
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(&tmp);
        let repo = Repo::open_in_memory().await.unwrap();
        let live = job_run(&repo, &d, "live").await;
        let dead = job_run(&repo, &d, "dead").await;
        repo.finish_run(&dead, 1, 10, false, None, None)
            .await
            .unwrap();
        let live_ask = repo.ask_create(&new_ask(&live, "a")).await.unwrap();
        let dead_ask = repo.ask_create(&new_ask(&dead, "b")).await.unwrap();
        let dead_decided = repo.ask_create(&new_ask(&dead, "c")).await.unwrap();
        repo.ask_decide(&dead_decided.id, AskDecision::Allowed, "cli")
            .await
            .unwrap();

        assert_eq!(repo.ask_cancel_orphans().await.unwrap(), 1);
        let state = |id: String| {
            let repo = repo.clone();
            async move { repo.ask_get(&id).await.unwrap().unwrap().state }
        };
        assert_eq!(state(live_ask.id).await, AskState::Pending);
        assert_eq!(state(dead_ask.id).await, AskState::Cancelled);
        assert_eq!(state(dead_decided.id).await, AskState::Allowed);
        assert_eq!(repo.ask_cancel_orphans().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn take_preallowed_is_single_use() {
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(&tmp);
        let repo = Repo::open_in_memory().await.unwrap();
        let first_run = job_run(&repo, &d, "j").await;
        let ask = repo
            .ask_create(&new_ask(&first_run, "same-hash"))
            .await
            .unwrap();
        let again = job_run(&repo, &d, "k").await;
        sqlx::query("UPDATE runs SET preallowed_ask_id = ? WHERE id = ?")
            .bind(&ask.id)
            .bind(&again)
            .execute(&repo.pool)
            .await
            .unwrap();
        assert!(!repo.take_preallowed(&again, "other-hash").await.unwrap());
        assert!(!repo.take_preallowed(&first_run, "same-hash").await.unwrap());
        assert!(repo.take_preallowed(&again, "same-hash").await.unwrap());
        assert!(!repo.take_preallowed(&again, "same-hash").await.unwrap());
    }

    #[tokio::test]
    async fn custom_pattern_validation() {
        let repo = Repo::open_in_memory().await.unwrap();
        for bad in ["", "   ", &"x".repeat(201), "rm\n-rf", "a\tb"] {
            assert!(
                matches!(
                    repo.ask_rule_add_pattern(bad).await,
                    Err(crate::CoreError::Validation { ref field, .. }) if field == "pattern"
                ),
                "{bad:?} must be refused"
            );
        }
        let ok = repo.ask_rule_add_pattern(&"y".repeat(200)).await.unwrap();
        assert!(ok.key.starts_with("custom:"));
        let rule = repo.ask_rule_add_pattern("terraform apply").await.unwrap();
        assert!(rule.enabled);
        assert_eq!(rule.pattern.as_deref(), Some("terraform apply"));
        let rules = repo.ask_rules_list().await.unwrap();
        assert_eq!(rules.len(), 8);
        assert_eq!(rules.last().unwrap(), &rule);

        repo.ask_rule_set_enabled(&rule.key, false).await.unwrap();
        repo.ask_rule_set_enabled("push_git", false).await.unwrap();
        let rules = repo.ask_rules_list().await.unwrap();
        assert!(!rules.iter().find(|r| r.key == rule.key).unwrap().enabled);
        assert!(!rules.iter().find(|r| r.key == "push_git").unwrap().enabled);
        assert!(repo
            .ask_rule_set_enabled("custom:none", true)
            .await
            .is_err());

        repo.ask_rule_remove(&rule.key).await.unwrap();
        assert_eq!(repo.ask_rules_list().await.unwrap().len(), 7);
        assert!(repo.ask_rule_remove(&rule.key).await.is_err());
    }

    #[tokio::test]
    async fn builtin_rule_cannot_be_removed() {
        let repo = Repo::open_in_memory().await.unwrap();
        for key in BUILTIN_RULE_KEYS {
            assert!(
                matches!(
                    repo.ask_rule_remove(key).await,
                    Err(crate::CoreError::Validation { ref field, .. }) if field == "key"
                ),
                "{key} must stay"
            );
        }
        assert_eq!(repo.ask_rules_list().await.unwrap().len(), 6);
    }
}
