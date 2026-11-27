//! `kronloopctl memory …` driven as the real binary against a temp data dir.
//! State the owner surfaces cannot create on their own (a held proposal, a
//! hand edit, a lock held by a run) is set up through `kronloop_core` on the
//! same data dir. No model call anywhere.

use assert_cmd::Command;
use kronloop_core::db::Repo;
use kronloop_core::lock::{BotLock, LockAttempt, LockMode};
use kronloop_core::memory::proposals::ProposalKind;
use kronloop_core::paths::Dirs;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::process::Output;
use tempfile::TempDir;

mod support;

/// The binary on a temp data dir, with the fake scheduler alone on PATH
/// (`support::fake_env`): an upgrade installs schedules.
fn cmd(td: &TempDir) -> Command {
    let mut c = Command::cargo_bin("kronloopctl").unwrap();
    c.env("KRONLOOP_DATA_DIR", td.path())
        .env_remove("KRONLOOP_RUN_ID")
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

/// Runs with `--json`, asserts success, returns the parsed stdout.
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

/// Runs, asserts failure, returns stderr.
fn refused(td: &TempDir, args: &[&str]) -> String {
    let out = run(td, args);
    let (stdout, stderr) = text(&out);
    assert!(!out.status.success(), "{args:?} should fail: {stdout}");
    stderr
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

/// A Kronbot (`bot`), upgraded to layout 2. Returns its id.
fn layout2_bot(td: &TempDir) -> String {
    let id = layout1_bot(td);
    ok(td, &["memory", "upgrade", "--bot", "bot"]);
    id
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
            "--model",
            "haiku",
        ],
    );
    bot["id"].as_str().unwrap().to_string()
}

/// A MEMORY.md over the playbook limit: the upgrade keeps it as a legacy block.
fn long_memory() -> String {
    (0..60)
        .map(|i| format!("- fact {i}: posts about hooks do well on weekday mornings\n"))
        .collect()
}

fn mem_path(td: &TempDir, bot: &str, rel: &str) -> std::path::PathBuf {
    dirs(td).kronbot_memory_dir(bot).join(rel)
}

fn read(td: &TempDir, bot: &str, rel: &str) -> Option<String> {
    std::fs::read_to_string(mem_path(td, bot, rel)).ok()
}

fn skill(id: &str, body: &str) -> String {
    format!(
        "---\nid: {id}\nkind: skill\ntitle: Hooks\nrecorded_at: 2026-11-20T09:00:00Z\n---\n{body}"
    )
}

fn edit(td: &TempDir, rel: &str, body: &str) -> Value {
    let f = file(td, "edit.md", body);
    ok(
        td,
        &["memory", "edit", "--bot", "bot", rel, "--set-file", &f],
    )
}

fn revisions(td: &TempDir) -> Vec<Value> {
    ok(td, &["memory", "revisions", "--bot", "bot"])
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn show_context_prints_blocks_with_reasons_and_total() {
    let td = tempfile::tempdir().unwrap();
    layout2_bot(&td);
    edit(
        &td,
        "skills/hooks.md",
        &skill("hooks", "Open with a question about hooks.\n"),
    );
    let prompt = file(&td, "p.md", "write about hooks today");
    let job = ok(
        &td,
        &[
            "job",
            "add",
            "--name",
            "daily",
            "--cron",
            "0 9 * * *",
            "--prompt-file",
            &prompt,
            "--enabled",
            "false",
        ],
    );
    let job_id = job["id"].as_str().unwrap().to_string();
    ok(&td, &["job", "update", &job_id, "--kronbot", "bot"]);

    let out = run(
        &td,
        &[
            "memory",
            "show",
            "--bot",
            "bot",
            "--context",
            "--job",
            "daily",
        ],
    );
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{stderr}");
    assert!(stdout.starts_with("block\tchars/cap\n"), "{stdout}");
    assert!(stdout.contains("\ntotal\t"), "{stdout}");
    let v = ok(
        &td,
        &[
            "memory",
            "show",
            "--bot",
            "bot",
            "--context",
            "--job",
            "daily",
        ],
    );
    assert!(!v["blocks"].as_array().unwrap().is_empty());
    let total = v["total_chars"].as_u64().unwrap();
    assert!(total > 0 && total <= v["budget_chars"].as_u64().unwrap());
    for p in v["primed"].as_array().unwrap() {
        assert!(!p["reason"].as_str().unwrap().is_empty());
    }

    // Failure path: an unknown job.
    let err = refused(
        &td,
        &[
            "memory",
            "show",
            "--bot",
            "bot",
            "--context",
            "--job",
            "nope",
        ],
    );
    assert!(err.contains("no job"), "{err}");
}

#[test]
fn edit_set_file_creates_owner_revision_and_show_reflects_it() {
    let td = tempfile::tempdir().unwrap();
    let bot = layout2_bot(&td);
    let saved = edit(
        &td,
        "skills/hooks.md",
        &skill("hooks", "Lead with the hook.\n"),
    );
    assert_eq!(saved["path"], "skills/hooks.md");
    let rev = &saved["revision"];
    assert_eq!(rev["author"], "owner");
    assert_eq!(rev["rank"], "owner");
    assert_eq!(rev["source_trust"], "owner");
    assert!(read(&td, &bot, "skills/hooks.md")
        .unwrap()
        .contains("Lead with the hook."));
    let shown = run(&td, &["memory", "show", "--bot", "bot", "skills/hooks.md"]);
    assert!(text(&shown).0.contains("Lead with the hook."));
    let list = ok(&td, &["memory", "show", "--bot", "bot"]);
    assert!(list
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["path"] == "skills/hooks.md" && e["rank"] == "owner"));
    assert!(revisions(&td).iter().any(|r| r["id"] == rev["id"]));
}

