use crate::driver::{
    CommandRunner, FailedUnitObservation, InactiveUnitObservation, InstalledEntry, ReconcileError,
    ReconcileReport, RepairedUnit, SchedulerDriver, UnitDrift, UntranslatableJob,
};
use crate::schedule_translate::{cron_to_oncalendar, slug_for};
use anyhow::{bail, Context, Result};
use kronloop_core::job::Job;
use std::path::{Path, PathBuf};

/// Shared template unit instantiated via `OnFailure=kronloop-failure@%p.service`
/// in every generated job service. The instance (`%i`) is the failed unit's
/// prefix name, from which `kronloop-run --record-failure` recovers the job id.
pub const FAILURE_TEMPLATE_UNIT: &str = "kronloop-failure@.service";

/// Properties requested from `systemctl --user show` during the reconcile
/// failure scan and by `kronloop-run --record-failure`.
pub const SHOW_PROPERTIES: &str =
    "ActiveState,Result,ExecMainStatus,ExecMainStartTimestamp,ExecMainExitTimestamp";

pub struct SystemdDriver<R: CommandRunner> {
    runner: R,
    unit_dir: PathBuf,
}

impl<R: CommandRunner> SystemdDriver<R> {
    pub fn new(runner: R, unit_dir: PathBuf) -> Self {
        Self { runner, unit_dir }
    }

    fn unit_basename(&self, job: &Job) -> String {
        format!("kronloop-{}-{}", slug_for(&job.name), job.id)
    }

    fn service_path(&self, job: &Job) -> PathBuf {
        self.unit_dir
            .join(format!("{}.service", self.unit_basename(job)))
    }

    fn timer_path(&self, job: &Job) -> PathBuf {
        self.unit_dir
            .join(format!("{}.timer", self.unit_basename(job)))
    }

    fn failure_template_path(&self) -> PathBuf {
        self.unit_dir.join(FAILURE_TEMPLATE_UNIT)
    }

    /// Render and atomically write the `.service` + `.timer` pair for `job`
    /// (plus the shared failure-handler template). Returns the unit basename.
    fn write_units(&self, job: &Job, runner_path: &Path) -> Result<String> {
        std::fs::create_dir_all(&self.unit_dir).context("create unit dir")?;

        let oncalendar = cron_to_oncalendar(&job.cron)
            .map_err(|e| anyhow::anyhow!("translate cron {:?}: {e}", job.cron))?;
        let basename = self.unit_basename(job);

        let svc = render_service(job, runner_path);
        let tmr = render_timer(job, &oncalendar, &basename);

        write_atomic(&self.service_path(job), &svc)?;
        write_atomic(&self.timer_path(job), &tmr)?;
        write_atomic(
            &self.failure_template_path(),
            &render_failure_handler_service(runner_path),
        )?;
        Ok(basename)
    }

    fn daemon_reload(&self) -> Result<()> {
        let reload = self
            .runner
            .run("systemctl", &["--user", "daemon-reload"], None)?;
        if reload.code != 0 {
            bail!("systemctl --user daemon-reload failed: {}", reload.stderr);
        }
        Ok(())
    }
}

fn remove_if_exists(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow::Error::from(e).context(format!("remove {:?}", path))),
    }
}

fn write_atomic(path: &Path, contents: &str) -> Result<()> {
    let tmp = path.with_extension(format!(
        "{}.tmp",
        path.extension().and_then(|s| s.to_str()).unwrap_or("")
    ));
    // Drop guard: removes the tmp file on any early return until we successfully rename.
    struct TmpGuard<'a>(&'a Path);
    impl Drop for TmpGuard<'_> {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(self.0);
        }
    }
    let guard = TmpGuard(&tmp);
    std::fs::write(&tmp, contents).with_context(|| format!("write {:?}", tmp))?;
    std::fs::rename(&tmp, path).with_context(|| format!("rename to {:?}", path))?;
    std::mem::forget(guard); // rename succeeded; don't delete the now-renamed file
    Ok(())
}

impl<R: CommandRunner> SchedulerDriver for SystemdDriver<R> {
    fn install(&self, job: &Job, runner_path: &Path) -> Result<()> {
        let basename = self.write_units(job, runner_path)?;

        self.daemon_reload()?;

        let timer_unit = format!("{basename}.timer");
        let enable = self.runner.run(
            "systemctl",
            &["--user", "enable", "--now", &timer_unit],
            None,
        )?;
        if enable.code != 0 {
            bail!(
                "systemctl --user enable --now {timer_unit} failed: {}",
                enable.stderr
            );
        }
        Ok(())
    }

    fn uninstall(&self, job_uuid: &str) -> Result<()> {
        let suffix = format!("-{job_uuid}.timer");
        let mut basename: Option<String> = None;
        // flatten() drops entries we can't stat (e.g. broken symlinks). Acceptable here:
        // if the timer file we want is unreadable, daemon-reload will surface that later.
        if let Ok(entries) = std::fs::read_dir(&self.unit_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.starts_with("kronloop-") && name.ends_with(&suffix) {
                    basename = Some(name.trim_end_matches(".timer").to_string());
                    break;
                }
            }
        }
        let Some(basename) = basename else {
            return Ok(()); // nothing to do
        };

        let timer_unit = format!("{basename}.timer");
        let _ = self.runner.run(
            "systemctl",
            &["--user", "disable", "--now", &timer_unit],
            None,
        ); // log-but-ignore: unit may already be inactive

        let svc = self.unit_dir.join(format!("{basename}.service"));
        let tmr = self.unit_dir.join(format!("{basename}.timer"));
        remove_if_exists(&svc)?;
        remove_if_exists(&tmr)?;

