//! The per-job run lock lives in `kronloop_core::lock` (shared with the
//! reconcile in the CLI and the app); re-exported here for the runner.
pub use kronloop_core::lock::JobLock;
