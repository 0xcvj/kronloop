use crate::driver::{CommandRunner, InstalledEntry, SchedulerDriver};
use anyhow::{bail, Result};
use kronloop_core::job::Job;
use std::path::Path;

pub struct TaskSchedulerDriver<R: CommandRunner> {
    runner: R,
}

impl<R: CommandRunner> TaskSchedulerDriver<R> {
    pub fn new(runner: R) -> Self {
        Self { runner }
    }
}

fn task_name(uuid: &str) -> String {
    format!("Kronloop\\{uuid}")
}

/// Turn `minute hour dom mon dow` into `schtasks` triggers. We support:
/// - daily:   `M H * * *`   -> /SC DAILY /ST H:M
/// - weekly:  `M H * * D`   -> /SC WEEKLY /D <Mon|...> /ST H:M
/// - hourly:  `M * * * *`   -> /SC HOURLY /MO 1 /ST 00:M
/// - monthly: `M H D * *`   -> /SC MONTHLY /D <day> /ST H:M
/// - yearly:  `M H D N *`   -> /SC MONTHLY /D <day> /M <JAN|...> /ST H:M
///
/// Anything else falls through to /SC MINUTE /MO 1 as a safety net (and we log).
fn cron_to_schtasks_args(cron: &str) -> Vec<String> {
    let parts: Vec<&str> = cron.split_whitespace().collect();
    if parts.len() != 5 {
        return vec!["/SC".into(), "MINUTE".into(), "/MO".into(), "1".into()];
    }
    let (min, hr, dom, mon, dow) = (parts[0], parts[1], parts[2], parts[3], parts[4]);
    let is_num = |s: &str| s.parse::<u32>().is_ok();
    let hhmm = |h: &str, m: &str| {
        format!(
            "{:0>2}:{:0>2}",
            h.parse::<u32>().unwrap(),
            m.parse::<u32>().unwrap()
        )
    };
    if is_num(min) && is_num(hr) && dom == "*" && mon == "*" && dow == "*" {
        return vec!["/SC".into(), "DAILY".into(), "/ST".into(), hhmm(hr, min)];
    }
    if is_num(min) && is_num(hr) && dom == "*" && mon == "*" && is_num(dow) {
        const DAYS: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
        let d = dow.parse::<usize>().unwrap_or(1).min(6);
        return vec![
            "/SC".into(),
            "WEEKLY".into(),
            "/D".into(),
            DAYS[d].into(),
            "/ST".into(),
            hhmm(hr, min),
        ];
    }
    if is_num(min) && hr == "*" && dom == "*" && mon == "*" && dow == "*" {
        return vec![
            "/SC".into(),
            "HOURLY".into(),
            "/MO".into(),
            "1".into(),
            "/ST".into(),
            format!("00:{:0>2}", min.parse::<u32>().unwrap()),
        ];
    }
    // Yearly: specific day-of-month and month.
    if is_num(min) && is_num(hr) && is_num(dom) && is_num(mon) && dow == "*" {
        const MONTHS: [&str; 12] = [
            "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
        ];
        let m_idx = mon.parse::<usize>().unwrap_or(1).clamp(1, 12) - 1;
        return vec![
            "/SC".into(),
            "MONTHLY".into(),
            "/D".into(),
            dom.parse::<u32>().unwrap().to_string(),
            "/M".into(),
            MONTHS[m_idx].into(),
            "/ST".into(),
            hhmm(hr, min),
        ];
    }
    // Monthly: specific day-of-month, any month.
    if is_num(min) && is_num(hr) && is_num(dom) && mon == "*" && dow == "*" {
        return vec![
            "/SC".into(),
            "MONTHLY".into(),
            "/D".into(),
            dom.parse::<u32>().unwrap().to_string(),
            "/ST".into(),
            hhmm(hr, min),
        ];
    }
    vec!["/SC".into(), "MINUTE".into(), "/MO".into(), "1".into()]
}

impl<R: CommandRunner> SchedulerDriver for TaskSchedulerDriver<R> {
    fn install(&self, job: &Job, runner_path: &Path) -> Result<()> {
        let name = task_name(&job.id);
        // Delete existing (idempotent).
        let _ = self
            .runner
            .run("schtasks.exe", &["/Delete", "/TN", &name, "/F"], None);

        let mut args: Vec<String> = vec![
            "/Create".into(),
            "/F".into(),
            "/TN".into(),
            name.clone(),
            "/TR".into(),
            format!("\"{}\" \"{}\"", runner_path.display(), job.name),
        ];
        args.extend(cron_to_schtasks_args(&job.cron));
        let args_ref: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let out = self.runner.run("schtasks.exe", &args_ref, None)?;
        if out.code != 0 {
            bail!("schtasks /Create failed: {}", out.stderr);
        }
        Ok(())
    }

    fn uninstall(&self, job_uuid: &str) -> Result<()> {
        let name = task_name(job_uuid);
        let out = self
            .runner
            .run("schtasks.exe", &["/Delete", "/TN", &name, "/F"], None)?;
        // Non-zero is okay if task already missing.
        let _ = out;
        Ok(())
    }

