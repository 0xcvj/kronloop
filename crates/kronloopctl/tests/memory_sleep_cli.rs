//! `kronloopctl memory sleep …` and `memory test …` (plan Task 22) driven as
//! the real binary against a temp data dir, with the fake scheduler alone on
//! PATH (`support`). The "model" is the fake-claude fixture behind a
//! `claude` wrapper in the same folder. A sleep the tests need runs in this
//! process through the runner library (`sleep_in_process`), never through
//! a prebuilt runner binary. State the CLI cannot make by itself
//! (a held or running sleep) is written straight into the database. No
//! model call, no real scheduler, no real wait.
#![cfg(unix)]

use assert_cmd::Command;
use kronloop_core::db::Repo;
use kronloop_core::paths::Dirs;
use serde_json::Value;
use std::process::Output;
use tempfile::TempDir;

mod support;

fn cmd(td: &TempDir) -> Command {
    let mut c = Command::cargo_bin("kronloopctl").unwrap();
    c.env("KRONLOOP_DATA_DIR", td.path())
        .env_remove("KRONLOOP_RUN_ID")
        .env_remove("KRONLOOP_FAKE_NOW_MS")
        .env("KRONLOOP_BOT_LOCK_WAIT_MS", "300");
    support::fake_env(&mut c, td);
    c
}

fn run(td: &TempDir, args: &[&str]) -> Output {
    cmd(td).args(args).output().unwrap()
}

fn text(out: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn ok(td: &TempDir, args: &[&str]) -> Value {
    let out = cmd(td).arg("--json").args(args).output().unwrap();
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{args:?} failed: {stdout}\n{stderr}");
    if stdout.trim().is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"))
    }
}

/// Runs (plain text), asserts failure, returns stdout and stderr together.
fn refused(td: &TempDir, args: &[&str]) -> String {
    let out = run(td, args);
    let (stdout, stderr) = text(&out);
    assert!(!out.status.success(), "{args:?} should fail: {stdout}");
    format!("{stdout}{stderr}")
}

fn file(td: &TempDir, name: &str, body: &str) -> String {
    let p = td.path().join(name);
    std::fs::write(&p, body).unwrap();
    p.to_string_lossy().into_owned()
}

fn dirs(td: &TempDir) -> Dirs {
    let d = td.path().to_path_buf();
    Dirs {
        data: d.clone(),
        prompts: d.join("prompts"),
        logs: d.join("logs"),
        runs: d.join("runs"),
        backups: d.join("backups"),
        kronbots: d.join("kronbots"),
    }
}

fn core<T>(td: &TempDir, f: impl AsyncFnOnce(&Repo, &Dirs) -> T) -> T {
    let dirs = dirs(td);
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let repo = Repo::open_file(&dirs.db_path()).await.unwrap();
        f(&repo, &dirs).await
    })
}

fn sql(td: &TempDir, q: &str) {
    let c = rusqlite::Connection::open(dirs(td).db_path()).unwrap();
    c.execute_batch(q).unwrap();
}

fn one(td: &TempDir, q: &str) -> String {
    let c = rusqlite::Connection::open(dirs(td).db_path()).unwrap();
    c.query_row(q, [], |r| r.get::<_, rusqlite::types::Value>(0))
        .map(|v| match v {
            rusqlite::types::Value::Text(s) => s,
            rusqlite::types::Value::Integer(i) => i.to_string(),
            other => format!("{other:?}"),
        })
        .unwrap()
}

fn layout1_bot(td: &TempDir) -> String {
    let instructions = file(td, "instructions.md", "Write clearly.");
    let bot = ok(
        td,
        &[
            "kronbot",
            "create",
            "--name",
            "Bot",
            "--role",
            "Writer",
            "--instructions-file",
            &instructions,
        ],
    );
    bot["id"].as_str().unwrap().to_string()
}

fn layout2_bot(td: &TempDir) -> String {
    let id = layout1_bot(td);
    ok(td, &["memory", "upgrade", "--bot", "bot"]);
    id
}

const PROJECT: &str = "---\nkind: project\ntitle: Move\nsummary: Where the office moves\n---\n## State\nThe office moves to Rotterdam in March.\n\n## Next\n\n## Constraints\n\n## Open questions\n";

/// A layout 2 bot with one project file, written by hand (not owner rank,
/// so a sleep may change it); returns (bot id, project entity id).
fn bot_with_project(td: &TempDir) -> (String, String) {
    let bot = layout2_bot(td);
    let memory = dirs(td).kronbot_memory_dir(&bot);
    std::fs::create_dir_all(memory.join("projects")).unwrap();
    std::fs::write(memory.join("projects/move.md"), PROJECT).unwrap();
    let bot_id = bot.clone();
    let entity = core(td, async move |repo, dirs| {
        let b = repo.get_kronbot(&bot_id).await.unwrap();
        repo.commit_hand_edits(dirs, &b).await.unwrap();
        repo.list_entities(&bot_id, None, false)
            .await
            .unwrap()
            .into_iter()
            .find(|e| e.path == "projects/move.md")
            .unwrap()
            .id
    });
    (bot, entity)
}

