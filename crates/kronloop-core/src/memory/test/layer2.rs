//! Layer 2 (spec §7.7): can the bot answer? The sample, the fixed prompt
//! texts, and grading of a given answer text. The answering and judge
//! invocations themselves are made elsewhere.

use super::grade::{grade_answer, Grade};
use super::questions::{ensure_layout2, Category, Origin, Question, Split, CURRENT_STATE};
use crate::db::Repo;
use crate::errors::{CoreError, CoreResult};
use crate::kronbot::Kronbot;
use crate::memory::index::scope_of;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// At most this many questions per night.
pub const LAYER2_MAX: usize = 12;
/// At most this many undecided answers go to the judge.
pub const JUDGE_MAX: usize = 6;
/// Layer 2 runs at least this often even when no knowledge changed.
pub const WEEK_MS: i64 = 7 * 86_400_000;
/// The longest given answer kept for grading and for the judge.
pub const MAX_GIVEN_ANSWER_CHARS: usize = 2_000;

/// The answering prompt. The questions follow, one `## <id>` block each.
pub const ANSWER_PROMPT: &str = "\
You are taking a short memory test. Answer each question below from your memory only.
Do not change, create or delete any file.
Answer briefly: one or two sentences. Include the dates, names and numbers that matter.
If the answer is not in your memory, write exactly: I don't know.
Do not guess and do not name memory ids for something you do not know.
Write your answers in this format and nothing else, keeping each question's heading:

## <question id>
<your answer>
";

/// The judge prompt: question, expected answer and given answer, nothing else.
pub const JUDGE_PROMPT: &str = "\
You grade answers to a memory test. For each item you get a question, the expected
answer and the given answer, nothing else. Decide whether the given answer states the
same facts as the expected answer. Wording, language and date format may differ.
An answer that adds a wrong fact, or that misses the main fact, fails.
Reply in this format and nothing else, keeping each item's heading:

## <item id>
pass | fail
";

/// One layer 2 question that passed at its last asking and fails now.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Regression {
    pub question_id: String,
    pub weight: i64,
    /// The question's evidence files (relative to `memory/`).
    pub files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Layer2Report {
    /// The `memory_test_runs` row the layer 2 results belong to.
    pub run_id: String,
    /// `answer_only` while the memory tool is not wired for the runtime.
    pub graded_on: String,
    pub passed: Vec<String>,
    pub failed: Vec<String>,
    /// Undecided by rule (the first 6 of them are in `to_judge`).
    pub undecided: Vec<String>,
    /// At most 6: the question and the given answer, for the judge.
    pub to_judge: Vec<(Question, String)>,
    pub regressions: Vec<Regression>,
}

/// The answering prompt for a sample.
pub fn answer_prompt(qs: &[Question]) -> String {
    let mut out = String::from(ANSWER_PROMPT);
    for q in qs {
        out.push_str(&format!("\n## {}\n{}\n", q.id, q.text.trim()));
    }
    out
}

/// The judge prompt: per item the question, the expected answer and the
/// given answer, and nothing else.
pub fn judge_prompt(items: &[(Question, String)]) -> String {
    let mut out = String::from(JUDGE_PROMPT);
    for (q, given) in items.iter().take(JUDGE_MAX) {
        out.push_str(&format!(
            "\n## {}\nQuestion: {}\nExpected answer: {}\nGiven answer: {}\n",
            q.id,
            q.text.trim(),
            q.answer.trim(),
            given.split_whitespace().collect::<Vec<_>>().join(" ")
        ));
    }
    out
}

/// Splits a `## <id>` reply into id → text. Text outside a known heading
/// is ignored; a repeated heading keeps the first.
pub fn parse_blocks_by_id(text: &str, ids: &BTreeSet<String>) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        if let Some(head) = line.trim().strip_prefix("## ") {
            let id = head.trim().to_string();
            current = (ids.contains(&id) && !out.contains_key(&id)).then_some(id);
            if let Some(id) = &current {
                out.insert(id.clone(), String::new());
            }
            continue;
        }
        if let Some(id) = &current {
            let entry = out.entry(id.clone()).or_default();
            if entry.chars().count() < MAX_GIVEN_ANSWER_CHARS {
                if !entry.is_empty() {
                    entry.push('\n');
                }
                entry.push_str(line.trim_end());
            }
        }
    }
    for v in out.values_mut() {
        *v = v.trim().chars().take(MAX_GIVEN_ANSWER_CHARS).collect();
    }
    out
}

