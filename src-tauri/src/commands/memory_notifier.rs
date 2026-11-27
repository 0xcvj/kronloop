//! The owner alert channel for the desktop: read it, set it (`none` or
//! `desktop`) and send a test alert. Same steps as `kronloopctl memory
//! config --notifier` and `memory notify-test` (both use `memory_ops`).

use super::jobs::ApiError;
use super::memory_ops;
use crate::state::AppState;
use kronloop_core::db::Repo;
use kronloop_core::memory::notifier::Notifier;
use kronloop_core::CoreResult;
use serde_json::{json, Value};

type Res<T> = Result<T, ApiError>;

fn api<T>(r: CoreResult<T>) -> Res<T> {
    r.map_err(Into::into)
}

pub(crate) async fn get_notifier(repo: &Repo) -> CoreResult<Value> {
    Ok(json!({ "notifier": memory_ops::notifier_setting(repo).await? }))
}

pub(crate) async fn set_notifier(repo: &Repo, value: &str, in_run: bool) -> CoreResult<Value> {
    let notifier = memory_ops::set_notifier(repo, value, in_run).await?;
    Ok(json!({ "notifier": notifier }))
}

pub(crate) async fn notify_test(
    repo: &Repo,
    make: impl Fn(&str) -> Box<dyn Notifier>,
) -> CoreResult<Value> {
    let notifier = memory_ops::notify_test_via(repo, make).await?;
    Ok(json!({ "sent": true, "notifier": notifier }))
}

#[tauri::command]
pub async fn memory_get_notifier(state: tauri::State<'_, AppState>) -> Res<Value> {
    api(get_notifier(&state.repo).await)
}

#[tauri::command]
pub async fn memory_set_notifier(
    state: tauri::State<'_, AppState>,
    notifier: String,
) -> Res<Value> {
    api(set_notifier(&state.repo, &notifier, kronloop_core::env_mode::in_run()).await)
}

#[tauri::command]
pub async fn memory_notify_test(state: tauri::State<'_, AppState>) -> Res<Value> {
    api(notify_test(&state.repo, |channel| {
        kronloop_core::memory::notifier::notifier_from_settings(Some(channel))
    })
    .await)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kronloop_core::memory::notifier::DesktopNotifier;

    struct Fx {
        root: std::path::PathBuf,
        repo: Repo,
    }
    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    async fn fx() -> Fx {
        let root = std::env::temp_dir().join(format!("kronloop-notify-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let repo = Repo::open_file(&root.join("kronloop.db")).await.unwrap();
        Fx { root, repo }
    }

    /// A fake `notify-send` in `dir` that writes its args, one a line, to
    /// `args.txt` and exits with `exit`.
    #[cfg(unix)]
    fn fake_tool(dir: &std::path::Path, exit: i32) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let out = dir.join("args.txt");
        let tool = dir.join("notify-send");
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

    #[tokio::test]
    async fn memory_set_notifier_stores_desktop_and_none() {
        let f = fx().await;
        assert_eq!(get_notifier(&f.repo).await.unwrap()["notifier"], "none");
        let v = set_notifier(&f.repo, "desktop", false).await.unwrap();
        assert_eq!(v["notifier"], "desktop");
        assert_eq!(get_notifier(&f.repo).await.unwrap()["notifier"], "desktop");
        let v = set_notifier(&f.repo, "none", false).await.unwrap();
        assert_eq!(v["notifier"], "none");
    }

    #[tokio::test]
    async fn memory_set_notifier_refuses_unknown_and_inside_a_run() {
        let f = fx().await;
        let err = set_notifier(&f.repo, "telegram", false)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("unknown notifier `telegram`"), "{err}");
        let err = set_notifier(&f.repo, "desktop", true)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("refused inside a run"), "{err}");
        assert_eq!(get_notifier(&f.repo).await.unwrap()["notifier"], "none");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn memory_notify_test_sends_through_desktop() {
        let f = fx().await;
        let out = fake_tool(&f.root, 0);
        set_notifier(&f.repo, "desktop", false).await.unwrap();
        let root = f.root.clone();
        let v = notify_test(&f.repo, move |_| {
            Box::new(DesktopNotifier::with_path(root.clone()))
        })
        .await
        .unwrap();
        assert_eq!(v, json!({"sent": true, "notifier": "desktop"}));
        let args = std::fs::read_to_string(out).unwrap();
        assert!(args.contains("Kronloop\n--\nAlert\n"), "{args}");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn memory_notify_test_refused_when_off_and_reports_tool_failure() {
        let f = fx().await;
        let root = f.root.clone();
        let make = move |_: &str| -> Box<dyn Notifier> {
            Box::new(DesktopNotifier::with_path(root.clone()))
        };
        let err = notify_test(&f.repo, &make).await.unwrap_err().to_string();
        assert!(err.contains("alerts are off"), "{err}");
        set_notifier(&f.repo, "desktop", false).await.unwrap();
        let err = notify_test(&f.repo, &make).await.unwrap_err().to_string();
        assert!(err.contains("`notify-send` was not found"), "{err}");
        fake_tool(&f.root, 2);
        let err = notify_test(&f.repo, &make).await.unwrap_err().to_string();
        assert!(
            err.contains("exit 2") && err.contains("no session bus"),
            "{err}"
        );
    }
}
