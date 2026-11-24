//! Mechanical digests (spec §4.2, §7.2 step 4): short day / week / month
//! summaries Kronloop writes from its own tables, with no model call.
//!
//! A digest holds only facts Kronloop records itself: how many runs, which
//! jobs, their results, deferred runs, how many memory files changed, how
//! many notes and proposals were raised. Nothing a bot wrote (its output,
//! its memory, its file names) is copied in. Digest files are Kronloop-owned
//! and written with `safe_write`, never through the post-run commit.
//!
//! Days are UTC days, as in the run heatmap (`db.rs`). Day digests are
//! `digests/day/YYYY-MM-DD.md`, week digests `digests/week/YYYY-Www.md`
//! (ISO week), month digests `digests/month/YYYY-MM.md`: the names the
//! loader reads.

use super::frontmatter::{self, Frontmatter};
use super::limits::{DIGEST_DAY, DIGEST_MONTH, DIGEST_WEEK};
use super::manifest::real_dir;
use super::Trust;
use crate::db::Repo;
use crate::kronbot::memory::{read_optional, safe_write};
use crate::kronbot::Kronbot;
use crate::paths::Dirs;
use crate::run::Disposition;
use crate::{CoreError, CoreResult};
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// How far back `close_days` looks for days with events. Day digests older
/// than 30 days are aged out by sleep (spec §7.2 step 5), so older days are
/// not written in the first place: the same bound as
/// [`DAY_DIGEST_KEEP_DAYS`], or sleep would write a day and age it out again
/// every night.
pub const CLOSE_LOOKBACK_DAYS: i64 = DAY_DIGEST_KEEP_DAYS;

/// Day digests of days more than this many days before today move to the
/// archive (spec §7.2 step 5).
pub const DAY_DIGEST_KEEP_DAYS: i64 = 30;

/// Week digests of weeks that ended more than this many weeks ago move to
/// the archive (spec §7.2 step 5).
pub const WEEK_DIGEST_KEEP_WEEKS: i64 = 12;

const DAY_MS: i64 = 86_400_000;

/// Longest job name shown in a digest line.
const JOB_NAME_CHARS: usize = 40;

/// One run of the day, as Kronloop recorded it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayRun {
    /// The job's name (owner-set), or the trigger for a run without a job
    /// (`consolidation`, `chat`, `test`, …).
    pub job: String,
    pub disposition: Disposition,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    /// `runs.source_trust`; `None` for a run nobody classified.
    pub source_trust: Option<Trust>,
}

/// Everything Kronloop knows about one day of one bot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DayEvents {
    /// Runs that started that day, oldest first (deferred ones included).
    pub runs: Vec<DayRun>,
    /// Distinct memory files with a revision that day.
    pub files_changed: usize,
    pub notes_raised: usize,
    pub proposals_raised: usize,
    /// The latest event time of the day (epoch ms): the digest's
    /// `covered_until`.
    pub covered_until: i64,
}

/// Worse is larger: `owner` < `clean` < `exposed` < `external`.
fn trust_order(t: Trust) -> u8 {
    match t {
        Trust::Owner => 0,
        Trust::Clean => 1,
        Trust::Exposed => 2,
        Trust::External => 3,
    }
}

fn worst(a: Trust, b: Trust) -> Trust {
    if trust_order(b) > trust_order(a) {
        b
    } else {
        a
    }
}

/// A run that never started its CLI exposes nothing.
fn ran(d: Disposition) -> bool {
    !matches!(
        d,
        Disposition::DeferredBotBusy
            | Disposition::DeferredHostBusy
            | Disposition::DeferredSecretsLocked
            | Disposition::SkippedUnchanged
    )
}

/// The worst trust of the day's runs. A run that ran without a label is
/// `exposed` (nobody classified it); no runs is `clean`.
pub fn day_trust(events: &DayEvents) -> Trust {
    events
        .runs
        .iter()
        .filter(|r| ran(r.disposition))
        .map(|r| match r.source_trust {
            Some(Trust::Owner) => Trust::Clean,
            Some(t) => t,
            None => Trust::Exposed,
        })
        .fold(Trust::Clean, worst)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Ok,
    Failed,
    Running,
    Deferred,
    Skipped,
}

