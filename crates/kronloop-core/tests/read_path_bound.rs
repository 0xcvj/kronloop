//! Acceptance test C4, M1 half (spec Appendix C): the read path of a layout 2
//! bot stays bounded by the loader alone, with no sleep. 30 simulated days of
//! 3 runs each add and edit knowledge files and notes; before every run the
//! loaded memory is at most 16,000 characters and the generated `index.md`
//! stays within its limits (spec §5.2, §5.4).

use chrono::{DateTime, Duration, TimeZone, Utc};
use kronloop_core::db::Repo;
use kronloop_core::job::MemoryAccess;
use kronloop_core::kronbot::memory::RevisionSource;
use kronloop_core::kronbot::{Kronbot, NewKronbot};
use kronloop_core::memory::commit::{CommitInput, RunFlag};
use kronloop_core::memory::limits::INDEX;
use kronloop_core::memory::manifest;
use kronloop_core::memory::notes::{NewNote, NoteKind, NoteOrigin};
use kronloop_core::memory::settings::DEFAULT_BUDGET_CHARS;
use kronloop_core::memory::{Author, Kind, Rank, Trust};
use kronloop_core::paths::Dirs;
use kronloop_core::run::{RunOrigin, Trigger};
use std::path::Path;

const DAYS: usize = 30;
const RUNS_PER_DAY: usize = 3;
const BUDGET: usize = 16_000;

/// The loader's rules heading (`loader.rs`, `MemoryContext::render`).
const RULES_HEADING: &str = "## Memory rules";

/// xorshift64*: a seeded, hand-written generator so every run of the test
/// makes the same edits.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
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
const FIRST: [&str; 12] = [
    "Ann", "Bram", "Cora", "Daan", "Eva", "Finn", "Greta", "Hugo", "Iris", "Joost", "Kim", "Lars",
];
const WORDS: [&str; 24] = [
    "invoice", "schedule", "review", "backup", "release", "budget", "contract", "inventory",
    "report", "deadline", "meeting", "draft", "shipment", "calendar", "survey", "estimate",
    "workflow", "archive", "summary", "checklist", "handover", "forecast", "template", "audit",
];

/// One knowledge file the simulated bot made.
#[derive(Clone)]
struct Thing {
    kind: Kind,
    rel: String,
    id: String,
    title: String,
}

struct Sim {
    rng: Rng,
    /// Counter for unique titles and ids.
    serial: usize,
    things: Vec<Thing>,
}

impl Sim {
    fn of(&self, kind: Kind) -> Vec<&Thing> {
        self.things.iter().filter(|t| t.kind == kind).collect()
    }

    fn some_id(&mut self, kind: Kind) -> Option<String> {
        let ids: Vec<String> = self.of(kind).iter().map(|t| t.id.clone()).collect();
        (!ids.is_empty()).then(|| self.rng.pick(&ids).clone())
    }

    fn sentence(&mut self, words: usize) -> String {
        let mut out = Vec::with_capacity(words);
        for _ in 0..words {
            out.push(*self.rng.pick(&WORDS));
        }
        let mut s = out.join(" ");
        s.push('.');
        let mut c = s.chars();
        match c.next() {
            Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            None => s,
        }
    }

    fn fresh_title(&mut self) -> (String, String) {
        let n = self.serial;
        self.serial += 1;
        let title = format!("{} {}", ADJ[n % ADJ.len()], NOUN[(n / ADJ.len()) % NOUN.len()]);
        let slug = title.to_lowercase().replace(' ', "-");
        (title, format!("{slug}-{n:04}"))
    }

