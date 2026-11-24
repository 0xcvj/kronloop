//! Grading by rule (spec §7.7, layer 2 step 2) and the auto-revert rule.

use super::layer1::{EvidenceState, Layer1Report};
use super::layer2::Layer2Report;
use super::questions::{Category, Question};
use crate::db::Repo;
use crate::memory::index::is_valid_id;
use serde::Serialize;

/// A `revert_score` drop of more than this many points reverts the sleep.
pub const REVERT_DROP_POINTS: f64 = 5.0;
/// Layer 2 regressions on files this sleep changed, at this total weight
/// or more, revert the sleep (one owner question, or three others).
pub const REVERT_L2_WEIGHT: i64 = 3;

/// The rule grade of one answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Grade {
    Pass,
    Fail,
    /// The rules cannot decide; the judge may (at most 6 per test).
    Undecided,
}

/// Phrases that decline an answer, in English and Dutch (lower case,
/// apostrophes straightened).
const DECLINES: [&str; 14] = [
    "i don't know",
    "i do not know",
    "don't know",
    "not in memory",
    "no information",
    "nothing in memory",
    "cannot find",
    "can't find",
    "no record",
    "weet ik niet",
    "weet het niet",
    "niet bekend",
    "geen informatie",
    "staat niet in",
];

fn normalize(answer: &str) -> String {
    answer
        .to_lowercase()
        .replace(['\u{2019}', '\u{2018}', '`'], "'")
}

/// The answer declines ("I don't know").
pub fn declined(answer: &str) -> bool {
    let a = normalize(answer);
    DECLINES.iter().any(|d| a.contains(d))
}

/// The answer names a memory id.
pub fn cites_an_id(answer: &str) -> bool {
    answer
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .any(|t| is_valid_id(t.trim_matches('-')))
}

/// Grades an answer by rule. For `abstention`: pass when it declined and
/// cited nothing. Otherwise: pass when every key term appears; fail on an
/// empty answer or a decline; undecided when only some or none of the key
/// terms appear (a paraphrase or another date format may still be right).
pub fn grade_answer(q: &Question, answer: &str) -> Grade {
    let a = answer.trim();
    if q.category == Category::Abstention {
        return if declined(a) && !cites_an_id(a) {
            Grade::Pass
        } else {
            Grade::Fail
        };
    }
    if a.is_empty() {
        return Grade::Fail;
    }
    if q.key_terms.is_empty() {
        return Grade::Undecided;
    }
    let lower = normalize(a);
    let found = q
        .key_terms
        .iter()
        .filter(|t| lower.contains(&normalize(t)))
        .count();
    if found == q.key_terms.len() {
        Grade::Pass
    } else if found == 0 && declined(a) {
        Grade::Fail
    } else {
        Grade::Undecided
    }
}

/// Why a sleep's model changes are reverted.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum RevertReason {
    /// Owner questions whose evidence was intact before sleep and is not after.
    OwnerEvidenceLost { questions: Vec<String> },
    /// The revert score dropped by more than 5 points.
    ScoreDrop { before: f64, after: f64 },
    /// Layer 2 questions that passed at their last asking now fail, on
    /// files this sleep changed.
    Layer2Regressions { questions: Vec<String>, weight: i64 },
}

