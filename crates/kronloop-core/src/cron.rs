use crate::errors::{CoreError, CoreResult};
use chrono::{DateTime, Utc};
use std::str::FromStr;

/// Accept a 5-field cron expression as used by Unix cron and Task Scheduler
/// normal-case configs. The `cron` crate requires 6 or 7 fields, so we
/// prepend "0" seconds and append "*" year before parsing.
///
/// Additionally, the `cron` crate does not accept `0` for Sunday in the
/// day-of-week position; we normalize it to `7` (which the crate does accept).
fn to_six_field(expr: &str) -> CoreResult<String> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return Err(CoreError::Cron("empty expression".into()));
    }
    let fields: Vec<&str> = trimmed.split_whitespace().collect();
    let n = fields.len();
    if n != 5 {
        return Err(CoreError::Cron(format!(
            "expected 5 fields (min hour dom mon dow), got {n}"
        )));
    }
    // Normalize dow: Unix cron allows 0=Sunday; the `cron` crate requires 7 or SUN.
    let dow = if fields[4] == "0" { "7" } else { fields[4] };
    Ok(format!(
        "0 {} {} {} {} {} *",
        fields[0], fields[1], fields[2], fields[3], dow
    ))
}

pub fn validate_expression(expr: &str) -> CoreResult<()> {
    let normalized = to_six_field(expr)?;
    cron::Schedule::from_str(&normalized).map_err(|e| CoreError::Cron(e.to_string()))?;
    Ok(())
}

pub fn next_fire_after(expr: &str, anchor: DateTime<Utc>) -> CoreResult<DateTime<Utc>> {
    let normalized = to_six_field(expr)?;
    let schedule =
        cron::Schedule::from_str(&normalized).map_err(|e| CoreError::Cron(e.to_string()))?;
    schedule
        .after(&anchor)
        .next()
        .ok_or_else(|| CoreError::Cron("no future fire".into()))
}
