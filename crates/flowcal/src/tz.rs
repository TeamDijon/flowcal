//! Time zones without a tz database: the IANA zones a shop is likely to use, each with its standard offset and its
//! daylight-saving rule as in force since 2007 (EU: last Sunday of March to last Sunday of October at 01:00 UTC;
//! US/Canada: second Sunday of March to first Sunday of November at 02:00 local; Australia south-east: first Sunday
//! of October to first Sunday of April; New Zealand: last Sunday of September to first Sunday of April), plus `UTC`,
//! `Etc/GMT±N` and fixed offsets (`+02:00`). Another zone: `not covered: time zone <name>`. Past rule changes are not
//! modelled (a date before 2007 in a DST zone takes today's rule) [I].
//! Used by Scheduled time's recurrence (the shop's zone by default [doc help.shopify.com .../triggers/scheduled-time])
//! and the Liquid filter `date_in_timezone`.

use crate::{not_covered, time, Result};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Rule {
    None,
    Eu,
    Us,
    Au,
    Nz,
}

const ZONES: &[(&str, i64, Rule)] = &[
    ("UTC", 0, Rule::None),
    ("Etc/UTC", 0, Rule::None),
    ("Etc/GMT", 0, Rule::None),
    ("GMT", 0, Rule::None),
    ("Europe/London", 0, Rule::Eu),
    ("Europe/Dublin", 0, Rule::Eu),
    ("Europe/Lisbon", 0, Rule::Eu),
    ("Atlantic/Canary", 0, Rule::Eu),
    ("Europe/Paris", 60, Rule::Eu),
    ("Europe/Madrid", 60, Rule::Eu),
    ("Europe/Berlin", 60, Rule::Eu),
    ("Europe/Rome", 60, Rule::Eu),
    ("Europe/Amsterdam", 60, Rule::Eu),
    ("Europe/Brussels", 60, Rule::Eu),
    ("Europe/Luxembourg", 60, Rule::Eu),
    ("Europe/Monaco", 60, Rule::Eu),
    ("Europe/Andorra", 60, Rule::Eu),
    ("Europe/Vienna", 60, Rule::Eu),
    ("Europe/Zurich", 60, Rule::Eu),
    ("Europe/Stockholm", 60, Rule::Eu),
    ("Europe/Oslo", 60, Rule::Eu),
    ("Europe/Copenhagen", 60, Rule::Eu),
    ("Europe/Warsaw", 60, Rule::Eu),
    ("Europe/Prague", 60, Rule::Eu),
    ("Europe/Budapest", 60, Rule::Eu),
    ("Africa/Ceuta", 60, Rule::Eu),
    ("Europe/Athens", 120, Rule::Eu),
    ("Europe/Helsinki", 120, Rule::Eu),
    ("Europe/Bucharest", 120, Rule::Eu),
    ("Europe/Sofia", 120, Rule::Eu),
    ("Europe/Kyiv", 120, Rule::Eu),
    ("Europe/Kiev", 120, Rule::Eu),
    ("Europe/Riga", 120, Rule::Eu),
    ("Europe/Tallinn", 120, Rule::Eu),
    ("Europe/Vilnius", 120, Rule::Eu),
    ("Europe/Istanbul", 180, Rule::None),
    ("Europe/Moscow", 180, Rule::None),
    ("America/New_York", -300, Rule::Us),
    ("America/Toronto", -300, Rule::Us),
    ("America/Detroit", -300, Rule::Us),
    ("America/Chicago", -360, Rule::Us),
    ("America/Winnipeg", -360, Rule::Us),
    ("America/Mexico_City", -360, Rule::None),
    ("America/Denver", -420, Rule::Us),
    ("America/Edmonton", -420, Rule::Us),
    ("America/Phoenix", -420, Rule::None),
    ("America/Los_Angeles", -480, Rule::Us),
    ("America/Vancouver", -480, Rule::Us),
    ("America/Anchorage", -540, Rule::Us),
    ("Pacific/Honolulu", -600, Rule::None),
    ("America/Halifax", -240, Rule::Us),
    ("America/Sao_Paulo", -180, Rule::None),
    ("America/Argentina/Buenos_Aires", -180, Rule::None),
    ("America/Bogota", -300, Rule::None),
    ("America/Lima", -300, Rule::None),
    ("Africa/Johannesburg", 120, Rule::None),
    ("Africa/Cairo", 120, Rule::None),
    ("Africa/Lagos", 60, Rule::None),
    ("Asia/Dubai", 240, Rule::None),
    ("Asia/Kolkata", 330, Rule::None),
    ("Asia/Bangkok", 420, Rule::None),
    ("Asia/Jakarta", 420, Rule::None),
    ("Asia/Singapore", 480, Rule::None),
    ("Asia/Hong_Kong", 480, Rule::None),
    ("Asia/Shanghai", 480, Rule::None),
    ("Asia/Taipei", 480, Rule::None),
    ("Australia/Perth", 480, Rule::None),
    ("Asia/Tokyo", 540, Rule::None),
    ("Asia/Seoul", 540, Rule::None),
    ("Australia/Brisbane", 600, Rule::None),
    ("Australia/Sydney", 600, Rule::Au),
    ("Australia/Melbourne", 600, Rule::Au),
    ("Australia/Hobart", 600, Rule::Au),
    ("Pacific/Auckland", 720, Rule::Nz),
];

