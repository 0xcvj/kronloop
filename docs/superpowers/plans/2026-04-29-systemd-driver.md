# systemd Linux scheduler driver — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace `CronDriver` with a new `SystemdDriver` on Linux so Relay schedules jobs as `~/.config/systemd/user/relay-<slug>-<id>.{service,timer}` units that catch up exactly one missed run after boot via `Persistent=true`.

**Architecture:** New module `crates/relay-scheduler/src/systemd_driver.rs` implementing the existing `SchedulerDriver` trait (`install` / `uninstall` / `list`). A pure helper module `schedule_translate.rs` converts 5-field cron syntax to systemd `OnCalendar=` strings. The Linux branch of `factory::default_driver()` swaps from `CronDriver` to `SystemdDriver`. `CronDriver` stays in-tree for tests and as a non-systemd fallback. No GUI or schema changes.

**Tech Stack:** Rust 2021, `anyhow`, `tempfile` (already in dev-deps), the existing `CommandRunner` mock pattern. No new crates.

**Spec:** `docs/superpowers/specs/2026-04-29-systemd-driver-design.md`

---

## File structure

| File | Purpose |
|------|---------|
| **Create** `crates/relay-scheduler/src/schedule_translate.rs` | Pure functions: `cron_to_oncalendar(&str) -> Result<String, TranslateError>`, `slug_for(name: &str) -> String`, plus their tests. No I/O, no driver state. |
| **Create** `crates/relay-scheduler/src/systemd_driver.rs` | `SystemdDriver<R>` struct, unit-file rendering, `SchedulerDriver` impl, mock-runner tests. |
| **Modify** `crates/relay-scheduler/src/lib.rs` | Add `pub mod schedule_translate;` and `pub mod systemd_driver;`, re-export `SystemdDriver`. |
| **Modify** `crates/relay-scheduler/src/factory.rs` | Linux branch returns `SystemdDriver` instead of `CronDriver`. |

The `relay-scheduler` crate is the only crate that changes. `relay-core`, `relay-run`, the GUI, and the SQLite schema are untouched.

## Parallelism notes for subagent-driven-development

- Task 1 (schedule_translate module) and Task 2 (slug helper, also in schedule_translate) **can run in parallel** — different functions in the same file. If dispatched in parallel, the second subagent merges its addition rather than overwriting; coordinate by giving each subagent only its own function to add.
- Task 3 (rendering) requires Tasks 1+2 done.
- Tasks 4–6 (driver methods) require Task 3 done. They each modify the same `systemd_driver.rs` and **must run sequentially**.
- Task 7 (factory wiring) requires Tasks 4–6 done.
- Task 8 (manual smoke test) requires Task 7 done.

---

## Task 1: cron→OnCalendar translation (`cron_to_oncalendar`)

**Files:**
- Create: `crates/relay-scheduler/src/schedule_translate.rs`
- Test: same file, `#[cfg(test)] mod tests`

- [ ] **Step 1.1: Create the module file with `TranslateError` and a failing test**

Create `crates/relay-scheduler/src/schedule_translate.rs`:

```rust
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranslateError {
    WrongFieldCount(usize),
    Unsupported { field: &'static str, value: String },
}

impl fmt::Display for TranslateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongFieldCount(n) => write!(f, "cron must have 5 fields, got {n}"),
            Self::Unsupported { field, value } => {
                write!(f, "unsupported {field} expression: {value}")
            }
        }
    }
}

impl std::error::Error for TranslateError {}

pub fn cron_to_oncalendar(_cron: &str) -> Result<String, TranslateError> {
    unimplemented!()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_at_fixed_time() {
        assert_eq!(
            cron_to_oncalendar("30 6 * * *").unwrap(),
            "*-*-* 06:30:00"
        );
    }
}
```

Add to `crates/relay-scheduler/src/lib.rs`:

```rust
pub mod schedule_translate;
```

(Place under the existing `pub mod cron_driver;` line, alphabetical ordering not enforced in this crate.)

- [ ] **Step 1.2: Run the test — expect panic**

