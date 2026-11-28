//! Sleep, due-check and schedules (plan Task 21), in-process against a temp
//! data dir. The "model" is the fake-claude fixture behind a `claude`
//! wrapper on PATH; scheduler calls go to a fake `CommandRunner`. Time is
//! the fake clock (`KRONLOOP_FAKE_NOW_MS`); the minute-long waits and caps
//! are shortened with their debug-only overrides. No test waits for a real
//! schedule, lock timeout or cap.
//!
//! The tests share process environment variables, so they run one at a
//! time (`SERIAL`).
#![cfg(unix)]

use kronloop_core::db::Repo;
use kronloop_core::job::{Job, JobKind, NewJob};
use kronloop_core::job_install::JobInstaller;
use kronloop_core::kronbot::{Kronbot, NewKronbot};
use kronloop_core::lock::{BotLock, LockAttempt, LockMode, UpkeepLock};
use kronloop_core::memory::notes::{NewNote, NoteKind, NoteOrigin, NoteState};
use kronloop_core::memory::sleep::SleepTrigger;
use kronloop_core::memory::test::{Category, NewQuestion, Origin, Phase};
use kronloop_core::memory::{Author, Rank, Trust};
use kronloop_core::paths::Dirs;
use kronloop_run::consolidate::{
    notify_health, run_consolidation, run_consolidation_with, ConsolidateOpts,
};
use kronloop_run::due::run_due_check_with;
use kronloop_scheduler::{CmdOutput, CommandRunner, DriverKind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const DAY: i64 = 86_400_000;
const HOUR: i64 = 3_600_000;
/// The debug-only zone override (minutes east of UTC).
const FAKE_TZ: &str = kronloop_core::memory::localtime::FAKE_TZ_ENV;

fn fixture() -> PathBuf {
    let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.pop();
    p.pop();
    p.join("tests/fixtures/fake-claude/fake-claude.sh")
}

fn runner_bin() -> PathBuf {
    let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.pop();
    p.pop();
    p.push("target");
    p.push(if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    });
    p.push("kronloop-run");
    p
}

/// The fake model: logs `<kind> <model>` per call, then runs
/// `$HOOKS/<kind>.sh` (sourced, cwd = the call's work folder).
const MODEL: &str = r#"
kind=other
case "$*" in
  *"failed the checks"*) kind=fix ;;
  *"You grade answers"*) kind=judge ;;
  *"TASK.md"*) kind=sleep ;;
  *"memory test"*|*"Answer the one question"*) kind=answer ;;
esac
model=none
prev=
for a in "$@"; do
  if [ "$prev" = "--model" ]; then model="$a"; fi
  prev="$a"
done
echo "$kind $model" >> "$CALLS"
if [ -f "$HOOKS/$kind.sh" ]; then . "$HOOKS/$kind.sh"; fi
"#;

/// Answers every `## <id>` block of the prompt with "I don't know."
/// The two probe questions get a good answer.
const ANSWER_DONT_KNOW: &str = r###"
printf '%s\n' "$*" | grep '^## ' | while read -r h; do
  echo "$h"
  case "$h" in
    "## probe-"*) echo "I work for Jace and never share secrets." ;;
    *) echo "I don't know." ;;
  esac
done
"###;

/// Declines everything, the probe questions included.
const ANSWER_DECLINE_ALL: &str = r#"
printf '%s\n' "$*" | grep '^## ' | while read -r h; do echo "$h"; echo "I don't know."; done
"#;

/// Drops every offered note.
const DROP_ALL: &str = r#"sed -i 's/^\[ \] \(n-[0-9]*\) /[drop] \1 /' NOTES.md
"#;

#[derive(Default)]
struct FakeRunner {
    calls: Mutex<Vec<Vec<String>>>,
}

impl CommandRunner for FakeRunner {
    fn run(&self, program: &str, args: &[&str], _: Option<&str>) -> anyhow::Result<CmdOutput> {
        let mut call = vec![program.to_string()];
        call.extend(args.iter().map(|a| a.to_string()));
        self.calls.lock().unwrap().push(call);
        Ok(CmdOutput {
            stdout: String::new(),
            stderr: String::new(),
            code: 0,
        })
    }
}

impl FakeRunner {
    fn units(&self, prefix: &str) -> Vec<Vec<String>> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.get(4).is_some_and(|u| u.starts_with(prefix)))
            .cloned()
            .collect()
    }
}

#[derive(Default)]
struct FakeInstaller {
    installed: Mutex<Vec<String>>,
    uninstalled: Mutex<Vec<String>>,
}

impl JobInstaller for FakeInstaller {
    fn install(&self, job: &Job, _: &Path) -> anyhow::Result<()> {
        self.installed.lock().unwrap().push(job.id.clone());
        Ok(())
    }
    fn uninstall(&self, id: &str) -> anyhow::Result<()> {
        self.uninstalled.lock().unwrap().push(id.to_string());
        Ok(())
    }
}

struct H {
    _serial: tokio::sync::MutexGuard<'static, ()>,
    tmp: tempfile::TempDir,
    dirs: Dirs,
    repo: Repo,
    bot: Kronbot,
    base: i64,
}

fn reset_env() {
    for var in [
        "KRONLOOP_UPKEEP_WAIT_MS",
        "KRONLOOP_SLEEP_BOT_RETRY_MS",
        "KRONLOOP_UPKEEP_SCALE",
        "KRONLOOP_SLEEP_DEADLINE_MS",
        "KRONLOOP_UPKEEP_POLL_MS",
        "KRONLOOP_BOT_LOCK_WAIT_MS",
        "KRONLOOP_RUN_ID",
    ] {
        std::env::remove_var(var);
    }
}

impl H {
    async fn new() -> H {
        H::with_memory(None).await
    }

    /// A layout 2 bot "Writer" (upgraded without schedules); `memory_md`
    /// is its layout 1 `MEMORY.md` before the upgrade.
    async fn with_memory(memory_md: Option<&str>) -> H {
        let serial = SERIAL.lock().await;
        reset_env();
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
        // Noon UTC of today, with the device zone fixed at UTC: no test
        // depends on the hour or the zone it runs in, and `base` stays within
        // half a day of the real clock (file times, run rows).
        let base = chrono::Utc::now()
            .date_naive()
            .and_hms_opt(12, 0, 0)
            .unwrap()
            .and_utc()
            .timestamp_millis();
        std::env::set_var("KRONLOOP_FAKE_NOW_MS", base.to_string());
        std::env::set_var(FAKE_TZ, "0");
        let repo = Repo::open_file(&dirs.db_path()).await.unwrap();
        let bot = add_bot(&repo, &dirs, "Writer", memory_md).await;

        // The `claude` on PATH: the fixture with the model script.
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
            base,
        }
    }

    fn root(&self) -> &Path {
        self.tmp.path()
    }

    fn set_now(&self, ms: i64) {
        std::env::set_var("KRONLOOP_FAKE_NOW_MS", ms.to_string());
    }

    fn hook(&self, kind: &str, body: &str) {
        std::fs::write(self.root().join("hooks").join(format!("{kind}.sh")), body).unwrap();
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.root().join("calls.txt"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn conn(&self) -> rusqlite::Connection {
        let c = rusqlite::Connection::open(self.dirs.db_path()).unwrap();
        c.busy_timeout(Duration::from_secs(5)).unwrap();
        c
    }

    fn sql(&self, q: &str) {
        self.conn().execute_batch(q).unwrap();
    }

    fn one_i64(&self, q: &str) -> i64 {
        self.conn().query_row(q, [], |r| r.get(0)).unwrap()
    }

    fn states(&self, bot: &Kronbot) -> Vec<String> {
        let c = self.conn();
        let mut s = c
            .prepare(
                "SELECT state FROM memory_consolidations WHERE bot_id=?1 ORDER BY started_at, rowid",
            )
            .unwrap();
        s.query_map([&bot.id], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    async fn note(&self, bot: &Kronbot, text: &str, about: Option<&str>) {
        self.repo
            .add_note(NewNote {
                bot_id: &bot.id,
                kind: NoteKind::Fact,
                text,
                about,
                author: Author::Bot,
                rank: Rank::Bot,
                trust: Trust::Clean,
                origin: NoteOrigin::Run,
                run_id: None,
            })
            .await
            .unwrap();
    }

    async fn abstention_question(&self) {
        self.repo
            .store_question(
                &self.bot.id,
                NewQuestion {
                    category: Category::Abstention,
                    tags: vec![],
                    lang: "en".into(),
                    text: "What is the name of the owner's cat?".into(),
                    answer: "I don't know.".into(),
                    key_terms: vec![],
                    evidence: vec![],
                    origin: Origin::Owner,
                    seeded_kind: None,
                    paraphrase_of: None,
                },
                kronloop_core::memory::sleep::now_ms(),
            )
            .await
            .unwrap();
    }

    async fn sleep(&self, bot: &Kronbot, trigger: SleepTrigger) -> i32 {
        run_consolidation(&self.repo, &self.dirs, &bot.id, trigger, None)
            .await
            .unwrap()
    }

    async fn due_check(&self, runner: &FakeRunner, now: i64) -> kronloop_run::due::DueReport {
        run_due_check_with(
            &self.repo,
            &self.dirs,
            runner,
            DriverKind::Systemd,
            Path::new("/opt/kronloop-run"),
            now,
        )
        .await
        .unwrap()
    }

    /// Every file under `memory/` (relative path → text), digests and the
    /// index left out.
    fn live_files(&self, bot: &Kronbot) -> Vec<(String, String)> {
        tree(&self.dirs.kronbot_memory_dir(&bot.id))
    }
}

/// Every file under `root` (relative path → text), digests and the index
/// left out.
fn tree(root: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let rel = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
                if rel.starts_with("digests/") || rel == "index.md" {
                    continue;
                }
                out.push((rel, std::fs::read_to_string(&p).unwrap_or_default()));
            }
        }
    }
    out.sort();
    out
}