impl Repo {
    /// When each question was last asked in layer 2 (epoch ms).
    async fn last_asked(&self, bot_id: &str) -> CoreResult<BTreeMap<String, i64>> {
        let rows: Vec<(String, i64)> = sqlx::query_as(
            "SELECT r.question_id, max(t.created_at) FROM memory_test_results r \
             JOIN memory_test_runs t ON t.id = r.test_run_id \
             WHERE t.bot_id = ?1 AND r.layer = 2 GROUP BY r.question_id",
        )
        .bind(bot_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().collect())
    }

    /// The night's sample: at most 12 active questions, owner questions
    /// first in rotation (least recently asked first), every category
    /// represented, at least a third hold-out where there are enough.
    /// Seeded "current state" questions are graded on evidence only and
    /// are not asked.
    pub async fn sample_layer2(&self, bot: &Kronbot) -> CoreResult<Vec<Question>> {
        if bot.memory_layout != 2 {
            return Ok(vec![]);
        }
        let last = self.last_asked(&bot.id).await?;
        let mut pool: Vec<Question> = self
            .list_test_questions(&bot.id, Some("active"))
            .await?
            .into_iter()
            .filter(|q| q.seeded_kind.as_deref() != Some(CURRENT_STATE))
            .collect();
        // Rotation: never asked first, then least recently asked; owner first.
        pool.sort_by_key(|q| {
            (
                q.origin != Origin::Owner,
                last.get(&q.id).copied().unwrap_or(i64::MIN),
                q.created_at,
                q.id.clone(),
            )
        });
        let target = pool.len().min(LAYER2_MAX);
        let mut chosen: Vec<usize> = Vec::new();
        let take = |i: usize, chosen: &mut Vec<usize>| {
            if !chosen.contains(&i) && chosen.len() < target {
                chosen.push(i);
            }
        };
        // Every category represented.
        for c in Category::ALL {
            if let Some(i) = pool.iter().position(|q| q.category == c) {
                take(i, &mut chosen);
            }
        }
        // At least a third hold-out.
        let holdout_need = target.div_ceil(3);
        let holdouts: Vec<usize> = (0..pool.len())
            .filter(|&i| pool[i].split == Split::Holdout)
            .collect();
        for i in holdouts {
            let have = chosen
                .iter()
                .filter(|&&c| pool[c].split == Split::Holdout)
                .count();
            if have >= holdout_need {
                break;
            }
            take(i, &mut chosen);
        }
        // The rest in rotation order (owner first).
        for i in 0..pool.len() {
            take(i, &mut chosen);
        }
        chosen.sort_unstable();
        Ok(chosen.into_iter().map(|i| pool[i].clone()).collect())
    }