        let reload = self
            .runner
            .run("systemctl", &["--user", "daemon-reload"], None)?;
        if reload.code != 0 {
            bail!(
                "systemctl --user daemon-reload after uninstall failed: {}",
                reload.stderr
            );
        }
        Ok(())
    }

    fn list(&self) -> Result<Vec<InstalledEntry>> {
        let mut out = Vec::new();
        let entries = match std::fs::read_dir(&self.unit_dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(anyhow::Error::from(e).context("read unit dir")),
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let _name = match path.file_name().and_then(|n| n.to_str()) {
                Some(n) if n.starts_with("kronloop-") && n.ends_with(".timer") => n.to_string(),
                _ => continue,
            };
            let contents = match std::fs::read_to_string(&path) {
                Ok(s) => s,
                Err(_) => continue,
            };
            let mut id = String::new();
            let mut job_name = String::new();
            let mut cron = String::new();
            for line in contents.lines() {
                let line = line.trim();
                if let Some(v) = line.strip_prefix("# X-Relay-Id:") {
                    id = v.trim().to_string();
                } else if let Some(v) = line.strip_prefix("# X-Relay-Name:") {
                    job_name = v.trim().to_string();
                } else if let Some(v) = line.strip_prefix("# X-Relay-Cron:") {
                    cron = v.trim().to_string();
                }
                if !id.is_empty() && !job_name.is_empty() && !cron.is_empty() {
                    break;
                }
            }
            // Files matching relay-*.timer but lacking # X-Relay-Id: are silently
            // skipped — they may be partially-written units or unrelated files.
            if !id.is_empty() {
                out.push(InstalledEntry {
                    job_uuid: id,
                    name: job_name,
                    cron,
                });
            }
        }
        Ok(out)
    }

    /// Drift repair + exec-failure scan.
    ///
    /// For every enabled, non-deleted job: render the expected `.service` and
    /// `.timer` with the currently-resolved `runner_path`, byte-compare against
    /// the on-disk units, and rewrite any that differ (or are missing). A single
    /// `daemon-reload` runs at the end, followed by `enable --now` for each
    /// repaired timer — so an up-to-date install causes zero systemd churn.
    ///
    /// Afterwards every active job's service is checked via `systemctl show`;
    /// units systemd considers failed are reported back so the caller can
    /// backfill a failed run row when the runner never got to record one
    /// (e.g. `203/EXEC` after a binary rename).
    fn reconcile(&self, jobs: &[Job], runner_path: &Path) -> Result<ReconcileReport> {
        let mut report = ReconcileReport::default();
        let active: Vec<&Job> = jobs
            .iter()
            .filter(|j| j.enabled && j.deleted_at.is_none())
            .collect();
        if active.is_empty() {
            // Nothing schedulable: skip even the shared-template check so a
            // reconcile on an empty install never touches the unit dir.
            return Ok(report);
        }

        let mut repaired_timers: Vec<String> = Vec::new();
        let mut wrote_any = false;

        // Shared failure-handler template drifts too (it embeds runner_path).
        let template = render_failure_handler_service(runner_path);
        if read_to_string_or_empty(&self.failure_template_path()) != template {
            std::fs::create_dir_all(&self.unit_dir).context("create unit dir")?;
            write_atomic(&self.failure_template_path(), &template)?;
            wrote_any = true;
        }

        for job in &active {
            let oncalendar = match cron_to_oncalendar(&job.cron) {
                Ok(o) => o,
                Err(e) => {
                    // No unit can be written for this job, so it will never
                    // fire despite being enabled — report it loudly rather
                    // than burying it among operational errors.
                    report.untranslatable.push(UntranslatableJob {
                        job_uuid: job.id.clone(),
                        name: job.name.clone(),
                        cron: job.cron.clone(),
                        message: format!("translate cron {:?}: {e}", job.cron),
                    });
                    continue;
                }
            };
            let basename = self.unit_basename(job);
            let svc = render_service(job, runner_path);
            let tmr = render_timer(job, &oncalendar, &basename);
            let svc_path = self.service_path(job);
            let tmr_path = self.timer_path(job);

            let drifted = read_to_string_or_empty(&svc_path) != svc
                || read_to_string_or_empty(&tmr_path) != tmr;
            if !drifted {
                continue;
            }
            std::fs::create_dir_all(&self.unit_dir).context("create unit dir")?;
            write_atomic(&svc_path, &svc)?;
            write_atomic(&tmr_path, &tmr)?;
            report.repaired.push(RepairedUnit {
                job_uuid: job.id.clone(),
                name: job.name.clone(),
            });
            repaired_timers.push(format!("{basename}.timer"));
            wrote_any = true;
        }

        if wrote_any {
            self.daemon_reload()?;
        }
        for (timer, repaired) in repaired_timers.iter().zip(report.repaired.iter()) {
            let enable =
                self.runner
                    .run("systemctl", &["--user", "enable", "--now", timer], None)?;
            if enable.code != 0 {
                report.errors.push(ReconcileError {
                    job_uuid: repaired.job_uuid.clone(),
                    name: repaired.name.clone(),
                    message: format!(
                        "systemctl --user enable --now {timer} failed: {}",
                        enable.stderr
                    ),
                });
            }
        }

        // Exec-failure scan: best-effort, never fails the reconcile.
        for job in &active {
            let unit = format!("{}.service", self.unit_basename(job));
            let show = match self.runner.run(
                "systemctl",
                &[
                    "--user",
                    "show",
                    &unit,
                    "--timestamp=unix",
                    "-p",
                    SHOW_PROPERTIES,
                ],
                None,
            ) {
                Ok(out) if out.code == 0 => out,
                _ => continue,
            };
            let status = parse_systemd_show(&show.stdout);
            // Orphan-run reaping (Fix 2b): a unit in a *settled* state cannot
            // be running this job right now, so any `runs` row of this job
            // still missing `ended_at` is an orphan the caller may close as
            // interrupted (runner SIGKILLed by suspend/shutdown mid-run —
            // common with Persistent=true catch-up fires). Unknown/empty
            // ActiveState (systemctl hiccup) is deliberately NOT settled:
            // never risk closing a genuinely in-flight run. Transitional
            // states (activating/deactivating/reloading) are also skipped —
            // the next reconcile pass will catch them once settled.
            if matches!(status.active_state.as_str(), "inactive" | "failed") {
                report.inactive_units.push(InactiveUnitObservation {
                    job_uuid: job.id.clone(),
                    name: job.name.clone(),
                    unit: unit.clone(),
                    active_state: status.active_state.clone(),
                });
            }
            if status.active_state == "failed" {
                report.failed_units.push(FailedUnitObservation {
                    job_uuid: job.id.clone(),
                    name: job.name.clone(),
                    unit,
                    result: status.result,
                    exit_code: status.exec_main_status.filter(|c| *c != 0).unwrap_or(-1),
                    started_at_ms: status.started_at_ms,
                    exited_at_ms: status.exited_at_ms,
                });
            }
        }

        Ok(report)
    }

    /// The comparison `reconcile` makes, without writing: the same render
    /// functions, the same files. A job whose cron can't be translated has no
    /// unit to compare (reconcile reports it as untranslatable).
    fn unit_drift(&self, jobs: &[Job], runner_path: &Path) -> Result<Option<Vec<UnitDrift>>> {
        let mut out = Vec::new();
        let active: Vec<&Job> = jobs
            .iter()
            .filter(|j| j.enabled && j.deleted_at.is_none())
            .collect();
        if active.is_empty() {
            return Ok(Some(out));
        }
        let template_path = self.failure_template_path();
        if read_to_string_or_empty(&template_path) != render_failure_handler_service(runner_path) {
            out.push(UnitDrift {
                job_uuid: None,
                name: None,
                unit: FAILURE_TEMPLATE_UNIT.to_string(),
                missing: !template_path.is_file(),
            });
        }
        for job in active {
            let Ok(oncalendar) = cron_to_oncalendar(&job.cron) else {
                continue;
            };
            let basename = self.unit_basename(job);
            let svc_path = self.service_path(job);
            let tmr_path = self.timer_path(job);
            let drifted = read_to_string_or_empty(&svc_path) != render_service(job, runner_path)
                || read_to_string_or_empty(&tmr_path) != render_timer(job, &oncalendar, &basename);
            if drifted {
                out.push(UnitDrift {
                    job_uuid: Some(job.id.clone()),
                    name: Some(job.name.clone()),
                    unit: basename,
                    missing: !svc_path.is_file() || !tmr_path.is_file(),
                });
            }
        }
        Ok(Some(out))
    }

    /// Removes the shared `kronloop-failure@.service` template, then reloads.
    /// Called by `kronloopctl uninstall` once every job unit is gone; a job
    /// unit that is still installed would lose its failure recorder.
    fn remove_shared_units(&self) -> Result<()> {
        let path = self.failure_template_path();
        if !path.exists() {
            return Ok(());
        }
        remove_if_exists(&path)?;
        self.daemon_reload()
    }
}

