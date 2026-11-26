//! The day-and-night simulation behind the long-run memory tests (plan
//! Task 24, spec Appendix C: C4, C5, C52).
//!
//! One simulated day is a few in-process runs, each adding and editing
//! knowledge files and notes and committing them as the bot, then the
//! night's sleep. The sleep itself belongs to the caller (it lives in the
//! runner crate), so it comes in through [`Host::night`]. Time is the fake
//! clock (`KRONLOOP_FAKE_NOW_MS`); nothing here waits.
//!
//! Long-horizon state is not simulated day by day: [`seed_digests`] and
//! [`Sim::seed_things`] put pre-dated digests and knowledge files in place
//! before the simulation starts.
//!
//! This file is included with `#[path]` by `crates/kronloop-run/tests/long_run.rs`,
//! so it only uses crates both test crates have.
#![allow(dead_code)]

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use kronloop_core::db::Repo;
use kronloop_core::job::MemoryAccess;
use kronloop_core::kronbot::memory::RevisionSource;
use kronloop_core::kronbot::Kronbot;
use kronloop_core::memory::commit::{CommitInput, RunFlag};
use kronloop_core::memory::manifest;
use kronloop_core::memory::notes::{NewNote, NoteKind, NoteOrigin};
use kronloop_core::memory::{Author, Kind, Rank, Trust};
use kronloop_core::paths::Dirs;
use kronloop_core::run::{RunOrigin, Trigger};
use std::collections::BTreeMap;
use std::path::Path;

pub const DAY: i64 = 86_400_000;
pub const HOUR: i64 = 3_600_000;
/// Spec §5.2: the loaded memory per run.
pub const BUDGET: usize = 16_000;
/// Spec §5.4: lines on `index.md`.
pub const INDEX_LINES: usize = 40;
/// Spec §7.2 step 5: day digests older than this many days are archived.
pub const DAY_DIGEST_DAYS: i64 = 30;
/// Spec §7.2 step 5: week digests older than this many weeks are archived.
pub const WEEK_DIGEST_WEEKS: i64 = 12;

/// Sets the fake clock, and the device zone to UTC so the dates below
/// (`date_of`, `midnight`) are the days the product counts.
pub fn set_now(ms: i64) {
    std::env::set_var("KRONLOOP_FAKE_NOW_MS", ms.to_string());
    std::env::set_var(kronloop_core::memory::localtime::FAKE_TZ_ENV, "0");
}

pub fn date_of(ms: i64) -> NaiveDate {
    DateTime::from_timestamp_millis(ms).unwrap().date_naive()
}

/// Midnight UTC of `date`, in epoch ms.
pub fn midnight(date: NaiveDate) -> i64 {
    date.and_hms_opt(0, 0, 0)
        .unwrap()
        .and_utc()
        .timestamp_millis()
}

fn chars(s: &str) -> usize {
    s.chars().count()
}

