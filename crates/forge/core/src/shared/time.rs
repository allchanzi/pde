//! Timestamps from provider JSON (RFC 3339) shown as short relative ages and
//! local clock times, without a date library.
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Seconds since the epoch of `2026-11-10T09:49:26Z`, `…26.123Z` or `…26+01:00`.
pub fn parse(stamp: &str) -> Option<i64> {
    let stamp = stamp.trim();
    if stamp.len() < 19 {
        return None;
    }
    let num = |range: std::ops::Range<usize>| stamp.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let rest = &stamp[19..];
    let rest = rest.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match rest.chars().next() {
        None | Some('Z') | Some('z') => 0,
        Some(sign @ ('+' | '-')) => {
            let digits: String = rest[1..].chars().filter(char::is_ascii_digit).collect();
            let hours: i64 = digits.get(0..2)?.parse().ok()?;
            let minutes: i64 = digits.get(2..4).and_then(|m| m.parse().ok()).unwrap_or(0);
            let total = hours * 3600 + minutes * 60;
            if sign == '+' { total } else { -total }
        }
        _ => return None,
    };
    Some(days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

// Howard Hinnant's days_from_civil.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `12m`, `3h`, `4d`, `5mo`, `2y`; fits a five-cell column. Unknown input stays `UNKNOWN`.
pub fn ago(stamp: &str) -> String {
    let Some(then) = parse(stamp) else {
        return if stamp.is_empty() {
            "—".into()
        } else {
            "UNKNOWN".into()
        };
    };
    ago_from(then, now())
}

pub fn ago_from(then: i64, now: i64) -> String {
    let secs = (now - then).max(0);
    match secs {
        0..60 => "now".into(),
        60..3600 => format!("{}m", secs / 60),
        3600..86_400 => format!("{}h", secs / 3600),
        86_400..2_592_000 => format!("{}d", secs / 86_400),
        2_592_000..31_536_000 => format!("{}mo", secs / 2_592_000),
        _ => format!("{}y", secs / 31_536_000),
    }
}

/// A length of time for a seven-cell column: `42s`, `24m05s`, `3h07m`.
pub fn duration(secs: i64) -> String {
    let secs = secs.max(0);
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m{:02}s", secs / 60, secs % 60),
        _ => format!("{}h{:02}m", secs / 3600, secs % 3600 / 60),
    }
}

/// `14:32` in local time.
pub fn clock(at: i64) -> String {
    let local = (at + local_offset(at)).rem_euclid(86_400);
    format!("{:02}:{:02}", local / 3600, local % 3600 / 60)
}

/// `2026-11-10 14:32` in local time, for details.
pub fn stamp(stamp: &str) -> String {
    match parse(stamp) {
        Some(at) => {
            let (y, m, d) = civil_from_days((at + local_offset(at)).div_euclid(86_400));
            format!("{y}-{m:02}-{d:02} {}", clock(at))
        }
        None if stamp.is_empty() => "UNKNOWN".into(),
        None => stamp.to_owned(),
    }
}

/// UTC offset in seconds at `at`, from the system time zone, so summer and winter
/// timestamps each get their own offset; UTC when unknown.
fn local_offset(at: i64) -> i64 {
    let time = at as libc::time_t;
    let mut tm = std::mem::MaybeUninit::<libc::tm>::zeroed();
    // SAFETY: localtime_r only writes into the struct we pass and returns it or null.
    if unsafe { libc::localtime_r(&time, tm.as_mut_ptr()) }.is_null() {
        return 0;
    }
    // SAFETY: localtime_r succeeded, so it filled the struct.
    #[allow(clippy::useless_conversion)] // `c_long` is only i32 on 32-bit targets.
    i64::from(unsafe { tm.assume_init() }.tm_gmtoff)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_as_minutes_and_hours() {
        assert_eq!(duration(42), "42s");
        assert_eq!(duration(1445), "24m05s");
        assert_eq!(duration(582), "9m42s");
        assert_eq!(duration(11_220), "3h07m");
        assert_eq!(duration(-3), "0s");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn offset_follows_daylight_saving_like_date() {
        for at in [
            parse("2026-01-15T12:00:00Z").unwrap(),
            parse("2026-07-15T12:00:00Z").unwrap(),
        ] {
            let out = std::process::Command::new("date")
                .args([&format!("-d@{at}"), "+%z"])
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            let sign = if text.starts_with('-') { -1 } else { 1 };
            let digits = text.trim_start_matches(['+', '-']);
            let expected = sign
                * (digits[0..2].parse::<i64>().unwrap() * 3600
                    + digits[2..4].parse::<i64>().unwrap() * 60);
            assert_eq!(local_offset(at), expected, "at {at}");
        }
    }

    #[test]
    fn parses_rfc3339_variants() {
        let base = parse("2026-11-10T09:49:26Z").unwrap();
        assert_eq!(parse("2026-11-10T09:49:26.932Z"), Some(base));
        assert_eq!(parse("2026-11-10T10:49:26+01:00"), Some(base));
        assert_eq!(parse("2026-11-10T08:49:26-0100"), Some(base));
        assert_eq!(parse("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse("nonsense"), None);
    }

    #[test]
    fn short_ages() {
        assert_eq!(ago_from(0, 30), "now");
        assert_eq!(ago_from(0, 12 * 60), "12m");
        assert_eq!(ago_from(0, 3 * 3600), "3h");
        assert_eq!(ago_from(0, 4 * 86_400), "4d");
        assert_eq!(ago_from(0, 90 * 86_400), "3mo");
        assert_eq!(ago_from(0, 800 * 86_400), "2y");
        assert_eq!(ago("garbage"), "UNKNOWN");
    }
}
