//! Device time (owner decision 2026-11-27): the one place the memory code
//! turns an instant (epoch ms) into a calendar day or month, or a day back
//! into instants. Days and months are local days and months of the device,
//! read from the device at the moment of the call (`chrono::Local`).
//!
//! Stored instants (epoch ms, RFC 3339 frontmatter, audit `ts`) and
//! durations in milliseconds do not go through here: they are the same in
//! every zone.
//!
//! A local day is not always 24 hours (clock changes), so the end of a day is
//! the start of the next day minus 1 ms. When local midnight does not exist
//! or is ambiguous, the day starts at its earliest valid instant.
//!
//! Debug builds read `KRONLOOP_FAKE_TZ_OFFSET_MIN` (a fixed offset east of
//! UTC in minutes, for example `60` or `-480`) so tests give the same result
//! in any zone; release builds always use the device zone.

use chrono::{
    DateTime, Duration, FixedOffset, Local, LocalResult, NaiveDate, NaiveTime, SecondsFormat,
    TimeZone, Utc,
};

/// The debug-only zone override, in minutes east of UTC.
pub const FAKE_TZ_ENV: &str = "KRONLOOP_FAKE_TZ_OFFSET_MIN";

/// The fixed offset tests set; `None` means the device zone.
fn fake_offset() -> Option<FixedOffset> {
    #[cfg(test)]
    {
        // Unit tests in this crate run in UTC unless a test picks another
        // offset for its own thread; the process environment is never touched.
        return TEST_OFFSET_MIN
            .with(|m| m.get())
            .and_then(offset_of_minutes);
    }
    #[cfg(all(debug_assertions, not(test)))]
    {
        return std::env::var(FAKE_TZ_ENV)
            .ok()
            .and_then(|v| parse_offset(&v));
    }
    #[allow(unreachable_code)]
    None
}

/// A zone override value: whole minutes east of UTC.
#[cfg_attr(not(debug_assertions), allow(dead_code))]
fn parse_offset(value: &str) -> Option<FixedOffset> {
    offset_of_minutes(value.trim().parse().ok()?)
}

fn offset_of_minutes(min: i32) -> Option<FixedOffset> {
    FixedOffset::east_opt(min.checked_mul(60)?)
}

#[cfg(test)]
thread_local! {
    static TEST_OFFSET_MIN: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(Some(0)) };
}

/// Unit tests only: the zone of this thread, in minutes east of UTC
/// (`None` is the device zone). Tests in this crate start at UTC.
#[cfg(test)]
pub(crate) fn set_test_offset_min(min: Option<i32>) {
    TEST_OFFSET_MIN.with(|m| m.set(min));
}

/// Unit tests only: runs one test in a real zone of the system tz database
/// (`chrono::Local` with `TZ=zone`), for clock-change days a fixed offset
/// cannot show. The parent test calls this and gets `false`: it has run
/// `test` (its full libtest path) again in a child process with `TZ` set and
/// checked that exactly that one test passed there. In the child this returns
/// `true` with this thread on the device zone, and the caller runs its body.
/// Without `/usr/share/zoneinfo/<zone>` the test is skipped with a message.
#[cfg(test)]
pub(crate) fn in_real_zone(zone: &str, test: &str) -> bool {
    const CHILD: &str = "KRONLOOP_TEST_REAL_ZONE";
    if std::env::var(CHILD).ok().as_deref() == Some(zone) {
        set_test_offset_min(None);
        return true;
    }
    let file = std::path::Path::new("/usr/share/zoneinfo").join(zone);
    if !file.is_file() {
        eprintln!("SKIPPED {test}: no tz database file {}", file.display());
        return false;
    }
    let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([test, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD, zone)
        .env("TZ", zone)
        .output()
        .expect("run the test in a child process");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.status.success() && text.contains("1 passed"),
        "{test} in TZ={zone}:\n{text}"
    );
    false
}

macro_rules! in_zone {
    ($f:ident($($arg:expr),*)) => {
        match fake_offset() {
            Some(z) => $f(&z, $($arg),*),
            None => $f(&Local, $($arg),*),
        }
    };
}

/// The local day of an instant.
pub fn day_of(ms: i64) -> Option<NaiveDate> {
    in_zone!(day_of_in(ms))
}

/// The first instant of a local day.
pub fn day_start_ms(day: NaiveDate) -> i64 {
    in_zone!(day_start_in(day))
}