/// xorshift64*: seeded, so every run of a test makes the same edits.
pub struct Rng(pub u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

const ADJ: [&str; 20] = [
    "Amber", "Brisk", "Cedar", "Dune", "Ember", "Fable", "Granite", "Harbor", "Indigo", "Juniper",
    "Kestrel", "Lumen", "Maple", "North", "Opal", "Pine", "Quarry", "Russet", "Slate", "Tidal",
];
const NOUN: [&str; 20] = [
    "Ledger", "Bridge", "Garden", "Signal", "Atlas", "Beacon", "Canvas", "Engine", "Forge",
    "Harvest", "Journal", "Lantern", "Market", "Orchard", "Parcel", "Relay", "Studio", "Tower",
    "Voyage", "Workshop",
];
const FIRST: [&str; 8] = [
    "Ann", "Bram", "Cora", "Daan", "Eva", "Finn", "Greta", "Hugo",
];
const WORDS: [&str; 16] = [
    "invoice",
    "schedule",
    "review",
    "backup",
    "release",
    "budget",
    "contract",
    "inventory",
    "report",
    "deadline",
    "meeting",
    "draft",
    "shipment",
    "calendar",
    "survey",
    "estimate",
];

/// One knowledge file the simulated bot made.
#[derive(Clone)]
pub struct Thing {
    pub kind: Kind,
    pub rel: String,
    pub id: String,
    pub title: String,
}

/// What one run did.
#[derive(Debug, Default, Clone, Copy)]
pub struct RunFigures {
    pub files: usize,
    pub notes: usize,
    pub over_limit_flags: usize,
}

/// The simulated bot's day work.
pub struct Sim {
    pub rng: Rng,
    serial: usize,
    pub things: Vec<Thing>,
    pub runs: usize,
}

impl Sim {
    pub fn new(seed: u64) -> Sim {
        Sim {
            rng: Rng(seed),
            serial: 0,
            things: Vec::new(),
            runs: 0,
        }
    }

    pub fn sentence(&mut self, words: usize) -> String {
        let out: Vec<&str> = (0..words).map(|_| *self.rng.pick(&WORDS)).collect();
        let s = out.join(" ");
        let mut c = s.chars();
        match c.next() {
            Some(f) => f.to_uppercase().collect::<String>() + c.as_str() + ".",
            None => s,
        }
    }

    /// Things whose file is still live (retention may have archived some).
    fn live(&self, memory: &Path) -> Vec<Thing> {
        self.things
            .iter()
            .filter(|t| memory.join(&t.rel).is_file())
            .cloned()
            .collect()
    }

    fn some_id(&mut self, kind: Kind) -> Option<String> {
        let ids: Vec<String> = self
            .things
            .iter()
            .filter(|t| t.kind == kind)
            .map(|t| t.id.clone())
            .collect();
        (!ids.is_empty()).then(|| self.rng.pick(&ids).clone())
    }

    /// A new file of `kind` with valid content and links to existing things.
    fn new_file(&mut self, kind: Kind) -> (Thing, String) {
        let n = self.serial;
        self.serial += 1;
        let mut title = format!(
            "{} {}",
            ADJ[n % ADJ.len()],
            NOUN[(n / ADJ.len()) % NOUN.len()]
        );
        let slug = format!("{}-{n:04}", title.to_lowercase().replace(' ', "-"));
        if kind == Kind::Person {
            title = format!("{} {title}", self.rng.pick(&FIRST));
        }
        let id = format!("{}-{slug}", kind.prefix());
        let rel = format!("{}/{slug}.md", kind.dir());
        let link = |sim: &mut Sim, k: Kind| {
            sim.some_id(k)
                .map(|i| format!("[[{i}]]"))
                .unwrap_or_else(|| "none yet".into())
        };
        let summary = self.sentence(6);
        let body = match kind {
            Kind::Project => format!(
                "## State\n{}\nContact: {}. Based on {}.\n## Next\n- {}\n## Constraints\n- {}\n## Open questions\n- {}\n",
                self.sentence(14),
                link(self, Kind::Person),
                link(self, Kind::Decision),
                self.sentence(8),
                self.sentence(7),
                self.sentence(9),
            ),
            Kind::Decision => format!(
                "## Decision\n{}\n## Why\n{} See {}.\n## Rejected alternatives\n- {}\n",
                self.sentence(12),
                self.sentence(14),
                link(self, Kind::Project),
                self.sentence(9),
            ),
            Kind::Person => format!(
                "## Who\n{} Works on {}.\n## Preferences\n- {}\n## Last contact\n- {}\n",
                self.sentence(10),
                link(self, Kind::Project),
                self.sentence(7),
                self.sentence(6),
            ),
            Kind::Skill => format!(
                "## When to use\n{} For {}.\n## Steps\n1. {}\n2. {}\n## Checks\n- {}\n## Pitfalls\n- {}\n",
                self.sentence(10),
                link(self, Kind::Project),
                self.sentence(9),
                self.sentence(9),
                self.sentence(8),
                self.sentence(8),
            ),
            Kind::Fact => format!(
                "- {}\n- {}\n- {}\n",
                self.sentence(10),
                self.sentence(11),
                self.sentence(9),
            ),
            Kind::Playbook => unreachable!("the playbook is one file"),
        };
        let text = format!("---\nid: {id}\ntitle: {title}\nsummary: {summary}\n---\n{body}");
        (
            Thing {
                kind,
                rel,
                id,
                title,
            },
            text,
        )
    }

    /// One run at `now`: a run row and its manifest, `new_files` new files,
    /// `edits` edits of older live files, `notes` notes, then the commit as
    /// the bot (trust `exposed`). Every 5th run one project grows past its
    /// limit, so sleep has over-limit work. Panics on a held commit, a
    /// strike, or a revision count that does not match the files written.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_with(
        &mut self,
        repo: &Repo,
        dirs: &Dirs,
        bot: &Kronbot,
        now: i64,
        new_files: usize,
        edits: usize,
        notes: usize,
    ) -> RunFigures {
        set_now(now);
        let run = self.runs;
        self.runs += 1;
        let memory = dirs.kronbot_memory_dir(&bot.id);
        let run_id = repo
            .start_run_with_origin(
                dirs,
                Trigger::Chat,
                &RunOrigin::ChatTurn {
                    chat_turn_id: format!("turn-{run}"),
                },
                Some(&bot.id),
            )
            .await
            .unwrap()
            .id;
        let m = manifest::open(dirs, &bot.id, &run_id).unwrap();
        let mut written: Vec<String> = Vec::new();

        const KINDS: [Kind; 7] = [
            Kind::Project,
            Kind::Fact,
            Kind::Decision,
            Kind::Person,
            Kind::Fact,
            Kind::Skill,
            Kind::Project,
        ];
        let mut skills = 0;
        for i in 0..new_files {
            let mut kind = KINDS[(run * 3 + i) % KINDS.len()];
            if kind == Kind::Skill {
                // At most one new skill per run (per-run limit is 2).
                skills += 1;
                if skills > 1 {
                    kind = Kind::Decision;
                }
            }
            let (thing, text) = self.new_file(kind);
            write(&memory, &thing.rel, &text);
            written.push(thing.rel.clone());
            self.things.push(thing);
        }

        let older: Vec<Thing> = self
            .live(&memory)
            .into_iter()
            .filter(|t| !written.contains(&t.rel))
            .collect();
        if !older.is_empty() {
            for _ in 0..edits {
                let t = self.rng.pick(&older).clone();
                if written.contains(&t.rel) {
                    continue;
                }
                let text = std::fs::read_to_string(memory.join(&t.rel)).unwrap();
                let lines = match t.kind {
                    Kind::Fact => vec![format!("- {}", self.sentence(10))],
                    _ => vec![format!("- {}", self.sentence(12))],
                };
                write(&memory, &t.rel, &append(&text, &lines));
                written.push(t.rel.clone());
            }
            if run % 5 == 4 {
                let projects: Vec<Thing> = older
                    .iter()
                    .filter(|t| t.kind == Kind::Project && !written.contains(&t.rel))
                    .cloned()
                    .collect();
                if !projects.is_empty() {
                    let t = self.rng.pick(&projects).clone();
                    let text = std::fs::read_to_string(memory.join(&t.rel)).unwrap();
                    let lines: Vec<String> = (0..30)
                        .map(|i| format!("- Log {run}.{i}: {}", self.sentence(12)))
                        .collect();
                    write(&memory, &t.rel, &append(&text, &lines));
                    written.push(t.rel.clone());
                }
            }
        }
        assert!(written.len() <= 15, "run {run}: too many files for one run");

        let live = self.live(&memory);
        for _ in 0..notes {
            let about = (!live.is_empty()).then(|| self.rng.pick(&live).clone());
            let text = format!(
                "Run {run}: {} needs a follow-up on the {}. {}",
                about.as_ref().map_or("the office", |t| t.title.as_str()),
                self.rng.pick(&WORDS),
                self.sentence(8)
            );
            repo.add_note(NewNote {
                bot_id: &bot.id,
                kind: *self
                    .rng
                    .pick(&[NoteKind::Fact, NoteKind::Episode, NoteKind::Question]),
                text: &text,
                about: about.as_ref().map(|t| t.id.as_str()),
                author: Author::Bot,
                rank: Rank::Bot,
                trust: Trust::Exposed,
                origin: NoteOrigin::Run,
                run_id: Some(&run_id),
            })
            .await
            .unwrap_or_else(|e| panic!("run {run}: add_note failed: {e}"));
        }

        let rep = repo
            .commit_run_changes_at(
                dirs,
                CommitInput {
                    bot,
                    manifest: &m,
                    run_id: Some(&run_id),
                    source: RevisionSource::Run,
                    author: Author::Bot,
                    trust: Trust::Exposed,
                    access: MemoryAccess::Write,
                    orphaned: false,
                    hold_all: None,
                },
                DateTime::<Utc>::from_timestamp_millis(now).unwrap(),
            )
            .await
            .unwrap_or_else(|e| panic!("run {run}: commit failed: {e}"));
        assert!(rep.strike.is_none(), "run {run}: strike {:?}", rep.strike);
        assert!(
            rep.held.is_empty(),
            "run {run}: held {:?}, flags {:?}",
            rep.held,
            rep.flags
        );
        assert_eq!(
            rep.revisions.len(),
            written.len(),
            "run {run}: one revision per written file; flags {:?}",
            rep.flags
        );
        RunFigures {
            files: written.len(),
            notes,
            over_limit_flags: rep
                .flags
                .iter()
                .filter(|f| matches!(f, RunFlag::OverLimit(_)))
                .count(),
        }
    }

    /// An ordinary run of the simulation: 1–2 new files, 2 edits, 1–3 notes.
    pub async fn run(&mut self, repo: &Repo, dirs: &Dirs, bot: &Kronbot, now: i64) -> RunFigures {
        let new_files = 1 + self.rng.below(2);
        let notes = 1 + self.rng.below(3);
        self.run_with(repo, dirs, bot, now, new_files, 2, notes)
            .await
    }

    /// Pre-dated knowledge: `count` new files written at once and indexed
    /// at `at` (no run, so no revision: the next sleep records them as hand
    /// edits). Never used since.
    pub async fn seed_things(
        &mut self,
        repo: &Repo,
        dirs: &Dirs,
        bot: &Kronbot,
        at: i64,
        count: usize,
    ) {
        set_now(at);
        let memory = dirs.kronbot_memory_dir(&bot.id);
        const KINDS: [Kind; 4] = [Kind::Project, Kind::Decision, Kind::Fact, Kind::Person];
        let mut rels = Vec::new();
        for i in 0..count {
            let (thing, text) = self.new_file(KINDS[i % KINDS.len()]);
            write(&memory, &thing.rel, &text);
            rels.push(thing.rel.clone());
            self.things.push(thing);
        }
        repo.refresh_after_change_at(dirs, bot, &rels, at)
            .await
            .unwrap();
    }
}

