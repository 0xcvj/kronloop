//! The question store (spec §7.7): questions live in SQLite only, never in
//! the memory folder or any file the bot can read. Scope is `bot:<id>`.

use crate::db::Repo;
use crate::errors::{CoreError, CoreResult};
use crate::kronbot::memory::open_nofollow;
use crate::kronbot::Kronbot;
use crate::memory::frontmatter;
use crate::memory::index::{scope_of, Entity};
use crate::memory::limits::MAX_FILE_BYTES;
use crate::memory::Status;
use crate::paths::Dirs;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::Row;

/// At most this many active questions per bot (spec §7.7, cost bounds).
pub const MAX_ACTIVE: i64 = 200;
/// Share of non-owner questions kept out of every scratch folder, in tenths.
pub const HOLDOUT_TENTHS: i64 = 3;
/// `seeded_kind` of the "current state of <project>" questions.
pub const CURRENT_STATE: &str = "current_state";
/// Longest question text accepted.
pub const MAX_QUESTION_CHARS: usize = 500;
/// Longest expected answer accepted.
pub const MAX_ANSWER_CHARS: usize = 1_000;

/// LongMemEval categories (spec §7.7). `paraphrase` and `cross_language`
/// are tags, not categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    SingleFact,
    MultiSource,
    Temporal,
    Update,
    Abstention,
}

impl Category {
    pub const ALL: [Category; 5] = [
        Category::SingleFact,
        Category::MultiSource,
        Category::Temporal,
        Category::Update,
        Category::Abstention,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Category::SingleFact => "single_fact",
            Category::MultiSource => "multi_source",
            Category::Temporal => "temporal",
            Category::Update => "update",
            Category::Abstention => "abstention",
        }
    }

    pub fn parse(s: &str) -> Option<Category> {
        Category::ALL.into_iter().find(|c| c.as_str() == s)
    }
}

/// Where a question came from. Owner questions weigh 3, the rest 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Owner,
    Seeded,
    Sleep,
}

impl Origin {
    pub fn as_str(self) -> &'static str {
        match self {
            Origin::Owner => "owner",
            Origin::Seeded => "seeded",
            Origin::Sleep => "sleep",
        }
    }

    pub fn parse(s: &str) -> Option<Origin> {
        [Origin::Owner, Origin::Seeded, Origin::Sleep]
            .into_iter()
            .find(|o| o.as_str() == s)
    }

    pub fn weight(self) -> i64 {
        match self {
            Origin::Owner => 3,
            Origin::Seeded | Origin::Sleep => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Split {
    Dev,
    Holdout,
}

impl Split {
    pub fn as_str(self) -> &'static str {
        match self {
            Split::Dev => "dev",
            Split::Holdout => "holdout",
        }
    }

    pub fn parse(s: &str) -> Option<Split> {
        match s {
            "dev" => Some(Split::Dev),
            "holdout" => Some(Split::Holdout),
            _ => None,
        }
    }
}

/// `memory_test_runs.phase`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Before,
    After,
    WeeklyPriming,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Before => "before",
            Phase::After => "after",
            Phase::WeeklyPriming => "weekly_priming",
        }
    }
}

/// One stored question (a `memory_test_questions` row).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Question {
    pub id: String,
    pub category: Category,
    pub tags: Vec<String>,
    pub lang: String,
    pub text: String,
    pub answer: String,
    pub key_terms: Vec<String>,
    /// Required evidence: (entity id, its content hash when the question was stored).
    pub evidence: Vec<(String, String)>,
    pub origin: Origin,
    pub weight: i64,
    pub split: Split,
    /// `active | stale | needs_confirm | retired`.
    pub status: String,
    /// `"current_state"`, `"update"`, `"temporal"`, `"abstention"` for seeded questions.
    pub seeded_kind: Option<String>,
    /// The question this one rewords (paraphrase or other language).
    pub paraphrase_of: Option<String>,
    /// Epoch ms.
    pub created_at: i64,
}

