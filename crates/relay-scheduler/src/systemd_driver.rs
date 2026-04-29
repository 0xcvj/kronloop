use crate::driver::{CommandRunner, InstalledEntry, SchedulerDriver};
use crate::schedule_translate::{cron_to_oncalendar, slug_for};
use anyhow::{bail, Context, Result};
use relay_core::job::Job;
use std::path::{Path, PathBuf};

pub struct SystemdDriver<R: CommandRunner> {
    runner: R,
    unit_dir: PathBuf,
}

impl<R: CommandRunner> SystemdDriver<R> {
    pub fn new(runner: R, unit_dir: PathBuf) -> Self {
        Self { runner, unit_dir }
    }

    fn unit_basename(&self, job: &Job) -> String {
        format!("relay-{}-{}", slug_for(&job.name), job.id)
    }

    fn service_path(&self, job: &Job) -> PathBuf {
        self.unit_dir.join(format!("{}.service", self.unit_basename(job)))
    }

    fn timer_path(&self, job: &Job) -> PathBuf {
        self.unit_dir.join(format!("{}.timer", self.unit_basename(job)))
    }
}

// Safe to interpolate `job.name` unquoted: schema::check_name in relay-core
// constrains it to [a-zA-Z0-9\-_].
pub(crate) fn render_service(job: &Job, runner_path: &Path) -> String {
    format!(
        "[Unit]\n\
         Description=Relay job: {name}\n\
         After=network-online.target\n\
         \n\
         [Service]\n\
         Type=oneshot\n\
         Environment=RELAY_RUN_TRIGGER=scheduled\n\
         ExecStart={runner} {name}\n\
         PassEnvironment=PATH HOME ANTHROPIC_API_KEY NTFY_TOPIC NOTION_TOKEN\n",
        name = job.name,
        runner = runner_path.display(),
    )
}

// Safe to interpolate `job.name` unquoted: schema::check_name in relay-core
// constrains it to [a-zA-Z0-9\-_].
pub(crate) fn render_timer(job: &Job, oncalendar: &str, unit_basename: &str) -> String {
    format!(
        "# X-Relay-Id: {id}\n\
         # X-Relay-Name: {name}\n\
         # X-Relay-Cron: {cron}\n\
         [Unit]\n\
         Description=Relay timer: {name}\n\
         \n\
         [Timer]\n\
         OnCalendar={oncalendar}\n\
         Persistent=true\n\
         AccuracySec=1min\n\
         Unit={unit_basename}.service\n\
         \n\
         [Install]\n\
         WantedBy=timers.target\n",
        id = job.id,
        name = job.name,
        cron = job.cron,
        oncalendar = oncalendar,
        unit_basename = unit_basename,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(id: &str, name: &str, cron: &str) -> Job {
        Job {
            id: id.into(),
            name: name.into(),
            cron: cron.into(),
            prompt_path: "/p".into(),
            enabled: true,
            model: None,
            cwd: None,
            allowed_tools: None,
            mcp: None,
            env: None,
            timeout_sec: 60,
            dangerously_skip_permissions: false,
            post_run_hook: None,
            deleted_at: None,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn service_contains_exec_and_env() {
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");
        let s = render_service(&job, Path::new("/usr/bin/relay-run"));
        assert!(s.contains("ExecStart=/usr/bin/relay-run metrics-daily"));
        assert!(s.contains("Environment=RELAY_RUN_TRIGGER=scheduled"));
        assert!(s.contains("Description=Relay job: metrics-daily"));
    }

    #[test]
    fn timer_contains_marker_comments_and_oncalendar() {
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");
        let t = render_timer(&job, "*-*-* 06:30:00", "relay-metrics-daily-abc-123");
        assert!(t.contains("# X-Relay-Id: abc-123"));
        assert!(t.contains("# X-Relay-Name: metrics-daily"));
        assert!(t.contains("# X-Relay-Cron: 30 6 * * *"));
        assert!(t.contains("OnCalendar=*-*-* 06:30:00"));
        assert!(t.contains("Persistent=true"));
        assert!(t.contains("Unit=relay-metrics-daily-abc-123.service"));
        assert!(t.contains("[Unit]\n"));
        assert!(t.contains("[Timer]\n"));
        assert!(t.contains("[Install]\n"));
    }
}
