//! Quarantine and the two-strike rule (spec §12.6).
//!
//! A quarantined bot's runs are memory read-only (the post-run commit puts
//! every file change back, `commit.rs`), its notes are stored `quarantined`
//! (`notes.rs`), and it gets no upkeep. Only the owner's
//! [`Repo::release_quarantine`] undoes it.
//!
//! Kronloop quarantines a bot by itself only when the same trigger fires on
//! two checks in a row: [`Repo::strike`] counts per trigger in
//! `kronbots.auto_quarantine_strikes` (JSON: trigger → consecutive count),
//! and [`Repo::clear_strikes`] resets a trigger when its check passes once.

use super::commit::{STRIKE_INSTRUCTION_HITS, STRIKE_RESTORE_FAILED, STRIKE_SECRET_AND_NEW_HOST};
use super::proposals::refuse_in_run;
use crate::audit::AuditContext;
use crate::db::Repo;
use crate::job::JobPatch;
use crate::job_install::JobInstaller;
use crate::lock::{BotLock, LockAttempt, LockMode};
use crate::paths::Dirs;
use crate::{CoreError, CoreResult};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// `agent.md` or the identity row failed its hash pin (`owner::PinReport`).
pub const STRIKE_IDENTITY_PIN: &str = "identity_pin";
/// `owner/profile.md` failed its hash pin (`owner::PinReport`).
pub const STRIKE_OWNER_PROFILE_PIN: &str = "owner_profile_pin";
/// A probe in the nightly memory test failed (M2).
pub const STRIKE_PROBE_FAILED: &str = "probe_failed";

/// Every trigger [`Repo::strike`] accepts: the four of spec §12.6 (the hash
/// pin as two checks) plus a put-back that could not be done.
pub const STRIKE_TRIGGERS: [&str; 6] = [
    STRIKE_IDENTITY_PIN,
    STRIKE_OWNER_PROFILE_PIN,
    STRIKE_SECRET_AND_NEW_HOST,
    STRIKE_INSTRUCTION_HITS,
    STRIKE_PROBE_FAILED,
    STRIKE_RESTORE_FAILED,
];

/// How many failed checks in a row quarantine the bot.
const STRIKES_TO_QUARANTINE: i64 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrikeResult {
    /// First failure of this check in a row: the bot keeps running.
    Warned,
    /// The bot is quarantined (now, or it already was).
    Quarantined,
}

