//! Own a consolidation until it finishes, and find bots due for catch-up.

use super::budget::{consecutive_failures, retry_after, WINDOW_MS};
use super::{now_ms, Consolidation, SleepFigures, SleepState, SleepTrigger};
use crate::db::Repo;
use crate::kronbot::Kronbot;
use crate::memory::{index::scope_of, limits::limit, Kind, Status};
use crate::{CoreError, CoreResult};

const HOUR_MS: i64 = 3_600_000;
const DUE_AFTER_MS: i64 = 20 * HOUR_MS;
const CLAIM_LEASE_MS: i64 = 3 * HOUR_MS;
const NOTES_SIZE_TRIGGER: i64 = 40;
const NOTE_CHARS_SIZE_TRIGGER: i64 = 6_000;
const DEFAULT_SLEEP_SLOTS: [&str; 4] = ["0 22 * * *", "30 22 * * *", "0 23 * * *", "30 23 * * *"];

fn invalid_claim(id: &str, message: &str) -> CoreError {
    CoreError::Validation {
        field: "consolidation_id".into(),
        message: format!("{id}: {message}"),
    }
}

impl Repo {
    /// Insert a single claim for an eligible bot. A competing insert leaves
    /// the existing claim alone and returns no row.
    pub async fn claim_consolidation(
        &self,
        bot_id: &str,
        trigger: SleepTrigger,
        runner_pid: u32,
    ) -> CoreResult<Option<Consolidation>> {
        if runner_pid == 0 {
            return Err(CoreError::Validation {
                field: "runner_pid".into(),
                message: "expected a process id".into(),
            });
        }
        let now = now_ms();
        let result = sqlx::query_as(
            "INSERT INTO memory_consolidations
               (id,scope,bot_id,trigger,state,started_at,runner_pid,runner_identity,lease_until)
             SELECT ?1,?2,b.id,?3,'running',?4,?5,?6,?7
             FROM kronbots b WHERE b.id = ?8 AND b.memory_layout = 2
               AND b.memory_enabled = 1 AND b.quarantined_at IS NULL AND b.deleted_at IS NULL
             ON CONFLICT(scope) WHERE state = 'running' DO NOTHING
             RETURNING *",
        )
        .bind(uuid::Uuid::now_v7().to_string())
        .bind(scope_of(bot_id))
        .bind(trigger)
        .bind(now)
        .bind(i64::from(runner_pid))
        .bind(runner_identity(runner_pid))
        .bind(now.saturating_add(CLAIM_LEASE_MS))
        .bind(bot_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(result)
    }

    pub async fn finish_consolidation(
        &self,
        id: &str,
        state: SleepState,
        figures: &SleepFigures,
    ) -> CoreResult<()> {
        if state == SleepState::Running {
            return Err(invalid_claim(id, "a finished claim needs a terminal state"));
        }
        let now = now_ms();
        let mut tx = self.pool.begin().await?;
        let bot_id: Option<String> = sqlx::query_scalar(
            "UPDATE memory_consolidations
             SET state=?2,ended_at=?3,run_id=?4,notes_in=?5,notes_resolved=?6,
                 candidates_in=?7,candidates_resolved=?8,files_changed=?9,files_rejected=?10,
                 chars_before=?11,chars_after=?12,test_score_before=?13,test_score_after=?14,
                 duration_ms=?15,tokens_in=?16,tokens_out=?17,guard_reason=?18,error=?19,
                 retry_at=?20,work_dir=?21,lease_until=NULL
             WHERE id=?1 AND state='running'
             RETURNING bot_id",
        )
        .bind(id)
        .bind(state)
        .bind(now)
        .bind(&figures.run_id)
        .bind(figures.notes_in)
        .bind(figures.notes_resolved)
        .bind(figures.candidates_in)
        .bind(figures.candidates_resolved)
        .bind(figures.files_changed)
        .bind(figures.files_rejected)
        .bind(figures.chars_before)
        .bind(figures.chars_after)
        .bind(figures.test_score_before)
        .bind(figures.test_score_after)
        .bind(figures.duration_ms)
        .bind(figures.tokens_in)
        .bind(figures.tokens_out)
        .bind(&figures.guard_reason)
        .bind(&figures.error)
        .bind(figures.retry_at)
        .bind(&figures.work_dir)
        .fetch_optional(&mut *tx)
        .await?;
        let bot_id = bot_id.ok_or_else(|| invalid_claim(id, "no running claim"))?;

        let retry_at = match state {
            SleepState::FailedModel | SleepState::RevertedByTest => {
                let failures = consecutive_failures(&mut tx, &bot_id).await?;
                if failures >= 3 {
                    sqlx::query("UPDATE kronbots SET consolidation_mode='mechanical' WHERE id=?")
                        .bind(&bot_id)
                        .execute(&mut *tx)
                        .await?;
                }
                if state == SleepState::RevertedByTest {
                    Some(now.saturating_add(WINDOW_MS))
                } else {
                    retry_after(failures, now)
                }
            }
            SleepState::Failed => Some(now.saturating_add(HOUR_MS)),
            _ => None,
        };
        if let Some(retry_at) = retry_at {
            sqlx::query("UPDATE memory_consolidations SET retry_at=MAX(coalesce(retry_at,?2),?2) WHERE id=?1")
                .bind(id)
                .bind(retry_at)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn reap_dead_consolidations(&self) -> CoreResult<u64> {
        let now = now_ms();
        let claims = sqlx::query_as::<_, (String, Option<i64>, Option<String>, Option<i64>)>(
            "SELECT id,runner_pid,runner_identity,lease_until
             FROM memory_consolidations WHERE state='running'",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut reaped = 0;
        for (id, pid, identity, lease_until) in claims {
            let status = pid
                .and_then(|pid| u32::try_from(pid).ok())
                .map_or(ProcessStatus::Unknown, |pid| {
                    process_status(pid, identity.as_deref())
                });
            let stale = match status {
                ProcessStatus::Gone => true,
                ProcessStatus::Alive => false,
                ProcessStatus::Unknown => lease_until.is_some_and(|until| now >= until),
            };
            if stale {
                reaped += sqlx::query(
                    "UPDATE memory_consolidations SET state='failed',ended_at=?2,retry_at=?2,
                         error='runner exited before finishing',lease_until=NULL
                     WHERE id=?1 AND state='running'",
                )
                .bind(id)
                .bind(now)
                .execute(&self.pool)
                .await?
                .rows_affected();
            }
        }
        Ok(reaped)
    }

    pub async fn is_due(&self, bot: &Kronbot, now: i64) -> CoreResult<Option<SleepTrigger>> {
        if bot.memory_layout != 2
            || !bot.memory_enabled
            || bot.quarantined_at.is_some()
            || bot.deleted_at.is_some()
        {
            return Ok(None);
        }

        let latest: Option<(SleepState, Option<i64>)> = sqlx::query_as(
            "SELECT state,retry_at FROM memory_consolidations
             WHERE bot_id=? ORDER BY started_at DESC,rowid DESC LIMIT 1",
        )
        .bind(&bot.id)
        .fetch_optional(&self.pool)
        .await?;
        match latest {
            Some((SleepState::Running, _)) => return Ok(None),
            Some((state, Some(retry_at))) if !state.is_good() => {
                return Ok((retry_at <= now).then_some(SleepTrigger::DueCheck));
            }
            _ => {}
        }

        let scope = scope_of(&bot.id);
        let (pending, note_chars) = self.pending_note_size(&scope).await?;
        if pending > NOTES_SIZE_TRIGGER
            || note_chars > NOTE_CHARS_SIZE_TRIGGER
            || self.has_over_limit_file(&bot.id, &scope).await?
        {
            return Ok(Some(SleepTrigger::Size));
        }

        let last_good = self.last_good_sleep(&bot.id).await?;
        let old_enough = last_good.is_none_or(|at| now.saturating_sub(at) >= DUE_AFTER_MS);
        let cutoff = last_good.unwrap_or(i64::MIN);
        let due =
            old_enough && (pending > 0 || self.has_indexed_work(&bot.id, &scope, cutoff).await?);
        Ok(due.then_some(SleepTrigger::DueCheck))
    }

    pub async fn has_model_work(&self, bot_id: &str) -> CoreResult<bool> {
        let scope = scope_of(bot_id);
        let (pending, _) = self.pending_note_size(&scope).await?;
        if pending > 0 || self.has_over_limit_file(bot_id, &scope).await? {
            return Ok(true);
        }
        let cutoff = self.last_good_sleep(bot_id).await?.unwrap_or(i64::MIN);
        self.has_indexed_work(bot_id, &scope, cutoff).await
    }

    pub async fn next_free_sleep_slot(&self) -> CoreResult<String> {
        let occupied: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT consolidation_cron FROM kronbots
             WHERE memory_layout=2 AND memory_enabled=1 AND deleted_at IS NULL",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(DEFAULT_SLEEP_SLOTS
            .into_iter()
            .find(|slot| !occupied.iter().any(|used| used == slot))
            .unwrap_or(DEFAULT_SLEEP_SLOTS[0])
            .into())
    }

    /// The state of one consolidation row; `None` when there is no row.
    pub async fn consolidation_state(&self, id: &str) -> CoreResult<Option<SleepState>> {
        Ok(
            sqlx::query_scalar("SELECT state FROM memory_consolidations WHERE id=?")
                .bind(id)
                .fetch_optional(&self.pool)
                .await?,
        )
    }

    /// One bot's sleeps, newest first (at most `limit`). Read-only.
    pub async fn list_consolidations(
        &self,
        bot_id: &str,
        limit: i64,
    ) -> CoreResult<Vec<Consolidation>> {
        Ok(sqlx::query_as(
            "SELECT * FROM memory_consolidations WHERE bot_id=?
             ORDER BY started_at DESC,rowid DESC LIMIT ?",
        )
        .bind(bot_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?)
    }

    /// One sleep row; `None` when there is no such row. Read-only.
    pub async fn get_consolidation(&self, id: &str) -> CoreResult<Option<Consolidation>> {
        Ok(
            sqlx::query_as("SELECT * FROM memory_consolidations WHERE id=?")
                .bind(id)
                .fetch_optional(&self.pool)
                .await?,
        )
    }

    async fn last_good_sleep(&self, bot_id: &str) -> CoreResult<Option<i64>> {
        Ok(sqlx::query_scalar(
            "SELECT max(ended_at) FROM memory_consolidations
             WHERE bot_id=? AND state IN ('completed','completed_mechanical')",
        )
        .bind(bot_id)
        .fetch_one(&self.pool)
        .await?)
    }

    async fn pending_note_size(&self, scope: &str) -> CoreResult<(i64, i64)> {
        Ok(sqlx::query_as(
            "SELECT count(*),coalesce(sum(length(text)),0)
             FROM memory_notes WHERE target_scope=? AND state='pending'",
        )
        .bind(scope)
        .fetch_one(&self.pool)
        .await?)
    }

    async fn has_over_limit_file(&self, bot_id: &str, scope: &str) -> CoreResult<bool> {
        let entities = self.list_entities(bot_id, None, false).await?;
        if entities.iter().any(|e| {
            matches!(e.status, Status::Active | Status::Dormant)
                && e.chars > limit(e.kind).chars as i64
        }) {
            return Ok(true);
        }
        // The post-run gate also records line limits, which the index's
        // character count cannot represent. Match the current file hash.
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT 1 FROM memory_entities e
                JOIN kronbot_memory_revisions r ON r.kronbot_id=?2 AND r.file=e.path
                  AND r.after_hash=e.content_hash
                WHERE e.scope=?1 AND e.status IN ('active','dormant')
                  AND r.over_limit=1 AND r.purged_at IS NULL
            )",
        )
        .bind(scope)
        .bind(bot_id)
        .fetch_one(&self.pool)
        .await?)
    }

    async fn has_indexed_work(&self, bot_id: &str, scope: &str, cutoff: i64) -> CoreResult<bool> {
        let changed: bool = sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT 1 FROM memory_facts f
                JOIN memory_entities e ON e.scope=f.scope AND e.id=f.entity_id
                WHERE f.scope=?1 AND f.retired_at IS NULL
                  AND (f.recorded_at>?3 OR coalesce(e.updated_at,e.created_at)>?3)
                  AND e.status IN ('active','dormant')
             ) OR EXISTS (
                SELECT 1 FROM kronbot_memory_revisions
                WHERE kronbot_id=?2 AND created_at>?3 AND \"override\"=1
                  AND trust_cleared_at IS NULL AND purged_at IS NULL
             )",
        )
        .bind(scope)
        .bind(bot_id)
        .bind(cutoff)
        .fetch_one(&self.pool)
        .await?;
        if changed {
            return Ok(true);
        }

