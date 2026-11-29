//! Map anyhow error chains to POSIX-ish exit codes.
//!
//! - `EX_USAGE` (64): bad args, validation, missing required guard like `--yes`,
//!   or "no fields to update". The caller asked for something we can't do because
//!   the request itself is wrong.
//! - `EX_RUNTIME` (2): everything else — DB error, IO error, scheduler install
//!   failure, job not found at runtime.
//! - `EX_HEALTH_ERROR` (3): `memory health` only — a bot at level Error.
//!
//! The parser's own errors (unknown flag, missing argument) exit 64 too:
//! `main` maps them; `--help` and `--version` exit 0. This module handles
//! errors that bubble up through `anyhow::Result`.

use kronloop_core::CoreError;

pub const EX_USAGE: i32 = 64;
pub const EX_RUNTIME: i32 = 2;
/// `memory health` only: the worst bot is at level Error (or quarantined).
/// Not 2, so a failed `memory health` (2) stays apart from an Error level.
pub const EX_HEALTH_ERROR: i32 = 3;

/// Inspect the error chain for the first concrete kind we recognize and
/// return its exit code. Defaults to `EX_RUNTIME`.
pub fn classify(err: &anyhow::Error) -> i32 {
    // Anything we explicitly tagged as a usage error.
    for cause in err.chain() {
        if let Some(tag) = cause.downcast_ref::<UsageError>() {
            let _ = tag;
            return EX_USAGE;
        }
        if let Some(core) = cause.downcast_ref::<CoreError>() {
            return match core {
                CoreError::Validation { .. } | CoreError::Cron(_) | CoreError::Config(_) => {
                    EX_USAGE
                }
                _ => EX_RUNTIME,
            };
        }
    }
    EX_RUNTIME
}

/// Marker error type for "this was a usage mistake, not a runtime failure".
/// Subcommands use `Err(anyhow::Error::new(UsageError::new("…")))` for
/// guards like missing `--yes` or empty patches.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct UsageError(String);

impl UsageError {
    pub fn new(msg: impl Into<String>) -> Self {
        Self(msg.into())
    }
}
