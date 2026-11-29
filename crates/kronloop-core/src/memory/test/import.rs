//! The owner's question file (spec §7.7): strict parse, per-block report,
//! idempotent import, and the export in the same format.
//!
//! `parse_question_file` also reads the `QUIZ.md` a sleep model writes, so
//! it must be safe on any text: it never panics, reports per block with the
//! line number, skips a bad block and carries on.

use super::questions::{
    key_terms, Category, NewQuestion, Origin, Question, MAX_ANSWER_CHARS, MAX_QUESTION_CHARS,
};
use crate::db::Repo;
use crate::errors::{CoreError, CoreResult};
use crate::kronbot::Kronbot;
use crate::memory::index::is_valid_id;
use crate::memory::sleep::now_ms;
use crate::paths::Dirs;
use std::path::{Path, PathBuf};

/// A question file larger than this is refused whole.
pub const MAX_FILE_BYTES: u64 = 256 * 1024;
/// At most this many blocks are read from one file.
pub const MAX_BLOCKS: usize = 400;

/// One parsed block, before it is checked against memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftQuestion {
    /// The block name, `"Q3"`.
    pub block: String,
    /// Line of the `## Qn` header (1-based).
    pub line: usize,
    pub category: Category,
    pub lang: String,
    pub question: String,
    pub answer: String,
    /// `must_contain:` as written (`;`-separated), when not empty.
    pub must_contain: Option<String>,
    pub sources: Vec<String>,
    /// `keep: no` means: skip this block on import.
    pub keep: bool,
}

impl DraftQuestion {
    pub fn key_terms(&self) -> Vec<String> {
        key_terms(&self.answer, self.must_contain.as_deref())
    }
}

/// What import did with one block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Imported {
    /// Stored as a new owner question.
    New,
    /// The same question was already there; nothing changed.
    AlreadyThere,
    /// `keep: no`.
    Skipped,
}

/// One report line per block: imported (or skipped), or rejected with the
/// line and the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportLine {
    pub block: String,
    pub line: usize,
    pub result: Result<Imported, String>,
}

const KEYS: [&str; 7] = [
    "category",
    "lang",
    "question",
    "answer",
    "must_contain",
    "sources",
    "keep",
];

/// Strips an inline `# comment` (a `#` after whitespace, followed by
/// whitespace or the end of the line).
fn strip_comment(value: &str) -> &str {
    let bytes = value.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'#'
            && i > 0
            && bytes[i - 1].is_ascii_whitespace()
            && bytes.get(i + 1).is_none_or(|n| n.is_ascii_whitespace())
        {
            return value[..i].trim_end();
        }
    }
    value.trim_end()
}