#[test]
fn edit_over_limit_refused_file_unchanged() {
    let td = tempfile::tempdir().unwrap();
    let bot = layout2_bot(&td);
    edit(&td, "skills/hooks.md", &skill("hooks", "Short.\n"));
    let before = read(&td, &bot, "skills/hooks.md");
    let revs = revisions(&td).len();

    let long = file(&td, "long.md", &skill("hooks", &"x".repeat(2_600)));
    let err = refused(
        &td,
        &[
            "memory",
            "edit",
            "--bot",
            "bot",
            "skills/hooks.md",
            "--set-file",
            &long,
        ],
    );
    assert!(err.contains("at most 2500"), "{err}");
    assert_eq!(read(&td, &bot, "skills/hooks.md"), before);

    // Failure path: unparsable frontmatter.
    let bad = file(
        &td,
        "bad.md",
        "---\nid: hooks\nkind: skill\nno closing line\n",
    );
    let err = refused(
        &td,
        &[
            "memory",
            "edit",
            "--bot",
            "bot",
            "skills/hooks.md",
            "--set-file",
            &bad,
        ],
    );
    assert!(err.contains("nothing was changed"), "{err}");
    assert_eq!(read(&td, &bot, "skills/hooks.md"), before);
    assert_eq!(revisions(&td).len(), revs);
}

#[test]
fn revert_revision_restores() {
    let td = tempfile::tempdir().unwrap();
    let bot = layout2_bot(&td);
    edit(&td, "skills/hooks.md", &skill("hooks", "One.\n"));
    let first = read(&td, &bot, "skills/hooks.md").unwrap();
    // Stamps are whole seconds: the next edit gets a later `updated_at`.
    std::thread::sleep(std::time::Duration::from_millis(1_100));
    let second = edit(&td, "skills/hooks.md", &skill("hooks", "Two.\n"));
    let rev = second["revision"]["id"].as_str().unwrap().to_string();
    let stamp = |t: &str| {
        t.lines()
            .find(|l| l.starts_with("updated_at:"))
            .map(str::to_string)
    };
    assert_ne!(
        stamp(&read(&td, &bot, "skills/hooks.md").unwrap()),
        stamp(&first)
    );

    let r = ok(
        &td,
        &["memory", "revisions", "--bot", "bot", "revert", &rev],
    );
    assert_eq!(r["source"], "revert");
    // Byte for byte the old file, its `updated_at` included (as core's revert).
    assert!(first.contains("updated_at:"), "{first}");
    assert_eq!(read(&td, &bot, "skills/hooks.md").unwrap(), first);

    // Failure path: the file changed since that revision → conflict, nothing overwritten.
    edit(&td, "skills/hooks.md", &skill("hooks", "Three.\n"));
    let now = read(&td, &bot, "skills/hooks.md");
    let err = refused(
        &td,
        &["memory", "revisions", "--bot", "bot", "revert", &rev],
    );
    assert!(err.contains("changed since that revision"), "{err}");
    assert_eq!(read(&td, &bot, "skills/hooks.md"), now);

    // A migration revision points at the downgrade.
    let migration = revisions(&td)
        .into_iter()
        .find(|r| r["source"] == "migration")
        .expect("upgrade records a migration revision");
    let err = refused(
        &td,
        &[
            "memory",
            "revisions",
            "--bot",
            "bot",
            "revert",
            migration["id"].as_str().unwrap(),
        ],
    );
    assert!(err.contains("memory downgrade"), "{err}");
}

fn hold(td: &TempDir, bot: &str, rel: &str, base: Option<String>, after: &str) -> String {
    let bot = bot.to_string();
    let rel = rel.to_string();
    let after = after.to_string();
    core(td, async move |repo, _| {
        repo.hold(
            ProposalKind::HeldEdit,
            Some(&bot),
            json!({"files": [{"path": rel, "after": after}]}),
            BTreeMap::from([(rel.clone(), base)]),
        )
        .await
        .unwrap()
        .id
    })
}

fn content_hash(td: &TempDir, bot: &str, rel: &str) -> String {
    let bot = bot.to_string();
    let rel = rel.to_string();
    core(td, async move |repo, _| {
        repo.list_entities(&bot, None, true)
            .await
            .unwrap()
            .into_iter()
            .find(|e| e.path == rel)
            .unwrap()
            .content_hash
    })
}

