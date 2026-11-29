//! `job add/update --permissions` and `--folders` driven as the real binary
//! against a temp data dir with the fake scheduler. No model call anywhere.

use assert_cmd::Command;
use serde_json::Value;
use std::process::Output;
use tempfile::TempDir;

mod support;

fn cmd(td: &TempDir) -> Command {
    let mut c = Command::cargo_bin("kronloopctl").unwrap();
    c.env("KRONLOOP_DATA_DIR", td.path())
        .env_remove("KRONLOOP_RUN_ID");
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
    serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"))
}

/// `job add <name>` (disabled, hourly, working folder `work`) with extra
/// flags. A boxed job needs a working folder outside the data dir.
fn add(td: &TempDir, work: &TempDir, name: &str, extra: &[&str]) -> Output {
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "say hi").unwrap();
    let p = prompt.to_str().unwrap();
    let mut args = vec![
        "job",
        "add",
        "--name",
        name,
        "--cron",
        "0 * * * *",
        "--prompt-file",
        p,
        "--enabled",
        "false",
    ];
    let cwd = s(work);
    args.extend_from_slice(&["--cwd", &cwd]);
    args.extend_from_slice(extra);
    run(td, &args)
}

fn add_ok(td: &TempDir, work: &TempDir, name: &str, extra: &[&str]) {
    let out = add(td, work, name, extra);
    assert!(out.status.success(), "{:?}", text(&out));
}

/// (ask_first, boxed, dangerously_skip_permissions) of a job, from `job get`.
fn flags(td: &TempDir, name: &str) -> (bool, bool, bool) {
    let v = ok(td, &["job", "get", name]);
    (
        v["ask_first"].as_bool().unwrap(),
        v["boxed"].as_bool().unwrap(),
        v["dangerously_skip_permissions"].as_bool().unwrap(),
    )
}

/// The `Permissions:` line of `job get` in text.
fn permissions_line(td: &TempDir, name: &str) -> String {
    let out = run(td, &["job", "get", name]);
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{stdout}\n{stderr}");
    stdout
        .lines()
        .find(|l| l.starts_with("Permissions: "))
        .unwrap_or_else(|| panic!("no Permissions line: {stdout}"))
        .to_string()
}

/// A folder outside the data dir and outside the fake home.
fn folder() -> TempDir {
    tempfile::tempdir().unwrap()
}

