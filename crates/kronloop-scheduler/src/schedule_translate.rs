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
    Ok(Some(parse_dow(s)?.to_string()))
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

/// Translate a single numeric field (with `*`, plain int, `*/N` step,
/// `A-B` range, or a comma-list of ints/ranges).
/// Step values are not range-validated against the field cardinality;
/// `*/35` for minutes is accepted and emits `0/35`.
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
    if s.contains(',') {
        let parts: Result<Vec<_>, _> = s
            .split(',')
            .map(|part| translate_element(part, field, min, max))
            .collect();
        return Ok(parts?.join(","));
    }
    translate_element(s, field, min, max)
}

/// One element of a (possibly comma-separated) numeric field: a plain int
/// (`7` → `07`) or an inclusive range (`1-5` → systemd `01..05`).
fn translate_element(
    s: &str,
    field: &'static str,
    min: u32,
    max: u32,
) -> Result<String, TranslateError> {
    if let Some((a, b)) = s.split_once('-') {
        let start = parse_in_range(a, field, min, max)?;
        let end = parse_in_range(b, field, min, max)?;
        if start > end {
            return Err(TranslateError::Unsupported {
                field,
                value: s.to_string(),
            });
        }
        return Ok(format!("{start:02}..{end:02}"));
    }
    let n = parse_in_range(s, field, min, max)?;
    Ok(format!("{n:02}"))
}

fn parse_in_range(s: &str, field: &'static str, min: u32, max: u32) -> Result<u32, TranslateError> {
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
    Ok(n)
}

/// Lowercase, ASCII-only, dash-separated slug for use in systemd unit names.
/// Output matches `[a-z0-9-]+` and is never empty (returns `"unnamed"` if input slugs to empty).
///
/// The slug is capped at 200 bytes so that the full unit filename
/// `relay-<slug>-<uuid>.timer` stays under the 255-byte Linux filename limit.
pub fn slug_for(name: &str) -> String {
    // relay-(6) + slug + -(1) + uuid(36) + .timer(6) must stay under 255 bytes,
    // the common Linux filename limit. Cap slug at 200 bytes for headroom.
    const MAX_SLUG_BYTES: usize = 200;

    let mut out = String::with_capacity(name.len().min(MAX_SLUG_BYTES));
    let mut last_was_dash = true; // start as-if-after-dash so leading non-alnum chars are skipped
    for ch in name.chars() {
        let mapped: Option<char> = if ch.is_ascii_alphanumeric() {
            Some(ch.to_ascii_lowercase())
        } else {
            None
        };
        match mapped {
            Some(c) => {
                if out.len() == MAX_SLUG_BYTES {
                    break;
                }
                out.push(c);
                last_was_dash = false;
            }
            None => {
                if !last_was_dash {
                    if out.len() == MAX_SLUG_BYTES {
                        break;
                    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_at_fixed_time() {
        assert_eq!(cron_to_oncalendar("30 6 * * *").unwrap(), "*-*-* 06:30:00");
    }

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
        assert_eq!(cron_to_oncalendar("0 2 1 * *").unwrap(), "*-*-01 02:00:00");
    }

    #[test]
    fn yearly_jan_1_at_midnight() {
        assert_eq!(cron_to_oncalendar("0 0 1 1 *").unwrap(), "*-01-01 00:00:00");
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
            Err(TranslateError::Unsupported {
                field: "minute",
                ..
            })
        ));
    }

    #[test]
    fn rejects_out_of_range_hour() {
        assert!(matches!(
            cron_to_oncalendar("0 25 * * *"),
            Err(TranslateError::Unsupported { field: "hour", .. })
        ));
    }

    #[test]
    fn quarterly_month_list() {
        // The brain-review-quarterly incident cron: must match the
        // hand-authored unit byte-for-byte so reconcile doesn't churn it.
        assert_eq!(
            cron_to_oncalendar("35 10 1 1,4,7,10 *").unwrap(),
            "*-01,04,07,10-01 10:35:00"
        );
    }

    #[test]
    fn comma_separated_dom_list() {
        assert_eq!(
            cron_to_oncalendar("0 9 1,15 * *").unwrap(),
            "*-*-01,15 09:00:00"
        );
    }

    #[test]
    fn numeric_month_range() {
        assert_eq!(
            cron_to_oncalendar("0 9 1 1-3 *").unwrap(),
            "*-01..03-01 09:00:00"
        );
    }

    #[test]
    fn dom_list_with_range() {
        assert_eq!(
            cron_to_oncalendar("0 9 1-3,6 * *").unwrap(),
            "*-*-01..03,06 09:00:00"
        );
    }

    #[test]
    fn rejects_out_of_range_month_in_list() {
        assert!(matches!(
            cron_to_oncalendar("0 9 * 1,13 *"),
            Err(TranslateError::Unsupported { field: "month", .. })
        ));
    }

    #[test]
    fn rejects_reversed_numeric_range() {
        assert!(matches!(
            cron_to_oncalendar("0 9 * 5-1 *"),
            Err(TranslateError::Unsupported { field: "month", .. })
        ));
    }

    #[test]
    fn rejects_named_value_in_list() {
        assert!(matches!(
            cron_to_oncalendar("0 9 * 1,FEB *"),
            Err(TranslateError::Unsupported { field: "month", .. })
        ));
    }

    #[test]
    fn comma_separated_dow_list() {
        assert_eq!(
            cron_to_oncalendar("0 9 * * 1,3,5").unwrap(),
            "Mon,Wed,Fri *-*-* 09:00:00"
        );
    }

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

    #[test]
    fn slug_caps_at_200_bytes() {
        let long = "a".repeat(500);
        let slug = slug_for(&long);
        assert!(
            slug.len() <= 200,
            "slug should be capped at 200 bytes, got {}",
            slug.len()
        );
        assert!(
            slug.chars().all(|c| c.is_ascii_lowercase()),
            "all chars should be ascii lowercase"
        );
    }

    #[test]
    fn slug_cap_strips_trailing_dash_after_truncation() {
        // 199 alnum chars + a non-alnum + more alnum chars: cap should hit on the dash position
        // and the post-loop strip should remove it.
        let mut input = "a".repeat(199);
        input.push('!'); // would emit a dash
        input.push_str("bbb");
        let slug = slug_for(&input);
        assert!(
            !slug.ends_with('-'),
            "trailing dash must be stripped, got {slug:?}"
        );
        assert!(slug.len() <= 200);
    }

    #[test]
    fn slug_unicode_adjacent_to_ascii_produces_single_dash() {
        // "féb" — é is one non-alnum unit, collapses to one dash → "f-b"
        assert_eq!(slug_for("féb"), "f-b");
    }
}