/// A bot note about the project: the sleep offers it with that file.
fn bot_note(td: &TempDir, bot: &str, entity: &str) {
    let (bot, entity) = (bot.to_string(), entity.to_string());
    core(td, async move |repo, _| {
        use kronloop_core::memory::notes::{NewNote, NoteKind, NoteOrigin};
        use kronloop_core::memory::{Author, Rank, Trust};
        repo.add_note(NewNote {
            bot_id: &bot,
            kind: NoteKind::Fact,
            text: "The move is in April now.",
            about: Some(&entity),
            author: Author::Bot,
            rank: Rank::Bot,
            trust: Trust::Clean,
            origin: NoteOrigin::Run,
            run_id: None,
        })
        .await
        .unwrap();
    });
}

fn memory_tree(td: &TempDir, bot: &str) -> Vec<(String, String)> {
    let root = dirs(td).kronbot_memory_dir(bot);
    let mut out = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let rel = p
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                out.push((rel, std::fs::read_to_string(&p).unwrap_or_default()));
            }
        }
    }
    out.sort();
    out
}

/// The fake model in the fake bin folder: `claude` runs the fixture with
/// `script` sourced in the call's work folder.
fn fake_model(td: &TempDir, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    let bin = support::fake_systemd(td);
    let mut fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    fixture.pop();
    fixture.pop();
    fixture.push("tests/fixtures/fake-claude/fake-claude.sh");
    std::fs::write(td.path().join("model.sh"), script).unwrap();
    let wrapper = format!(
        "#!/bin/bash\nexport FAKE_CLAUDE_SCRIPT='{}'\necho call >> '{}'\nexec '{}' \"$@\"\n",
        td.path().join("model.sh").display(),
        td.path().join("model-calls.log").display(),
        fixture.display()
    );
    let p = bin.join("claude");
    std::fs::write(&p, wrapper).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn model_calls(td: &TempDir) -> usize {
    std::fs::read_to_string(td.path().join("model-calls.log"))
        .map(|t| t.lines().filter(|l| !l.trim().is_empty()).count())
        .unwrap_or(0)
}

fn sleep_runs(td: &TempDir) -> Vec<String> {
    support::systemd_log(td)
        .into_iter()
        .filter(|l| l.starts_with("systemd-run"))
        .collect()
}

fn insert_sleep(td: &TempDir, bot: &str, id: &str, state: &str, base: &str) {
    sql(
        td,
        &format!(
            "INSERT INTO memory_consolidations(id,scope,bot_id,trigger,state,started_at,base_hashes) \
             VALUES('{id}','bot:{bot}','{bot}','manual','{state}',1,'{base}')"
        ),
    );
}

// ---- upgrade installs the schedules (decision 1) ----

#[test]
fn upgrade_installs_sleep_and_first_due_check_on_fake_scheduler() {
    let td = tempfile::tempdir().unwrap();
    layout1_bot(&td);
    let up = ok(&td, &["memory", "upgrade", "--bot", "bot"]);
    assert_eq!(up["memory_layout"], 2);
    let log = support::systemd_log(&td);
    let enabled: Vec<&String> = log
        .iter()
        .filter(|l| l.starts_with("systemctl --user enable --now"))
        .collect();
    assert!(
        enabled.iter().any(|l| l.contains("kronloop-sleep-bot")),
        "{log:?}"
    );
    assert!(
        enabled.iter().any(|l| l.contains("kronloop-due-check")),
        "{log:?}"
    );
    // The unit files went to the temp config folder, nowhere else.
    let units = td.path().join("config/systemd/user");
    let names: Vec<String> = std::fs::read_dir(&units)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        names.iter().any(|n| n.contains("kronloop-sleep-bot")),
        "{names:?}"
    );
    assert_eq!(
        one(
            &td,
            "SELECT count(*) FROM jobs WHERE kind='consolidation' AND enabled=1"
        ),
        "1"
    );
}

