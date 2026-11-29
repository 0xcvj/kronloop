//! `kronloopctl export` / `import` between two temp machines (each its own
//! data dir, home and fake scheduler). Secrets live in the debug-only
//! stand-in keyring file, never the real keyring.
#![cfg(all(unix, debug_assertions))]

mod support;

use assert_cmd::Command;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

const SECRET_VALUE: &str = "super-secret-value-123";
const OTHER_VALUE: &str = "other-secret-value-456";

fn data(td: &TempDir) -> PathBuf {
    td.path().join("data")
}

fn ctl(td: &TempDir) -> Command {
    let mut c = Command::cargo_bin("kronloopctl").unwrap();
    support::fake_env(&mut c, td);
    std::fs::create_dir_all(td.path().join("home")).unwrap();
    c.env(
        "KRONLOOP_TEST_KEYRING_FILE",
        td.path().join("fake-keyring.json"),
    )
    .env("KRONLOOP_DATA_DIR", data(td))
    .env("TZ", "Europe/Amsterdam")
    .env_remove("KRONLOOP_RUN_ID")
    .env("KRONLOOP_AGENT", "transfer-test");
    c
}

fn db(td: &TempDir) -> rusqlite::Connection {
    rusqlite::Connection::open(data(td).join("kronloop.db")).unwrap()
}