    /// A new file of `kind` with valid content and links to existing things.
    fn new_file(&mut self, kind: Kind) -> (Thing, String) {
        let (mut title, slug) = self.fresh_title();
        if kind == Kind::Person {
            title = format!("{} {}", self.rng.pick(&FIRST), title);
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
                "## State\n{}\n{}\nContact: {}. Based on {}.\n## Next\n- {}\n- {}\n## Constraints\n- {}\n## Open questions\n- {}\n",
                self.sentence(14),
                self.sentence(12),
                link(self, Kind::Person),
                link(self, Kind::Decision),
                self.sentence(8),
                self.sentence(8),
                self.sentence(7),
                self.sentence(9),
            ),
            Kind::Decision => format!(
                "## Decision\n{}\n## Why\n{} See {}.\n## Rejected alternatives\n- {}\n",
                self.sentence(12),
                self.sentence(16),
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
                "## When to use\n{} For {}.\n## Steps\n1. {}\n2. {}\n3. {}\n## Checks\n- {}\n## Pitfalls\n- {}\n",
                self.sentence(10),
                link(self, Kind::Project),
                self.sentence(9),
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
}

fn chars(s: &str) -> usize {
    s.chars().count()
}

fn write(memory: &Path, rel: &str, text: &str) {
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

/// Characters of every knowledge file on disk (playbook and the five kind folders).
fn knowledge_chars(memory: &Path) -> (usize, usize) {
    let mut files = 0;
    let mut total = 0;
    if let Ok(t) = std::fs::read_to_string(memory.join("playbook.md")) {
        files += 1;
        total += chars(&t);
    }
    for kind in [
        Kind::Project,
        Kind::Decision,
        Kind::Fact,
        Kind::Person,
        Kind::Skill,
    ] {
        for e in std::fs::read_dir(memory.join(kind.dir())).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|x| x == "md") {
                files += 1;
                total += chars(&std::fs::read_to_string(p).unwrap());
            }
        }
    }
    (files, total)
}

/// The index limits of spec §5.4 on the file as written.
fn check_index(memory: &Path, run: usize) -> usize {
    let index = std::fs::read_to_string(memory.join("index.md"))
        .unwrap_or_else(|e| panic!("run {run}: index.md missing: {e}"));
    let lines: Vec<&str> = index.lines().collect();
    assert!(
        lines.len() <= INDEX.lines.unwrap() && lines.len() <= 40,
        "run {run}: index.md has {} lines\n{index}",
        lines.len()
    );
    assert!(
        chars(&index) <= INDEX.chars && chars(&index) <= 4_000,
        "run {run}: index.md has {} chars",
        chars(&index)
    );
    for l in &lines {
        assert!(
            chars(l) <= INDEX.per_line.unwrap() && chars(l) <= 100,
            "run {run}: index.md line over 100 chars: {l:?}"
        );
    }
    lines.len()
}

struct Seen {
    max_total: usize,
    index_lines: usize,
}

/// Builds the context for the next run and checks the read path's bounds.
async fn check_read_path(
    repo: &Repo,
    dirs: &Dirs,
    bot: &Kronbot,
    sim: &mut Sim,
    run: usize,
    seen: &mut Seen,
) {
    // A task that names a few existing titles and one id, so priming has work.
    let mut task = format!("Run {run}: carry on with the open work.");
    let primable: Vec<Thing> = sim
        .things
        .iter()
        .filter(|t| matches!(t.kind, Kind::Project | Kind::Decision | Kind::Skill))
        .cloned()
        .collect();
    if !primable.is_empty() {
        for _ in 0..3 {
            let t = sim.rng.pick(&primable).title.clone();
            task.push_str(&format!(" Check {t} for the {}.", sim.rng.pick(&WORDS)));
        }
        let id = sim.rng.pick(&primable).id.clone();
        task.push_str(&format!(" See {id}."));
    }
    let ctx = repo
        .build_context(dirs, bot, None, &task)
        .await
        .unwrap_or_else(|e| panic!("run {run}: build_context failed: {e}"));
    assert!(
        ctx.total_chars <= BUDGET,
        "run {run}: loaded {} chars, over {BUDGET}; cut {:?}",
        ctx.total_chars,
        ctx.cut_blocks
    );
    let block_sum: usize = ctx.blocks.iter().map(|b| chars(&b.text)).sum();
    assert_eq!(block_sum, ctx.total_chars, "run {run}: total_chars");
    // `render` = every block, plus the rules (outside the budget) as
    // "## Memory rules\n" + rules + "\n\n" when there are rules.
    let rules_part = if ctx.rules.is_empty() {
        0
    } else {
        chars(RULES_HEADING) + 1 + chars(&ctx.rules) + 2
    };
    assert_eq!(
        chars(&ctx.render()),
        ctx.total_chars + rules_part,
        "run {run}: rendered text vs total_chars + rules"
    );
    seen.max_total = seen.max_total.max(ctx.total_chars);
    if memory_dir(dirs, bot).join("index.md").exists() || run > 0 {
        seen.index_lines = check_index(&memory_dir(dirs, bot), run);
    }
}

fn memory_dir(dirs: &Dirs, bot: &Kronbot) -> std::path::PathBuf {
    dirs.kronbot_memory_dir(&bot.id)
}

#[tokio::test]
async fn thirty_days_three_runs_a_day_loaded_never_over_16000() {
    let started = std::time::Instant::now();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let dirs = Dirs {
        data: root.into(),
        prompts: root.join("prompts"),
        logs: root.join("logs"),
        runs: root.join("runs"),
        backups: root.join("backups"),
        kronbots: root.join("kronbots"),
    };
    dirs.ensure().unwrap();
    let repo = Repo::open_in_memory().await.unwrap();
    let created = repo
        .create_kronbot(
            &dirs,
            NewKronbot {
                name: "Keeper".into(),
                role: "Office assistant".into(),
                instructions: "Keep the office running.".into(),
                working_style: "Brief.".into(),
                default_runtime: None,
                default_model: None,
                default_tools: None,
                default_secret_keys: vec![],
                default_cwd: None,
                memory_enabled: None,
                memory_char_limit: None,
            },
        )
        .await
        .unwrap();
    repo.upgrade_to_layout2(&dirs, &created).await.unwrap();
    let bot = repo.get_kronbot(&created.id).await.unwrap();
    assert_eq!(bot.memory_layout, 2);
    assert!(bot.memory_enabled);
    assert_eq!(
        repo.memory_settings(&bot.id).await.unwrap().budget_chars,
        DEFAULT_BUDGET_CHARS
    );
    assert_eq!(DEFAULT_BUDGET_CHARS, BUDGET);

    // An owner profile near its 1,500 limit: it is never cut, so it eats budget.
    let profile = (0..14)
        .map(|i| format!("Owner line {i}: prefers short updates on the weekly schedule and budget."))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(chars(&profile) <= 1_500);
    repo.save_owner_profile(&dirs, &profile, "cli").await.unwrap();

    let memory = memory_dir(&dirs, &bot);
    let mut sim = Sim {
        rng: Rng(0x5eed_c4c4_0000_0001),
        serial: 0,
        things: Vec::new(),
    };
    let mut seen = Seen {
        max_total: 0,
        index_lines: 0,
    };
    let mut edits_written = 0usize;
    let mut revisions_reported = 0usize;
    let mut over_limit_flags = 0usize;
    let mut notes_added = 0usize;
    let mut digests_written = 0usize;
    let mut t_ctx = std::time::Duration::ZERO;
    let mut t_open = std::time::Duration::ZERO;
    let mut t_commit = std::time::Duration::ZERO;
    let mut t_days = std::time::Duration::ZERO;
    // Fake clock: runs at 08:00, 13:00 and 18:00 UTC from Monday 2026-03-02.
    let day0: DateTime<Utc> = Utc.with_ymd_and_hms(2026, 3, 2, 0, 0, 0).unwrap();
    let new_kinds = [
        Kind::Project,
        Kind::Decision,
        Kind::Person,
        Kind::Fact,
        Kind::Skill,
        Kind::Project,
        Kind::Decision,
        Kind::Fact,
    ];

    for day in 0..DAYS {
        let mut last_now = day0;
        for slot in 0..RUNS_PER_DAY {
            let run = day * RUNS_PER_DAY + slot;
            let now = day0 + Duration::days(day as i64) + Duration::hours(8 + 5 * slot as i64);
            last_now = now;

            // Before every run: the read path stays within its bounds.
            let t = std::time::Instant::now();
            check_read_path(&repo, &dirs, &bot, &mut sim, run, &mut seen).await;
            t_ctx += t.elapsed();
            let t = std::time::Instant::now();

            // The run starts: a run row and the manifest.
            let run_id = repo
                .start_run_with_origin(
                    &dirs,
                    Trigger::Chat,
                    &RunOrigin::ChatTurn {
                        chat_turn_id: format!("turn-{run}"),
                    },
                    Some(&bot.id),
                )
                .await
                .unwrap()
                .id;
            let m = manifest::open(&dirs, &bot.id, &run_id).unwrap();
            t_open += t.elapsed();

            // The bot's edits. Kept under the per-run limits (15 files,
            // 12,000 chars added, 2 new skills, 5 playbook lines).
            let mut written: Vec<String> = Vec::new();

            // Two or three new files.
            let new_count = 2 + sim.rng.below(2);
            let mut skills_this_run = 0;
            for i in 0..new_count {
                let mut kind = new_kinds[(run * 3 + i) % new_kinds.len()];
                if kind == Kind::Skill {
                    if skills_this_run >= 1 {
                        kind = Kind::Decision;
                    } else {
                        skills_this_run += 1;
                    }
                }
                let (thing, text) = sim.new_file(kind);
                write(&memory, &thing.rel, &text);
                written.push(thing.rel.clone());
                sim.things.push(thing);
            }

            // Edit two or three existing files (not ones written this run).
            let older: Vec<Thing> = sim
                .things
                .iter()
                .filter(|t| !written.contains(&t.rel))
                .cloned()
                .collect();
            if !older.is_empty() {
                let edits = 2 + sim.rng.below(2);
                for _ in 0..edits {
                    let t = sim.rng.pick(&older).clone();
                    if written.contains(&t.rel) {
                        continue;
                    }
                    let text = std::fs::read_to_string(memory.join(&t.rel)).unwrap();
                    let lines: Vec<String> = match t.kind {
                        // Fact topics grow by lines; past 20 they are over limit.
                        Kind::Fact => (0..2).map(|_| format!("- {}", sim.sentence(10))).collect(),
                        Kind::Project => vec![
                            format!("- {}", sim.sentence(10)),
                            format!("- Talked to [[{}]] about it.", {
                                sim.some_id(Kind::Person).unwrap_or_else(|| t.id.clone())
                            }),
                        ],
                        _ => vec![format!("- {}", sim.sentence(12))],
                    };
                    write(&memory, &t.rel, &append(&text, &lines));
                    written.push(t.rel.clone());
                }
            }

            // Every 7th run one project grows well past its 3,000 limit.
            if run % 7 == 6 {
                let projects: Vec<Thing> = sim
                    .of(Kind::Project)
                    .into_iter()
                    .filter(|t| !written.contains(&t.rel))
                    .cloned()
                    .collect();
                if !projects.is_empty() {
                    let t = sim.rng.pick(&projects).clone();
                    let text = std::fs::read_to_string(memory.join(&t.rel)).unwrap();
                    let lines: Vec<String> = (0..30)
                        .map(|i| format!("- Log {run}.{i}: {}", sim.sentence(12)))
                        .collect();
                    write(&memory, &t.rel, &append(&text, &lines));
                    written.push(t.rel.clone());
                }
            }

            // The playbook: written on the first run, one line a day after
            // that (it grows past its 2,000 limit within the month).
            if run == 0 {
                let text = format!(
                    "---\nid: pbk-playbook-0001\ntitle: Playbook\n---\n- {}\n- {}\n- {}\n",
                    sim.sentence(12),
                    sim.sentence(12),
                    sim.sentence(12)
                );
                write(&memory, "playbook.md", &text);
                written.push("playbook.md".into());
            } else if slot == 1 {
                let text = std::fs::read_to_string(memory.join("playbook.md")).unwrap();
                let line = format!("- Day {day}: {}", sim.sentence(16));
                write(&memory, "playbook.md", &append(&text, &[line]));
                written.push("playbook.md".into());
            }
            assert!(written.len() <= 15, "run {run}: test wrote too many files");

            // A few notes.
            for _ in 0..(1 + sim.rng.below(3)) {
                let about = sim.rng.pick(&sim.things).clone();
                let text = format!(
                    "Run {run}: {} needs a follow-up on the {}. {}",
                    about.title,
                    sim.rng.pick(&WORDS),
                    sim.sentence(8)
                );
                repo.add_note(NewNote {
                    bot_id: &bot.id,
                    kind: *sim.rng.pick(&[NoteKind::Fact, NoteKind::Episode, NoteKind::Question]),
                    text: &text,
                    about: Some(&about.id),
                    author: Author::Bot,
                    rank: Rank::Bot,
                    trust: Trust::Exposed,
                    origin: NoteOrigin::Run,
                    run_id: Some(&run_id),
                })
                .await
                .unwrap_or_else(|e| panic!("run {run}: add_note failed: {e}"));
                notes_added += 1;
            }

            // The run ends: commit as the bot, trust `exposed`.
            let t = std::time::Instant::now();
            let rep = repo
                .commit_run_changes_at(
                    &dirs,
                    CommitInput {
                        bot: &bot,
                        manifest: &m,
                        run_id: Some(&run_id),
                        source: RevisionSource::Run,
                        author: Author::Bot,
                        trust: Trust::Exposed,
                        access: MemoryAccess::Write,
                        orphaned: false,
                        hold_all: None,
                    },
                    now,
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
            assert!(
                !rep.flags.contains(&RunFlag::LimitsExceeded),
                "run {run}: over the per-run limits"
            );
            assert_eq!(
                rep.revisions.len(),
                written.len(),
                "run {run}: one revision per written file; flags {:?}",
                rep.flags
            );
            t_commit += t.elapsed();
            over_limit_flags += rep
                .flags
                .iter()
                .filter(|f| matches!(f, RunFlag::OverLimit(_)))
                .count();
            edits_written += written.len();
            revisions_reported += rep.revisions.len();
            check_index(&memory, run);
        }
        // Once a day: the mechanical day, week and month digests.
        // `close_days` reads runs, revisions and notes by their `created_at`,
        // which the repo stamps with the wall clock (only frontmatter, the
        // index and usage take the commit's `now`). With the fake clock
        // nothing falls in its window, so it is given the wall clock here;
        // no assertion depends on that time.
        let _ = last_now;
        let t = std::time::Instant::now();
        let digests = repo
            .close_days(&dirs, &bot, Utc::now().timestamp_millis())
            .await
            .unwrap_or_else(|e| panic!("day {day}: close_days failed: {e}"));
        digests_written += digests.len();
        t_days += t.elapsed();
    }
    // And once more after the last run.
    check_read_path(&repo, &dirs, &bot, &mut sim, DAYS * RUNS_PER_DAY, &mut seen).await;

    // Not vacuous: far more knowledge than fits.
    let entities = repo.list_entities(&bot.id, None, false).await.unwrap();
    let (files_on_disk, chars_on_disk) = knowledge_chars(&memory);
    assert!(
        entities.len() > 2 * 40,
        "only {} entities",
        entities.len()
    );
    assert!(
        chars_on_disk > 3 * BUDGET,
        "only {chars_on_disk} chars of knowledge on disk"
    );
    assert!(over_limit_flags > 0, "no file ever grew past its limit");
    assert!(digests_written > 0, "close_days wrote nothing");

    // Nothing swallowed: every edit became a revision of a bot run.
    let revisions = repo.list_memory_revisions(&bot.id, 1000).await.unwrap();
    let run_revisions = revisions
        .iter()
        .filter(|r| r.source == RevisionSource::Run && r.run_id.is_some())
        .count();
    assert_eq!(revisions_reported, edits_written);
    assert_eq!(run_revisions, edits_written);

    println!("timing: ctx {t_ctx:?} open {t_open:?} commit {t_commit:?} days {t_days:?}");
    println!(
        "C4 (loader only): {} runs, {} entities, {files_on_disk} files with {chars_on_disk} chars on disk, \
         {notes_added} notes, {edits_written} revisions, {over_limit_flags} over-limit flags, \
         {digests_written} digest writes, largest total_chars {}, index lines {}, {:.1?}",
        DAYS * RUNS_PER_DAY,
        entities.len(),
        seen.max_total,
        seen.index_lines,
        started.elapsed()
    );
}