/// The last millisecond of a local day.
pub fn day_end_ms(day: NaiveDate) -> i64 {
    in_zone!(day_end_in(day))
}

/// The first instant of the local day after the one `ms` falls on.
pub fn next_midnight_ms(ms: i64) -> Option<i64> {
    in_zone!(next_midnight_in(ms))
}

/// The local month of an instant, `YYYY-MM`.
pub fn month_of(ms: i64) -> Option<String> {
    in_zone!(month_of_in(ms))
}

/// The local day of a stored instant (never fails, unlike [`day_of`]).
pub fn date_of(t: &DateTime<Utc>) -> NaiveDate {
    in_zone!(date_in(t))
}

/// The local month of a stored instant, `YYYY-MM`.
pub fn month_of_time(t: &DateTime<Utc>) -> String {
    date_of(t).format("%Y-%m").to_string()
}

/// A local wall-time stamp for a folder name, `YYYYMMDD-HHMMSS`.
pub fn folder_stamp(t: &DateTime<Utc>) -> String {
    in_zone!(folder_stamp_in(t))
}

pub fn folder_stamp_in<Tz: TimeZone>(tz: &Tz, t: &DateTime<Utc>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    t.with_timezone(tz).format("%Y%m%d-%H%M%S").to_string()
}

/// An instant in local time for people to read, RFC 3339 with the local
/// offset and whole seconds (`2026-11-27T00:13:02+01:00`).
pub fn rfc3339_local(ms: i64) -> Option<String> {
    in_zone!(rfc3339_in(ms, SecondsFormat::Secs))
}

/// As [`rfc3339_local`] with milliseconds, for a time a person may paste
/// back exactly (`2026-11-27T00:13:02.500+01:00`).
pub fn rfc3339_local_ms(ms: i64) -> Option<String> {
    in_zone!(rfc3339_in(ms, SecondsFormat::Millis))
}

/// The stamp of a log line for people to read: local wall time with
/// milliseconds and the local offset (`2026-11-27 09:41:03.123 +01:00`).
/// Nothing parses it back; readers of a log split on `"] OUT "` / `"] ERR "` / `"] KRL "`.
pub fn log_stamp(ms: i64) -> Option<String> {
    in_zone!(log_stamp_in(ms))
}

/// Wall-clock hours and minutes in local time (`14:05`), for "answer by".
pub fn clock_hm(ms: i64) -> Option<String> {
    in_zone!(clock_hm_in(ms))
}

pub fn clock_hm_in<Tz: TimeZone>(tz: &Tz, ms: i64) -> Option<String>
where
    Tz::Offset: std::fmt::Display,
{
    let t: DateTime<Tz> = tz.timestamp_millis_opt(ms).single()?;
    Some(t.format("%H:%M").to_string())
}

pub fn log_stamp_in<Tz: TimeZone>(tz: &Tz, ms: i64) -> Option<String>
where
    Tz::Offset: std::fmt::Display,
{
    let t: DateTime<Tz> = tz.timestamp_millis_opt(ms).single()?;
    Some(t.format("%Y-%m-%d %H:%M:%S%.3f %:z").to_string())
}

pub fn day_of_in<Tz: TimeZone>(tz: &Tz, ms: i64) -> Option<NaiveDate> {
    Some(tz.timestamp_millis_opt(ms).single()?.date_naive())
}

pub fn date_in<Tz: TimeZone>(tz: &Tz, t: &DateTime<Utc>) -> NaiveDate {
    t.with_timezone(tz).date_naive()
}

pub fn day_start_in<Tz: TimeZone>(tz: &Tz, day: NaiveDate) -> i64 {
    let midnight = day.and_time(NaiveTime::MIN);
    match tz.from_local_datetime(&midnight) {
        LocalResult::Single(t) => t.timestamp_millis(),
        LocalResult::Ambiguous(a, b) => a.timestamp_millis().min(b.timestamp_millis()),
        LocalResult::None => {
            // Midnight falls in a gap: the first valid local minute of the day.
            for minute in 1..(24 * 60) {
                let at = midnight + Duration::minutes(minute);
                if let Some(t) = tz.from_local_datetime(&at).earliest() {
                    return t.timestamp_millis();
                }
            }
            // No valid minute at all (no real zone): use the offset at noon.
            let noon = day.and_hms_opt(12, 0, 0).expect("noon exists");
            let offset = tz
                .from_local_datetime(&noon)
                .earliest()
                .map(|t| t.timestamp_millis() - noon.and_utc().timestamp_millis())
                .unwrap_or(0);
            midnight.and_utc().timestamp_millis() + offset
        }
    }
}

