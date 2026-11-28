//! Exercises the real `crontab` command. Linux only.

#![cfg(target_os = "linux")]

use kronloop_core::job::Job;
use kronloop_scheduler::{CronDriver, RealCommandRunner, SchedulerDriver};
use std::path::Path;

fn sample(id: &str, name: &str) -> Job {
    Job {
        kind: kronloop_core::job::JobKind::User,
        memory_access: kronloop_core::job::MemoryAccess::Write,
        env_mode: kronloop_core::job::EnvMode::Inherit,
        id: id.into(),
        name: name.into(),
        cron: "*/5 * * * *".into(),
        prompt_path: "/p".into(),
        enabled: true,
        run_once: false,
        runtime: None,
        model: None,
        cwd: None,
        allowed_tools: None,
        mcp: None,
        env: None,
        timeout_sec: 60,
        dangerously_skip_permissions: false,
        post_run_hook: None,
        secret_keys: vec![],
        kronbot_id: None,
        deleted_at: None,
        created_at: 0,
        updated_at: 0,
        ask_first: false,
        boxed: false,
        box_folders: vec![],
    }
}

#[test]
fn install_list_uninstall_roundtrip() {
    if std::process::Command::new("crontab")
        .arg("-l")
        .output()
        .is_err()
    {
        eprintln!("skipping: no crontab on PATH");
        return;
    }
    let driver = CronDriver::new(RealCommandRunner);
    let job = sample("relay-test-abc", "relay-test-job");
    driver.install(&job, Path::new("/bin/true")).unwrap();
    let entries = driver.list().unwrap();
    assert!(entries.iter().any(|e| e.job_uuid == "relay-test-abc"));
    driver.uninstall("relay-test-abc").unwrap();
    let after = driver.list().unwrap();
    assert!(after.iter().all(|e| e.job_uuid != "relay-test-abc"));
}
