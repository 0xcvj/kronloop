//! Native OS scheduler drivers.

pub mod driver;

pub use driver::{CmdOutput, CommandRunner, InstalledEntry, RealCommandRunner, SchedulerDriver};

#[cfg(test)]
mod tests {
    #[test]
    fn smoke() {}
}
