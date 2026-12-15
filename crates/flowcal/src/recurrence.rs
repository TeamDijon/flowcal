//! The Scheduled time trigger's `recurrence`: a JSON list of iCalendar rules, one text each,
//! `DTSTART;TZID=Etc/UTC:20261122T000000\nRRULE:FREQ=MINUTELY;INTERVAL=10;WKST=MO` [V the store's export, oracle day
//! 2026-11-22]. A scenario's `{ "at", "tick": true }` fires each occurrence between the last tick and `at`.
//!
//! Covered: DTSTART in a zone (`TZID=<IANA name>`, tz.rs's table; the editor's default is the shop's zone [doc
//! help.shopify.com .../triggers/scheduled-time]), in UTC (a `Z` time) or floating (read as UTC [I]); FREQ MINUTELY,
//! HOURLY (absolute steps), DAILY, WEEKLY, MONTHLY, YEARLY (steps on the zone's wall clock, so 09:00 stays 09:00
//! across a DST change [doc RFC 5545]); INTERVAL, COUNT, UNTIL, WKST (read, ignored); BYDAY for WEEKLY (`MO,WE,FR`),
//! BYMONTHDAY for MONTHLY (the editor's "day of the month" [doc]; a day the month lacks is skipped, RFC 5545). Another
//! zone or rule part: `not covered: recurrence <part>` / `time zone <name>`.

use crate::{error, not_covered, time, tz, Result};
use serde_json::Value;

const MIN: i64 = 60_000;
const DAY: i64 = 86_400_000;

#[derive(Debug, Clone)]
struct Rule {
    /// The start on the zone's wall clock (ms, read as if UTC).
    start: i64,
    zone: tz::Zone,
    freq: String,
    interval: i64,
    count: Option<i64>,
    until: Option<i64>,
    by_day: Vec<i64>,
    by_month_day: Vec<i64>,
}

/// `20261122T000000` (or with `Z`) as ms, UTC.
fn ical_time(s: &str) -> Option<i64> {
    let s = s.trim_end_matches('Z');
    if s.len() == 8 {
        return time::parse(&format!("{}-{}-{}", &s[0..4], &s[4..6], &s[6..8]));
    }
    if s.len() != 15 || s.as_bytes()[8] != b'T' {
        return None;
    }
    time::parse(&format!("{}-{}-{}T{}:{}:{}Z", &s[0..4], &s[4..6], &s[6..8], &s[9..11], &s[11..13], &s[13..15]))
}

fn parse_rule(text: &str) -> Result<Rule> {
    let mut start = None;
    let mut rule = Rule { start: 0, zone: tz::zone("UTC")?, freq: String::new(), interval: 1, count: None, until: None, by_day: vec![], by_month_day: vec![] };
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(rest) = line.strip_prefix("DTSTART") {
            let (params, value) = rest.split_once(':').ok_or_else(|| crate::FlowError::Error(format!("recurrence: {line}")))?;
            match params.strip_prefix(";TZID=") {
                Some(name) => rule.zone = tz::zone(name)?,
                None if params.is_empty() => {}
                None => return not_covered(format!("recurrence DTSTART{params}")),
            }
            start = ical_time(value);
        } else if let Some(rest) = line.strip_prefix("RRULE:") {
            for part in rest.split(';') {
                let (k, v) = part.split_once('=').unwrap_or((part, ""));
                match k {
                    "FREQ" => rule.freq = v.to_string(),
                    "INTERVAL" => rule.interval = v.parse().map_err(|_| crate::FlowError::Error(format!("recurrence: INTERVAL={v}")))?,
                    "COUNT" => rule.count = v.parse().ok(),
                    // A `Z` time is UTC; a floating one is on the DTSTART zone's clock.
                    "UNTIL" => rule.until = ical_time(v).map(|t| if v.ends_with('Z') { t } else { rule.zone.to_utc(t) }),
                    "WKST" => {}
                    "BYDAY" => {
                        for d in v.split(',') {
                            let i = ["SU", "MO", "TU", "WE", "TH", "FR", "SA"].iter().position(|x| *x == d).map_or_else(|| not_covered(format!("recurrence BYDAY={d}")), |i| Ok(i as i64))?;
                            rule.by_day.push(i);
                        }
                    }
                    "BYMONTHDAY" => {
                        for d in v.split(',') {
                            match d.parse::<i64>() {
                                Ok(n) if (1..=31).contains(&n) => rule.by_month_day.push(n),
                                _ => return not_covered(format!("recurrence BYMONTHDAY={d}")),
                            }
                        }
                    }
                    _ => return not_covered(format!("recurrence {k}")),
                }
            }
        } else {
            return not_covered(format!("recurrence line {line}"));
        }
    }
    rule.start = start.ok_or_else(|| crate::FlowError::Error("recurrence: no DTSTART".into()))?;
    if rule.interval < 1 {
        return error("recurrence: INTERVAL must be at least 1");
    }
    if !rule.by_day.is_empty() && rule.freq != "WEEKLY" {
        return not_covered(format!("recurrence BYDAY with FREQ={}", rule.freq));
    }
    if !rule.by_month_day.is_empty() && rule.freq != "MONTHLY" {
        return not_covered(format!("recurrence BYMONTHDAY with FREQ={}", rule.freq));
    }
    rule.by_month_day.sort();
    Ok(rule)
}

