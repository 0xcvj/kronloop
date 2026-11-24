//! Long-run memory simulations (plan Task 24; spec Appendix C rows C4, C5,
//! C52), in-process and fast: runs are committed through the repo the way
//! the runner commits them, the nightly sleep is `run_consolidation` with
//! the fake-claude fixture as the model, and time is the fake clock
//! (`KRONLOOP_FAKE_NOW_MS`). No test waits for real time and no model is
//! called.
//!
//! The spec's six months are not simulated day by day (each test must stay
//! at about 3 seconds). Two simulated days run on top of pre-dated state
//! that stands for the months before: closed day digests for the 31 days
//! and week digests for the 12 weeks before day 0, as the night before day
//! 0 left them (one more day digest crosses the 30-day line each night, so
//! each night's age-out has work), 40 knowledge files
//! made just under 180 days before day 0 and never used (more than the
//! index holds, crossing the 180-day line on night 0), and pending notes
//! already offered to 13 model passes. C4 also starts after two failed
//! nights.
//!
//! Digest age: day digests are aged out by sleep (spec §7.2 step 5), so
//! the "older than 30 days" bound is counted from the date of the last
//! sleep: after a night from that night's date, after a run from the date
//! of the sleep before it (the night before day 0 for the first runs).
//!
//! The tests share process environment variables, so they run one at a
//! time (`SERIAL`).
#![cfg(unix)]

#[path = "../../kronloop-core/tests/support/sim.rs"]
mod sim;

use chrono::NaiveDate;
use kronloop_core::db::Repo;
use kronloop_core::kronbot::{Kronbot, NewKronbot};
use kronloop_core::memory::sleep::SleepTrigger;
use kronloop_core::paths::Dirs;
use kronloop_run::consolidate::run_consolidation;
use sim::{check_bounds, date_of, midnight, set_now, Host, Sim, DAY, HOUR};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Simulated days per long-run test: the most that keeps each test at
/// about 3 seconds (a debug build on the owner's laptop).
const DAYS: usize = 2;
const RUNS_PER_DAY: usize = 3;

fn fixture() -> PathBuf {
    let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.pop();
    p.pop();
    p.join("tests/fixtures/fake-claude/fake-claude.sh")
}

/// The fake model: logs `<kind>` per call, then runs `$HOOKS/<kind>.sh`
/// (sourced, cwd = the call's work folder).
const MODEL: &str = r#"
kind=other
case "$*" in
  *"failed the checks"*) kind=fix ;;
  *"You grade answers"*) kind=judge ;;
  *"TASK.md"*) kind=sleep ;;
  *"memory test"*|*"Answer the one question"*) kind=answer ;;
esac
echo "$kind" >> "$CALLS"
if [ -f "$HOOKS/$kind.sh" ]; then . "$HOOKS/$kind.sh"; fi
"#;

/// A sleep model that always fails.
const MODEL_FAILS: &str = "exit 1\n";

/// A sleep model that follows the rules: the first 10 offered notes go
/// into a new fact topic `facts/night-<n>.md` (one fact line each) and are
/// marked `[x] … -> fct-night-<n>`; every other offered note is dropped.
fn model_files_notes(night: usize) -> String {
    format!(
        r#"n={night:04}
ids=$(grep -o '^\[ \] n-[0-9]*' NOTES.md | head -10 | sed 's/^\[ \] //')
if [ -n "$ids" ]; then
  mkdir -p files/facts
  {{
    printf -- '---\nid: fct-night-%s\ntitle: Night %s notes\nsummary: Notes filed on night %s\n---\n' "$n" "$n" "$n"
    grep '^\[ \] n-' NOTES.md | head -10 | sed 's/^\[ \] n-[0-9]* ([^)]*) /- /'
  }} > "files/facts/night-$n.md"
  for i in $ids; do sed -i "s/^\[ \] $i /[x] $i -> fct-night-$n /" NOTES.md; done
fi
sed -i 's/^\[ \] \(n-[0-9]*\) /[drop] \1 /' NOTES.md
"#
    )
}

struct H {
    _serial: tokio::sync::MutexGuard<'static, ()>,
    tmp: tempfile::TempDir,
    dirs: Dirs,
    repo: Repo,
    bot: Kronbot,
    /// Date of the last sleep: digest ages are counted from it.
    aged_on: NaiveDate,
    nights: usize,
    /// Per simulated day: the most notes pending after any run or the
    /// night (day 0 includes the seeded notes).
    pending_by_day: Vec<i64>,
    max_loaded: usize,
    max_index: usize,
    /// The night's sleep model: `false` fails, `true` files notes.
    files_notes: bool,
    started: Instant,
}

