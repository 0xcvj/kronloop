//! Layer 1 (spec §7.7): can the evidence be reached? Rust only, every
//! active question, before and after sleep's changes. Test reads write no
//! use events (spec §5.4).

use super::questions::{
    ensure_layout2, entity_text, read_nofollow_capped, replaced, terms_in, Category, Origin, Phase,
    Question,
};
use crate::db::Repo;
use crate::errors::CoreResult;
use crate::kronbot::Kronbot;
use crate::memory::index::Entity;
use crate::memory::prime::PRIMED_CAP;
use crate::memory::sleep::now_ms;
use crate::memory::Status;
use crate::paths::Dirs;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// FTS recall is measured in the top this many hits.
pub const FTS_TOP: usize = 5;

/// What layer 1 found for one question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum EvidenceState {
    /// The required files exist, are not retired, and hold the key terms.
    Intact,
    /// A required file is gone, retired without replacement, or lost a key term.
    Lost,
    /// A required file was superseded or retired with a replacement: the
    /// question is stale, which is not a failure (spec §7.7).
    Stale,
    /// Nothing to reach (`abstention`).
    NoEvidence,
}

/// One question's layer 1 result.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Layer1Item {
    pub question_id: String,
    pub category: Category,
    pub origin: Origin,
    pub weight: i64,
    pub state: EvidenceState,
    /// Counted as passed in the scores.
    pub pass: bool,
    pub in_revert_score: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Layer1Report {
    /// The `memory_test_runs` row.
    pub run_id: String,
    /// 0–100 over every scored question, owner questions weighing 3.
    pub weighted_score: f64,
    /// 0–100 over evidence-bearing questions only: no `abstention`, no
    /// seeded "current state" question.
    pub revert_score: f64,
    /// Per category: (passed, total).
    pub per_category: BTreeMap<Category, (i64, i64)>,
    /// 0–1 fractions over the evidence-bearing questions that are not stale.
    pub evidence_intact: f64,
    pub on_read_path: f64,
    pub priming_recall: f64,
    pub fts_recall_at_5: f64,
    /// Owner questions whose evidence is not intact in this run.
    pub owner_evidence_lost: Vec<String>,
    /// Questions skipped as stale.
    pub stale: Vec<String>,
    pub items: Vec<Layer1Item>,
}

fn fraction(found: usize, wanted: usize) -> f64 {
    if wanted == 0 {
        1.0
    } else {
        found as f64 / wanted as f64
    }
}

fn mean(xs: &[f64]) -> f64 {
    if xs.is_empty() {
        1.0
    } else {
        xs.iter().sum::<f64>() / xs.len() as f64
    }
}

fn score(items: &[&Layer1Item]) -> f64 {
    let total: i64 = items.iter().map(|i| i.weight).sum();
    if total == 0 {
        return 100.0;
    }
    let passed: i64 = items.iter().filter(|i| i.pass).map(|i| i.weight).sum();
    100.0 * passed as f64 / total as f64
}

/// The evidence state of `q` against the entities and their files.
pub(crate) fn evidence_state(
    memory_dir: &std::path::Path,
    entities: &[Entity],
    q: &Question,
) -> EvidenceState {
    if q.evidence.is_empty() {
        return EvidenceState::NoEvidence;
    }
    let mut text = String::new();
    let mut lost = false;
    for (id, _) in &q.evidence {
        let Some(e) = entities.iter().find(|e| e.id == *id) else {
            lost = true;
            continue;
        };
        if replaced(entities, e) {
            return EvidenceState::Stale;
        }
        if matches!(e.status, Status::Retired | Status::Archived) {
            lost = true;
            continue;
        }
        match entity_text(memory_dir, e) {
            Some(t) => {
                text.push_str(&t);
                text.push('\n');
            }
            None => lost = true,
        }
    }
    if lost || !terms_in(&text, &q.key_terms) {
        EvidenceState::Lost
    } else {
        EvidenceState::Intact
    }
}