fn s(td: &TempDir) -> String {
    std::fs::canonicalize(td.path())
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

#[cfg(not(windows))]
#[test]
fn permissions_boxed_sets_both_flags() {
    let td = tempfile::tempdir().unwrap();
    let work = folder();

    // On Codex it is refused before anything is saved (without Codex built
    // in, Codex itself is refused).
    let refusal = if cfg!(feature = "codex") {
        "Boxed needs Claude Code."
    } else {
        "Codex is not available in this build"
    };
    let out = add(
        &td,
        &work,
        "cx",
        &["--runtime", "codex", "--permissions", "boxed"],
    );
    assert_eq!(out.status.code(), Some(64), "{:?}", text(&out));
    assert!(text(&out).1.contains(refusal), "{:?}", text(&out));
    assert!(ok(&td, &["job", "list"]).as_array().unwrap().is_empty());

    add_ok(&td, &work, "b", &["--permissions", "boxed"]);
    assert_eq!(flags(&td, "b"), (true, true, false));
    assert_eq!(permissions_line(&td, "b"), "Permissions: Boxed, ask first");

    // Update a Tool list job to boxed.
    add_ok(&td, &work, "t", &["--permissions", "tools"]);
    let v = ok(&td, &["job", "update", "t", "--permissions", "boxed"]);
    assert_eq!(
        (v["ask_first"].as_bool(), v["boxed"].as_bool()),
        (Some(true), Some(true))
    );

    // The alias: `--ask-first on` keeps a boxed job boxed.
    let v = ok(&td, &["job", "update", "b", "--ask-first", "on"]);
    assert_eq!(v["boxed"], true);
    assert_eq!(v["ask_first"], true);

    // Switching a boxed job to Codex is refused.
    let out = run(&td, &["job", "update", "b", "--runtime", "codex"]);
    assert_eq!(out.status.code(), Some(64), "{:?}", text(&out));
    if cfg!(not(feature = "codex")) {
        assert!(text(&out).1.contains(refusal), "{:?}", text(&out));
    }
    assert_eq!(flags(&td, "b"), (true, true, false));

    // A local model keeps Boxed: it is still Claude Code.
    let v = ok(
        &td,
        &[
            "job",
            "update",
            "b",
            "--local-provider",
            "ollama",
            "--model",
            "qwen3:4b",
        ],
    );
    assert_eq!(v["runtime"]["local_provider"], "ollama");
    assert_eq!(flags(&td, "b"), (true, true, false));
}

#[cfg(not(windows))]
#[test]
fn permissions_full_clears_boxed() {
    let td = tempfile::tempdir().unwrap();
    let work = folder();
    add_ok(&td, &work, "b", &["--permissions", "boxed"]);
    let v = ok(&td, &["job", "update", "b", "--permissions", "full"]);
    assert_eq!(v["boxed"], false);
    assert_eq!(v["ask_first"], true);
    assert_eq!(flags(&td, "b"), (true, false, false));
    assert_eq!(
        permissions_line(&td, "b"),
        "Permissions: Full access, ask first"
    );

    // The alias on a job that isn't boxed means Full access, ask first.
    add_ok(&td, &work, "t", &["--permissions", "tools"]);
    ok(&td, &["job", "update", "t", "--ask-first", "on"]);
    assert_eq!(flags(&td, "t"), (true, false, false));
    add_ok(&td, &work, "a", &["--ask-first", "on"]);
    assert_eq!(flags(&td, "a"), (true, false, false));

    // --permissions and --ask-first together: the parser refuses (usage, 64).
    let out = run(
        &td,
        &[
            "job",
            "update",
            "b",
            "--permissions",
            "full",
            "--ask-first",
            "on",
        ],
    );
    assert_eq!(out.status.code(), Some(64), "{:?}", text(&out));
    assert!(
        text(&out).1.contains("cannot be used with"),
        "{:?}",
        text(&out)
    );
    assert_eq!(flags(&td, "b"), (true, false, false));
}

#[test]
fn permissions_tools_and_skip() {
    let td = tempfile::tempdir().unwrap();
    let work = folder();
    add_ok(&td, &work, "t", &["--permissions", "tools"]);
    assert_eq!(flags(&td, "t"), (false, false, false));
    assert_eq!(permissions_line(&td, "t"), "Permissions: Tool list");

    add_ok(&td, &work, "s", &["--permissions", "skip"]);
    assert_eq!(flags(&td, "s"), (false, false, true));
    assert_eq!(permissions_line(&td, "s"), "Permissions: Skip all checks");

    // From skip back to the tool list turns skip off.
    ok(&td, &["job", "update", "s", "--permissions", "tools"]);
    assert_eq!(flags(&td, "s"), (false, false, false));

    // From full to skip, and `--ask-first off` means the tool list.
    add_ok(&td, &work, "f", &["--permissions", "full"]);
    ok(&td, &["job", "update", "f", "--permissions", "skip"]);
    assert_eq!(flags(&td, "f"), (false, false, true));
    ok(&td, &["job", "update", "f", "--ask-first", "off"]);
    assert_eq!(flags(&td, "f"), (false, false, false));
}

#[cfg(not(windows))]
#[test]
fn folders_validation_message_reaches_cli() {
    let td = tempfile::tempdir().unwrap();
    let work = folder();

    // A relative folder on add: the field error, and nothing saved.
    let out = add(
        &td,
        &work,
        "b",
        &["--permissions", "boxed", "--folders", "rel/dir"],
    );
    assert_eq!(out.status.code(), Some(64), "{:?}", text(&out));
    let (_, stderr) = text(&out);
    assert!(
        stderr.contains("rel/dir: use the full path to the folder."),
        "{stderr}"
    );
    assert!(ok(&td, &["job", "list"]).as_array().unwrap().is_empty());

    // On update: a missing folder, and the job is unchanged.
    add_ok(&td, &work, "b", &["--permissions", "boxed"]);
    let gone = folder();
    let missing = format!("{}/nope", s(&gone));
    let out = run(&td, &["job", "update", "b", "--folders", &missing]);
    assert_eq!(out.status.code(), Some(64), "{:?}", text(&out));
    assert!(
        text(&out).1.contains("that folder doesn't exist."),
        "{:?}",
        text(&out)
    );
    assert_eq!(
        ok(&td, &["job", "get", "b"])["box_folders"],
        serde_json::json!([])
    );

    // The data folder itself is refused too.
    let data = s(&td);
    let out = run(&td, &["job", "update", "b", "--folders", &data]);
    assert_eq!(out.status.code(), Some(64), "{:?}", text(&out));
}

#[cfg(not(windows))]
#[test]
fn folders_none_clears() {
    let td = tempfile::tempdir().unwrap();
    let work = folder();
    let (a, b) = (folder(), folder());
    let list = format!("{},{}", s(&a), s(&b));
    add_ok(
        &td,
        &work,
        "j",
        &["--permissions", "boxed", "--folders", &list],
    );
    assert_eq!(
        ok(&td, &["job", "get", "j"])["box_folders"],
        serde_json::json!([s(&a), s(&b)])
    );

    let v = ok(&td, &["job", "update", "j", "--folders", "none"]);
    assert_eq!(v["box_folders"], serde_json::json!([]));
    assert_eq!(v["boxed"], true);

    let v = ok(&td, &["job", "update", "j", "--folders", &s(&a)]);
    assert_eq!(v["box_folders"], serde_json::json!([s(&a)]));
}

#[cfg(not(windows))]
#[test]
fn job_list_json_has_boxed() {
    let td = tempfile::tempdir().unwrap();
    let work = folder();
    let a = folder();
    add_ok(
        &td,
        &work,
        "b",
        &["--permissions", "boxed", "--folders", &s(&a)],
    );
    add_ok(&td, &work, "t", &["--permissions", "tools"]);
    let list = ok(&td, &["job", "list"]);
    let by_name = |n: &str| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|j| j["name"] == n)
            .unwrap()
            .clone()
    };
    assert_eq!(by_name("b")["boxed"], true);
    assert_eq!(by_name("b")["box_folders"], serde_json::json!([s(&a)]));
    assert_eq!(by_name("t")["boxed"], false);
    assert_eq!(by_name("t")["box_folders"], serde_json::json!([]));
}