pub fn day_end_in<Tz: TimeZone>(tz: &Tz, day: NaiveDate) -> i64 {
    match day.succ_opt() {
        Some(next) => day_start_in(tz, next) - 1,
        None => i64::MAX,
    }
}

pub fn next_midnight_in<Tz: TimeZone>(tz: &Tz, ms: i64) -> Option<i64> {
    let day = day_of_in(tz, ms)?;
    Some(day_start_in(tz, day.succ_opt()?))
}

pub fn month_of_in<Tz: TimeZone>(tz: &Tz, ms: i64) -> Option<String> {
    Some(day_of_in(tz, ms)?.format("%Y-%m").to_string())
}

pub fn rfc3339_in<Tz: TimeZone>(tz: &Tz, ms: i64, secs: SecondsFormat) -> Option<String>
where
    Tz::Offset: std::fmt::Display,
{
    let t: DateTime<Tz> = tz.timestamp_millis_opt(ms).single()?;
    Some(t.to_rfc3339_opts(secs, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tz(min: i32) -> FixedOffset {
        FixedOffset::east_opt(min * 60).unwrap()
    }

    fn date(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    /// The instant of a UTC wall time.
    fn utc(s: &str) -> i64 {
        DateTime::parse_from_rfc3339(s).unwrap().timestamp_millis()
    }

    #[test]
    fn days_and_midnights_in_fixed_offsets() {
        // (offset in minutes, local midnight of 2026-11-27 as an instant)
        for (min, midnight) in [
            (60, "2026-11-27T00:00:00+01:00"),
            (-480, "2026-11-27T00:00:00-08:00"),
            (345, "2026-11-27T00:00:00+05:45"),
            (0, "2026-11-27T00:00:00Z"),
        ] {
            let z = tz(min);
            let m = utc(midnight);
            assert_eq!(day_of_in(&z, m - 1), Some(date("2026-11-26")), "{min}");
            assert_eq!(day_of_in(&z, m), Some(date("2026-11-27")), "{min}");
            assert_eq!(day_start_in(&z, date("2026-11-27")), m, "{min}");
            assert_eq!(day_end_in(&z, date("2026-11-26")), m - 1, "{min}");
            assert_eq!(
                day_end_in(&z, date("2026-11-27")),
                m + 86_400_000 - 1,
                "{min}"
            );
            assert_eq!(next_midnight_in(&z, m - 1), Some(m), "{min}");
            assert_eq!(next_midnight_in(&z, m), Some(m + 86_400_000), "{min}");
            assert_eq!(month_of_in(&z, m - 1).as_deref(), Some("2026-11"), "{min}");
        }
    }

    #[test]
    fn utc_evening_is_next_local_day_east_and_same_day_west() {
        // 23:30 UTC on 26 November.
        let t = utc("2026-11-26T23:30:00Z");
        assert_eq!(day_of_in(&tz(60), t), Some(date("2026-11-27")));
        assert_eq!(day_of_in(&tz(-480), t), Some(date("2026-11-26")));
        assert_eq!(day_of_in(&tz(345), t), Some(date("2026-11-27")));
        // 18:00 UTC on 26 November is 23:45 in +05:45, 00:00 the next minute.
        let t = utc("2026-11-26T18:14:59.999Z");
        assert_eq!(day_of_in(&tz(345), t), Some(date("2026-11-26")));
        assert_eq!(day_of_in(&tz(345), t + 1), Some(date("2026-11-27")));
    }

    #[test]
    fn month_boundary_follows_local_time() {
        let t = utc("2026-11-30T23:30:00Z");
        assert_eq!(month_of_in(&tz(60), t).as_deref(), Some("2026-12"));
        assert_eq!(month_of_in(&tz(-480), t).as_deref(), Some("2026-11"));
    }

    #[test]
    fn rfc3339_shows_local_offset() {
        let t = utc("2026-11-26T23:13:02.500Z");
        assert_eq!(
            rfc3339_in(&tz(60), t, SecondsFormat::Secs).as_deref(),
            Some("2026-11-27T00:13:02+01:00")
        );
        assert_eq!(
            rfc3339_in(&tz(-480), t, SecondsFormat::Secs).as_deref(),
            Some("2026-11-26T15:13:02-08:00")
        );
        assert_eq!(
            rfc3339_in(&tz(345), t, SecondsFormat::Millis).as_deref(),
            Some("2026-11-27T04:58:02.500+05:45")
        );
    }

    #[test]
    fn log_stamp_shows_local_wall_time_and_offset() {
        let t = utc("2026-11-26T23:13:02.500Z");
        assert_eq!(
            log_stamp_in(&tz(60), t).as_deref(),
            Some("2026-11-27 00:13:02.500 +01:00")
        );
        assert_eq!(
            log_stamp_in(&tz(-480), t).as_deref(),
            Some("2026-11-26 15:13:02.500 -08:00")
        );
        assert_eq!(
            log_stamp_in(&tz(0), t).as_deref(),
            Some("2026-11-26 23:13:02.500 +00:00")
        );
        set_test_offset_min(Some(345));
        let got = log_stamp(t);
        set_test_offset_min(Some(0));
        assert_eq!(got.as_deref(), Some("2026-11-27 04:58:02.500 +05:45"));
    }

    #[test]
    fn clock_hm_is_local_wall_time() {
        let t = utc("2026-11-26T23:13:02.500Z");
        assert_eq!(clock_hm_in(&tz(60), t).as_deref(), Some("00:13"));
        set_test_offset_min(Some(-480));
        let got = clock_hm(t);
        set_test_offset_min(Some(0));
        assert_eq!(got.as_deref(), Some("15:13"));
    }

    #[test]
    fn override_values() {
        assert_eq!(parse_offset("60"), Some(tz(60)));
        assert_eq!(parse_offset(" -480 "), Some(tz(-480)));
        assert_eq!(parse_offset("345"), Some(tz(345)));
        assert_eq!(parse_offset("abc"), None);
        assert_eq!(parse_offset("100000"), None);
    }

    #[test]
    fn thread_offset_reaches_public_functions() {
        set_test_offset_min(Some(345));
        let t = utc("2026-11-26T23:30:00Z");
        let got = (day_of(t), next_midnight_ms(t), month_of(t));
        set_test_offset_min(Some(0));
        assert_eq!(got.0, Some(date("2026-11-27")));
        assert_eq!(got.1, Some(utc("2026-11-28T00:00:00+05:45")));
        assert_eq!(got.2.as_deref(), Some("2026-11"));
        assert_eq!(day_of(t), Some(date("2026-11-26")));
    }

    // ---- Clock-change days in real zones (tz database, `chrono::Local`) ----

    const HOUR: i64 = 3_600_000;

    #[test]
    fn amsterdam_clock_change_days() {
        if !in_real_zone(
            "Europe/Amsterdam",
            "memory::localtime::tests::amsterdam_clock_change_days",
        ) {
            return;
        }
        // Spring, Sunday 29 March 2026: 02:00 CET becomes 03:00 CEST (23 h).
        let start = utc("2026-03-28T23:00:00Z"); // 00:00 +01:00
        let next = utc("2026-03-29T22:00:00Z"); // 00:00 +02:00 on the 30th
        assert_eq!(day_start_ms(date("2026-03-29")), start);
        assert_eq!(day_start_ms(date("2026-03-30")), next);
        assert_eq!(next - start, 23 * HOUR);
        assert_eq!(day_end_ms(date("2026-03-28")), start - 1);
        assert_eq!(day_end_ms(date("2026-03-29")), next - 1);
        assert_eq!(day_of(start - 1), Some(date("2026-03-28")));
        assert_eq!(day_of(start), Some(date("2026-03-29")));
        // Both sides of the jump are the same day.
        assert_eq!(
            day_of(utc("2026-03-29T00:59:59.999Z")),
            Some(date("2026-03-29"))
        );
        assert_eq!(
            day_of(utc("2026-03-29T01:00:00Z")),
            Some(date("2026-03-29"))
        );
        assert_eq!(day_of(next - 1), Some(date("2026-03-29")));
        assert_eq!(day_of(next), Some(date("2026-03-30")));
        // "Next day" from anywhere in the short day is the next local midnight.
        for at in [
            start,
            utc("2026-03-29T00:30:00Z"),
            utc("2026-03-29T01:30:00Z"),
            next - 1,
        ] {
            assert_eq!(next_midnight_ms(at), Some(next), "{at}");
        }
        assert_eq!(next_midnight_ms(start - 1), Some(start));
        assert_eq!(
            log_stamp(utc("2026-03-29T00:59:59Z")).as_deref(),
            Some("2026-03-29 01:59:59.000 +01:00")
        );
        assert_eq!(
            log_stamp(utc("2026-03-29T01:00:00Z")).as_deref(),
            Some("2026-03-29 03:00:00.000 +02:00")
        );

        // Autumn, Sunday 25 October 2026: 03:00 CEST becomes 02:00 CET (25 h).
        let start = utc("2026-10-24T22:00:00Z"); // 00:00 +02:00
        let next = utc("2026-10-25T23:00:00Z"); // 00:00 +01:00 on the 26th
        assert_eq!(day_start_ms(date("2026-10-25")), start);
        assert_eq!(day_start_ms(date("2026-10-26")), next);
        assert_eq!(next - start, 25 * HOUR);
        assert_eq!(day_end_ms(date("2026-10-25")), next - 1);
        assert_eq!(day_of(start - 1), Some(date("2026-10-24")));
        // 02:30 happens twice; both are the 25th.
        assert_eq!(
            day_of(utc("2026-10-25T00:30:00Z")),
            Some(date("2026-10-25"))
        );
        assert_eq!(
            day_of(utc("2026-10-25T01:30:00Z")),
            Some(date("2026-10-25"))
        );
        assert_eq!(day_of(next - 1), Some(date("2026-10-25")));
        assert_eq!(day_of(next), Some(date("2026-10-26")));
        for at in [
            start,
            utc("2026-10-25T00:30:00Z"),
            utc("2026-10-25T01:30:00Z"),
            next - 1,
        ] {
            assert_eq!(next_midnight_ms(at), Some(next), "{at}");
        }
        assert_eq!(next_midnight_ms(next), Some(utc("2026-10-26T23:00:00Z")));
        assert_eq!(
            rfc3339_local(utc("2026-10-25T00:30:00Z")).as_deref(),
            Some("2026-10-25T02:30:00+02:00")
        );
        assert_eq!(
            rfc3339_local(utc("2026-10-25T01:30:00Z")).as_deref(),
            Some("2026-10-25T02:30:00+01:00")
        );
        assert_eq!(
            month_of(utc("2026-10-31T23:30:00Z")).as_deref(),
            Some("2026-11")
        );
    }

    /// The Azores change clocks at local midnight: in spring midnight does
    /// not exist, in autumn it happens twice.
    #[test]
    fn azores_midnight_gap_and_repeat() {
        if !in_real_zone(
            "Atlantic/Azores",
            "memory::localtime::tests::azores_midnight_gap_and_repeat",
        ) {
            return;
        }
        // Spring, 29 March 2026: 00:00 -01:00 becomes 01:00 +00:00. The day
        // starts at its first valid instant, 01:00 local.
        let start = utc("2026-03-29T01:00:00Z");
        let next = utc("2026-03-30T00:00:00Z");
        assert_eq!(day_start_ms(date("2026-03-29")), start);
        assert_eq!(day_end_ms(date("2026-03-28")), start - 1);
        assert_eq!(day_of(start - 1), Some(date("2026-03-28")));
        assert_eq!(day_of(start), Some(date("2026-03-29")));
        assert_eq!(day_start_ms(date("2026-03-30")), next);
        assert_eq!(next - start, 23 * HOUR);
        assert_eq!(next_midnight_ms(utc("2026-03-28T12:00:00Z")), Some(start));
        assert_eq!(next_midnight_ms(start), Some(next));

        // Autumn, 25 October 2026: 01:00 +00:00 becomes 00:00 -01:00. The
        // day starts at the earlier of the two midnights.
        let start = utc("2026-10-25T00:00:00Z");
        let next = utc("2026-10-26T01:00:00Z");
        assert_eq!(day_start_ms(date("2026-10-25")), start);
        assert_eq!(day_of(start - 1), Some(date("2026-10-24")));
        assert_eq!(
            day_of(utc("2026-10-25T01:00:00Z")),
            Some(date("2026-10-25"))
        );
        assert_eq!(day_start_ms(date("2026-10-26")), next);
        assert_eq!(next - start, 25 * HOUR);
        assert_eq!(
            next_midnight_ms(utc("2026-10-24T23:59:59.999Z")),
            Some(start)
        );
        assert_eq!(next_midnight_ms(utc("2026-10-25T00:30:00Z")), Some(next));
        assert_eq!(next_midnight_ms(utc("2026-10-25T01:30:00Z")), Some(next));
    }
}