fn reset_env() {
    for var in [
        "KRONLOOP_UPKEEP_WAIT_MS",
        "KRONLOOP_SLEEP_BOT_RETRY_MS",
        "KRONLOOP_UPKEEP_SCALE",
        "KRONLOOP_UPKEEP_POLL_MS",
        "KRONLOOP_BOT_LOCK_WAIT_MS",
        "KRONLOOP_RUN_ID",
    ] {
        std::env::remove_var(var);
    }
}

impl H {
    /// A fresh layout 2 bot "Keeper" in a temp data dir, the fake model on
    /// PATH, the fake clock at `now`.
    async fn new(now: i64, files_notes: bool) -> H {
        let serial = SERIAL.lock().await;
        reset_env();
        let started = Instant::now();
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let dirs = Dirs {
            data: root.clone(),
            prompts: root.join("prompts"),
            logs: root.join("logs"),
            runs: root.join("runs"),
            backups: root.join("backups"),
            kronbots: root.join("kronbots"),
        };
        dirs.ensure().unwrap();
        set_now(now);
        let repo = Repo::open_file(&dirs.db_path()).await.unwrap();
        let created = repo
            .create_kronbot(
                &dirs,
                NewKronbot {
                    name: "Keeper".into(),
                    role: "Office assistant".into(),
                    instructions: "Keep the office running. Never share secrets.".into(),
                    working_style: "Brief.".into(),
                    default_runtime: None,
                    default_model: None,
                    default_tools: None,
                    default_secret_keys: vec![],
                    default_cwd: None,
                    memory_enabled: Some(true),
                    memory_char_limit: None,
                },
            )
            .await
            .unwrap();
        repo.upgrade_to_layout2(&dirs, &created).await.unwrap();
        let bot = repo.get_kronbot(&created.id).await.unwrap();

        let bin = root.join("bin");
        let hooks = root.join("hooks");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::write(root.join("model.sh"), MODEL).unwrap();
        let wrapper = format!(
            "#!/usr/bin/env bash\nexport FAKE_CLAUDE_SCRIPT='{}'\nexport CALLS='{}'\nexport HOOKS='{}'\nexport KRONLOOP_DATA_DIR='{}'\nexec '{}' \"$@\"\n",
            root.join("model.sh").display(),
            root.join("calls.txt").display(),
            hooks.display(),
            root.display(),
            fixture().display()
        );
        let claude = bin.join("claude");
        std::fs::write(&claude, wrapper).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("PATH", format!("{}:/usr/bin:/bin", bin.display()));
        std::env::set_var("KRONLOOP_DATA_DIR", &root);
        H {
            _serial: serial,
            tmp,
            dirs,
            repo,
            bot,
            aged_on: date_of(now),
            nights: 0,
            pending_by_day: Vec::new(),
            max_loaded: 0,
            max_index: 0,
            files_notes,
            started,
        }
    }

    fn memory(&self) -> PathBuf {
        self.dirs.kronbot_memory_dir(&self.bot.id)
    }

    fn conn(&self) -> rusqlite::Connection {
        let c = rusqlite::Connection::open(self.dirs.db_path()).unwrap();
        c.busy_timeout(Duration::from_secs(5)).unwrap();
        c
    }

    fn one_i64(&self, q: &str) -> i64 {
        self.conn().query_row(q, [], |r| r.get(0)).unwrap()
    }

    fn pending(&self) -> i64 {
        self.one_i64("SELECT count(*) FROM memory_notes WHERE state='pending'")
    }

    fn expired(&self) -> i64 {
        self.one_i64("SELECT count(*) FROM memory_notes WHERE state='expired_unreviewed'")
    }

