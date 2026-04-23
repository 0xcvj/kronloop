//! Native OS scheduler drivers.

pub mod driver;
pub mod cron_driver;

pub use driver::{CmdOutput, CommandRunner, InstalledEntry, RealCommandRunner, SchedulerDriver};

#[cfg(test)]
mod tests {
    #[test]
    fn smoke() {}
}