impl Repo {
    /// Runs layer 1 over every active question of the bot and stores one
    /// `memory_test_runs` row with its `memory_test_results` rows. Reads the
    /// memory folder, the index and the FTS table; records no use event.
    pub async fn layer1(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        phase: Phase,
        consolidation_id: Option<&str>,
    ) -> CoreResult<Layer1Report> {
        ensure_layout2(bot)?;
        let started = now_ms();
        let memory_dir = dirs.kronbot_memory_dir(&bot.id);
        let entities = self.list_entities(&bot.id, None, true).await?;
        let index_text = read_nofollow_capped(&memory_dir, "index.md").unwrap_or_default();
        let questions = self.list_test_questions(&bot.id, Some("active")).await?;

        let mut items = Vec::new();
        let (mut intact, mut evidence_bearing) = (0usize, 0usize);
        let (mut read_path, mut priming, mut fts) = (Vec::new(), Vec::new(), Vec::new());
        for q in &questions {
            let state = evidence_state(&memory_dir, &entities, q);
            if matches!(state, EvidenceState::Intact | EvidenceState::Lost) {
                evidence_bearing += 1;
                if state == EvidenceState::Intact {
                    intact += 1;
                }
                let ids = q.evidence_ids();
                let primed: BTreeSet<String> = self
                    .prime(dirs, bot, None, &q.text, PRIMED_CAP)
                    .await?
                    .into_iter()
                    .map(|p| p.entity_id)
                    .collect();
                let found: BTreeSet<String> = self
                    .fts_search(&bot.id, &q.text, &[], FTS_TOP)
                    .await?
                    .into_iter()
                    .map(|h| h.entity_id)
                    .collect();
                let on_index = |id: &String| {
                    index_text.lines().any(|l| {
                        l.strip_prefix("- ")
                            .is_some_and(|r| r.split(' ').next() == Some(id))
                    })
                };
                read_path.push(fraction(
                    ids.iter()
                        .filter(|id| on_index(id) || primed.contains(*id))
                        .count(),
                    ids.len(),
                ));
                priming.push(fraction(
                    ids.iter().filter(|id| primed.contains(*id)).count(),
                    ids.len(),
                ));
                fts.push(fraction(
                    ids.iter().filter(|id| found.contains(*id)).count(),
                    ids.len(),
                ));
            }
            items.push(Layer1Item {
                question_id: q.id.clone(),
                category: q.category,
                origin: q.origin,
                weight: q.weight,
                state,
                pass: matches!(state, EvidenceState::Intact | EvidenceState::NoEvidence),
                in_revert_score: q.in_revert_score() && state != EvidenceState::Stale,
            });
        }

        let scored: Vec<&Layer1Item> = items
            .iter()
            .filter(|i| i.state != EvidenceState::Stale)
            .collect();
        let revert: Vec<&Layer1Item> = scored
            .iter()
            .copied()
            .filter(|i| i.in_revert_score)
            .collect();
        let mut per_category: BTreeMap<Category, (i64, i64)> = BTreeMap::new();
        for i in &scored {
            let e = per_category.entry(i.category).or_default();
            e.0 += i64::from(i.pass);
            e.1 += 1;
        }
        let report = Layer1Report {
            run_id: uuid::Uuid::now_v7().to_string(),
            weighted_score: score(&scored),
            revert_score: score(&revert),
            per_category,
            evidence_intact: fraction(intact, evidence_bearing),
            on_read_path: mean(&read_path),
            priming_recall: mean(&priming),
            fts_recall_at_5: mean(&fts),
            owner_evidence_lost: items
                .iter()
                .filter(|i| i.origin == Origin::Owner && i.state == EvidenceState::Lost)
                .map(|i| i.question_id.clone())
                .collect(),
            stale: items
                .iter()
                .filter(|i| i.state == EvidenceState::Stale)
                .map(|i| i.question_id.clone())
                .collect(),
            items,
        };
        self.store_layer1(bot, phase, consolidation_id, &report, started)
            .await?;
        Ok(report)
    }