        let counters = self.skill_counters(bot_id).await?;
        let review = self
            .list_entities(bot_id, Some(Kind::Skill), false)
            .await?
            .into_iter()
            .filter(|skill| matches!(skill.status, Status::Active | Status::Dormant))
            .filter_map(|skill| counters.skills.get(&skill.id))
            .any(|c| c.uses >= 5 && u64::from(c.good) * 5 < u64::from(c.uses) * 2);
        if review {
            return Ok(true);
        }

        // Match complete indexed skill bodies, ignoring their distinct ids.
        // Part A compares skill content more closely when assembling its batch.
        Ok(sqlx::query_scalar(
            "WITH skills AS (
                SELECT e.id,group_concat(f.heading || char(31) || f.text,char(30) ORDER BY f.rowid) AS body
                FROM memory_entities e JOIN memory_fts f ON e.scope=f.scope AND e.id=f.entity_id
                WHERE e.scope=? AND e.kind='skill' AND e.status IN ('active','dormant')
                GROUP BY e.id HAVING sum(length(trim(f.text))) > 0
             )
             SELECT EXISTS (SELECT 1 FROM skills GROUP BY body HAVING count(*) > 1)",
        )
        .bind(scope)
        .fetch_one(&self.pool)
        .await?)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProcessStatus {
    Alive,
    Gone,
    Unknown,
}