#[test]
fn proposals_approve_applies_reject_leaves_file() {
    let td = tempfile::tempdir().unwrap();
    let bot = layout2_bot(&td);
    let after = skill("new", "Approved text.\n");
    let p = hold(&td, &bot, "skills/new.md", None, &after);
    let listed = ok(&td, &["memory", "proposals", "--bot", "bot"]);
    assert!(listed
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x["id"] == p.as_str()));

    let out = ok(&td, &["memory", "proposals", "--approve", &p]);
    assert_eq!(out["state"], "approved");
    assert_eq!(
        read(&td, &bot, "skills/new.md").as_deref(),
        Some(after.as_str())
    );
    assert!(revisions(&td)
        .iter()
        .any(|r| r["file"] == "skills/new.md" && r["author"] == "owner"));

    let q = hold(&td, &bot, "skills/other.md", None, &skill("other", "No.\n"));
    let out = ok(&td, &["memory", "proposals", "--reject", &q]);
    assert_eq!(out["state"], "rejected");
    assert_eq!(read(&td, &bot, "skills/other.md"), None);
    // A decided proposal cannot be decided again.
    refused(&td, &["memory", "proposals", "--reject", &q]);
}

#[test]
fn proposals_approve_stale_reports_superseded() {
    let td = tempfile::tempdir().unwrap();
    let bot = layout2_bot(&td);
    edit(&td, "skills/hooks.md", &skill("hooks", "Base.\n"));
    let base = content_hash(&td, &bot, "skills/hooks.md");
    let p = hold(
        &td,
        &bot,
        "skills/hooks.md",
        Some(base),
        &skill("hooks", "Bot.\n"),
    );
    edit(&td, "skills/hooks.md", &skill("hooks", "Owner since.\n"));
    let owner = read(&td, &bot, "skills/hooks.md");

    let err = refused(&td, &["memory", "proposals", "--approve", &p]);
    assert!(err.contains("superseded"), "{err}");
    assert_eq!(read(&td, &bot, "skills/hooks.md"), owner);
}

#[test]
fn hosts_lists_first_seen_until_cleared() {
    let td = tempfile::tempdir().unwrap();
    let bot = layout2_bot(&td);
    // A hand edit outside Kronloop (trust `exposed`) writes a new host into
    // a project's state (not an instruction section, so nothing is held).
    let path = mem_path(&td, &bot, "projects/move.md");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        "---\nkind: project\ntitle: Move\nsummary: Where the office moves\n---\n## State\nSee https://Evil.Example.net/x\n\n## Next\n\n## Constraints\n\n## Open questions\n",
    )
    .unwrap();
    let b = bot.clone();
    core(&td, async move |repo, dirs| {
        let k = repo.get_kronbot(&b).await.unwrap();
        repo.commit_hand_edits(dirs, &k).await.unwrap();
    });
    let hosts = ok(&td, &["memory", "hosts", "--bot", "bot"]);
    let list = hosts.as_array().unwrap();
    assert_eq!(list.len(), 1, "{hosts}");
    assert_eq!(list[0]["host"], "evil.example.net");
    assert_eq!(list[0]["file"], "projects/move.md");

    ok(
        &td,
        &[
            "memory",
            "review",
            "--bot",
            "bot",
            "--clear-host",
            "evil.example.net",
        ],
    );
    let hosts = ok(&td, &["memory", "hosts", "--bot", "bot"]);
    assert_eq!(hosts.as_array().unwrap().len(), 0, "{hosts}");

    // Failure path: an unknown bot.
    let err = refused(&td, &["memory", "hosts", "--bot", "no-such-bot"]);
    assert!(!err.is_empty());
}