#[test]
fn upgrade_install_failure_leaves_bot_on_layout1() {
    let td = tempfile::tempdir().unwrap();
    layout1_bot(&td);
    let out = cmd(&td)
        .env("FAKE_SYSTEMD_FAIL", "1")
        .args(["memory", "upgrade", "--bot", "bot"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let (_, stderr) = text(&out);
    assert!(stderr.contains("scheduler install"), "{stderr}");
    assert_eq!(
        one(&td, "SELECT memory_layout FROM kronbots WHERE slug='bot'"),
        "1"
    );
    assert_eq!(
        one(
            &td,
            "SELECT count(*) FROM jobs WHERE enabled=1 AND kind!='job'"
        ),
        "0"
    );
}

// ---- sleep-install (a bot upgraded before upgrades installed its schedule) ----

/// A layout 2 bot upgraded the old way: no sleep job, no due-check.
fn bot_without_schedule(td: &TempDir) -> String {
    let id = layout1_bot(td);
    let bot_id = id.clone();
    core(td, async move |repo, dirs| {
        let b = repo.get_kronbot(&bot_id).await.unwrap();
        repo.upgrade_to_layout2(dirs, &b).await.unwrap();
    });
    id
}

fn system_jobs(td: &TempDir) -> String {
    one(
        td,
        "SELECT count(*) FROM jobs WHERE enabled=1 AND kind!='job'",
    )
}

#[test]
fn sleep_install_installs_missing_schedule_and_health_clears() {
    let td = tempfile::tempdir().unwrap();
    bot_without_schedule(&td);
    assert_eq!(system_jobs(&td), "0");
    let health = run(&td, &["memory", "health", "--bot", "bot"]);
    assert_eq!(health.status.code(), Some(1));
    assert!(
        text(&health).0.contains("no sleep schedule — install it"),
        "{:?}",
        text(&health)
    );
    let v = ok(&td, &["memory", "sleep-install", "--bot", "bot"]);
    assert_eq!(v["already_installed"], false);
    assert_eq!(
        v["installed"],
        serde_json::json!(["kronloop-sleep-bot", "kronloop-due-check"])
    );
    assert_eq!(v["time"], "22:00");
    let log = support::systemd_log(&td);
    for name in ["kronloop-sleep-bot", "kronloop-due-check"] {
        assert!(
            log.iter()
                .any(|l| l.starts_with("systemctl --user enable --now") && l.contains(name)),
            "{name}: {log:?}"
        );
    }
    assert_eq!(system_jobs(&td), "2");
    assert_eq!(
        one(&td, "SELECT cron FROM jobs WHERE kind='consolidation'"),
        "0 22 * * *"
    );
    let health = run(&td, &["memory", "health", "--bot", "bot"]);
    assert!(
        !text(&health).0.contains("no sleep schedule"),
        "{:?}",
        text(&health)
    );
    assert_eq!(
        one(
            &td,
            "SELECT count(*) FROM audit_log WHERE action='memory_sleep_install' AND context_kind='cli' AND success=1"
        ),
        "1"
    );
}

#[test]
fn sleep_install_when_installed_changes_nothing() {
    let td = tempfile::tempdir().unwrap();
    layout2_bot(&td);
    let before = support::systemd_log(&td).len();
    let out = run(&td, &["memory", "sleep-install", "--bot", "bot"]);
    assert!(out.status.success(), "{:?}", text(&out));
    assert!(
        text(&out).0.contains("already installed"),
        "{:?}",
        text(&out)
    );
    let v = ok(&td, &["memory", "sleep-install", "--bot", "bot"]);
    assert_eq!(v["already_installed"], true);
    assert_eq!(v["installed"], serde_json::json!([]));
    assert_eq!(support::systemd_log(&td).len(), before, "nothing installed");
    assert_eq!(system_jobs(&td), "2");
}

#[test]
fn sleep_install_refused_for_layout1() {
    let td = tempfile::tempdir().unwrap();
    layout1_bot(&td);
    let err = refused(&td, &["memory", "sleep-install", "--bot", "bot"]);
    assert!(err.contains("layout 1"), "{err}");
    assert!(support::systemd_log(&td).is_empty());
    assert_eq!(system_jobs(&td), "0");
}

#[test]
fn sleep_install_failure_leaves_nothing_installed() {
    let td = tempfile::tempdir().unwrap();
    bot_without_schedule(&td);
    let out = cmd(&td)
        .env("FAKE_SYSTEMD_FAIL", "1")
        .args(["memory", "sleep-install", "--bot", "bot"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        text(&out).1.contains("scheduler install"),
        "{:?}",
        text(&out)
    );
    assert_eq!(system_jobs(&td), "0");
    assert_eq!(
        one(&td, "SELECT count(*) FROM jobs WHERE kind!='job'"),
        "0",
        "no row left behind"
    );
    assert_eq!(
        one(&td, "SELECT memory_layout FROM kronbots WHERE slug='bot'"),
        "2"
    );
}

// ---- memory sleep ----

#[test]
fn sleep_now_starts_its_own_unit_with_manual_trigger() {
    let td = tempfile::tempdir().unwrap();
    let bot = layout2_bot(&td);
    let v = ok(&td, &["memory", "sleep", "--bot", "bot"]);
    let unit = v["unit"].as_str().unwrap();
    assert!(unit.starts_with("kronloop-sleep-bot-"), "{unit}");
    let runs = sleep_runs(&td);
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert!(runs[0].contains(&format!("--unit {unit}")), "{runs:?}");
    assert!(
        runs[0].contains(&format!("--consolidate {bot} --trigger manual")),
        "{runs:?}"
    );
    assert!(!runs[0].contains("--mechanical-only"));
    ok(
        &td,
        &["memory", "sleep", "--bot", "bot", "--mechanical-only"],
    );
    let runs = sleep_runs(&td);
    assert!(
        runs[1].ends_with("--trigger manual --mechanical-only"),
        "{runs:?}"
    );
    // Recorded in the audit log under the CLI context.
    assert_eq!(
        one(
            &td,
            "SELECT count(*) FROM audit_log WHERE action='memory_sleep_now' AND context_kind='cli' AND success=1"
        ),
        "2"
    );
    // A start failure is said, not hidden.
    let out = cmd(&td)
        .env("FAKE_SYSTEMD_FAIL", "1")
        .args(["memory", "sleep", "--bot", "bot"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(text(&out).1.contains("could not be started"));
}

#[test]
fn sleep_now_refused_while_running_or_quarantined() {
    let td = tempfile::tempdir().unwrap();
    let bot = layout2_bot(&td);
    insert_sleep(&td, &bot, "s-run", "running", "{}");
    let err = refused(&td, &["memory", "sleep", "--bot", "bot"]);
    assert!(err.contains("a sleep is running"), "{err}");
    sql(&td, "DELETE FROM memory_consolidations");
    ok(&td, &["memory", "quarantine", "--bot", "bot"]);
    let err = refused(&td, &["memory", "sleep", "--bot", "bot"]);
    assert!(err.contains("quarantined"), "{err}");
    assert!(sleep_runs(&td).is_empty(), "nothing was started");
    // Layout 1: a clear refusal, not a crash.
    let td2 = tempfile::tempdir().unwrap();
    layout1_bot(&td2);
    let err = refused(&td2, &["memory", "sleep", "--bot", "bot"]);
    assert!(err.contains("upgrade it first"), "{err}");
}

#[test]
fn sleep_dry_run_prints_work_spawns_nothing() {
    let td = tempfile::tempdir().unwrap();
    let bot = layout2_bot(&td);
    let note = file(&td, "note.md", "The CI runs on Fridays.");
    ok(&td, &["memory", "note", "--bot", "bot", "--file", &note]);
    let before = memory_tree(&td, &bot);
    let v = ok(&td, &["memory", "sleep", "--bot", "bot", "--dry-run"]);
    assert_eq!(v["needs_model"], true);
    assert_eq!(v["pending_notes"].as_array().unwrap().len(), 1);
    assert_eq!(v["pending_notes"][0]["text"], "The CI runs on Fridays.");
    let out = run(&td, &["memory", "sleep", "--bot", "bot", "--dry-run"]);
    assert!(out.status.success());
    let (stdout, _) = text(&out);
    assert!(
        stdout.contains("note\t") && stdout.contains("Fridays"),
        "{stdout}"
    );
    assert!(stdout.contains("nothing was started"), "{stdout}");
    assert!(sleep_runs(&td).is_empty());
    assert_eq!(one(&td, "SELECT count(*) FROM memory_consolidations"), "0");
    assert_eq!(memory_tree(&td, &bot), before);
}

// ---- sleeps, sleep-show, sleep-revert ----

/// The in-process sleeps share the process PATH (the runner looks up the
/// `claude` on it): one at a time.
static SLEEP_ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// One sleep (trigger `manual`) in this process, through the runner
/// library, with the fake model of `fake_model` on PATH. No prebuilt
/// runner binary is used. Returns the sleep's exit code.
fn sleep_in_process(td: &TempDir, bot: &str) -> i32 {
    let _one = SLEEP_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let bin = support::fake_systemd(td);
    let old_path = std::env::var_os("PATH");
    std::env::set_var("PATH", &bin);
    std::env::remove_var("KRONLOOP_RUN_ID");
    let bot = bot.to_string();
    let code = core(td, async move |repo, dirs| {
        kronloop_run::consolidate::run_consolidation(
            repo,
            dirs,
            &bot,
            kronloop_core::memory::sleep::SleepTrigger::Manual,
            None,
        )
        .await
        .unwrap()
    });
    match old_path {
        Some(p) => std::env::set_var("PATH", p),
        None => std::env::remove_var("PATH"),
    }
    code
}

#[test]
fn sleep_revert_restores_and_reports() {
    let td = tempfile::tempdir().unwrap();
    let (bot, entity) = bot_with_project(&td);
    bot_note(&td, &bot, &entity);
    // One real sleep through the runner; the fake model edits the project
    // and drops the note.
    fake_model(
        &td,
        "case \"$*\" in *TASK.md*)\n  sed -i 's/Rotterdam/Amsterdam/' files/projects/move.md\n  sed -i 's/^\\[ \\] \\(n-[0-9]*\\) /[drop] \\1 /' NOTES.md ;;\nesac\n",
    );
    assert_eq!(sleep_in_process(&td, &bot), 0);
    assert!(model_calls(&td) >= 1);
    let list = ok(&td, &["memory", "sleeps", "--bot", "bot"]);
    assert_eq!(list[0]["state"], "completed", "{list}");
    let id = list[0]["id"].as_str().unwrap().to_string();
    let live = dirs(&td).kronbot_memory_dir(&bot).join("projects/move.md");
    assert!(std::fs::read_to_string(&live)
        .unwrap()
        .contains("Amsterdam"));
    let shown = ok(&td, &["memory", "sleep-show", &id]);
    assert_eq!(shown["id"], id.as_str());
    assert!(
        shown["revisions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["file"] == "projects/move.md"),
        "{shown}"
    );

    let out = run(&td, &["memory", "sleep-revert", &id]);
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{stdout}{stderr}");
    assert!(stdout.contains("restored\tprojects/move.md"), "{stdout}");
    assert!(stdout.contains("1 notes pending again"), "{stdout}");
    assert!(std::fs::read_to_string(&live)
        .unwrap()
        .contains("Rotterdam"));
    assert_eq!(
        one(
            &td,
            &format!("SELECT state FROM memory_consolidations WHERE id='{id}'")
        ),
        "reverted"
    );
    // Failure path: only a completed sleep is reverted.
    let err = refused(&td, &["memory", "sleep-revert", &id]);
    assert!(err.contains("only a completed sleep"), "{err}");
}

#[test]
fn sleep_revert_lists_later_changed_file_as_conflict() {
    let td = tempfile::tempdir().unwrap();
    let (bot, entity) = bot_with_project(&td);
    bot_note(&td, &bot, &entity);
    fake_model(
        &td,
        "case \"$*\" in *TASK.md*) sed -i 's/Rotterdam/Amsterdam/' files/projects/move.md ;; esac\n",
    );
    assert_eq!(sleep_in_process(&td, &bot), 0);
    let id = ok(&td, &["memory", "sleeps", "--bot", "bot"])[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    // The owner changes the file after the sleep.
    let f = file(&td, "move2.md", &PROJECT.replace("Rotterdam", "Utrecht"));
    ok(
        &td,
        &[
            "memory",
            "edit",
            "--bot",
            "bot",
            "projects/move.md",
            "--set-file",
            &f,
        ],
    );
    let v = ok(&td, &["memory", "sleep-revert", &id]);
    assert_eq!(v["conflicts"][0], "projects/move.md", "{v}");
    let live = dirs(&td).kronbot_memory_dir(&bot).join("projects/move.md");
    assert!(std::fs::read_to_string(&live).unwrap().contains("Utrecht"));
}

// ---- sleep-apply, sleep-discard ----

#[test]
fn sleep_apply_stale_reports_superseded() {
    let td = tempfile::tempdir().unwrap();
    let (bot, _) = bot_with_project(&td);
    // A held sleep whose base hash no longer matches the live file.
    insert_sleep(
        &td,
        &bot,
        "s-held",
        "held",
        r#"{"projects/move.md":"0000"}"#,
    );
    let out = run(&td, &["memory", "sleep-apply", "s-held"]);
    assert!(!out.status.success(), "a stale apply is a refusal");
    let (_, stderr) = text(&out);
    assert!(stderr.contains("superseded"), "{stderr}");
    assert_eq!(
        one(
            &td,
            "SELECT state FROM memory_consolidations WHERE id='s-held'"
        ),
        "superseded"
    );
    assert!(
        std::fs::read_to_string(dirs(&td).kronbot_memory_dir(&bot).join("projects/move.md"))
            .unwrap()
            .contains("Rotterdam")
    );
    // Neither apply nor discard works on a row that is not held.
    let err = refused(&td, &["memory", "sleep-discard", "s-held"]);
    assert!(err.contains("not held"), "{err}");
    let err = refused(&td, &["memory", "sleep-apply", "nope"]);
    assert!(err.contains("no sleep with id"), "{err}");
}

#[test]
fn sleep_apply_held_goes_live_with_revisions() {
    let td = tempfile::tempdir().unwrap();
    let (bot, entity) = bot_with_project(&td);
    // A long State line, so cutting it to one short line trips the
    // read-path guard and the real sleep ends held with its scratch kept.
    let long = "The office moves to Rotterdam in March. ".repeat(12);
    let project = PROJECT.replace("The office moves to Rotterdam in March.", long.trim());
    // Written by hand like `bot_with_project`, so it stays bot rank.
    let live = dirs(&td).kronbot_memory_dir(&bot).join("projects/move.md");
    std::fs::write(&live, &project).unwrap();
    let bot_id = bot.clone();
    core(&td, async move |repo, dirs| {
        let b = repo.get_kronbot(&bot_id).await.unwrap();
        repo.commit_hand_edits(dirs, &b).await.unwrap();
    });
    bot_note(&td, &bot, &entity);
    fake_model(
        &td,
        "case \"$*\" in *TASK.md*) sed -i 's/^The office moves.*$/The office moves to Amsterdam./' files/projects/move.md ;; esac\n",
    );
    sleep_in_process(&td, &bot);
    let list = ok(&td, &["memory", "sleeps", "--bot", "bot"]);
    assert_eq!(list[0]["state"], "held", "{list}");
    assert_eq!(list[0]["figures"]["guard_reason"], "read_path_collapses");
    let id = list[0]["id"].as_str().unwrap().to_string();
    let before = std::fs::read_to_string(&live).unwrap();
    assert!(before.contains(long.trim()), "nothing went live: {before}");

    let out = run(&td, &["memory", "sleep-apply", &id]);
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{stdout}{stderr}");
    assert!(stdout.contains(&format!("applied sleep {id}")), "{stdout}");
    assert_eq!(
        one(
            &td,
            &format!("SELECT state FROM memory_consolidations WHERE id='{id}'")
        ),
        "completed"
    );
    let text_now = std::fs::read_to_string(&live).unwrap();
    assert!(text_now.contains("Amsterdam"), "{text_now}");
    assert!(!text_now.contains("Rotterdam"), "{text_now}");
    let shown = ok(&td, &["memory", "sleep-show", &id]);
    assert!(
        shown["revisions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["file"] == "projects/move.md"),
        "{shown}"
    );
    assert_eq!(
        one(
            &td,
            "SELECT count(*) FROM audit_log WHERE action='memory_sleep_apply' AND success=1"
        ),
        "1"
    );
    // Applied once: a second apply is refused, the row is no longer held.
    let err = refused(&td, &["memory", "sleep-apply", &id]);
    assert!(err.contains("not held"), "{err}");
}

#[test]
fn sleep_discard_ends_held_row_discarded() {
    let td = tempfile::tempdir().unwrap();
    let bot = layout2_bot(&td);
    insert_sleep(&td, &bot, "s-held", "held", "{}");
    let v = ok(&td, &["memory", "sleep-discard", "s-held"]);
    assert_eq!(v["state"], "discarded");
    assert_eq!(
        one(
            &td,
            "SELECT count(*) FROM audit_log WHERE action='memory_sleep_discard' AND success=1"
        ),
        "1"
    );
}

// ---- sleep-time ----

#[test]
fn sleep_time_updates_cron_and_reinstalls() {
    let td = tempfile::tempdir().unwrap();
    layout2_bot(&td);
    let before = support::systemd_log(&td).len();
    let v = ok(&td, &["memory", "sleep-time", "--bot", "bot", "03:15"]);
    assert_eq!(v["cron"], "15 3 * * *");
    assert_eq!(v["installed"], true);
    assert_eq!(
        one(
            &td,
            "SELECT consolidation_cron FROM kronbots WHERE slug='bot'"
        ),
        "15 3 * * *"
    );
    assert_eq!(
        one(&td, "SELECT cron FROM jobs WHERE kind='consolidation'"),
        "15 3 * * *"
    );
    let log = support::systemd_log(&td);
    assert!(
        log[before..]
            .iter()
            .any(|l| l.starts_with("systemctl --user enable --now")
                && l.contains("kronloop-sleep-bot")),
        "{log:?}"
    );
    let units = td.path().join("config/systemd/user");
    let timer = std::fs::read_dir(&units)
        .unwrap()
        .flatten()
        .find(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.contains("kronloop-sleep-bot") && n.ends_with(".timer")
        })
        .unwrap();
    let t = std::fs::read_to_string(timer.path()).unwrap();
    assert!(t.contains("03:15"), "{t}");

    // Installer failure: the old time is kept and the error is shown.
    let out = cmd(&td)
        .env("FAKE_SYSTEMD_FAIL", "1")
        .args(["memory", "sleep-time", "--bot", "bot", "04:00"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(text(&out).1.contains("stays 03:15"), "{:?}", text(&out));
    assert_eq!(
        one(
            &td,
            "SELECT consolidation_cron FROM kronbots WHERE slug='bot'"
        ),
        "15 3 * * *"
    );
    assert_eq!(
        one(&td, "SELECT cron FROM jobs WHERE kind='consolidation'"),
        "15 3 * * *"
    );
}

#[test]
fn sleep_time_bad_value_refused() {
    let td = tempfile::tempdir().unwrap();
    layout2_bot(&td);
    let before = support::systemd_log(&td).len();
    for bad in ["25:00", "7pm", "12:5", "12:60", ""] {
        let err = refused(&td, &["memory", "sleep-time", "--bot", "bot", bad]);
        assert!(err.contains("not a time"), "{bad}: {err}");
    }
    assert_eq!(support::systemd_log(&td).len(), before, "nothing installed");
    assert_eq!(
        one(
            &td,
            "SELECT consolidation_cron FROM kronbots WHERE slug='bot'"
        ),
        "0 22 * * *"
    );
}

// ---- memory test ----

fn questions(entity: &str) -> String {
    format!(
        "# Memory test questions for bot.\n\n## Q1\ncategory: single_fact\nlang: en\nquestion: Where does the office move?\nanswer: It moves to Rotterdam.\nmust_contain: Rotterdam\nsources: {entity}\nkeep: yes\n\n## Q2\ncategory: abstention\nlang: en\nquestion: What is the cat called?\nanswer: I don't know.\nsources:\nkeep: yes\n\n## Q3\ncategory: single_fact\nlang: en\nquestion: When does the office move?\nanswer: In March.\nmust_contain: March\nsources: {entity}\nkeep: no\n"
    )
}

#[test]
fn test_import_dry_run_then_import_then_second_import_noop() {
    let td = tempfile::tempdir().unwrap();
    let (_, entity) = bot_with_project(&td);
    let path = file(&td, "questions.md", &questions(&entity));
    let out = run(
        &td,
        &[
            "memory",
            "test",
            "import",
            "--bot",
            "bot",
            &path,
            "--dry-run",
        ],
    );
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{stdout}{stderr}");
    assert_eq!(stdout.matches("would import").count(), 2, "{stdout}");
    assert!(stdout.contains("Q3\tline"), "{stdout}");
    assert!(stdout.contains("skipped"), "{stdout}");
    assert_eq!(
        ok(&td, &["memory", "test", "list", "--bot", "bot"]),
        Value::Array(vec![])
    );
    assert!(
        std::path::Path::new(&path).exists(),
        "a dry run moves nothing"
    );

    let v = ok(&td, &["memory", "test", "import", "--bot", "bot", &path]);
    let results: Vec<&str> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["result"].as_str().unwrap())
        .collect();
    assert_eq!(results, ["new", "new", "skipped"]);
    assert_eq!(
        ok(&td, &["memory", "test", "list", "--bot", "bot"])
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(!std::path::Path::new(&path).exists(), "the file was moved");

    let path = file(&td, "questions.md", &questions(&entity));
    let out = run(&td, &["memory", "test", "import", "--bot", "bot", &path]);
    let (stdout, _) = text(&out);
    assert!(out.status.success());
    assert_eq!(stdout.matches("already there").count(), 2, "{stdout}");
    assert_eq!(
        ok(&td, &["memory", "test", "list", "--bot", "bot"])
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn test_import_bad_block_reports_line_exit_nonzero() {
    let td = tempfile::tempdir().unwrap();
    let (_, entity) = bot_with_project(&td);
    let body = questions(&entity)
        .replace("category: abstention", "category: nonsense")
        .replace(
            &format!("sources: {entity}\nkeep: no"),
            "sources: fct-unknown\nkeep: yes",
        );
    let line = body
        .lines()
        .position(|l| l == "category: nonsense")
        .unwrap()
        + 1;
    let path = file(&td, "questions.md", &body);
    let out = run(&td, &["memory", "test", "import", "--bot", "bot", &path]);
    let (stdout, stderr) = text(&out);
    assert!(!out.status.success(), "{stdout}");
    assert!(
        stdout.contains(&format!("line {line}\trejected: unknown category")),
        "{stdout}"
    );
    assert!(stdout.contains("unknown id `fct-unknown`"), "{stdout}");
    assert!(stderr.contains("2 block(s) rejected"), "{stderr}");
    // The good block is in, the bad ones are not half-imported.
    assert_eq!(
        ok(&td, &["memory", "test", "list", "--bot", "bot"])
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn test_history_prints_per_category() {
    let td = tempfile::tempdir().unwrap();
    let (_, entity) = bot_with_project(&td);
    let path = file(&td, "questions.md", &questions(&entity));
    ok(&td, &["memory", "test", "import", "--bot", "bot", &path]);
    let r = ok(
        &td,
        &["memory", "test", "run", "--bot", "bot", "--layer", "1"],
    );
    assert_eq!(r["per_category"]["single_fact"], serde_json::json!([1, 1]));
    let out = run(&td, &["memory", "test", "history", "--bot", "bot"]);
    let (stdout, _) = text(&out);
    assert!(out.status.success());
    assert!(stdout.contains("single_fact 1/1"), "{stdout}");
    assert!(stdout.contains("abstention"), "{stdout}");
    assert_eq!(
        ok(&td, &["memory", "test", "history", "--bot", "bot"])
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn test_run_layer2_starts_its_own_unit_and_returns_at_once() {
    let td = tempfile::tempdir().unwrap();
    let (bot, entity) = bot_with_project(&td);
    let path = file(&td, "questions.md", &questions(&entity));
    ok(&td, &["memory", "test", "import", "--bot", "bot", &path]);
    let v = ok(
        &td,
        &["memory", "test", "run", "--bot", "bot", "--layer", "2"],
    );
    let unit = v["unit"].as_str().unwrap();
    assert!(unit.starts_with("kronloop-test-bot-"), "{unit}");
    let runs = sleep_runs(&td);
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert!(runs[0].contains(&format!("--unit {unit}")), "{runs:?}");
    assert!(
        runs[0].ends_with(&format!("--memory-test {bot}")),
        "{runs:?}"
    );
    // Nothing ran here: no test row, no model call, no budget used.
    assert_eq!(one(&td, "SELECT count(*) FROM memory_test_runs"), "0");
    assert_eq!(
        one(&td, "SELECT count(*) FROM memory_upkeep_invocations"),
        "0"
    );
    assert_eq!(model_calls(&td), 0);
    assert_eq!(
        one(
            &td,
            "SELECT count(*) FROM audit_log WHERE action='memory_test_run' AND context_kind='cli' AND success=1"
        ),
        "1"
    );
}

#[test]
fn test_run_layer2_refused_when_budget_used_up_or_no_question() {
    let td = tempfile::tempdir().unwrap();
    let (bot, entity) = bot_with_project(&td);
    let err = refused(
        &td,
        &["memory", "test", "run", "--bot", "bot", "--layer", "2"],
    );
    assert!(err.contains("no active test question"), "{err}");
    let path = file(&td, "questions.md", &questions(&entity));
    ok(&td, &["memory", "test", "import", "--bot", "bot", &path]);
    let now = chrono::Utc::now().timestamp_millis();
    for i in 1..=4 {
        sql(
            &td,
            &format!(
                "INSERT INTO memory_upkeep_invocations(bot_id,kind,reserved_seconds,started_at) \
                 VALUES('{bot}','judge',1,{})",
                now - i * 60_000
            ),
        );
    }
    let err = refused(
        &td,
        &["memory", "test", "run", "--bot", "bot", "--layer", "2"],
    );
    assert!(err.contains("upkeep runs for `bot` are used up"), "{err}");
    assert!(sleep_runs(&td).is_empty(), "nothing was started");
    // Layer 1 still runs now, in this process, and uses no budget.
    ok(
        &td,
        &["memory", "test", "run", "--bot", "bot", "--layer", "1"],
    );
    assert_eq!(one(&td, "SELECT count(*) FROM memory_test_runs"), "1");
    // Layout 1: a clear refusal.
    let td2 = tempfile::tempdir().unwrap();
    layout1_bot(&td2);
    let err = refused(
        &td2,
        &["memory", "test", "run", "--bot", "bot", "--layer", "2"],
    );
    assert!(err.contains("upgrade it first"), "{err}");
}

#[test]
fn test_add_edit_retire_and_export() {
    let td = tempfile::tempdir().unwrap();
    let (_, entity) = bot_with_project(&td);
    let q = ok(
        &td,
        &[
            "memory",
            "test",
            "add",
            "--bot",
            "bot",
            "--category",
            "single_fact",
            "--question",
            "Where to?",
            "--answer",
            "To Rotterdam.",
            "--source",
            &entity,
        ],
    );
    let id = q["id"].as_str().unwrap().to_string();
    assert_eq!(q["origin"], "owner");
    // Failure path: an unknown evidence id.
    let err = refused(
        &td,
        &[
            "memory",
            "test",
            "add",
            "--bot",
            "bot",
            "--category",
            "single_fact",
            "--question",
            "Where else?",
            "--answer",
            "To Rotterdam.",
            "--source",
            "prj-nope",
        ],
    );
    assert!(err.contains("unknown id"), "{err}");
    let edited = ok(
        &td,
        &[
            "memory",
            "test",
            "edit",
            "--bot",
            "bot",
            &id,
            "--category",
            "single_fact",
            "--question",
            "Where does it move?",
            "--answer",
            "To Rotterdam.",
            "--source",
            &entity,
        ],
    );
    let new_id = edited["id"].as_str().unwrap().to_string();
    assert_ne!(new_id, id);
    let retired = ok(
        &td,
        &[
            "memory", "test", "list", "--bot", "bot", "--status", "retired",
        ],
    );
    assert_eq!(retired[0]["id"], id.as_str());
    let out = td.path().join("export.md");
    let v = ok(
        &td,
        &[
            "memory",
            "test",
            "export",
            "--bot",
            "bot",
            "--out",
            out.to_str().unwrap(),
        ],
    );
    assert_eq!(v["questions"], 1);
    let text = std::fs::read_to_string(&out).unwrap();
    assert!(text.contains("question: Where does it move?"), "{text}");
    ok(&td, &["memory", "test", "retire", "--bot", "bot", &new_id]);
    let err = refused(&td, &["memory", "test", "retire", "--bot", "bot", &new_id]);
    assert!(err.contains("already retired"), "{err}");
    let err = refused(
        &td,
        &[
            "memory",
            "test",
            "export",
            "--bot",
            "bot",
            "--out",
            "/proc/no/such/dir/x.md",
        ],
    );
    assert!(err.contains("cannot write"), "{err}");
}

/// The fake model for a draft: ten blocks in the spec §7.7 format.
const DRAFT_MODEL: &str = r#"case "$*" in
  *"memory test draft"*)
    for i in 1 2 3 4 5 6 7 8 9 10; do
      printf '## Q%s\ncategory: abstention\nlang: en\nquestion: Unknown thing %s?\nanswer: I do not know.\nsources:\nkeep: yes\n\n' "$i" "$i" >> QUESTIONS.md
    done ;;
esac
"#;

#[test]
fn test_draft_writes_file_outside_memory_folder_ten_blocks() {
    let td = tempfile::tempdir().unwrap();
    let (bot, _) = bot_with_project(&td);
    fake_model(&td, DRAFT_MODEL);
    let before = memory_tree(&td, &bot);
    let v = ok(
        &td,
        &["memory", "test", "draft", "--bot", "bot", "--count", "10"],
    );
    assert_eq!(v["blocks"], 10);
    let path = std::path::PathBuf::from(v["path"].as_str().unwrap());
    let drafts = td.path().join("owner/test-drafts");
    assert_eq!(path.parent().unwrap(), drafts.as_path());
    assert!(!path.starts_with(dirs(&td).kronbot_memory_dir(&bot)));
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.matches("## Q").count(), 10);
    assert_eq!(model_calls(&td), 1);
    assert_eq!(memory_tree(&td, &bot), before, "memory is read-only");
    assert_eq!(
        one(
            &td,
            "SELECT count(*) FROM memory_upkeep_invocations WHERE kind='draft'"
        ),
        "1"
    );
    // The work folder is gone; only the draft is left.
    let left: Vec<_> = std::fs::read_dir(&drafts).unwrap().flatten().collect();
    assert_eq!(left.len(), 1);
    // The draft imports after editing (here: as is, as a dry run).
    let out = run(
        &td,
        &[
            "memory",
            "test",
            "import",
            "--bot",
            "bot",
            path.to_str().unwrap(),
            "--dry-run",
        ],
    );
    assert!(out.status.success(), "{:?}", text_of(&out));

    // No budget left: refused with the reason, no model call.
    sql(&td, "UPDATE kronbots SET upkeep_invocations_per_day=0");
    let err = refused(&td, &["memory", "test", "draft", "--bot", "bot"]);
    assert!(err.contains("budget"), "{err}");
    assert_eq!(model_calls(&td), 1);
}

fn text_of(out: &Output) -> (String, String) {
    text(out)
}

#[test]
fn test_read_commands_refused_inside_a_run() {
    let td = tempfile::tempdir().unwrap();
    let (_, entity) = bot_with_project(&td);
    let path = file(&td, "questions.md", &questions(&entity));
    ok(&td, &["memory", "test", "import", "--bot", "bot", &path]);
    let path = file(&td, "questions.md", &questions(&entity));
    let out_file = td.path().join("leak.md");
    let out_arg = out_file.to_str().unwrap().to_string();
    for args in [
        vec!["memory", "test", "list", "--bot", "bot"],
        vec!["--json", "memory", "test", "list", "--bot", "bot"],
        vec!["memory", "test", "history", "--bot", "bot"],
        vec![
            "memory", "test", "export", "--bot", "bot", "--out", &out_arg,
        ],
        vec![
            "memory",
            "test",
            "import",
            "--bot",
            "bot",
            &path,
            "--dry-run",
        ],
        vec!["memory", "test", "run", "--bot", "bot"],
        vec!["memory", "test", "draft", "--bot", "bot"],
        vec!["memory", "test", "retire", "--bot", "bot", "x"],
    ] {
        let out = cmd(&td)
            .env("KRONLOOP_RUN_ID", "run-1")
            .args(&args)
            .output()
            .unwrap();
        let (stdout, stderr) = text(&out);
        assert!(!out.status.success(), "{args:?}: {stdout}");
        assert!(
            stderr.contains("refused inside a run"),
            "{args:?}: {stderr}"
        );
        for secret in ["Rotterdam", "office move", "cat called"] {
            assert!(
                !stdout.contains(secret) && !stderr.contains(secret),
                "{args:?} leaked: {stdout}{stderr}"
            );
        }
    }
    assert!(!out_file.exists(), "export wrote no file");
    // Sleeps stay readable inside a run.
    let out = cmd(&td)
        .env("KRONLOOP_RUN_ID", "run-1")
        .args(["memory", "sleeps", "--bot", "bot"])
        .output()
        .unwrap();
    assert!(out.status.success());
}
