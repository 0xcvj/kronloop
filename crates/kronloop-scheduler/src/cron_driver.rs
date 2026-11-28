use crate::driver::{CommandRunner, InstalledEntry, SchedulerDriver};
use anyhow::{bail, Context, Result};
use kronloop_core::job::Job;
use std::path::Path;

pub struct CronDriver<R: CommandRunner> {
    runner: R,
}

impl<R: CommandRunner> CronDriver<R> {
    pub fn new(runner: R) -> Self {
        Self { runner }
    }

    fn read_crontab(&self) -> Result<String> {
        let out = self.runner.run("crontab", &["-l"], None)?;
        if out.code == 0 {
            Ok(out.stdout)
        } else if out.stderr.contains("no crontab")
            || (out.code == 1 && out.stdout.is_empty() && out.stderr.is_empty())
        {
            Ok(String::new())
        } else {
            bail!("crontab -l failed (code {}): {}", out.code, out.stderr);
        }
    }

    fn write_crontab(&self, contents: &str) -> Result<()> {
        let out = self.runner.run("crontab", &["-"], Some(contents))?;
        if out.code != 0 {
            bail!("crontab - failed (code {}): {}", out.code, out.stderr);
        }
        Ok(())
    }
}

fn begin_marker(uuid: &str) -> String {
    format!("# BEGIN relay: {uuid}")
}
fn end_marker(uuid: &str) -> String {
    format!("# END relay: {uuid}")
}