```bash
cd ~/dev/relay && cargo test -p relay-scheduler schedule_translate::tests::daily_at_fixed_time
```

Expected: test panics on `unimplemented!()`.

- [ ] **Step 1.3: Implement minimal pass for the daily case**

Replace the `cron_to_oncalendar` body:

```rust
pub fn cron_to_oncalendar(cron: &str) -> Result<String, TranslateError> {
    let fields: Vec<&str> = cron.split_whitespace().collect();
    if fields.len() != 5 {
        return Err(TranslateError::WrongFieldCount(fields.len()));
    }
    let [minute, hour, dom, month, dow] = [fields[0], fields[1], fields[2], fields[3], fields[4]];

    let dow_part = translate_dow(dow)?;
    let month_part = translate_month(month)?;
    let dom_part = translate_dom(dom)?;
    let time_part = translate_time(hour, minute)?;

    // Format: "[Dow ]YYYY-MM-DD HH:MM:SS" — systemd accepts wildcards as "*".
    let date = format!("*-{month_part}-{dom_part}");
    let line = match dow_part.as_deref() {
        Some(d) => format!("{d} {date} {time_part}"),
        None => format!("{date} {time_part}"),
    };
    Ok(line)
}

fn translate_time(hour: &str, minute: &str) -> Result<String, TranslateError> {
    let h = translate_field(hour, "hour", 0, 23)?;
    let m = translate_field(minute, "minute", 0, 59)?;
    Ok(format!("{h}:{m}:00"))
}

fn translate_dom(s: &str) -> Result<String, TranslateError> {
    translate_field(s, "day-of-month", 1, 31)
}

fn translate_month(s: &str) -> Result<String, TranslateError> {
    translate_field(s, "month", 1, 12)
}

fn translate_dow(s: &str) -> Result<Option<String>, TranslateError> {
    if s == "*" {
        return Ok(None);
    }
    // cron dow: 0=Sun..6=Sat (and 7=Sun); systemd: Sun..Sat
    if let Some(range) = s.split_once('-') {
        let start = parse_dow(range.0)?;
        let end = parse_dow(range.1)?;
        return Ok(Some(format!("{start}..{end}")));
    }
    if s.contains(',') {
        let parts: Result<Vec<_>, _> = s.split(',').map(parse_dow).collect();
        return Ok(Some(parts?.join(",")));
    }
    Ok(Some(parse_dow(s)?))
}

fn parse_dow(s: &str) -> Result<&'static str, TranslateError> {
    match s.trim() {
        "0" | "7" | "Sun" => Ok("Sun"),
        "1" | "Mon" => Ok("Mon"),
        "2" | "Tue" => Ok("Tue"),
        "3" | "Wed" => Ok("Wed"),
        "4" | "Thu" => Ok("Thu"),
        "5" | "Fri" => Ok("Fri"),
        "6" | "Sat" => Ok("Sat"),
        other => Err(TranslateError::Unsupported {
            field: "day-of-week",
            value: other.to_string(),
        }),
    }
}

/// Translate a single numeric field (with `*`, plain int, or `*/N` step).
fn translate_field(
    s: &str,
    field: &'static str,
    min: u32,
    max: u32,
) -> Result<String, TranslateError> {
    if s == "*" {
        return Ok("*".into());
    }
    if let Some(step) = s.strip_prefix("*/") {
        let n: u32 = step.parse().map_err(|_| TranslateError::Unsupported {
            field,
            value: s.to_string(),
        })?;
        if n == 0 {
            return Err(TranslateError::Unsupported {
                field,
                value: s.to_string(),
            });
        }
        return Ok(format!("0/{n}"));
    }
    let n: u32 = s.parse().map_err(|_| TranslateError::Unsupported {
        field,
        value: s.to_string(),
    })?;
    if n < min || n > max {
        return Err(TranslateError::Unsupported {
            field,
            value: s.to_string(),
        });
    }
    Ok(format!("{n:02}"))
}
```

- [ ] **Step 1.4: Run the daily test, expect PASS**

```bash
cargo test -p relay-scheduler schedule_translate::tests::daily_at_fixed_time
```