impl Question {
    /// Ids of the required evidence.
    pub fn evidence_ids(&self) -> Vec<String> {
        self.evidence.iter().map(|(id, _)| id.clone()).collect()
    }

    /// Counted in the auto-revert score: questions that name evidence,
    /// minus `abstention` and the seeded "current state" questions (spec §7.7).
    pub fn in_revert_score(&self) -> bool {
        self.category != Category::Abstention
            && self.seeded_kind.as_deref() != Some(CURRENT_STATE)
            && !self.evidence.is_empty()
    }
}

/// Common words that open a later sentence without being a name.
const STARTERS: [&str; 24] = [
    "a", "an", "the", "no", "yes", "it", "is", "this", "that", "there", "we", "they", "since",
    "until", "and", "but", "nee", "ja", "de", "het", "een", "dit", "dat", "sinds",
];

/// All capitals (`CI`, `NL`): a name even at the start of a sentence.
/// Any other capitalised first word of an answer is not taken as a name.
fn is_acronym(token: &str) -> bool {
    token
        .chars()
        .filter(|c| c.is_alphabetic())
        .all(char::is_uppercase)
}

fn is_date(token: &str) -> bool {
    let b = token.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

/// The key terms of an answer: dates, numbers and capitalised names from
/// `answer` (the answer's first word and common sentence openers are not
/// names unless written in capitals); when `must_contain` is given (`;`-separated), those terms instead.
pub fn key_terms(answer: &str, must_contain: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let push = |t: &str, out: &mut Vec<String>| {
        let t = t.trim();
        if !t.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(t)) {
            out.push(t.to_string());
        }
    };
    if let Some(mc) = must_contain.filter(|m| !m.trim().is_empty()) {
        for t in mc.split(';') {
            push(t, &mut out);
        }
        return out;
    }
    let mut sentence_start = true;
    let mut first_word = true;
    for raw in answer.split_whitespace() {
        let token = raw.trim_matches(|c: char| !(c.is_alphanumeric() || c == '-' || c == '.'));
        let token = token.trim_end_matches('.').trim_start_matches('-');
        let ends_sentence = raw.ends_with(['.', '!', '?', ':']);
        let number = is_date(token) || token.chars().any(|c| c.is_ascii_digit());
        let opener = (first_word && !is_acronym(token))
            || (sentence_start && STARTERS.contains(&token.to_lowercase().as_str()));
        let name = token.chars().next().is_some_and(char::is_uppercase)
            && token.chars().count() >= 2
            && !opener;
        if number || name {
            push(token, &mut out);
        }
        sentence_start = ends_sentence;
        first_word = false;
    }
    out
}

/// True when every term appears in `text` (case-insensitive).
pub fn terms_in(text: &str, terms: &[String]) -> bool {
    let lower = text.to_lowercase();
    terms.iter().all(|t| lower.contains(&t.to_lowercase()))
}

/// The terms of `terms` that do not appear in `text`.
pub fn missing_terms(text: &str, terms: &[String]) -> Vec<String> {
    let lower = text.to_lowercase();
    terms
        .iter()
        .filter(|t| !lower.contains(&t.to_lowercase()))
        .cloned()
        .collect()
}

/// A stable id: the same question of the same origin in the same scope is
/// the same row, so storing it twice changes nothing.
pub fn question_id(scope: &str, origin: Origin, text: &str) -> String {
    let norm: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let h = Sha256::digest(format!("{scope}\n{}\n{norm}", origin.as_str()).as_bytes());
    format!("q-{}", &format!("{h:x}")[..16])
}