#[test]
fn recover_retries_a_capped_put_back() {
    let td = tempfile::tempdir().unwrap();
    let bot = layout2_bot(&td);
    let rel = "digests/day/2026-11-19.md";
    let path = mem_path(&td, &bot, rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "a digest\n").unwrap();
    // An open manifest whose put-back failed three times (retries stopped).
    let manifest = dirs(&td).kronbot_dir(&bot).join("run/run-x/manifest.json");
    let b = bot.clone();
    core(&td, async move |_repo, dirs| {
        kronloop_core::memory::manifest::open(dirs, &b, "run-x").unwrap();
    });
    let mut m: Value = serde_json::from_str(&std::fs::read_to_string(&manifest).unwrap()).unwrap();
    m["unresolved"] = json!([rel]);
    m["put_back_failures"] = json!(3);
    std::fs::write(&manifest, m.to_string()).unwrap();
    // Forced failure: a folder where the file belongs.
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    let health = run(&td, &["memory", "health", "--bot", "bot"]);
    let (out, _) = text(&health);
    assert!(
        out.contains("put-back failed 3 times for digests/day/2026-11-19.md")
            && out.contains("kronloopctl memory recover --bot bot"),
        "{out}"
    );

    // Still blocked: one more try, refused with the file named.
    let err = refused(&td, &["memory", "recover", "--bot", "bot"]);
    assert!(
        err.contains("put-back failed again for digests/day/2026-11-19.md"),
        "{err}"
    );

    // Fixed: put back, manifest closed, health no longer names it.
    std::fs::remove_dir(&path).unwrap();
    let out = ok(&td, &["memory", "recover", "--bot", "bot"]);
    assert_eq!(out[0]["put_back"], json!([rel]), "{out}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "a digest\n");
    let (out, _) = text(&run(&td, &["memory", "health", "--bot", "bot"]));
    assert!(!out.contains("put-back failed"), "{out}");
}

#[test]
fn review_trust_clears_label() {
    let td = tempfile::tempdir().unwrap();
    let bot = layout2_bot(&td);
    edit(&td, "skills/hooks.md", &skill("hooks", "Owner.\n"));
    // A hand edit outside Kronloop is recorded with trust `exposed`.
    std::fs::write(
        mem_path(&td, &bot, "skills/hooks.md"),
        skill("hooks", "Edited by hand.\n"),
    )
    .unwrap();
    let b = bot.clone();
    core(&td, async move |repo, dirs| {
        let k = repo.get_kronbot(&b).await.unwrap();
        // Standard policy: `exposed`. Under strict the skill edit is held.
        repo.set_trust_policy(&k.id, kronloop_core::memory::trust::TrustPolicy::Standard)
            .await
            .unwrap();
        repo.commit_hand_edits(dirs, &k).await.unwrap();
    });
    let review = ok(&td, &["memory", "review", "--bot", "bot"]);
    let rev = review["revisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["file"] == "skills/hooks.md")
        .expect("the hand edit is on the review list")["id"]
        .as_str()
        .unwrap()
        .to_string();

    let out = ok(&td, &["memory", "review", "--bot", "bot", "--trust", &rev]);
    assert!(!out["trust_cleared_at"].is_null());
    let review = ok(&td, &["memory", "review", "--bot", "bot"]);
    assert!(review["revisions"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["id"] != rev.as_str()));

    let host = ok(
        &td,
        &[
            "memory",
            "review",
            "--bot",
            "bot",
            "--clear-host",
            "Example.COM",
        ],
    );
    assert_eq!(host["known"], true);

    // Failure path: an unknown id.
    let err = refused(
        &td,
        &["memory", "review", "--bot", "bot", "--trust", "no-such-rev"],
    );
    assert!(err.contains("no revision"), "{err}");
}

#[test]
fn upgrade_then_downgrade_roundtrip() {
    let td = tempfile::tempdir().unwrap();
    let bot = layout1_bot(&td);
    let memory_md = dirs(&td).kronbot_memory_dir(&bot).join("MEMORY.md");
    std::fs::create_dir_all(memory_md.parent().unwrap()).unwrap();
    std::fs::write(&memory_md, long_memory()).unwrap();

    let up = ok(&td, &["memory", "upgrade", "--bot", "bot"]);
    assert_eq!(up["memory_layout"], 2);
    // The fake scheduler got the installs: the shadowing on PATH works.
    let log = support::systemd_log(&td);
    assert!(
        log.iter()
            .any(|l| l.starts_with("systemctl --user enable --now")
                && l.contains("kronloop-sleep-bot")),
        "{log:?}"
    );
    // Failure path: already upgraded.
    let err = refused(&td, &["memory", "upgrade", "--bot", "bot"]);
    assert!(err.contains("already on layout 2"), "{err}");

    // `kronbot memory` points a layout 2 bot at `memory show`.
    let out = run(&td, &["kronbot", "memory", "bot"]);
    assert!(out.status.success());
    assert!(text(&out).0.contains("kronloopctl memory show --bot bot"));

    let down = ok(&td, &["memory", "downgrade", "--bot", "bot"]);
    assert_eq!(down["memory_layout"], 1);
    assert!(memory_md.exists());
    let err = refused(&td, &["memory", "downgrade", "--bot", "bot"]);
    assert!(!err.is_empty());
}

#[test]
fn dismiss_legacy_block() {
    let td = tempfile::tempdir().unwrap();
    let bot = layout1_bot(&td);
    let memory_md = dirs(&td).kronbot_memory_dir(&bot).join("MEMORY.md");
    std::fs::create_dir_all(memory_md.parent().unwrap()).unwrap();
    std::fs::write(&memory_md, long_memory()).unwrap();
    ok(&td, &["memory", "upgrade", "--bot", "bot"]);
    let out = ok(
        &td,
        &["memory", "upgrade", "--bot", "bot", "--dismiss-legacy"],
    );
    assert_eq!(out["legacy_block"], false);
    // Failure path: not loaded any more.
    refused(
        &td,
        &["memory", "upgrade", "--bot", "bot", "--dismiss-legacy"],
    );
}

#[test]
fn quarantine_then_release() {
    let td = tempfile::tempdir().unwrap();
    layout2_bot(&td);
    let q = ok(&td, &["memory", "quarantine", "--bot", "bot"]);
    assert!(!q["quarantined_at"].is_null());
    let err = refused(&td, &["memory", "quarantine", "--bot", "bot"]);
    assert!(err.contains("already quarantined"), "{err}");
    let health = run(&td, &["memory", "health", "--bot", "bot"]);
    assert_eq!(health.status.code(), Some(3));

    let r = ok(&td, &["memory", "release", "--bot", "bot"]);
    assert!(r["quarantined_at"].is_null());
    let err = refused(&td, &["memory", "release", "--bot", "bot"]);
    assert!(err.contains("not quarantined"), "{err}");
}

#[test]
fn restore_at_and_undo() {
    let td = tempfile::tempdir().unwrap();
    let bot = layout2_bot(&td);
    edit(&td, "skills/hooks.md", &skill("hooks", "Early.\n"));
    let early = read(&td, &bot, "skills/hooks.md");
    std::thread::sleep(std::time::Duration::from_millis(1_100));
    let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    std::thread::sleep(std::time::Duration::from_millis(1_100));
    edit(&td, "skills/hooks.md", &skill("hooks", "Late.\n"));
    let late = read(&td, &bot, "skills/hooks.md");

    let r = ok(&td, &["memory", "restore", "--bot", "bot", "--at", &at]);
    assert_eq!(read(&td, &bot, "skills/hooks.md"), early);
    let undo = r["undo_at"].as_str().expect("undo_at").to_string();
    ok(&td, &["memory", "restore", "--bot", "bot", "--at", &undo]);
    assert_eq!(read(&td, &bot, "skills/hooks.md"), late);

    // Failure path: a time before the first revision.
    let err = refused(
        &td,
        &[
            "memory",
            "restore",
            "--bot",
            "bot",
            "--at",
            "2001-01-01T00:00:00Z",
        ],
    );
    assert!(!err.is_empty());
    assert_eq!(read(&td, &bot, "skills/hooks.md"), late);
    // Not an RFC 3339 time.
    let err = refused(
        &td,
        &["memory", "restore", "--bot", "bot", "--at", "yesterday"],
    );
    assert!(err.contains("RFC 3339"), "{err}");
}

#[test]
fn health_exit_code_reflects_level() {
    let td = tempfile::tempdir().unwrap();
    let bot = layout1_bot(&td);
    assert_eq!(run(&td, &["memory", "health"]).status.code(), Some(0));
    // An upgrade with a MEMORY.md keeps the legacy block on: a warning.
    let memory_md = dirs(&td).kronbot_memory_dir(&bot).join("MEMORY.md");
    std::fs::create_dir_all(memory_md.parent().unwrap()).unwrap();
    std::fs::write(&memory_md, long_memory()).unwrap();
    ok(&td, &["memory", "upgrade", "--bot", "bot"]);
    assert_eq!(run(&td, &["memory", "health"]).status.code(), Some(1));
    ok(&td, &["memory", "quarantine", "--bot", "bot"]);
    assert_eq!(run(&td, &["memory", "health"]).status.code(), Some(3));
    // The command itself failing is 2, apart from the Error level: the
    // run folder is a file, so reading the manifests fails.
    let run_dir = dirs(&td).kronbot_dir(&bot).join("run");
    let _ = std::fs::remove_dir_all(&run_dir);
    std::fs::write(&run_dir, "not a folder").unwrap();
    assert_eq!(run(&td, &["memory", "health"]).status.code(), Some(2));
    // A wrong request stays a usage error (64), not 3.
    assert_eq!(
        run(&td, &["memory", "health", "--bot", "no-such-bot"])
            .status
            .code(),
        Some(64)
    );
}

#[test]
fn write_command_waits_for_bot_lock() {
    let td = tempfile::tempdir().unwrap();
    let bot = layout2_bot(&td);
    let d = dirs(&td);
    let lock = match BotLock::try_acquire(&d, &bot, LockMode::Exclusive).unwrap() {
        LockAttempt::Acquired(l) => l,
        LockAttempt::Busy(_) => panic!("lock busy"),
    };
    // Short wait: gives up with the reason, nothing changed.
    let err = refused(&td, &["memory", "quarantine", "--bot", "bot"]);
    assert!(err.contains("the bot is running"), "{err}");

    // Longer wait: the lock is released meanwhile and the command goes through.
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(800));
        drop(lock);
    });
    let out = cmd(&td)
        .env("KRONLOOP_BOT_LOCK_WAIT_MS", "10000")
        .args(["--json", "memory", "quarantine", "--bot", "bot"])
        .output()
        .unwrap();
    releaser.join().unwrap();
    assert!(out.status.success(), "{}", text(&out).1);
}