- [ ] **Step 1.5: Add table-driven tests covering every production schedule shape**

Append to the `mod tests` block:

```rust
#[test]
fn weekdays_at_9am() {
    assert_eq!(
        cron_to_oncalendar("0 9 * * 1-5").unwrap(),
        "Mon..Fri *-*-* 09:00:00"
    );
}

#[test]
fn every_15_minutes() {
    assert_eq!(
        cron_to_oncalendar("*/15 * * * *").unwrap(),
        "*-*-* *:0/15:00"
    );
}

#[test]
fn monthly_first_at_2am() {
    assert_eq!(
        cron_to_oncalendar("0 2 1 * *").unwrap(),
        "*-*-01 02:00:00"
    );
}

#[test]
fn yearly_jan_1_at_midnight() {
    assert_eq!(
        cron_to_oncalendar("0 0 1 1 *").unwrap(),
        "*-01-01 00:00:00"
    );
}

#[test]
fn sunday_at_midnight() {
    assert_eq!(
        cron_to_oncalendar("0 0 * * 0").unwrap(),
        "Sun *-*-* 00:00:00"
    );
}

#[test]
fn rejects_wrong_field_count() {
    assert!(matches!(
        cron_to_oncalendar("0 9 * *"),
        Err(TranslateError::WrongFieldCount(4))
    ));
}

#[test]
fn rejects_named_month_range() {
    assert!(matches!(
        cron_to_oncalendar("0 9 * JAN-MAR *"),
        Err(TranslateError::Unsupported { field: "month", .. })
    ));
}

#[test]
fn rejects_step_zero() {
    assert!(matches!(
        cron_to_oncalendar("*/0 * * * *"),
        Err(TranslateError::Unsupported { field: "minute", .. })
    ));
}

#[test]
fn rejects_out_of_range_hour() {
    assert!(matches!(
        cron_to_oncalendar("0 25 * * *"),
        Err(TranslateError::Unsupported { field: "hour", .. })
    ));
}
```

Note that `*/15` for minutes hits the wildcard-hour case. The minute field becomes `0/15`, the hour field becomes `*`, so the time portion is `*:0/15:00`. The `translate_time` helper as written produces `*:0/15:00` because `translate_field("*", ...)` returns `"*"` and `translate_field("*/15", ...)` returns `"0/15"`. Verify this in the next step.

- [ ] **Step 1.6: Run all schedule_translate tests**

```bash
cargo test -p relay-scheduler schedule_translate::
```

Expected: all 10 tests pass. If `every_15_minutes` fails because `translate_time` puts a literal `00` in the wildcard position, fix `translate_time` to keep `"*"` when `translate_field` returns `"*"`:

```rust
fn translate_time(hour: &str, minute: &str) -> Result<String, TranslateError> {
    let h = translate_field(hour, "hour", 0, 23)?;
    let m = translate_field(minute, "minute", 0, 59)?;
    Ok(format!("{h}:{m}:00"))
}
```

(The format above already passes `"*"` through unchanged because `translate_field` returns it verbatim. The only padding happens for parsed integers.)

- [ ] **Step 1.7: Commit**

```bash
git add crates/relay-scheduler/src/schedule_translate.rs crates/relay-scheduler/src/lib.rs
git commit -m "feat(scheduler): add cron→OnCalendar translation helper"
```

---

## Task 2: Slug helper (`slug_for`)

**Files:**
- Modify: `crates/relay-scheduler/src/schedule_translate.rs` (append)

- [ ] **Step 2.1: Add a failing test**

Append to the `mod tests` block in `schedule_translate.rs`:

```rust
#[test]
fn slug_lowercases_and_dashes() {
    assert_eq!(slug_for("Metrics Daily"), "metrics-daily");
}

#[test]
fn slug_collapses_runs_of_punctuation() {
    assert_eq!(slug_for("foo  --  bar!!"), "foo-bar");
}

#[test]
fn slug_trims_leading_trailing_dashes() {
    assert_eq!(slug_for("__weekly__"), "weekly");
}

#[test]
fn slug_handles_unicode() {
    // Non-ASCII becomes dashes; we want filesystem-safe output.
    assert_eq!(slug_for("Café Job"), "caf-job");
}

#[test]
fn slug_empty_input_returns_unnamed() {
    assert_eq!(slug_for(""), "unnamed");
    assert_eq!(slug_for("???"), "unnamed");
}
```

