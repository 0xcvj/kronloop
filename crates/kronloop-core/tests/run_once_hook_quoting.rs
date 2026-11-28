// The run_once post-run-hook script is a bash artifact invoked by relay-run
// (Unix-only) after a job fires. The mechanism is not used on Windows: the
// Task Scheduler driver has no post-run-hook path, and `bash -n` isn't
// available in stock Windows CI runners (WSL is not installed). Gating the
// whole suite to unix keeps the test honest about what it covers.
#![cfg(unix)]

use kronloop_core::db::Repo;
use kronloop_core::job::NewJob;
use kronloop_core::job_install::set_run_once_hook;
use kronloop_core::paths::Dirs;
use std::path::PathBuf;
use tempfile::tempdir;

#[tokio::test]
async fn hook_script_quotes_paths_with_spaces() {
    // tempdir with a space in its parent to trigger the unquoted bug.
    let parent = tempdir().unwrap();
    let data = parent.path().join("My Data Dir");
    std::fs::create_dir_all(&data).unwrap();
    let dirs = Dirs {
        data: data.clone(),
        prompts: data.join("prompts"),
        logs: data.join("logs"),
        runs: data.join("runs"),
        backups: data.join("backups"),
        kronbots: data.join("kronbots"),
    };
    dirs.ensure().unwrap();
    let repo = Repo::open_file(&dirs.db_path()).await.unwrap();

    let new = NewJob {
        env_mode: None,
        name: "quoted".into(),
        cron: "0 * * * *".into(),
        prompt_body: "hi".into(),
        enabled: false,
        run_once: false, // schema doesn't matter for this helper
        model: None,
        cwd: None,
        allowed_tools: None,
        mcp: None,
        env: None,
        timeout_sec: None,
        dangerously_skip_permissions: false,
        post_run_hook: None,
        secret_keys: vec![],
        kronbot_id: None,
        runtime: None,
        ask_first: None,
        boxed: None,
        box_folders: None,
    };
    let job = repo.create_job(&dirs, new).await.unwrap();

    // Simulate a kronloopctl path that also has spaces.
    let exe = parent.path().join("bin space/kronloopctl");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, "#!/bin/sh\necho fake\n").unwrap();

    let updated = set_run_once_hook(&repo, &dirs, &job.id, &exe)
        .await
        .unwrap();
    let hook_path = PathBuf::from(updated.post_run_hook.as_deref().unwrap());
    let script = std::fs::read_to_string(&hook_path).unwrap();

    // The script must shell-parse cleanly. Validate by spawning `bash -n` on it.
    let status = std::process::Command::new("bash")
        .args(["-n", hook_path.to_str().unwrap()])
        .status()
        .expect("bash -n");
    assert!(
        status.success(),
        "generated hook script must parse cleanly under bash -n; script was:\n{}",
        script
    );

    // The paths should be quoted, indicating they can handle spaces.
    // Check that the data dir path contains quoted segments with "My Data Dir"
    assert!(
        script.contains("'") && script.contains("My Data Dir"),
        "data dir path should be shell-quoted; script:\n{}",
        script
    );
    // Check that kronloopctl path is quoted with "bin space"
    assert!(
        script.contains("'") && script.contains("bin space"),
        "kronloopctl path should be shell-quoted; script:\n{}",
        script
    );
}