#[cfg(not(windows))]
#[test]
fn boxed_job_without_cwd_refused_in_cli() {
    let td = tempfile::tempdir().unwrap();
    let work = folder();
    let prompt = td.path().join("p.md");
    std::fs::write(&prompt, "say hi").unwrap();
    let p = prompt.to_str().unwrap();

    // A plain boxed job with no working folder: the field error, nothing saved.
    let out = run(
        &td,
        &[
            "job",
            "add",
            "--name",
            "b",
            "--cron",
            "0 * * * *",
            "--prompt-file",
            p,
            "--enabled",
            "false",
            "--permissions",
            "boxed",
        ],
    );
    assert_eq!(out.status.code(), Some(64), "{:?}", text(&out));
    assert!(
        text(&out).1.contains("A boxed job needs a working folder."),
        "{:?}",
        text(&out)
    );
    assert!(ok(&td, &["job", "list"]).as_array().unwrap().is_empty());

    // Inside the data dir is refused as a working folder too.
    let inside = td.path().join("w");
    std::fs::create_dir_all(&inside).unwrap();
    let out = run(
        &td,
        &[
            "job",
            "add",
            "--name",
            "b",
            "--cron",
            "0 * * * *",
            "--prompt-file",
            p,
            "--enabled",
            "false",
            "--permissions",
            "boxed",
            "--cwd",
            inside.to_str().unwrap(),
        ],
    );
    assert_eq!(out.status.code(), Some(64), "{:?}", text(&out));
    assert!(ok(&td, &["job", "list"]).as_array().unwrap().is_empty());
    // With a folder outside it, the same job saves.
    let out = add(&td, &work, "b", &["--permissions", "boxed"]);
    assert!(out.status.success(), "{:?}", text(&out));

    // Boxing a plain job that has no working folder is refused on update.
    let out = run(
        &td,
        &[
            "job",
            "add",
            "--name",
            "t",
            "--cron",
            "0 * * * *",
            "--prompt-file",
            p,
            "--enabled",
            "false",
            "--permissions",
            "tools",
        ],
    );
    assert!(out.status.success(), "{:?}", text(&out));
    let out = run(&td, &["job", "update", "t", "--permissions", "boxed"]);
    assert_eq!(out.status.code(), Some(64), "{:?}", text(&out));
    assert!(
        text(&out).1.contains("A boxed job needs a working folder."),
        "{:?}",
        text(&out)
    );
    assert_eq!(ok(&td, &["job", "get", "t"])["boxed"], false);
}
