//! RFC 3339 timestamps without an extra crate. The executor stamps every change.

use std::time::{SystemTime, UNIX_EPOCH};

pub fn rfc3339_now() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    rfc3339(secs)
}

/// The time `after` from now, as [`rfc3339_now`] writes it.
pub fn rfc3339_after(after: std::time::Duration) -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    rfc3339(secs + after.as_secs())
}

/// Format `secs` since the Unix epoch as UTC `YYYY-MM-DDTHH:MM:SSZ`.
pub fn rfc3339(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let tod = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    let h = tod / 3600;
    let min = (tod % 3600) / 60;
    let s = tod % 60;
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{min:02}:{s:02}Z")
}

/// Read an RFC 3339 timestamp (`Z`, `±HH:MM`, or naive UTC helper) back to seconds since the Unix epoch.
pub fn parse_rfc3339(text: &str) -> Option<u64> {
    let trimmed = text.trim();
    let (date_raw, time_raw) = trimmed.split_once('T').or_else(|| trimmed.split_once('t'))?;
    let (time_core, offset_secs) = if let Some(stripped) = time_raw.strip_suffix('Z').or_else(|| time_raw.strip_suffix('z')) {
        (stripped, 0i64)
    } else if let Some((core, tz)) = time_raw.rsplit_once('+') {
        (core, parse_tz_offset(tz)?)
    } else if let Some((core, tz)) = time_raw.rsplit_once('-') {
        (core, -parse_tz_offset(tz)?)
    } else {
        return None;
    };
    let naive = parse_naive_datetime_parts(date_raw, time_core)?;
    let adjusted = naive as i64 - offset_secs;
    u64::try_from(adjusted).ok()
}

/// Parse `"YYYY-MM-DD"` and `"HH:MM[:SS[.fff]]"` as naive seconds since Unix epoch without timezone shift.
pub fn parse_naive_datetime_parts(date: &str, time: &str) -> Option<u64> {
    let mut d = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    if d.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    let mut t = time.split(':');
    let h = t.next()?.parse::<u64>().ok()?;
    let min = t.next()?.parse::<u64>().ok()?;
    let sec = match t.next() {
        Some(raw) => raw.split('.').next()?.parse::<u64>().ok()?,
        None => 0,
    };
    if t.next().is_some() || h >= 24 || min >= 60 || sec >= 60 {
        return None;
    }
    let days = days_from_civil(y, m, day);
    (days >= 0).then(|| days as u64 * 86_400 + h * 3600 + min * 60 + sec)
}

fn parse_tz_offset(tz: &str) -> Option<i64> {
    let (hh, mm) = match tz.split_once(':') {
        Some((h, m)) => (h, m),
        None if tz.len() == 4 => (&tz[..2], &tz[2..4]),
        None => return None,
    };
    let h = hh.parse::<i64>().ok()?;
    let m = mm.parse::<i64>().ok()?;
    (h <= 23 && m < 60).then_some(h * 3600 + m * 60)
}

/// Howard Hinnant's `days_from_civil`: a Gregorian date to days since 1970-01-01.
pub(crate) fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Break `secs` since Unix epoch into UTC `(year, month, day, hour, min, sec, dow)` where `dow` is `0` (Sun)..`6` (Sat).
pub fn utc_components(secs: u64) -> (i64, u32, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let tod = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    let h = (tod / 3600) as u32;
    let min = ((tod % 3600) / 60) as u32;
    let s = (tod % 60) as u32;
    let dow = (days + 4).rem_euclid(7) as u32;
    (y, m, d, h, min, s, dow)
}

/// Howard Hinnant's `civil_from_days`: days since 1970-01-01 to a Gregorian date.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_the_unix_epoch_and_a_known_later_instant() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_700_000_000), "2023-11-14T22:13:20Z");
    }

    #[test]
    fn reads_back_what_it_writes() {
        for secs in [0u64, 1_795_136_262, 951_782_400, 4_102_444_799] {
            assert_eq!(parse_rfc3339(&rfc3339(secs)), Some(secs));
        }
        assert_eq!(parse_rfc3339("not a time"), None);
        assert_eq!(
            parse_rfc3339("2026-12-05T09:00:00+05:30"),
            parse_rfc3339("2026-12-05T03:30:00Z")
        );
    }

    #[test]
    fn utc_components_computes_calendar_and_weekday() {
        // 1970-01-01 was a Thursday (dow = 4).
        assert_eq!(utc_components(0), (1970, 1, 1, 0, 0, 0, 4));
        // 2026-12-04T17:26:56Z is a Friday (dow = 5).
        let ts = parse_rfc3339("2026-12-04T17:26:56Z").unwrap();
        assert_eq!(utc_components(ts), (2026, 12, 4, 17, 26, 56, 5));
    }
}