const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;
const DAY: i64 = 24 * HOUR;

/// A zone: its standard offset (minutes east of UTC) and its rule.
#[derive(Debug, Clone, Copy)]
pub struct Zone {
    std: i64,
    rule: Rule,
}

/// The zone of an IANA name, `Etc/GMT±N` (POSIX sign: `Etc/GMT-2` is UTC+2) or a fixed `±HH:MM`.
pub fn zone(name: &str) -> Result<Zone> {
    let name = name.trim();
    if let Some((_, std, rule)) = ZONES.iter().find(|(n, _, _)| *n == name) {
        return Ok(Zone { std: *std, rule: *rule });
    }
    if let Some(n) = name.strip_prefix("Etc/GMT").and_then(|n| n.parse::<i64>().ok()) {
        return Ok(Zone { std: -60 * n, rule: Rule::None });
    }
    let b = name.as_bytes();
    if b.len() == 6 && (b[0] == b'+' || b[0] == b'-') && b[3] == b':' {
        if let (Ok(h), Ok(m)) = (name[1..3].parse::<i64>(), name[4..6].parse::<i64>()) {
            let off = h * 60 + m;
            return Ok(Zone { std: if b[0] == b'-' { -off } else { off }, rule: Rule::None });
        }
    }
    not_covered(format!("time zone {name}"))
}

/// The UTC instant of a date's 00:00 (y, m, d), in ms.
fn midnight(y: i64, m: i64, d: i64) -> i64 {
    time::parse(&format!("{y:04}-{m:02}-{d:02}")).unwrap_or(0)
}

/// The day of the month of the n-th Sunday (n = 1..4), or the last one (n = 0).
fn sunday(y: i64, m: i64, n: i64) -> i64 {
    let first_wd = time::fields(midnight(y, m, 1)).6;
    let first_sun = 1 + (7 - first_wd) % 7;
    if n > 0 {
        return first_sun + 7 * (n - 1);
    }
    let days = (time::add_months(midnight(y, m, 1), 1) - midnight(y, m, 1)) / DAY;
    let mut d = first_sun;
    while d + 7 <= days {
        d += 7;
    }
    d
}