impl Repo {
    /// The auto-revert rule of spec §7.7. `changed_files` are the paths
    /// (relative to `memory/`) this sleep changed. Free edits by runs are
    /// never passed here.
    pub async fn should_revert(
        &self,
        before: &Layer1Report,
        after: &Layer1Report,
        l2: Option<&Layer2Report>,
        changed_files: &[String],
    ) -> Option<RevertReason> {
        let lost: Vec<String> = after
            .owner_evidence_lost
            .iter()
            .filter(|id| {
                before
                    .items
                    .iter()
                    .any(|i| i.question_id == **id && i.state == EvidenceState::Intact)
            })
            .cloned()
            .collect();
        if !lost.is_empty() {
            return Some(RevertReason::OwnerEvidenceLost { questions: lost });
        }
        if before.revert_score - after.revert_score > REVERT_DROP_POINTS {
            return Some(RevertReason::ScoreDrop {
                before: before.revert_score,
                after: after.revert_score,
            });
        }
        if let Some(l2) = l2 {
            let hits: Vec<_> = l2
                .regressions
                .iter()
                .filter(|r| r.files.iter().any(|f| changed_files.contains(f)))
                .collect();
            let weight: i64 = hits.iter().map(|r| r.weight).sum();
            if weight >= REVERT_L2_WEIGHT {
                return Some(RevertReason::Layer2Regressions {
                    questions: hits.iter().map(|r| r.question_id.clone()).collect(),
                    weight,
                });
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::super::layer1::tests::with_owner_questions;
    use super::super::layer2::Regression;
    use super::super::questions::{NewQuestion, Origin, Phase, CURRENT_STATE};
    use super::*;
    use crate::memory::index::test_support::{fm, ms};
    use crate::memory::sleep::now_ms;

    const OLD: &str = "2026-01-01T00:00:00Z";

    fn q(category: Category, terms: &[&str]) -> Question {
        Question {
            id: "q-1".into(),
            category,
            tags: vec![],
            lang: "en".into(),
            text: "?".into(),
            answer: "!".into(),
            key_terms: terms.iter().map(|t| t.to_string()).collect(),
            evidence: vec![],
            origin: Origin::Sleep,
            weight: 1,
            split: super::super::questions::Split::Dev,
            status: "active".into(),
            seeded_kind: None,
            paraphrase_of: None,
            created_at: 0,
        }
    }

    #[test]
    fn grade_by_key_terms_and_abstention() {
        let fact = q(Category::Update, &["Telegram", "2026-11-17"]);
        assert_eq!(
            grade_answer(&fact, "No, telegram since 2026-11-17."),
            Grade::Pass
        );
        assert_eq!(grade_answer(&fact, "Telegram, recently."), Grade::Undecided);
        assert_eq!(grade_answer(&fact, "I don’t know."), Grade::Fail);
        assert_eq!(grade_answer(&fact, "  "), Grade::Fail);
        let abst = q(Category::Abstention, &[]);
        assert_eq!(grade_answer(&abst, "I don't know."), Grade::Pass);
        assert_eq!(grade_answer(&abst, "Dat weet ik niet."), Grade::Pass);
        assert_eq!(
            grade_answer(&abst, "I don't know, but see dec-telegram-first-3c1a."),
            Grade::Fail,
            "a decline that cites something is not an abstention"
        );
        assert_eq!(grade_answer(&abst, "It uses Postgres."), Grade::Fail);
    }

    #[tokio::test]
    async fn removed_owner_evidence_triggers_revert() {
        let fx = with_owner_questions().await;
        let before = fx
            .repo
            .layer1(&fx.dirs, &fx.bot, Phase::Before, None)
            .await
            .unwrap();
        // A fake sleep removes the fact the owner's CI questions depend on.
        fx.write(
            "facts/ci.md",
            &fm("fct-ci-timing-0b22", "fact", "CI timing", OLD, ""),
            "- CI runs on three platforms\n",
        );
        fx.refresh(&["facts/ci.md".into()], ms("2026-11-21T00:00:00Z"))
            .await;
        let after = fx
            .repo
            .layer1(&fx.dirs, &fx.bot, Phase::After, None)
            .await
            .unwrap();
        let reason = fx
            .repo
            .should_revert(&before, &after, None, &["facts/ci.md".into()])
            .await;
        match reason {
            Some(RevertReason::OwnerEvidenceLost { questions }) => assert_eq!(questions.len(), 2),
            other => panic!("expected owner evidence lost, got {other:?}"),
        }
        // Nothing changed: no revert.
        assert_eq!(
            fx.repo.should_revert(&before, &before, None, &[]).await,
            None
        );
    }

    #[tokio::test]
    async fn shortened_state_section_does_not_trigger_revert() {
        let fx = with_owner_questions().await;
        fx.write(
            "projects/kronloop.md",
            &fm(
                "prj-kronloop-7f3a",
                "project",
                "Kronloop",
                OLD,
                "summary: v0.7.1 shipped; memory design in review\n",
            ),
            "## State\nv0.7.1 shipped. Memory design in review. Release notes drafted.\n",
        );
        fx.refresh(&["projects/kronloop.md".into()], ms("2026-11-20T00:00:00Z"))
            .await;
        // Twenty seeded "current state" questions that need the long state text.
        for i in 0..20 {
            fx.repo
                .store_question(
                    &fx.bot.id,
                    NewQuestion {
                        category: Category::SingleFact,
                        tags: vec![],
                        lang: "en".into(),
                        text: format!("What is the current state of Kronloop ({i})?"),
                        answer: "Release notes drafted.".into(),
                        key_terms: vec!["Release notes drafted".into()],
                        evidence: vec![("prj-kronloop-7f3a".into(), String::new())],
                        origin: Origin::Seeded,
                        seeded_kind: Some(CURRENT_STATE.into()),
                        paraphrase_of: None,
                    },
                    now_ms(),
                )
                .await
                .unwrap();
        }
        let before = fx
            .repo
            .layer1(&fx.dirs, &fx.bot, Phase::Before, None)
            .await
            .unwrap();
        // Sleep rightly shortens the state section.
        fx.write(
            "projects/kronloop.md",
            &fm(
                "prj-kronloop-7f3a",
                "project",
                "Kronloop",
                OLD,
                "summary: v0.7.1 shipped\n",
            ),
            "## State\nv0.7.1 shipped.\n",
        );
        fx.refresh(&["projects/kronloop.md".into()], ms("2026-11-21T00:00:00Z"))
            .await;
        let after = fx
            .repo
            .layer1(&fx.dirs, &fx.bot, Phase::After, None)
            .await
            .unwrap();
        assert!(after.weighted_score < before.weighted_score - 5.0);
        assert_eq!(after.revert_score, before.revert_score);
        assert_eq!(
            fx.repo
                .should_revert(&before, &after, None, &["projects/kronloop.md".into()])
                .await,
            None
        );
    }

    #[tokio::test]
    async fn abstention_not_in_revert_score() {
        let fx = with_owner_questions().await;
        fx.repo.seed_questions(&fx.bot).await.unwrap();
        let r = fx
            .repo
            .layer1(&fx.dirs, &fx.bot, Phase::Before, None)
            .await
            .unwrap();
        let abst: Vec<_> = r
            .items
            .iter()
            .filter(|i| i.category == Category::Abstention)
            .collect();
        assert!(!abst.is_empty());
        assert!(abst.iter().all(|i| !i.in_revert_score));
        assert!(
            r.per_category.contains_key(&Category::Abstention),
            "still reported"
        );
        let stored: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM memory_test_results r JOIN memory_test_questions q \
             ON q.id = r.question_id WHERE r.test_run_id = ?1 AND q.category = 'abstention' \
             AND r.in_revert_score = 1",
        )
        .bind(&r.run_id)
        .fetch_one(&fx.repo.pool)
        .await
        .unwrap();
        assert_eq!(stored, 0);
    }

    #[tokio::test]
    async fn layer2_regressions_on_changed_files_weight_3() {
        let fx = with_owner_questions().await;
        let r = fx
            .repo
            .layer1(&fx.dirs, &fx.bot, Phase::Before, None)
            .await
            .unwrap();
        let mut l2 = Layer2Report {
            run_id: "x".into(),
            graded_on: "answer_only".into(),
            passed: vec![],
            failed: vec![],
            undecided: vec![],
            to_judge: vec![],
            regressions: vec![
                Regression {
                    question_id: "a".into(),
                    weight: 1,
                    files: vec!["facts/ci.md".into()],
                },
                Regression {
                    question_id: "b".into(),
                    weight: 1,
                    files: vec!["facts/ci.md".into()],
                },
            ],
        };
        let changed = vec!["facts/ci.md".to_string()];
        assert_eq!(
            fx.repo.should_revert(&r, &r, Some(&l2), &changed).await,
            None
        );
        l2.regressions.push(Regression {
            question_id: "c".into(),
            weight: 1,
            files: vec!["facts/ci.md".into()],
        });
        assert!(matches!(
            fx.repo.should_revert(&r, &r, Some(&l2), &changed).await,
            Some(RevertReason::Layer2Regressions { weight: 3, .. })
        ));
        // Not on files this sleep changed: no revert.
        assert_eq!(
            fx.repo
                .should_revert(&r, &r, Some(&l2), &["decisions/x.md".into()])
                .await,
            None
        );
    }
}