/// Reads `rel` (relative to `dir`, `/`-separated) once through a no-follow,
/// size-capped handle: `dir` and every folder on the way are real
/// directories, the file is a regular file of at most `MAX_FILE_BYTES`,
/// and the text is UTF-8. `None` otherwise. The memory folder is writable
/// by the bot, so a link or an oversized file is never followed or read.
pub(crate) fn read_nofollow_capped(dir: &std::path::Path, rel: &str) -> Option<String> {
    use std::io::Read as _;
    let real_dir = |p: &std::path::Path| {
        std::fs::symlink_metadata(p)
            .map(|m| m.file_type().is_dir())
            .unwrap_or(false)
    };
    if !real_dir(dir) || rel.is_empty() || rel.starts_with('/') {
        return None;
    }
    let parts: Vec<&str> = rel.split('/').collect();
    if parts
        .iter()
        .any(|c| c.is_empty() || *c == "." || *c == "..")
    {
        return None;
    }
    let mut at = dir.to_path_buf();
    for part in &parts[..parts.len() - 1] {
        at.push(part);
        if !real_dir(&at) {
            return None;
        }
    }
    let path = dir.join(rel);
    let file = open_nofollow(&path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// The whole text of a knowledge file as it is on disk, read once through
/// [`read_nofollow_capped`], when it still carries `e.id`. A test read: no
/// use event is written.
pub(crate) fn entity_text(memory_dir: &std::path::Path, e: &Entity) -> Option<String> {
    let text = read_nofollow_capped(memory_dir, &e.path)?;
    let (fm, _) = frontmatter::parse(&text).ok()?;
    (fm.id.as_deref() == Some(e.id.as_str())).then_some(text)
}

/// Layout 1 bots are never touched by the memory test.
pub(crate) fn ensure_layout2(bot: &Kronbot) -> CoreResult<()> {
    if bot.memory_layout != 2 {
        return Err(CoreError::Validation {
            field: "memory_layout".into(),
            message: format!(
                "the memory test needs layout 2; {} is on layout 1",
                bot.slug
            ),
        });
    }
    Ok(())
}

const QUESTION_COLS: &str = "id, category, tags, lang, text, answer, key_terms, evidence, origin, \
    weight, split, status, seeded_kind, paraphrase_of, created_at";

fn question_from_row(row: &sqlx::sqlite::SqliteRow) -> CoreResult<Question> {
    let bad = |what: &str, v: &str| {
        CoreError::Internal(format!("bad memory_test_questions.{what} `{v}`"))
    };
    let category: String = row.try_get("category")?;
    let origin: String = row.try_get("origin")?;
    let split: String = row.try_get("split")?;
    let tags: String = row.try_get("tags")?;
    let key_terms: String = row.try_get("key_terms")?;
    let evidence: String = row.try_get("evidence")?;
    Ok(Question {
        id: row.try_get("id")?,
        category: Category::parse(&category).ok_or_else(|| bad("category", &category))?,
        tags: serde_json::from_str(&tags).unwrap_or_default(),
        lang: row.try_get("lang")?,
        text: row.try_get("text")?,
        answer: row.try_get("answer")?,
        key_terms: serde_json::from_str(&key_terms).unwrap_or_default(),
        evidence: serde_json::from_str(&evidence).unwrap_or_default(),
        origin: Origin::parse(&origin).ok_or_else(|| bad("origin", &origin))?,
        weight: row.try_get("weight")?,
        split: Split::parse(&split).ok_or_else(|| bad("split", &split))?,
        status: row.try_get("status")?,
        seeded_kind: row.try_get("seeded_kind")?,
        paraphrase_of: row.try_get("paraphrase_of")?,
        created_at: row.try_get("created_at")?,
    })
}

/// A question about to be stored; id, weight, split, status and time are
/// filled in by [`Repo::store_question`].
#[derive(Debug, Clone, PartialEq)]
pub struct NewQuestion {
    pub category: Category,
    pub tags: Vec<String>,
    pub lang: String,
    pub text: String,
    pub answer: String,
    pub key_terms: Vec<String>,
    pub evidence: Vec<(String, String)>,
    pub origin: Origin,
    pub seeded_kind: Option<String>,
    pub paraphrase_of: Option<String>,
}

/// One `memory_test_runs` row, for the owner's history. `per_category` is
/// the stored JSON: for layer 1, `{category: [passed, total]}`; for a weekly
/// priming check, its two arms.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TestRunRow {
    pub id: String,
    pub consolidation_id: Option<String>,
    /// `before | after | weekly_priming`.
    pub phase: String,
    pub per_category: serde_json::Value,
    pub weighted_score: Option<f64>,
    pub revert_score: Option<f64>,
    pub evidence_intact: Option<f64>,
    pub on_read_path: Option<f64>,
    pub priming_recall: Option<f64>,
    pub fts_recall_at_5: Option<f64>,
    pub duration_ms: Option<i64>,
    pub created_at: i64,
}

/// One failed question of the newest test run with results
/// ([`Repo::latest_failing_questions`]). Deliberately without the answer,
/// key terms or evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FailingQuestion {
    pub question_id: String,
    pub text: String,
    /// `single_fact | multi_source | temporal | update | abstention`.
    pub category: String,
    /// 1 = can the evidence be reached; 2 = can the bot answer.
    pub layer: i64,
    pub run_id: String,
    /// The run's time, epoch ms.
    pub run_at: i64,
}

