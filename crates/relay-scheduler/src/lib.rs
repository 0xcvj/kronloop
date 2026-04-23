//! Native OS scheduler drivers.

pub mod driver;
pub mod cron_driver;
pub mod factory;

pub use driver::{CmdOutput, CommandRunner, InstalledEntry, RealCommandRunner, SchedulerDriver};
pub use cron_driver::CronDriver;
pub use factory::default_driver;

#[cfg(test)]
mod tests {
    #[test]
    fn smoke() {}
}