/// The rule's occurrences in (from, to], in order (at most 10,000: a guard, not Flow's).
fn occurrences(r: &Rule, from: i64, to: i64) -> Result<Vec<i64>> {
    let mut out = vec![];
    let mut n = 0i64;
    let mut k = 0i64;
    let start_utc = r.zone.to_utc(r.start);
    loop {
        // The k-th period's candidates: absolute for minutes and hours, else on the wall clock, then in UTC.
        let wall = |c: Vec<i64>| c.into_iter().map(|t| r.zone.to_utc(t)).collect::<Vec<i64>>();
        let cands: Vec<i64> = match r.freq.as_str() {
            "MINUTELY" => vec![start_utc + k * r.interval * MIN],
            "HOURLY" => vec![start_utc + k * r.interval * 60 * MIN],
            "DAILY" => wall(vec![r.start + k * r.interval * DAY]),
            "MONTHLY" if !r.by_month_day.is_empty() => {
                let base = time::add_months(r.start - (time::fields(r.start).2 - 1) * DAY, k * r.interval);
                let days = (time::add_months(base, 1) - base) / DAY;
                wall(r.by_month_day.iter().filter(|d| **d <= days).map(|d| base + (d - 1) * DAY).filter(|t| *t >= r.start).collect())
            }
            "WEEKLY" if r.by_day.is_empty() => wall(vec![r.start + k * r.interval * 7 * DAY]),
            "WEEKLY" => {
                // The week of the start (Sunday-based), then each listed weekday at the start's time of day.
                let week0 = r.start - time::fields(r.start).6 * DAY + k * r.interval * 7 * DAY;
                let mut c: Vec<i64> = r.by_day.iter().map(|d| week0 + d * DAY).filter(|t| *t >= r.start).collect();
                c.sort();
                wall(c)
            }
            "MONTHLY" => wall(vec![time::add_months(r.start, k * r.interval)]),
            "YEARLY" => wall(vec![time::add_months(r.start, 12 * k * r.interval)]),
            f => return not_covered(format!("recurrence FREQ={f}")),
        };
        k += 1;
        for t in cands {
            if r.until.is_some_and(|u| t > u) || t > to || r.count.is_some_and(|c| n >= c) {
                return Ok(out);
            }
            n += 1;
            if t > from {
                out.push(t);
                if out.len() >= 10_000 {
                    return error("recurrence: more than 10,000 occurrences in one tick");
                }
            }
        }
    }
}