/// Evidence entity ids that hold `id`'s current answer, following
/// `superseded_by` to the end of the chain (at most 16 steps).
pub(crate) fn successor<'a>(entities: &'a [Entity], id: &str) -> Option<&'a Entity> {
    let mut cur = entities.iter().find(|e| e.id == id)?;
    let mut steps = 0;
    while let Some(next) = cur.superseded_by.as_deref() {
        match entities.iter().find(|e| e.id == next) {
            Some(n) if steps < 16 => {
                cur = n;
                steps += 1;
            }
            _ => break,
        }
    }
    (cur.id != id).then_some(cur)
}

/// True when `e` was replaced: superseded (or retired) with a successor that exists.
pub(crate) fn replaced(entities: &[Entity], e: &Entity) -> bool {
    matches!(
        e.status,
        Status::Superseded | Status::Retired | Status::Archived
    ) && successor(entities, &e.id).is_some()
}

impl Repo {
    /// Questions of a bot, oldest first. `status` `None` means every status.
    pub async fn list_test_questions(
        &self,
        bot_id: &str,
        status: Option<&str>,
    ) -> CoreResult<Vec<Question>> {
        let rows = sqlx::query(&format!(
            "SELECT {QUESTION_COLS} FROM memory_test_questions WHERE scope = ?1 \
             AND (?2 IS NULL OR status = ?2) ORDER BY created_at, id"
        ))
        .bind(scope_of(bot_id))
        .bind(status)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(question_from_row).collect()
    }

    pub async fn get_test_question(&self, id: &str) -> CoreResult<Option<Question>> {
        let row = sqlx::query(&format!(
            "SELECT {QUESTION_COLS} FROM memory_test_questions WHERE id = ?1"
        ))
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        row.as_ref().map(question_from_row).transpose()
    }

    /// The split for the next non-owner question: hold-out whenever that
    /// keeps hold-outs at or under 30% of the active non-owner questions.
    async fn next_split(&self, scope: &str, origin: Origin) -> CoreResult<Split> {
        if origin == Origin::Owner {
            return Ok(Split::Dev);
        }
        let (total, holdout): (i64, i64) = sqlx::query_as(
            "SELECT count(*), coalesce(sum(split = 'holdout'), 0) FROM memory_test_questions \
             WHERE scope = ?1 AND origin != 'owner' AND status = 'active'",
        )
        .bind(scope)
        .fetch_one(&self.pool)
        .await?;
        Ok(if (holdout + 1) * 10 <= (total + 1) * HOLDOUT_TENTHS {
            Split::Holdout
        } else {
            Split::Dev
        })
    }