#[cfg(target_os = "linux")]
fn runner_identity(pid: u32) -> Option<String> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let start = stat.rsplit_once(") ")?.1.split_whitespace().nth(19)?;
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    Some(format!("{}:{start}", boot.trim()))
}

#[cfg(not(target_os = "linux"))]
fn runner_identity(_pid: u32) -> Option<String> {
    None
}

#[cfg(unix)]
fn process_status(pid: u32, claimed_identity: Option<&str>) -> ProcessStatus {
    let Ok(raw_pid) = libc::pid_t::try_from(pid) else {
        return ProcessStatus::Gone;
    };
    if raw_pid <= 0 {
        return ProcessStatus::Gone;
    }
    // SAFETY: signal zero only checks whether this positive PID exists.
    if unsafe { libc::kill(raw_pid, 0) } != 0 {
        return match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::ESRCH) => ProcessStatus::Gone,
            Some(libc::EPERM) => ProcessStatus::Alive,
            _ => ProcessStatus::Unknown,
        };
    }
    match (claimed_identity, runner_identity(pid)) {
        (Some(claimed), Some(current)) if claimed != current => ProcessStatus::Gone,
        _ => ProcessStatus::Alive,
    }
}

#[cfg(windows)]
fn process_status(pid: u32, _claimed_identity: Option<&str>) -> ProcessStatus {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn WaitForSingleObject(handle: *mut c_void, milliseconds: u32) -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    const SYNCHRONIZE: u32 = 0x0010_0000;
    const ERROR_INVALID_PARAMETER: i32 = 87;
    const ERROR_ACCESS_DENIED: i32 = 5;
    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_TIMEOUT: u32 = 258;
    // SAFETY: open a non-inherited handle with only the right to wait.
    let handle = unsafe { OpenProcess(SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        return match std::io::Error::last_os_error().raw_os_error() {
            Some(ERROR_INVALID_PARAMETER) => ProcessStatus::Gone,
            Some(ERROR_ACCESS_DENIED) => ProcessStatus::Alive,
            _ => ProcessStatus::Unknown,
        };
    }
    // SAFETY: a successfully opened handle is valid until it is closed here.
    let result = unsafe {
        let wait = WaitForSingleObject(handle, 0);
        CloseHandle(handle);
        wait
    };
    match result {
        WAIT_OBJECT_0 => ProcessStatus::Gone,
        WAIT_TIMEOUT => ProcessStatus::Alive,
        _ => ProcessStatus::Unknown,
    }
}

#[cfg(not(any(unix, windows)))]
fn process_status(_pid: u32, _claimed_identity: Option<&str>) -> ProcessStatus {
    ProcessStatus::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::settings::ConsolidationMode;
    use crate::memory::sleep::tests::{add_bot, setup};

    async fn finish(repo: &Repo, bot: &Kronbot, state: SleepState) -> i64 {
        let claim = repo
            .claim_consolidation(&bot.id, SleepTrigger::Schedule, std::process::id())
            .await
            .unwrap()
            .unwrap();
        repo.finish_consolidation(&claim.id, state, &SleepFigures::default())
            .await
            .unwrap();
        sqlx::query_scalar("SELECT ended_at FROM memory_consolidations WHERE id=?")
            .bind(claim.id)
            .fetch_one(&repo.pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn list_and_get_consolidations_newest_first() {
        let (_temp, repo, bot) = setup().await;
        assert!(repo
            .list_consolidations(&bot.id, 10)
            .await
            .unwrap()
            .is_empty());
        finish(&repo, &bot, SleepState::Completed).await;
        finish(&repo, &bot, SleepState::FailedModel).await;
        let list = repo.list_consolidations(&bot.id, 10).await.unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].state, SleepState::FailedModel);
        assert_eq!(repo.list_consolidations(&bot.id, 1).await.unwrap().len(), 1);
        let one = repo.get_consolidation(&list[1].id).await.unwrap().unwrap();
        assert_eq!(one.state, SleepState::Completed);
        assert!(repo.get_consolidation("nope").await.unwrap().is_none());
    }

    async fn note(repo: &Repo, bot: &Kronbot, id: i64, text: &str) {
        sqlx::query(
            "INSERT INTO memory_notes(id,target_scope,kind,text,author,rank,source_trust,origin,created_at)
             VALUES(?,?,'fact',?,'owner','owner','owner','owner',1)",
        )
        .bind(id.to_string())
        .bind(scope_of(&bot.id))
        .bind(text)
        .execute(&repo.pool)
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn consolidation_state_reads_row_or_none() {
        let (_temp, repo, bot) = setup().await;
        let claim = repo
            .claim_consolidation(&bot.id, SleepTrigger::Schedule, std::process::id())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            repo.consolidation_state(&claim.id).await.unwrap(),
            Some(SleepState::Running)
        );
        repo.finish_consolidation(&claim.id, SleepState::Held, &SleepFigures::default())
            .await
            .unwrap();
        assert_eq!(
            repo.consolidation_state(&claim.id).await.unwrap(),
            Some(SleepState::Held)
        );
        assert_eq!(repo.consolidation_state("no-such-row").await.unwrap(), None);
    }

    #[tokio::test]
    async fn second_claim_returns_none() {
        let (_temp, repo, bot) = setup().await;
        let pid = std::process::id();
        let (scheduled, manual) = tokio::join!(
            repo.claim_consolidation(&bot.id, SleepTrigger::Schedule, pid),
            repo.claim_consolidation(&bot.id, SleepTrigger::Manual, pid),
        );
        let claims = [scheduled.unwrap(), manual.unwrap()];
        assert_eq!(claims.iter().flatten().count(), 1);
        let claim = claims.into_iter().flatten().next().unwrap();
        assert_eq!(claim.state, SleepState::Running);
        assert_eq!(claim.bot_id, bot.id);
        assert_eq!(claim.invocations_used, 0);
        assert!(claim.base_hashes.is_empty());

        let figures = SleepFigures {
            notes_in: 4,
            notes_resolved: 1,
            files_changed: 2,
            test_score_after: Some(75.0),
            ..SleepFigures::default()
        };
        repo.finish_consolidation(&claim.id, SleepState::Completed, &figures)
            .await
            .unwrap();
        let row: Consolidation = sqlx::query_as("SELECT * FROM memory_consolidations WHERE id=?")
            .bind(&claim.id)
            .fetch_one(&repo.pool)
            .await
            .unwrap();
        assert_eq!(row.figures, figures);
        assert!(repo
            .finish_consolidation(&claim.id, SleepState::Failed, &figures)
            .await
            .is_err());
        assert!(repo
            .claim_consolidation(&bot.id, SleepTrigger::Manual, pid)
            .await
            .unwrap()
            .is_some());
    }

    #[cfg(any(unix, windows))]
    #[tokio::test]
    async fn dead_runner_claim_is_reaped() {
        let (_temp, repo, bot) = setup().await;
        let claim = repo
            .claim_consolidation(&bot.id, SleepTrigger::Manual, u32::MAX)
            .await
            .unwrap()
            .unwrap();
        let other = add_bot(&repo, "other").await;
        repo.claim_consolidation(&other.id, SleepTrigger::Manual, std::process::id())
            .await
            .unwrap()
            .unwrap();

        assert_eq!(repo.reap_dead_consolidations().await.unwrap(), 1);
        assert_eq!(repo.reap_dead_consolidations().await.unwrap(), 0);
        let row: Consolidation = sqlx::query_as("SELECT * FROM memory_consolidations WHERE id=?")
            .bind(&claim.id)
            .fetch_one(&repo.pool)
            .await
            .unwrap();
        assert_eq!(row.state, SleepState::Failed);
        assert_eq!(row.retry_at, row.ended_at);
        let latest = repo.is_due(&bot, row.retry_at.unwrap()).await.unwrap();
        assert_eq!(latest, Some(SleepTrigger::DueCheck));
    }

    #[tokio::test]
    async fn due_needs_20h_and_work() {
        let (_temp, repo, bot) = setup().await;
        let last = finish(&repo, &bot, SleepState::CompletedMechanical).await;
        assert_eq!(repo.is_due(&bot, last + DUE_AFTER_MS).await.unwrap(), None);
        note(&repo, &bot, 1, "A note").await;
        assert_eq!(
            repo.is_due(&bot, last + DUE_AFTER_MS - 1).await.unwrap(),
            None
        );
        assert_eq!(
            repo.is_due(&bot, last + DUE_AFTER_MS).await.unwrap(),
            Some(SleepTrigger::DueCheck)
        );
    }

    #[tokio::test]
    async fn due_when_retry_time_passed() {
        let (_temp, repo, bot) = setup().await;
        let last = finish(&repo, &bot, SleepState::FailedModel).await;
        assert_eq!(repo.is_due(&bot, last + HOUR_MS - 1).await.unwrap(), None);
        assert_eq!(
            repo.is_due(&bot, last + HOUR_MS).await.unwrap(),
            Some(SleepTrigger::DueCheck)
        );
    }

    #[tokio::test]
    async fn size_trigger_41_notes_or_more_than_6000_characters() {
        let (_temp, repo, bot) = setup().await;
        let now = finish(&repo, &bot, SleepState::CompletedMechanical).await;
        for id in 1..=40 {
            note(&repo, &bot, id, &"é".repeat(150)).await;
        }
        assert_eq!(repo.is_due(&bot, now).await.unwrap(), None);
        note(&repo, &bot, 41, "a").await;
        assert_eq!(
            repo.is_due(&bot, now).await.unwrap(),
            Some(SleepTrigger::Size)
        );
        sqlx::query("DELETE FROM memory_notes WHERE id='41'")
            .execute(&repo.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE memory_notes SET text=text || 'é' WHERE id='40'")
            .execute(&repo.pool)
            .await
            .unwrap();
        assert_eq!(
            repo.is_due(&bot, now).await.unwrap(),
            Some(SleepTrigger::Size)
        );
    }

    #[tokio::test]
    async fn size_trigger_for_a_current_over_limit_file() {
        let (_temp, repo, bot) = setup().await;
        let now = finish(&repo, &bot, SleepState::CompletedMechanical).await;
        sqlx::query(
            "INSERT INTO memory_entities(scope,id,kind,path,content_hash,chars)
             VALUES(?,'skill','skill','skills/skill.md','hash',2501)",
        )
        .bind(scope_of(&bot.id))
        .execute(&repo.pool)
        .await
        .unwrap();
        assert_eq!(
            repo.is_due(&bot, now).await.unwrap(),
            Some(SleepTrigger::Size)
        );
        sqlx::query("UPDATE memory_entities SET status='retired'")
            .execute(&repo.pool)
            .await
            .unwrap();
        assert_eq!(repo.is_due(&bot, now).await.unwrap(), None);
    }

    #[tokio::test]
    async fn digest_polish_alone_is_not_work() {
        let (_temp, repo, bot) = setup().await;
        sqlx::query(
            "INSERT INTO memory_fts(scope,entity_id,path,heading,title,aliases,text)
             VALUES(?,'digest','digests/day/2026-11-20.md','','Digest','','Polish me')",
        )
        .bind(scope_of(&bot.id))
        .execute(&repo.pool)
        .await
        .unwrap();
        assert!(!repo.has_model_work(&bot.id).await.unwrap());
        note(&repo, &bot, 1, "A pending note").await;
        assert!(repo.has_model_work(&bot.id).await.unwrap());
    }

    #[tokio::test]
    async fn due_detects_facts_with_layout_2_index_timestamps() {
        let (_temp, repo, bot) = setup().await;
        let last = finish(&repo, &bot, SleepState::CompletedMechanical).await;
        sqlx::query(
            "INSERT INTO memory_entities(scope,id,kind,path,content_hash,created_at,updated_at)
             VALUES(?1,'topic','fact','facts/topic.md','hash',?2,?2)",
        )
        .bind(scope_of(&bot.id))
        .bind(last)
        .execute(&repo.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO memory_facts(scope,id,entity_id,text_hash)
             VALUES(?,'fact','topic','text-hash')",
        )
        .bind(scope_of(&bot.id))
        .execute(&repo.pool)
        .await
        .unwrap();

        let due_check = last + DUE_AFTER_MS;
        assert_eq!(repo.is_due(&bot, due_check).await.unwrap(), None);
        sqlx::query("UPDATE memory_entities SET updated_at=? WHERE id='topic'")
            .bind(last + 1)
            .execute(&repo.pool)
            .await
            .unwrap();
        assert_eq!(
            repo.is_due(&bot, due_check).await.unwrap(),
            Some(SleepTrigger::DueCheck)
        );
    }

    #[tokio::test]
    async fn backoff_1h_4h_next_day_and_three_failures_switch_to_mechanical() {
        let (_temp, repo, bot) = setup().await;
        let delays = [HOUR_MS, 4 * HOUR_MS, WINDOW_MS];
        for (index, delay) in delays.into_iter().enumerate() {
            let ended = finish(&repo, &bot, SleepState::FailedModel).await;
            assert_eq!(
                repo.consecutive_model_failures(&bot.id).await.unwrap(),
                index as i64 + 1
            );
            assert_eq!(
                repo.failure_backoff(&bot.id, ended).await.unwrap(),
                Some(ended + delay)
            );
            let mode = repo
                .sleep_settings(&bot.id)
                .await
                .unwrap()
                .consolidation_mode;
            if index < 2 {
                assert_eq!(mode, ConsolidationMode::Full);
                finish(&repo, &bot, SleepState::CompletedMechanical).await;
            } else {
                assert_eq!(mode, ConsolidationMode::Mechanical);
            }
        }
        finish(&repo, &bot, SleepState::Completed).await;
        assert_eq!(repo.consecutive_model_failures(&bot.id).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn slots_22_2230_23_2330_then_wrap() {
        let (_temp, repo, bot) = setup().await;
        sqlx::query("UPDATE kronbots SET memory_layout=1 WHERE id=?")
            .bind(&bot.id)
            .execute(&repo.pool)
            .await
            .unwrap();
        for (i, slot) in DEFAULT_SLEEP_SLOTS.into_iter().enumerate() {
            assert_eq!(repo.next_free_sleep_slot().await.unwrap(), slot);
            let bot = add_bot(&repo, &format!("bot-{i}")).await;
            sqlx::query("UPDATE kronbots SET consolidation_cron=? WHERE id=?")
                .bind(slot)
                .bind(bot.id)
                .execute(&repo.pool)
                .await
                .unwrap();
        }
        assert_eq!(
            repo.next_free_sleep_slot().await.unwrap(),
            DEFAULT_SLEEP_SLOTS[0]
        );
    }

    #[tokio::test]
    async fn ineligible_bots_cannot_claim() {
        let (_temp, repo, bot) = setup().await;
        let pid = std::process::id();
        for (id, layout, enabled, quarantined, deleted) in [
            ("layout1", 1, true, None, None),
            ("disabled", 2, false, None, None),
            ("quarantined", 2, true, Some(1), None),
            ("deleted", 2, true, None, Some(1)),
        ] {
            let mut bot = add_bot(&repo, id).await;
            sqlx::query(
                "UPDATE kronbots SET memory_layout=?,memory_enabled=?,quarantined_at=?,deleted_at=? WHERE id=?",
            )
            .bind(layout)
            .bind(enabled)
            .bind(quarantined)
            .bind(deleted)
            .bind(id)
            .execute(&repo.pool)
            .await
            .unwrap();
            bot.memory_layout = layout;
            bot.memory_enabled = enabled;
            bot.quarantined_at = quarantined;
            bot.deleted_at = deleted;
            assert!(repo
                .claim_consolidation(id, SleepTrigger::Manual, pid)
                .await
                .unwrap()
                .is_none());
            assert!(repo.is_due(&bot, now_ms()).await.unwrap().is_none());
        }
        assert!(repo
            .claim_consolidation(&bot.id, SleepTrigger::Manual, 0)
            .await
            .is_err());
    }
}