fn stdout(o: &std::process::Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &std::process::Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn add_job(td: &TempDir, name: &str, prompt: &str, extra: &[&str]) {
    let file = td.path().join(format!("{name}.md"));
    std::fs::write(&file, prompt).unwrap();
    let mut args = vec![
        "job",
        "add",
        "--name",
        name,
        "--cron",
        "0 7 * * *",
        "--prompt-file",
        file.to_str().unwrap(),
    ];
    args.extend_from_slice(extra);
    let o = ctl(td).args(&args).output().unwrap();
    assert!(o.status.success(), "job add: {}", stderr(&o));
}

fn job_json(td: &TempDir, name: &str) -> serde_json::Value {
    let o = ctl(td)
        .args(["--json", "job", "get", name])
        .output()
        .unwrap();
    assert!(o.status.success(), "job get {name}: {}", stderr(&o));
    serde_json::from_slice(&o.stdout).unwrap()
}

fn job_count(td: &TempDir) -> i64 {
    db(td)
        .query_row(
            "SELECT COUNT(*) FROM jobs WHERE deleted_at IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap()
}

fn export(td: &TempDir, file: &Path, extra: &[&str]) -> std::process::Output {
    let mut args = vec!["export", "-o", file.to_str().unwrap()];
    args.extend_from_slice(extra);
    ctl(td).args(&args).output().unwrap()
}

fn import(td: &TempDir, file: &Path, extra: &[&str]) -> std::process::Output {
    let mut args = vec!["import", file.to_str().unwrap()];
    args.extend_from_slice(extra);
    ctl(td).args(&args).output().unwrap()
}

fn set_secret(td: &TempDir, name: &str, value: &str) {
    ctl(td)
        .args(["secret", "set", name])
        .write_stdin(value)
        .assert()
        .success();
}

/// Machine A: a job with a working folder, tools, a model, a secret it
/// lists and env values: one plain, one in its secret list, one named like
/// a known secret.
fn machine_a() -> (TempDir, PathBuf) {
    let a = tempfile::tempdir().unwrap();
    let work = a.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    set_secret(&a, "NTFY_TOPIC", SECRET_VALUE);
    set_secret(&a, "OTHER_KEY", OTHER_VALUE);
    add_job(
        &a,
        "metrics-daily",
        "Summarise the metrics.\nRead /nonexistent/kronloop-test/notes.md first.\n",
        &[
            "--cwd",
            work.to_str().unwrap(),
            "--model",
            "sonnet",
            "--allowed-tool",
            "Read",
            "--secrets",
            "NTFY_TOPIC",
            "--timeout-sec",
            "900",
        ],
    );
    db(&a)
        .execute(
            "UPDATE jobs SET env=?1 WHERE name='metrics-daily'",
            [serde_json::json!({
                "PLAIN": "keep-me",
                "NTFY_TOPIC": SECRET_VALUE,
                "OTHER_KEY": OTHER_VALUE,
            })
            .to_string()],
        )
        .unwrap();
    (a, work)
}

#[test]
fn roundtrip_keeps_fields_and_prompt_drops_secrets_and_arrives_disabled() {
    let (a, _work) = machine_a();
    let file = a.path().join("jobs.json");
    let o = export(&a, &file, &[]);
    assert!(o.status.success(), "export: {}", stderr(&o));
    assert!(
        stderr(&o).contains(
            "dropped 2 secret-named env values from metrics-daily (NTFY_TOPIC, OTHER_KEY)"
        ),
        "{}",
        stderr(&o)
    );
    let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    // No secret value anywhere in the raw file.
    let raw = std::fs::read(&file).unwrap();
    for value in [SECRET_VALUE, OTHER_VALUE] {
        assert!(
            !raw.windows(value.len()).any(|w| w == value.as_bytes()),
            "secret value {value} in the export file"
        );
    }
    let v: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(v["format"], "kronloop-export");
    assert_eq!(v["version"], 1);
    assert_eq!(v["source"]["timezone"], "Europe/Amsterdam");
    assert_eq!(
        v["jobs"][0]["env"],
        serde_json::json!({ "PLAIN": "keep-me" })
    );

    let b = tempfile::tempdir().unwrap();
    let o = import(&b, &file, &[]);
    assert_eq!(o.status.code(), Some(0), "{}{}", stdout(&o), stderr(&o));
    let text = stdout(&o);
    assert!(text.contains("imported metrics-daily (disabled)"), "{text}");
    assert!(
        text.contains("missing secret NTFY_TOPIC: kronloopctl secret set NTFY_TOPIC"),
        "{text}"
    );
    assert!(text.contains("kronloopctl job enable <name>"), "{text}");
    assert!(text.contains("Not copied: ~/.claude"), "{text}");
    assert!(text.contains("paths are not rewritten"), "{text}");

    let ja = job_json(&a, "metrics-daily");
    let jb = job_json(&b, "metrics-daily");
    assert_ne!(ja["id"], jb["id"], "a new id");
    assert_ne!(ja["prompt_path"], jb["prompt_path"]);
    assert_eq!(jb["enabled"], false);
    assert_eq!(ja["enabled"], true);
    assert_eq!(jb["env"], serde_json::json!({ "PLAIN": "keep-me" }));
    for field in [
        "kind",
        "memory_access",
        "env_mode",
        "name",
        "cron",
        "runtime",
        "model",
        "cwd",
        "allowed_tools",
        "mcp",
        "timeout_sec",
        "dangerously_skip_permissions",
        "post_run_hook",
        "secret_keys",
        "run_once",
        "kronbot_id",
        "ask_first",
        "boxed",
        "box_folders",
    ] {
        assert_eq!(ja[field], jb[field], "field {field}");
    }
    let pa = std::fs::read_to_string(ja["prompt_path"].as_str().unwrap()).unwrap();
    let pb = std::fs::read_to_string(jb["prompt_path"].as_str().unwrap()).unwrap();
    assert_eq!(pa, pb);
    // Disabled: no timer was enabled on B.
    assert!(
        !support::systemd_log(&b)
            .iter()
            .any(|l| l.contains("enable --now")),
        "{:?}",
        support::systemd_log(&b)
    );
    // The job add path wrote a CLI-context audit row.
    let ctx: String = db(&b)
        .query_row(
            "SELECT context_kind FROM audit_log WHERE action='job_create'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ctx, "cli");
}

#[test]
fn enable_installs_the_unit_through_the_scheduler() {
    let (a, _work) = machine_a();
    let file = a.path().join("jobs.json");
    assert!(export(&a, &file, &[]).status.success());
    let c = tempfile::tempdir().unwrap();
    let o = import(&c, &file, &["--enable"]);
    assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));
    assert_eq!(job_json(&c, "metrics-daily")["enabled"], true);
    let id = job_json(&c, "metrics-daily")["id"]
        .as_str()
        .unwrap()
        .to_string();
    let log = support::systemd_log(&c);
    assert!(
        log.iter()
            .any(|l| l.contains("enable --now") && l.contains(&id)),
        "{log:?}"
    );
}

#[test]
fn export_refuses_to_overwrite_without_force() {
    let (a, _work) = machine_a();
    let file = a.path().join("jobs.json");
    std::fs::write(&file, "keep").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let o = export(&a, &file, &[]);
    assert_eq!(o.status.code(), Some(64), "{}", stderr(&o));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "keep");
    let o = export(&a, &file, &["--force"]);
    assert!(o.status.success(), "{}", stderr(&o));
    let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[test]
fn a_name_clash_is_skipped_and_exits_1() {
    let (a, _work) = machine_a();
    let file = a.path().join("jobs.json");
    assert!(export(&a, &file, &[]).status.success());
    let b = tempfile::tempdir().unwrap();
    add_job(&b, "metrics-daily", "mine", &["--enabled", "false"]);
    let before = job_json(&b, "metrics-daily");
    let o = import(&b, &file, &[]);
    assert_eq!(o.status.code(), Some(1), "{}", stdout(&o));
    assert!(
        stdout(&o).contains("skipped  metrics-daily: a job with this name already exists here"),
        "{}",
        stdout(&o)
    );
    assert_eq!(job_json(&b, "metrics-daily"), before, "not overwritten");
}

#[test]
fn dry_run_prints_the_checklist_and_changes_nothing() {
    let (a, _work) = machine_a();
    let file = a.path().join("jobs.json");
    assert!(export(&a, &file, &[]).status.success());
    let b = tempfile::tempdir().unwrap();
    let o = import(&b, &file, &["--dry-run"]);
    assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));
    let text = stdout(&o);
    assert!(text.contains("dry run: nothing was changed"), "{text}");
    assert!(
        text.contains("would import metrics-daily (disabled)"),
        "{text}"
    );
    assert!(text.contains("missing secret NTFY_TOPIC"), "{text}");
    assert_eq!(job_count(&b), 0);
    assert!(support::systemd_log(&b).is_empty());
}

