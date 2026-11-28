//! The runner's modules, shared by the `kronloop-run` binary and its
//! integration tests (the sleep and due-check modes run in-process there).

pub mod ask_hook;
pub mod ask_watch;
pub mod box_probe;
pub mod consolidate;
pub mod due;
pub mod hook;
pub mod lock;
pub mod log_writer;
pub mod memory_run;
pub mod spawn;
pub mod timeout;
