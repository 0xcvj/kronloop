use crate::driver::{CommandRunner, InstalledEntry, SchedulerDriver};
use anyhow::{anyhow, bail, Context, Result};
use relay_core::job::Job;
use std::path::{Path, PathBuf};

pub struct LaunchdDriver<R: CommandRunner> {
    runner: R,
    launch_agents_dir: PathBuf,
}

impl<R: CommandRunner> LaunchdDriver<R> {
    pub fn new(runner: R, launch_agents_dir: PathBuf) -> Self {
        Self {
            runner,
            launch_agents_dir,
        }
    }

    fn plist_path(&self, uuid: &str) -> PathBuf {
        self.launch_agents_dir
            .join(format!("app.relay.{uuid}.plist"))
    }
}

fn build_plist(job: &Job, runner_path: &Path) -> plist::Value {
    use plist::Value;
    let parts: Vec<i32> = job
        .cron
        .split_whitespace()
        .filter_map(|s| s.parse::<i32>().ok())
        .collect();
    // 5-field cron: minute hour dom month dow. launchd wants separate keys.
    let (min, hr) = match parts.as_slice() {
        [min, hr, ..] => (Some(*min), Some(*hr)),
        _ => (None, None),
    };
    let mut calendar = plist::Dictionary::new();
    if let Some(m) = min {
        calendar.insert("Minute".into(), Value::Integer(m.into()));
    }
    if let Some(h) = hr {
        calendar.insert("Hour".into(), Value::Integer(h.into()));
    }

    let mut dict = plist::Dictionary::new();
    dict.insert(
        "Label".into(),
        Value::String(format!("app.relay.{}", job.id)),
    );
    dict.insert(
        "ProgramArguments".into(),
        Value::Array(vec![
            Value::String(runner_path.to_string_lossy().into_owned()),
            Value::String(job.name.clone()),
        ]),
    );
    let mut env = plist::Dictionary::new();
    env.insert(
        "RELAY_RUN_TRIGGER".into(),
        Value::String("scheduled".into()),
    );
    dict.insert("EnvironmentVariables".into(), Value::Dictionary(env));
    dict.insert("StartCalendarInterval".into(), Value::Dictionary(calendar));
    dict.insert("RunAtLoad".into(), Value::Boolean(false));
    Value::Dictionary(dict)
}

impl<R: CommandRunner> SchedulerDriver for LaunchdDriver<R> {
    fn install(&self, job: &Job, runner_path: &Path) -> Result<()> {
        std::fs::create_dir_all(&self.launch_agents_dir)?;
        let path = self.plist_path(&job.id);
        let plist = build_plist(job, runner_path);
        let mut bytes = Vec::new();
        plist::to_writer_xml(&mut bytes, &plist).context("encode plist")?;
        std::fs::write(&path, bytes)?;

        // Unload then load (idempotent).
        let _ = self
            .runner
            .run("launchctl", &["unload", path.to_str().unwrap()], None);
        let out = self
            .runner
            .run("launchctl", &["load", "-w", path.to_str().unwrap()], None)?;
        if out.code != 0 {
            bail!("launchctl load failed: {}", out.stderr);
        }
        Ok(())
    }

    fn uninstall(&self, job_uuid: &str) -> Result<()> {
        let path = self.plist_path(job_uuid);
        if path.exists() {
            let _ = self
                .runner
                .run("launchctl", &["unload", path.to_str().unwrap()], None);
            std::fs::remove_file(&path)?;
        }
        Ok(())
    }