#[test]
fn a_missing_reference_is_listed() {
    let (a, _work) = machine_a();
    let file = a.path().join("jobs.json");
    assert!(export(&a, &file, &[]).status.success());
    let b = tempfile::tempdir().unwrap();
    let o = import(&b, &file, &["--dry-run"]);
    let text = stdout(&o);
    // The prompt's path is listed; A's working folder exists on this test
    // machine, so it is not.
    assert!(
        text.contains("path not found here: /nonexistent/kronloop-test/notes.md"),
        "{text}"
    );
    let work = a.path().join("work");
    assert!(
        !text.contains(&format!("path not found here: {}", work.display())),
        "{text}"
    );
    std::fs::remove_dir(&work).unwrap();
    let text = stdout(&import(&b, &file, &["--dry-run"]));
    assert!(
        text.contains(&format!("path not found here: {}", work.display())),
        "{text}"
    );
}

#[test]
fn a_timezone_mismatch_warns() {
    let (a, _work) = machine_a();
    let file = a.path().join("jobs.json");
    assert!(export(&a, &file, &[]).status.success());
    let b = tempfile::tempdir().unwrap();
    let o = ctl(&b)
        .env("TZ", "America/New_York")
        .args(["import", file.to_str().unwrap(), "--dry-run"])
        .output()
        .unwrap();
    let text = stdout(&o);
    assert!(
        text.contains(
            "warning: the jobs were exported in time zone Europe/Amsterdam; this machine uses America/New_York"
        ),
        "{text}"
    );
    // Same zone: no warning.
    let o = import(&b, &file, &["--dry-run"]);
    assert!(!stdout(&o).contains("time zone"), "{}", stdout(&o));
}