fn outcome(r: &DayRun) -> (Outcome, String) {
    match r.disposition {
        Disposition::DeferredBotBusy
        | Disposition::DeferredHostBusy
        | Disposition::DeferredSecretsLocked => (Outcome::Deferred, "deferred".into()),
        Disposition::SkippedUnchanged => (Outcome::Skipped, "skipped".into()),
        Disposition::ProbeFailed => (Outcome::Failed, "probe failed".into()),
        Disposition::Interrupted => (Outcome::Failed, "interrupted".into()),
        Disposition::Executed => {
            if r.timed_out {
                (Outcome::Failed, "timed out".into())
            } else {
                match r.exit_code {
                    Some(0) => (Outcome::Ok, "ok".into()),
                    Some(c) => (Outcome::Failed, format!("exit {c}")),
                    None => (Outcome::Running, "running".into()),
                }
            }
        }
    }
}

/// An owner-set name on one line, at most [`JOB_NAME_CHARS`].
fn one_line(name: &str) -> String {
    let flat: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    let flat = if flat.is_empty() { "job".into() } else { flat };
    cut_chars(&flat, JOB_NAME_CHARS)
}

/// `s` cut to at most `max` characters, ending in `…` when cut.
fn cut_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn more_line(n: usize) -> String {
    format!("- and {n} more {}\n", if n == 1 { "job" } else { "jobs" })
}

/// The one-line summary of a day (the first body line of its digest; week
/// and month digests are built from these lines).
fn summary_line(events: &DayEvents) -> String {
    let count = |o: Outcome| events.runs.iter().filter(|r| outcome(r).0 == o).count();
    let executed = events.runs.len() - count(Outcome::Deferred) - count(Outcome::Skipped);
    let mut parts = vec![format!(
        "{}: {} ok, {} failed",
        plural(executed, "run", "runs"),
        count(Outcome::Ok),
        count(Outcome::Failed)
    )];
    if count(Outcome::Running) > 0 {
        parts.push(format!("{} running", count(Outcome::Running)));
    }
    if count(Outcome::Deferred) > 0 {
        parts.push(format!("{} deferred", count(Outcome::Deferred)));
    }
    if count(Outcome::Skipped) > 0 {
        parts.push(format!("{} skipped", count(Outcome::Skipped)));
    }
    parts.push(format!(
        "{} changed",
        plural(events.files_changed, "memory file", "memory files")
    ));
    parts.push(format!(
        "{} and {} raised",
        plural(events.notes_raised, "note", "notes"),
        plural(events.proposals_raised, "proposal", "proposals")
    ));
    format!("{}.", parts.join("; "))
}

fn digest_frontmatter(title: String, trust: Trust, covered_until: i64) -> Frontmatter {
    Frontmatter {
        title: Some(title),
        source_trust: Some(trust),
        covered_until: Some(covered_until),
        ..Frontmatter::default()
    }
}

/// The day digest file: frontmatter (`title`, `source_trust`,
/// `covered_until`), a heading, the summary line, then one line per job
/// with its results. At most 600 characters; jobs that do not fit are
/// counted in a last line.
pub fn mechanical_day_digest(day: NaiveDate, events: &DayEvents) -> String {
    let date = day.format("%Y-%m-%d").to_string();
    let fm = digest_frontmatter(
        format!("Day {date}"),
        day_trust(events),
        events.covered_until,
    );
    let head = format!("# {date}\n{}\n", summary_line(events));

    // Results per job, in first-run order.
    let mut jobs: Vec<(String, Vec<(String, usize)>)> = Vec::new();
    for r in &events.runs {
        let name = one_line(&r.job);
        let word = outcome(r).1;
        let idx = match jobs.iter().position(|(n, _)| *n == name) {
            Some(i) => i,
            None => {
                jobs.push((name, Vec::new()));
                jobs.len() - 1
            }
        };
        let words = &mut jobs[idx].1;
        match words.iter_mut().find(|(w, _)| *w == word) {
            Some((_, n)) => *n += 1,
            None => words.push((word, 1)),
        }
    }
    let lines: Vec<String> = jobs
        .iter()
        .map(|(name, words)| {
            let results: Vec<String> = words
                .iter()
                .map(|(w, n)| {
                    if *n == 1 {
                        w.clone()
                    } else {
                        format!("{w} ×{n}")
                    }
                })
                .collect();
            format!("- {name}: {}\n", results.join(", "))
        })
        .collect();

    let base = frontmatter::render(&fm, &head);
    let len = |s: &str| s.chars().count();
    let mut body = head.clone();
    let mut used = len(&base);
    for (i, line) in lines.iter().enumerate() {
        let left = lines.len() - i - 1;
        let more = if left > 0 { len(&more_line(left)) } else { 0 };
        if used + len(line) + more <= DIGEST_DAY {
            body.push_str(line);
            used += len(line);
        } else {
            body.push_str(&more_line(lines.len() - i));
            break;
        }
    }
    let text = frontmatter::render(&fm, &body);
    if len(&text) <= DIGEST_DAY {
        text
    } else {
        // Only a very long summary can get here; keep the frontmatter whole.
        let room = DIGEST_DAY.saturating_sub(len(&base) - len(&head));
        frontmatter::render(&fm, &format!("{}\n", cut_chars(head.trim_end(), room - 1)))
    }
}