impl Zone {
    /// The offset in minutes at a UTC instant.
    pub fn offset_at(&self, utc: i64) -> i64 {
        let y = time::fields(utc).0;
        let dst = match self.rule {
            Rule::None => false,
            Rule::Eu => {
                let start = midnight(y, 3, sunday(y, 3, 0)) + HOUR;
                let end = midnight(y, 10, sunday(y, 10, 0)) + HOUR;
                utc >= start && utc < end
            }
            Rule::Us => {
                let start = midnight(y, 3, sunday(y, 3, 2)) + 2 * HOUR - self.std * MIN;
                let end = midnight(y, 11, sunday(y, 11, 1)) + 2 * HOUR - (self.std + 60) * MIN;
                utc >= start && utc < end
            }
            Rule::Au => {
                // Southern summer: from the first Sunday of October (02:00 standard) to the first Sunday of April
                // (03:00 daylight).
                let end = midnight(y, 4, sunday(y, 4, 1)) + 3 * HOUR - (self.std + 60) * MIN;
                let start = midnight(y, 10, sunday(y, 10, 1)) + 2 * HOUR - self.std * MIN;
                utc < end || utc >= start
            }
            Rule::Nz => {
                let end = midnight(y, 4, sunday(y, 4, 1)) + 3 * HOUR - (self.std + 60) * MIN;
                let start = midnight(y, 9, sunday(y, 9, 0)) + 2 * HOUR - self.std * MIN;
                utc < end || utc >= start
            }
        };
        self.std + if dst { 60 } else { 0 }
    }

    /// The UTC instant of a wall-clock time in this zone (`local` read as if it were UTC). In a gap (the spring
    /// change) the time is taken with the offset before it; in an overlap, the first of the two.
    pub fn to_utc(&self, local: i64) -> i64 {
        let guess = local - self.std * MIN;
        let a = local - self.offset_at(guess) * MIN;
        let b = local - self.offset_at(a) * MIN;
        a.min(b)
    }

    /// The wall-clock time (as if UTC) of a UTC instant.
    pub fn to_local(&self, utc: i64) -> i64 {
        utc + self.offset_at(utc) * MIN
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> i64 {
        time::parse(s).unwrap()
    }

    #[test]
    fn eu_us_au_offsets() {
        let paris = zone("Europe/Madrid").unwrap();
        assert_eq!(paris.offset_at(t("2026-01-15T12:00:00Z")), 60);
        assert_eq!(paris.offset_at(t("2026-07-15T12:00:00Z")), 120);
        // 2026: last Sunday of March is the 29th, of October the 25th.
        assert_eq!(paris.offset_at(t("2026-03-29T00:59:00Z")), 60);
        assert_eq!(paris.offset_at(t("2026-03-29T01:00:00Z")), 120);
        assert_eq!(paris.offset_at(t("2026-10-25T01:00:00Z")), 60);
        assert_eq!(paris.to_utc(t("2026-11-23T09:00:00Z")), t("2026-11-23T08:00:00Z"));
        assert_eq!(paris.to_utc(t("2026-06-01T09:00:00Z")), t("2026-06-01T07:00:00Z"));
        let ny = zone("America/New_York").unwrap();
        // 2026: second Sunday of March is the 8th, first Sunday of November the 1st.
        assert_eq!(ny.offset_at(t("2026-03-08T06:59:00Z")), -300);
        assert_eq!(ny.offset_at(t("2026-03-08T07:00:00Z")), -240);
        assert_eq!(ny.offset_at(t("2026-11-01T05:59:00Z")), -240);
        assert_eq!(ny.offset_at(t("2026-11-01T06:00:00Z")), -300);
        let syd = zone("Australia/Sydney").unwrap();
        assert_eq!(syd.offset_at(t("2026-01-15T00:00:00Z")), 660);
        assert_eq!(syd.offset_at(t("2026-07-15T00:00:00Z")), 600);
        assert_eq!(zone("Etc/GMT-2").unwrap().offset_at(0), 120);
        assert_eq!(zone("-05:30").unwrap().offset_at(0), -330);
        assert!(zone("Mars/Olympus").unwrap_err().is_not_covered());
    }
}