fn read_to_string_or_empty(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// The runner path as one `ExecStart=` word: `%` → `%%` (specifiers) and
/// `$` → `$$` (variable expansion) always; double-quoted, with `\\` and `"`
/// escaped, when it holds a blank, a quote, a backslash or `;`. A plain path
/// renders as before, so installed units do not drift.
fn exec_start_path(runner_path: &Path) -> String {
    let raw = runner_path.display().to_string();
    let escaped = raw.replace('%', "%%").replace('$', "$$");
    if raw
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | ';'))
    {
        format!("\"{}\"", escaped.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        escaped
    }
}

/// The `PATH` every Kronloop unit runs with (`%h` = the user's home folder).
/// `kronloopctl doctor` looks for `claude`, `bwrap` and `socat` here.
pub const UNIT_PATH: &str = "%h/.local/bin:%h/.cargo/bin:/usr/local/bin:/usr/bin:/snap/bin";

// Safe to interpolate `job.name` unquoted: schema::check_name in kronloop-core
// constrains it to [a-zA-Z0-9\-_].
pub(crate) fn render_service(job: &Job, runner_path: &Path) -> String {
    // PATH and HOME are set explicitly because user-systemd's default PATH
    // (~/.config/systemd/user.conf or compiled-in fallback) does not include
    // ~/.local/bin or ~/.cargo/bin, so `claude` and similar user-installed
    // binaries are not found. %h expands to the user's home directory.
    // OnFailure: when this service fails — including exec-layer failures like
    // 203/EXEC where the runner never starts — systemd activates the shared
    // kronloop-failure@ template with our own prefix name (%p) as the instance,
    // which records a failed run row + notification via `kronloop-run
    // --record-failure`. Residual gap: if kronloop-run itself is the missing
    // binary, the handler can't start either; that case is caught by the
    // reconcile-time failure scan instead.
    format!(
        "[Unit]\n\
         Description=Kronloop job: {name}\n\
         After=network-online.target\n\
         OnFailure=kronloop-failure@%p.service\n\
         \n\
         [Service]\n\
         Type=oneshot\n\
         Environment=PATH={unit_path}\n\
         Environment=HOME=%h\n\
         Environment=KRONLOOP_RUN_TRIGGER=scheduled\n\
         ExecStart={runner} {name}\n",
        name = job.name,
        runner = exec_start_path(runner_path),
        unit_path = UNIT_PATH,
    )
}

/// Shared `kronloop-failure@.service` template. `%i` is the prefix name of the
/// failed job unit (`kronloop-<slug>-<job-uuid>`), passed straight to
/// `kronloop-run --record-failure`, which extracts the job uuid and inserts a
/// failed run row if the runner never recorded one.
pub(crate) fn render_failure_handler_service(runner_path: &Path) -> String {
    format!(
        "[Unit]\n\
         Description=Kronloop failure recorder for %i\n\
         \n\
         [Service]\n\
         Type=oneshot\n\
         Environment=PATH={unit_path}\n\
         Environment=HOME=%h\n\
         ExecStart={runner} --record-failure %i\n",
        runner = exec_start_path(runner_path),
        unit_path = UNIT_PATH,
    )
}

/// Subset of `systemctl show` properties relevant to failure detection.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnitStatus {
    pub active_state: String,
    pub result: String,
    pub exec_main_status: Option<i32>,
    pub started_at_ms: Option<i64>,
    pub exited_at_ms: Option<i64>,
}

/// Parse `systemctl show <unit> --timestamp=unix -p <SHOW_PROPERTIES>` output.
/// Unknown keys are ignored; unparseable timestamps become `None` (older
/// systemd without `--timestamp=unix` prints formatted dates).
pub fn parse_systemd_show(stdout: &str) -> UnitStatus {
    let mut status = UnitStatus::default();
    for line in stdout.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "ActiveState" => status.active_state = value.trim().to_string(),
            "Result" => status.result = value.trim().to_string(),
            "ExecMainStatus" => status.exec_main_status = value.trim().parse().ok(),
            "ExecMainStartTimestamp" => status.started_at_ms = parse_unix_timestamp_ms(value),
            "ExecMainExitTimestamp" => status.exited_at_ms = parse_unix_timestamp_ms(value),
            _ => {}
        }
    }
    status
}