Run: `cargo test -p relay-scheduler schedule_translate::tests::slug` — expect compile error (`slug_for` undefined).

- [ ] **Step 2.2: Implement `slug_for`**

Append to `schedule_translate.rs` above the `#[cfg(test)]` block:

```rust
/// Lowercase, ASCII-only, dash-separated slug for use in systemd unit names.
/// Output matches `[a-z0-9-]+` and is never empty (returns `"unnamed"` if input slugs to empty).
pub fn slug_for(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut last_was_dash = true; // suppress leading dashes
    for ch in name.chars() {
        let mapped: Option<char> = if ch.is_ascii_alphanumeric() {
            Some(ch.to_ascii_lowercase())
        } else {
            None
        };
        match mapped {
            Some(c) => {
                out.push(c);
                last_was_dash = false;
            }
            None => {
                if !last_was_dash {
                    out.push('-');
                    last_was_dash = true;
                }
            }
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "unnamed".into()
    } else {
        out
    }
}
```

- [ ] **Step 2.3: Run slug tests, expect all pass**

```bash
cargo test -p relay-scheduler schedule_translate::tests::slug
```

- [ ] **Step 2.4: Commit**

```bash
git add crates/relay-scheduler/src/schedule_translate.rs
git commit -m "feat(scheduler): add slug_for helper for systemd unit names"
```

---

## Task 3: Unit file rendering

**Files:**
- Create: `crates/relay-scheduler/src/systemd_driver.rs`
- Modify: `crates/relay-scheduler/src/lib.rs`

- [ ] **Step 3.1: Create the file with rendering helpers and a failing test**

Create `crates/relay-scheduler/src/systemd_driver.rs`:

```rust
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
    }
}
```

Add `pub mod systemd_driver;` to `crates/relay-scheduler/src/lib.rs` after the `pub mod schedule_translate;` line. Add `pub use systemd_driver::SystemdDriver;` to the re-export block.

- [ ] **Step 3.2: Run the rendering tests, expect PASS**

```bash
cargo test -p relay-scheduler systemd_driver::tests::service_contains
cargo test -p relay-scheduler systemd_driver::tests::timer_contains
```

- [ ] **Step 3.3: Commit**

```bash
git add crates/relay-scheduler/src/systemd_driver.rs crates/relay-scheduler/src/lib.rs
git commit -m "feat(scheduler): scaffold SystemdDriver with unit file rendering"
```

---

## Task 4: `SystemdDriver::install`

**Files:**
- Modify: `crates/relay-scheduler/src/systemd_driver.rs`

- [ ] **Step 4.1: Add the mock runner and a failing install test**

Append to the `mod tests` block in `systemd_driver.rs`:

```rust
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct MockRunner {
    calls: Arc<Mutex<Vec<Vec<String>>>>,
    fail_on: Option<String>, // substring; if a call's joined argv contains it, return code 1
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
        Ok(crate::driver::CmdOutput {
            stdout: String::new(),
            stderr: if code == 0 { String::new() } else { "mock error".into() },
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
        },
        tmp.path().to_path_buf(),
    );
    let job = sample("abc-123", "metrics-daily", "30 6 * * *");
    driver
        .install(&job, Path::new("/usr/bin/relay-run"))
        .unwrap();

    let svc = tmp.path().join("relay-metrics-daily-abc-123.service");
    let tmr = tmp.path().join("relay-metrics-daily-abc-123.timer");
    assert!(svc.exists(), "service file missing");
    assert!(tmr.exists(), "timer file missing");

    let svc_content = std::fs::read_to_string(&svc).unwrap();
    assert!(svc_content.contains("ExecStart=/usr/bin/relay-run metrics-daily"));

    let tmr_content = std::fs::read_to_string(&tmr).unwrap();
    assert!(tmr_content.contains("OnCalendar=*-*-* 06:30:00"));

    let c = calls.lock().unwrap();
    let argv: Vec<Vec<&str>> = c.iter().map(|v| v.iter().map(String::as_str).collect()).collect();
    assert!(
        argv.iter().any(|a| a == &vec!["systemctl", "--user", "daemon-reload"]),
        "missing daemon-reload call: {argv:?}"
    );
    assert!(
        argv.iter().any(|a| a
            == &vec![
                "systemctl",
                "--user",
                "enable",
                "--now",
                "relay-metrics-daily-abc-123.timer",
            ]),
        "missing enable --now call: {argv:?}"
    );
}
```

