//! Priming (spec §5.3): which projects, decisions and skills go into block 5
//! for this task. No model: pins, ids, titles, one link step, FTS.

use super::entity::split_sections;
use super::frontmatter::Frontmatter;
use super::index::{is_valid_id, read_knowledge, Entity};
use super::limits::limit;
use super::loader::{file_copy, fresh_nonce, Marks};
use super::{Kind, Status};
use crate::db::Repo;
use crate::errors::{CoreError, CoreResult};
use crate::job::Job;
use crate::kronbot::Kronbot;
use crate::paths::Dirs;
use std::collections::{BTreeMap, BTreeSet};

/// Why something was primed (`context_references.reason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reason {
    Pin,
    Id,
    Title,
    Link,
    Skill,
    Fts,
    /// Intentions (spec §10) do not exist yet; nothing has this reason.
    Due,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::Pin => "pin",
            Reason::Id => "id",
            Reason::Title => "title",
            Reason::Link => "link",
            Reason::Skill => "skill",
            Reason::Fts => "fts",
            Reason::Due => "due",
        }
    }
}

/// One primed file, as it is sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Primed {
    pub entity_id: String,
    /// sha256 of the file's bytes when it was read.
    pub revision_hash: String,
    pub reason: Reason,
    /// The loaded copy with its provenance label (and wrapper), as sent.
    pub text: String,
    /// Characters in `text`.
    pub chars: usize,
}

/// Block 5's cap (spec §5.2).
pub const PRIMED_CAP: usize = 5_000;
/// FTS step: at most this many files (spec §5.3 step 5).
pub const FTS_TOP: usize = 3;
/// FTS step: a hit must rank at or below this bm25 value (lower is better).
/// FTS5 clamps the weight of a word found in most files to almost zero, so
/// this keeps out matches on common words only.
pub const FTS_SCORE_FLOOR: f64 = -0.01;
/// Shortened copy: the pointer to the rest of the file.
pub const READ_THE_REST: &str = "(use `memory_read` for the rest)";

/// Kinds primed by title, link, skill and FTS steps (block 5's kinds).
const PRIMED_KINDS: [Kind; 3] = [Kind::Project, Kind::Decision, Kind::Skill];

/// May `e` be primed? An explicit pin or id may prime a dormant thing; the
/// other steps only active ones. Archived, retired and superseded: never.
fn primable(e: &Entity, explicit: bool) -> bool {
    let status_ok = match e.status {
        Status::Active => true,
        Status::Dormant => explicit,
        Status::Superseded | Status::Retired | Status::Archived => false,
    };
    let kind_ok = if explicit {
        e.kind != Kind::Playbook
    } else {
        PRIMED_KINDS.contains(&e.kind)
    };
    status_ok && kind_ok
}

/// Lower-case words of `text` (letters and digits).
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// `name` appears in `task` as whole words, and has 4+ letters.
fn name_in(task: &[String], name: &str) -> bool {
    let needle = words(name);
    let letters: usize = needle
        .iter()
        .map(|w| w.chars().filter(|c| c.is_alphabetic()).count())
        .sum();
    if needle.is_empty() || letters < 4 || needle.len() > task.len() {
        return false;
    }
    task.windows(needle.len()).any(|w| w == needle.as_slice())
}

/// Ids written in the task text.
fn ids_in(task_text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for token in task_text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
        let token = token.trim_matches('-');
        if is_valid_id(token) && !out.iter().any(|t| t == token) {
            out.push(token.to_string());
        }
    }
    out
}

/// The shortened copy: summary and first section, and a pointer to the rest.
fn short_body(fm: &Frontmatter, body: &str) -> String {
    let mut out = String::new();
    if let Some(summary) = fm.summary.as_deref().filter(|s| !s.trim().is_empty()) {
        out.push_str(summary.trim());
        out.push_str("\n\n");
    }
    if let Some((heading, content)) = split_sections(body).into_iter().next() {
        if !heading.is_empty() {
            out.push_str("## ");
            out.push_str(&heading);
            out.push('\n');
        }
        out.push_str(content.trim_end());
        out.push('\n');
    }
    out.push_str(READ_THE_REST);
    out.push('\n');
    out
}