#[test]
fn an_unknown_format_or_version_is_refused() {
    let b = tempfile::tempdir().unwrap();
    let file = b.path().join("x.json");
    std::fs::write(&file, r#"{"format":"something-else","version":1}"#).unwrap();
    assert_eq!(import(&b, &file, &[]).status.code(), Some(64));
    std::fs::write(&file, r#"{"format":"kronloop-export","version":99}"#).unwrap();
    assert_eq!(import(&b, &file, &[]).status.code(), Some(64));
}

/// Machine A with a layout 1 Kronbot that has memory, and a job assigned to it.
fn machine_with_bot() -> TempDir {
    let a = tempfile::tempdir().unwrap();
    let instructions = a.path().join("instructions.md");
    std::fs::write(&instructions, "You write posts.").unwrap();
    ctl(&a)
        .args([
            "kronbot",
            "create",
            "--name",
            "Writer Bot",
            "--role",
            "Drafts posts",
            "--instructions-file",
            instructions.to_str().unwrap(),
            "--tools",
            "Read,Write",
            "--trust-policy",
            "strict",
        ])
        .assert()
        .success();
    let memory = a.path().join("memory.md");
    std::fs::write(&memory, "# Memory\n- the owner likes short posts\n").unwrap();
    ctl(&a)
        .args([
            "kronbot",
            "memory",
            "writer-bot",
            "--set-file",
            memory.to_str().unwrap(),
        ])
        .assert()
        .success();
    add_job(
        &a,
        "daily-post",
        "Write today's post.",
        &["--enabled", "false"],
    );
    ctl(&a)
        .args(["job", "update", "daily-post", "--kronbot", "writer-bot"])
        .assert()
        .success();
    a
}

fn revisions(td: &TempDir, slug: &str) -> Vec<serde_json::Value> {
    let o = ctl(td)
        .args(["--json", "kronbot", "memory", slug, "--revisions"])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", stderr(&o));
    serde_json::from_slice(&o.stdout).unwrap()
}

#[test]
fn a_kronbot_with_memory_comes_across_with_one_revision() {
    let a = machine_with_bot();
    let file = a.path().join("jobs.json");
    let o = export(&a, &file, &[]);
    assert!(o.status.success(), "{}", stderr(&o));

    let b = tempfile::tempdir().unwrap();
    let o = import(&b, &file, &[]);
    assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));
    assert!(
        stdout(&o).contains("created  writer-bot (Writer Bot)"),
        "{}",
        stdout(&o)
    );

    let revs = revisions(&b, "writer-bot");
    assert_eq!(revs.len(), 1, "{revs:?}");
    assert_eq!(revs[0]["source"], "manual");
    let shown = ctl(&b)
        .args(["kronbot", "memory", "writer-bot"])
        .output()
        .unwrap();
    assert_eq!(stdout(&shown), "# Memory\n- the owner likes short posts\n");

    let o = ctl(&b)
        .args(["--json", "kronbot", "show", "writer-bot"])
        .output()
        .unwrap();
    let bot: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let bot = if bot.get("kronbot").is_some() {
        bot["kronbot"].clone()
    } else {
        bot
    };
    assert_eq!(bot["instructions"], "You write posts.");
    assert_eq!(bot["role"], "Drafts posts");
    assert_eq!(bot["default_tools"], serde_json::json!(["Read", "Write"]));
    assert_eq!(job_json(&b, "daily-post")["kronbot_id"], bot["id"]);
    let policy: String = db(&b)
        .query_row(
            "SELECT memory_trust_policy FROM kronbots WHERE slug='writer-bot'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(policy, "strict");

    // The "imported from" note sits in an audit row next to the revision.
    let detail: String = db(&b)
        .query_row(
            "SELECT detail FROM audit_log WHERE action='kronbot_import'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let detail: serde_json::Value = serde_json::from_str(&detail).unwrap();
    assert!(detail["extra"]["note"]
        .as_str()
        .unwrap()
        .starts_with("imported from "));
    assert_eq!(detail["extra"]["revision_id"], revs[0]["id"]);
}

#[test]
fn a_renamed_kronbot_gets_a_new_slug_and_its_jobs_follow() {
    let a = machine_with_bot();
    ctl(&a)
        .args(["kronbot", "update", "writer-bot", "--name", "Scribe"])
        .assert()
        .success();
    let file = a.path().join("jobs.json");
    assert!(export(&a, &file, &[]).status.success());
    let b = tempfile::tempdir().unwrap();
    let o = import(&b, &file, &[]);
    assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));
    assert!(
        stdout(&o).contains("its slug was writer-bot in the file, its jobs use scribe"),
        "{}",
        stdout(&o)
    );
    let id: String = db(&b)
        .query_row("SELECT id FROM kronbots WHERE slug='scribe'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(job_json(&b, "daily-post")["kronbot_id"], id.as_str());
}

#[test]
fn a_job_whose_kronbot_is_missing_is_skipped() {
    let a = machine_with_bot();
    let file = a.path().join("jobs.json");
    assert!(export(&a, &file, &[]).status.success());
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    v["kronbots"] = serde_json::json!([]);
    let edited = a.path().join("no-bots.json");
    std::fs::write(&edited, v.to_string()).unwrap();

    let b = tempfile::tempdir().unwrap();
    let o = import(&b, &edited, &[]);
    assert_eq!(o.status.code(), Some(1), "{}", stdout(&o));
    assert!(
        stdout(&o).contains(
            "skipped  daily-post: its Kronbot writer-bot is neither in the file nor on this machine"
        ),
        "{}",
        stdout(&o)
    );
    assert_eq!(job_count(&b), 0);
}

#[test]
fn an_existing_slug_skips_the_kronbot_and_its_jobs() {
    let a = machine_with_bot();
    let file = a.path().join("jobs.json");
    assert!(export(&a, &file, &[]).status.success());
    let b = tempfile::tempdir().unwrap();
    ctl(&b)
        .args(["kronbot", "create", "--name", "Writer Bot"])
        .assert()
        .success();
    let o = import(&b, &file, &[]);
    assert_eq!(o.status.code(), Some(1), "{}", stdout(&o));
    let text = stdout(&o);
    assert!(
        text.contains("skipped  writer-bot: a Kronbot with this slug already exists"),
        "{text}"
    );
    assert!(
        text.contains("skipped  daily-post: its Kronbot writer-bot was not imported"),
        "{text}"
    );
    assert_eq!(job_count(&b), 0);
}

#[test]
fn a_layout2_kronbot_is_refused_with_its_jobs() {
    let a = machine_with_bot();
    add_job(&a, "plain-job", "Plain.", &["--enabled", "false"]);
    ctl(&a)
        .args(["memory", "upgrade", "--bot", "writer-bot"])
        .assert()
        .success();
    let file = a.path().join("jobs.json");
    let o = export(&a, &file, &[]);
    assert_eq!(o.status.code(), Some(1), "{}", stderr(&o));
    assert!(
        stderr(&o).contains(
            "Kronbot writer-bot uses layout 2 memory, and layout 2 Kronbots can't be moved yet; its jobs are left out too: daily-post"
        ),
        "{}",
        stderr(&o)
    );
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(v["kronbots"], serde_json::json!([]));
    let names: Vec<&str> = v["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|j| j["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["plain-job"]);
}