Run: `cargo test -p relay-scheduler systemd_driver::tests::install_writes_files` — expect compile error: `install` not implemented for `SystemdDriver`.

- [ ] **Step 4.2: Implement `SchedulerDriver` for `SystemdDriver` with `install`**

Append to `systemd_driver.rs` (above the `#[cfg(test)]` block):

```rust
fn write_atomic(path: &Path, contents: &str) -> Result<()> {
    let tmp = path.with_extension(format!(
        "{}.tmp",
        path.extension().and_then(|s| s.to_str()).unwrap_or("")
    ));
    std::fs::write(&tmp, contents).with_context(|| format!("write {:?}", tmp))?;
    std::fs::rename(&tmp, path).with_context(|| format!("rename to {:?}", path))?;
    Ok(())
}

impl<R: CommandRunner> SchedulerDriver for SystemdDriver<R> {
    fn install(&self, job: &Job, runner_path: &Path) -> Result<()> {
        std::fs::create_dir_all(&self.unit_dir).context("create unit dir")?;

        let oncalendar = cron_to_oncalendar(&job.cron)
            .map_err(|e| anyhow::anyhow!("translate cron {:?}: {e}", job.cron))?;
        let basename = self.unit_basename(job);

        let svc = render_service(job, runner_path);
        let tmr = render_timer(job, &oncalendar, &basename);

        write_atomic(&self.service_path(job), &svc)?;
        write_atomic(&self.timer_path(job), &tmr)?;

        let reload = self
            .runner
            .run("systemctl", &["--user", "daemon-reload"], None)?;
        if reload.code != 0 {
            bail!("systemctl --user daemon-reload failed: {}", reload.stderr);
        }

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

    fn uninstall(&self, _job_uuid: &str) -> Result<()> {
        unimplemented!("Task 5")
    }

    fn list(&self) -> Result<Vec<InstalledEntry>> {
        unimplemented!("Task 6")
    }
}
```

- [ ] **Step 4.3: Run the install test, expect PASS**

```bash
cargo test -p relay-scheduler systemd_driver::tests::install_writes_files
```

- [ ] **Step 4.4: Add a failure-mode test**

Append to `mod tests`:

```rust
#[test]
fn install_returns_err_when_enable_fails() {
    let tmp = tempfile::tempdir().unwrap();
    let driver = SystemdDriver::new(
        MockRunner {
            calls: Arc::new(Mutex::new(vec![])),
            fail_on: Some("enable".into()),
        },
        tmp.path().to_path_buf(),
    );
    let job = sample("abc-123", "metrics-daily", "30 6 * * *");
    let err = driver
        .install(&job, Path::new("/usr/bin/relay-run"))
        .unwrap_err();
    assert!(err.to_string().contains("enable"), "got: {err}");
    // Files remain on disk so user can debug.
    assert!(tmp.path().join("relay-metrics-daily-abc-123.timer").exists());
}

#[test]
fn install_returns_err_for_unsupported_cron() {
    let tmp = tempfile::tempdir().unwrap();
    let driver = SystemdDriver::new(
        MockRunner {
            calls: Arc::new(Mutex::new(vec![])),
            fail_on: None,
        },
        tmp.path().to_path_buf(),
    );
    let job = sample("abc-123", "weird", "0 9 * JAN *"); // named month
    let err = driver
        .install(&job, Path::new("/usr/bin/relay-run"))
        .unwrap_err();
    assert!(err.to_string().contains("translate cron"), "got: {err}");
    // No files written when translation fails.
    assert!(!tmp.path().join("relay-weird-abc-123.timer").exists());
}
```