    /// Stores one question. `Ok(None)` when the same question (same scope,
    /// origin and wording) is already there: nothing changes.
    pub async fn store_question(
        &self,
        bot_id: &str,
        q: NewQuestion,
        now: i64,
    ) -> CoreResult<Option<String>> {
        let scope = scope_of(bot_id);
        let id = question_id(&scope, q.origin, &q.text);
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM memory_test_questions WHERE id = ?1)")
                .bind(&id)
                .fetch_one(&self.pool)
                .await?;
        if exists {
            return Ok(None);
        }
        let split = self.next_split(&scope, q.origin).await?;
        let paraphrase_of = match q.paraphrase_of {
            Some(p) => self.get_test_question(&p).await?.map(|q| q.id),
            None => None,
        };
        sqlx::query(
            "INSERT OR IGNORE INTO memory_test_questions(id, scope, category, tags, lang, text, \
               answer, key_terms, evidence, origin, weight, split, status, paraphrase_of, \
               seeded_kind, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 'active', ?13, ?14, ?15)",
        )
        .bind(&id)
        .bind(&scope)
        .bind(q.category.as_str())
        .bind(serde_json::to_string(&q.tags).unwrap_or_else(|_| "[]".into()))
        .bind(&q.lang)
        .bind(&q.text)
        .bind(&q.answer)
        .bind(serde_json::to_string(&q.key_terms).unwrap_or_else(|_| "[]".into()))
        .bind(serde_json::to_string(&q.evidence).unwrap_or_else(|_| "[]".into()))
        .bind(q.origin.as_str())
        .bind(q.origin.weight())
        .bind(split.as_str())
        .bind(paraphrase_of)
        .bind(&q.seeded_kind)
        .bind(now)
        .execute(&self.pool)
        .await?;
        self.enforce_question_cap(bot_id).await?;
        Ok(Some(id))
    }

    /// At most [`MAX_ACTIVE`] active questions: the oldest sleep-written
    /// retire first, then the oldest seeded. Owner questions never retire
    /// automatically.
    pub async fn enforce_question_cap(&self, bot_id: &str) -> CoreResult<u64> {
        let scope = scope_of(bot_id);
        let active: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM memory_test_questions WHERE scope = ?1 AND status = 'active'",
        )
        .bind(&scope)
        .fetch_one(&self.pool)
        .await?;
        let mut over = active - MAX_ACTIVE;
        let mut retired = 0;
        for origin in ["sleep", "seeded"] {
            if over <= 0 {
                break;
            }
            let done = sqlx::query(
                "UPDATE memory_test_questions SET status = 'retired' WHERE id IN ( \
                   SELECT id FROM memory_test_questions WHERE scope = ?1 AND status = 'active' \
                   AND origin = ?2 ORDER BY created_at, id LIMIT ?3)",
            )
            .bind(&scope)
            .bind(origin)
            .bind(over)
            .execute(&self.pool)
            .await?
            .rows_affected();
            over -= done as i64;
            retired += done;
        }
        Ok(retired)
    }

    /// One bot's memory test runs (`memory_test_runs`), newest first, at most
    /// `limit`. Read-only.
    pub async fn list_test_runs(&self, bot_id: &str, limit: i64) -> CoreResult<Vec<TestRunRow>> {
        let rows = sqlx::query(
            "SELECT id, consolidation_id, phase, per_category, weighted_score, revert_score, \
               evidence_intact, on_read_path, priming_recall, fts_recall_at_5, duration_ms, \
               created_at FROM memory_test_runs WHERE bot_id = ?1 \
             ORDER BY created_at DESC, rowid DESC LIMIT ?2",
        )
        .bind(bot_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                let per: String = r.try_get("per_category")?;
                Ok(TestRunRow {
                    id: r.try_get("id")?,
                    consolidation_id: r.try_get("consolidation_id")?,
                    phase: r.try_get("phase")?,
                    per_category: serde_json::from_str(&per).unwrap_or(serde_json::Value::Null),
                    weighted_score: r.try_get("weighted_score")?,
                    revert_score: r.try_get("revert_score")?,
                    evidence_intact: r.try_get("evidence_intact")?,
                    on_read_path: r.try_get("on_read_path")?,
                    priming_recall: r.try_get("priming_recall")?,
                    fts_recall_at_5: r.try_get("fts_recall_at_5")?,
                    duration_ms: r.try_get("duration_ms")?,
                    created_at: r.try_get("created_at")?,
                })
            })
            .collect()
    }

    /// The questions that failed in the bot's newest test run that has
    /// results (`memory_test_results`), one row per failed layer. A result
    /// with no verdict (`pass` NULL) is not a fail. Read-only; no answer, key
    /// terms or evidence, so the owner sees which questions fail and nothing
    /// a bot could learn from.
    pub async fn latest_failing_questions(&self, bot_id: &str) -> CoreResult<Vec<FailingQuestion>> {
        let rows = sqlx::query(
            "SELECT q.id, q.text, q.category, r.layer, t.id AS run_id, t.created_at              FROM memory_test_results r              JOIN memory_test_runs t ON t.id = r.test_run_id              JOIN memory_test_questions q ON q.id = r.question_id              WHERE r.test_run_id = (                SELECT t2.id FROM memory_test_runs t2 WHERE t2.bot_id = ?1                AND EXISTS (SELECT 1 FROM memory_test_results r2 WHERE r2.test_run_id = t2.id)                ORDER BY t2.created_at DESC, t2.rowid DESC LIMIT 1)              AND r.pass = 0              ORDER BY q.category, q.created_at, q.id, r.layer",
        )
        .bind(bot_id)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(FailingQuestion {
                    question_id: r.try_get("id")?,
                    text: r.try_get("text")?,
                    category: r.try_get("category")?,
                    layer: r.try_get("layer")?,
                    run_id: r.try_get("run_id")?,
                    run_at: r.try_get("created_at")?,
                })
            })
            .collect()
    }

    pub async fn set_question_status(&self, id: &str, status: &str) -> CoreResult<()> {
        sqlx::query("UPDATE memory_test_questions SET status = ?2 WHERE id = ?1")
            .bind(id)
            .bind(status)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Checks a cited answer against memory: every source id exists and the
    /// key terms appear in the cited files' text. Returns the evidence with
    /// the files' current hashes, or the reason it was refused.
    pub async fn check_evidence(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        sources: &[String],
        terms: &[String],
    ) -> CoreResult<Result<Vec<(String, String)>, String>> {
        let memory_dir = dirs.kronbot_memory_dir(&bot.id);
        let mut evidence = Vec::new();
        let mut text = String::new();
        for id in sources {
            let Some(e) = self.get_entity(&bot.id, id).await? else {
                return Ok(Err(format!("unknown id `{id}`")));
            };
            let Some(t) = entity_text(&memory_dir, &e) else {
                return Ok(Err(format!("the file of `{id}` cannot be read")));
            };
            text.push_str(&t);
            text.push('\n');
            evidence.push((e.id.clone(), e.content_hash.clone()));
        }
        let missing = missing_terms(&text, terms);
        if !missing.is_empty() {
            return Ok(Err(format!(
                "key terms not in the cited file: {}",
                missing.join("; ")
            )));
        }
        Ok(Ok(evidence))
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use crate::memory::index::test_support::Fixture;

    /// The index fixture with the bot on layout 2.
    pub async fn fixture2() -> Fixture {
        let mut fx = Fixture::new().await;
        sqlx::query("UPDATE kronbots SET memory_layout = 2 WHERE id = ?1")
            .bind(&fx.bot.id)
            .execute(&fx.repo.pool)
            .await
            .unwrap();
        fx.bot = fx.repo.get_kronbot(&fx.bot.id).await.unwrap();
        fx
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn list_test_runs_newest_first_with_per_category() {
        let fx = test_support::fixture2().await;
        assert!(fx
            .repo
            .list_test_runs(&fx.bot.id, 10)
            .await
            .unwrap()
            .is_empty());
        for (id, at, per) in [("r1", 1_i64, r#"{"update":[1,2]}"#), ("r2", 2, "{}")] {
            sqlx::query(
                "INSERT INTO memory_test_runs(id, bot_id, phase, per_category, weighted_score, created_at) \
                 VALUES (?1, ?2, 'after', ?3, 50.0, ?4)",
            )
            .bind(id)
            .bind(&fx.bot.id)
            .bind(per)
            .bind(at)
            .execute(&fx.repo.pool)
            .await
            .unwrap();
        }
        let runs = fx.repo.list_test_runs(&fx.bot.id, 10).await.unwrap();
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].id, "r2");
        assert_eq!(runs[1].per_category["update"][1], 2);
        assert_eq!(runs[1].weighted_score, Some(50.0));
        assert_eq!(
            fx.repo.list_test_runs(&fx.bot.id, 1).await.unwrap().len(),
            1
        );
    }

    #[tokio::test]
    async fn latest_failing_questions_lists_fails_of_newest_run_only() {
        let fx = test_support::fixture2().await;
        let scope = scope_of(&fx.bot.id);
        assert!(fx
            .repo
            .latest_failing_questions(&fx.bot.id)
            .await
            .unwrap()
            .is_empty());
        for (id, text, category) in [
            ("q1", "First?", "single_fact"),
            ("q2", "Second?", "update"),
            ("q3", "Third?", "temporal"),
        ] {
            sqlx::query(
                "INSERT INTO memory_test_questions(id, scope, category, lang, text, answer, origin,                  weight, split, created_at) VALUES (?1, ?2, ?3, 'en', ?4, 'secret answer', 'owner', 3, 'dev', 1)",
            )
            .bind(id)
            .bind(&scope)
            .bind(category)
            .bind(text)
            .execute(&fx.repo.pool)
            .await
            .unwrap();
        }
        // r1 older with fails; r2 newest with results; r3 newer still but without results.
        for (id, at) in [("r1", 1_i64), ("r2", 2), ("r3", 3)] {
            sqlx::query(
                "INSERT INTO memory_test_runs(id, bot_id, phase, created_at) VALUES (?1, ?2, 'after', ?3)",
            )
            .bind(id)
            .bind(&fx.bot.id)
            .bind(at)
            .execute(&fx.repo.pool)
            .await
            .unwrap();
        }
        for (run, q, layer, pass) in [
            ("r1", "q1", 1_i64, Some(0_i64)),
            ("r1", "q3", 1, Some(0)),
            ("r2", "q1", 1, Some(1)),
            ("r2", "q2", 1, Some(1)),
            ("r2", "q2", 2, Some(0)),
            ("r2", "q3", 1, None),
        ] {
            sqlx::query(
                "INSERT INTO memory_test_results(test_run_id, question_id, layer, pass, graded_on, grader)                  VALUES (?1, ?2, ?3, ?4, 'answer_only', 'rule')",
            )
            .bind(run)
            .bind(q)
            .bind(layer)
            .bind(pass)
            .execute(&fx.repo.pool)
            .await
            .unwrap();
        }
        let failing = fx.repo.latest_failing_questions(&fx.bot.id).await.unwrap();
        assert_eq!(
            failing,
            vec![FailingQuestion {
                question_id: "q2".into(),
                text: "Second?".into(),
                category: "update".into(),
                layer: 2,
                run_id: "r2".into(),
                run_at: 2,
            }]
        );
        let json = serde_json::to_string(&failing).unwrap();
        assert!(!json.contains("secret answer"));
    }

    #[test]
    fn key_terms_dates_numbers_names() {
        assert_eq!(
            key_terms(
                "No. Telegram is the first chat channel since 2026-11-17.",
                None
            ),
            vec!["Telegram", "2026-11-17"]
        );
        assert_eq!(
            key_terms("CI takes 40 minutes on macOS.", None),
            vec!["CI", "40"]
        );
        assert_eq!(
            key_terms("ignored", Some("Telegram; 2026-11-17")),
            vec!["Telegram", "2026-11-17"]
        );
        assert_eq!(key_terms("I don't know.", None), Vec::<String>::new());
    }
}
