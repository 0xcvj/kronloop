use relay_core::db::Repo;
use relay_core::job::NewJob;
use relay_core::job_install::{create_job_with_schedule, JobInstaller};
use relay_core::paths::Dirs;
use std::path::Path;
use tempfile::tempdir;

/// Always-failing installer; install() returns Err.
struct FailingDriver;
impl JobInstaller for FailingDriver {
    fn install(&self, _job: &relay_core::job::Job, _runner_path: &Path) -> anyhow::Result<()> {
        anyhow::bail!("simulated install failure")
    }
}

#[tokio::test]
async fn install_failure_rolls_back_db_row() {
    let td = tempdir().unwrap();
    let dirs = Dirs {
        data: td.path().to_path_buf(),
        prompts: td.path().join("prompts"),
        logs: td.path().join("logs"),
        runs: td.path().join("runs"),
        backups: td.path().join("backups"),
    };
    dirs.ensure().unwrap();
    let repo = Repo::open_file(&dirs.db_path()).await.unwrap();

    let new = NewJob {
        name: "rollback-test".into(),
        cron: "0 * * * *".into(),
        prompt_body: "hi".into(),
        enabled: true,
        run_once: false,
        model: None,
        cwd: None,
        allowed_tools: None,
        mcp: None,
        env: None,
        timeout_sec: None,
        dangerously_skip_permissions: false,
        post_run_hook: None,
        secret_keys: vec![],
    };

    let result = create_job_with_schedule(
        &repo,
        &dirs,
        new,
        &FailingDriver,
        Path::new("/nonexistent/relay-run"),
    )
    .await;

    assert!(result.is_err(), "expected install to fail");
    assert!(
        repo.get_job_by_name("rollback-test")
            .await
            .unwrap()
            .is_none(),
        "DB row must be rolled back when install fails"
    );
}
