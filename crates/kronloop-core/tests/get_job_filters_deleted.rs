use kronloop_core::db::Repo;
use kronloop_core::job::NewJob;
use kronloop_core::paths::Dirs;
use tempfile::tempdir;

#[tokio::test]
async fn get_job_excludes_soft_deleted_rows() {
    let td = tempdir().unwrap();
    let dirs = Dirs {
        data: td.path().to_path_buf(),
        prompts: td.path().join("prompts"),
        logs: td.path().join("logs"),
        runs: td.path().join("runs"),
        backups: td.path().join("backups"),
        kronbots: td.path().join("kronbots"),
    };
    dirs.ensure().unwrap();
    let repo = Repo::open_file(&dirs.db_path()).await.unwrap();

    let new = NewJob {
        env_mode: None,
        name: "soft-deleted".into(),
        cron: "0 * * * *".into(),
        prompt_body: "hi".into(),
        enabled: false,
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
        kronbot_id: None,
        runtime: None,
        ask_first: None,
        boxed: None,
        box_folders: None,
    };
    let job = repo.create_job(&dirs, new).await.unwrap();
    let id = job.id.clone();

    // Soft-delete it.
    repo.soft_delete_job(&dirs, &id).await.unwrap();

    // get_job by ID should now return JobNotFound (was: returned the soft-deleted row).
    match repo.get_job(&id).await {
        Err(kronloop_core::errors::CoreError::JobNotFound(_)) => (),
        Err(e) => panic!("expected JobNotFound, got: {:?}", e),
        Ok(j) => panic!("expected JobNotFound, but got job {:?}", j.name),
    }

    // get_job_by_name already filters; double-check.
    assert!(repo
        .get_job_by_name("soft-deleted")
        .await
        .unwrap()
        .is_none());
}
