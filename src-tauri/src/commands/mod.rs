pub mod ask;
pub mod audit;
pub mod jobs;
pub mod runs;
pub mod runtimes;
pub mod scheduler;
pub mod secrets;
pub mod system;

pub mod kronbots;
pub mod memory;
pub mod memory_notifier;

/// The owner-side memory steps `kronloopctl memory` runs, compiled in here
/// too so the CLI and the desktop cannot drift.
#[path = "../../../crates/kronloopctl/src/memory_ops.rs"]
#[allow(dead_code)]
pub(crate) mod memory_ops;