/// Adds one step's ids, best usage score first (stable on ties).
fn take_group(
    entities: &BTreeMap<String, Entity>,
    seen: &mut BTreeSet<String>,
    chosen: &mut Vec<(String, Reason)>,
    ids: Vec<String>,
    reason: Reason,
    explicit: bool,
) {
    let mut group: Vec<&Entity> = ids
        .iter()
        .filter_map(|id| entities.get(id))
        .filter(|e| primable(e, explicit))
        .collect();
    group.sort_by(|a, b| b.score.total_cmp(&a.score));
    for e in group {
        if seen.insert(e.id.clone()) {
            chosen.push((e.id.clone(), reason));
        }
    }
}

impl Repo {
    /// Picks and loads block 5 for this task, in spec §5.3 order, then by
    /// usage score, until `cap` characters (labels and wrappers counted).
    /// Reads files; writes nothing.
    pub async fn prime(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        job: Option<&Job>,
        task_text: &str,
        cap: usize,
    ) -> CoreResult<Vec<Primed>> {
        let marks = Marks::new(&fresh_nonce());
        self.prime_with_marks(dirs, bot, job, task_text, cap, &marks)
            .await
    }

    /// [`Repo::prime`] with the wrapper markers of one built context.
    pub(crate) async fn prime_with_marks(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        job: Option<&Job>,
        task_text: &str,
        cap: usize,
        marks: &Marks,
    ) -> CoreResult<Vec<Primed>> {
        let entities: BTreeMap<String, Entity> = self
            .list_entities(&bot.id, None, false)
            .await?
            .into_iter()
            .map(|e| (e.id.clone(), e))
            .collect();
        let mut chosen: Vec<(String, Reason)> = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        // 1. Pins on the job.
        if let Some(job) = job {
            let pins = match self.job_pins(&job.id).await {
                Ok(p) => p,
                Err(CoreError::JobNotFound(_)) => Default::default(),
                Err(e) => return Err(e),
            };
            let ids = pins.project_id.into_iter().chain(pins.pinned_ids).collect();
            take_group(&entities, &mut seen, &mut chosen, ids, Reason::Pin, true);
        }
        // 2. Ids written in the task text.
        take_group(
            &entities,
            &mut seen,
            &mut chosen,
            ids_in(task_text),
            Reason::Id,
            true,
        );
        // 3. Titles and aliases of active things, whole words, 4+ letters.
        let task_words = words(task_text);
        let titled: Vec<String> = entities
            .values()
            .filter(|e| {
                std::iter::once(&e.title)
                    .chain(e.aliases.iter())
                    .any(|name| name_in(&task_words, name))
            })
            .map(|e| e.id.clone())
            .collect();
        take_group(
            &entities,
            &mut seen,
            &mut chosen,
            titled,
            Reason::Title,
            false,
        );
        // 4. One link step from 1–3.
        let projects: Vec<String> = chosen
            .iter()
            .filter(|(id, _)| entities.get(id).is_some_and(|e| e.kind == Kind::Project))
            .map(|(id, _)| id.clone())
            .collect();
        let mut linked = Vec::new();
        for project in &projects {
            for item in self.related(&bot.id, project).await?.items {
                let is_decision = entities
                    .get(&item.id)
                    .is_some_and(|e| e.kind == Kind::Decision);
                if !item.dangling && is_decision {
                    linked.push(item.id);
                }
            }
        }
        take_group(
            &entities,
            &mut seen,
            &mut chosen,
            linked,
            Reason::Link,
            false,
        );
        let mut targets: Vec<String> = projects.clone();
        if let Some(job) = job {
            targets.push(format!("job:{}", job.name));
            targets.push(format!("job:{}", job.id));
        }
        let skills: Vec<String> = entities
            .values()
            .filter(|e| e.kind == Kind::Skill && e.applies_to.iter().any(|a| targets.contains(a)))
            .map(|e| e.id.clone())
            .collect();
        take_group(
            &entities,
            &mut seen,
            &mut chosen,
            skills,
            Reason::Skill,
            false,
        );
        // 5. FTS over projects, decisions and skills: top 3 new ones above the floor.
        let hits = self
            .fts_search(&bot.id, task_text, &PRIMED_KINDS, 50)
            .await?;
        let fts: Vec<String> = hits
            .into_iter()
            .filter(|h| h.rank <= FTS_SCORE_FLOOR)
            .filter(|h| {
                !seen.contains(&h.entity_id)
                    && entities
                        .get(&h.entity_id)
                        .is_some_and(|e| primable(e, false))
            })
            .map(|h| h.entity_id)
            .take(FTS_TOP)
            .collect();
        take_group(&entities, &mut seen, &mut chosen, fts, Reason::Fts, false);
        // 6. Intentions ("when I next work on X", spec §10): not built yet.

        // Filling.
        let memory_dir = dirs.kronbot_memory_dir(&bot.id);
        let mut out = Vec::new();
        let mut used = 0usize;
        for (id, reason) in chosen {
            let Some(e) = entities.get(&id) else {
                continue;
            };
            let Some(p) = read_knowledge(&memory_dir, &e.path) else {
                continue;
            };
            if p.id != id {
                continue;
            }
            let file_limit = limit(p.kind).chars;
            let whole = file_copy(marks, &p.fm, &p.body, file_limit, usize::MAX);
            let short = || {
                file_copy(
                    marks,
                    &p.fm,
                    &short_body(&p.fm, &p.body),
                    file_limit,
                    usize::MAX,
                )
            };
            let text = if used + whole.chars().count() <= cap {
                whole
            } else {
                let short = short();
                if used + short.chars().count() <= cap {
                    short
                } else {
                    break;
                }
            };
            let chars = text.chars().count();
            used += chars;
            out.push(Primed {
                entity_id: id,
                revision_hash: p.hash,
                reason,
                text,
                chars,
            });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::index::test_support::{fm, ms, Fixture};
    use crate::memory::settings::tests::make_job;
    use crate::memory::settings::JobPins;

    const REC: &str = "2026-11-18T09:00:00Z";
    const NOW: &str = "2026-11-19T12:00:00Z";
    const CLEAN: &str = "source_trust: clean\nrank: bot\n";

    fn ids(primed: &[Primed]) -> Vec<(&str, Reason)> {
        primed
            .iter()
            .map(|p| (p.entity_id.as_str(), p.reason))
            .collect()
    }

    /// A project linking two decisions, one unlinked decision, a skill for
    /// the project and one for another project.
    async fn project_folder(f: &Fixture, filler: usize) {
        let pad = |n: usize| "Steady progress on the scheduler.\n".repeat(n);
        f.write(
            "projects/kronloop.md",
            &fm("prj-kronloop-7f3a", "project", "Kronloop", REC, &format!("{CLEAN}summary: The scheduler app.\n")),
            &format!(
                "## State\n{}See [[dec-telegram-first-3c1a]] and [[dec-file-block-1b2c]].\n## Next\n- ship\n",
                pad(filler)
            ),
        );
        for (rel, id, title) in [
            (
                "decisions/telegram.md",
                "dec-telegram-first-3c1a",
                "Telegram first",
            ),
            (
                "decisions/file-block.md",
                "dec-file-block-1b2c",
                "Block travels by file",
            ),
            (
                "decisions/unrelated.md",
                "dec-unrelated-9d9d",
                "Unrelated choice",
            ),
        ] {
            f.write(
                rel,
                &fm(id, "decision", title, REC, CLEAN),
                &format!("## Decision\nWe do it.\n## Why\n{}", pad(filler / 2)),
            );
        }
        f.write(
            "skills/release-notes.md",
            &fm(
                "skl-release-notes-4d10",
                "skill",
                "Release notes",
                REC,
                &format!("{CLEAN}applies_to: [prj-kronloop-7f3a]\n"),
            ),
            &format!(
                "## When to use\nAt a release.\n## Steps\n1. Collect.\n{}",
                pad(filler / 2)
            ),
        );
        f.write(
            "skills/other.md",
            &fm(
                "skl-other-5e5e",
                "skill",
                "Other work",
                REC,
                &format!("{CLEAN}applies_to: [prj-elsewhere-0000]\n"),
            ),
            "## When to use\nElsewhere.\n",
        );
        f.refresh(
            &[
                "projects/kronloop.md".into(),
                "decisions/telegram.md".into(),
                "decisions/file-block.md".into(),
                "decisions/unrelated.md".into(),
                "skills/release-notes.md".into(),
                "skills/other.md".into(),
            ],
            ms(NOW),
        )
        .await;
    }

    #[tokio::test]
    async fn pinned_project_primes_decisions_and_skills_in_order_within_5000() {
        let f = Fixture::new().await;
        project_folder(&f, 20).await;
        let job = make_job(&f.repo, &f.dirs, "nightly").await;
        f.repo
            .set_job_pins(
                &job.id,
                &JobPins {
                    project_id: Some("prj-kronloop-7f3a".into()),
                    pinned_ids: vec![],
                },
            )
            .await
            .unwrap();
        let primed = f
            .repo
            .prime(&f.dirs, &f.bot, Some(&job), "Nightly round.", PRIMED_CAP)
            .await
            .unwrap();
        let got = ids(&primed);
        assert_eq!(got.len(), 4, "{got:?}");
        assert_eq!(got[0], ("prj-kronloop-7f3a", Reason::Pin));
        let mut links: Vec<&str> = got[1..3]
            .iter()
            .map(|(id, r)| {
                assert_eq!(*r, Reason::Link);
                *id
            })
            .collect();
        links.sort();
        assert_eq!(links, ["dec-file-block-1b2c", "dec-telegram-first-3c1a"]);
        assert_eq!(got[3], ("skl-release-notes-4d10", Reason::Skill));
        let total: usize = primed.iter().map(|p| p.chars).sum();
        assert!(total <= PRIMED_CAP, "{total}");
        for p in &primed {
            assert_eq!(p.chars, p.text.chars().count());
            assert_eq!(p.revision_hash.len(), 64);
            assert!(p.text.starts_with("[bot · clean · "), "{}", p.text);
        }

        // Large files: still within the cap, still in priority order, the
        // ones that do not fit whole are shortened.
        let f = Fixture::new().await;
        project_folder(&f, 80).await;
        let job = make_job(&f.repo, &f.dirs, "nightly").await;
        f.repo
            .set_job_pins(
                &job.id,
                &JobPins {
                    project_id: Some("prj-kronloop-7f3a".into()),
                    pinned_ids: vec![],
                },
            )
            .await
            .unwrap();
        let primed = f
            .repo
            .prime(&f.dirs, &f.bot, Some(&job), "Nightly round.", PRIMED_CAP)
            .await
            .unwrap();
        let total: usize = primed.iter().map(|p| p.chars).sum();
        assert!(total <= PRIMED_CAP, "{total}");
        assert_eq!(primed[0].reason, Reason::Pin);
        let reasons: Vec<Reason> = primed.iter().map(|p| p.reason).collect();
        let mut sorted = reasons.clone();
        sorted.sort_by_key(|r| {
            [Reason::Pin, Reason::Link, Reason::Skill]
                .iter()
                .position(|x| x == r)
        });
        assert_eq!(reasons, sorted);
        assert!(
            primed.iter().any(|p| p.text.contains(READ_THE_REST)),
            "a shortened copy: {:?}",
            primed
                .iter()
                .map(|p| (&p.entity_id, p.chars, p.text.contains(READ_THE_REST)))
                .collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn title_in_task_primes() {
        let f = Fixture::new().await;
        f.write(
            "projects/release.md",
            &fm(
                "prj-release-process-0b22",
                "project",
                "Release process",
                REC,
                &format!("{CLEAN}aliases: [api]\n"),
            ),
            "## State\nSigned on macOS.\n",
        );
        f.write(
            "decisions/old.md",
            &fm(
                "dec-old-telegram-plan-1111",
                "decision",
                "Old Telegram plan",
                REC,
                &format!("{CLEAN}status: superseded\n"),
            ),
            "## Decision\nOld.\n",
        );
        f.write(
            "decisions/gateway.md",
            &fm(
                "dec-gateway-2222",
                "decision",
                "Gateway",
                REC,
                &format!("{CLEAN}aliases: [telegram-gateway]\n"),
            ),
            "## Decision\nYes.\n",
        );
        f.refresh(
            &[
                "projects/release.md".into(),
                "decisions/old.md".into(),
                "decisions/gateway.md".into(),
            ],
            ms(NOW),
        )
        .await;
        let prime = |task: &'static str| {
            let f = &f;
            async move {
                f.repo
                    .prime(&f.dirs, &f.bot, None, task, PRIMED_CAP)
                    .await
                    .unwrap()
            }
        };
        let got =
            prime("Please update the RELEASE process, and check the old telegram plan.").await;
        assert_eq!(ids(&got), [("prj-release-process-0b22", Reason::Title)]);
        // An alias as whole words; a 3-letter alias does not prime.
        let got = prime("Look at the Telegram-Gateway logs").await;
        assert_eq!(ids(&got), [("dec-gateway-2222", Reason::Title)]);
        assert!(prime("Fix the api")
            .await
            .iter()
            .all(|p| p.reason != Reason::Title));
        // Part of a word is not a whole word.
        assert!(prime("Gatewayless setup").await.is_empty());
        // An id in the task primes even a superseded-free dormant thing; a
        // superseded one never.
        let got = prime("See dec-old-telegram-plan-1111 and prj-release-process-0b22.").await;
        assert_eq!(ids(&got), [("prj-release-process-0b22", Reason::Id)]);
    }

    #[tokio::test]
    async fn skill_applies_to_job_is_primed_with_reason_skill() {
        let f = Fixture::new().await;
        f.write(
            "skills/release-notes.md",
            &fm(
                "skl-release-notes-4d10",
                "skill",
                "Writing summaries",
                REC,
                &format!("{CLEAN}applies_to: [job:weekly-notes]\n"),
            ),
            "## When to use\nEvery week.\n## Steps\n1. Collect.\n2. Write.\n",
        );
        f.refresh(&["skills/release-notes.md".into()], ms(NOW))
            .await;
        let job = make_job(&f.repo, &f.dirs, "weekly-notes").await;
        let primed = f
            .repo
            .prime(&f.dirs, &f.bot, Some(&job), "Run it.", PRIMED_CAP)
            .await
            .unwrap();
        assert_eq!(ids(&primed), [("skl-release-notes-4d10", Reason::Skill)]);
        // Another job does not get it.
        let other = make_job(&f.repo, &f.dirs, "other").await;
        let primed = f
            .repo
            .prime(&f.dirs, &f.bot, Some(&other), "Run it.", PRIMED_CAP)
            .await
            .unwrap();
        assert!(primed.is_empty());
        // The ledger row carries the reason (C31).
        let ctx = f
            .repo
            .build_context(&f.dirs, &f.bot, Some(&job), "Run it.")
            .await
            .unwrap();
        f.repo.record_context("run-1", &ctx).await.unwrap();
        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT ref_id, reason FROM context_references WHERE run_id = 'run-1'")
                .fetch_all(&f.repo.pool)
                .await
                .unwrap();
        assert_eq!(
            rows,
            [("skl-release-notes-4d10".to_string(), "skill".to_string())]
        );
    }
}