The "no files written when translation fails" assertion requires that translation runs **before** any file write — verify the `install` body matches that order. Currently the order is: `cron_to_oncalendar` → `render_*` → `write_atomic`, which is correct.

Run: `cargo test -p relay-scheduler systemd_driver::tests::install_returns_err`

Expected: both pass.

- [ ] **Step 4.5: Commit**

```bash
git add crates/relay-scheduler/src/systemd_driver.rs
git commit -m "feat(scheduler): SystemdDriver::install writes units and enables timer"
```

---

## Task 5: `SystemdDriver::uninstall`

**Files:**
- Modify: `crates/relay-scheduler/src/systemd_driver.rs`

- [ ] **Step 5.1: Add a failing uninstall test**

Append to `mod tests`:

```rust
#[test]
fn uninstall_disables_and_removes_files() {
    let tmp = tempfile::tempdir().unwrap();
    let calls = Arc::new(Mutex::new(vec![]));
    let driver = SystemdDriver::new(
        MockRunner {
            calls: calls.clone(),
            fail_on: None,
        },
        tmp.path().to_path_buf(),
    );
    let job = sample("abc-123", "metrics-daily", "30 6 * * *");
    driver
        .install(&job, Path::new("/usr/bin/relay-run"))
        .unwrap();
    calls.lock().unwrap().clear(); // discard install calls so we only assert on uninstall

    driver.uninstall("abc-123").unwrap();

    assert!(!tmp.path().join("relay-metrics-daily-abc-123.service").exists());
    assert!(!tmp.path().join("relay-metrics-daily-abc-123.timer").exists());

    let argv: Vec<Vec<String>> = calls.lock().unwrap().clone();
    assert!(
        argv.iter().any(|a| a.iter().any(|s| s == "disable")),
        "missing disable call: {argv:?}"
    );
    assert!(
        argv.iter().any(|a| a == &vec![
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
        },
        tmp.path().to_path_buf(),
    );
    // No install — nothing on disk. Uninstall must not error.
    driver.uninstall("does-not-exist").unwrap();
}
```

The second test relies on `uninstall` finding the file by uuid via a directory scan (the uuid alone tells us nothing about the slug). Implementation must:
1. Scan `unit_dir` for `relay-*-<uuid>.timer`.
2. If found, derive basename from filename, run `systemctl --user disable --now <basename>.timer` (ignore failure), `fs::remove_file` both, then `daemon-reload`.
3. If not found, return `Ok(())`.

Run: `cargo test -p relay-scheduler systemd_driver::tests::uninstall` — expect compile/runtime fail (still `unimplemented!`).

- [ ] **Step 5.2: Implement `uninstall`**

Replace the `uninstall` body:

```rust
fn uninstall(&self, job_uuid: &str) -> Result<()> {
    let suffix = format!("-{job_uuid}.timer");
    let mut basename: Option<String> = None;
    if let Ok(entries) = std::fs::read_dir(&self.unit_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("relay-") && name.ends_with(&suffix) {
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
    let _ = std::fs::remove_file(&svc);
    let _ = std::fs::remove_file(&tmr);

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
```

- [ ] **Step 5.3: Run uninstall tests, expect PASS**

```bash
cargo test -p relay-scheduler systemd_driver::tests::uninstall
```

- [ ] **Step 5.4: Commit**

```bash
git add crates/relay-scheduler/src/systemd_driver.rs
git commit -m "feat(scheduler): SystemdDriver::uninstall disables and removes units"
```

---

## Task 6: `SystemdDriver::list`

**Files:**
- Modify: `crates/relay-scheduler/src/systemd_driver.rs`

- [ ] **Step 6.1: Add a failing list test**

Append to `mod tests`:

```rust
#[test]
fn list_parses_marker_comments_from_timer_files() {
    let tmp = tempfile::tempdir().unwrap();
    let driver = SystemdDriver::new(
        MockRunner {
            calls: Arc::new(Mutex::new(vec![])),
            fail_on: None,
        },
        tmp.path().to_path_buf(),
    );
    let job_a = sample("abc-123", "metrics-daily", "30 6 * * *");
    let job_b = sample("def-456", "weekly-summary", "0 9 * * 1");
    driver.install(&job_a, Path::new("/bin/true")).unwrap();
    driver.install(&job_b, Path::new("/bin/true")).unwrap();

    // Drop a non-Relay file in the dir; it must be ignored.
    std::fs::write(tmp.path().join("user-thing.timer"), "[Timer]\nOnCalendar=daily\n").unwrap();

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
        },
        unit_dir,
    );
    assert_eq!(driver.list().unwrap(), Vec::<InstalledEntry>::new());
}
```

Run: `cargo test -p relay-scheduler systemd_driver::tests::list_` — expect runtime fail (`unimplemented!`).

- [ ] **Step 6.2: Implement `list`**

Replace the `list` body:

```rust
fn list(&self) -> Result<Vec<InstalledEntry>> {
    let mut out = Vec::new();
    let entries = match std::fs::read_dir(&self.unit_dir) {
        Ok(e) => e,
        Err(_) => return Ok(out),
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = match path.file_name().and_then(|n| n.to_str()) {
            Some(n) if n.starts_with("relay-") && n.ends_with(".timer") => n.to_string(),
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
        if !id.is_empty() {
            out.push(InstalledEntry {
                job_uuid: id,
                name: job_name,
                cron,
            });
        } else {
            // Filename matched but no Relay marker — skip silently.
            let _ = name;
        }
    }
    Ok(out)
}
```

- [ ] **Step 6.3: Run list tests, expect PASS**

```bash
cargo test -p relay-scheduler systemd_driver::tests::list_
```

- [ ] **Step 6.4: Commit**

```bash
git add crates/relay-scheduler/src/systemd_driver.rs
git commit -m "feat(scheduler): SystemdDriver::list parses marker comments"
```

---

## Task 7: Wire `SystemdDriver` into the Linux factory branch

**Files:**
- Modify: `crates/relay-scheduler/src/factory.rs`

- [ ] **Step 7.1: Replace the Linux branch**

Open `crates/relay-scheduler/src/factory.rs` and replace the file contents with:

```rust
use crate::driver::{RealCommandRunner, SchedulerDriver};
use anyhow::Result;

pub fn default_driver() -> Result<Box<dyn SchedulerDriver>> {
    #[cfg(target_os = "linux")]
    {
        let cfg = directories::ProjectDirs::from("", "", "")
            .map(|p| p.config_dir().to_path_buf())
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from))
            .or_else(|| {
                std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config"))
            })
            .ok_or_else(|| anyhow::anyhow!("cannot resolve config dir"))?;
        let unit_dir = cfg.join("systemd").join("user");
        return Ok(Box::new(crate::systemd_driver::SystemdDriver::new(
            RealCommandRunner,
            unit_dir,
        )));
    }
    #[cfg(target_os = "macos")]
    {
        let home = directories::UserDirs::new().ok_or_else(|| anyhow::anyhow!("no home dir"))?;
        let dir = home.home_dir().join("Library/LaunchAgents");
        return Ok(Box::new(crate::launchd_driver::LaunchdDriver::new(
            crate::RealCommandRunner,
            dir,
        )));
    }
    #[cfg(target_os = "windows")]
    {
        return Ok(Box::new(
            crate::task_scheduler_driver::TaskSchedulerDriver::new(crate::RealCommandRunner),
        ));
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        anyhow::bail!("unsupported platform");
    }
}
```

`directories::ProjectDirs::from("", "", "")` returns `~/.config` on Linux. The fallbacks (`XDG_CONFIG_HOME`, `HOME/.config`) cover unusual environments.

The Linux branch no longer references `cron_driver`. `CronDriver` itself stays exported from `lib.rs` so the existing cron-driver tests continue to compile.

- [ ] **Step 7.2: Run the full crate test suite**

```bash
cargo test -p relay-scheduler
```