#[test]
fn job_update_prints_collision_warning() {
    let td = tempfile::tempdir().unwrap();
    layout2_bot(&td);
    let prompt = file(&td, "p.md", "body");
    for name in ["a", "b"] {
        ok(
            &td,
            &[
                "job",
                "add",
                "--name",
                name,
                "--cron",
                "0 9 * * *",
                "--prompt-file",
                &prompt,
                "--enabled",
                "false",
            ],
        );
    }
    ok(&td, &["job", "update", "a", "--kronbot", "bot"]);
    // `a` is enabled in the store only (no scheduler unit in a test).
    core(&td, async |repo, dirs| {
        let a = repo.get_job_by_name("a").await.unwrap().unwrap();
        let patch = kronloop_core::job::JobPatch {
            enabled: Some(true),
            ..Default::default()
        };
        repo.update_job(dirs, &a.id, patch).await.unwrap();
    });
    let out = run(&td, &["job", "update", "b", "--kronbot", "bot"]);
    let (_, stderr) = text(&out);
    assert!(out.status.success(), "{stderr}");
    assert!(stderr.contains("warning: collision"), "{stderr}");
}

#[test]
fn note_add_and_over_limit() {
    let td = tempfile::tempdir().unwrap();
    layout2_bot(&td);
    let f = file(&td, "note.md", "Posts go out at 9.\n");
    let n = ok(&td, &["memory", "note", "--bot", "bot", "--file", &f]);
    assert_eq!(n["rank"], "owner");
    let notes = ok(&td, &["memory", "notes", "--bot", "bot"]);
    assert!(notes.as_array().unwrap().iter().any(|x| x["id"] == n["id"]));
    let long = file(&td, "long.md", &"x".repeat(501));
    refused(&td, &["memory", "note", "--bot", "bot", "--file", &long]);
}

