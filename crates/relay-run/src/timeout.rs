use std::time::Duration;
use tokio::process::Child;
use tokio::time::{sleep, timeout};

/// Send SIGTERM, wait up to `grace`, then SIGKILL.
pub async fn terminate_then_kill(child: &mut Child, grace: Duration) {
    #[cfg(unix)]
    {
        if let Some(pid) = child.id() {
            use nix::sys::signal::{kill, Signal};
            use nix::unistd::Pid;
            let _ = kill(Pid::from_raw(pid as i32), Signal::SIGTERM);
        }
    }
    if timeout(grace, child.wait()).await.is_err() {
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
    sleep(Duration::from_millis(10)).await;
}
