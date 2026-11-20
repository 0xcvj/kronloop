//! Shared parts of the `kronloopctl memory` commands: the bounded wait on a
//! busy bot lock and small printing helpers.
use crate::memory_ops;
use kronloop_core::CoreResult;
use std::future::Future;
use std::time::Duration;

/// How long a write command waits while a run holds the bot lock.
pub const LOCK_WAIT: Duration = Duration::from_secs(30);
const LOCK_POLL: Duration = Duration::from_millis(250);

/// [`LOCK_WAIT`]; in a debug build `KRONLOOP_BOT_LOCK_WAIT_MS` shortens it
/// for tests (a release build ignores it).
pub fn lock_wait() -> Duration {
    #[cfg(debug_assertions)]
    if let Ok(value) = std::env::var("KRONLOOP_BOT_LOCK_WAIT_MS") {
        if let Ok(ms) = value.parse::<u64>() {
            return Duration::from_millis(ms);
        }
    }
    LOCK_WAIT
}

/// Runs an owner write; while the core method says a run holds the bot lock,
/// tries again every 250 ms until [`lock_wait`] is over, then gives up with
/// that reason. Any other error is returned at once.
pub async fn retry_on_busy<T, F, Fut>(mut f: F) -> anyhow::Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = CoreResult<T>>,
{
    let deadline = tokio::time::Instant::now() + lock_wait();
    loop {
        match f().await {
            Err(e)
                if memory_ops::is_lock_busy(&e) && tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(LOCK_POLL).await;
            }
            other => return other.map_err(Into::into),
        }
    }
}

/// Every `memory` write command starts here: refused inside a run.
pub fn owner_only(what: &str) -> anyhow::Result<()> {
    memory_ops::refuse_here(what).map_err(Into::into)
}

/// Epoch ms as RFC 3339 (UTC, seconds).
pub fn time(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_else(|| ms.to_string())
}

pub fn print_json(v: &serde_json::Value) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string(v)?);
    Ok(())
}

/// After `job add` / `job update`: warn (stderr, exit code unchanged) about
/// fire times of the saved job that overlap another job of the same bot.
pub async fn warn_collisions(rt: &crate::runtime::Runtime, job_id: &str) {
    let now = chrono::Utc::now().timestamp_millis();
    match rt.repo.job_collisions(job_id, now).await {
        Ok(list) => {
            for c in list {
                let other = match rt.repo.get_job(&c.other_job).await {
                    Ok(j) => j.name,
                    Err(_) => c.other_job.clone(),
                };
                eprintln!(
                    "warning: collision: this job and `{other}` run as the same Kronbot and overlap at {} for {} s; the later one waits for the bot or is deferred",
                    time(c.at),
                    c.overlap_sec
                );
            }
        }
        Err(e) => eprintln!("warning: could not check for collisions: {e}"),
    }
}