#[test]
fn owner_profile_edit_show_and_over_limit() {
    let td = tempfile::tempdir().unwrap();
    let f = file(&td, "owner.md", "I like short sentences.\n");
    let saved = ok(&td, &["memory", "owner", "edit", "--set-file", &f]);
    assert_eq!(saved["actor"], "cli");
    let shown = ok(&td, &["memory", "owner", "show"]);
    assert_eq!(shown["text"], "I like short sentences.\n");
    assert_eq!(shown["chars"], 24);
    let long = file(&td, "long.md", &"x".repeat(1_501));
    refused(&td, &["memory", "owner", "edit", "--set-file", &long]);
    assert_eq!(
        ok(&td, &["memory", "owner", "show"])["text"],
        "I like short sentences.\n"
    );
}

#[test]
fn config_sets_and_prints() {
    let td = tempfile::tempdir().unwrap();
    let v = ok(&td, &["memory", "config"]);
    assert_eq!(
        v,
        json!({"claude_block_via": "file", "claude_pin_settings": "on", "notifier": "none"})
    );
    let v = ok(
        &td,
        &[
            "memory",
            "config",
            "--claude-block",
            "arg",
            "--claude-pin",
            "off",
        ],
    );
    assert_eq!(
        v,
        json!({"claude_block_via": "arg", "claude_pin_settings": "off", "notifier": "none"})
    );
    refused(&td, &["memory", "config", "--claude-block", "stdin"]);
}