    fn list(&self) -> Result<Vec<InstalledEntry>> {
        let out = self.runner.run(
            "schtasks.exe",
            &["/Query", "/FO", "CSV", "/V", "/TN", "Kronloop\\"],
            None,
        )?;
        let mut entries = vec![];
        for line in out.stdout.lines().skip(1) {
            // Column 0 is TaskName, e.g. `\Relay\abc-123`
            let cols: Vec<&str> = line.split("\",\"").map(|s| s.trim_matches('"')).collect();
            if let Some(tn) = cols.first() {
                if let Some(uuid) = tn.strip_prefix("\\Kronloop\\") {
                    entries.push(InstalledEntry {
                        job_uuid: uuid.to_string(),
                        name: String::new(),
                        cron: String::new(),
                    });
                }
            }
        }
        Ok(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::CmdOutput;
    use std::sync::{Arc, Mutex};

    struct MockRunner {
        calls: Arc<Mutex<Vec<Vec<String>>>>,
        query_out: String,
    }
    impl CommandRunner for MockRunner {
        fn run(&self, program: &str, args: &[&str], _stdin: Option<&str>) -> Result<CmdOutput> {
            let mut all = vec![program.to_string()];
            all.extend(args.iter().map(|s| s.to_string()));
            self.calls.lock().unwrap().push(all.clone());
            let stdout = if all.iter().any(|s| s == "/Query") {
                self.query_out.clone()
            } else {
                String::new()
            };
            Ok(CmdOutput {
                stdout,
                stderr: String::new(),
                code: 0,
            })
        }
    }

    fn sample(id: &str, name: &str, cron: &str) -> Job {
        Job {
            kind: kronloop_core::job::JobKind::User,
            memory_access: kronloop_core::job::MemoryAccess::Write,
            env_mode: kronloop_core::job::EnvMode::Inherit,
            id: id.into(),
            name: name.into(),
            cron: cron.into(),
            prompt_path: "/p".into(),
            enabled: true,
            run_once: false,
            runtime: None,
            model: None,
            cwd: None,
            allowed_tools: None,
            mcp: None,
            env: None,
            timeout_sec: 60,
            dangerously_skip_permissions: false,
            post_run_hook: None,
            secret_keys: vec![],
            kronbot_id: None,
            deleted_at: None,
            created_at: 0,
            updated_at: 0,
            ask_first: false,
            boxed: false,
            box_folders: vec![],
        }
    }

    #[test]
    fn daily_cron_becomes_sc_daily() {
        let a = cron_to_schtasks_args("30 9 * * *");
        assert_eq!(a, vec!["/SC", "DAILY", "/ST", "09:30"]);
    }

    #[test]
    fn weekly_cron_becomes_sc_weekly_mon() {
        let a = cron_to_schtasks_args("0 9 * * 1");
        assert_eq!(a, vec!["/SC", "WEEKLY", "/D", "MON", "/ST", "09:00"]);
    }

    #[test]
    fn monthly_cron_becomes_sc_monthly() {
        let a = cron_to_schtasks_args("0 9 15 * *");
        assert_eq!(a, vec!["/SC", "MONTHLY", "/D", "15", "/ST", "09:00"]);
    }

    #[test]
    fn yearly_cron_becomes_sc_monthly_with_month() {
        let a = cron_to_schtasks_args("0 9 1 1 *");
        assert_eq!(
            a,
            vec!["/SC", "MONTHLY", "/D", "1", "/M", "JAN", "/ST", "09:00"]
        );
    }

    #[test]
    fn yearly_cron_july_maps_to_jul() {
        let a = cron_to_schtasks_args("30 14 4 7 *");
        assert_eq!(
            a,
            vec!["/SC", "MONTHLY", "/D", "4", "/M", "JUL", "/ST", "14:30"]
        );
    }

    #[test]
    fn install_deletes_then_creates() {
        let calls = Arc::new(Mutex::new(vec![]));
        let driver = TaskSchedulerDriver::new(MockRunner {
            calls: calls.clone(),
            query_out: String::new(),
        });
        let job = sample("abc-123", "nightly", "30 9 * * *");
        driver
            .install(&job, Path::new("C:/tools/kronloop-run.exe"))
            .unwrap();
        let c = calls.lock().unwrap();
        assert!(c[0].contains(&"/Delete".to_string()));
        assert!(c[1].contains(&"/Create".to_string()));
        assert!(c[1].iter().any(|s| s.contains("Kronloop\\abc-123")));
    }

    #[test]
    fn list_parses_query_csv() {
        let csv = "\"TaskName\",\"Next Run Time\",\"Status\"\r\n\"\\Kronloop\\abc-123\",\"N/A\",\"Ready\"\r\n";
        let driver = TaskSchedulerDriver::new(MockRunner {
            calls: Arc::new(Mutex::new(vec![])),
            query_out: csv.into(),
        });
        let e = driver.list().unwrap();
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].job_uuid, "abc-123");
    }
}
