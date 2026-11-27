//! Reverting a sleep (spec §7.6, §7.7): every file goes back to its
//! before-copy, newest change first, as a new revision group; moved files
//! come back from the archive; notes the sleep resolved are pending again.
//! A file changed again after the sleep is not overwritten: it is listed as
//! a conflict for the owner.

use super::golive::{insert_revision, put_live, SleepRev};
use super::scratch::layout2_only;
use super::SleepState;
use crate::db::Repo;
use crate::kronbot::memory::{read_optional, Revision, RevisionSource};
use crate::kronbot::Kronbot;
use crate::memory::manifest::{read_object, sha256_hex, store_object};
use crate::paths::Dirs;
use crate::{CoreError, CoreResult};
use serde::Serialize;
use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct RevertReport {
    /// Paths put back to their before-copy (or removed, when sleep created them).
    pub restored: Vec<String>,
    /// Paths changed again after the sleep: left as they are, for the owner.
    pub conflicts: Vec<String>,
    pub revision_ids: Vec<String>,
    /// Notes set back to `pending`.
    pub notes_reopened: u64,
}

fn invalid(id: &str, message: &str) -> CoreError {
    CoreError::Validation {
        field: "consolidation_id".into(),
        message: format!("{id}: {message}"),
    }
}

impl Repo {
    /// `source = Revert`: the owner's `sleep-revert` of a finished sleep; the
    /// row becomes `reverted`. `source = TestRevert`: the runner's automatic
    /// revert while the row is still `running`; the row's state is left to
    /// the runner (`finish_consolidation(…, RevertedByTest, …)`).
    pub async fn revert_consolidation(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        consolidation_id: &str,
        source: RevisionSource,
    ) -> CoreResult<RevertReport> {
        layout2_only(bot)?;
        if !matches!(source, RevisionSource::Revert | RevisionSource::TestRevert) {
            return Err(CoreError::Validation {
                field: "source".into(),
                message: "a sleep revert is `revert` or `test_revert`".into(),
            });
        }
        let state: Option<SleepState> =
            sqlx::query_scalar("SELECT state FROM memory_consolidations WHERE id=? AND bot_id=?")
                .bind(consolidation_id)
                .bind(&bot.id)
                .fetch_optional(&self.pool)
                .await?;
        match (source, state) {
            (_, None) => return Err(invalid(consolidation_id, "no such sleep for this bot")),
            (RevisionSource::Revert, Some(SleepState::Completed)) => {}
            (RevisionSource::Revert, Some(_)) => {
                return Err(invalid(
                    consolidation_id,
                    "only a completed sleep can be reverted",
                ))
            }
            (_, Some(SleepState::Running)) => {}
            (_, Some(_)) => {
                return Err(invalid(
                    consolidation_id,
                    "a test revert needs a running sleep",
                ))
            }
        }

        let revisions: Vec<Revision> = sqlx::query_as(
            "SELECT * FROM kronbot_memory_revisions
             WHERE kronbot_id=? AND consolidation_id=? AND source='consolidation' AND purged_at IS NULL
             ORDER BY rowid DESC",
        )
        .bind(&bot.id)
        .bind(consolidation_id)
        .fetch_all(&self.pool)
        .await?;
        let root = dirs.kronbot_memory_dir(&bot.id);
        let canon = std::fs::canonicalize(&root)?;
        let snapshots = dirs.kronbot_snapshots_dir(&bot.id);
        let (author, rank) = match source {
            RevisionSource::Revert => ("owner", "owner"),
            _ => ("sleep", "bot"),
        };
        let mut report = RevertReport::default();
        let mut changed = Vec::new();
        for rev in &revisions {
            let current = read_optional(&root.join(&rev.file))?;
            let current_hash = current.as_deref().map(|t| sha256_hex(t.as_bytes()));
            if current_hash != rev.after_hash {
                report.conflicts.push(rev.file.clone());
                continue;
            }
            let before = match &rev.before_hash {
                None => None,
                Some(hash) => {
                    let path = PathBuf::from(&rev.snapshot_path);
                    let from_snapshot = if path.starts_with(&snapshots) {
                        read_optional(&path).ok().flatten()
                    } else {
                        None
                    };
                    let text = from_snapshot
                        .filter(|t| sha256_hex(t.as_bytes()) == *hash)
                        .or_else(|| read_object(dirs, &bot.id, hash).ok().flatten())
                        .filter(|t| sha256_hex(t.as_bytes()) == *hash);
                    match text {
                        Some(t) => Some(t),
                        None => {
                            report.conflicts.push(rev.file.clone());
                            continue;
                        }
                    }
                }
            };
            // What sleep wrote is kept as an object before it leaves the folder.
            if let Some(cur) = &current {
                store_object(dirs, &bot.id, cur)?;
            }
            if !put_live(&root, &canon, &rev.file, before.as_deref())? {
                report.conflicts.push(rev.file.clone());
                continue;
            }
            let trust = match source {
                RevisionSource::Revert => "owner".to_string(),
                _ => rev.source_trust.clone(),
            };
            let mut tx = self.pool.begin().await?;
            let id = insert_revision(
                &mut tx,
                dirs,
                SleepRev {
                    bot,
                    consolidation_id,
                    file: &rev.file,
                    before: current.as_deref(),
                    after: before.as_deref(),
                    source,
                    author,
                    rank,
                    trust: &trust,
                    entity_id: rev.entity_id.as_deref(),
                },
            )
            .await;
            let id = match id {
                Ok(id) => {
                    tx.commit().await?;
                    id
                }
                Err(e) => {
                    put_live(&root, &canon, &rev.file, current.as_deref())?;
                    return Err(e);
                }
            };
            report.revision_ids.push(id);
            report.restored.push(rev.file.clone());
            changed.push(rev.file.clone());
        }

        let mut tx = self.pool.begin().await?;
        report.notes_reopened = sqlx::query(
            "UPDATE memory_notes SET state='pending',resolved_by=NULL,resolved_into=NULL,resolved_at=NULL
             WHERE resolved_by=? AND state IN ('merged','dropped','conflict')",
        )
        .bind(consolidation_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if source == RevisionSource::Revert {
            sqlx::query(
                "UPDATE memory_consolidations SET state='reverted' WHERE id=? AND state='completed'",
            )
            .bind(consolidation_id)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        if !changed.is_empty() {
            self.refresh_after_change_at(dirs, bot, &changed, super::now_ms())
                .await?;
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::sleep::checks::tests::{
        bot_fixture, fact_body, note, scratch_with, sdel, seed_six, srd, sw, FxExt,
    };
    use crate::memory::sleep::checks::{check_scratch, whole_run_guards, LiveState};
    use crate::memory::sleep::scratch::NOTES_MD;
    use crate::memory::sleep::{ModelWork, SleepFigures};
    use crate::memory::{Rank, Trust};

    async fn sleep_once(f: &crate::memory::index::test_support::Fixture) -> (String, LiveState) {
        seed_six(f);
        f.file(
            "facts/ci.md",
            "fct-ci-0001",
            "fact",
            "clean",
            &fact_body(&[
                ("f-0001", "bot", "CI is fast"),
                ("f-0002", "bot", "CI is old"),
            ]),
        );
        let n1 = note(f, "n1", "CI runs on Ubuntu", Rank::Bot, Trust::Clean).await;
        let n2 = note(f, "n2", "Noise", Rank::Bot, Trust::Clean).await;
        let (c_row, s) = scratch_with(
            f,
            ModelWork {
                pending_notes: vec![n1, n2],
                over_limit: vec!["facts/ci.md".into(), "people/p1.md".into()],
                ..ModelWork::default()
            },
        )
        .await;
        let before = LiveState::read(&f.dirs, &f.bot).unwrap();
        sw(
            &s,
            "facts/ci.md",
            &format!(
                "{}- CI runs on Ubuntu\n",
                srd(&s, "facts/ci.md").replace(
                    "- (f-0002 \u{b7} since 2026-10-02 \u{b7} bot) CI is old\n",
                    ""
                )
            ),
        );
        sdel(&s, "people/p1.md");
        let notes = std::fs::read_to_string(s.dir.join(NOTES_MD)).unwrap();
        sw(
            &s,
            NOTES_MD,
            &notes
                .replace("[ ] n-1", "[x] n-1 -> fct-ci-0001")
                .replace("[ ] n-2", "[drop] n-2"),
        );
        let checked = check_scratch(&f.dirs, &f.bot, &s, &before, &Default::default()).unwrap();
        assert_eq!(whole_run_guards(&checked, &before), None);
        assert_eq!(checked.accepted.len(), 2, "{:?}", checked.rejected);
        f.repo
            .go_live(&f.dirs, &f.bot, &c_row, &checked)
            .await
            .unwrap();
        f.repo
            .finish_consolidation(&c_row.id, SleepState::Completed, &SleepFigures::default())
            .await
            .unwrap();
        assert!(!f.exists("people/p1.md"));
        (c_row.id, before)
    }

    fn knowledge(live: &LiveState) -> Vec<(String, String)> {
        live.files
            .iter()
            .filter(|(rel, _)| !rel.starts_with("archive/") && rel.as_str() != "index.md")
            .map(|(rel, f)| (rel.clone(), f.hash.clone()))
            .collect()
    }

    #[tokio::test]
    async fn revert_restores_every_file_and_pending_notes() {
        let f = bot_fixture().await;
        let (id, before) = sleep_once(&f).await;
        let report = f
            .repo
            .revert_consolidation(&f.dirs, &f.bot, &id, RevisionSource::Revert)
            .await
            .unwrap();
        assert!(report.conflicts.is_empty(), "{:?}", report.conflicts);
        let after = LiveState::read(&f.dirs, &f.bot).unwrap();
        assert_eq!(
            knowledge(&after),
            knowledge(&before),
            "every file equals its before-copy"
        );
        assert!(f.exists("people/p1.md"), "the moved file is back");
        let states: Vec<(String, String)> =
            sqlx::query_as("SELECT id,state FROM memory_notes ORDER BY id")
                .fetch_all(&f.repo.pool)
                .await
                .unwrap();
        assert_eq!(
            states,
            vec![
                ("n1".into(), "pending".into()),
                ("n2".into(), "pending".into())
            ]
        );
        assert_eq!(report.notes_reopened, 2);
        let state: String =
            sqlx::query_scalar("SELECT state FROM memory_consolidations WHERE id=?")
                .bind(&id)
                .fetch_one(&f.repo.pool)
                .await
                .unwrap();
        assert_eq!(state, "reverted");
        let reverts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM kronbot_memory_revisions WHERE source='revert' AND consolidation_id=?",
        )
        .bind(&id)
        .fetch_one(&f.repo.pool)
        .await
        .unwrap();
        assert_eq!(reverts as usize, report.restored.len());
        // A second revert is refused: the row is no longer completed.
        assert!(f
            .repo
            .revert_consolidation(&f.dirs, &f.bot, &id, RevisionSource::Revert)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn revert_lists_later_changed_file_as_conflict() {
        let f = bot_fixture().await;
        let (id, before) = sleep_once(&f).await;
        let later = f
            .read("facts/ci.md")
            .replace("CI is fast", "CI is fast (owner edit)");
        std::fs::write(f.memory_dir().join("facts/ci.md"), &later).unwrap();
        let report = f
            .repo
            .revert_consolidation(&f.dirs, &f.bot, &id, RevisionSource::Revert)
            .await
            .unwrap();
        assert_eq!(report.conflicts, vec!["facts/ci.md".to_string()]);
        assert_eq!(f.read("facts/ci.md"), later, "not overwritten");
        assert_eq!(
            LiveState::read(&f.dirs, &f.bot)
                .unwrap()
                .hash("people/p1.md"),
            before.hash("people/p1.md")
        );
    }

    #[tokio::test]
    async fn test_revert_leaves_the_row_running() {
        let f = bot_fixture().await;
        seed_six(&f);
        let (c_row, s) = scratch_with(
            &f,
            ModelWork {
                over_limit: vec!["people/p1.md".into()],
                ..ModelWork::default()
            },
        )
        .await;
        sw(
            &s,
            "people/p1.md",
            &srd(&s, "people/p1.md").replace("number 1", "one"),
        );
        let live = LiveState::read(&f.dirs, &f.bot).unwrap();
        let checked = check_scratch(&f.dirs, &f.bot, &s, &live, &Default::default()).unwrap();
        f.repo
            .go_live(&f.dirs, &f.bot, &c_row, &checked)
            .await
            .unwrap();
        let report = f
            .repo
            .revert_consolidation(&f.dirs, &f.bot, &c_row.id, RevisionSource::TestRevert)
            .await
            .unwrap();
        assert_eq!(report.restored, vec!["people/p1.md".to_string()]);
        assert!(f.read("people/p1.md").contains("number 1"));
        let state: String =
            sqlx::query_scalar("SELECT state FROM memory_consolidations WHERE id=?")
                .bind(&c_row.id)
                .fetch_one(&f.repo.pool)
                .await
                .unwrap();
        assert_eq!(state, "running");
        f.repo
            .finish_consolidation(
                &c_row.id,
                SleepState::RevertedByTest,
                &SleepFigures::default(),
            )
            .await
            .unwrap();
    }
}