pub fn write(memory: &Path, rel: &str, text: &str) {
    let path = memory.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// `text` with `lines` appended at the end.
fn append(text: &str, lines: &[String]) -> String {
    let mut out = text.to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    for l in lines {
        out.push_str(l);
        out.push('\n');
    }
    out
}

/// Pre-dated digests: a closed day digest for each of the `days` days
/// before `today`, and a week digest for each of the `weeks` ISO weeks
/// before the one `today` is in.
pub fn seed_digests(memory: &Path, today: NaiveDate, days: i64, weeks: i64) {
    let digest = |title: String, covered: i64| {
        format!(
            "---\ntitle: {title}\nsource_trust: clean\ncovered_until: {covered}\n---\n# {title}\nA quiet day.\n"
        )
    };
    for back in 1..=days {
        let d = today - chrono::Duration::days(back);
        write(
            memory,
            &format!("digests/day/{}.md", d.format("%Y-%m-%d")),
            &digest(format!("Day {d}"), midnight(d) + DAY),
        );
    }
    for back in 1..=weeks {
        let d = today - chrono::Duration::weeks(back);
        let w = d.iso_week();
        write(
            memory,
            &format!("digests/week/{}-W{:02}.md", w.year(), w.week()),
            &digest(format!("Week {}", w.week()), midnight(d)),
        );
    }
}

/// Dates of the day digests in `digests/day`.
pub fn day_digests(memory: &Path) -> Vec<NaiveDate> {
    let mut out: Vec<NaiveDate> = std::fs::read_dir(memory.join("digests/day"))
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter_map(|n| NaiveDate::parse_from_str(n.strip_suffix(".md")?, "%Y-%m-%d").ok())
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// The Sunday each week digest in `digests/week` ends on.
pub fn week_digest_ends(memory: &Path) -> Vec<NaiveDate> {
    let mut out: Vec<NaiveDate> = std::fs::read_dir(memory.join("digests/week"))
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter_map(|n| {
                    let (y, w) = n.strip_suffix(".md")?.split_once("-W")?;
                    NaiveDate::from_isoywd_opt(
                        y.parse().ok()?,
                        w.parse().ok()?,
                        chrono::Weekday::Sun,
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// What [`check_bounds`] measured.
#[derive(Debug, Default, Clone, Copy)]
pub struct Bounds {
    pub loaded: usize,
    pub index_lines: usize,
}

/// The read-path bounds of spec §5.2 and §5.4 and the digest age of §7.2
/// step 5, checked at fake time `now`:
/// - the memory block a run would load now is at most 16,000 characters;
/// - `index.md` has at most 40 lines;
/// - no day digest in `digests/day` is older than 30 days, and no week
///   digest older than 12 weeks, counted from `aged_on`: the date of the
///   last sleep (age-out is a step of sleep, so between two sleeps a digest
///   may cross the line; see `long_run.rs`).
pub async fn check_bounds(
    repo: &Repo,
    dirs: &Dirs,
    bot: &Kronbot,
    now: i64,
    aged_on: NaiveDate,
    label: &str,
) -> Bounds {
    set_now(now);
    let memory = dirs.kronbot_memory_dir(&bot.id);
    let ctx = repo
        .build_context(dirs, bot, None, "Carry on with the open work.")
        .await
        .unwrap_or_else(|e| panic!("{label}: build_context failed: {e}"));
    let block_sum: usize = ctx.blocks.iter().map(|b| chars(&b.text)).sum();
    assert_eq!(block_sum, ctx.total_chars, "{label}: total_chars");
    assert!(
        ctx.total_chars <= BUDGET,
        "{label}: loaded {} chars, over {BUDGET}; cut {:?}",
        ctx.total_chars,
        ctx.cut_blocks
    );
    let index = std::fs::read_to_string(memory.join("index.md"))
        .unwrap_or_else(|e| panic!("{label}: index.md missing: {e}"));
    let index_lines = index.lines().count();
    assert!(
        index_lines <= INDEX_LINES,
        "{label}: index.md has {index_lines} lines\n{index}"
    );
    let day_cut = aged_on - chrono::Duration::days(DAY_DIGEST_DAYS);
    let old_days: Vec<NaiveDate> = day_digests(&memory)
        .into_iter()
        .filter(|d| *d < day_cut)
        .collect();
    assert!(
        old_days.is_empty(),
        "{label}: day digests older than {DAY_DIGEST_DAYS} days (before {day_cut}) left in digests/day: {old_days:?}"
    );
    let week_cut = aged_on - chrono::Duration::weeks(WEEK_DIGEST_WEEKS);
    let old_weeks: Vec<NaiveDate> = week_digest_ends(&memory)
        .into_iter()
        .filter(|d| *d < week_cut)
        .collect();
    assert!(
        old_weeks.is_empty(),
        "{label}: week digests older than {WEEK_DIGEST_WEEKS} weeks (ending before {week_cut}) left: {old_weeks:?}"
    );
    Bounds {
        loaded: ctx.total_chars,
        index_lines,
    }
}

/// Every knowledge file under `memory/` (the playbook and the five kind
/// folders), relative path → text. Digests, the index and the archive are
/// left out.
pub fn knowledge(memory: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Ok(t) = std::fs::read_to_string(memory.join("playbook.md")) {
        out.insert("playbook.md".to_string(), t);
    }
    for kind in Kind::ALL {
        if kind == Kind::Playbook {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(memory.join(kind.dir())) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_file() {
                let rel = format!("{}/{}", kind.dir(), e.file_name().to_string_lossy());
                out.insert(rel, std::fs::read_to_string(&p).unwrap());
            }
        }
    }
    out
}

/// Every file under `memory/archive/`, file name → texts (a name can be
/// archived more than once).
pub fn archived(memory: &Path) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut stack = vec![memory.join("archive")];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.entry(e.file_name().to_string_lossy().into_owned())
                    .or_default()
                    .push(std::fs::read_to_string(&p).unwrap_or_default());
            }
        }
    }
    out
}

/// The caller's side of a simulated day.
#[allow(async_fn_in_trait)]
pub trait Host {
    fn repo(&self) -> &Repo;
    fn dirs(&self) -> &Dirs;
    fn bot(&self) -> &Kronbot;
    /// After each run (`at` is the run's fake time).
    async fn after_run(&mut self, day: usize, slot: usize, at: i64);
    /// The night's sleep at `at`, and whatever is checked after it.
    async fn night(&mut self, day: usize, at: i64);
}

/// `days` simulated days from midnight UTC `day0`: runs at 08:00, 13:00
/// and 18:00 (the first `runs_per_day` of them), the sleep at 22:00.
pub async fn simulate(
    sim: &mut Sim,
    host: &mut impl Host,
    day0: i64,
    days: usize,
    runs_per_day: usize,
) {
    for day in 0..days {
        for slot in 0..runs_per_day {
            let at = day0 + day as i64 * DAY + (8 + 5 * slot as i64) * HOUR;
            sim.run(host.repo(), host.dirs(), host.bot(), at).await;
            host.after_run(day, slot, at).await;
        }
        host.night(day, day0 + day as i64 * DAY + 22 * HOUR).await;
    }
}
