//! Boot catch-up: a persistent timer fires every missed job at once right
//! after boot, often before the network is up (`network-online.target`
//! does nothing in a user manager). When the machine has been up for less
//! than [`JUST_BOOTED`], a run first waits up to [`NET_WAIT`] for the
//! network (a TCP connect to [`PROBE_ADDR`], nothing sent), then for a
//! random 0–[`JITTER_MAX`] delay, so the caught-up jobs don't all start in
//! the same second. A normal run reads `/proc/uptime` and nothing else.
//!
//! The runner calls this while it holds the job lock, so a second fire of
//! the same job during the wait exits "already running" (5).
//!
//! Linux only: other systems skip it. Debug builds never read the real
//! uptime: tests set `KRONLOOP_TEST_UPTIME_S` (and the wait overrides
//! below), so no test waits or touches the network unless it asks to.

use std::time::{Duration, Instant};

pub const JUST_BOOTED: Duration = Duration::from_secs(10 * 60);
pub const NET_WAIT: Duration = Duration::from_secs(120);
pub const JITTER_MAX: Duration = Duration::from_secs(60);
pub const PROBE_ADDR: &str = "api.anthropic.com:443";
/// Between two connect attempts.
const RETRY: Duration = Duration::from_secs(2);
/// One connect attempt.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// The machine's uptime, when this system has one we read.
fn uptime() -> Option<Duration> {
    #[cfg(debug_assertions)]
    {
        std::env::var("KRONLOOP_TEST_UPTIME_S")
            .ok()
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|s| s.is_finite() && *s >= 0.0)
            .map(Duration::from_secs_f64)
    }
    #[cfg(all(not(debug_assertions), target_os = "linux"))]
    {
        let text = std::fs::read_to_string("/proc/uptime").ok()?;
        parse_uptime(&text)
    }
    #[cfg(all(not(debug_assertions), not(target_os = "linux")))]
    {
        None
    }
}

/// The first field of `/proc/uptime` ("12345.67 54321.00").
pub fn parse_uptime(text: &str) -> Option<Duration> {
    let secs: f64 = text.split_whitespace().next()?.parse().ok()?;
    (secs.is_finite() && secs >= 0.0).then(|| Duration::from_secs_f64(secs))
}

/// A debug-only override of a length in milliseconds.
fn debug_ms(_var: &str, default: Duration) -> Duration {
    #[cfg(debug_assertions)]
    if let Some(ms) = std::env::var(_var)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
    {
        return Duration::from_millis(ms);
    }
    default
}

fn probe_addr() -> String {
    #[cfg(debug_assertions)]
    if let Some(addr) = std::env::var("KRONLOOP_BOOT_PROBE_ADDR")
        .ok()
        .filter(|v| !v.trim().is_empty())
    {
        return addr;
    }
    PROBE_ADDR.to_string()
}

/// One attempt: resolve `addr` and connect to any of its addresses.
fn reachable(addr: &str) -> bool {
    use std::net::{TcpStream, ToSocketAddrs};
    match addr.to_socket_addrs() {
        Ok(addrs) => addrs
            .into_iter()
            .any(|a| TcpStream::connect_timeout(&a, CONNECT_TIMEOUT).is_ok()),
        Err(_) => false,
    }
}

/// Waits until `addr` accepts a TCP connection or `limit` has passed.
/// Returns how long it took, or `None` when the network never answered.
async fn wait_for_network(addr: &str, limit: Duration) -> Option<Duration> {
    let started = Instant::now();
    loop {
        let left = limit.saturating_sub(started.elapsed());
        if left.is_zero() {
            return None;
        }
        let target = addr.to_string();
        let attempt = tokio::task::spawn_blocking(move || reachable(&target));
        if let Ok(Ok(true)) = tokio::time::timeout(left, attempt).await {
            return Some(started.elapsed());
        }
        let left = limit.saturating_sub(started.elapsed());
        if left.is_zero() {
            return None;
        }
        tokio::time::sleep(RETRY.min(left)).await;
    }
}

/// A random length from 0 to `max` inclusive (whole milliseconds).
fn jitter(max: Duration) -> Duration {
    let max_ms = max.as_millis() as u64;
    if max_ms == 0 {
        return Duration::ZERO;
    }
    let r = uuid::Uuid::new_v4().as_u128();
    Duration::from_millis((r % (u128::from(max_ms) + 1)) as u64)
}

fn secs(d: Duration) -> String {
    format!("{:.1} s", d.as_secs_f64())
}

/// The boot wait. Returns the lines for the run log (empty: not just
/// booted, nothing waited); each is also logged.
pub async fn after_boot() -> Vec<String> {
    let Some(up) = uptime() else {
        return Vec::new();
    };
    if up >= JUST_BOOTED {
        return Vec::new();
    }
    let limit = debug_ms("KRONLOOP_BOOT_NET_WAIT_MS", NET_WAIT);
    let jitter_max = debug_ms("KRONLOOP_BOOT_JITTER_MAX_MS", JITTER_MAX);
    let addr = probe_addr();
    let mut lines = vec![format!(
        "just booted (up {}): waiting up to {} for the network ({addr})",
        secs(up),
        secs(limit)
    )];
    lines.push(match wait_for_network(&addr, limit).await {
        Some(took) => format!("network reachable after {}", secs(took)),
        None => format!(
            "network not reachable after {}; starting anyway",
            secs(limit)
        ),
    });
    let delay = jitter(jitter_max);
    lines.push(format!(
        "random start delay after boot: {} (0 to {})",
        secs(delay),
        secs(jitter_max)
    ));
    for line in &lines[..2] {
        tracing::info!("{line}");
    }
    tracing::info!("{}", lines[2]);
    tokio::time::sleep(delay).await;
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_uptime() {
        assert_eq!(
            parse_uptime("350.25 1200.00\n"),
            Some(Duration::from_secs_f64(350.25))
        );
        assert_eq!(parse_uptime(""), None);
        assert_eq!(parse_uptime("x 1"), None);
    }

    #[test]
    fn jitter_stays_in_range() {
        assert_eq!(jitter(Duration::ZERO), Duration::ZERO);
        for _ in 0..200 {
            assert!(jitter(Duration::from_millis(50)) <= Duration::from_millis(50));
        }
    }

    #[tokio::test]
    async fn network_wait_finds_a_listener_and_gives_up_on_a_closed_port() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let open = listener.local_addr().unwrap().to_string();
        assert!(wait_for_network(&open, Duration::from_secs(2))
            .await
            .is_some());
        let closed = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().to_string()
        };
        let started = Instant::now();
        assert!(wait_for_network(&closed, Duration::from_millis(200))
            .await
            .is_none());
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
