//! Priming (spec §5.3): which projects, decisions and skills go into block 5
//! for this task. No model: pins, ids, titles, one link step, FTS.

use super::entity::split_sections;
use super::frontmatter::Frontmatter;
use super::index::{is_valid_id, read_knowledge, Entity};
use super::limits::limit;
use super::loader::{file_copy, CUT_FILE};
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
        take_group(&entities, &mut seen, &mut chosen, ids_in(task_text), Reason::Id, true);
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
        take_group(&entities, &mut seen, &mut chosen, titled, Reason::Title, false);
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
        take_group(&entities, &mut seen, &mut chosen, linked, Reason::Link, false);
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
        take_group(&entities, &mut seen, &mut chosen, skills, Reason::Skill, false);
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
            let whole = file_copy(&p.fm, &p.body, file_limit, CUT_FILE);
            let short = || file_copy(&p.fm, &short_body(&p.fm, &p.body), file_limit, CUT_FILE);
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