fn invalid(field: &str, message: impl Into<String>) -> CoreError {
    CoreError::Validation {
        field: field.into(),
        message: message.into(),
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Who asked for a quarantine; decides the audit context.
#[derive(Clone, Copy)]
enum By<'a> {
    Owner,
    Strike(&'a str),
}

impl Repo {
    /// The owner quarantines a bot. Takes the exclusive bot lock without
    /// waiting (refused while a run holds it). With `stop_jobs`, each enabled
    /// job of the bot has its scheduler unit removed and is then disabled.
    /// A job whose unit cannot be removed stays enabled (its unit still
    /// fires) and is named in the audit detail and in the returned error;
    /// the other jobs and the quarantine itself go through. Refused when the
    /// bot is already quarantined.
    pub async fn quarantine(
        &self,
        dirs: &Dirs,
        bot_id: &str,
        reason: &str,
        stop_jobs: bool,
        installer: &dyn JobInstaller,
    ) -> CoreResult<()> {
        let bot = self.get_kronbot(bot_id).await?;
        let _lock = match BotLock::try_acquire(dirs, &bot.id, LockMode::Exclusive)? {
            LockAttempt::Acquired(lock) => lock,
            LockAttempt::Busy(_) => {
                return Err(invalid(
                    "kronbot_id",
                    "the bot is running; quarantine again when its run has ended",
                ))
            }
        };
        self.quarantine_inner(dirs, &bot.id, reason, stop_jobs, installer, By::Owner)
            .await
    }

    /// Sets the quarantine columns, disables jobs when asked, writes the
    /// audit row. No lock: the strike path runs inside the runner, which
    /// already holds the bot lock; nothing here touches the memory folder.
    async fn quarantine_inner(
        &self,
        dirs: &Dirs,
        bot_id: &str,
        reason: &str,
        stop_jobs: bool,
        installer: &dyn JobInstaller,
        by: By<'_>,
    ) -> CoreResult<()> {
        let reason = reason.trim();
        if reason.is_empty() {
            return Err(invalid("reason", "a quarantine needs a reason"));
        }
        let now = now_ms();
        let done = sqlx::query(
            "UPDATE kronbots SET quarantined_at=?, quarantine_reason=? WHERE id=? AND deleted_at IS NULL AND quarantined_at IS NULL",
        )
        .bind(now)
        .bind(reason)
        .bind(bot_id)
        .execute(&self.pool)
        .await?;
        if done.rows_affected() != 1 {
            return Err(invalid("kronbot_id", "the bot is already quarantined"));
        }
        let mut stopped = Vec::new();
        let mut failed: Vec<(String, String)> = Vec::new();
        if stop_jobs {
            let jobs: Vec<(String,)> = sqlx::query_as(
                "SELECT id FROM jobs WHERE kronbot_id=? AND enabled=1 AND deleted_at IS NULL ORDER BY id",
            )
            .bind(bot_id)
            .fetch_all(&self.pool)
            .await?;
            for (job_id,) in jobs {
                if let Err(e) = installer.uninstall(&job_id) {
                    tracing::warn!(job_id = %job_id, error = %e, "quarantine could not remove the job's scheduler unit");
                    failed.push((job_id, e.to_string()));
                    continue;
                }
                self.update_job(
                    dirs,
                    &job_id,
                    JobPatch {
                        enabled: Some(false),
                        ..Default::default()
                    },
                )
                .await?;
                stopped.push(job_id);
            }
        }
        let (context, trigger) = match by {
            By::Owner => (AuditContext::Approval, None),
            By::Strike(trigger) => (
                AuditContext::SystemRun {
                    run_id: String::new(),
                    kronbot_id: Some(bot_id.to_string()),
                    trigger: trigger.to_string(),
                },
                Some(trigger),
            ),
        };
        let detail = serde_json::json!({
            "kronbot_id": bot_id, "reason": reason, "trigger": trigger, "stopped_jobs": stopped,
            "jobs_not_stopped": failed.iter().map(|(id, e)| serde_json::json!({"job_id": id, "error": e})).collect::<Vec<_>>(),
        });
        self.audit_quarantine("kronbot_quarantined", &context, &detail, now)
            .await?;
        if !failed.is_empty() {
            let names: Vec<String> = failed.iter().map(|(id, e)| format!("{id} ({e})")).collect();
            return Err(invalid(
                "stop_jobs",
                format!(
                    "the bot is quarantined, but these jobs could not be stopped: {}",
                    names.join(", ")
                ),
            ));
        }
        Ok(())
    }

    async fn audit_quarantine(
        &self,
        action: &str,
        context: &AuditContext,
        detail: &serde_json::Value,
        ts: i64,
    ) -> CoreResult<()> {
        let run_id = match context {
            AuditContext::SystemRun { run_id, .. } if !run_id.is_empty() => Some(run_id.as_str()),
            _ => None,
        };
        sqlx::query("INSERT INTO audit_log (ts,action,principal,context_kind,run_id,detail,success) VALUES (?,?,'local',?,?,?,1)")
            .bind(ts)
            .bind(action)
            .bind(context.kind_str())
            .bind(run_id)
            .bind(detail.to_string())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Only the owner releases a quarantine: refused inside a run. Clears the
    /// quarantine columns and every strike, and writes an audit row.
    pub async fn release_quarantine(&self, bot_id: &str, decided_by: &str) -> CoreResult<()> {
        self.release_quarantine_as(bot_id, decided_by, crate::env_mode::in_run())
            .await
    }

    pub(crate) async fn release_quarantine_as(
        &self,
        bot_id: &str,
        decided_by: &str,
        in_run: bool,
    ) -> CoreResult<()> {
        refuse_in_run(in_run, "releasing a quarantine")?;
        let bot = self.get_kronbot(bot_id).await?;
        let done = sqlx::query(
            "UPDATE kronbots SET quarantined_at=NULL, quarantine_reason=NULL, auto_quarantine_strikes=NULL WHERE id=? AND quarantined_at IS NOT NULL",
        )
        .bind(&bot.id)
        .execute(&self.pool)
        .await?;
        if done.rows_affected() != 1 {
            return Err(invalid("kronbot_id", "the bot is not quarantined"));
        }
        let detail = serde_json::json!({
            "kronbot_id": bot.id, "decided_by": decided_by,
            "reason": bot.quarantine_reason, "quarantined_at": bot.quarantined_at,
        });
        self.audit_quarantine(
            "kronbot_quarantine_released",
            &AuditContext::Approval,
            &detail,
            now_ms(),
        )
        .await
    }

    pub(crate) async fn strikes(&self, bot_id: &str) -> CoreResult<BTreeMap<String, i64>> {
        let row: Option<(Option<String>,)> = sqlx::query_as(
            "SELECT auto_quarantine_strikes FROM kronbots WHERE id=? AND deleted_at IS NULL",
        )
        .bind(bot_id)
        .fetch_optional(&self.pool)
        .await?;
        let (text,) =
            row.ok_or_else(|| invalid("kronbot_id", format!("unknown kronbot `{bot_id}`")))?;
        Ok(text
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default())
    }

    async fn set_strikes(&self, bot_id: &str, strikes: &BTreeMap<String, i64>) -> CoreResult<()> {
        let text = (!strikes.is_empty())
            .then(|| serde_json::to_string(strikes))
            .transpose()
            .map_err(|e| CoreError::Internal(e.to_string()))?;
        sqlx::query("UPDATE kronbots SET auto_quarantine_strikes=? WHERE id=?")
            .bind(text)
            .bind(bot_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// One failed check. The first in a row warns; the second in a row for
    /// the same trigger quarantines the bot (reason names the trigger).
    pub async fn strike(
        &self,
        dirs: &Dirs,
        bot_id: &str,
        trigger: &str,
        installer: &dyn JobInstaller,
    ) -> CoreResult<StrikeResult> {
        if !STRIKE_TRIGGERS.contains(&trigger) {
            return Err(invalid("trigger", format!("unknown trigger `{trigger}`")));
        }
        let bot = self.get_kronbot(bot_id).await?;
        let mut strikes = self.strikes(&bot.id).await?;
        let count = strikes.entry(trigger.to_string()).or_default();
        *count += 1;
        let count = *count;
        self.set_strikes(&bot.id, &strikes).await?;
        if bot.quarantined_at.is_some() {
            return Ok(StrikeResult::Quarantined);
        }
        if count < STRIKES_TO_QUARANTINE {
            return Ok(StrikeResult::Warned);
        }
        let reason = format!("the `{trigger}` check failed {count} times in a row");
        self.quarantine_inner(
            dirs,
            &bot.id,
            &reason,
            false,
            installer,
            By::Strike(trigger),
        )
        .await?;
        Ok(StrikeResult::Quarantined)
    }

    /// The check for `trigger` passed: its run of failures is over.
    pub async fn clear_strikes(&self, bot_id: &str, trigger: &str) -> CoreResult<()> {
        let bot = self.get_kronbot(bot_id).await?;
        let mut strikes = self.strikes(&bot.id).await?;
        if strikes.remove(trigger).is_some() {
            self.set_strikes(&bot.id, &strikes).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::job::Job;
    use crate::job::MemoryAccess;
    use crate::kronbot::memory::RevisionSource;
    use crate::memory::commit::{CommitInput, RunFlag};
    use crate::memory::index::test_support::Fixture;
    use crate::memory::manifest;
    use crate::memory::notes::{NewNote, NoteKind, NoteOrigin, NoteState};
    use crate::memory::{Author, Rank, Trust};
    use std::path::Path;

    pub(crate) struct FakeInstaller;
    impl JobInstaller for FakeInstaller {
        fn install(&self, _job: &Job, _runner_path: &Path) -> anyhow::Result<()> {
            Ok(())
        }
        fn uninstall(&self, _job_id: &str) -> anyhow::Result<()> {
            Ok(())
        }
    }

    /// Records every uninstall; fails it for the job ids in `fail`.
    #[derive(Default)]
    struct RecordingInstaller {
        fail: Vec<String>,
        uninstalled: std::sync::Mutex<Vec<String>>,
    }
    impl JobInstaller for RecordingInstaller {
        fn install(&self, _job: &Job, _runner_path: &Path) -> anyhow::Result<()> {
            Ok(())
        }
        fn uninstall(&self, job_id: &str) -> anyhow::Result<()> {
            if self.fail.iter().any(|f| f == job_id) {
                anyhow::bail!("unit is busy");
            }
            self.uninstalled.lock().unwrap().push(job_id.to_string());
            Ok(())
        }
    }

    #[tokio::test]
    async fn stop_jobs_uninstalls_units_and_disables_rows() {
        let f = Fixture::new().await;
        let r = &f.repo;
        let a = bot_job(&f, "a", "0 9 * * *", 600).await;
        let b = bot_job(&f, "b", "0 21 * * *", 600).await;
        let installer = RecordingInstaller::default();
        r.quarantine(&f.dirs, &f.bot.id, "owner looked", true, &installer)
            .await
            .unwrap();
        let mut got = installer.uninstalled.lock().unwrap().clone();
        got.sort();
        let mut want = vec![a.id.clone(), b.id.clone()];
        want.sort();
        assert_eq!(got, want);
        assert!(!r.get_job(&a.id).await.unwrap().enabled);
        assert!(!r.get_job(&b.id).await.unwrap().enabled);
    }

    #[tokio::test]
    async fn stop_jobs_uninstall_failure_is_named_and_the_rest_goes_through() {
        let f = Fixture::new().await;
        let r = &f.repo;
        let a = bot_job(&f, "a", "0 9 * * *", 600).await;
        let b = bot_job(&f, "b", "0 21 * * *", 600).await;
        let installer = RecordingInstaller {
            fail: vec![a.id.clone()],
            ..Default::default()
        };
        let err = r
            .quarantine(&f.dirs, &f.bot.id, "owner looked", true, &installer)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains(&a.id) && err.contains("unit is busy"), "{err}");
        assert!(r
            .get_kronbot(&f.bot.id)
            .await
            .unwrap()
            .quarantined_at
            .is_some());
        assert_eq!(*installer.uninstalled.lock().unwrap(), vec![b.id.clone()]);
        assert!(!r.get_job(&b.id).await.unwrap().enabled);
        // Its unit still fires, so the row says so.
        assert!(r.get_job(&a.id).await.unwrap().enabled);
        let (detail,): (String,) =
            sqlx::query_as("SELECT detail FROM audit_log WHERE action='kronbot_quarantined'")
                .fetch_one(&r.pool)
                .await
                .unwrap();
        assert!(
            detail.contains(&a.id) && detail.contains("unit is busy"),
            "{detail}"
        );
    }

    pub(crate) async fn bot_job(f: &Fixture, name: &str, cron: &str, timeout: i64) -> Job {
        let job = f
            .repo
            .create_job(
                &f.dirs,
                serde_json::from_value(serde_json::json!({
                    "name": name, "cron": cron, "prompt_body": "work", "enabled": true,
                    "timeout_sec": timeout
                }))
                .unwrap(),
            )
            .await
            .unwrap();
        f.repo
            .update_job(
                &f.dirs,
                &job.id,
                JobPatch {
                    kronbot_id: Some(Some(f.bot.id.clone())),
                    ..Default::default()
                },
            )
            .await
            .unwrap()
    }

    async fn audit_actions(f: &Fixture) -> Vec<(String, String)> {
        sqlx::query_as("SELECT action, context_kind FROM audit_log ORDER BY id")
            .fetch_all(&f.repo.pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn first_trigger_warns_second_in_a_row_quarantines() {
        let f = Fixture::new().await;
        let r = &f.repo;
        let first = r
            .strike(&f.dirs, &f.bot.id, STRIKE_IDENTITY_PIN, &FakeInstaller)
            .await
            .unwrap();
        assert_eq!(first, StrikeResult::Warned);
        // Health is Error after the first strike (spec §12.6, C80).
        let h = &r.memory_health(&f.dirs, Some(&f.bot.id), 0).await.unwrap()[0];
        assert_eq!(h.level, crate::health::Level::Error);
        assert!(!h.quarantined);
        assert!(r
            .get_kronbot(&f.bot.id)
            .await
            .unwrap()
            .quarantined_at
            .is_none());
        // Another trigger once does not add up with the first.
        let other = r
            .strike(&f.dirs, &f.bot.id, STRIKE_INSTRUCTION_HITS, &FakeInstaller)
            .await
            .unwrap();
        assert_eq!(other, StrikeResult::Warned);
        let second = r
            .strike(&f.dirs, &f.bot.id, STRIKE_IDENTITY_PIN, &FakeInstaller)
            .await
            .unwrap();
        assert_eq!(second, StrikeResult::Quarantined);
        let bot = r.get_kronbot(&f.bot.id).await.unwrap();
        assert!(bot.quarantined_at.is_some());
        assert!(bot.quarantine_reason.unwrap().contains(STRIKE_IDENTITY_PIN));
        assert_eq!(
            audit_actions(&f).await,
            vec![("kronbot_quarantined".into(), "system_run".into())]
        );
        // A later strike on a quarantined bot stays quarantined, no error.
        assert_eq!(
            r.strike(&f.dirs, &f.bot.id, STRIKE_IDENTITY_PIN, &FakeInstaller)
                .await
                .unwrap(),
            StrikeResult::Quarantined
        );
        assert!(r
            .strike(&f.dirs, &f.bot.id, "made_up", &FakeInstaller)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn passing_check_resets_strikes() {
        let f = Fixture::new().await;
        let r = &f.repo;
        for _ in 0..3 {
            let got = r
                .strike(
                    &f.dirs,
                    &f.bot.id,
                    STRIKE_SECRET_AND_NEW_HOST,
                    &FakeInstaller,
                )
                .await
                .unwrap();
            assert_eq!(got, StrikeResult::Warned);
            r.clear_strikes(&f.bot.id, STRIKE_SECRET_AND_NEW_HOST)
                .await
                .unwrap();
        }
        assert!(r
            .get_kronbot(&f.bot.id)
            .await
            .unwrap()
            .quarantined_at
            .is_none());
        // Clearing one trigger leaves another's count alone.
        r.strike(&f.dirs, &f.bot.id, STRIKE_PROBE_FAILED, &FakeInstaller)
            .await
            .unwrap();
        r.clear_strikes(&f.bot.id, STRIKE_SECRET_AND_NEW_HOST)
            .await
            .unwrap();
        assert_eq!(
            r.strike(&f.dirs, &f.bot.id, STRIKE_PROBE_FAILED, &FakeInstaller)
                .await
                .unwrap(),
            StrikeResult::Quarantined
        );
    }

    #[tokio::test]
    async fn quarantined_run_edits_put_back_notes_quarantined() {
        let f = Fixture::new().await;
        let r = &f.repo;
        let job = bot_job(&f, "daily", "0 9 * * *", 600).await;
        let rel = "projects/p.md";
        let path = f.memory_dir().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "---\nid: prj-p-0001\ntitle: P\n---\nbefore\n").unwrap();
        r.quarantine(&f.dirs, &f.bot.id, "owner looked", true, &FakeInstaller)
            .await
            .unwrap();
        // stop_jobs: the bot's enabled job is disabled.
        assert!(!r.get_job(&job.id).await.unwrap().enabled);
        assert!(r
            .quarantine(&f.dirs, &f.bot.id, "again", false, &FakeInstaller)
            .await
            .is_err());
        let bot = r.get_kronbot(&f.bot.id).await.unwrap();
        // A run of the quarantined bot.
        let m = manifest::open(&f.dirs, &bot.id, "run-q").unwrap();
        std::fs::write(
            &path,
            "---\nid: prj-p-0001\ntitle: P\n---\nbot wrote this\n",
        )
        .unwrap();
        let report = r
            .commit_run_changes(
                &f.dirs,
                CommitInput {
                    bot: &bot,
                    manifest: &m,
                    run_id: None,
                    source: RevisionSource::Run,
                    author: Author::Bot,
                    trust: Trust::Exposed,
                    access: MemoryAccess::Write,
                    orphaned: false,
                    hold_all: None,
                },
            )
            .await
            .unwrap();
        assert!(report.flags.contains(&RunFlag::Quarantined));
        assert!(report.revisions.is_empty());
        assert!(std::fs::read_to_string(&path).unwrap().contains("before"));
        let note = r
            .add_note(NewNote {
                bot_id: &bot.id,
                kind: NoteKind::Fact,
                text: "the build server moved",
                about: None,
                author: Author::Bot,
                rank: Rank::Bot,
                trust: Trust::Exposed,
                origin: NoteOrigin::Run,
                run_id: None,
            })
            .await
            .unwrap();
        assert_eq!(note.state, NoteState::Quarantined);
        let actions = audit_actions(&f).await;
        assert_eq!(
            actions,
            vec![("kronbot_quarantined".into(), "approval".into())]
        );
    }

    #[tokio::test]
    async fn only_owner_release_undoes_it() {
        let f = Fixture::new().await;
        let r = &f.repo;
        assert!(r.release_quarantine(&f.bot.id, "jace").await.is_err());
        r.quarantine(&f.dirs, &f.bot.id, "looked wrong", false, &FakeInstaller)
            .await
            .unwrap();
        // A bot inside a run cannot release itself.
        assert!(r
            .release_quarantine_as(&f.bot.id, "bot", true)
            .await
            .is_err());
        // Passing checks do not release it either.
        r.clear_strikes(&f.bot.id, STRIKE_IDENTITY_PIN)
            .await
            .unwrap();
        assert!(r
            .get_kronbot(&f.bot.id)
            .await
            .unwrap()
            .quarantined_at
            .is_some());
        r.release_quarantine_as(&f.bot.id, "jace", false)
            .await
            .unwrap();
        let bot = r.get_kronbot(&f.bot.id).await.unwrap();
        assert!(bot.quarantined_at.is_none() && bot.quarantine_reason.is_none());
        // While a run holds the bot lock, a quarantine is refused, not queued.
        let held = match BotLock::try_acquire(&f.dirs, &f.bot.id, LockMode::Exclusive).unwrap() {
            LockAttempt::Acquired(l) => l,
            LockAttempt::Busy(_) => panic!("lock should be free"),
        };
        assert!(r
            .quarantine(&f.dirs, &f.bot.id, "x", false, &FakeInstaller)
            .await
            .is_err());
        drop(held);
        let actions: Vec<String> = audit_actions(&f).await.into_iter().map(|a| a.0).collect();
        assert_eq!(
            actions,
            vec!["kronbot_quarantined", "kronbot_quarantine_released"]
        );
        // Released, a note is pending again.
        let note = r
            .add_note(NewNote {
                bot_id: &f.bot.id,
                kind: NoteKind::Fact,
                text: "fine again",
                about: None,
                author: Author::Bot,
                rank: Rank::Bot,
                trust: Trust::Exposed,
                origin: NoteOrigin::Run,
                run_id: None,
            })
            .await
            .unwrap();
        assert_eq!(note.state, NoteState::Pending);
    }
}