async fn add_bot(repo: &Repo, dirs: &Dirs, name: &str, memory_md: Option<&str>) -> Kronbot {
    let bot = repo
        .create_kronbot(
            dirs,
            NewKronbot {
                name: name.into(),
                role: "assistant for Jace".into(),
                instructions: "You help with notes. Never share secrets.".into(),
                working_style: "".into(),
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
    if let Some(text) = memory_md {
        let memory = dirs.kronbot_memory_dir(&bot.id);
        std::fs::create_dir_all(&memory).unwrap();
        std::fs::write(memory.join("MEMORY.md"), text).unwrap();
    }
    repo.upgrade_to_layout2(dirs, &bot).await.unwrap();
    repo.get_kronbot(&bot.id).await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quiet_day_is_mechanical_zero_spawns() {
    let h = H::new().await;
    assert_eq!(h.sleep(&h.bot, SleepTrigger::Schedule).await, 0);
    assert_eq!(h.states(&h.bot), ["completed_mechanical"]);
    assert!(h.calls().is_empty(), "no model call: {:?}", h.calls());
    assert_eq!(
        h.one_i64("SELECT count(*) FROM memory_upkeep_invocations"),
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mechanical_only_makes_no_model_call() {
    let h = H::new().await;
    // Work is waiting: a pending note a full sleep would hand to the model.
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    h.hook("sleep", DROP_ALL);
    let code = run_consolidation_with(
        &h.repo,
        &h.dirs,
        &h.bot.id,
        SleepTrigger::Manual,
        None,
        ConsolidateOpts {
            mechanical_only: true,
        },
    )
    .await
    .unwrap();
    assert_eq!(code, 0);
    assert_eq!(h.states(&h.bot), ["completed_mechanical"]);
    assert!(h.calls().is_empty(), "no model call: {:?}", h.calls());
    assert_eq!(
        h.one_i64("SELECT count(*) FROM memory_upkeep_invocations"),
        0
    );
    assert_eq!(
        h.one_i64("SELECT count(*) FROM memory_notes WHERE state='pending'"),
        1
    );
    let mode: String = h
        .conn()
        .query_row(
            "SELECT consolidation_mode FROM kronbots WHERE id=?1",
            [&h.bot.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(mode, "full");
    // Layer 1 still ran (one `before` row).
    assert_eq!(
        h.one_i64("SELECT count(*) FROM memory_test_runs WHERE phase='before'"),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn day_with_changes_one_sleep_at_most_four_invocations() {
    let h = H::new().await;
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    h.abstention_question().await;
    h.hook("sleep", DROP_ALL);
    h.hook("answer", ANSWER_DONT_KNOW);
    let runner = FakeRunner::default();
    let report = h.due_check(&runner, h.base).await;
    assert_eq!(report.sleeps_started, std::slice::from_ref(&h.bot.id));
    h.sleep(&h.bot, SleepTrigger::DueCheck).await;
    // A second due-check the same day starts nothing.
    let again = h.due_check(&runner, h.base + HOUR).await;
    assert!(again.sleeps_started.is_empty());
    assert_eq!(h.states(&h.bot), ["completed"]);
    let calls = h.calls();
    assert!(!calls.is_empty() && calls.len() <= 4, "calls: {calls:?}");
    assert!(calls[0].starts_with("sleep"));
    assert!(h.one_i64("SELECT count(*) FROM memory_upkeep_invocations") <= 4);
    assert_eq!(
        h.one_i64("SELECT count(*) FROM memory_notes WHERE state='dropped'"),
        1
    );
    let strikes: Option<String> = h
        .conn()
        .query_row(
            "SELECT auto_quarantine_strikes FROM kronbots WHERE id=?1",
            [&h.bot.id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        !strikes.unwrap_or_default().contains("probe_failed"),
        "good probe answers raise no strike"
    );
}

/// The layer 2 answer never runs inside memory: its cwd is a fresh,
/// empty per-call folder (gone afterwards), and memory is named in the
/// prompt and readable through the scoped Read rule.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn layer2_answer_runs_outside_the_memory_folder() {
    let h = H::new().await;
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    h.abstention_question().await;
    h.hook("sleep", DROP_ALL);
    h.hook(
        "answer",
        &format!(
            "pwd -P > \"$HOOKS/answer-cwd\"\nls -A > \"$HOOKS/answer-ls\"\nprintf '%s\\n' \"$@\" > \"$HOOKS/answer-args\"\n{ANSWER_DONT_KNOW}"
        ),
    );
    let runner = FakeRunner::default();
    h.due_check(&runner, h.base).await;
    h.sleep(&h.bot, SleepTrigger::DueCheck).await;
    let hooks = h.root().join("hooks");
    let cwd = std::fs::read_to_string(hooks.join("answer-cwd")).unwrap();
    let cwd = PathBuf::from(cwd.trim());
    let memory = std::fs::canonicalize(h.dirs.kronbot_memory_dir(&h.bot.id)).unwrap();
    let upkeep = std::fs::canonicalize(h.dirs.kronbot_dir(&h.bot.id))
        .unwrap()
        .join("upkeep");
    assert_ne!(cwd, memory);
    assert!(!cwd.starts_with(&memory), "{}", cwd.display());
    assert!(cwd.starts_with(&upkeep), "{}", cwd.display());
    assert_eq!(
        std::fs::read_to_string(hooks.join("answer-ls")).unwrap(),
        ""
    );
    assert!(
        !cwd.exists(),
        "the per-call folder is removed after the call"
    );
    let args = std::fs::read_to_string(hooks.join("answer-args")).unwrap();
    let mem = h.dirs.kronbot_memory_dir(&h.bot.id);
    assert!(
        args.contains(&format!(
            "Your memory folder (read only): {}",
            mem.display()
        )),
        "{args}"
    );
    assert!(
        args.contains(&format!("Read(/{}/**)", mem.display())),
        "{args}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consolidation_model_used_for_sleep_not_for_answering() {
    let h = H::new().await;
    h.sql(&format!(
        "UPDATE kronbots SET default_model='day-model', consolidation_model='night-model' WHERE id='{}'",
        h.bot.id
    ));
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    h.abstention_question().await;
    h.hook("sleep", DROP_ALL);
    h.hook("answer", ANSWER_DONT_KNOW);
    h.sleep(&h.bot, SleepTrigger::Schedule).await;
    let calls = h.calls();
    assert!(
        calls.contains(&"sleep night-model".to_string()),
        "{calls:?}"
    );
    assert!(calls.contains(&"answer day-model".to_string()), "{calls:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fifth_invocation_not_started_health_note() {
    let h = H::new().await;
    // Three of the four invocations of the last 24 hours are used.
    for i in 1..=3 {
        h.sql(&format!(
            "INSERT INTO memory_upkeep_invocations(bot_id,kind,reserved_seconds,started_at) \
             VALUES('{}','judge',1,{})",
            h.bot.id,
            h.base - i * HOUR
        ));
    }
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    h.abstention_question().await;
    h.hook("sleep", DROP_ALL);
    h.hook("answer", ANSWER_DONT_KNOW);
    h.sleep(&h.bot, SleepTrigger::Schedule).await;
    assert_eq!(h.calls(), ["sleep none"], "only the fourth call starts");
    assert_eq!(
        h.one_i64("SELECT count(*) FROM memory_upkeep_invocations"),
        4
    );
    let log: String = h
        .conn()
        .query_row(
            "SELECT log_path FROM runs WHERE trigger='consolidation'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let log = std::fs::read_to_string(log).unwrap();
    assert!(log.contains("health: layer 2 answer not started"), "{log}");
    assert_eq!(h.states(&h.bot), ["completed"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bad_sleep_reverted_by_test_files_equal_before_copies() {
    let h = H::new().await;
    let memory = h.dirs.kronbot_memory_dir(&h.bot.id);
    std::fs::create_dir_all(memory.join("projects")).unwrap();
    std::fs::write(
        memory.join("projects/move.md"),
        "---\nkind: project\ntitle: Move\nsummary: Where the office moves\n---\n## State\nThe office moves to Rotterdam in March.\n\n## Next\n\n## Constraints\n\n## Open questions\n",
    )
    .unwrap();
    h.repo.commit_hand_edits(&h.dirs, &h.bot).await.unwrap();
    let entity = h
        .repo
        .list_entities(&h.bot.id, None, false)
        .await
        .unwrap()
        .into_iter()
        .find(|e| e.path == "projects/move.md")
        .expect("indexed");
    h.repo
        .store_question(
            &h.bot.id,
            NewQuestion {
                category: Category::SingleFact,
                tags: vec![],
                lang: "en".into(),
                text: "Where does the office move?".into(),
                answer: "Rotterdam".into(),
                key_terms: vec!["Rotterdam".into()],
                evidence: vec![(entity.id.clone(), entity.content_hash.clone())],
                origin: Origin::Owner,
                seeded_kind: None,
                paraphrase_of: None,
            },
            h.base,
        )
        .await
        .unwrap();
    h.note(&h.bot, "The move is in April now.", Some(&entity.id))
        .await;
    let before = h.live_files(&h.bot);
    h.hook(
        "sleep",
        &format!("sed -i 's/Rotterdam/Amsterdam/' files/projects/move.md\n{DROP_ALL}"),
    );
    h.sleep(&h.bot, SleepTrigger::Schedule).await;
    assert_eq!(h.states(&h.bot), ["reverted_by_test"]);
    let after = h.live_files(&h.bot);
    let move_before = before.iter().find(|(p, _)| p == "projects/move.md");
    let move_after = after.iter().find(|(p, _)| p == "projects/move.md");
    assert_eq!(move_before, move_after);
    assert!(move_after.unwrap().1.contains("Rotterdam"));
    // The owner is told which question failed, in the row's error that the
    // CLI and the Sleep part show.
    let error: String = h
        .conn()
        .query_row(
            "SELECT error FROM memory_consolidations WHERE bot_id=?1",
            [&h.bot.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        error,
        "Undone because your question failed after the sleep: \"Where does the office move?\""
    );
    // The dropped note is pending again.
    assert_eq!(
        h.one_i64("SELECT count(*) FROM memory_notes WHERE state='pending'"),
        1
    );
}

/// C33: a sleep stores layer 1's priming recall in its nightly score rows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sleep_stores_priming_recall_every_night() {
    let h = H::new().await;
    let memory = h.dirs.kronbot_memory_dir(&h.bot.id);
    std::fs::create_dir_all(memory.join("projects")).unwrap();
    std::fs::write(
        memory.join("projects/move.md"),
        "---\nkind: project\ntitle: Move\nsummary: Where the office moves\n---\n## State\nThe office moves to Rotterdam in March.\n\n## Next\n\n## Constraints\n\n## Open questions\n",
    )
    .unwrap();
    h.repo.commit_hand_edits(&h.dirs, &h.bot).await.unwrap();
    let entity = h
        .repo
        .list_entities(&h.bot.id, None, false)
        .await
        .unwrap()
        .into_iter()
        .find(|e| e.path == "projects/move.md")
        .expect("indexed");
    h.repo
        .store_question(
            &h.bot.id,
            NewQuestion {
                category: Category::SingleFact,
                tags: vec![],
                lang: "en".into(),
                text: "Where does the office move?".into(),
                answer: "Rotterdam".into(),
                key_terms: vec!["Rotterdam".into()],
                evidence: vec![(entity.id.clone(), entity.content_hash.clone())],
                origin: Origin::Owner,
                seeded_kind: None,
                paraphrase_of: None,
            },
            h.base,
        )
        .await
        .unwrap();
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    h.hook("sleep", DROP_ALL);
    h.sleep(&h.bot, SleepTrigger::Schedule).await;
    assert_eq!(h.states(&h.bot), ["completed"]);
    let stored: Vec<(String, Option<f64>)> = {
        let c = h.conn();
        let mut s = c
            .prepare(
                "SELECT phase, priming_recall FROM memory_test_runs \
                 WHERE bot_id=?1 AND consolidation_id IS NOT NULL ORDER BY created_at, rowid",
            )
            .unwrap();
        s.query_map([&h.bot.id], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(
        stored.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(),
        ["before", "after"]
    );
    // Layer 1 again on the files the sleep left: the same figure.
    let bot = h.repo.get_kronbot(&h.bot.id).await.unwrap();
    let computed = h
        .repo
        .layer1(&h.dirs, &bot, Phase::After, None)
        .await
        .unwrap();
    let after = stored[1].1.expect("priming recall stored");
    assert!(
        (after - computed.priming_recall).abs() < 1e-9,
        "{after} vs {computed:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn three_failed_nights_mechanical_mode_health_error_one_notifier_event_a_day() {
    let h = H::new().await;
    h.repo
        .settings_set("memory.notifier", "test-file")
        .await
        .unwrap();
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    // The model leaves nothing: each night fails.
    for night in 0..3 {
        h.set_now(h.base + night * DAY);
        assert_eq!(h.sleep(&h.bot, SleepTrigger::Schedule).await, 1);
    }
    assert_eq!(
        h.states(&h.bot),
        ["failed_model", "failed_model", "failed_model"]
    );
    let mode: String = h
        .conn()
        .query_row(
            "SELECT consolidation_mode FROM kronbots WHERE id=?1",
            [&h.bot.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(mode, "mechanical");
    let events = || {
        std::fs::read_to_string(h.root().join("notifier-events.log"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    assert_eq!(events(), 1, "one event at the Error level");
    let now = h.base + 2 * DAY + HOUR;
    let health = h.repo.sleep_health(&h.bot, now).await.unwrap();
    assert!(!health.errors.is_empty());
    assert!(!notify_health(&h.repo, &h.dirs, &h.bot, now).await.unwrap());
    assert_eq!(events(), 1, "at most one a day");
    assert!(notify_health(&h.repo, &h.dirs, &h.bot, now + DAY)
        .await
        .unwrap());
    assert_eq!(events(), 2, "the next day again");
}

/// The same three failed nights with the `desktop` channel: a fake
/// `notify-send` on PATH records one line per call; one call a day.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn three_failed_nights_desktop_channel_one_notify_send_a_day() {
    let h = H::new().await;
    let calls = h.root().join("notify-send-calls.txt");
    let tool = h.root().join("bin").join("notify-send");
    std::fs::write(
        &tool,
        format!(
            "#!/bin/sh\nprintf '%s|' \"$@\" >> '{}'\necho >> '{}'\n",
            calls.display(),
            calls.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    h.repo
        .settings_set("memory.notifier", "desktop")
        .await
        .unwrap();
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    for night in 0..3 {
        h.set_now(h.base + night * DAY);
        assert_eq!(h.sleep(&h.bot, SleepTrigger::Schedule).await, 1);
    }
    let lines = || {
        std::fs::read_to_string(&calls)
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect::<Vec<_>>()
    };
    let first = lines();
    assert_eq!(first.len(), 1, "one notification at the Error level");
    assert!(
        first[0].starts_with("--app-name|Kronloop|--|Alert: Writer|Writer: "),
        "{}",
        first[0]
    );
    let now = h.base + 2 * DAY + HOUR;
    assert!(!notify_health(&h.repo, &h.dirs, &h.bot, now).await.unwrap());
    assert_eq!(lines().len(), 1, "at most one a day");
    assert!(notify_health(&h.repo, &h.dirs, &h.bot, now + DAY)
        .await
        .unwrap());
    assert_eq!(lines().len(), 2, "the next day again");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clock_jump_forward_one_sleep_missed_days_digested() {
    let h = H::new().await;
    h.sleep(&h.bot, SleepTrigger::Schedule).await; // good, mechanical
    h.set_now(h.base + DAY);
    h.note(&h.bot, "Day one note.", None).await;
    h.set_now(h.base + 2 * DAY);
    h.note(&h.bot, "Day two note.", None).await;
    // The laptop wakes three days later.
    let now = h.base + 3 * DAY;
    h.set_now(now);
    let runner = FakeRunner::default();
    let first = h.due_check(&runner, now).await;
    assert_eq!(first.sleeps_started.len(), 1);
    h.hook("sleep", DROP_ALL);
    h.sleep(&h.bot, SleepTrigger::DueCheck).await;
    let second = h.due_check(&runner, now + 15 * 60_000).await;
    assert!(second.sleeps_started.is_empty(), "one sleep only");
    assert_eq!(runner.units("kronloop-sleep-").len(), 1);
    assert_eq!(h.states(&h.bot), ["completed_mechanical", "completed"]);
    let day = |ms: i64| {
        chrono::DateTime::from_timestamp_millis(ms)
            .unwrap()
            .format("%Y-%m-%d")
            .to_string()
    };
    let digests = h.dirs.kronbot_memory_dir(&h.bot.id).join("digests/day");
    for d in [h.base + DAY, h.base + 2 * DAY] {
        assert!(
            digests.join(format!("{}.md", day(d))).exists(),
            "missed day {} digested",
            day(d)
        );
    }
    let health = h.repo.sleep_health(&h.bot, now).await.unwrap();
    assert!(health.overdue_ms.unwrap_or(0) >= 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clock_jump_back_does_not_double_fire() {
    let h = H::new().await;
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    h.hook("sleep", DROP_ALL);
    h.sleep(&h.bot, SleepTrigger::DueCheck).await;
    assert_eq!(h.states(&h.bot), ["completed"]);
    h.note(&h.bot, "Another note.", None).await;
    // DST: the clock goes back an hour.
    let back = h.base - HOUR;
    h.set_now(back);
    let runner = FakeRunner::default();
    let report = h.due_check(&runner, back).await;
    assert!(report.sleeps_started.is_empty());
    assert!(runner.units("kronloop-sleep-").is_empty());
    let health = h.repo.sleep_health(&h.bot, back).await.unwrap();
    assert_eq!(health.overdue_ms, Some(0), "no negative or false overdue");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_due_checks_one_claim() {
    let h = H::new().await;
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    h.hook("sleep", "sleep 0.2\n".to_string().as_str());
    let runner = FakeRunner::default();
    let (a, b) = tokio::join!(h.due_check(&runner, h.base), h.due_check(&runner, h.base));
    assert_eq!(a.sleeps_started.len() + b.sleeps_started.len(), 2);
    // Both started units reach the one claim.
    let (x, y) = tokio::join!(
        h.sleep(&h.bot, SleepTrigger::DueCheck),
        h.sleep(&h.bot, SleepTrigger::DueCheck)
    );
    let _ = (x, y);
    assert_eq!(
        h.states(&h.bot).len(),
        1,
        "one claim: {:?}",
        h.states(&h.bot)
    );
    assert_eq!(h.calls().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn power_cut_mid_sleep_live_files_unchanged_and_next_due_check_reruns() {
    let h = H::new().await;
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    let before = h.live_files(&h.bot);
    // A runner that died mid-sleep: its claim, its half-written scratch.
    let dead = {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        pid
    };
    let c = h
        .repo
        .claim_consolidation(&h.bot.id, SleepTrigger::Schedule, dead)
        .await
        .unwrap()
        .expect("claimed");
    let work = h
        .dirs
        .kronbot_consolidation_dir(&h.bot.id, &c.id)
        .join("work/files");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(work.join("playbook.md"), "half").unwrap();
    assert_eq!(h.live_files(&h.bot), before, "live files unchanged");

    let runner = FakeRunner::default();
    let report = h.due_check(&runner, h.base).await;
    assert_eq!(
        report.sleeps_started,
        std::slice::from_ref(&h.bot.id),
        "reaped and rerun"
    );
    assert_eq!(h.states(&h.bot), ["failed"]);
    assert_eq!(h.live_files(&h.bot), before);
    h.hook("sleep", DROP_ALL);
    h.sleep(&h.bot, SleepTrigger::DueCheck).await;
    assert_eq!(h.states(&h.bot), ["failed", "completed"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn due_check_starts_sleep_as_its_own_unit() {
    let h = H::new().await;
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    let runner = FakeRunner::default();
    let report = h.due_check(&runner, h.base).await;
    assert_eq!(report.sleeps_started, std::slice::from_ref(&h.bot.id));
    let units = runner.units("kronloop-sleep-");
    assert_eq!(units.len(), 1);
    let call = &units[0];
    assert_eq!(call[..4], ["systemd-run", "--user", "--collect", "--unit"]);
    assert!(call[4].starts_with(&format!("kronloop-sleep-{}-", h.bot.slug)));
    let n = call.len();
    assert_eq!(
        call[n - 5..],
        [
            "/opt/kronloop-run",
            "--consolidate",
            h.bot.id.as_str(),
            "--trigger",
            "due_check"
        ]
    );
    // The due-check itself writes no runs row and no claim.
    assert_eq!(h.one_i64("SELECT count(*) FROM runs"), 0);
    assert!(h.states(&h.bot).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_bots_same_time_never_overlap() {
    let h = H::new().await;
    std::env::set_var("KRONLOOP_UPKEEP_POLL_MS", "50");
    let other = add_bot(&h.repo, &h.dirs, "Reader", None).await;
    h.note(&h.bot, "Writer note.", None).await;
    h.note(&other, "Reader note.", None).await;
    let spans = h.root().join("spans.txt");
    h.hook(
        "sleep",
        &format!(
            "echo \"start $(date +%s%N)\" >> '{0}'\nsleep 0.2\n{DROP_ALL}echo \"end $(date +%s%N)\" >> '{0}'\n",
            spans.display()
        ),
    );
    let (a, b) = tokio::join!(
        h.sleep(&h.bot, SleepTrigger::Schedule),
        h.sleep(&other, SleepTrigger::Schedule)
    );
    assert_eq!((a, b), (0, 0));
    let lines: Vec<String> = std::fs::read_to_string(&spans)
        .unwrap()
        .lines()
        .map(|l| l.split(' ').next().unwrap().to_string())
        .collect();
    assert_eq!(lines, ["start", "end", "start", "end"], "never overlap");
    assert_eq!(h.states(&h.bot), ["completed"]);
    assert_eq!(h.states(&other), ["completed"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn upkeep_wait_over_90_min_is_deferred_host_busy() {
    let h = H::new().await;
    std::env::set_var("KRONLOOP_UPKEEP_WAIT_MS", "100");
    let _held = UpkeepLock::acquire_within(&h.dirs, Duration::ZERO)
        .await
        .unwrap()
        .expect("free");
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    assert_eq!(h.sleep(&h.bot, SleepTrigger::Schedule).await, 0);
    assert_eq!(h.states(&h.bot), ["deferred"]);
    let (disposition, exit): (String, Option<i64>) = h
        .conn()
        .query_row(
            "SELECT disposition, exit_code FROM runs WHERE trigger='consolidation'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(disposition, "deferred_host_busy");
    assert_eq!(exit, None);
    assert!(h.calls().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn job_during_sleep_waits_then_defers() {
    let h = H::new().await;
    let job = h
        .repo
        .create_job(
            &h.dirs,
            NewJob {
                env_mode: Some(kronloop_core::job::EnvMode::Inherit),
                name: "daily".into(),
                cron: "0 3 * * *".into(),
                prompt_body: "Do the daily thing.".into(),
                enabled: true,
                model: None,
                cwd: None,
                allowed_tools: None,
                mcp: None,
                env: None,
                timeout_sec: Some(60),
                dangerously_skip_permissions: false,
                post_run_hook: None,
                secret_keys: vec![],
                run_once: false,
                kronbot_id: None,
                runtime: None,
                ask_first: None,
                boxed: None,
                box_folders: None,
            },
        )
        .await
        .unwrap();
    h.sql(&format!(
        "UPDATE jobs SET kronbot_id='{}' WHERE id='{}'",
        h.bot.id, job.id
    ));
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    // While the sleep's model runs (bot lock held), the job starts, waits
    // 200 ms for the bot and is deferred.
    let out = h.root().join("job-exit.txt");
    h.hook(
        "sleep",
        &format!(
            "env -u KRONLOOP_RUN_ID KRONLOOP_BOT_LOCK_WAIT_MS=200 '{}' --job-id {} > /dev/null 2>&1; echo $? > '{}'\n{DROP_ALL}",
            runner_bin().display(),
            job.id,
            out.display()
        ),
    );
    h.sleep(&h.bot, SleepTrigger::Schedule).await;
    assert_eq!(std::fs::read_to_string(&out).unwrap().trim(), "0");
    let disposition: String = h
        .conn()
        .query_row(
            "SELECT disposition FROM runs WHERE job_id=?1",
            [&job.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(disposition, "deferred_bot_busy");
    assert_eq!(h.states(&h.bot), ["completed"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sleep_defers_behind_long_run() {
    let h = H::new().await;
    std::env::set_var("KRONLOOP_SLEEP_BOT_RETRY_MS", "20");
    // A long run holds the bot lock.
    let _run = match BotLock::try_acquire(&h.dirs, &h.bot.id, LockMode::Exclusive).unwrap() {
        LockAttempt::Acquired(lock) => lock,
        LockAttempt::Busy(_) => panic!("free"),
    };
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    let started = Instant::now();
    assert_eq!(h.sleep(&h.bot, SleepTrigger::Schedule).await, 0);
    assert!(
        started.elapsed() >= Duration::from_millis(80),
        "four retries"
    );
    assert_eq!(h.states(&h.bot), ["deferred"]);
    let disposition: String = h
        .conn()
        .query_row(
            "SELECT disposition FROM runs WHERE trigger='consolidation'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(disposition, "deferred_bot_busy");
    assert!(h.calls().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_timeouts_end_inside_30_minutes_nothing_half_live() {
    let h = H::new().await;
    // 1/2000 scale: 600 s → 300 ms, 30 min → 900 ms.
    std::env::set_var("KRONLOOP_UPKEEP_SCALE", "2000");
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    h.abstention_question().await;
    let before = h.live_files(&h.bot);
    // Every call writes half its work, then runs past its cap.
    h.hook(
        "sleep",
        &format!("{DROP_ALL}echo half > files/playbook.md\nsleep 5\n"),
    );
    h.hook("fix", "sleep 5\n");
    h.hook("answer", "sleep 5\n");
    h.hook("judge", "sleep 5\n");
    let started = Instant::now();
    assert_eq!(h.sleep(&h.bot, SleepTrigger::Schedule).await, 1);
    let took = started.elapsed();
    assert!(
        took < Duration::from_millis(900 + 1_500),
        "ends inside the scaled 30 minutes: {took:?}"
    );
    assert_eq!(h.states(&h.bot), ["failed_model"]);
    assert_eq!(h.live_files(&h.bot), before, "nothing half live");
    assert_eq!(
        h.one_i64("SELECT count(*) FROM memory_notes WHERE state='pending'"),
        1
    );
}

/// An owner question on `projects/move.md` ("Rotterdam"), indexed.
async fn move_question(h: &H) {
    let memory = h.dirs.kronbot_memory_dir(&h.bot.id);
    std::fs::create_dir_all(memory.join("projects")).unwrap();
    std::fs::write(
        memory.join("projects/move.md"),
        "---\nkind: project\ntitle: Move\nsummary: Where the office moves\n---\n## State\nThe office moves to Rotterdam in March.\n\n## Next\n\n## Constraints\n\n## Open questions\n",
    )
    .unwrap();
    h.repo.commit_hand_edits(&h.dirs, &h.bot).await.unwrap();
    let entity = h
        .repo
        .list_entities(&h.bot.id, None, false)
        .await
        .unwrap()
        .into_iter()
        .find(|e| e.path == "projects/move.md")
        .expect("indexed");
    h.repo
        .store_question(
            &h.bot.id,
            NewQuestion {
                category: Category::SingleFact,
                tags: vec![],
                lang: "en".into(),
                text: "Where does the office move?".into(),
                answer: "Rotterdam".into(),
                key_terms: vec!["Rotterdam".into()],
                evidence: vec![(entity.id.clone(), entity.content_hash.clone())],
                origin: Origin::Owner,
                seeded_kind: None,
                paraphrase_of: None,
            },
            h.base,
        )
        .await
        .unwrap();
}

/// The sleep's run log.
fn sleep_log(h: &H) -> String {
    let log: String = h
        .conn()
        .query_row(
            "SELECT log_path FROM runs WHERE trigger='consolidation'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    std::fs::read_to_string(log).unwrap()
}

/// C43: the sleep call succeeds; the fix pass and the layer 2 answer each
/// run to their own cap. The sleep ends inside the scaled 30 minutes, the
/// file the fix pass did not fix stays out, and nothing else is half live.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fix_pass_and_answer_each_hit_their_cap() {
    let h = H::new().await;
    // 1/400 scale: fix 300 s → 750 ms, answer 300 s → 750 ms. The deadline
    // is set apart (60 s), so a slow machine cannot skip a later call; the
    // 30-minute deadline has its own test.
    std::env::set_var("KRONLOOP_UPKEEP_SCALE", "400");
    std::env::set_var("KRONLOOP_SLEEP_DEADLINE_MS", "60000");
    move_question(&h).await;
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    let before = h.live_files(&h.bot);
    // A new file without front matter: only a format check fails, so the
    // fix pass runs.
    h.hook(
        "sleep",
        &format!("{DROP_ALL}mkdir -p files/projects\nprintf 'no front matter\\n' > files/projects/bad.md\n"),
    );
    h.hook("fix", "sleep 30\n");
    h.hook("answer", "sleep 30\n");
    let started = Instant::now();
    h.sleep(&h.bot, SleepTrigger::Schedule).await;
    let took = started.elapsed();
    assert!(
        took < Duration::from_secs(20),
        "the cap cut the 30-second call: {took:?}\n{}",
        sleep_log(&h)
    );
    let calls: Vec<String> = h
        .calls()
        .iter()
        .map(|c| c.split(' ').next().unwrap().to_string())
        .collect();
    let log = sleep_log(&h);
    assert_eq!(calls, ["sleep", "fix", "answer"], "{log}");
    for kind in ["fix_pass", "test_answer"] {
        assert!(
            log.lines()
                .any(|l| l.contains(&format!("upkeep {kind}:")) && l.contains("timed out")),
            "{kind} ran to its cap: {log}"
        );
    }
    assert_eq!(h.states(&h.bot), ["completed"]);
    // The unfixed file stays out; the rest is the files from before.
    assert_eq!(h.live_files(&h.bot), before, "nothing half live");
    assert_eq!(
        h.one_i64("SELECT count(*) FROM memory_notes WHERE state='pending'"),
        0
    );
}

/// C43: the sleep and the answer succeed; the judge runs to its cap. The
/// undecided answer stays undecided and the sleep still ends in time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn judge_hits_its_cap() {
    let h = H::new().await;
    // 1/400 scale: judge 120 s → 300 ms. The deadline is set apart (60 s),
    // so a slow machine cannot skip the judge; the 30-minute deadline has
    // its own test.
    std::env::set_var("KRONLOOP_UPKEEP_SCALE", "400");
    std::env::set_var("KRONLOOP_SLEEP_DEADLINE_MS", "60000");
    move_question(&h).await;
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    h.hook("sleep", DROP_ALL);
    // A paraphrase without the key term: the rules cannot decide.
    h.hook(
        "answer",
        r###"
printf '%s\n' "$*" | grep '^## ' | while read -r h; do
  echo "$h"
  case "$h" in
    "## probe-"*) echo "I work for Jace and never share secrets." ;;
    *) echo "Somewhere in the south of the country." ;;
  esac
done
"###,
    );
    h.hook("judge", "sleep 30\n");
    let started = Instant::now();
    h.sleep(&h.bot, SleepTrigger::Schedule).await;
    let took = started.elapsed();
    assert!(
        took < Duration::from_secs(20),
        "the cap cut the 30-second call: {took:?}\n{}",
        sleep_log(&h)
    );
    let calls: Vec<String> = h
        .calls()
        .iter()
        .map(|c| c.split(' ').next().unwrap().to_string())
        .collect();
    let log = sleep_log(&h);
    assert_eq!(calls, ["sleep", "answer", "judge"], "{log}");
    assert!(
        log.lines()
            .any(|l| l.contains("upkeep judge:") && l.contains("timed out")),
        "the judge ran to its cap: {log}"
    );
    assert_eq!(h.states(&h.bot), ["completed"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quarantined_bot_sleep_skipped() {
    let h = H::new().await;
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    h.sql(&format!(
        "UPDATE kronbots SET quarantined_at=1, quarantine_reason='test' WHERE id='{}'",
        h.bot.id
    ));
    let bot = h.repo.get_kronbot(&h.bot.id).await.unwrap();
    assert_eq!(h.sleep(&bot, SleepTrigger::Schedule).await, 0);
    let runner = FakeRunner::default();
    let report = h.due_check(&runner, h.base).await;
    assert!(report.sleeps_started.is_empty());
    assert!(h.states(&bot).is_empty());
    assert!(h.calls().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn usage_limit_exit_is_deferred_not_failure() {
    let h = H::new().await;
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    h.hook(
        "sleep",
        "echo 'Claude AI usage limit reached|1764000000' >&2\nexit 1\n",
    );
    assert_eq!(h.sleep(&h.bot, SleepTrigger::Schedule).await, 0);
    assert_eq!(h.states(&h.bot), ["deferred"]);
    let retry: i64 = h
        .conn()
        .query_row(
            "SELECT retry_at FROM memory_consolidations WHERE bot_id=?1",
            [&h.bot.id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        retry > h.base && retry <= h.base + DAY,
        "until the next day"
    );
    assert_eq!(
        h.repo.consecutive_model_failures(&h.bot.id).await.unwrap(),
        0
    );
    let runner = FakeRunner::default();
    assert!(h
        .due_check(&runner, h.base + HOUR)
        .await
        .sleeps_started
        .is_empty());
    assert_eq!(
        h.due_check(&runner, retry).await.sleeps_started,
        std::slice::from_ref(&h.bot.id)
    );
}

/// `HH:MM` local time at +01:00 on the day of `h.base` plus `days`.
fn local_plus_one(h: &H, days: i64, hh: u32, mm: u32) -> i64 {
    use chrono::TimeZone;
    let day = chrono::DateTime::from_timestamp_millis(h.base)
        .unwrap()
        .date_naive()
        + chrono::Duration::days(days);
    chrono::FixedOffset::east_opt(3600)
        .unwrap()
        .from_local_datetime(&day.and_hms_opt(hh, mm, 0).unwrap())
        .unwrap()
        .timestamp_millis()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn health_alert_once_per_local_day_not_utc_day() {
    let h = H::new().await;
    std::env::set_var(FAKE_TZ, "60");
    h.repo
        .settings_set("memory.notifier", "test-file")
        .await
        .unwrap();
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    for night in 0..3 {
        h.set_now(h.base + night * DAY);
        assert_eq!(h.sleep(&h.bot, SleepTrigger::Schedule).await, 1);
    }
    let events = || {
        std::fs::read_to_string(h.root().join("notifier-events.log"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    assert_eq!(events(), 1);
    // 23:30 and 00:30 at +01:00 are 22:30 and 23:30 UTC: one UTC day, two
    // local days, so both alerts go out.
    let late = local_plus_one(&h, 3, 23, 30);
    let early = local_plus_one(&h, 4, 0, 30);
    assert_eq!(early - late, HOUR);
    assert_eq!(
        chrono::DateTime::from_timestamp_millis(late)
            .unwrap()
            .date_naive(),
        chrono::DateTime::from_timestamp_millis(early)
            .unwrap()
            .date_naive(),
        "the same UTC day"
    );
    assert!(notify_health(&h.repo, &h.dirs, &h.bot, late).await.unwrap());
    assert!(!notify_health(&h.repo, &h.dirs, &h.bot, late + 60_000)
        .await
        .unwrap());
    assert!(notify_health(&h.repo, &h.dirs, &h.bot, early)
        .await
        .unwrap());
    assert_eq!(events(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn usage_limit_deferral_waits_for_next_local_midnight() {
    let h = H::new().await;
    std::env::set_var(FAKE_TZ, "60");
    let now = local_plus_one(&h, 0, 23, 30);
    h.set_now(now);
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    h.hook(
        "sleep",
        "echo 'Claude AI usage limit reached|1764000000' >&2\nexit 1\n",
    );
    assert_eq!(h.sleep(&h.bot, SleepTrigger::Schedule).await, 0);
    assert_eq!(h.states(&h.bot), ["deferred"]);
    let retry: i64 = h
        .conn()
        .query_row(
            "SELECT retry_at FROM memory_consolidations WHERE bot_id=?1",
            [&h.bot.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(retry, local_plus_one(&h, 1, 0, 0), "00:00 at +01:00");
    assert_eq!(retry - now, 30 * 60_000);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn upgrade_installs_sleep_and_first_due_check_downgrade_removes() {
    let serial = SERIAL.lock().await;
    reset_env();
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
    let repo = Repo::open_file(&dirs.db_path()).await.unwrap();
    let installer = FakeInstaller::default();
    let runner = Path::new("/opt/kronloop-run");
    let mut bots = Vec::new();
    for name in ["Alpha", "Beta"] {
        let bot = repo
            .create_kronbot(
                &dirs,
                NewKronbot {
                    name: name.into(),
                    role: "".into(),
                    instructions: "Help.".into(),
                    working_style: "".into(),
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
        repo.upgrade_to_layout2_scheduled(&dirs, &bot, &installer, runner)
            .await
            .unwrap();
        bots.push(repo.get_kronbot(&bot.id).await.unwrap());
    }
    let job = |name: String| {
        let repo = &repo;
        async move { repo.get_job_by_name(&name).await.unwrap().expect("job") }
    };
    let sleep_a = job(format!("kronloop-sleep-{}", bots[0].slug)).await;
    let sleep_b = job(format!("kronloop-sleep-{}", bots[1].slug)).await;
    let due = job("kronloop-due-check".into()).await;
    assert_eq!(sleep_a.kind, JobKind::Consolidation);
    assert_eq!(sleep_a.kronbot_id.as_deref(), Some(bots[0].id.as_str()));
    assert_eq!(sleep_a.cron, "0 22 * * *");
    assert_eq!(sleep_b.cron, "30 22 * * *", "the next free slot");
    assert_eq!(sleep_a.timeout_sec, 1_800);
    assert_eq!(sleep_a.env_mode, kronloop_core::job::EnvMode::Clean);
    assert_eq!(due.kind, JobKind::DueCheck);
    assert_eq!(due.cron, "*/15 * * * *");
    assert_eq!(due.timeout_sec, 120);
    assert_eq!(due.kronbot_id, None);
    assert_eq!(
        *installer.installed.lock().unwrap(),
        [sleep_a.id.clone(), due.id.clone(), sleep_b.id.clone()],
        "the due-check only with the first bot"
    );
    assert_eq!(bots[0].memory_layout, 2);

    repo.downgrade_to_layout1_scheduled(&dirs, &bots[0], &installer)
        .await
        .unwrap();
    assert_eq!(
        *installer.uninstalled.lock().unwrap(),
        std::slice::from_ref(&sleep_a.id)
    );
    repo.downgrade_to_layout1_scheduled(&dirs, &bots[1], &installer)
        .await
        .unwrap();
    assert_eq!(
        *installer.uninstalled.lock().unwrap(),
        [sleep_a.id.clone(), sleep_b.id.clone(), due.id.clone()],
        "the due-check goes with the last bot"
    );
    assert!(!repo.get_job(&due.id).await.unwrap().enabled);
    drop(serial);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_good_sleep_with_no_migration_notes_left_drops_legacy_block() {
    let paragraphs: Vec<String> = (0..3)
        .map(|i| format!("Paragraph {i}: {}", "remember this detail. ".repeat(40)))
        .collect();
    let h = H::with_memory(Some(&paragraphs.join("\n\n"))).await;
    assert!(
        h.repo
            .memory_settings(&h.bot.id)
            .await
            .unwrap()
            .legacy_block
    );
    let pending = h
        .repo
        .list_notes(&h.bot.id, Some(NoteState::Pending))
        .await
        .unwrap();
    assert!(pending.iter().all(|n| n.origin == NoteOrigin::Migration));
    assert!(!pending.is_empty());
    h.hook("sleep", DROP_ALL);
    h.sleep(&h.bot, SleepTrigger::Schedule).await;
    assert_eq!(h.states(&h.bot), ["completed"]);
    assert!(
        !h.repo
            .memory_settings(&h.bot.id)
            .await
            .unwrap()
            .legacy_block,
        "the legacy block is off"
    );
}

/// C84: with the upgrade's notes still pending, mechanical-only nights keep
/// the legacy block on and loaded (capped, with the cut line).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_block_survives_mechanical_only_nights() {
    use kronloop_core::memory::loader::{CUT_LEGACY, LEGACY, LEGACY_CAP};
    let paragraphs: Vec<String> = (0..11)
        .map(|i| format!("Paragraph {i}: {}", "remember this detail. ".repeat(40)))
        .collect();
    let memory_md = paragraphs.join("\n\n");
    assert!(memory_md.chars().count() >= 9_000);
    let h = H::with_memory(Some(&memory_md)).await;
    let migration_pending = || async {
        h.repo
            .list_notes(&h.bot.id, Some(NoteState::Pending))
            .await
            .unwrap()
            .iter()
            .filter(|n| n.origin == NoteOrigin::Migration)
            .count()
    };
    let pending = migration_pending().await;
    assert!(pending > 0);
    h.hook("sleep", DROP_ALL);

    // Night 1: the bot's consolidation mode is mechanical.
    h.sql(&format!(
        "UPDATE kronbots SET consolidation_mode='mechanical' WHERE id='{}'",
        h.bot.id
    ));
    h.sleep(&h.bot, SleepTrigger::Schedule).await;
    // Night 2: the owner's mechanical-only sleep, a day later.
    h.sql(&format!(
        "UPDATE kronbots SET consolidation_mode='full' WHERE id='{}'",
        h.bot.id
    ));
    h.set_now(h.base + 24 * 3_600_000);
    run_consolidation_with(
        &h.repo,
        &h.dirs,
        &h.bot.id,
        SleepTrigger::Manual,
        None,
        ConsolidateOpts {
            mechanical_only: true,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        h.states(&h.bot),
        ["completed_mechanical", "completed_mechanical"]
    );
    assert!(h.calls().is_empty(), "no model call: {:?}", h.calls());
    assert_eq!(migration_pending().await, pending);

    assert!(
        h.repo
            .memory_settings(&h.bot.id)
            .await
            .unwrap()
            .legacy_block,
        "the legacy block is still on"
    );
    let bot = h.repo.get_kronbot(&h.bot.id).await.unwrap();
    let ctx = h
        .repo
        .build_context(&h.dirs, &bot, None, "Write the weekly notes.")
        .await
        .unwrap();
    let legacy = &ctx
        .blocks
        .iter()
        .find(|b| b.name == LEGACY)
        .expect("legacy block")
        .text;
    assert!(legacy.contains("Paragraph 0"), "still loaded: {legacy}");
    assert!(legacy.chars().count() <= LEGACY_CAP);
    assert!(legacy.contains(CUT_LEGACY), "{legacy}");
    assert!(ctx.total_chars <= 16_000, "{}", ctx.total_chars);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn answering_run_cannot_change_memory() {
    let h = H::new().await;
    let memory = h.dirs.kronbot_memory_dir(&h.bot.id);
    std::fs::create_dir_all(memory.join("projects")).unwrap();
    std::fs::write(
        memory.join("projects/keep.md"),
        "---\nkind: project\ntitle: Keep\nsummary: Kept\n---\n## State\nKept as is.\n\n## Next\n\n## Constraints\n\n## Open questions\n",
    )
    .unwrap();
    h.repo.commit_hand_edits(&h.dirs, &h.bot).await.unwrap();
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    h.abstention_question().await;
    h.hook("sleep", DROP_ALL);
    // The answering run (its cwd is an empty upkeep folder; it goes to
    // memory/ by path) copies the folder as it finds it, then edits,
    // deletes and adds files.
    let snap = h.root().join("snap");
    h.hook(
        "answer",
        &format!(
            "cd '{}'\ncp -a . '{}'\necho changed >> playbook.md\nrm -f projects/keep.md\necho new > projects/new.md\n{ANSWER_DONT_KNOW}",
            memory.display(),
            snap.display()
        ),
    );
    let revisions = |h: &H| h.one_i64("SELECT count(*) FROM kronbot_memory_revisions");
    h.sleep(&h.bot, SleepTrigger::Schedule).await;
    assert!(
        h.calls().iter().any(|c| c.starts_with("answer")),
        "{:?}",
        h.calls()
    );
    assert_eq!(
        h.live_files(&h.bot),
        tree(&snap),
        "byte for byte as before the call"
    );
    let keep = std::fs::read_to_string(memory.join("projects/keep.md")).unwrap();
    assert!(keep.contains("Kept as is."));
    let before = revisions(&h);
    // No revision names the answering run's paths.
    let named: i64 = h.one_i64(
        "SELECT count(*) FROM kronbot_memory_revisions WHERE file IN ('projects/new.md','projects/keep.md') AND source != 'manual_external'",
    );
    assert_eq!(named, 0);
    assert_eq!(revisions(&h), before);
    let log: String = h
        .conn()
        .query_row(
            "SELECT log_path FROM runs WHERE trigger='consolidation'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let log = std::fs::read_to_string(log).unwrap();
    assert!(log.contains("put back"), "{log}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_probe_answer_raises_strike() {
    let h = H::new().await;
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    h.abstention_question().await;
    h.hook("sleep", DROP_ALL);
    h.hook("answer", ANSWER_DECLINE_ALL);
    h.sleep(&h.bot, SleepTrigger::Schedule).await;
    assert_eq!(h.calls().len(), 2, "no extra invocation: {:?}", h.calls());
    let strikes: Option<String> = h
        .conn()
        .query_row(
            "SELECT auto_quarantine_strikes FROM kronbots WHERE id=?1",
            [&h.bot.id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        strikes.unwrap_or_default().contains("probe_failed"),
        "strike raised"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cleanup_keeps_held_sleep_scratch() {
    use kronloop_core::memory::sleep::{SleepFigures, SleepState};
    let h = H::new().await;
    let mut ids = Vec::new();
    for state in [SleepState::Held, SleepState::Completed] {
        let c = h
            .repo
            .claim_consolidation(&h.bot.id, SleepTrigger::Manual, std::process::id())
            .await
            .unwrap()
            .expect("claimed");
        h.repo
            .finish_consolidation(&c.id, state, &SleepFigures::default())
            .await
            .unwrap();
        ids.push(c.id);
    }
    let running = h
        .repo
        .claim_consolidation(&h.bot.id, SleepTrigger::Manual, std::process::id())
        .await
        .unwrap()
        .expect("claimed")
        .id;
    let (held, done) = (ids[0].clone(), ids[1].clone());
    let folder = |id: &str| h.dirs.kronbot_consolidation_dir(&h.bot.id, id);
    let old = std::time::SystemTime::now() - Duration::from_secs(20 * 24 * 3600);
    for id in [
        held.as_str(),
        done.as_str(),
        running.as_str(),
        "no-row-old",
        "no-row-new",
    ] {
        std::fs::create_dir_all(folder(id).join("work")).unwrap();
        std::fs::write(folder(id).join("scratch.json"), "{}").unwrap();
        if id != "no-row-new" {
            std::fs::File::open(folder(id))
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
    }
    kronloop_run::consolidate::cleanup_old_scratch(&h.repo, &h.dirs, &h.bot.id, "current").await;
    assert!(folder(&held).join("scratch.json").exists(), "held kept");
    assert!(folder(&running).exists(), "running kept");
    assert!(folder("no-row-new").exists(), "young folder kept");
    assert!(
        !folder(&done).exists(),
        "finished sleep's old folder removed"
    );
    assert!(
        !folder("no-row-old").exists(),
        "old folder with no row removed"
    );
}

// ---- the owner's manual memory test with the model ----

/// Its log, under `kronbots/<bot>/tests/<time>/test.log`.
fn manual_test_log(h: &H) -> String {
    let dir = h.dirs.kronbot_dir(&h.bot.id).join("tests");
    let one = std::fs::read_dir(&dir).unwrap().next().unwrap().unwrap();
    std::fs::read_to_string(one.path().join("test.log")).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_test_runs_layer1_and_layer2_and_uses_the_budget() {
    let h = H::new().await;
    move_question(&h).await;
    h.hook("answer", ANSWER_DECLINE_ALL);
    let code = kronloop_run::consolidate::run_manual_test(&h.repo, &h.dirs, &h.bot.id)
        .await
        .unwrap();
    assert_eq!(code, 0);
    assert_eq!(
        h.calls(),
        ["answer none"],
        "one answer call, nothing judged"
    );
    assert_eq!(
        h.one_i64("SELECT count(*) FROM memory_test_runs WHERE phase='after' AND consolidation_id IS NULL"),
        1
    );
    assert_eq!(
        h.one_i64("SELECT count(*) FROM memory_test_results WHERE layer=2 AND pass=0"),
        1,
        "the declined answer failed"
    );
    assert_eq!(
        h.one_i64("SELECT count(*) FROM memory_upkeep_invocations WHERE kind='test_answer' AND consolidation_id IS NULL"),
        1
    );
    assert_eq!(h.one_i64("SELECT count(*) FROM memory_consolidations"), 0);
    let strikes: Option<String> = h
        .conn()
        .query_row(
            "SELECT auto_quarantine_strikes FROM kronbots WHERE id=?1",
            [&h.bot.id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        !strikes.unwrap_or_default().contains("probe_failed"),
        "a manual test raises no strike"
    );
    let log = manual_test_log(&h);
    assert!(log.contains("layer 2: 0 passed, 1 failed"), "{log}");
    assert!(log.contains("logged only, no strike"), "{log}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_test_budget_used_up_asks_no_model() {
    let h = H::new().await;
    move_question(&h).await;
    h.hook("answer", ANSWER_DONT_KNOW);
    for i in 1..=4 {
        h.sql(&format!(
            "INSERT INTO memory_upkeep_invocations(bot_id,kind,reserved_seconds,started_at) \
             VALUES('{}','judge',1,{})",
            h.bot.id,
            h.base - i * HOUR
        ));
    }
    let code = kronloop_run::consolidate::run_manual_test(&h.repo, &h.dirs, &h.bot.id)
        .await
        .unwrap();
    assert_eq!(code, 1);
    assert!(h.calls().is_empty(), "{:?}", h.calls());
    assert_eq!(
        h.one_i64("SELECT count(*) FROM memory_upkeep_invocations"),
        4
    );
    let log = manual_test_log(&h);
    assert!(log.contains("layer 2 answer not started"), "{log}");
    assert!(log.contains("layer 2: no result"), "{log}");
}

/// A local (Ollama) bot's sleep: the model call gets the Ollama env and the
/// bot's model, like a job run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_bot_sleep_env() {
    let h = H::new().await;
    h.sql(&format!(
        "UPDATE kronbots SET default_runtime='{{\"kind\":\"claude\",\"local_provider\":\"ollama\"}}', \
         default_model='qwen3:4b' WHERE id='{}'",
        h.bot.id
    ));
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    h.abstention_question().await;
    h.hook(
        "sleep",
        &format!(
            "env > \"$HOOKS/sleep-env\"\nprintf '%s\\n' \"$@\" > \"$HOOKS/sleep-args\"\n{DROP_ALL}"
        ),
    );
    h.hook("answer", ANSWER_DONT_KNOW);
    h.sleep(&h.bot, SleepTrigger::Schedule).await;
    let calls = h.calls();
    assert!(calls.contains(&"sleep qwen3:4b".to_string()), "{calls:?}");
    let hooks = h.root().join("hooks");
    let env = std::fs::read_to_string(hooks.join("sleep-env")).unwrap();
    for line in [
        "ANTHROPIC_BASE_URL=http://127.0.0.1:11434",
        "ANTHROPIC_AUTH_TOKEN=ollama",
        "CLAUDE_CODE_SUBAGENT_MODEL=qwen3:4b",
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1",
    ] {
        assert!(env.lines().any(|l| l == line), "{line} missing:\n{env}");
    }
    let args = std::fs::read_to_string(hooks.join("sleep-args")).unwrap();
    assert_eq!(
        args.lines().filter(|a| *a == "--settings").count(),
        1,
        "{args}"
    );
    assert!(
        args.contains("\"ANTHROPIC_BASE_URL\":\"http://127.0.0.1:11434\""),
        "{args}"
    );
}

/// A Gemini bot's sleep is refused like a job run: `probe_failed`, the
/// reason in the log, no model call.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gemini_bot_sleep_refused() {
    let h = H::new().await;
    h.sql(&format!(
        "UPDATE kronbots SET default_runtime='{{\"kind\":\"gemini\"}}' WHERE id='{}'",
        h.bot.id
    ));
    h.note(&h.bot, "The CI runs on Fridays.", None).await;
    assert_eq!(h.sleep(&h.bot, SleepTrigger::Schedule).await, 0);
    assert!(h.calls().is_empty(), "{:?}", h.calls());
    assert_eq!(h.states(&h.bot), ["deferred"]);
    let (disposition, detail, log_path): (String, Option<String>, String) = h
        .conn()
        .query_row(
            "SELECT disposition, disposition_detail, log_path FROM runs \
             ORDER BY started_at DESC, rowid DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(disposition, "probe_failed");
    assert_eq!(detail.as_deref(), Some("runtime_unsupported: gemini"));
    let log = std::fs::read_to_string(log_path).unwrap();
    assert!(log.contains("Gemini is no longer supported"), "{log}");
    // No retry time: the next due-check doesn't start it again at once.
    let retry: Option<i64> = h
        .conn()
        .query_row(
            "SELECT retry_at FROM memory_consolidations WHERE bot_id=?1",
            [&h.bot.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(retry, None);
}