/// A week or month digest: a heading and one line per lower digest, every
/// line cut evenly when the whole would pass `limit`.
fn rollup(title: String, heading: &str, parts: &[Part], limit: usize) -> String {
    let trust = parts.iter().map(|p| p.trust).fold(Trust::Clean, worst);
    let covered = parts.iter().map(|p| p.covered_until).max().unwrap_or(0);
    let fm = digest_frontmatter(title, trust, covered);
    let head = format!("# {heading}\n");
    let base = frontmatter::render(&fm, &head).chars().count();
    let lines: Vec<String> = parts
        .iter()
        .map(|p| format!("- {}: {}", p.label, p.summary))
        .collect();
    let total: usize = lines.iter().map(|l| l.chars().count() + 1).sum();
    let mut body = head;
    if base + total <= limit {
        for l in &lines {
            body.push_str(l);
            body.push('\n');
        }
    } else {
        let per = (limit.saturating_sub(base) / lines.len().max(1)).saturating_sub(1);
        for l in &lines {
            body.push_str(&cut_chars(l, per));
            body.push('\n');
        }
    }
    frontmatter::render(&fm, &body)
}

/// A lower digest as read back for a week or month.
struct Part {
    label: String,
    summary: String,
    trust: Trust,
    covered_until: i64,
}

/// Reads one day digest: its summary (the first body line that is not a
/// heading), its trust (`external` when absent: fail closed, as the loader
/// does) and its `covered_until`.
fn read_part(path: &Path, label: String) -> CoreResult<Option<Part>> {
    let Some(text) = read_optional(path)? else {
        return Ok(None);
    };
    let (fm, body) = frontmatter::parse(&text).unwrap_or((Frontmatter::default(), text));
    let summary = body
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .unwrap_or("no summary")
        .to_string();
    Ok(Some(Part {
        label,
        summary,
        trust: fm.source_trust.unwrap_or(Trust::External),
        covered_until: fm.covered_until.unwrap_or(0),
    }))
}

/// `covered_until` of an existing digest; `None` when absent or unreadable
/// (the digest is then written again).
fn covered_until_of(path: &Path) -> Option<i64> {
    let text = read_optional(path).ok()??;
    frontmatter::parse(&text).ok()?.0.covered_until
}

fn utc_day(ms: i64) -> Option<NaiveDate> {
    DateTime::<Utc>::from_timestamp_millis(ms).map(|d| d.date_naive())
}

fn day_start_ms(day: NaiveDate) -> i64 {
    day.and_hms_opt(0, 0, 0)
        .expect("midnight exists")
        .and_utc()
        .timestamp_millis()
}

/// The last millisecond of a UTC day.
pub fn day_end_ms(day: NaiveDate) -> i64 {
    day_start_ms(day) + DAY_MS - 1
}

/// A day is closed once its digest's `covered_until` reaches the end of
/// that day (spec §7.1). `close_days` sets that mark on the first call
/// after the day is over.
pub fn is_day_closed(day: NaiveDate, covered_until: Option<i64>) -> bool {
    covered_until.is_some_and(|c| c >= day_end_ms(day))
}

/// The date of a day digest file name (`YYYY-MM-DD.md`).
pub fn day_of_digest_name(name: &str) -> Option<NaiveDate> {
    let stem = name.strip_suffix(".md")?;
    (stem.len() == 10)
        .then(|| NaiveDate::parse_from_str(stem, "%Y-%m-%d").ok())
        .flatten()
}