    async fn store_layer1(
        &self,
        bot: &Kronbot,
        phase: Phase,
        consolidation_id: Option<&str>,
        r: &Layer1Report,
        started: i64,
    ) -> CoreResult<()> {
        let per_category: BTreeMap<&str, (i64, i64)> = r
            .per_category
            .iter()
            .map(|(c, v)| (c.as_str(), *v))
            .collect();
        let now = now_ms();
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO memory_test_runs(id, bot_id, consolidation_id, phase, per_category, \
               weighted_score, revert_score, evidence_intact, on_read_path, priming_recall, \
               fts_recall_at_5, duration_ms, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        )
        .bind(&r.run_id)
        .bind(&bot.id)
        .bind(consolidation_id)
        .bind(phase.as_str())
        .bind(serde_json::to_string(&per_category).unwrap_or_else(|_| "{}".into()))
        .bind(r.weighted_score)
        .bind(r.revert_score)
        .bind(r.evidence_intact)
        .bind(r.on_read_path)
        .bind(r.priming_recall)
        .bind(r.fts_recall_at_5)
        .bind((now - started).max(0))
        .bind(now)
        .execute(&mut *tx)
        .await?;
        for i in &r.items {
            let (pass, hit) = match i.state {
                EvidenceState::Stale => (None, None),
                EvidenceState::NoEvidence => (Some(true), None),
                EvidenceState::Intact => (Some(true), Some(true)),
                EvidenceState::Lost => (Some(false), Some(false)),
            };
            sqlx::query(
                "INSERT INTO memory_test_results(test_run_id, question_id, layer, pass, \
                   evidence_hit, graded_on, grader, in_revert_score, attributable) \
                 VALUES (?1, ?2, 1, ?3, ?4, 'evidence_and_answer', 'rule', ?5, 0)",
            )
            .bind(&r.run_id)
            .bind(&i.question_id)
            .bind(pass)
            .bind(hit)
            .bind(i.in_revert_score)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::import::tests::{fixture_text, memory};
    #[cfg(unix)]
    use super::super::questions::entity_text;
    use super::*;
    use crate::memory::index::test_support::{fm, ms, Fixture};

    const OLD: &str = "2026-01-01T00:00:00Z";

    /// The memory fixture with the owner questions of `good.md` imported.
    pub(crate) async fn with_owner_questions() -> Fixture {
        let fx = memory().await;
        let path = fx.dirs.owner_dir().join("good.md");
        std::fs::create_dir_all(fx.dirs.owner_dir()).unwrap();
        std::fs::write(&path, fixture_text("good.md")).unwrap();
        fx.repo
            .import_questions(&fx.dirs, &fx.bot, &path, false)
            .await
            .unwrap();
        fx
    }

    async fn count(fx: &Fixture, table: &str) -> i64 {
        sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(&fx.repo.pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn test_reads_add_no_use_events() {
        let fx = with_owner_questions().await;
        fx.repo.seed_questions(&fx.bot).await.unwrap();
        let uses = count(&fx, "memory_use_events").await;
        let refs = count(&fx, "context_references").await;
        let scores: Vec<(String, f64, Option<i64>)> =
            sqlx::query_as("SELECT id, score, last_used_at FROM memory_entities ORDER BY id")
                .fetch_all(&fx.repo.pool)
                .await
                .unwrap();
        fx.repo
            .layer1(&fx.dirs, &fx.bot, Phase::Before, None)
            .await
            .unwrap();
        fx.repo
            .layer1(&fx.dirs, &fx.bot, Phase::After, None)
            .await
            .unwrap();
        assert_eq!(count(&fx, "memory_use_events").await, uses);
        assert_eq!(count(&fx, "context_references").await, refs);
        let after: Vec<(String, f64, Option<i64>)> =
            sqlx::query_as("SELECT id, score, last_used_at FROM memory_entities ORDER BY id")
                .fetch_all(&fx.repo.pool)
                .await
                .unwrap();
        assert_eq!(scores, after);
    }

    #[tokio::test]
    async fn layer1_metrics_on_fixture() {
        let fx = with_owner_questions().await;
        let r = fx
            .repo
            .layer1(&fx.dirs, &fx.bot, Phase::Before, None)
            .await
            .unwrap();
        assert_eq!(r.items.len(), 3);
        assert_eq!(r.weighted_score, 100.0);
        assert_eq!(r.revert_score, 100.0);
        assert_eq!(r.evidence_intact, 1.0);
        assert_eq!(r.on_read_path, 1.0, "both files are on index.md");
        // Priming primes decisions found by FTS; a fact topic only by pin or id.
        let fact_qs = 2.0;
        assert!(r.priming_recall <= (3.0 - fact_qs) / 3.0 + 1e-9, "{r:?}");
        // FTS finds every cited file in the top 5 (CI and macOS match in both languages).
        assert_eq!(r.fts_recall_at_5, 1.0, "{r:?}");
        assert_eq!(r.per_category[&Category::SingleFact], (2, 2));
        assert_eq!(r.per_category[&Category::Update], (1, 1));
        assert!(r.owner_evidence_lost.is_empty());

        // The fact loses its number: both CI questions lose their evidence.
        fx.write(
            "facts/ci.md",
            &fm("fct-ci-timing-0b22", "fact", "CI timing", OLD, ""),
            "- CI on macOS is slow\n",
        );
        fx.refresh(&["facts/ci.md".into()], ms("2026-11-21T00:00:00Z"))
            .await;
        let r = fx
            .repo
            .layer1(&fx.dirs, &fx.bot, Phase::After, None)
            .await
            .unwrap();
        assert_eq!(r.per_category[&Category::SingleFact], (0, 2));
        assert_eq!(r.owner_evidence_lost.len(), 2);
        assert!((r.evidence_intact - 1.0 / 3.0).abs() < 1e-9);
        // Three owner questions of weight 3, one passes.
        assert!((r.weighted_score - 100.0 / 3.0).abs() < 1e-9);

        // Stored: one run row per call, one result row per question.
        let runs: Vec<(String, f64)> = sqlx::query_as(
            "SELECT phase, weighted_score FROM memory_test_runs ORDER BY created_at, id",
        )
        .fetch_all(&fx.repo.pool)
        .await
        .unwrap();
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[1].0, "after");
        let results: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM memory_test_results WHERE test_run_id = ?1 AND layer = 1 AND pass = 0",
        )
        .bind(&r.run_id)
        .fetch_one(&fx.repo.pool)
        .await
        .unwrap();
        assert_eq!(results, 2);
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn entity_text_refuses_symlinked_file() {
        let fx = with_owner_questions().await;
        let ci = fx
            .repo
            .get_entity(&fx.bot.id, "fct-ci-timing-0b22")
            .await
            .unwrap()
            .unwrap();
        assert!(entity_text(&fx.memory_dir(), &ci).is_some());
        // The cited file is swapped for a link to a file outside memory that
        // carries the same id and the key terms.
        let outside = fx.dirs.data.join("outside.md");
        std::fs::write(
            &outside,
            format!(
                "{}- CI on macOS takes 40 minutes\n",
                fm("fct-ci-timing-0b22", "fact", "CI timing", OLD, "")
            ),
        )
        .unwrap();
        let path = fx.memory_dir().join("facts/ci.md");
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&outside, &path).unwrap();
        assert_eq!(entity_text(&fx.memory_dir(), &ci), None);
        let r = fx
            .repo
            .layer1(&fx.dirs, &fx.bot, Phase::After, None)
            .await
            .unwrap();
        assert_eq!(
            r.owner_evidence_lost.len(),
            2,
            "evidence is not intact: {r:?}"
        );
        // An oversized file is refused the same way.
        std::fs::remove_file(&path).unwrap();
        std::fs::write(
            &path,
            format!(
                "{}- CI on macOS takes 40 minutes\n{}",
                fm("fct-ci-timing-0b22", "fact", "CI timing", OLD, ""),
                "x".repeat(300 * 1024)
            ),
        )
        .unwrap();
        assert_eq!(entity_text(&fx.memory_dir(), &ci), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn layer1_ignores_symlinked_index() {
        let fx = with_owner_questions().await;
        let index = fx.memory_dir().join("index.md");
        let real = std::fs::read_to_string(&index).unwrap();
        let outside = fx.dirs.data.join("outside-index.md");
        std::fs::write(&outside, real).unwrap();
        std::fs::remove_file(&index).unwrap();
        std::os::unix::fs::symlink(&outside, &index).unwrap();
        // Make the files unprimable and unfindable, so only index.md could
        // put them on the read path.
        for q in fx.repo.list_test_questions(&fx.bot.id, None).await.unwrap() {
            sqlx::query("UPDATE memory_test_questions SET text = 'zzz' WHERE id = ?1")
                .bind(&q.id)
                .execute(&fx.repo.pool)
                .await
                .unwrap();
        }
        let r = fx
            .repo
            .layer1(&fx.dirs, &fx.bot, Phase::After, None)
            .await
            .unwrap();
        assert_eq!(r.on_read_path, 0.0, "a linked index.md is not read: {r:?}");
    }
}