/// A fake `notify-send` next to the fake scheduler (alone on PATH) that
/// writes its args, one a line, to `notify-args.txt`.
fn fake_notify_send(td: &TempDir, exit: i32) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let out = td.path().join("notify-args.txt");
    let tool = support::fake_systemd(td).join("notify-send");
    std::fs::write(
        &tool,
        format!(
            "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\" >> '{}'; done\necho 'no session bus' >&2\nexit {exit}\n",
            out.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    out
}

#[test]
fn config_notifier_sets_desktop_and_refuses_unknown() {
    let td = tempfile::tempdir().unwrap();
    let v = ok(&td, &["memory", "config", "--notifier", "desktop"]);
    assert_eq!(v["notifier"], "desktop");
    assert_eq!(ok(&td, &["memory", "config"])["notifier"], "desktop");
    refused(&td, &["memory", "config", "--notifier", "telegram"]);
    let v = ok(&td, &["memory", "config", "--notifier", "none"]);
    assert_eq!(v["notifier"], "none");
}

#[test]
fn notify_test_sends_through_desktop_channel() {
    let td = tempfile::tempdir().unwrap();
    let args = fake_notify_send(&td, 0);
    ok(&td, &["memory", "config", "--notifier", "desktop"]);
    let v = ok(&td, &["memory", "notify-test"]);
    assert_eq!(v, json!({"sent": true, "notifier": "desktop"}));
    let lines: Vec<String> = std::fs::read_to_string(args)
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    assert_eq!(
        lines,
        [
            "--app-name",
            "Kronloop",
            "--",
            "Alert",
            "This is a test alert from Kronloop."
        ]
    );
}

#[test]
fn notify_test_reports_why_it_failed() {
    let td = tempfile::tempdir().unwrap();
    // Channel off: refused, nothing sent.
    let err = refused(&td, &["memory", "notify-test"]);
    assert!(err.contains("alerts are off"), "{err}");
    // Desktop without the tool on PATH.
    ok(&td, &["memory", "config", "--notifier", "desktop"]);
    let err = refused(&td, &["memory", "notify-test"]);
    assert!(err.contains("`notify-send` was not found"), "{err}");
    // The tool fails: its exit code and message come back.
    fake_notify_send(&td, 1);
    let err = refused(&td, &["memory", "notify-test"]);
    assert!(
        err.contains("exit 1") && err.contains("no session bus"),
        "{err}"
    );
}

#[test]
fn index_rebuild_counts_entries() {
    let td = tempfile::tempdir().unwrap();
    layout2_bot(&td);
    edit(&td, "skills/hooks.md", &skill("hooks", "x\n"));
    let v = ok(&td, &["memory", "index", "rebuild", "--bot", "bot"]);
    assert!(v["entities"].as_u64().unwrap() >= 1);
}

#[test]
fn memory_writes_refused_inside_run_reads_allowed() {
    let td = tempfile::tempdir().unwrap();
    let bot = layout2_bot(&td);
    let f = file(&td, "e.md", &skill("hooks", "x\n"));
    let inside = |args: &[&str]| {
        cmd(&td)
            .env("KRONLOOP_RUN_ID", "run-1")
            .args(args)
            .output()
            .unwrap()
    };
    for args in [
        vec![
            "memory",
            "edit",
            "--bot",
            "bot",
            "skills/hooks.md",
            "--set-file",
            f.as_str(),
        ],
        vec!["memory", "quarantine", "--bot", "bot"],
        vec!["memory", "release", "--bot", "bot"],
        vec!["memory", "proposals", "--approve", "x"],
        vec!["memory", "downgrade", "--bot", "bot"],
        vec!["memory", "config", "--claude-pin", "off"],
        vec!["memory", "config", "--notifier", "desktop"],
        vec!["memory", "owner", "edit", "--set-file", f.as_str()],
    ] {
        let out = inside(&args);
        assert!(!out.status.success(), "{args:?}");
        assert!(
            text(&out).1.contains("refused inside a run"),
            "{args:?}: {}",
            text(&out).1
        );
    }
    assert_eq!(read(&td, &bot, "skills/hooks.md"), None);
    assert!(inside(&["memory", "show", "--bot", "bot"]).status.success());
    assert!(inside(&["memory", "health"]).status.success());
}

// ---- in-run guards on the sibling commands ----

fn bot_job(td: &TempDir) -> String {
    layout1_bot(td);
    let prompt = file(td, "p.md", "body");
    let job = ok(
        td,
        &[
            "job",
            "add",
            "--name",
            "botjob",
            "--cron",
            "0 9 * * *",
            "--prompt-file",
            &prompt,
            "--enabled",
            "false",
        ],
    );
    ok(td, &["job", "update", "botjob", "--kronbot", "bot"]);
    job["id"].as_str().unwrap().to_string()
}

#[test]
fn bot_job_update_refused_inside_run_row_unchanged() {
    let td = tempfile::tempdir().unwrap();
    bot_job(&td);
    let before = ok(&td, &["job", "get", "botjob"]);
    let cwd = td.path().to_string_lossy().into_owned();
    for args in [
        vec!["job", "update", "botjob", "--cwd", cwd.as_str()],
        vec!["job", "update", "botjob", "--env-mode", "inherit"],
        vec!["job", "update", "botjob", "--kronbot", "none"],
        vec!["job", "enable", "botjob"],
        vec!["job", "disable", "botjob"],
        vec!["job", "delete", "botjob", "--yes"],
    ] {
        let out = cmd(&td)
            .env("KRONLOOP_RUN_ID", "run-1")
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(64), "{args:?}: {}", text(&out).1);
        assert!(text(&out).1.contains("refused inside a run"), "{args:?}");
    }
    assert_eq!(ok(&td, &["job", "get", "botjob"]), before);
}

#[test]
fn job_add_with_kronbot_refused_inside_run() {
    // `job add` has no `--kronbot`; a bot is attached with `job update --kronbot`,
    // which is the step refused inside a run.
    let td = tempfile::tempdir().unwrap();
    layout1_bot(&td);
    let prompt = file(&td, "p.md", "body");
    ok(
        &td,
        &[
            "job",
            "add",
            "--name",
            "plain",
            "--cron",
            "0 9 * * *",
            "--prompt-file",
            &prompt,
            "--enabled",
            "false",
        ],
    );
    let out = cmd(&td)
        .env("KRONLOOP_RUN_ID", "run-1")
        .args(["job", "update", "plain", "--kronbot", "bot"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(64), "{}", text(&out).1);
    assert!(text(&out).1.contains("refused inside a run"));
    assert!(ok(&td, &["job", "get", "plain"])["kronbot_id"].is_null());
}

#[test]
fn plain_job_and_kronbot_writes_refused_inside_run() {
    // Consistency, not a security boundary: the check reads an env var the
    // child controls. Every job and Kronbot write refuses inside a run.
    let td = tempfile::tempdir().unwrap();
    layout1_bot(&td);
    let prompt = file(&td, "p.md", "body");
    let add = [
        "job",
        "add",
        "--name",
        "plain",
        "--cron",
        "0 9 * * *",
        "--prompt-file",
        prompt.as_str(),
        "--enabled",
        "false",
    ];
    ok(&td, &add);
    let before = ok(&td, &["job", "get", "plain"]);
    let bots = ok(&td, &["kronbot", "list"]);
    let mut add2 = add.to_vec();
    add2[3] = "plain2";
    for args in [
        add2,
        vec!["job", "update", "plain", "--cron", "15 9 * * *"],
        vec!["job", "update", "plain", "--kronbot", "none"],
        vec!["job", "enable", "plain"],
        vec!["job", "disable", "plain"],
        vec!["job", "run-now", "plain"],
        vec!["job", "delete", "plain", "--yes"],
        vec!["kronbot", "create", "--name", "Other", "--role", "r"],
        vec!["kronbot", "delete", "bot"],
    ] {
        let out = cmd(&td)
            .env("KRONLOOP_RUN_ID", "run-1")
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(64), "{args:?}: {}", text(&out).1);
        assert!(
            text(&out).1.contains("refused inside a run"),
            "{args:?}: {}",
            text(&out).1
        );
    }
    assert_eq!(ok(&td, &["job", "get", "plain"]), before);
    assert_eq!(ok(&td, &["kronbot", "list"]), bots);
    assert_eq!(ok(&td, &["job", "list"]).as_array().map(Vec::len), Some(1));
}