fn split_sources(s: &str) -> Vec<String> {
    s.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

struct RawBlock {
    name: String,
    line: usize,
    /// (line, key, value)
    fields: Vec<(usize, String, String)>,
    /// First structural problem inside the block.
    error: Option<(usize, String)>,
}

/// Parses a block from its fields. Errors carry the line of the problem.
fn build(b: &RawBlock) -> Result<DraftQuestion, (usize, String)> {
    if let Some(e) = &b.error {
        return Err(e.clone());
    }
    let get = |key: &str| b.fields.iter().find(|(_, k, _)| k == key);
    let need = |key: &str| -> Result<(usize, String), (usize, String)> {
        match get(key) {
            Some((l, _, v)) => Ok((*l, v.clone())),
            None => Err((b.line, format!("missing `{key}:`"))),
        }
    };
    let (l, category) = need("category")?;
    let category = Category::parse(&category).ok_or_else(|| {
        (
            l,
            format!(
                "unknown category `{category}` (single_fact | multi_source | temporal | update | abstention)"
            ),
        )
    })?;
    let (l, lang) = need("lang")?;
    if lang != "en" && lang != "nl" {
        return Err((l, format!("unknown lang `{lang}` (en | nl)")));
    }
    let (l, question) = need("question")?;
    if question.is_empty() {
        return Err((l, "empty question".into()));
    }
    if question.chars().count() > MAX_QUESTION_CHARS {
        return Err((
            l,
            format!("question longer than {MAX_QUESTION_CHARS} characters"),
        ));
    }
    let (l, answer) = need("answer")?;
    if answer.is_empty() {
        return Err((l, "empty answer".into()));
    }
    if answer.chars().count() > MAX_ANSWER_CHARS {
        return Err((
            l,
            format!("answer longer than {MAX_ANSWER_CHARS} characters"),
        ));
    }
    let must_contain = get("must_contain")
        .map(|(_, _, v)| v.clone())
        .filter(|v| !v.trim().is_empty());
    let (l, sources) = need("sources")?;
    let sources = split_sources(&sources);
    if let Some(bad) = sources.iter().find(|s| !is_valid_id(s)) {
        return Err((l, format!("`{bad}` is not a memory id")));
    }
    if category == Category::Abstention && !sources.is_empty() {
        return Err((l, "an abstention question cites no sources".into()));
    }
    if category != Category::Abstention && sources.is_empty() {
        return Err((l, "no sources: cite the ids that hold the answer".into()));
    }
    let keep = match get("keep") {
        None => true,
        Some((l, _, v)) => match v.as_str() {
            "yes" => true,
            "no" => false,
            other => return Err((*l, format!("keep must be yes or no, not `{other}`"))),
        },
    };
    let draft = DraftQuestion {
        block: b.name.clone(),
        line: b.line,
        category,
        lang,
        question,
        answer,
        must_contain,
        sources,
        keep,
    };
    if keep && category != Category::Abstention && draft.key_terms().is_empty() {
        return Err((
            b.line,
            "no key terms in the answer (dates, numbers, names): add must_contain".into(),
        ));
    }
    Ok(draft)
}

fn raw_blocks(text: &str) -> (Vec<RawBlock>, Vec<(usize, String)>) {
    let mut blocks: Vec<RawBlock> = Vec::new();
    let mut stray: Vec<(usize, String)> = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let line = raw.trim_start_matches('\u{feff}').trim();
        if let Some(head) = line.strip_prefix("## ") {
            if blocks.len() == MAX_BLOCKS {
                stray.push((
                    n,
                    format!("more than {MAX_BLOCKS} blocks; the rest is ignored"),
                ));
                break;
            }
            let name = strip_comment(head).trim().to_string();
            let ok = name.strip_prefix('Q').is_some_and(|d| {
                !d.is_empty() && d.len() <= 6 && d.bytes().all(|c| c.is_ascii_digit())
            });
            let mut block = RawBlock {
                name: name.chars().take(20).collect(),
                line: n,
                fields: Vec::new(),
                error: None,
            };
            if !ok {
                block.error = Some((
                    n,
                    format!("block header must be `## Q<n>`, not `## {}`", block.name),
                ));
            } else if blocks.iter().any(|b| b.name == block.name) {
                block.error = Some((n, format!("block `{}` appears twice", block.name)));
            }
            blocks.push(block);
            continue;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(block) = blocks.last_mut() else {
            stray.push((n, "text before the first `## Q<n>` block".into()));
            continue;
        };
        if block.error.is_some() {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            block.error = Some((n, "expected `key: value`".into()));
            continue;
        };
        let key = key.trim();
        if !KEYS.contains(&key) {
            block.error = Some((
                n,
                format!("unknown key `{}`", key.chars().take(40).collect::<String>()),
            ));
            continue;
        }
        if block.fields.iter().any(|(_, k, _)| k == key) {
            block.error = Some((n, format!("`{key}:` appears twice")));
            continue;
        }
        let value = strip_comment(value.trim()).trim().to_string();
        block.fields.push((n, key.to_string(), value));
    }
    (blocks, stray)
}

/// One parsed block, or the line of the problem and the reason.
pub type ParsedBlock = Result<DraftQuestion, (usize, String)>;

/// Parses blocks with their names and header lines. Text outside any block
/// is reported under the block name `""`.
pub(crate) fn parse_blocks(text: &str) -> Vec<(String, usize, ParsedBlock)> {
    let (blocks, stray) = raw_blocks(text);
    let mut out: Vec<(String, usize, ParsedBlock)> = stray
        .into_iter()
        .map(|(n, why)| (String::new(), n, Err((n, why))))
        .collect();
    for b in &blocks {
        out.push((b.name.clone(), b.line, build(b)));
    }
    out
}

/// Strict parse of the spec §7.7 block format. One entry per block (and
/// one per stray line outside any block): the draft, or the line of the
/// problem and the reason.
pub fn parse_question_file(text: &str) -> Vec<ParsedBlock> {
    parse_blocks(text).into_iter().map(|(_, _, r)| r).collect()
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Writes questions in the import format: the export, and the draft template.
pub fn render_question_file(bot_slug: &str, qs: &[Question]) -> String {
    let mut out = format!(
        "# Memory test questions for {}. Lines starting with # are ignored.\n",
        one_line(bot_slug)
    );
    for (i, q) in qs.iter().enumerate() {
        out.push_str(&format!("\n## Q{}\n", i + 1));
        out.push_str(&format!(
            "category: {}        # single_fact | multi_source | temporal | update | abstention\n",
            q.category.as_str()
        ));
        out.push_str(&format!("lang: {}                # en | nl\n", q.lang));
        out.push_str(&format!("question: {}\n", one_line(&q.text)));
        out.push_str(&format!("answer: {}\n", one_line(&q.answer)));
        out.push_str(&format!(
            "must_contain: {}     # optional; taken from the answer when empty\n",
            q.key_terms
                .iter()
                .map(|t| one_line(t))
                .collect::<Vec<_>>()
                .join("; ")
        ));
        out.push_str(&format!(
            "sources: {}       # ids that hold the answer; empty for abstention\n",
            q.evidence_ids().join(", ")
        ));
        out.push_str("keep: yes               # no = skip this block on import\n");
    }
    out
}

fn read_question_file(path: &Path) -> CoreResult<String> {
    use std::io::Read as _;
    let invalid = |why: &str| CoreError::Validation {
        field: "path".into(),
        message: format!("{} {why}", path.display()),
    };
    // One handle: a link is refused, the size is capped on what is read.
    let file = crate::kronbot::memory::open_nofollow(path)
        .map_err(|_| invalid("is not a regular file"))?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(invalid("is not a regular file"));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(invalid(&format!("is larger than {MAX_FILE_BYTES} bytes")));
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(invalid(&format!("is larger than {MAX_FILE_BYTES} bytes")));
    }
    String::from_utf8(bytes).map_err(|_| invalid("is not UTF-8 text"))
}

/// `<owner dir>/test-drafts/imported/<name>`, with a number added when
/// that name is taken.
fn imported_target(dirs: &Dirs, path: &Path) -> PathBuf {
    let dir = dirs.owner_dir().join("test-drafts").join("imported");
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "questions.md".into());
    let mut target = dir.join(&name);
    let mut n = 2;
    while target.exists() {
        let (stem, ext) = match name.rsplit_once('.') {
            Some((s, e)) => (s.to_string(), format!(".{e}")),
            None => (name.clone(), String::new()),
        };
        target = dir.join(format!("{stem}-{n}{ext}"));
        n += 1;
    }
    target
}