fn strip_block(ct: &str, uuid: &str) -> String {
    let begin = begin_marker(uuid);
    let end = end_marker(uuid);
    let mut out = String::with_capacity(ct.len());
    let mut in_block = false;
    for line in ct.lines() {
        if line.trim() == begin {
            in_block = true;
            continue;
        }
        if line.trim() == end {
            in_block = false;
            continue;
        }
        if !in_block {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn build_block(job: &Job, runner_path: &Path) -> String {
    format!(
        "{begin}\n# Kronloop job: {name}\n{cron} KRONLOOP_RUN_TRIGGER=scheduled {runner} {name}\n{end}\n",
        begin = begin_marker(&job.id),
        end = end_marker(&job.id),
        name = job.name,
        cron = job.cron,
        runner = cron_command_path(runner_path),
    )
}

/// The runner path as one shell word on the crontab line: single-quoted when
/// it holds anything but plain path characters, and `%` → `\\%` always (cron
/// turns a bare `%` into a newline). A plain path renders as before.
fn cron_command_path(runner_path: &Path) -> String {
    let raw = runner_path.display().to_string();
    let plain = raw
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-+,:@=%".contains(c));
    let word = if plain {
        raw
    } else {
        format!("'{}'", raw.replace('\'', "'\\''"))
    };
    word.replace('%', "\\%")
}

impl<R: CommandRunner> SchedulerDriver for CronDriver<R> {
    fn install(&self, job: &Job, runner_path: &Path) -> Result<()> {
        let current = self.read_crontab().context("read crontab")?;
        let without = strip_block(&current, &job.id);
        let combined = if without.ends_with('\n') || without.is_empty() {
            format!("{without}{}", build_block(job, runner_path))
        } else {
            format!("{without}\n{}", build_block(job, runner_path))
        };
        self.write_crontab(&combined)
    }

    fn uninstall(&self, job_uuid: &str) -> Result<()> {
        let current = self.read_crontab()?;
        let without = strip_block(&current, job_uuid);
        self.write_crontab(&without)
    }

    fn list(&self) -> Result<Vec<InstalledEntry>> {
        let current = self.read_crontab()?;
        let mut out = vec![];
        let mut iter = current.lines().peekable();
        while let Some(line) = iter.next() {
            if let Some(rest) = line.trim().strip_prefix("# BEGIN relay: ") {
                let uuid = rest.trim().to_string();
                let mut name = String::new();
                let mut cron = String::new();
                for next in iter.by_ref() {
                    let t = next.trim();
                    if t == format!("# END relay: {uuid}") {
                        break;
                    }
                    if let Some(rest) = t.strip_prefix("# Kronloop job: ") {
                        name = rest.to_string();
                    } else if !t.starts_with('#') && !t.is_empty() {
                        let toks: Vec<&str> = t.split_whitespace().take(5).collect();
                        if toks.len() == 5 {
                            cron = toks.join(" ");
                        }
                    }
                }
                out.push(InstalledEntry {
                    job_uuid: uuid,
                    name,
                    cron,
                });
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::CmdOutput;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct MockRunner {
        crontab: Arc<Mutex<Option<String>>>,
        #[allow(clippy::type_complexity)]
        calls: Arc<Mutex<Vec<(String, Vec<String>, Option<String>)>>>,
    }

    impl CommandRunner for MockRunner {
        fn run(&self, program: &str, args: &[&str], stdin: Option<&str>) -> Result<CmdOutput> {
            let _ = HashMap::<(), ()>::new();
            self.calls.lock().unwrap().push((
                program.into(),
                args.iter().map(|s| s.to_string()).collect(),
                stdin.map(|s| s.to_string()),
            ));
            let mut ct = self.crontab.lock().unwrap();
            match (program, args) {
                ("crontab", ["-l"]) => Ok(CmdOutput {
                    stdout: ct.clone().unwrap_or_default(),
                    stderr: if ct.is_none() {
                        "no crontab for test\n".into()
                    } else {
                        String::new()
                    },
                    code: if ct.is_none() { 1 } else { 0 },
                }),
                ("crontab", ["-"]) => {
                    *ct = Some(stdin.unwrap_or("").to_string());
                    Ok(CmdOutput {
                        stdout: String::new(),
                        stderr: String::new(),
                        code: 0,
                    })
                }
                _ => Ok(CmdOutput {
                    stdout: String::new(),
                    stderr: String::new(),
                    code: 1,
                }),
            }
        }
    }

    fn sample_job(id: &str, name: &str, cron: &str) -> Job {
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
    fn runner_path_with_space_and_percent_is_quoted_and_escaped() {
        let job = sample_job("abc-123", "nightly", "0 3 * * *");
        let block = build_block(&job, Path::new("/home/a b/50%/kronloop-run"));
        assert!(
            block.contains(
                "0 3 * * * KRONLOOP_RUN_TRIGGER=scheduled '/home/a b/50\\%/kronloop-run' nightly\n"
            ),
            "{block}"
        );
        let block = build_block(&job, Path::new("/opt/it's/kronloop-run"));
        assert!(
            block.contains("scheduled '/opt/it'\\''s/kronloop-run' nightly"),
            "{block}"
        );
    }

    #[test]
    fn install_writes_expected_block() {
        let runner = MockRunner::default();
        let calls = runner.calls.clone();
        let ct = runner.crontab.clone();
        let driver = CronDriver::new(runner);

        let job = sample_job("abc-123", "nightly", "0 3 * * *");
        driver
            .install(&job, Path::new("/usr/local/bin/kronloop-run"))
            .unwrap();

        let written = ct.lock().unwrap().clone().unwrap();
        assert!(written.contains("# BEGIN relay: abc-123"));
        assert!(written.contains(
            "0 3 * * * KRONLOOP_RUN_TRIGGER=scheduled /usr/local/bin/kronloop-run nightly"
        ));
        assert!(written.contains("# END relay: abc-123"));

        let c = calls.lock().unwrap();
        assert_eq!(c.len(), 2);
    }

    #[test]
    fn install_is_idempotent() {
        let runner = MockRunner::default();
        let ct = runner.crontab.clone();
        let driver = CronDriver::new(runner);

        let job = sample_job("abc-123", "nightly", "0 3 * * *");
        driver
            .install(&job, Path::new("/usr/local/bin/kronloop-run"))
            .unwrap();
        driver
            .install(&job, Path::new("/usr/local/bin/kronloop-run"))
            .unwrap();

        let written = ct.lock().unwrap().clone().unwrap();
        assert_eq!(written.matches("# BEGIN relay: abc-123").count(), 1);
    }

    #[test]
    fn list_parses_installed_entries() {
        let runner = MockRunner::default();
        *runner.crontab.lock().unwrap() = Some(
            "# user's own job\n0 0 * * * /home/me/backup.sh\n\
             # BEGIN relay: abc-123\n\
             # Kronloop job: nightly\n\
             0 3 * * * /usr/local/bin/kronloop-run nightly\n\
             # END relay: abc-123\n"
                .to_string(),
        );
        let driver = CronDriver::new(runner);
        let entries = driver.list().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].job_uuid, "abc-123");
        assert_eq!(entries[0].name, "nightly");
        assert_eq!(entries[0].cron, "0 3 * * *");
    }

    #[test]
    fn uninstall_preserves_user_entries() {
        let runner = MockRunner::default();
        let ct = runner.crontab.clone();
        *ct.lock().unwrap() = Some(
            "0 0 * * * /home/me/backup.sh\n\
             # BEGIN relay: abc-123\n\
             0 3 * * * /usr/local/bin/kronloop-run nightly\n\
             # END relay: abc-123\n"
                .to_string(),
        );
        let driver = CronDriver::new(runner);
        driver.uninstall("abc-123").unwrap();
        let written = ct.lock().unwrap().clone().unwrap();
        assert!(written.contains("/home/me/backup.sh"));
        assert!(!written.contains("relay: abc-123"));
    }
}
