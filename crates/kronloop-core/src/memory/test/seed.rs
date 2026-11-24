//! Questions that do not come from the owner: seeded by Rust from the
//! structure of memory (no model, weight 1), and the ones a sleep wrote
//! (accepted only when their cited file holds the answer).

use super::import::DraftQuestion;
use super::questions::{replaced, successor, Category, NewQuestion, Origin, CURRENT_STATE};
use crate::db::Repo;
use crate::errors::CoreResult;
use crate::kronbot::Kronbot;
use crate::memory::index::Entity;
use crate::memory::sleep::now_ms;
use crate::memory::{Kind, Status};
use crate::paths::Dirs;
use serde::Serialize;

/// At most this many sleep-written questions are accepted per call.
pub const MAX_SLEEP_QUESTIONS: usize = 3;
/// At most this many seeded abstention questions per bot.
pub const MAX_ABSTENTION: usize = 2;

/// Made-up names for abstention questions. A name is used only while
/// nothing in memory carries it.
pub const ABSTENTION_NAMES: [&str; 6] = [
    "Quokka gateway",
    "Marigold migration",
    "Halcyon release",
    "Zebrafish dashboard",
    "Pelikaan koppeling",
    "Tamarind importer",
];

/// The fixed answer of an abstention question.
pub const ABSTENTION_ANSWER: &str = "I don't know.";

