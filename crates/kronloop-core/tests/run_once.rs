use kronloop_core::db::Repo;
use kronloop_core::job::NewJob;
use kronloop_core::paths::Dirs;
use tempfile::tempdir;

#[tokio::test]
async fn run_once_field_round_trips() {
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
        name: "one-shot".into(),
        cron: "20 16 30 5 *".into(),
        prompt_body: "echo hi".into(),
        enabled: true,
        run_once: true,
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
    assert!(job.run_once, "run_once should round-trip true");

    let fetched = repo.get_job(&job.id).await.unwrap();
    assert!(fetched.run_once);
}