#[test]
fn kronbot_update_of_tools_runtime_cwd_secrets_refused_inside_run() {
    let td = tempfile::tempdir().unwrap();
    layout1_bot(&td);
    let before = ok(&td, &["kronbot", "show", "bot"]);
    let cwd = td.path().to_string_lossy().into_owned();
    for args in [
        vec!["kronbot", "update", "bot", "--tools", "Bash"],
        vec!["kronbot", "update", "bot", "--secrets", "KEY"],
        vec!["kronbot", "update", "bot", "--cwd", cwd.as_str()],
        vec!["kronbot", "update", "bot", "--runtime", "codex"],
    ] {
        let out = cmd(&td)
            .env("KRONLOOP_RUN_ID", "run-1")
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(64), "{args:?}: {}", text(&out).1);
        assert!(
            text(&out).1.contains("from inside a run"),
            "{args:?}: {}",
            text(&out).1
        );
    }
    assert_eq!(ok(&td, &["kronbot", "show", "bot"]), before);
}

/// The bot's stored trust policy, read through the core.
fn trust_policy(td: &TempDir, bot: &str) -> kronloop_core::memory::trust::TrustPolicy {
    core(td, async |repo, _| {
        repo.memory_settings(bot).await.unwrap().trust_policy
    })
}

/// `(context_kind, detail)` of every `kronbot_update` audit row, oldest first.
fn kronbot_update_rows(td: &TempDir) -> Vec<(String, Value)> {
    let conn = rusqlite::Connection::open(td.path().join("kronloop.db")).unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT context_kind, detail FROM audit_log WHERE action = 'kronbot_update' ORDER BY id",
        )
        .unwrap();
    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .unwrap()
        .map(|r| {
            let (kind, detail) = r.unwrap();
            (kind, serde_json::from_str(&detail).unwrap())
        })
        .collect()
}

#[test]
fn kronbot_update_trust_policy_strict_round_trips() {
    use kronloop_core::memory::trust::TrustPolicy;
    let td = tempfile::tempdir().unwrap();
    let bot = layout1_bot(&td);
    assert_eq!(trust_policy(&td, &bot), TrustPolicy::Standard);

    ok(
        &td,
        &["kronbot", "update", "bot", "--trust-policy", "strict"],
    );
    assert_eq!(trust_policy(&td, &bot), TrustPolicy::Strict);
    let rows = kronbot_update_rows(&td);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].0, "cli");
    assert_eq!(rows[0].1["kronbot_id"], bot.as_str());
    assert_eq!(rows[0].1["extra"]["fields"], json!(["memory_trust_policy"]));

    // The same value again changes nothing and writes no row.
    ok(
        &td,
        &["kronbot", "update", "bot", "--trust-policy", "strict"],
    );
    assert_eq!(kronbot_update_rows(&td).len(), 1);

    ok(
        &td,
        &["kronbot", "update", "bot", "--trust-policy", "standard"],
    );
    assert_eq!(trust_policy(&td, &bot), TrustPolicy::Standard);
    assert_eq!(kronbot_update_rows(&td).len(), 2);

    refused(
        &td,
        &["kronbot", "update", "bot", "--trust-policy", "loose"],
    );
    assert_eq!(trust_policy(&td, &bot), TrustPolicy::Standard);
}

#[test]
fn kronbot_update_trust_policy_refused_in_run() {
    use kronloop_core::memory::trust::TrustPolicy;
    let td = tempfile::tempdir().unwrap();
    let bot = layout1_bot(&td);
    let out = cmd(&td)
        .env("KRONLOOP_RUN_ID", "run-1")
        .args(["kronbot", "update", "bot", "--trust-policy", "strict"])
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out).0);
    assert!(text(&out).1.contains("inside a run"), "{}", text(&out).1);
    assert_eq!(trust_policy(&td, &bot), TrustPolicy::Standard);
    assert!(kronbot_update_rows(&td).is_empty());
}