/// The last day (Sunday) of a week digest file name (`YYYY-Www.md`).
fn last_day_of_week_name(name: &str) -> Option<NaiveDate> {
    let stem = name.strip_suffix(".md")?;
    let (year, week) = stem.split_once("-W")?;
    if year.len() != 4 || week.len() != 2 {
        return None;
    }
    NaiveDate::from_isoywd_opt(year.parse().ok()?, week.parse().ok()?, chrono::Weekday::Sun)
}

/// `text` with a `source_trust` in its frontmatter: an aged-out digest
/// without one is marked `external` (fail closed, as the loader reads it).
fn with_source_trust(text: &str) -> String {
    match frontmatter::parse(text) {
        Ok((fm, _)) if fm.source_trust.is_some() => text.to_string(),
        Ok((mut fm, body)) => {
            fm.source_trust = Some(Trust::External);
            frontmatter::render(&fm, &body)
        }
        Err(_) => frontmatter::render(
            &Frontmatter {
                source_trust: Some(Trust::External),
                ..Frontmatter::default()
            },
            text,
        ),
    }
}

/// Spec §7.2 step 5, the digest half: day digests of days more than
/// [`DAY_DIGEST_KEEP_DAYS`] before `now`'s day and week digests of weeks
/// that ended more than [`WEEK_DIGEST_KEEP_WEEKS`] weeks before it move to
/// `archive/<month of now>/digests/{day,week}/`. Nothing is deleted: a name
/// already taken by other text in the archive gets 4 hex added. Month
/// digests stay. Returns (old path, archive path), relative to `memory/`.
/// Takes no lock: sleep already holds the bot lock.
pub fn age_out_digests(dirs: &Dirs, bot_id: &str, now: i64) -> CoreResult<Vec<(String, String)>> {
    let today = utc_day(now).ok_or_else(|| CoreError::Validation {
        field: "now".into(),
        message: format!("{now} is not a time"),
    })?;
    let month = month_stem(today);
    let memory = dirs.kronbot_memory_dir(bot_id);
    let day_cut = today - chrono::Duration::days(DAY_DIGEST_KEEP_DAYS);
    let week_cut = today - chrono::Duration::weeks(WEEK_DIGEST_KEEP_WEEKS);
    let old = |sub: &str, name: &str| match sub {
        "day" => day_of_digest_name(name).is_some_and(|d| d < day_cut),
        _ => last_day_of_week_name(name).is_some_and(|d| d < week_cut),
    };
    let mut moved = Vec::new();
    for sub in ["day", "week"] {
        let dir = match real_dir(&memory, &["digests", sub], false) {
            Ok(dir) => dir,
            Err(CoreError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        let mut names: Vec<String> = std::fs::read_dir(&dir)?
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| old(sub, n))
            .collect();
        names.sort();
        if names.is_empty() {
            continue;
        }
        let target = real_dir(&memory, &["archive", &month, "digests", sub], true)?;
        for name in names {
            let Some(text) = read_optional(&dir.join(&name))? else {
                continue;
            };
            let text = with_source_trust(&text);
            let mut out = name.clone();
            if read_optional(&target.join(&out))?.is_some_and(|t| t != text) {
                let hex = uuid::Uuid::new_v4().simple().to_string();
                out = format!("{}-{}.md", name.trim_end_matches(".md"), &hex[..4]);
            }
            safe_write(&target.join(&out), &text)?;
            std::fs::remove_file(dir.join(&name))?;
            moved.push((
                format!("digests/{sub}/{name}"),
                format!("archive/{month}/digests/{sub}/{out}"),
            ));
        }
    }
    Ok(moved)
}

fn week_stem(day: NaiveDate) -> String {
    let w = day.iso_week();
    format!("{}-W{:02}", w.year(), w.week())
}

fn month_stem(day: NaiveDate) -> String {
    day.format("%Y-%m").to_string()
}

type RunRow = (
    Option<String>,
    String,
    i64,
    Option<i64>,
    Option<i32>,
    bool,
    String,
    Option<String>,
);

fn parse_disposition(s: &str) -> Disposition {
    match s {
        "deferred_bot_busy" => Disposition::DeferredBotBusy,
        "deferred_host_busy" => Disposition::DeferredHostBusy,
        "deferred_secrets_locked" => Disposition::DeferredSecretsLocked,
        "skipped_unchanged" => Disposition::SkippedUnchanged,
        "probe_failed" => Disposition::ProbeFailed,
        "interrupted" => Disposition::Interrupted,
        _ => Disposition::Executed,
    }
}

impl Repo {
    /// The day's events of `bot_id` from Kronloop's own tables: runs that
    /// started in `[from, to)` and revisions, notes and proposals created
    /// in it, grouped by UTC day.
    async fn events_by_day(
        &self,
        bot_id: &str,
        from: i64,
        to: i64,
    ) -> CoreResult<BTreeMap<NaiveDate, DayEvents>> {
        let mut days: BTreeMap<NaiveDate, DayEvents> = BTreeMap::new();
        let touch = |days: &mut BTreeMap<NaiveDate, DayEvents>, day_ms: i64, at: i64| {
            let day = utc_day(day_ms)?;
            let e = days.entry(day).or_default();
            e.covered_until = e.covered_until.max(at);
            Some(day)
        };

        let runs: Vec<RunRow> = sqlx::query_as(
            "SELECT j.name, r.trigger, r.started_at, r.ended_at, r.exit_code, r.timed_out, \
             r.disposition, r.source_trust FROM runs r LEFT JOIN jobs j ON j.id = r.job_id \
             WHERE r.kronbot_id = ?1 AND r.started_at >= ?2 AND r.started_at < ?3 \
             ORDER BY r.started_at, r.id",
        )
        .bind(bot_id)
        .bind(from)
        .bind(to)
        .fetch_all(&self.pool)
        .await?;
        for (job, trigger, started, ended, exit_code, timed_out, disposition, trust) in runs {
            let at = ended.unwrap_or(started).max(started);
            if let Some(day) = touch(&mut days, started, at) {
                days.entry(day).or_default().runs.push(DayRun {
                    job: job.unwrap_or(trigger),
                    disposition: parse_disposition(&disposition),
                    exit_code,
                    timed_out,
                    source_trust: trust.as_deref().and_then(Trust::parse),
                });
            }
        }

        let revisions: Vec<(String, i64)> = sqlx::query_as(
            "SELECT file, created_at FROM kronbot_memory_revisions \
             WHERE kronbot_id = ?1 AND created_at >= ?2 AND created_at < ?3",
        )
        .bind(bot_id)
        .bind(from)
        .bind(to)
        .fetch_all(&self.pool)
        .await?;
        let mut files: BTreeMap<NaiveDate, BTreeSet<String>> = BTreeMap::new();
        for (file, at) in revisions {
            if let Some(day) = touch(&mut days, at, at) {
                files.entry(day).or_default().insert(file);
            }
        }
        for (day, set) in files {
            days.entry(day).or_default().files_changed = set.len();
        }

        let notes: Vec<(i64,)> = sqlx::query_as(
            "SELECT created_at FROM memory_notes \
             WHERE target_scope = ?1 AND created_at >= ?2 AND created_at < ?3",
        )
        .bind(super::notes::bot_scope(bot_id))
        .bind(from)
        .bind(to)
        .fetch_all(&self.pool)
        .await?;
        for (at,) in notes {
            if let Some(day) = touch(&mut days, at, at) {
                days.entry(day).or_default().notes_raised += 1;
            }
        }

        let proposals: Vec<(i64,)> = sqlx::query_as(
            "SELECT created_at FROM memory_proposals \
             WHERE kronbot_id = ?1 AND created_at >= ?2 AND created_at < ?3",
        )
        .bind(bot_id)
        .bind(from)
        .bind(to)
        .fetch_all(&self.pool)
        .await?;
        for (at,) in proposals {
            if let Some(day) = touch(&mut days, at, at) {
                days.entry(day).or_default().proposals_raised += 1;
            }
        }
        Ok(days)
    }

    /// Writes or extends the day digest of every day (within the last
    /// [`CLOSE_LOOKBACK_DAYS`]) that has events after its digest's
    /// `covered_until`, then writes the week and month digests of those days
    /// again from the day digests. Returns the written paths, relative to
    /// `memory/`. Takes no lock: the caller (the end of a layout 2 run, or
    /// sleep) already holds the bot lock. Layout 2 only; a bot with memory
    /// off gets nothing written.
    pub async fn close_days(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        now: i64,
    ) -> CoreResult<Vec<String>> {
        let current = self.get_kronbot(&bot.id).await?;
        if !current.memory_enabled {
            return Ok(Vec::new());
        }
        if current.memory_layout != 2 {
            return Err(CoreError::Validation {
                field: "memory_layout".into(),
                message: "digests are written for layout 2 bots only".into(),
            });
        }
        let today = utc_day(now).ok_or_else(|| CoreError::Validation {
            field: "now".into(),
            message: format!("{now} is not a time"),
        })?;
        let from = day_start_ms(today - chrono::Duration::days(CLOSE_LOOKBACK_DAYS));
        let to = now.saturating_add(1);
        let days = self.events_by_day(&bot.id, from, to).await?;

        let memory = dirs.kronbot_memory_dir(&bot.id);
        let mut written = Vec::new();
        let mut weeks: BTreeSet<String> = BTreeSet::new();
        let mut months: BTreeSet<String> = BTreeSet::new();
        for (day, events) in &days {
            let stem = day.format("%Y-%m-%d").to_string();
            let dir = real_dir(&memory, &["digests", "day"], true)?;
            let path = dir.join(format!("{stem}.md"));
            // A day that is over gets its closing mark (spec §7.1): its
            // digest covers it to the end, so a late event is not lost.
            let mut events = events.clone();
            if now > day_end_ms(*day) {
                events.covered_until = events.covered_until.max(day_end_ms(*day));
            }
            if covered_until_of(&path).is_some_and(|c| c >= events.covered_until) {
                continue;
            }
            safe_write(&path, &mechanical_day_digest(*day, &events))?;
            written.push(format!("digests/day/{stem}.md"));
            weeks.insert(week_stem(*day));
            months.insert(month_stem(*day));
        }
        if written.is_empty() {
            return Ok(written);
        }

        // Every day digest on disk, by date, for the rollups.
        let day_dir = real_dir(&memory, &["digests", "day"], true)?;
        let mut on_disk: Vec<NaiveDate> = std::fs::read_dir(&day_dir)?
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().into_string().ok())
            .filter_map(|n| {
                let stem = n.strip_suffix(".md")?;
                (stem.len() == 10)
                    .then(|| NaiveDate::parse_from_str(stem, "%Y-%m-%d").ok())
                    .flatten()
            })
            .collect();
        on_disk.sort();
        let parts_of = |pick: &dyn Fn(NaiveDate) -> bool| -> CoreResult<Vec<Part>> {
            let mut parts = Vec::new();
            for day in on_disk.iter().copied().filter(|d| pick(*d)) {
                let stem = day.format("%Y-%m-%d").to_string();
                let label = day.format("%a %Y-%m-%d").to_string();
                if let Some(p) = read_part(&day_dir.join(format!("{stem}.md")), label)? {
                    parts.push(p);
                }
            }
            Ok(parts)
        };

        let week_dir = real_dir(&memory, &["digests", "week"], true)?;
        for week in &weeks {
            let parts = parts_of(&|d| week_stem(d) == *week)?;
            let text = rollup(format!("Week {week}"), week, &parts, DIGEST_WEEK);
            safe_write(&week_dir.join(format!("{week}.md")), &text)?;
            written.push(format!("digests/week/{week}.md"));
        }
        let month_dir = real_dir(&memory, &["digests", "month"], true)?;
        for month in &months {
            let parts = parts_of(&|d| month_stem(d) == *month)?;
            let text = rollup(format!("Month {month}"), month, &parts, DIGEST_MONTH);
            safe_write(&month_dir.join(format!("{month}.md")), &text)?;
            written.push(format!("digests/month/{month}.md"));
        }
        Ok(written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::index::test_support::{ms, Fixture};

    fn run(job: &str, exit: Option<i32>, trust: Option<Trust>) -> DayRun {
        DayRun {
            job: job.into(),
            disposition: Disposition::Executed,
            exit_code: exit,
            timed_out: false,
            source_trust: trust,
        }
    }

    fn date(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    /// A layout 2 fixture with one job of the bot.
    async fn layout2() -> (Fixture, String) {
        let f = Fixture::new().await;
        sqlx::query("UPDATE kronbots SET memory_layout = 2 WHERE id = ?1")
            .bind(&f.bot.id)
            .execute(&f.repo.pool)
            .await
            .unwrap();
        let job =
            crate::memory::settings::tests::make_job(&f.repo, &f.dirs, "nightly-report").await;
        (f, job.id)
    }

    async fn add_run(f: &Fixture, job_id: &str, started: &str, exit: i32, trust: &str) {
        let at = ms(started);
        sqlx::query(
            "INSERT INTO runs (id,job_id,kronbot_id,trigger,started_at,ended_at,exit_code,log_path,source_trust) \
             VALUES (?1,?2,?3,'scheduled',?4,?5,?6,'x.log',?7)",
        )
        .bind(uuid::Uuid::now_v7().to_string())
        .bind(job_id)
        .bind(&f.bot.id)
        .bind(at)
        .bind(at + 60_000)
        .bind(exit)
        .bind(trust)
        .execute(&f.repo.pool)
        .await
        .unwrap();
    }

    fn read(f: &Fixture, rel: &str) -> String {
        std::fs::read_to_string(f.memory_dir().join(rel)).unwrap()
    }

    #[test]
    fn day_digest_from_events_within_600() {
        let mut events = DayEvents {
            runs: vec![
                run("nightly-report", Some(0), Some(Trust::Clean)),
                run("nightly-report", Some(0), Some(Trust::Exposed)),
                run("backup", Some(2), Some(Trust::Clean)),
                DayRun {
                    disposition: Disposition::DeferredBotBusy,
                    ..run("backup", None, None)
                },
            ],
            files_changed: 2,
            notes_raised: 1,
            proposals_raised: 0,
            covered_until: ms("2026-11-19T22:00:00Z"),
        };
        let text = mechanical_day_digest(date("2026-11-19"), &events);
        assert!(text.chars().count() <= DIGEST_DAY, "{text}");
        let (fm, body) = frontmatter::parse(&text).unwrap();
        assert_eq!(fm.covered_until, Some(ms("2026-11-19T22:00:00Z")));
        // The deferred run ran nothing; the worst run that ran is exposed.
        assert_eq!(fm.source_trust, Some(Trust::Exposed));
        assert!(
            body.contains("3 runs: 2 ok, 1 failed; 1 deferred"),
            "{body}"
        );
        assert!(body.contains("2 memory files changed"), "{body}");
        assert!(body.contains("- nightly-report: ok ×2"), "{body}");
        assert!(body.contains("- backup: exit 2, deferred"), "{body}");

        // Many jobs with long names: still within 600, the rest counted.
        events.runs = (0..60)
            .map(|i| {
                run(
                    &format!("job number {i} with a very long name indeed"),
                    Some(i % 3),
                    None,
                )
            })
            .collect();
        let text = mechanical_day_digest(date("2026-11-19"), &events);
        assert!(
            text.chars().count() <= DIGEST_DAY,
            "{}",
            text.chars().count()
        );
        assert!(text.contains("more jobs"), "{text}");
        let (fm, _) = frontmatter::parse(&text).unwrap();
        assert_eq!(
            fm.source_trust,
            Some(Trust::Exposed),
            "unlabelled runs are exposed"
        );

        // No runs: clean.
        let quiet = DayEvents {
            notes_raised: 3,
            covered_until: 1,
            ..DayEvents::default()
        };
        let (fm, _) =
            frontmatter::parse(&mechanical_day_digest(date("2026-11-19"), &quiet)).unwrap();
        assert_eq!(fm.source_trust, Some(Trust::Clean));
    }

    #[tokio::test]
    async fn late_event_extends_digest_covered_until() {
        let (f, job) = layout2().await;
        add_run(&f, &job, "2026-11-19T21:00:00Z", 0, "clean").await;
        let written = f
            .repo
            .close_days(&f.dirs, &f.bot, ms("2026-11-19T22:00:00Z"))
            .await
            .unwrap();
        assert!(
            written.contains(&"digests/day/2026-11-19.md".to_string()),
            "{written:?}"
        );
        let (fm, body) = frontmatter::parse(&read(&f, "digests/day/2026-11-19.md")).unwrap();
        assert_eq!(fm.covered_until, Some(ms("2026-11-19T21:01:00Z")));
        assert!(body.contains("1 run: 1 ok"), "{body}");

        // Nothing new: nothing written.
        let again = f
            .repo
            .close_days(&f.dirs, &f.bot, ms("2026-11-19T22:30:00Z"))
            .await
            .unwrap();
        assert!(again.is_empty(), "{again:?}");

        // A late event at 23:10 extends the same day's digest.
        add_run(&f, &job, "2026-11-19T23:10:00Z", 1, "external").await;
        let written = f
            .repo
            .close_days(&f.dirs, &f.bot, ms("2026-11-19T23:30:00Z"))
            .await
            .unwrap();
        assert!(
            written.contains(&"digests/day/2026-11-19.md".to_string()),
            "{written:?}"
        );
        let text = read(&f, "digests/day/2026-11-19.md");
        assert!(text.chars().count() <= DIGEST_DAY);
        let (fm, body) = frontmatter::parse(&text).unwrap();
        assert_eq!(fm.covered_until, Some(ms("2026-11-19T23:11:00Z")));
        assert_eq!(fm.source_trust, Some(Trust::External));
        assert!(body.contains("2 runs: 1 ok, 1 failed"), "{body}");
        assert!(body.contains("- nightly-report: ok, exit 1"), "{body}");
    }

    #[tokio::test]
    async fn week_closed_from_days() {
        let (f, job) = layout2().await;
        // ISO week 2026-W47 runs Mon 16 to Sun 22 November.
        add_run(&f, &job, "2026-11-16T09:00:00Z", 0, "clean").await;
        add_run(&f, &job, "2026-11-17T09:00:00Z", 3, "exposed").await;
        add_run(&f, &job, "2026-11-18T09:00:00Z", 0, "clean").await;
        let written = f
            .repo
            .close_days(&f.dirs, &f.bot, ms("2026-11-18T12:00:00Z"))
            .await
            .unwrap();
        for rel in [
            "digests/day/2026-11-16.md",
            "digests/day/2026-11-17.md",
            "digests/day/2026-11-18.md",
            "digests/week/2026-W47.md",
            "digests/month/2026-11.md",
        ] {
            assert!(written.contains(&rel.to_string()), "{rel} in {written:?}");
        }
        let week = read(&f, "digests/week/2026-W47.md");
        assert!(week.chars().count() <= DIGEST_WEEK);
        let (fm, body) = frontmatter::parse(&week).unwrap();
        assert_eq!(fm.source_trust, Some(Trust::Exposed), "worst of its days");
        assert_eq!(fm.covered_until, Some(ms("2026-11-18T09:01:00Z")));
        assert!(
            body.contains("- Mon 2026-11-16: 1 run: 1 ok, 0 failed"),
            "{body}"
        );
        assert!(
            body.contains("- Tue 2026-11-17: 1 run: 0 ok, 1 failed"),
            "{body}"
        );
        assert!(body.contains("- Wed 2026-11-18: 1 run: 1 ok"), "{body}");
        let month = read(&f, "digests/month/2026-11.md");
        assert!(month.chars().count() <= DIGEST_MONTH);
        assert!(month.contains("2026-11-17"), "{month}");

        // A new day in the same week closes the week again from all its days.
        add_run(&f, &job, "2026-11-19T09:00:00Z", 0, "clean").await;
        f.repo
            .close_days(&f.dirs, &f.bot, ms("2026-11-19T12:00:00Z"))
            .await
            .unwrap();
        let (_, body) = frontmatter::parse(&read(&f, "digests/week/2026-W47.md")).unwrap();
        assert_eq!(
            body.matches("\n- ").count() + usize::from(body.starts_with("- ")),
            4,
            "{body}"
        );

        // Many days with long summaries stay within the week limit.
        let parts: Vec<Part> = (0..7)
            .map(|i| Part {
                label: format!("Day {i}"),
                summary: "x".repeat(400),
                trust: Trust::Clean,
                covered_until: i,
            })
            .collect();
        let text = rollup("Week 2026-W47".into(), "2026-W47", &parts, DIGEST_WEEK);
        assert!(
            text.chars().count() <= DIGEST_WEEK,
            "{}",
            text.chars().count()
        );
        assert_eq!(frontmatter::parse(&text).unwrap().0.covered_until, Some(6));
    }

    #[tokio::test]
    async fn close_days_is_refused_on_layout_1() {
        let f = Fixture::new().await;
        assert!(f.repo.close_days(&f.dirs, &f.bot, 0).await.is_err());
    }
}