/// Every occurrence in (from, to] of a Scheduled time step's `recurrence` field (a JSON list of rule texts, or one
/// text), earliest first. An empty list (the catalogue's default `[]`) never fires.
pub fn due(field: Option<&Value>, from: i64, to: i64) -> Result<Vec<i64>> {
    let rules: Vec<String> = match field {
        None | Some(Value::Null) => vec![],
        Some(Value::String(s)) => match serde_json::from_str::<Value>(s) {
            Ok(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
            _ => vec![s.clone()],
        },
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
        Some(v) => return error(format!("recurrence: {v}")),
    };
    let mut out = vec![];
    for r in rules {
        out.extend(occurrences(&parse_rule(&r)?, from, to)?);
    }
    out.sort();
    out.dedup();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn t(s: &str) -> i64 {
        time::parse(s).unwrap()
    }

    #[test]
    fn the_stores_ten_minutes() {
        let f = json!("[\"DTSTART;TZID=Etc/UTC:20261122T000000\\nRRULE:FREQ=MINUTELY;INTERVAL=10;WKST=MO\"]");
        let d = due(Some(&f), t("2026-11-22T00:05:00Z"), t("2026-11-22T00:30:00Z")).unwrap();
        assert_eq!(d.into_iter().map(time::format).collect::<Vec<_>>(), ["2026-11-22T00:10:00Z", "2026-11-22T00:20:00Z", "2026-11-22T00:30:00Z"]);
    }

    #[test]
    fn the_shops_zone_across_a_dst_change() {
        // Every day at 09:00 Madrid: 08:00 UTC in winter, 07:00 UTC in summer; the change on 2027-03-28.
        let f = json!(["DTSTART;TZID=Europe/Madrid:20270326T090000\nRRULE:FREQ=DAILY;COUNT=4"]);
        let d = due(Some(&f), 0, t("2027-12-31T00:00:00Z")).unwrap();
        assert_eq!(d.into_iter().map(time::format).collect::<Vec<_>>(), ["2027-03-26T08:00:00Z", "2027-03-27T08:00:00Z", "2027-03-28T07:00:00Z", "2027-03-29T07:00:00Z"]);
        // The 15th and the 31st of each month at 10:00 New York: February has no 31st.
        let f = json!(["DTSTART;TZID=America/New_York:20270115T100000\nRRULE:FREQ=MONTHLY;BYMONTHDAY=15,31;COUNT=4"]);
        let d = due(Some(&f), 0, t("2027-12-31T00:00:00Z")).unwrap();
        assert_eq!(d.into_iter().map(time::format).collect::<Vec<_>>(), ["2027-01-15T15:00:00Z", "2027-01-31T15:00:00Z", "2027-02-15T15:00:00Z", "2027-03-15T14:00:00Z"]);
    }

    #[test]
    fn weekly_days_count_until() {
        // 2026-11-23 is a Monday.
        let f = json!(["DTSTART;TZID=Etc/UTC:20261123T090000\nRRULE:FREQ=WEEKLY;BYDAY=MO,FR;COUNT=3"]);
        let d = due(Some(&f), t("2026-11-01T00:00:00Z"), t("2026-12-31T00:00:00Z")).unwrap();
        assert_eq!(d.into_iter().map(time::format).collect::<Vec<_>>(), ["2026-11-23T09:00:00Z", "2026-11-27T09:00:00Z", "2026-11-30T09:00:00Z"]);
        let f = json!(["DTSTART:20261101T080000Z\nRRULE:FREQ=DAILY;UNTIL=20261103T080000Z"]);
        assert_eq!(due(Some(&f), 0, t("2026-12-01T00:00:00Z")).unwrap().len(), 3);
        assert!(due(Some(&json!("[]")), 0, t("2026-12-01T00:00:00Z")).unwrap().is_empty());
        assert!(due(Some(&json!(["DTSTART;TZID=Mars/Olympus:20261101T080000\nRRULE:FREQ=DAILY"])), 0, 1).unwrap_err().is_not_covered());
        assert!(due(Some(&json!(["DTSTART:20261101T080000Z\nRRULE:FREQ=DAILY;BYHOUR=9"])), 0, 1).unwrap_err().is_not_covered());
    }
}