    fn list(&self) -> Result<Vec<InstalledEntry>> {
        let mut out = vec![];
        let entries = match std::fs::read_dir(&self.launch_agents_dir) {
            Ok(e) => e,
            Err(_) => return Ok(out),
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if let Some(uuid) = name
                .strip_prefix("app.relay.")
                .and_then(|n| n.strip_suffix(".plist"))
            {
                // Parse plist.
                let v: plist::Value =
                    plist::from_file(&path).map_err(|e| anyhow!("parse plist {path:?}: {e}"))?;
                let dict = v
                    .as_dictionary()
                    .ok_or_else(|| anyhow!("not a plist dict"))?;
                let args = dict
                    .get("ProgramArguments")
                    .and_then(|v| v.as_array())
                    .ok_or_else(|| anyhow!("no ProgramArguments"))?;
                let name = args
                    .get(1)
                    .and_then(|v| v.as_string())
                    .unwrap_or("")
                    .to_string();
                let interval = dict
                    .get("StartCalendarInterval")
                    .and_then(|v| v.as_dictionary());
                let cron = interval
                    .map(|d| {
                        let min = d
                            .get("Minute")
                            .and_then(|v| v.as_signed_integer())
                            .map(|n| n.to_string())
                            .unwrap_or("*".into());
                        let hr = d
                            .get("Hour")
                            .and_then(|v| v.as_signed_integer())
                            .map(|n| n.to_string())
                            .unwrap_or("*".into());
                        format!("{min} {hr} * * *")
                    })
                    .unwrap_or_default();
                out.push(InstalledEntry {
                    job_uuid: uuid.to_string(),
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
    use std::sync::{Arc, Mutex};

    struct MockRunner {
        calls: Arc<Mutex<Vec<Vec<String>>>>,
    }
    impl CommandRunner for MockRunner {
        fn run(&self, program: &str, args: &[&str], _stdin: Option<&str>) -> Result<CmdOutput> {
            let mut all = vec![program.to_string()];
            all.extend(args.iter().map(|s| s.to_string()));
            self.calls.lock().unwrap().push(all);
            Ok(CmdOutput {
                stdout: String::new(),
                stderr: String::new(),
                code: 0,
            })
        }
    }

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
            deleted_at: None,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn install_writes_plist_and_loads() {
        let tmp = tempfile::tempdir().unwrap();
        let calls = Arc::new(Mutex::new(vec![]));
        let driver = LaunchdDriver::new(
            MockRunner {
                calls: calls.clone(),
            },
            tmp.path().to_path_buf(),
        );
        let job = sample("abc-123", "nightly", "47 9 * * *");
        driver
            .install(&job, Path::new("/usr/local/bin/relay-run"))
            .unwrap();
        let plist_path = tmp.path().join("app.relay.abc-123.plist");
        assert!(plist_path.exists());
        let contents = std::fs::read_to_string(&plist_path).unwrap();
        assert!(contents.contains("<string>/usr/local/bin/relay-run</string>"));
        assert!(contents.contains("<string>nightly</string>"));
        assert!(contents.contains("<integer>47</integer>"));
        let c = calls.lock().unwrap();
        assert!(c.iter().any(|a| a.iter().any(|s| s == "load")));
    }

    #[test]
    fn list_parses_plist_files() {
        let tmp = tempfile::tempdir().unwrap();
        let calls = Arc::new(Mutex::new(vec![]));
        let driver = LaunchdDriver::new(MockRunner { calls }, tmp.path().to_path_buf());
        let job = sample("abc-123", "nightly", "47 9 * * *");
        driver.install(&job, Path::new("/bin/true")).unwrap();
        let entries = driver.list().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].job_uuid, "abc-123");
        assert_eq!(entries[0].name, "nightly");
        assert_eq!(entries[0].cron, "47 9 * * *");
    }

    #[test]
    fn uninstall_removes_plist() {
        let tmp = tempfile::tempdir().unwrap();
        let calls = Arc::new(Mutex::new(vec![]));
        let driver = LaunchdDriver::new(MockRunner { calls }, tmp.path().to_path_buf());
        let job = sample("abc-123", "x", "0 0 * * *");
        driver.install(&job, Path::new("/bin/true")).unwrap();
        driver.uninstall("abc-123").unwrap();
        assert!(!tmp.path().join("app.relay.abc-123.plist").exists());
    }
}
