//! Native OS scheduler drivers.

pub mod cron_driver;
pub mod detached;
pub mod driver;
pub mod factory;
pub mod launchd_driver;
pub mod schedule_translate;
pub mod systemd_driver;
pub mod task_scheduler_driver;

pub use cron_driver::CronDriver;
pub use detached::{start_detached, DriverKind};
pub use driver::{
    CmdOutput, CommandRunner, FailedUnitObservation, InactiveUnitObservation, InstalledEntry,
    RealCommandRunner, ReconcileError, ReconcileReport, RepairedUnit, SchedulerDriver, UnitDrift,
    UntranslatableJob,
};
pub use factory::default_driver;
pub use launchd_driver::LaunchdDriver;
pub use systemd_driver::{parse_systemd_show, SystemdDriver, UnitStatus, SHOW_PROPERTIES};
pub use task_scheduler_driver::TaskSchedulerDriver;

#[cfg(test)]
mod tests {
    #[test]
    fn smoke() {}
}