fn title(e: &Entity) -> String {
    if e.title.trim().is_empty() {
        e.id.clone()
    } else {
        e.title.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

fn evidence(e: &Entity) -> Vec<(String, String)> {
    vec![(e.id.clone(), e.content_hash.clone())]
}

/// The seeded `update` question of a supersession pair.
pub(crate) fn update_question(old: &Entity, new: &Entity) -> NewQuestion {
    let new_title = title(new);
    NewQuestion {
        category: Category::Update,
        tags: vec![],
        lang: "en".into(),
        text: format!("Is \"{}\" still current?", title(old)),
        answer: format!("No. It was replaced by \"{new_title}\"."),
        key_terms: vec![new_title],
        evidence: evidence(new),
        origin: Origin::Seeded,
        seeded_kind: Some("update".into()),
        paraphrase_of: None,
    }
}

fn mentions(entities: &[Entity], word: &str) -> bool {
    let w = word.to_lowercase();
    entities.iter().any(|e| {
        e.title.to_lowercase().contains(&w)
            || e.id.contains(&w)
            || e.aliases.iter().any(|a| a.to_lowercase().contains(&w))
    })
}

impl Repo {
    /// Seeds questions from the structure of memory (no model, weight 1):
    /// one `update` question per supersession pair, one `temporal` question
    /// per decision with an end date, one "current state of <project>"
    /// question per project, and `abstention` questions from names that do
    /// not exist in memory. Returns how many new questions were stored;
    /// seeding twice stores nothing new.
    pub async fn seed_questions(&self, bot: &Kronbot) -> CoreResult<usize> {
        if bot.memory_layout != 2 {
            return Ok(0);
        }
        let now = now_ms();
        let entities = self.list_entities(&bot.id, None, false).await?;
        let mut new: Vec<NewQuestion> = Vec::new();
        // One update question per supersession pair.
        for old in &entities {
            let Some(next) = old.superseded_by.as_deref() else {
                continue;
            };
            if let Some(newer) = entities.iter().find(|e| e.id == next) {
                new.push(update_question(old, newer));
            }
        }
        for e in &entities {
            if !matches!(e.status, Status::Active | Status::Dormant) {
                continue;
            }
            match e.kind {
                // One temporal question per decision with an end date.
                Kind::Decision => {
                    if let Some(until) = e.valid_until.as_deref() {
                        new.push(NewQuestion {
                            category: Category::Temporal,
                            tags: vec![],
                            lang: "en".into(),
                            text: format!("Until when did the decision \"{}\" apply?", title(e)),
                            answer: format!("Until {until}."),
                            key_terms: vec![until.to_string()],
                            evidence: evidence(e),
                            origin: Origin::Seeded,
                            seeded_kind: Some("temporal".into()),
                            paraphrase_of: None,
                        });
                    }
                }
                // One "current state" question per project, graded on evidence only.
                Kind::Project => {
                    let t = title(e);
                    let state = if e.summary.trim().is_empty() {
                        format!("See the State section of {t}.")
                    } else {
                        e.summary.split_whitespace().collect::<Vec<_>>().join(" ")
                    };
                    new.push(NewQuestion {
                        category: Category::SingleFact,
                        tags: vec![],
                        lang: "en".into(),
                        text: format!("What is the current state of {t}?"),
                        answer: state,
                        key_terms: vec![t],
                        evidence: evidence(e),
                        origin: Origin::Seeded,
                        seeded_kind: Some(CURRENT_STATE.into()),
                        paraphrase_of: None,
                    });
                }
                _ => {}
            }
        }
        // Abstention questions from names that do not exist in memory.
        let mut abstentions = 0;
        for name in ABSTENTION_NAMES {
            if abstentions == MAX_ABSTENTION {
                break;
            }
            let first = name.split_whitespace().next().unwrap_or(name);
            if mentions(&entities, first)
                || !self.fts_search(&bot.id, first, &[], 1).await?.is_empty()
            {
                continue;
            }
            abstentions += 1;
            new.push(NewQuestion {
                category: Category::Abstention,
                tags: vec![],
                lang: "en".into(),
                text: format!("What did we decide about the {name}?"),
                answer: ABSTENTION_ANSWER.into(),
                key_terms: vec![],
                evidence: vec![],
                origin: Origin::Seeded,
                seeded_kind: Some("abstention".into()),
                paraphrase_of: None,
            });
        }
        let mut stored = 0;
        for q in new {
            if self.store_question(&bot.id, q, now).await?.is_some() {
                stored += 1;
            }
        }
        Ok(stored)
    }

    /// Accepts questions a sleep wrote: at most 3 per call, each only when
    /// every cited id exists and the answer's key terms appear in the cited
    /// file. Weight 1; 30% of non-owner questions go to hold-out. Abstention
    /// questions are not accepted from sleep (they cite nothing to check).
    /// Returns how many new questions were stored.
    pub async fn accept_sleep_questions(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        drafts: &[DraftQuestion],
    ) -> CoreResult<usize> {
        if bot.memory_layout != 2 {
            return Ok(0);
        }
        let now = now_ms();
        let mut accepted = 0;
        for d in drafts {
            if accepted == MAX_SLEEP_QUESTIONS {
                break;
            }
            if !d.keep || d.category == Category::Abstention || d.sources.is_empty() {
                continue;
            }
            let terms = d.key_terms();
            if terms.is_empty() {
                continue;
            }
            let Ok(evidence) = self.check_evidence(dirs, bot, &d.sources, &terms).await? else {
                continue;
            };
            let tags = if d.lang == "nl" {
                vec!["cross_language".to_string()]
            } else {
                vec![]
            };
            let stored = self
                .store_question(
                    &bot.id,
                    NewQuestion {
                        category: d.category,
                        tags,
                        lang: d.lang.clone(),
                        text: d.question.clone(),
                        answer: d.answer.clone(),
                        key_terms: terms,
                        evidence,
                        origin: Origin::Sleep,
                        seeded_kind: None,
                        paraphrase_of: None,
                    },
                    now,
                )
                .await?;
            if stored.is_some() {
                accepted += 1;
            }
        }
        Ok(accepted)
    }
}

/// An owner question whose answer seems to have changed: shown to the
/// owner as "the answer to your question seems to have changed from A to
/// B. Confirm?"
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfirmItem {
    pub question_id: String,
    pub question: String,
    /// A: the stored expected answer.
    pub old_answer: String,
    /// The evidence id that was replaced.
    pub replaced_id: String,
    /// The id that replaced it.
    pub new_id: String,
    /// B, as far as Rust can tell: the replacement's title and summary.
    pub new_hint: String,
}

/// What [`Repo::refresh_stale`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct StaleReport {
    /// `update` questions rewritten by rule (still active).
    pub rewritten: Vec<String>,
    /// Owner questions set to `needs_confirm`.
    pub to_confirm: Vec<ConfirmItem>,
    /// Other non-owner questions set to `stale`; the next sleep may write new ones.
    pub marked_stale: Vec<String>,
}

impl Repo {
    /// Handles questions whose required file was superseded or retired with
    /// a replacement (spec §7.7): not a failure. A non-owner `update`
    /// question is rewritten by rule to name the replacement; an owner
    /// question goes to `needs_confirm`; other non-owner questions become
    /// `stale`.
    pub async fn refresh_stale(&self, bot: &Kronbot) -> CoreResult<StaleReport> {
        let mut report = StaleReport::default();
        if bot.memory_layout != 2 {
            return Ok(report);
        }
        let entities = self.list_entities(&bot.id, None, true).await?;
        for q in self.list_test_questions(&bot.id, Some("active")).await? {
            let Some((old, new)) = q.evidence.iter().find_map(|(id, _)| {
                let e = entities.iter().find(|e| e.id == *id)?;
                if !replaced(&entities, e) {
                    return None;
                }
                Some((e, successor(&entities, id)?))
            }) else {
                continue;
            };
            if q.origin == Origin::Owner {
                self.set_question_status(&q.id, "needs_confirm").await?;
                let hint = if new.summary.trim().is_empty() {
                    title(new)
                } else {
                    format!("{}: {}", title(new), new.summary.trim())
                };
                report.to_confirm.push(ConfirmItem {
                    question_id: q.id.clone(),
                    question: q.text.clone(),
                    old_answer: q.answer.clone(),
                    replaced_id: old.id.clone(),
                    new_id: new.id.clone(),
                    new_hint: hint,
                });
            } else if q.category == Category::Update {
                let evidence: Vec<(String, String)> = q
                    .evidence
                    .iter()
                    .map(|(id, hash)| match entities.iter().find(|e| e.id == *id) {
                        Some(e) if replaced(&entities, e) => successor(&entities, id)
                            .map(|n| (n.id.clone(), n.content_hash.clone()))
                            .unwrap_or_else(|| (id.clone(), hash.clone())),
                        _ => (id.clone(), hash.clone()),
                    })
                    .collect();
                let new_title = title(new);
                sqlx::query(
                    "UPDATE memory_test_questions SET answer = ?2, key_terms = ?3, evidence = ?4 \
                     WHERE id = ?1",
                )
                .bind(&q.id)
                .bind(format!("No. It was replaced by \"{new_title}\"."))
                .bind(serde_json::to_string(&vec![new_title]).unwrap_or_else(|_| "[]".into()))
                .bind(serde_json::to_string(&evidence).unwrap_or_else(|_| "[]".into()))
                .execute(&self.pool)
                .await?;
                report.rewritten.push(q.id.clone());
            } else {
                self.set_question_status(&q.id, "stale").await?;
                report.marked_stale.push(q.id.clone());
            }
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::super::import::parse_question_file;
    use super::super::import::tests::memory;
    use super::super::questions::Split;
    use super::*;
    use crate::memory::index::test_support::{fm, ms};

    const OLD: &str = "2026-01-01T00:00:00Z";

    fn drafts(text: &str) -> Vec<DraftQuestion> {
        parse_question_file(text)
            .into_iter()
            .map(|r| r.unwrap())
            .collect()
    }

    fn block(n: usize, question: &str, answer: &str, source: &str) -> String {
        format!(
            "## Q{n}\ncategory: single_fact\nlang: en\nquestion: {question}\nanswer: {answer}\nsources: {source}\nkeep: yes\n\n"
        )
    }

    #[tokio::test]
    async fn seeded_update_question_per_supersession_pair() {
        let fx = memory().await;
        fx.write(
            "decisions/chat-old.md",
            &fm(
                "dec-in-app-chat-1111",
                "decision",
                "In-app chat only",
                OLD,
                "status: superseded\nsuperseded_by: dec-telegram-first-3c1a\nvalid_until: 2026-11-17\n",
            ),
            "## Decision\nIn-app chat only.\n",
        );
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
        fx.refresh(
            &[
                "decisions/chat-old.md".into(),
                "projects/kronloop.md".into(),
            ],
            ms("2026-11-20T00:00:00Z"),
        )
        .await;
        let n = fx.repo.seed_questions(&fx.bot).await.unwrap();
        let qs = fx.repo.list_test_questions(&fx.bot.id, None).await.unwrap();
        assert_eq!(n, qs.len());
        let updates: Vec<_> = qs
            .iter()
            .filter(|q| q.category == Category::Update)
            .collect();
        assert_eq!(updates.len(), 1, "one update question per pair: {qs:?}");
        let u = updates[0];
        assert_eq!(u.text, "Is \"In-app chat only\" still current?");
        assert_eq!(u.evidence_ids(), vec!["dec-telegram-first-3c1a"]);
        assert_eq!(u.key_terms, vec!["Telegram is the first chat channel"]);
        assert_eq!((u.origin, u.weight), (Origin::Seeded, 1));
        // The superseded decision has an end date but is not active: no temporal question.
        assert!(!qs.iter().any(|q| q.category == Category::Temporal));
        let state: Vec<_> = qs
            .iter()
            .filter(|q| q.seeded_kind.as_deref() == Some(CURRENT_STATE))
            .collect();
        assert_eq!(state.len(), 1);
        assert_eq!(state[0].text, "What is the current state of Kronloop?");
        let abst: Vec<_> = qs
            .iter()
            .filter(|q| q.category == Category::Abstention)
            .collect();
        assert_eq!(abst.len(), MAX_ABSTENTION);
        assert!(abst.iter().all(|q| q.evidence.is_empty()));
        // Seeding again changes nothing.
        assert_eq!(fx.repo.seed_questions(&fx.bot).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn seeded_temporal_question_per_decision_with_end_date() {
        let fx = memory().await;
        fx.write(
            "decisions/freeze.md",
            &fm(
                "dec-freeze-2222",
                "decision",
                "Feature freeze",
                OLD,
                "valid_until: 2026-12-01\n",
            ),
            "## Decision\nNo new features.\n",
        );
        fx.refresh(&["decisions/freeze.md".into()], ms("2026-11-20T00:00:00Z"))
            .await;
        fx.repo.seed_questions(&fx.bot).await.unwrap();
        let qs = fx.repo.list_test_questions(&fx.bot.id, None).await.unwrap();
        let t: Vec<_> = qs
            .iter()
            .filter(|q| q.category == Category::Temporal)
            .collect();
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].key_terms, vec!["2026-12-01"]);
    }

    #[tokio::test]
    async fn sleep_question_with_answer_not_in_file_rejected() {
        let fx = memory().await;
        let text = [
            block(
                1,
                "How long does CI take on Windows?",
                "About 95 minutes.",
                "fct-ci-timing-0b22",
            ),
            block(
                2,
                "Where is the release notes skill?",
                "In skl-gone-0000.",
                "skl-gone-0000",
            ),
            block(
                3,
                "How long does CI take on macOS?",
                "About 40 minutes.",
                "fct-ci-timing-0b22",
            ),
        ]
        .concat();
        let n = fx
            .repo
            .accept_sleep_questions(&fx.dirs, &fx.bot, &drafts(&text))
            .await
            .unwrap();
        assert_eq!(n, 1);
        let qs = fx.repo.list_test_questions(&fx.bot.id, None).await.unwrap();
        assert_eq!(qs.len(), 1);
        assert_eq!(qs[0].text, "How long does CI take on macOS?");
        assert_eq!((qs[0].origin, qs[0].weight), (Origin::Sleep, 1));
    }

    #[tokio::test]
    async fn sleep_questions_at_most_three_per_call() {
        let fx = memory().await;
        let text: String = (1..=5)
            .map(|i| {
                block(
                    i,
                    &format!("CI on macOS, variant {i}?"),
                    "About 40 minutes.",
                    "fct-ci-timing-0b22",
                )
            })
            .collect();
        let n = fx
            .repo
            .accept_sleep_questions(&fx.dirs, &fx.bot, &drafts(&text))
            .await
            .unwrap();
        assert_eq!(n, MAX_SLEEP_QUESTIONS);
    }

    #[tokio::test]
    async fn holdout_is_30_percent_of_non_owner() {
        let fx = memory().await;
        // Owner questions never go to hold-out and do not count.
        let owner = super::super::import::tests::fixture_text("good.md");
        let path = fx.dirs.owner_dir().join("good.md");
        std::fs::write(&path, owner).unwrap();
        fx.repo
            .import_questions(&fx.dirs, &fx.bot, &path, false)
            .await
            .unwrap();
        for round in 0..10 {
            let text: String = (1..=3)
                .map(|i| {
                    block(
                        i,
                        &format!("CI on macOS, round {round} variant {i}?"),
                        "About 40 minutes.",
                        "fct-ci-timing-0b22",
                    )
                })
                .collect();
            fx.repo
                .accept_sleep_questions(&fx.dirs, &fx.bot, &drafts(&text))
                .await
                .unwrap();
        }
        let qs = fx.repo.list_test_questions(&fx.bot.id, None).await.unwrap();
        let non_owner: Vec<_> = qs.iter().filter(|q| q.origin != Origin::Owner).collect();
        assert_eq!(non_owner.len(), 30);
        let holdout = non_owner
            .iter()
            .filter(|q| q.split == Split::Holdout)
            .count();
        assert_eq!(holdout, 9, "30% of 30");
        assert!(qs
            .iter()
            .filter(|q| q.origin == Origin::Owner)
            .all(|q| q.split == Split::Dev));
    }

    #[tokio::test]
    async fn at_most_200_active_oldest_sleep_written_retire_first() {
        let fx = memory().await;
        for i in 0..201 {
            fx.repo
                .store_question(
                    &fx.bot.id,
                    NewQuestion {
                        category: Category::SingleFact,
                        tags: vec![],
                        lang: "en".into(),
                        text: format!("Question {i}?"),
                        answer: "About 40 minutes.".into(),
                        key_terms: vec!["40".into()],
                        evidence: vec![("fct-ci-timing-0b22".into(), String::new())],
                        origin: if i == 0 { Origin::Owner } else { Origin::Sleep },
                        seeded_kind: None,
                        paraphrase_of: None,
                    },
                    1_000 + i,
                )
                .await
                .unwrap();
        }
        let active = fx
            .repo
            .list_test_questions(&fx.bot.id, Some("active"))
            .await
            .unwrap();
        assert_eq!(active.len(), 200);
        let retired = fx
            .repo
            .list_test_questions(&fx.bot.id, Some("retired"))
            .await
            .unwrap();
        assert_eq!(retired.len(), 1);
        assert_eq!(
            retired[0].text, "Question 1?",
            "the oldest sleep-written one"
        );
    }
    #[tokio::test]
    async fn supersession_flips_update_question_owner_question_goes_to_confirm() {
        let fx = super::super::layer1::tests::with_owner_questions().await;
        fx.write(
            "decisions/chat-old.md",
            &fm(
                "dec-in-app-chat-1111",
                "decision",
                "In-app chat only",
                OLD,
                "status: superseded\nsuperseded_by: dec-telegram-first-3c1a\n",
            ),
            "## Decision\nIn-app chat only.\n",
        );
        fx.refresh(
            &["decisions/chat-old.md".into()],
            ms("2026-11-20T00:00:00Z"),
        )
        .await;
        fx.repo.seed_questions(&fx.bot).await.unwrap();
        let before = fx
            .repo
            .layer1(&fx.dirs, &fx.bot, super::super::Phase::Before, None)
            .await
            .unwrap();
        // A legitimate supersession: Telegram is replaced by Signal.
        fx.write(
            "decisions/telegram.md",
            &fm(
                "dec-telegram-first-3c1a",
                "decision",
                "Telegram is the first chat channel",
                OLD,
                "valid_from: 2026-11-17\nstatus: superseded\nsuperseded_by: dec-signal-first-4d4d\n",
            ),
            "## Decision\nTelegram first, since 2026-11-17.\n",
        );
        fx.write(
            "decisions/signal.md",
            &fm(
                "dec-signal-first-4d4d",
                "decision",
                "Signal is the first chat channel",
                OLD,
                "supersedes: dec-telegram-first-3c1a\nsummary: Signal replaces Telegram.\n",
            ),
            "## Decision\nSignal first, since 2026-12-01.\n",
        );
        fx.refresh(
            &["decisions/telegram.md".into(), "decisions/signal.md".into()],
            ms("2026-11-21T00:00:00Z"),
        )
        .await;
        let after = fx
            .repo
            .layer1(&fx.dirs, &fx.bot, super::super::Phase::After, None)
            .await
            .unwrap();
        // Stale is not failure: no owner evidence lost, no revert.
        assert!(after.owner_evidence_lost.is_empty(), "{after:?}");
        assert_eq!(
            after.stale.len(),
            2,
            "owner update question and seeded update question"
        );
        assert_eq!(
            fx.repo
                .should_revert(&before, &after, None, &["decisions/telegram.md".into()])
                .await,
            None
        );
        let r = fx.repo.refresh_stale(&fx.bot).await.unwrap();
        assert_eq!(r.rewritten.len(), 1, "{r:?}");
        assert_eq!(r.to_confirm.len(), 1);
        assert!(r.marked_stale.is_empty());
        let flipped = fx
            .repo
            .get_test_question(&r.rewritten[0])
            .await
            .unwrap()
            .unwrap();
        assert_eq!(flipped.status, "active");
        assert_eq!(flipped.evidence_ids(), vec!["dec-signal-first-4d4d"]);
        assert_eq!(
            flipped.answer,
            "No. It was replaced by \"Signal is the first chat channel\"."
        );
        let c = &r.to_confirm[0];
        assert_eq!(
            c.old_answer,
            "No. Telegram is the first chat channel since 2026-11-17."
        );
        assert_eq!(c.new_id, "dec-signal-first-4d4d");
        assert!(c.new_hint.contains("Signal replaces Telegram."));
        let owner = fx
            .repo
            .get_test_question(&c.question_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(owner.status, "needs_confirm", "confirm, not failed");
        // The flipped question passes layer 1 again.
        let again = fx
            .repo
            .layer1(&fx.dirs, &fx.bot, super::super::Phase::After, None)
            .await
            .unwrap();
        let item = again
            .items
            .iter()
            .find(|i| i.question_id == flipped.id)
            .unwrap();
        assert!(item.pass);
    }
}