impl Repo {
    /// Imports the owner's question file: strict parse, a report line per
    /// block. Imported questions are origin `owner`, weight 3. Importing the
    /// same file twice changes nothing. `dry_run` checks everything and
    /// writes nothing; a real import then moves the file to
    /// `<owner dir>/test-drafts/imported/`.
    pub async fn import_questions(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        path: &Path,
        dry_run: bool,
    ) -> CoreResult<Vec<ImportLine>> {
        super::questions::ensure_layout2(bot)?;
        let text = read_question_file(path)?;
        let now = now_ms();
        let existing: Vec<String> = self
            .list_test_questions(&bot.id, None)
            .await?
            .into_iter()
            .map(|q| q.id)
            .collect();
        let scope = crate::memory::index::scope_of(&bot.id);
        let mut report = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        for (block, line, parsed) in parse_blocks(&text) {
            let d = match parsed {
                Err((l, why)) => {
                    report.push(ImportLine {
                        block,
                        line: l,
                        result: Err(why),
                    });
                    continue;
                }
                Ok(d) => d,
            };
            if !d.keep {
                report.push(ImportLine {
                    block,
                    line,
                    result: Ok(Imported::Skipped),
                });
                continue;
            }
            let terms = d.key_terms();
            let evidence = match self.check_evidence(dirs, bot, &d.sources, &terms).await? {
                Ok(ev) => ev,
                Err(why) => {
                    report.push(ImportLine {
                        block,
                        line,
                        result: Err(why),
                    });
                    continue;
                }
            };
            let id = super::questions::question_id(&scope, Origin::Owner, &d.question);
            let repeat = seen.contains(&id);
            seen.push(id.clone());
            let result = if existing.contains(&id) || repeat {
                Ok(Imported::AlreadyThere)
            } else if dry_run {
                Ok(Imported::New)
            } else {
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
                            origin: Origin::Owner,
                            seeded_kind: None,
                            paraphrase_of: None,
                        },
                        now,
                    )
                    .await?;
                Ok(if stored.is_some() {
                    Imported::New
                } else {
                    Imported::AlreadyThere
                })
            };
            report.push(ImportLine {
                block,
                line,
                result,
            });
        }
        if !dry_run {
            let target = imported_target(dirs, path);
            if let Some(dir) = target.parent() {
                std::fs::create_dir_all(dir)?;
            }
            if std::fs::rename(path, &target).is_err() {
                std::fs::copy(path, &target)?;
                std::fs::remove_file(path)?;
            }
        }
        Ok(report)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::questions::test_support::fixture2;
    use super::*;
    use crate::memory::index::test_support::{fm, ms, Fixture};

    const OLD: &str = "2026-01-01T00:00:00Z";

    pub(crate) fn fixture_text(name: &str) -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/test-questions")
            .join(name);
        std::fs::read_to_string(path).unwrap()
    }

    /// Memory the question fixtures cite.
    pub(crate) async fn memory() -> Fixture {
        let fx = fixture2().await;
        fx.write(
            "decisions/telegram.md",
            &fm(
                "dec-telegram-first-3c1a",
                "decision",
                "Telegram is the first chat channel",
                OLD,
                "valid_from: 2026-11-17\n",
            ),
            "## Decision\nTelegram first, since 2026-11-17.\n## Why\nPhones are always near.\n",
        );
        fx.write(
            "facts/ci.md",
            &fm("fct-ci-timing-0b22", "fact", "CI timing", OLD, ""),
            "- CI on macOS takes 40 minutes\n",
        );
        fx.refresh(
            &["decisions/telegram.md".into(), "facts/ci.md".into()],
            ms("2026-11-20T00:00:00Z"),
        )
        .await;
        fx
    }

    fn draft_file(fx: &Fixture, name: &str) -> PathBuf {
        let dir = fx.dirs.owner_dir().join("test-drafts");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, fixture_text(name)).unwrap();
        path
    }

    async fn count(fx: &Fixture) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM memory_test_questions")
            .fetch_one(&fx.repo.pool)
            .await
            .unwrap()
    }

    #[test]
    fn parse_never_panics_on_junk() {
        for junk in [
            "",
            "## ",
            "##",
            "## Q",
            "## Q1\n:",
            "## Q1\ncategory",
            "\u{feff}## Q1\nlang: nl # c\n",
            "## Q1\nquestion: ü # ünïcode\n## Q1\n",
            "random text\n## Qx\nfoo: bar\n",
            "## Q99999999999\n",
        ] {
            let _ = parse_question_file(junk);
        }
        let all = parse_question_file(&"## Q1\nkeep: yes\n".repeat(1000));
        assert!(all.len() <= MAX_BLOCKS + 1);
    }

    #[tokio::test]
    async fn import_reports_per_block_bad_block_skipped_with_line() {
        let fx = memory().await;
        let path = draft_file(&fx, "mixed.md");
        let report = fx
            .repo
            .import_questions(&fx.dirs, &fx.bot, &path, false)
            .await
            .unwrap();
        let by = |b: &str| report.iter().find(|l| l.block == b).unwrap().clone();
        assert_eq!(report.len(), 5, "{report:?}");
        assert_eq!(by("Q1").result, Ok(Imported::New));
        let q2 = by("Q2");
        assert_eq!(q2.line, 18, "{q2:?}");
        assert!(q2.result.unwrap_err().contains("unknown category"));
        assert_eq!(
            by("Q3").result,
            Ok(Imported::New),
            "the block after a bad one still imports"
        );
        assert_eq!(by("Q4").result, Ok(Imported::Skipped));
        let q5 = by("Q5");
        assert_eq!(q5.line, 41);
        assert!(q5.result.unwrap_err().contains("unknown key"));
        assert_eq!(count(&fx).await, 2);
        // The file moved to test-drafts/imported/.
        assert!(!path.exists());
        assert!(fx
            .dirs
            .owner_dir()
            .join("test-drafts/imported/mixed.md")
            .is_file());
    }

    #[tokio::test]
    async fn import_unknown_id_rejected() {
        let fx = memory().await;
        let path = draft_file(&fx, "unknown-id.md");
        let report = fx
            .repo
            .import_questions(&fx.dirs, &fx.bot, &path, false)
            .await
            .unwrap();
        assert_eq!(report.len(), 2, "{report:?}");
        assert!(report[0]
            .result
            .clone()
            .unwrap_err()
            .contains("unknown id `dec-nothing-here-0000`"));
        // Key terms that are not in the cited file: rejected too.
        assert!(report[1]
            .result
            .clone()
            .unwrap_err()
            .contains("key terms not in the cited file"));
        assert_eq!(count(&fx).await, 0);
    }

    #[tokio::test]
    async fn import_twice_changes_nothing() {
        let fx = memory().await;
        let path = draft_file(&fx, "good.md");
        let first = fx
            .repo
            .import_questions(&fx.dirs, &fx.bot, &path, false)
            .await
            .unwrap();
        assert!(
            first.iter().all(|l| l.result == Ok(Imported::New)),
            "{first:?}"
        );
        let before: Vec<Question> = fx.repo.list_test_questions(&fx.bot.id, None).await.unwrap();
        let path = draft_file(&fx, "good.md");
        let second = fx
            .repo
            .import_questions(&fx.dirs, &fx.bot, &path, false)
            .await
            .unwrap();
        assert!(
            second
                .iter()
                .all(|l| l.result == Ok(Imported::AlreadyThere)),
            "{second:?}"
        );
        let after = fx.repo.list_test_questions(&fx.bot.id, None).await.unwrap();
        assert_eq!(before, after);
        // The second copy is kept beside the first.
        assert!(fx
            .dirs
            .owner_dir()
            .join("test-drafts/imported/good-2.md")
            .is_file());
    }

    #[tokio::test]
    async fn import_dry_run_writes_nothing() {
        let fx = memory().await;
        let path = draft_file(&fx, "good.md");
        let report = fx
            .repo
            .import_questions(&fx.dirs, &fx.bot, &path, true)
            .await
            .unwrap();
        assert_eq!(report.len(), 3);
        assert!(report.iter().all(|l| l.result == Ok(Imported::New)));
        assert_eq!(count(&fx).await, 0);
        assert!(path.is_file(), "a dry run leaves the file where it is");
        assert!(!fx.dirs.owner_dir().join("test-drafts/imported").exists());
    }

    #[tokio::test]
    async fn imported_are_owner_weight_3() {
        let fx = memory().await;
        let path = draft_file(&fx, "good.md");
        fx.repo
            .import_questions(&fx.dirs, &fx.bot, &path, false)
            .await
            .unwrap();
        let qs = fx.repo.list_test_questions(&fx.bot.id, None).await.unwrap();
        assert_eq!(qs.len(), 3);
        for q in &qs {
            assert_eq!(q.origin, Origin::Owner);
            assert_eq!(q.weight, 3);
            assert_eq!(q.split, super::super::questions::Split::Dev);
            assert_eq!(q.status, "active");
        }
        let update = qs.iter().find(|q| q.category == Category::Update).unwrap();
        assert_eq!(update.key_terms, vec!["Telegram", "2026-11-17"]);
        assert_eq!(update.evidence[0].0, "dec-telegram-first-3c1a");
        assert!(!update.evidence[0].1.is_empty(), "the file hash is stored");
        let nl = qs.iter().find(|q| q.lang == "nl").unwrap();
        assert_eq!(nl.tags, vec!["cross_language"]);
        // Never in the memory folder.
        let index = fx.index();
        assert!(!index.contains(&update.text));
    }

    #[tokio::test]
    async fn export_roundtrips_through_import() {
        let fx = memory().await;
        let path = draft_file(&fx, "good.md");
        fx.repo
            .import_questions(&fx.dirs, &fx.bot, &path, false)
            .await
            .unwrap();
        let qs = fx.repo.list_test_questions(&fx.bot.id, None).await.unwrap();
        let text = render_question_file(&fx.bot.slug, &qs);
        // The export parses back to the same questions.
        let drafts: Vec<DraftQuestion> = parse_question_file(&text)
            .into_iter()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(drafts.len(), qs.len());
        for (d, q) in drafts.iter().zip(&qs) {
            assert_eq!(d.category, q.category);
            assert_eq!(d.lang, q.lang);
            assert_eq!(d.question, q.text);
            assert_eq!(d.answer, q.answer);
            assert_eq!(d.key_terms(), q.key_terms);
            assert_eq!(d.sources, q.evidence_ids());
        }
        // Importing the export into the same bot changes nothing.
        let out = fx.dirs.owner_dir().join("test-drafts/export.md");
        std::fs::write(&out, &text).unwrap();
        let report = fx
            .repo
            .import_questions(&fx.dirs, &fx.bot, &out, false)
            .await
            .unwrap();
        assert!(
            report
                .iter()
                .all(|l| l.result == Ok(Imported::AlreadyThere)),
            "{report:?}"
        );
        // Into a fresh store: the same questions come back.
        sqlx::query("DELETE FROM memory_test_questions")
            .execute(&fx.repo.pool)
            .await
            .unwrap();
        std::fs::write(&out, &text).unwrap();
        fx.repo
            .import_questions(&fx.dirs, &fx.bot, &out, false)
            .await
            .unwrap();
        let again = fx.repo.list_test_questions(&fx.bot.id, None).await.unwrap();
        let strip = |qs: &[Question]| -> Vec<Question> {
            let mut v: Vec<Question> = qs
                .iter()
                .cloned()
                .map(|mut q| {
                    q.created_at = 0;
                    q
                })
                .collect();
            v.sort_by(|a, b| a.id.cmp(&b.id));
            v
        };
        assert_eq!(strip(&again), strip(&qs));
    }

    #[tokio::test]
    async fn layout1_bot_is_not_touched() {
        let fx = Fixture::new().await;
        let path = draft_file(&fx, "good.md");
        assert!(fx
            .repo
            .import_questions(&fx.dirs, &fx.bot, &path, false)
            .await
            .is_err());
        assert!(path.is_file());
    }
    #[tokio::test]
    async fn import_refuses_oversized_file() {
        let fx = memory().await;
        let dir = fx.dirs.owner_dir().join("test-drafts");
        std::fs::create_dir_all(&dir).unwrap();
        let big = dir.join("big.md");
        let text = format!(
            "{}\n# {}\n",
            fixture_text("good.md"),
            "x".repeat(300 * 1024)
        );
        std::fs::write(&big, text).unwrap();
        assert!(matches!(
            fx.repo
                .import_questions(&fx.dirs, &fx.bot, &big, false)
                .await,
            Err(CoreError::Validation { .. })
        ));
        assert!(big.is_file(), "nothing moved");
        assert_eq!(count(&fx).await, 0, "nothing imported");
        // A link to a good file is not a regular file: refused too.
        #[cfg(unix)]
        {
            let good = draft_file(&fx, "good.md");
            let link = dir.join("link.md");
            std::os::unix::fs::symlink(&good, &link).unwrap();
            assert!(matches!(
                fx.repo
                    .import_questions(&fx.dirs, &fx.bot, &link, false)
                    .await,
                Err(CoreError::Validation { .. })
            ));
            assert!(good.is_file() && link.exists());
            assert_eq!(count(&fx).await, 0);
        }
    }
}
