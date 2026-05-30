//! Native OS scheduler drivers.

pub mod cron_driver;
pub mod driver;
pub mod factory;
pub mod launchd_driver;
pub mod schedule_translate;
pub mod systemd_driver;
pub mod task_scheduler_driver;

pub use cron_driver::CronDriver;
pub use driver::{CmdOutput, CommandRunner, InstalledEntry, RealCommandRunner, SchedulerDriver};
pub use factory::default_driver;
pub use launchd_driver::LaunchdDriver;
pub use systemd_driver::SystemdDriver;
pub use task_scheduler_driver::TaskSchedulerDriver;

#[cfg(test)]
mod tests {
    #[test]
    fn smoke() {}
}