Expected: every test in `cron_driver`, `launchd_driver`, `task_scheduler_driver`, `schedule_translate`, and `systemd_driver` passes. If `cron_driver` tests now fail because the factory dropped the import, they should not — `cron_driver::tests` constructs `CronDriver` directly, not through the factory.

- [ ] **Step 7.3: Build the workspace**

```bash
cargo build --workspace
```

Expected: clean build, no warnings introduced by this change.

- [ ] **Step 7.4: Commit**

```bash
git add crates/relay-scheduler/src/factory.rs
git commit -m "feat(scheduler): wire SystemdDriver as the Linux default driver"
```

---

## Task 8: Manual smoke test on the dev machine

**Files:** none (manual verification per the spec's Acceptance Criteria).

This task is not parallelizable and does not run as a subagent. The maintainer executes it.

- [ ] **Step 8.1: Build and reinstall locally**

```bash
source ~/.cargo/env && cd ~/dev/relay && pnpm tauri build
sudo dpkg -i ~/dev/relay/target/release/bundle/deb/Relay_0.1.3_amd64.deb
```

- [ ] **Step 8.2: Manual crontab cleanup (one-time, dev-only)**

The legacy `# BEGIN relay: …` / `# END relay: …` block must be removed from your user crontab before launching v0.2 to avoid double-firing during the migration window:

```bash
crontab -e
```

Delete every line between `# BEGIN relay: <uuid>` and `# END relay: <uuid>` markers (inclusive). Save and exit. Confirm with:

```bash
crontab -l | grep -i relay
```

Expected: no output.

- [ ] **Step 8.3: Create a 5-minute test job in the GUI**

Open Relay. Add a new job named `systemd-smoke` with cron `*/5 * * * *`, prompt path pointing to any existing prompt, enabled.

Verify on disk:

```bash
ls ~/.config/systemd/user/relay-systemd-smoke-*
systemctl --user list-timers | grep relay-systemd-smoke
```

Expected: both files present, timer shows a `NEXT` time within the next 5 minutes.

- [ ] **Step 8.4: Verify catch-up-on-boot semantic**

Set the cron to a time about 2 minutes in the past (e.g., if it's 14:32, set `30 14 * * *`). Save. Then:

```bash
sudo systemctl reboot
```

After login, within ~30 seconds:

```bash
journalctl --user -u relay-systemd-smoke-* --since "5 minutes ago"
systemctl --user list-timers | grep relay-systemd-smoke  # next fire should be tomorrow
```

Expected: one fire logged shortly after boot (the catch-up), then the next fire is scheduled for the same time tomorrow. **Not** multiple fires for every missed slot during the off period.

- [ ] **Step 8.5: Delete the test job and verify cleanup**

Delete `systemd-smoke` in the GUI. Then:

```bash
ls ~/.config/systemd/user/ | grep relay-systemd-smoke
systemctl --user list-timers | grep relay-systemd-smoke
```

Expected: no output from either.

- [ ] **Step 8.6: Final tag and release**

If smoke test passes, bump `Cargo.toml` and `tauri.conf.json` to `0.2.0`, commit, tag, push:

```bash
git commit -am "chore: bump to v0.2.0 (systemd driver)"
git tag v0.2.0
git push origin main --tags
```

`release.yml` will produce the `.deb`.

---

## Self-review notes (filled by author)

- **Spec coverage:** Each spec section maps to tasks: cron→OnCalendar (Task 1), slug (Task 2), unit rendering (Task 3), install/uninstall/list lifecycle (Tasks 4/5/6), factory dispatch (Task 7), acceptance criteria (Task 8 manual smoke).
- **Placeholders:** None. Every step has executable code, exact paths, and expected output.
- **Type consistency:** `MockRunner`, `sample()`, `SystemdDriver`, `InstalledEntry`, `CmdOutput`, `CommandRunner` are all named identically across tasks. Method names (`install`, `uninstall`, `list`) match the trait in `driver.rs`.
- **No-terminal-commands rule check:** Task 8.2 (manual crontab cleanup) is dev-only, scoped explicitly per the spec's Non-goals exception. Tasks 8.1 and 8.6 are dev-side build/release commands, not end-user setup.