    fn states(&self) -> Vec<String> {
        let c = self.conn();
        let mut s = c
            .prepare(
                "SELECT state FROM memory_consolidations WHERE bot_id=?1 ORDER BY started_at, rowid",
            )
            .unwrap();
        s.query_map([&self.bot.id], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    fn mode(&self) -> String {
        self.conn()
            .query_row(
                "SELECT consolidation_mode FROM kronbots WHERE id=?1",
                [&self.bot.id],
                |r| r.get(0),
            )
            .unwrap()
    }

    /// Writes tonight's sleep hook and runs the sleep at `at`.
    async fn sleep_at(&mut self, at: i64) -> i32 {
        set_now(at);
        let hook = if self.files_notes {
            model_files_notes(self.nights)
        } else {
            MODEL_FAILS.to_string()
        };
        std::fs::write(self.tmp.path().join("hooks/sleep.sh"), hook).unwrap();
        self.nights += 1;
        let exit = run_consolidation(
            &self.repo,
            &self.dirs,
            &self.bot.id,
            SleepTrigger::Schedule,
            None,
        )
        .await
        .unwrap();
        self.aged_on = date_of(at);
        exit
    }

    /// The pending-note figure of simulated day `slot` (the seeded notes
    /// count for day 0: they are what day 0 starts with).
    fn record_pending(&mut self, slot: usize) {
        let pending = self.pending();
        if self.pending_by_day.len() <= slot {
            self.pending_by_day.resize(slot + 1, 0);
        }
        self.pending_by_day[slot] = self.pending_by_day[slot].max(pending);
    }

    /// The bounds and the note figures; `slot` as in [`H::record_pending`].
    async fn check(&mut self, slot: usize, at: i64, label: &str) {
        let b = check_bounds(&self.repo, &self.dirs, &self.bot, at, self.aged_on, label).await;
        self.max_loaded = self.max_loaded.max(b.loaded);
        self.max_index = self.max_index.max(b.index_lines);
        self.record_pending(slot);
        if !self.files_notes {
            assert_eq!(self.expired(), 0, "{label}: a note expired");
        }
    }

    /// Notes waiting for sleep before the simulation: `count` notes, the
    /// first `offered` of them already offered to 13 model passes.
    async fn seed_notes(&self, at: i64, count: usize, offered: usize) {
        set_now(at);
        for i in 0..count {
            self.repo
                .add_note(kronloop_core::memory::notes::NewNote {
                    bot_id: &self.bot.id,
                    kind: kronloop_core::memory::notes::NoteKind::Fact,
                    text: &format!("Seeded note {i}: the backup runs on the {i}th."),
                    about: None,
                    author: kronloop_core::memory::Author::Bot,
                    rank: kronloop_core::memory::Rank::Bot,
                    trust: kronloop_core::memory::Trust::Exposed,
                    origin: kronloop_core::memory::notes::NoteOrigin::Run,
                    run_id: None,
                })
                .await
                .unwrap();
        }
        self.conn()
            .execute(
                "UPDATE memory_notes SET passes_seen=13 WHERE id IN \
                 (SELECT id FROM memory_notes ORDER BY created_at, id LIMIT ?1)",
                [offered as i64],
            )
            .unwrap();
    }

    /// `count` failed sleeps (the model failed) on the nights before
    /// `day0`, through the claim and finish the runner uses.
    async fn seed_failed_nights(&self, day0: i64, count: i64) {
        use kronloop_core::memory::sleep::{SleepFigures, SleepState};
        for back in (1..=count).rev() {
            set_now(day0 - back * DAY + 22 * HOUR);
            let c = self
                .repo
                .claim_consolidation(&self.bot.id, SleepTrigger::Schedule, std::process::id())
                .await
                .unwrap()
                .expect("claimed");
            self.repo
                .finish_consolidation(&c.id, SleepState::FailedModel, &SleepFigures::default())
                .await
                .unwrap();
        }
        assert_eq!(self.mode(), "full", "two failures are not yet mechanical");
    }

    /// Knowledge files on disk under `archive/` (not digests).
    fn archived_knowledge(&self) -> usize {
        sim::archived(&self.memory())
            .keys()
            .filter(|n| !n.starts_with("20"))
            .count()
    }

    /// Day digests on disk under `archive/`.
    fn archived_days(&self) -> usize {
        sim::archived(&self.memory())
            .keys()
            .filter(|n| n.len() == "2026-01-01.md".len() && n.starts_with("20"))
            .count()
    }
}

impl Host for H {
    fn repo(&self) -> &Repo {
        &self.repo
    }
    fn dirs(&self) -> &Dirs {
        &self.dirs
    }
    fn bot(&self) -> &Kronbot {
        &self.bot
    }

    async fn after_run(&mut self, day: usize, slot: usize, at: i64) {
        self.check(day, at, &format!("day {day} run {slot}")).await;
    }

    async fn night(&mut self, day: usize, at: i64) {
        self.sleep_at(at).await;
        let label = format!("day {day} night");
        let state = self.states().last().cloned().unwrap_or_default();
        if self.files_notes {
            assert_eq!(state, "completed", "{label}: the sleep {state}");
        }
        self.check(day, at, &label).await;
    }
}

/// Day 0 of every simulation: midnight UTC two days from now.
fn day0() -> i64 {
    midnight(date_of(chrono::Utc::now().timestamp_millis())) + 2 * DAY
}

/// The pre-dated state of both long-run tests (see the module comment).
async fn seed_long_run(h: &mut H, sim: &mut Sim, day0: i64, notes: usize) {
    // 40 knowledge files made 180 days ago less 10 hours, never used: more
    // than the index holds, and they cross the 180-day line on night 0.
    sim.seed_things(&h.repo, &h.dirs, &h.bot, day0 - 180 * DAY + 10 * HOUR, 40)
        .await;
    // Closed day digests for the 31 days and week digests for the 12 weeks
    // before day 0, as aged by the night before day 0: each night one more
    // day digest crosses its line.
    sim::seed_digests(&h.memory(), date_of(day0), 31, 12);
    h.seed_notes(day0 - 10 * DAY, notes, 10).await;
    h.record_pending(0);
    h.aged_on = date_of(day0 - DAY);
}

/// C4. Span: 2 simulated days of 3 runs each and a sleep each night, the
/// sleep's model failing every time. Seeded: 40 knowledge files made just
/// under 180 days before day 0 and never used, closed day digests for the
/// 31 days and week digests for the 12 weeks before day 0, 15 pending notes
/// (10 already offered to 13 model passes), and the two nights before day
/// 0 as failed sleeps. So night 0 is the third failure in a row (mechanical
/// mode from then on) and night 1 runs in mechanical mode. After every run
/// and every night: loaded memory ≤ 16,000 characters, `index.md` ≤ 40
/// lines, no day digest older than 30 days in `digests/day` (no week digest
/// older than 12 weeks), no note expired. At the end: health Error and
/// mechanical mode.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn long_run_model_never_runs() {
    let day0 = day0();
    let mut h = H::new(day0 - 181 * DAY, false).await;
    let mut sim = Sim::new(0x5eed_c4c4_0000_0004);
    seed_long_run(&mut h, &mut sim, day0, 15).await;
    h.seed_failed_nights(day0, 2).await;
    sim::simulate(&mut sim, &mut h, day0, DAYS, RUNS_PER_DAY).await;

    let states = h.states();
    assert_eq!(states.len(), DAYS + 2, "one sleep a night: {states:?}");
    assert_eq!(
        &states[..3],
        ["failed_model", "failed_model", "failed_model"],
        "{states:?}"
    );
    assert_eq!(h.mode(), "mechanical", "{states:?}");
    assert_eq!(h.expired(), 0);
    // Not vacuous: seeded state was aged out.
    let archived = h.archived_knowledge();
    assert!(archived > 0, "no unused knowledge file was archived");
    assert_eq!(h.archived_days(), DAYS, "one day digest aged out a night");
    println!(
        "C4 short: {DAYS} days, {} runs, {} nights, states {states:?}, largest load {}, \
         index lines {}, {archived} knowledge files archived, {} pending, {:.1?}",
        sim.runs,
        h.nights,
        h.max_loaded,
        h.max_index,
        h.pending(),
        h.started.elapsed()
    );
    let end = day0 + (DAYS as i64 - 1) * DAY + 23 * HOUR;
    let bot = h.repo.get_kronbot(&h.bot.id).await.unwrap();
    let health = h.repo.sleep_health(&bot, end).await.unwrap();
    assert!(
        !health.errors.is_empty(),
        "health is Error at the end; states {states:?}, health {health:?}"
    );
}

/// C5. Span: 2 simulated days of 3 runs each and a sleep each night, with
/// a sleep model that follows the rules (files up to 10 notes a night into
/// a new fact topic and drops the rest). Seeded as C4 (no failed nights),
/// but with 50 pending notes (10 already offered to 13 passes), so day 0
/// starts above 40. After every run and every night: the C4 bounds.
/// Pending notes are never above 40 on two days in a row; every sleep is
/// `completed` and has exactly one test score row ("before").
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn long_run_model_follows_rules() {
    let day0 = day0();
    let mut h = H::new(day0 - 181 * DAY, true).await;
    let mut sim = Sim::new(0x5eed_c5c5_0000_0005);
    seed_long_run(&mut h, &mut sim, day0, 50).await;
    sim::simulate(&mut sim, &mut h, day0, DAYS, RUNS_PER_DAY).await;

    let states = h.states();
    assert_eq!(states.len(), DAYS, "one sleep a night: {states:?}");
    assert!(states.iter().all(|s| s == "completed"), "{states:?}");
    let by_day = h.pending_by_day.clone();
    assert!(by_day[0] > 40, "the seed puts day 0 above 40: {by_day:?}");
    assert_eq!(by_day.len(), DAYS, "{by_day:?}");
    for w in by_day.windows(2) {
        assert!(
            w[0] <= 40 || w[1] <= 40,
            "pending above 40 two days in a row: {by_day:?}"
        );
    }
    // One test score row per night.
    let per_night: Vec<i64> = {
        let c = h.conn();
        let mut s = c
            .prepare(
                "SELECT (SELECT count(*) FROM memory_test_runs t \
                   WHERE t.consolidation_id = c.id AND t.phase = 'before' \
                   AND t.weighted_score IS NOT NULL) \
                 FROM memory_consolidations c WHERE c.bot_id=?1 ORDER BY c.started_at, c.rowid",
            )
            .unwrap();
        s.query_map([&h.bot.id], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(per_night, vec![1; DAYS], "test score rows per night");
    let filed = h.one_i64("SELECT count(*) FROM memory_notes WHERE state='merged'");
    assert!(filed > 0, "the model filed nothing");
    assert!(
        h.archived_knowledge() > 0,
        "no unused knowledge file was archived"
    );
    assert_eq!(h.archived_days(), DAYS, "one day digest aged out a night");
    println!(
        "C5 short: {DAYS} days, {} runs, {} nights, pending by day {by_day:?}, {filed} filed, \
         largest load {}, index lines {}, {} knowledge files archived, {:.1?}",
        sim.runs,
        h.nights,
        h.max_loaded,
        h.max_index,
        h.archived_knowledge(),
        h.started.elapsed()
    );
}

/// C52. Span: one seed run (the state to go back to), then 3 simulated
/// days of 2 runs each with a rule-following sleep each night, so sleep
/// revisions sit between the runs' revisions. Then a point-in-time restore
/// to the time right after the seed run: every knowledge file equals its
/// seeded text and every file made later is in the archive. Then the undo
/// of that restore: every knowledge file equals its text before the
/// restore. Nothing else is seeded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restore_after_three_days_then_undo() {
    let day0 = day0();
    let mut h = H::new(day0 - DAY, true).await;
    let mut sim = Sim::new(0x5eed_c52c_0000_0052);
    let memory = h.memory();
    sim.run_with(&h.repo, &h.dirs, &h.bot, day0 - DAY + 9 * HOUR, 6, 0, 0)
        .await;
    let start = sim::knowledge(&memory);
    assert!(start.len() >= 6, "{:?}", start.keys());
    let at = day0 - DAY + 10 * HOUR;

    sim::simulate(&mut sim, &mut h, day0, 3, 2).await;
    assert_eq!(h.states(), ["completed"; 3]);
    let before_restore = sim::knowledge(&memory);
    let changed = start
        .iter()
        .filter(|(rel, text)| before_restore.get(*rel) != Some(text))
        .count();
    let made_later: Vec<String> = before_restore
        .keys()
        .filter(|rel| !start.contains_key(*rel))
        .cloned()
        .collect();
    assert!(changed > 0, "no seeded file was edited");
    assert!(
        made_later.iter().any(|r| r.starts_with("facts/night-")),
        "no sleep-made file: {made_later:?}"
    );

    set_now(day0 + 3 * DAY + 9 * HOUR);
    let bot = h.repo.get_kronbot(&h.bot.id).await.unwrap();
    let report = h.repo.restore_at(&h.dirs, &bot, at).await.unwrap();
    assert_eq!(sim::knowledge(&memory), start, "restored to the seed");
    let archive = sim::archived(&memory);
    for rel in &made_later {
        let name = Path::new(rel).file_name().unwrap().to_string_lossy();
        let text = &before_restore[rel];
        assert!(
            archive
                .get(name.as_ref())
                .is_some_and(|texts| texts.contains(text)),
            "{rel} made later is in the archive"
        );
    }
    assert!(!report.notes_after.is_empty(), "later notes are listed");

    set_now(day0 + 3 * DAY + 10 * HOUR);
    let undo_at = report.undo_at.expect("the restore changed files");
    h.repo.restore_at(&h.dirs, &bot, undo_at).await.unwrap();
    assert_eq!(
        sim::knowledge(&memory),
        before_restore,
        "the undo brings the state before the restore back"
    );
    println!(
        "C52: {} runs, 3 nights, {changed} seeded files edited, {} made later, {:.1?}",
        sim.runs,
        made_later.len(),
        h.started.elapsed()
    );
}