/// `--timestamp=unix` prints `@<seconds>`; tolerate a fractional part.
fn parse_unix_timestamp_ms(value: &str) -> Option<i64> {
    let value = value.trim().strip_prefix('@')?;
    let mut parts = value.splitn(2, '.');
    let secs: i64 = parts.next()?.parse().ok()?;
    let frac_ms = parts
        .next()
        .map(|f| {
            let ms: String = f.chars().chain(std::iter::repeat('0')).take(3).collect();
            ms.parse::<i64>().unwrap_or(0)
        })
        .unwrap_or(0);
    Some(secs * 1000 + frac_ms)
}

// Safe to interpolate `job.name` unquoted: schema::check_name in kronloop-core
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
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");
        let s = render_service(&job, Path::new("/home/a b/50%/kronloop-run"));
        assert!(
            s.contains("ExecStart=\"/home/a b/50%%/kronloop-run\" metrics-daily\n"),
            "{s}"
        );
        let t = render_failure_handler_service(Path::new("/home/a b/50%/kronloop-run"));
        assert!(
            t.contains("ExecStart=\"/home/a b/50%%/kronloop-run\" --record-failure %i\n"),
            "{t}"
        );
        // No blank: no quotes, `%` and `$` still escaped.
        let s = render_service(&job, Path::new("/opt/50%/$x/kronloop-run"));
        assert!(
            s.contains("ExecStart=/opt/50%%/$$x/kronloop-run metrics-daily\n"),
            "{s}"
        );
    }

    #[test]
    fn service_contains_exec_and_env() {
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");
        let s = render_service(&job, Path::new("/usr/bin/kronloop-run"));
        assert!(s.contains("ExecStart=/usr/bin/kronloop-run metrics-daily"));
        assert!(s.contains("Environment=KRONLOOP_RUN_TRIGGER=scheduled"));
        assert!(s.contains("Description=Kronloop job: metrics-daily"));
        assert!(
            s.contains("Environment=PATH=%h/.local/bin:%h/.cargo/bin:"),
            "PATH must include user-local bin dirs: {s}"
        );
        assert!(s.contains("Environment=HOME=%h"));
        // PassEnvironment was misleading (vars weren't actually in user-systemd's
        // env) and is no longer emitted. Per-job env still flows through kronloop-run.
        assert!(
            !s.contains("PassEnvironment="),
            "PassEnvironment line must not be present: {s}"
        );
    }

    #[test]
    fn timer_contains_marker_comments_and_oncalendar() {
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");
        let t = render_timer(&job, "*-*-* 06:30:00", "kronloop-metrics-daily-abc-123");
        assert!(t.contains("# X-Relay-Id: abc-123"));
        assert!(t.contains("# X-Relay-Name: metrics-daily"));
        assert!(t.contains("# X-Relay-Cron: 30 6 * * *"));
        assert!(t.contains("OnCalendar=*-*-* 06:30:00"));
        assert!(t.contains("Persistent=true"));
        assert!(t.contains("Unit=kronloop-metrics-daily-abc-123.service"));
        assert!(t.contains("[Unit]\n"));
        assert!(t.contains("[Timer]\n"));
        assert!(t.contains("[Install]\n"));
    }

    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct MockRunner {
        calls: Arc<Mutex<Vec<Vec<String>>>>,
        fail_on: Option<String>, // substring; if a call's joined argv contains it, return code 1
        // (needle, stdout): first needle contained in the joined argv wins.
        // Used to feed `systemctl show` output to the reconcile failure scan.
        show_responses: Vec<(String, String)>,
    }

    impl CommandRunner for MockRunner {
        fn run(
            &self,
            program: &str,
            args: &[&str],
            _stdin: Option<&str>,
        ) -> Result<crate::driver::CmdOutput> {
            let mut joined = vec![program.to_string()];
            joined.extend(args.iter().map(|s| s.to_string()));
            let line = joined.join(" ");
            self.calls.lock().unwrap().push(joined);
            let code = match &self.fail_on {
                Some(needle) if line.contains(needle) => 1,
                _ => 0,
            };
            let stdout = self
                .show_responses
                .iter()
                .find(|(needle, _)| line.contains(needle))
                .map(|(_, out)| out.clone())
                .unwrap_or_default();
            Ok(crate::driver::CmdOutput {
                stdout,
                stderr: if code == 0 {
                    String::new()
                } else {
                    "mock error".into()
                },
                code,
            })
        }
    }

    #[test]
    fn install_writes_files_and_calls_systemctl() {
        let tmp = tempfile::tempdir().unwrap();
        let calls = Arc::new(Mutex::new(vec![]));
        let driver = SystemdDriver::new(
            MockRunner {
                calls: calls.clone(),
                fail_on: None,
                show_responses: vec![],
            },
            tmp.path().to_path_buf(),
        );
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");
        driver
            .install(&job, Path::new("/usr/bin/kronloop-run"))
            .unwrap();

        let svc = tmp.path().join("kronloop-metrics-daily-abc-123.service");
        let tmr = tmp.path().join("kronloop-metrics-daily-abc-123.timer");
        assert!(svc.exists(), "service file missing");
        assert!(tmr.exists(), "timer file missing");

        let svc_content = std::fs::read_to_string(&svc).unwrap();
        assert!(svc_content.contains("ExecStart=/usr/bin/kronloop-run metrics-daily"));

        let tmr_content = std::fs::read_to_string(&tmr).unwrap();
        assert!(tmr_content.contains("OnCalendar=*-*-* 06:30:00"));

        let c = calls.lock().unwrap();
        let argv: Vec<Vec<&str>> = c
            .iter()
            .map(|v| v.iter().map(String::as_str).collect())
            .collect();
        assert!(
            argv.iter()
                .any(|a| a == &vec!["systemctl", "--user", "daemon-reload"]),
            "missing daemon-reload call: {argv:?}"
        );
        assert!(
            argv.iter().any(|a| a
                == &vec![
                    "systemctl",
                    "--user",
                    "enable",
                    "--now",
                    "kronloop-metrics-daily-abc-123.timer",
                ]),
            "missing enable --now call: {argv:?}"
        );
    }

    #[test]
    fn install_returns_err_when_enable_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let driver = SystemdDriver::new(
            MockRunner {
                calls: Arc::new(Mutex::new(vec![])),
                fail_on: Some("enable".into()),
                show_responses: vec![],
            },
            tmp.path().to_path_buf(),
        );
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");
        let err = driver
            .install(&job, Path::new("/usr/bin/kronloop-run"))
            .unwrap_err();
        assert!(err.to_string().contains("enable"), "got: {err}");
        // Files remain on disk so user can debug.
        assert!(
            tmp.path()
                .join("kronloop-metrics-daily-abc-123.service")
                .exists(),
            "service file missing after enable failure"
        );
        assert!(
            tmp.path()
                .join("kronloop-metrics-daily-abc-123.timer")
                .exists(),
            "timer file missing after enable failure"
        );
    }

    #[test]
    fn install_returns_err_for_unsupported_cron() {
        let tmp = tempfile::tempdir().unwrap();
        let driver = SystemdDriver::new(
            MockRunner {
                calls: Arc::new(Mutex::new(vec![])),
                fail_on: None,
                show_responses: vec![],
            },
            tmp.path().to_path_buf(),
        );
        let job = sample("abc-123", "weird", "0 9 * JAN *"); // named month
        let err = driver
            .install(&job, Path::new("/usr/bin/kronloop-run"))
            .unwrap_err();
        assert!(err.to_string().contains("translate cron"), "got: {err}");
        // No files written when translation fails.
        assert!(!tmp.path().join("kronloop-weird-abc-123.timer").exists());
    }

    #[test]
    fn uninstall_disables_and_removes_files() {
        let tmp = tempfile::tempdir().unwrap();
        let calls = Arc::new(Mutex::new(vec![]));
        let driver = SystemdDriver::new(
            MockRunner {
                calls: calls.clone(),
                fail_on: None,
                show_responses: vec![],
            },
            tmp.path().to_path_buf(),
        );
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");
        driver
            .install(&job, Path::new("/usr/bin/kronloop-run"))
            .unwrap();
        calls.lock().unwrap().clear(); // discard install calls so we only assert on uninstall

        driver.uninstall("abc-123").unwrap();

        assert!(!tmp
            .path()
            .join("kronloop-metrics-daily-abc-123.service")
            .exists());
        assert!(!tmp
            .path()
            .join("kronloop-metrics-daily-abc-123.timer")
            .exists());

        let argv: Vec<Vec<String>> = calls.lock().unwrap().clone();
        assert!(
            argv.iter().any(|a| a.iter().any(|s| s == "disable")),
            "missing disable call: {argv:?}"
        );
        assert!(
            argv.iter().any(|a| a
                == &vec![
                    "systemctl".to_string(),
                    "--user".into(),
                    "daemon-reload".into()
                ]),
            "missing daemon-reload after uninstall"
        );
    }

    #[test]
    fn uninstall_is_idempotent_when_files_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let driver = SystemdDriver::new(
            MockRunner {
                calls: Arc::new(Mutex::new(vec![])),
                fail_on: Some("disable".into()), // disable failure is non-fatal
                show_responses: vec![],
            },
            tmp.path().to_path_buf(),
        );
        // No install — nothing on disk. Uninstall must not error.
        driver.uninstall("does-not-exist").unwrap();
    }

    #[test]
    fn uninstall_succeeds_even_when_disable_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let calls = Arc::new(Mutex::new(vec![]));
        let driver = SystemdDriver::new(
            MockRunner {
                calls: calls.clone(),
                fail_on: Some("disable".into()),
                show_responses: vec![],
            },
            tmp.path().to_path_buf(),
        );
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");
        driver
            .install(&job, Path::new("/usr/bin/kronloop-run"))
            .unwrap();
        calls.lock().unwrap().clear();

        // disable will fail, but uninstall must still succeed and clean up files
        driver.uninstall("abc-123").unwrap();

        assert!(!tmp
            .path()
            .join("kronloop-metrics-daily-abc-123.service")
            .exists());
        assert!(!tmp
            .path()
            .join("kronloop-metrics-daily-abc-123.timer")
            .exists());
    }

    #[test]
    fn write_atomic_removes_tmp_when_rename_target_is_invalid() {
        use std::path::PathBuf;
        let tmp = tempfile::tempdir().unwrap();
        // Try to write to a path under a nonexistent directory: write_atomic should fail
        // and not leave any orphaned tmp files in tmp.path().
        let bad_path: PathBuf = tmp.path().join("does-not-exist").join("foo.service");
        let res = write_atomic(&bad_path, "hello");
        assert!(res.is_err());
        // No tmp file should remain in either dir.
        let leftovers: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "tmp files left behind: {:?}",
            leftovers
        );
    }

    #[test]
    fn list_parses_marker_comments_from_timer_files() {
        let tmp = tempfile::tempdir().unwrap();
        let driver = SystemdDriver::new(
            MockRunner {
                calls: Arc::new(Mutex::new(vec![])),
                fail_on: None,
                show_responses: vec![],
            },
            tmp.path().to_path_buf(),
        );
        let job_a = sample("abc-123", "metrics-daily", "30 6 * * *");
        let job_b = sample("def-456", "weekly-summary", "0 9 * * 1");
        driver.install(&job_a, Path::new("/bin/true")).unwrap();
        driver.install(&job_b, Path::new("/bin/true")).unwrap();

        // Drop a non-Relay file in the dir; it must be ignored.
        std::fs::write(
            tmp.path().join("user-thing.timer"),
            "[Timer]\nOnCalendar=daily\n",
        )
        .unwrap();

        let mut entries = driver.list().unwrap();
        entries.sort_by(|a, b| a.job_uuid.cmp(&b.job_uuid));

        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].job_uuid, "abc-123");
        assert_eq!(entries[0].name, "metrics-daily");
        assert_eq!(entries[0].cron, "30 6 * * *");
        assert_eq!(entries[1].job_uuid, "def-456");
        assert_eq!(entries[1].name, "weekly-summary");
        assert_eq!(entries[1].cron, "0 9 * * 1");
    }

    #[test]
    fn list_returns_empty_when_dir_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let unit_dir = tmp.path().join("does-not-exist");
        let driver = SystemdDriver::new(
            MockRunner {
                calls: Arc::new(Mutex::new(vec![])),
                fail_on: None,
                show_responses: vec![],
            },
            unit_dir,
        );
        assert_eq!(driver.list().unwrap(), Vec::<InstalledEntry>::new());
    }

    #[test]
    fn install_returns_err_when_daemon_reload_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let driver = SystemdDriver::new(
            MockRunner {
                calls: Arc::new(Mutex::new(vec![])),
                fail_on: Some("daemon-reload".into()),
                show_responses: vec![],
            },
            tmp.path().to_path_buf(),
        );
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");
        let err = driver
            .install(&job, Path::new("/usr/bin/kronloop-run"))
            .unwrap_err();
        assert!(err.to_string().contains("daemon-reload"), "got: {err}");
        // Files remain on disk (consistent with enable-failure case).
        assert!(tmp
            .path()
            .join("kronloop-metrics-daily-abc-123.service")
            .exists());
        assert!(tmp
            .path()
            .join("kronloop-metrics-daily-abc-123.timer")
            .exists());
    }

    #[test]
    fn install_then_list_round_trips_step_expression() {
        let tmp = tempfile::tempdir().unwrap();
        let driver = SystemdDriver::new(
            MockRunner {
                calls: Arc::new(Mutex::new(vec![])),
                fail_on: None,
                show_responses: vec![],
            },
            tmp.path().to_path_buf(),
        );
        let job = sample("xyz-999", "every-15-min", "*/15 * * * *");
        driver.install(&job, Path::new("/bin/true")).unwrap();

        let entries = driver.list().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].job_uuid, "xyz-999");
        assert_eq!(entries[0].name, "every-15-min");
        assert_eq!(
            entries[0].cron, "*/15 * * * *",
            "cron string must round-trip verbatim"
        );
    }

    // ---- reconcile / exec-failure visibility ----

    fn driver_with(
        tmp: &tempfile::TempDir,
        calls: Arc<Mutex<Vec<Vec<String>>>>,
        show_responses: Vec<(String, String)>,
    ) -> SystemdDriver<MockRunner> {
        SystemdDriver::new(
            MockRunner {
                calls,
                fail_on: None,
                show_responses,
            },
            tmp.path().to_path_buf(),
        )
    }

    fn count_calls(calls: &Arc<Mutex<Vec<Vec<String>>>>, needle: &str) -> usize {
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|argv| argv.iter().any(|a| a.contains(needle)))
            .count()
    }

    #[test]
    fn service_contains_onfailure_handler() {
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");
        let s = render_service(&job, Path::new("/usr/bin/kronloop-run"));
        assert!(
            s.contains("OnFailure=kronloop-failure@%p.service"),
            "service must wire the failure recorder: {s}"
        );
    }

    #[test]
    fn failure_template_invokes_record_failure_with_instance() {
        let t = render_failure_handler_service(Path::new("/usr/bin/kronloop-run"));
        assert!(
            t.contains("ExecStart=/usr/bin/kronloop-run --record-failure %i"),
            "template must pass the failed unit prefix to the recorder: {t}"
        );
        assert!(t.contains("Type=oneshot"));
        assert!(t.contains("Environment=HOME=%h"));
    }

    #[test]
    fn install_writes_failure_template() {
        let tmp = tempfile::tempdir().unwrap();
        let driver = driver_with(&tmp, Arc::new(Mutex::new(vec![])), vec![]);
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");
        driver
            .install(&job, Path::new("/usr/bin/kronloop-run"))
            .unwrap();
        let tpl = tmp.path().join(FAILURE_TEMPLATE_UNIT);
        assert!(tpl.exists(), "failure template missing after install");
        let body = std::fs::read_to_string(&tpl).unwrap();
        assert!(body.contains("--record-failure %i"));
    }

    #[test]
    fn reconcile_rewrites_unit_with_stale_runner_path() {
        let tmp = tempfile::tempdir().unwrap();
        let calls = Arc::new(Mutex::new(vec![]));
        let driver = driver_with(&tmp, calls.clone(), vec![]);
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");

        // The May-30 incident shape: units written against the old binary name.
        driver
            .install(&job, Path::new("/usr/bin/relay-run"))
            .unwrap();
        calls.lock().unwrap().clear();

        let report = driver
            .reconcile(
                std::slice::from_ref(&job),
                Path::new("/usr/bin/kronloop-run"),
            )
            .unwrap();

        assert_eq!(report.repaired.len(), 1);
        assert_eq!(report.repaired[0].job_uuid, "abc-123");
        assert_eq!(report.repaired[0].name, "metrics-daily");
        assert!(report.errors.is_empty(), "errors: {:?}", report.errors);

        let svc =
            std::fs::read_to_string(tmp.path().join("kronloop-metrics-daily-abc-123.service"))
                .unwrap();
        assert!(
            svc.contains("ExecStart=/usr/bin/kronloop-run metrics-daily"),
            "service must point at the new runner: {svc}"
        );
        assert!(!svc.contains("relay-run"), "stale path must be gone: {svc}");

        assert_eq!(count_calls(&calls, "daemon-reload"), 1, "single reload");
        assert_eq!(
            count_calls(&calls, "kronloop-metrics-daily-abc-123.timer"),
            1,
            "repaired timer must be re-enabled"
        );
    }

    #[test]
    fn reconcile_leaves_up_to_date_units_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let calls = Arc::new(Mutex::new(vec![]));
        let driver = driver_with(&tmp, calls.clone(), vec![]);
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");
        let runner = Path::new("/usr/bin/kronloop-run");

        driver.install(&job, runner).unwrap();
        let before =
            std::fs::read_to_string(tmp.path().join("kronloop-metrics-daily-abc-123.service"))
                .unwrap();
        calls.lock().unwrap().clear();

        let report = driver
            .reconcile(std::slice::from_ref(&job), runner)
            .unwrap();

        assert!(report.repaired.is_empty(), "no drift expected: {report:?}");
        assert_eq!(
            count_calls(&calls, "daemon-reload"),
            0,
            "no reload churn when nothing drifted: {:?}",
            calls.lock().unwrap()
        );
        let after =
            std::fs::read_to_string(tmp.path().join("kronloop-metrics-daily-abc-123.service"))
                .unwrap();
        assert_eq!(before, after, "content must be unchanged");
    }

    #[test]
    fn reconcile_installs_missing_units() {
        let tmp = tempfile::tempdir().unwrap();
        let driver = driver_with(&tmp, Arc::new(Mutex::new(vec![])), vec![]);
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");

        // No install: rows-without-units (DB restored from backup, etc.).
        let report = driver
            .reconcile(
                std::slice::from_ref(&job),
                Path::new("/usr/bin/kronloop-run"),
            )
            .unwrap();

        assert_eq!(report.repaired.len(), 1);
        assert!(tmp
            .path()
            .join("kronloop-metrics-daily-abc-123.service")
            .exists());
        assert!(tmp
            .path()
            .join("kronloop-metrics-daily-abc-123.timer")
            .exists());
        assert!(tmp.path().join(FAILURE_TEMPLATE_UNIT).exists());
    }

    #[test]
    fn reconcile_skips_disabled_and_deleted_jobs() {
        let tmp = tempfile::tempdir().unwrap();
        let calls = Arc::new(Mutex::new(vec![]));
        let driver = driver_with(&tmp, calls.clone(), vec![]);

        let mut disabled = sample("dis-111", "disabled-job", "0 * * * *");
        disabled.enabled = false;
        let mut deleted = sample("del-222", "deleted-job", "0 * * * *");
        deleted.deleted_at = Some(123);

        let report = driver
            .reconcile(&[disabled, deleted], Path::new("/usr/bin/kronloop-run"))
            .unwrap();

        assert!(report.repaired.is_empty());
        assert!(report.failed_units.is_empty());
        assert!(
            calls.lock().unwrap().is_empty(),
            "no systemctl calls for inactive jobs"
        );
        // Empty active set: unit dir must not even gain the shared template.
        assert!(!tmp.path().join(FAILURE_TEMPLATE_UNIT).exists());
    }

    #[test]
    fn reconcile_reports_failed_units_with_exit_info() {
        let tmp = tempfile::tempdir().unwrap();
        let calls = Arc::new(Mutex::new(vec![]));
        let show = "ActiveState=failed\n\
                    Result=exit-code\n\
                    ExecMainStatus=203\n\
                    ExecMainStartTimestamp=@1717050601\n\
                    ExecMainExitTimestamp=@1717050602\n";
        let driver = driver_with(
            &tmp,
            calls.clone(),
            vec![(
                "show kronloop-metrics-daily-abc-123.service".into(),
                show.into(),
            )],
        );
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");
        let runner = Path::new("/usr/bin/kronloop-run");
        driver.install(&job, runner).unwrap();

        let report = driver
            .reconcile(std::slice::from_ref(&job), runner)
            .unwrap();

        assert_eq!(report.failed_units.len(), 1);
        let f = &report.failed_units[0];
        assert_eq!(f.job_uuid, "abc-123");
        assert_eq!(f.unit, "kronloop-metrics-daily-abc-123.service");
        assert_eq!(f.result, "exit-code");
        assert_eq!(f.exit_code, 203);
        assert_eq!(f.started_at_ms, Some(1_717_050_601_000));
        assert_eq!(f.exited_at_ms, Some(1_717_050_602_000));
    }

    #[test]
    fn reconcile_ignores_units_that_are_not_failed() {
        let tmp = tempfile::tempdir().unwrap();
        let show = "ActiveState=inactive\nResult=success\nExecMainStatus=0\n";
        let driver = driver_with(
            &tmp,
            Arc::new(Mutex::new(vec![])),
            vec![("show".into(), show.into())],
        );
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");
        let runner = Path::new("/usr/bin/kronloop-run");
        driver.install(&job, runner).unwrap();

        let report = driver
            .reconcile(std::slice::from_ref(&job), runner)
            .unwrap();
        assert!(report.failed_units.is_empty(), "{report:?}");
    }

    #[test]
    fn reconcile_collects_cron_errors_and_continues() {
        let tmp = tempfile::tempdir().unwrap();
        let driver = driver_with(&tmp, Arc::new(Mutex::new(vec![])), vec![]);
        let bad = sample("bad-000", "weird", "0 9 * JAN *"); // untranslatable
        let good = sample("ok-111", "metrics-daily", "30 6 * * *");

        let report = driver
            .reconcile(&[bad, good], Path::new("/usr/bin/kronloop-run"))
            .unwrap();

        // Translate failures land in the dedicated `untranslatable` field —
        // an enabled job that can't be scheduled must be loudly visible.
        assert_eq!(report.untranslatable.len(), 1);
        assert_eq!(report.untranslatable[0].job_uuid, "bad-000");
        assert_eq!(report.untranslatable[0].cron, "0 9 * JAN *");
        assert!(
            report.untranslatable[0].message.contains("translate cron"),
            "{:?}",
            report.untranslatable[0].message
        );
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.repaired.len(), 1, "good job still repaired");
        assert_eq!(report.repaired[0].job_uuid, "ok-111");
    }

    // ---- orphaned-"running"-run reaping (Fix 2b) ----

    #[test]
    fn reconcile_reports_settled_units_for_orphan_reaping() {
        let tmp = tempfile::tempdir().unwrap();
        let show = "ActiveState=inactive\nResult=success\nExecMainStatus=0\n";
        let driver = driver_with(
            &tmp,
            Arc::new(Mutex::new(vec![])),
            vec![(
                "show kronloop-metrics-daily-abc-123.service".into(),
                show.into(),
            )],
        );
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");
        let runner = Path::new("/usr/bin/kronloop-run");
        driver.install(&job, runner).unwrap();

        let report = driver
            .reconcile(std::slice::from_ref(&job), runner)
            .unwrap();

        assert_eq!(report.inactive_units.len(), 1, "{report:?}");
        let u = &report.inactive_units[0];
        assert_eq!(u.job_uuid, "abc-123");
        assert_eq!(u.name, "metrics-daily");
        assert_eq!(u.unit, "kronloop-metrics-daily-abc-123.service");
        assert_eq!(u.active_state, "inactive");
    }

    #[test]
    fn reconcile_does_not_report_active_units_as_settled() {
        let tmp = tempfile::tempdir().unwrap();
        // A genuinely in-flight run (e.g. a long claude -p job): its open run
        // row must be left alone, so the unit must NOT appear settled.
        for state in ["active", "activating"] {
            let show = format!("ActiveState={state}\nResult=success\n");
            let driver = driver_with(
                &tmp,
                Arc::new(Mutex::new(vec![])),
                vec![("show".into(), show)],
            );
            let job = sample("abc-123", "metrics-daily", "30 6 * * *");
            let runner = Path::new("/usr/bin/kronloop-run");
            driver.install(&job, runner).unwrap();

            let report = driver
                .reconcile(std::slice::from_ref(&job), runner)
                .unwrap();
            assert!(
                report.inactive_units.is_empty(),
                "state {state}: {report:?}"
            );
        }
    }

    #[test]
    fn reconcile_treats_unknown_active_state_as_possibly_running() {
        let tmp = tempfile::tempdir().unwrap();
        // No show response → empty stdout → ActiveState unknown. Never risk
        // closing a live run on a probe hiccup.
        let driver = driver_with(&tmp, Arc::new(Mutex::new(vec![])), vec![]);
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");
        let runner = Path::new("/usr/bin/kronloop-run");
        driver.install(&job, runner).unwrap();

        let report = driver
            .reconcile(std::slice::from_ref(&job), runner)
            .unwrap();
        assert!(report.inactive_units.is_empty(), "{report:?}");
    }

    #[test]
    fn reconcile_reports_failed_units_as_settled_too() {
        let tmp = tempfile::tempdir().unwrap();
        let show = "ActiveState=failed\nResult=exit-code\nExecMainStatus=203\n";
        let driver = driver_with(
            &tmp,
            Arc::new(Mutex::new(vec![])),
            vec![("show".into(), show.into())],
        );
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");
        let runner = Path::new("/usr/bin/kronloop-run");
        driver.install(&job, runner).unwrap();

        let report = driver
            .reconcile(std::slice::from_ref(&job), runner)
            .unwrap();
        // A failed unit is both a backfill candidate and not-running, so any
        // open run row it owns is an orphan.
        assert_eq!(report.failed_units.len(), 1);
        assert_eq!(report.inactive_units.len(), 1);
        assert_eq!(report.inactive_units[0].active_state, "failed");
    }

    #[test]
    fn parse_systemd_show_parses_unix_timestamps_and_status() {
        let st = parse_systemd_show(
            "ActiveState=failed\n\
             Result=exit-code\n\
             ExecMainStatus=203\n\
             ExecMainStartTimestamp=@1717050601\n\
             ExecMainExitTimestamp=@1717050602.250\n",
        );
        assert_eq!(st.active_state, "failed");
        assert_eq!(st.result, "exit-code");
        assert_eq!(st.exec_main_status, Some(203));
        assert_eq!(st.started_at_ms, Some(1_717_050_601_000));
        assert_eq!(st.exited_at_ms, Some(1_717_050_602_250));
    }

    #[test]
    fn parse_systemd_show_tolerates_formatted_or_empty_timestamps() {
        // Older systemd without --timestamp=unix prints formatted dates;
        // never-started units print nothing after `=`.
        let st = parse_systemd_show(
            "ActiveState=failed\n\
             Result=exit-code\n\
             ExecMainStatus=203\n\
             ExecMainStartTimestamp=Thu 2026-06-11 06:30:01 EDT\n\
             ExecMainExitTimestamp=\n",
        );
        assert_eq!(st.exec_main_status, Some(203));
        assert_eq!(st.started_at_ms, None);
        assert_eq!(st.exited_at_ms, None);
    }

    // ---- unit drift (doctor) / shared units (uninstall) ----

    #[test]
    fn unit_drift_is_empty_after_install_and_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let calls = Arc::new(Mutex::new(vec![]));
        let driver = driver_with(&tmp, calls.clone(), vec![]);
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");
        let runner = Path::new("/usr/bin/kronloop-run");
        driver.install(&job, runner).unwrap();
        let before = calls.lock().unwrap().len();
        assert_eq!(driver.unit_drift(&[job], runner).unwrap(), Some(vec![]));
        assert_eq!(calls.lock().unwrap().len(), before, "no systemctl call");
    }

    #[test]
    fn unit_drift_reports_changed_and_missing_units_without_repairing() {
        let tmp = tempfile::tempdir().unwrap();
        let driver = driver_with(&tmp, Arc::new(Mutex::new(vec![])), vec![]);
        let old = sample("abc-123", "metrics-daily", "30 6 * * *");
        let gone = sample("def-456", "inbox", "0 * * * *");
        // An older version wrote these with another runner path.
        driver
            .install(&old, Path::new("/usr/bin/relay-run"))
            .unwrap();
        let svc = tmp.path().join("kronloop-metrics-daily-abc-123.service");
        let stale = std::fs::read_to_string(&svc).unwrap();
        let mut disabled = sample("ghi-789", "off", "0 * * * *");
        disabled.enabled = false;

        let runner = Path::new("/usr/bin/kronloop-run");
        let drift = driver
            .unit_drift(&[old, gone, disabled], runner)
            .unwrap()
            .unwrap();
        let units: Vec<(&str, bool)> = drift.iter().map(|d| (d.unit.as_str(), d.missing)).collect();
        assert_eq!(
            units,
            [
                (FAILURE_TEMPLATE_UNIT, false),
                ("kronloop-metrics-daily-abc-123", false),
                ("kronloop-inbox-def-456", true),
            ]
        );
        assert_eq!(drift[1].name.as_deref(), Some("metrics-daily"));
        assert_eq!(drift[0].job_uuid, None);
        assert_eq!(std::fs::read_to_string(&svc).unwrap(), stale, "read-only");
    }

    #[test]
    fn remove_shared_units_removes_the_template_and_reloads() {
        let tmp = tempfile::tempdir().unwrap();
        let calls = Arc::new(Mutex::new(vec![]));
        let driver = driver_with(&tmp, calls.clone(), vec![]);
        let job = sample("abc-123", "metrics-daily", "30 6 * * *");
        driver.install(&job, Path::new("/bin/true")).unwrap();
        driver.uninstall("abc-123").unwrap();
        assert!(tmp.path().join(FAILURE_TEMPLATE_UNIT).is_file());
        let reloads = count_calls(&calls, "daemon-reload");
        driver.remove_shared_units().unwrap();
        assert!(!tmp.path().join(FAILURE_TEMPLATE_UNIT).exists());
        assert_eq!(count_calls(&calls, "daemon-reload"), reloads + 1);
        // Nothing left: no reload at all.
        driver.remove_shared_units().unwrap();
        assert_eq!(count_calls(&calls, "daemon-reload"), reloads + 1);
    }
}
