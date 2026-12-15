//! ISO 8601 instants, UTC, the way Node 0.1 reads and writes them: `Date.parse` and `toISOString()` with a zero
//! millisecond part dropped (`2026-11-19T12:40:00Z`). No dependency: civil-date arithmetic (H. Hinnant's algorithm).

/// Milliseconds since the epoch, or None when the text is not an instant this reader knows: `YYYY-MM-DD`,
/// optionally `THH:MM[:SS[.fff]]`, then `Z`, `±HH:MM` or nothing (UTC).
pub fn parse(s: &str) -> Option<i64> {
    let b = s.trim().as_bytes();
    let num = |from: usize, len: usize| -> Option<i64> {
        let part = b.get(from..from + len)?;
        if !part.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(part).ok()?.parse().ok()
    };
    let (y, mo, d) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    if b.get(4) != Some(&b'-') || b.get(7) != Some(&b'-') || !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    let mut i = 10;
    let (mut h, mut mi, mut sec, mut ms) = (0, 0, 0, 0);
    if matches!(b.get(i), Some(b'T') | Some(b' ')) {
        h = num(i + 1, 2)?;
        if b.get(i + 3) != Some(&b':') {
            return None;
        }
        mi = num(i + 4, 2)?;
        i += 6;
        if b.get(i) == Some(&b':') {
            sec = num(i + 1, 2)?;
            i += 3;
            if b.get(i) == Some(&b'.') {
                let start = i + 1;
                let mut end = start;
                while b.get(end).is_some_and(u8::is_ascii_digit) {
                    end += 1;
                }
                if end == start {
                    return None;
                }
                let frac = std::str::from_utf8(&b[start..end.min(start + 3)]).ok()?;
                ms = format!("{frac:0<3}").parse().ok()?;
                i = end;
            }
        }
    }
    let offset_min = match b.get(i) {
        None => 0,
        Some(b'Z') if i + 1 == b.len() => 0,
        Some(sign @ (b'+' | b'-')) => {
            let oh = num(i + 1, 2)?;
            let om = if b.get(i + 3) == Some(&b':') { num(i + 4, 2)? } else { num(i + 3, 2)? };
            let total = oh * 60 + om;
            if *sign == b'+' { total } else { -total }
        }
        _ => return None,
    };
    if h > 23 || mi > 59 || sec > 59 {
        return None;
    }
    let days = days_from_civil(y, mo, d);
    Some(((days * 86_400 + h * 3600 + mi * 60 + sec) - offset_min * 60) * 1000 + ms)
}

/// `toISOString()` with `.000` dropped.
pub fn format(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let milli = ms.rem_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (y, m, d) = civil_from_days(days);
    let base = format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60);
    if milli == 0 { format!("{base}Z") } else { format!("{base}.{milli:03}Z") }
}

/// Normalises an instant as Node 0.1's `iso()` does; text it cannot read is kept as it is.
pub fn iso(s: &str) -> String {
    parse(s).map(format).unwrap_or_else(|| s.to_string())
}

/// The UTC fields of an instant: (year, month 1-12, day, hour, minute, second, weekday 0 = Sunday).
pub fn fields(ms: i64) -> (i64, i64, i64, i64, i64, i64, i64) {
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (y, m, d) = civil_from_days(days);
    (y, m, d, rem / 3600, rem % 3600 / 60, rem % 60, (days + 4).rem_euclid(7))
}

/// `Date.setUTCMonth(getUTCMonth() + n)`: the day overflows into the next month as JavaScript's does (Jan 31 + 1
/// month = Mar 3, or Mar 2 in a leap year).
pub fn add_months(ms: i64, n: i64) -> i64 {
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (y, m, d) = civil_from_days(days);
    let m0 = m - 1 + n;
    let (y2, m2) = (y + m0.div_euclid(12), m0.rem_euclid(12) + 1);
    (days_from_civil(y2, m2, d) * 86_400 + rem) * 1000 + ms.rem_euclid(1000)
}

/// Ruby's `Time#>>` / `DateTime#>>` for months: the day is clamped to the target month's last day (Jan 31 + 1 month
/// = Feb 28) [V stress 11-23, fixtures/stress/l2-liquid/runs/s1d.stepruns.json step 2: Flow's `date_plus`].
pub fn add_months_clamped(ms: i64, n: i64) -> i64 {
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (y, m, d) = civil_from_days(days);
    let m0 = m - 1 + n;
    let (y2, m2) = (y + m0.div_euclid(12), m0.rem_euclid(12) + 1);
    let last = days_from_civil(y2 + i64::from(m2 == 12), m2 % 12 + 1, 1) - days_from_civil(y2, m2, 1);
    (days_from_civil(y2, m2, d.min(last)) * 86_400 + rem) * 1000 + ms.rem_euclid(1000)
}

/// The weekday of a date, 0 = Sunday.
pub fn weekday_of(y: i64, m: i64, d: i64) -> i64 {
    (days_from_civil(y, m, d) + 4).rem_euclid(7)
}

/// The day of the year, 1-366, of a UTC date (Ruby's `%j` before padding).
pub fn day_of_year(y: i64, m: i64, d: i64) -> i64 {
    days_from_civil(y, m, d) - days_from_civil(y, 1, 1) + 1
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { yoe + era * 400 + 1 } else { yoe + era * 400 }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_normalises() {
        assert_eq!(iso("2026-11-19T12:40:00Z"), "2026-11-19T12:40:00Z");
        assert_eq!(iso("2026-11-19T12:40:00.000Z"), "2026-11-19T12:40:00Z");
        assert_eq!(iso("2026-11-19T13:40:00+01:00"), "2026-11-19T12:40:00Z");
        assert_eq!(iso("2024-02-29"), "2024-02-29T00:00:00Z");
        assert_eq!(parse("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(format(1_763_556_000_500), "2025-11-19T12:40:00.500Z");
        assert_eq!(parse("not a date"), None);
    }
}