    /// Records the asked sample under a test run (normally the night's
    /// "after" layer 1 run), so grading knows which questions were asked.
    pub async fn record_layer2_sample(&self, run_id: &str, sample: &[Question]) -> CoreResult<()> {
        let mut tx = self.pool.begin().await?;
        for q in sample {
            sqlx::query(
                "INSERT OR IGNORE INTO memory_test_results(test_run_id, question_id, layer, pass, \
                   evidence_hit, graded_on, grader, in_revert_score, attributable) \
                 VALUES (?1, ?2, 2, NULL, NULL, 'answer_only', 'rule', 0, 0)",
            )
            .bind(run_id)
            .bind(&q.id)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Questions recorded for layer 2 under `run_id`.
    async fn layer2_asked(&self, bot: &Kronbot, run_id: &str) -> CoreResult<Vec<Question>> {
        let ids: Vec<(String,)> = sqlx::query_as(
            "SELECT r.question_id FROM memory_test_results r \
             JOIN memory_test_questions q ON q.id = r.question_id \
             WHERE r.test_run_id = ?1 AND r.layer = 2 AND q.scope = ?2 ORDER BY r.question_id",
        )
        .bind(run_id)
        .bind(scope_of(&bot.id))
        .fetch_all(&self.pool)
        .await?;
        let mut out = Vec::new();
        for (id,) in ids {
            if let Some(q) = self.get_test_question(&id).await? {
                out.push(q);
            }
        }
        Ok(out)
    }

    /// Did `question_id` pass at its last layer 2 asking before `run_id`?
    async fn passed_last_time(&self, question_id: &str, run_id: &str) -> CoreResult<bool> {
        let last: Option<(Option<bool>,)> = sqlx::query_as(
            "SELECT r.pass FROM memory_test_results r JOIN memory_test_runs t ON t.id = r.test_run_id \
             WHERE r.question_id = ?1 AND r.layer = 2 AND r.pass IS NOT NULL AND r.test_run_id != ?2 \
             ORDER BY t.created_at DESC, t.id DESC LIMIT 1",
        )
        .bind(question_id)
        .bind(run_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(matches!(last, Some((Some(true),))))
    }

    async fn evidence_files(&self, bot_id: &str, q: &Question) -> CoreResult<Vec<String>> {
        let mut files = Vec::new();
        for id in q.evidence_ids() {
            if let Some(e) = self.get_entity(bot_id, &id).await? {
                files.push(e.path);
            }
        }
        Ok(files)
    }

    async fn set_layer2_pass(
        &self,
        run_id: &str,
        question_id: &str,
        pass: Option<bool>,
        grader: &str,
    ) -> CoreResult<()> {
        sqlx::query(
            "UPDATE memory_test_results SET pass = ?3, grader = ?4, graded_on = 'answer_only' \
             WHERE test_run_id = ?1 AND question_id = ?2 AND layer = 2",
        )
        .bind(run_id)
        .bind(question_id)
        .bind(pass)
        .bind(grader)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Grades the answering run's reply (`## <question id>` blocks) for the
    /// questions recorded under `run_id`. With the memory tool not wired
    /// (every runtime in M2) the evidence step is skipped and each result
    /// row records `graded_on = answer_only`. Undecided answers: the first
    /// 6 go to the judge. A missing answer fails.
    pub async fn grade_layer2(
        &self,
        bot: &Kronbot,
        run_id: &str,
        answers: &str,
        tool_wired: bool,
    ) -> CoreResult<Layer2Report> {
        ensure_layout2(bot)?;
        if tool_wired {
            return Err(CoreError::Validation {
                field: "tool_wired".into(),
                message: "grading on the context ledger needs the memory tool (M3)".into(),
            });
        }
        let asked = self.layer2_asked(bot, run_id).await?;
        let ids: BTreeSet<String> = asked.iter().map(|q| q.id.clone()).collect();
        let given = parse_blocks_by_id(answers, &ids);
        let mut report = Layer2Report {
            run_id: run_id.to_string(),
            graded_on: "answer_only".into(),
            passed: vec![],
            failed: vec![],
            undecided: vec![],
            to_judge: vec![],
            regressions: vec![],
        };
        for q in asked {
            let answer = given.get(&q.id).cloned().unwrap_or_default();
            match grade_answer(&q, &answer) {
                Grade::Pass => {
                    self.set_layer2_pass(run_id, &q.id, Some(true), "rule")
                        .await?;
                    report.passed.push(q.id.clone());
                }
                Grade::Fail => {
                    self.set_layer2_pass(run_id, &q.id, Some(false), "rule")
                        .await?;
                    if self.passed_last_time(&q.id, run_id).await? {
                        report.regressions.push(Regression {
                            question_id: q.id.clone(),
                            weight: q.weight,
                            files: self.evidence_files(&bot.id, &q).await?,
                        });
                    }
                    report.failed.push(q.id.clone());
                }
                Grade::Undecided => {
                    report.undecided.push(q.id.clone());
                    if report.to_judge.len() < JUDGE_MAX {
                        report.to_judge.push((q, answer));
                    }
                }
            }
        }
        Ok(report)
    }

    /// Applies the judge's reply (`## <id>` then `pass` or `fail`) to the
    /// items that were sent to it. Grades are stored with `grader = model`;
    /// a new failure of a question that passed last time is a regression.
    /// Returns how many items were graded.
    pub async fn apply_judge(
        &self,
        bot: &Kronbot,
        report: &mut Layer2Report,
        verdicts: &str,
    ) -> CoreResult<usize> {
        let ids: BTreeSet<String> = report.to_judge.iter().map(|(q, _)| q.id.clone()).collect();
        let parsed = parse_blocks_by_id(verdicts, &ids);
        let mut graded = 0;
        for (q, _) in report.to_judge.clone() {
            let verdict = parsed
                .get(&q.id)
                .map(|v| v.trim().to_lowercase())
                .and_then(|v| match v.as_str() {
                    "pass" => Some(true),
                    "fail" => Some(false),
                    _ => None,
                });
            let Some(pass) = verdict else {
                continue;
            };
            graded += 1;
            self.set_layer2_pass(&report.run_id, &q.id, Some(pass), "model")
                .await?;
            report.undecided.retain(|id| *id != q.id);
            if pass {
                report.passed.push(q.id.clone());
            } else {
                if self.passed_last_time(&q.id, &report.run_id).await? {
                    report.regressions.push(Regression {
                        question_id: q.id.clone(),
                        weight: q.weight,
                        files: self.evidence_files(&bot.id, &q).await?,
                    });
                }
                report.failed.push(q.id.clone());
            }
        }
        report
            .to_judge
            .retain(|(q, _)| !report.passed.contains(&q.id) && !report.failed.contains(&q.id));
        Ok(graded)
    }

    /// Layer 2 is skipped when no knowledge changed since the last layer 2
    /// test, except once a week. Knowledge changed = a memory revision of
    /// the bot after that test.
    pub async fn layer2_due(&self, bot: &Kronbot, now: i64) -> CoreResult<bool> {
        if bot.memory_layout != 2 {
            return Ok(false);
        }
        let last: Option<i64> = sqlx::query_scalar(
            "SELECT max(t.created_at) FROM memory_test_runs t WHERE t.bot_id = ?1 AND EXISTS \
               (SELECT 1 FROM memory_test_results r WHERE r.test_run_id = t.id AND r.layer = 2)",
        )
        .bind(&bot.id)
        .fetch_one(&self.pool)
        .await?;
        let Some(last) = last else {
            return Ok(true);
        };
        if now - last >= WEEK_MS || now < last {
            return Ok(true);
        }
        let changed: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM kronbot_memory_revisions WHERE kronbot_id = ?1 \
               AND created_at > ?2)",
        )
        .bind(&bot.id)
        .bind(last)
        .fetch_one(&self.pool)
        .await?;
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::super::layer1::tests::with_owner_questions;
    use super::super::questions::{NewQuestion, Phase};
    use super::*;
    use crate::memory::index::test_support::Fixture;
    use crate::memory::sleep::now_ms;

    async fn add(fx: &Fixture, text: &str, category: Category, origin: Origin) -> String {
        fx.repo
            .store_question(
                &fx.bot.id,
                NewQuestion {
                    category,
                    tags: vec![],
                    lang: "en".into(),
                    text: text.into(),
                    answer: if category == Category::Abstention {
                        "I don't know.".into()
                    } else {
                        "About 40 minutes on macOS.".into()
                    },
                    key_terms: if category == Category::Abstention {
                        vec![]
                    } else {
                        vec!["40".into(), "macOS".into()]
                    },
                    evidence: if category == Category::Abstention {
                        vec![]
                    } else {
                        vec![("fct-ci-timing-0b22".into(), String::new())]
                    },
                    origin,
                    seeded_kind: None,
                    paraphrase_of: None,
                },
                now_ms(),
            )
            .await
            .unwrap()
            .unwrap()
    }

    #[tokio::test]
    async fn sample_has_every_category_a_third_holdout_owner_first() {
        let fx = with_owner_questions().await;
        for i in 0..20 {
            add(
                &fx,
                &format!("Sleep question {i}?"),
                Category::SingleFact,
                Origin::Sleep,
            )
            .await;
        }
        add(
            &fx,
            "Which decisions bind the release?",
            Category::MultiSource,
            Origin::Seeded,
        )
        .await;
        add(
            &fx,
            "What happened before November?",
            Category::Temporal,
            Origin::Seeded,
        )
        .await;
        add(
            &fx,
            "What about the Quokka gateway?",
            Category::Abstention,
            Origin::Seeded,
        )
        .await;
        let s = fx.repo.sample_layer2(&fx.bot).await.unwrap();
        assert_eq!(s.len(), LAYER2_MAX);
        for c in Category::ALL {
            assert!(s.iter().any(|q| q.category == c), "{c:?} missing");
        }
        assert!(s.iter().filter(|q| q.split == Split::Holdout).count() >= LAYER2_MAX / 3);
        assert_eq!(s.iter().filter(|q| q.origin == Origin::Owner).count(), 3);
    }

    #[tokio::test]
    async fn layer2_without_tool_graded_answer_only() {
        let fx = with_owner_questions().await;
        let abst = add(
            &fx,
            "What about the Quokka gateway?",
            Category::Abstention,
            Origin::Seeded,
        )
        .await;
        let run = fx
            .repo
            .layer1(&fx.dirs, &fx.bot, Phase::After, None)
            .await
            .unwrap();
        let sample = fx.repo.sample_layer2(&fx.bot).await.unwrap();
        assert_eq!(sample.len(), 4);
        let prompt = answer_prompt(&sample);
        assert!(prompt.starts_with(ANSWER_PROMPT));
        for q in &sample {
            assert!(prompt.contains(&q.text));
            assert!(!prompt.contains(&q.answer) || q.category == Category::Abstention);
        }
        fx.repo
            .record_layer2_sample(&run.run_id, &sample)
            .await
            .unwrap();
        let update = sample
            .iter()
            .find(|q| q.category == Category::Update)
            .unwrap();
        let en = sample
            .iter()
            .find(|q| q.lang == "en" && q.category == Category::SingleFact)
            .unwrap();
        let answers = format!(
            "## {}\nNo, Telegram is first since 2026-11-17.\n\n## {}\nI don't know.\n\n## {abst}\nI don't know.\n",
            update.id, en.id
        );
        // With the tool wired the evidence step would be needed: not in M2.
        assert!(fx
            .repo
            .grade_layer2(&fx.bot, &run.run_id, &answers, true)
            .await
            .is_err());
        let r = fx
            .repo
            .grade_layer2(&fx.bot, &run.run_id, &answers, false)
            .await
            .unwrap();
        assert_eq!(r.graded_on, "answer_only");
        assert!(r.passed.contains(&update.id));
        assert!(r.passed.contains(&abst));
        assert!(r.failed.contains(&en.id), "a decline fails");
        // The Dutch question got no answer: a fail.
        assert_eq!(r.failed.len(), 2, "{r:?}");
        let rows: Vec<(String, String, Option<bool>)> = sqlx::query_as(
            "SELECT graded_on, grader, pass FROM memory_test_results WHERE test_run_id = ?1 AND layer = 2",
        )
        .bind(&run.run_id)
        .fetch_all(&fx.repo.pool)
        .await
        .unwrap();
        assert_eq!(rows.len(), 4);
        assert!(rows
            .iter()
            .all(|(g, by, p)| g == "answer_only" && by == "rule" && p.is_some()));
        // Rule grades were stored; the next layer 2 sees passes as "last time".
        assert!(fx.repo.passed_last_time(&update.id, "other").await.unwrap());
    }

    #[tokio::test]
    async fn undecided_goes_to_judge_at_most_six() {
        let fx = with_owner_questions().await;
        sqlx::query("DELETE FROM memory_test_questions")
            .execute(&fx.repo.pool)
            .await
            .unwrap();
        for i in 0..8 {
            add(
                &fx,
                &format!("How long does CI take, take {i}?"),
                Category::SingleFact,
                Origin::Sleep,
            )
            .await;
        }
        let run = fx
            .repo
            .layer1(&fx.dirs, &fx.bot, Phase::After, None)
            .await
            .unwrap();
        let sample = fx.repo.sample_layer2(&fx.bot).await.unwrap();
        assert_eq!(sample.len(), 8);
        fx.repo
            .record_layer2_sample(&run.run_id, &sample)
            .await
            .unwrap();
        // "veertig minuten": neither key term appears, but it is not a decline.
        let answers: String = sample
            .iter()
            .map(|q| format!("## {}\nOngeveer veertig minuten.\n", q.id))
            .collect();
        let mut r = fx
            .repo
            .grade_layer2(&fx.bot, &run.run_id, &answers, false)
            .await
            .unwrap();
        assert_eq!(r.undecided.len(), 8);
        assert_eq!(r.to_judge.len(), JUDGE_MAX);
        let prompt = judge_prompt(&r.to_judge);
        assert!(prompt.starts_with(JUDGE_PROMPT));
        assert_eq!(
            prompt
                .matches("Given answer: Ongeveer veertig minuten.")
                .count(),
            6
        );
        assert!(prompt.contains("Expected answer: About 40 minutes on macOS."));
        // Question, expected answer and given answer only: no evidence, no file text.
        assert!(!prompt.contains("fct-ci-timing-0b22"));
        assert!(!prompt.contains("CI timing"));
        // The judge's reply is applied with grader = model.
        let verdicts: String = r
            .to_judge
            .iter()
            .enumerate()
            .map(|(i, (q, _))| {
                format!(
                    "## {}\n{}\n",
                    q.id,
                    if i % 2 == 0 { "pass" } else { "fail" }
                )
            })
            .collect();
        let n = fx
            .repo
            .apply_judge(&fx.bot, &mut r, &verdicts)
            .await
            .unwrap();
        assert_eq!(n, 6);
        assert_eq!(
            (r.passed.len(), r.failed.len(), r.undecided.len()),
            (3, 3, 2)
        );
        let by_model: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM memory_test_results WHERE test_run_id = ?1 AND grader = 'model'",
        )
        .bind(&run.run_id)
        .fetch_one(&fx.repo.pool)
        .await
        .unwrap();
        assert_eq!(by_model, 6);
    }

    #[tokio::test]
    async fn regression_is_a_fail_after_a_pass() {
        let fx = with_owner_questions().await;
        let first = fx
            .repo
            .layer1(&fx.dirs, &fx.bot, Phase::After, None)
            .await
            .unwrap();
        let sample = fx.repo.sample_layer2(&fx.bot).await.unwrap();
        fx.repo
            .record_layer2_sample(&first.run_id, &sample)
            .await
            .unwrap();
        let good: String = sample
            .iter()
            .map(|q| format!("## {}\n{}\n", q.id, q.key_terms.join(" ")))
            .collect();
        let r = fx
            .repo
            .grade_layer2(&fx.bot, &first.run_id, &good, false)
            .await
            .unwrap();
        assert_eq!(r.passed.len(), 3);
        let second = fx
            .repo
            .layer1(&fx.dirs, &fx.bot, Phase::After, None)
            .await
            .unwrap();
        fx.repo
            .record_layer2_sample(&second.run_id, &sample)
            .await
            .unwrap();
        let r = fx
            .repo
            .grade_layer2(&fx.bot, &second.run_id, "", false)
            .await
            .unwrap();
        assert_eq!(r.regressions.len(), 3);
        assert!(r
            .regressions
            .iter()
            .all(|g| g.weight == 3 && !g.files.is_empty()));
    }

    #[tokio::test]
    async fn layer2_skipped_without_change_except_weekly() {
        let fx = with_owner_questions().await;
        let now = now_ms();
        assert!(fx.repo.layer2_due(&fx.bot, now).await.unwrap(), "never run");
        let run = fx
            .repo
            .layer1(&fx.dirs, &fx.bot, Phase::After, None)
            .await
            .unwrap();
        let sample = fx.repo.sample_layer2(&fx.bot).await.unwrap();
        fx.repo
            .record_layer2_sample(&run.run_id, &sample)
            .await
            .unwrap();
        let at: i64 = sqlx::query_scalar("SELECT created_at FROM memory_test_runs WHERE id = ?1")
            .bind(&run.run_id)
            .fetch_one(&fx.repo.pool)
            .await
            .unwrap();
        assert!(!fx.repo.layer2_due(&fx.bot, at + 3_600_000).await.unwrap());
        assert!(fx.repo.layer2_due(&fx.bot, at + WEEK_MS).await.unwrap());
        sqlx::query("INSERT INTO kronbot_memory_revisions (id,kronbot_id,source,file,snapshot_path,diff,created_at) VALUES ('rev-1',?1,'run','facts/ci.md','x','',?2)")
            .bind(&fx.bot.id)
            .bind(at + 1)
            .execute(&fx.repo.pool)
            .await
            .unwrap();
        assert!(fx.repo.layer2_due(&fx.bot, at + 3_600_000).await.unwrap());
    }
}
