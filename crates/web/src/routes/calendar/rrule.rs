//! RFC 5545 RRULE validation and expansion matching `RruleHelper` and `RRule::Rule`
//! in `CalendarEventsApiController`.

use std::collections::HashMap;

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Weekday};

use super::tz::CalTz;
use crate::api::Fallback;

pub(crate) const RECURRING_EVENT_LIMIT: usize = 400;

#[derive(Debug)]
pub(crate) enum RruleError {
    BadRequest(String),
    Unported(&'static str),
}

impl From<Fallback> for RruleError {
    fn from(f: Fallback) -> Self {
        RruleError::Unported(f.0)
    }
}

/// Generate a random RFC 4122 UUID v4 string (matches `SecureRandom.uuid`).
pub(crate) fn generate_uuid_v4() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

/// `CalendarEventsApiController#update_rrule_count`.
pub(crate) fn update_rrule_count(old_rrule: &str, new_count: usize) -> String {
    if let Some(pos) = old_rrule.find("COUNT=") {
        let after = &old_rrule[pos + 6..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 {
            let mut out = String::with_capacity(old_rrule.len() + 4);
            out.push_str(&old_rrule[..pos + 6]);
            out.push_str(&new_count.to_string());
            out.push_str(&after[digits..]);
            return out;
        }
    }
    old_rrule.to_string()
}

/// `CalendarEventsApiController#update_rrule_count_or_until`.
pub(crate) fn update_rrule_count_or_until(old_rrule: &str, new_count: usize) -> String {
    if old_rrule.contains("COUNT") {
        update_rrule_count(old_rrule, new_count)
    } else if let Some(pos) = old_rrule.find("UNTIL=") {
        let after = &old_rrule[pos + 6..];
        let end = after.find(';').unwrap_or(after.len());
        let mut out = String::with_capacity(old_rrule.len());
        out.push_str(&old_rrule[..pos]);
        out.push_str(&format!("COUNT={new_count}"));
        out.push_str(&after[end..]);
        out
    } else {
        old_rrule.to_string()
    }
}

/// Parse RRULE into key/value map matching `RruleHelper#rrule_parse`.
pub(crate) fn parse_rrule_fields(rrule: &str) -> Result<HashMap<String, String>, RruleError> {
    let stripped = rrule.strip_prefix("RRULE:").unwrap_or(rrule);
    let mut map = HashMap::new();
    for part in stripped.split(';') {
        if part.is_empty() {
            continue;
        }
        let Some((k, v)) = part.split_once('=') else {
            return Err(RruleError::BadRequest(format!(
                "Failed parsing the event's recurrence rule: Invalid RRULE part '{part}'"
            )));
        };
        map.insert(k.to_string(), v.to_string());
    }
    Ok(map)
}

/// Validate RRULE fields matching `RruleHelper#rrule_validate_common_opts`.
fn validate_common_opts(opts: &HashMap<String, String>) -> Result<(), RruleError> {
    let Some(interval_s) = opts.get("INTERVAL") else {
        return Err(RruleError::BadRequest("Missing INTERVAL".into()));
    };
    let interval: i64 = interval_s.parse().unwrap_or(0);
    if interval <= 0 {
        return Err(RruleError::BadRequest("INTERVAL must be > 0".into()));
    }
    if !opts.contains_key("COUNT") && !opts.contains_key("UNTIL") {
        return Err(RruleError::BadRequest("Missing COUNT or UNTIL".into()));
    }
    if let Some(count_s) = opts.get("COUNT") {
        let count: i64 = count_s.parse().unwrap_or(0);
        if count <= 0 {
            return Err(RruleError::BadRequest("COUNT must be > 0".into()));
        }
        if count as usize > RECURRING_EVENT_LIMIT {
            return Err(RruleError::BadRequest(format!(
                "COUNT must be <= {RECURRING_EVENT_LIMIT}"
            )));
        }
    } else if let Some(until_s) = opts.get("UNTIL") {
        if parse_until_date_check(until_s).is_none() {
            return Err(RruleError::BadRequest(format!("Invalid UNTIL '{until_s}'")));
        }
    }
    Ok(())
}

/// Matches `RruleHelper#format_date(until_str)` date validation (`YYYYMMDD...` or `YYYY-MM-DD...`).
fn parse_until_date_check(raw: &str) -> Option<NaiveDate> {
    let date_part = raw.split('T').next()?;
    if date_part.len() == 8 && date_part.bytes().all(|b| b.is_ascii_digit()) {
        let y: i32 = date_part[0..4].parse().ok()?;
        let m: u32 = date_part[4..6].parse().ok()?;
        let d: u32 = date_part[6..8].parse().ok()?;
        return NaiveDate::from_ymd_opt(y, m, d);
    }
    // Also accept ISO8601 `YYYY-MM-DD` (Ruby's `series_end.iso8601` -> `2028-11-23T00:01:00Z`)
    // Wait: Ruby `format_date` takes date[0,4], date[4,2], date[6,2], which only works for YYYYMMDD
    // UNLESS `series_end.iso8601` fails `format_date`? Wait: in Ruby:
    // `"2028-11-23"[0,4]="2028"`, `[4,2]="-1"` -> `-1` (Dec!!), `[6,2]="1-"` -> `1` -> `Date.new(2028, -1, 1)` succeeds in Ruby!!
    // So Ruby's `format_date` accepts `YYYY-MM-DDTHH:MM:SSZ` too!
    if date_part.len() == 10 && date_part.as_bytes()[4] == b'-' && date_part.as_bytes()[7] == b'-' {
        return NaiveDate::parse_from_str(date_part, "%Y-%m-%d").ok();
    }
    None
}

fn parse_until_utc(raw: &str, tz: &CalTz) -> Option<NaiveDateTime> {
    // 1. Standard RFC 3339 / ISO 8601 with dashes
    if let Some(dt) = tz.parse_iso8601(raw) {
        return Some(dt);
    }
    // 2. Basic iCalendar format: YYYYMMDDTHHMMSSZ or YYYYMMDDTHHMMSS or YYYYMMDD
    if raw.len() == 16 && raw.ends_with('Z') && raw.as_bytes()[8] == b'T' {
        let y: i32 = raw[0..4].parse().ok()?;
        let m: u32 = raw[4..6].parse().ok()?;
        let d: u32 = raw[6..8].parse().ok()?;
        let hh: u32 = raw[9..11].parse().ok()?;
        let mm: u32 = raw[11..13].parse().ok()?;
        let ss: u32 = raw[13..15].parse().ok()?;
        return NaiveDate::from_ymd_opt(y, m, d)?.and_hms_opt(hh, mm, ss);
    }
    if raw.len() == 15 && raw.as_bytes()[8] == b'T' {
        let y: i32 = raw[0..4].parse().ok()?;
        let m: u32 = raw[4..6].parse().ok()?;
        let d: u32 = raw[6..8].parse().ok()?;
        let hh: u32 = raw[9..11].parse().ok()?;
        let mm: u32 = raw[11..13].parse().ok()?;
        let ss: u32 = raw[13..15].parse().ok()?;
        let ndt = NaiveDate::from_ymd_opt(y, m, d)?.and_hms_opt(hh, mm, ss)?;
        return Some(tz.local_to_utc(ndt));
    }
    if raw.len() == 8 && raw.bytes().all(|b| b.is_ascii_digit()) {
        let y: i32 = raw[0..4].parse().ok()?;
        let m: u32 = raw[4..6].parse().ok()?;
        let d: u32 = raw[6..8].parse().ok()?;
        let date = NaiveDate::from_ymd_opt(y, m, d)?;
        return Some(tz.end_of_day_utc(date));
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ByDay {
    nth: Option<i32>,
    weekday: Weekday,
}

fn parse_weekday(s: &str) -> Option<Weekday> {
    Some(match s {
        "MO" => Weekday::Mon,
        "TU" => Weekday::Tue,
        "WE" => Weekday::Wed,
        "TH" => Weekday::Thu,
        "FR" => Weekday::Fri,
        "SA" => Weekday::Sat,
        "SU" => Weekday::Sun,
        _ => return None,
    })
}

fn parse_byday_list(raw: &str) -> Option<Vec<ByDay>> {
    let mut out = Vec::new();
    for tok in raw.split(',') {
        let t = tok.trim();
        if t.len() < 2 {
            return None;
        }
        let wd = parse_weekday(&t[t.len() - 2..])?;
        let prefix = &t[..t.len() - 2];
        let nth = if prefix.is_empty() {
            None
        } else {
            let n: i32 = prefix.parse().ok()?;
            if n == 0 {
                return None;
            }
            Some(n)
        };
        out.push(ByDay { nth, weekday: wd });
    }
    if out.is_empty() { None } else { Some(out) }
}

fn weekday_index_from_wkst(wd: Weekday, wkst: Weekday) -> u32 {
    let a = wd.num_days_from_monday();
    let b = wkst.num_days_from_monday();
    (a + 7 - b) % 7
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

fn add_months(year: i32, month: u32, add: i32) -> (i32, u32) {
    let total = year * 12 + (month as i32 - 1) + add;
    let ny = total.div_euclid(12);
    let nm = (total.rem_euclid(12) + 1) as u32;
    (ny, nm)
}

/// Validate and expand an RRULE into UTC `dtstart` timestamps (up to `max_take`, validating
/// that total occurrences do not exceed `RECURRING_EVENT_LIMIT`).
pub(crate) fn validate_and_expand_rrule(
    rrule: &str,
    dtstart_utc: NaiveDateTime,
    tz: &CalTz,
    max_take: usize,
) -> Result<Vec<NaiveDateTime>, RruleError> {
    let opts = parse_rrule_fields(rrule)?;
    validate_common_opts(&opts)?;

    for k in opts.keys() {
        if !matches!(
            k.as_str(),
            "FREQ" | "INTERVAL" | "COUNT" | "UNTIL" | "BYDAY" | "BYMONTHDAY" | "BYMONTH" | "WKST" | "BYSETPOS"
        ) {
            return Err(RruleError::Unported("complex rrule parameter"));
        }
    }

    let freq = match opts.get("FREQ").map(String::as_str) {
        Some("DAILY") => Freq::Daily,
        Some("WEEKLY") => Freq::Weekly,
        Some("MONTHLY") => Freq::Monthly,
        Some("YEARLY") => Freq::Yearly,
        other => {
            return Err(RruleError::BadRequest(format!(
                "Failed parsing the event's recurrence rule: Invalid FREQ '{}'",
                other.unwrap_or("")
            )));
        }
    };

    let interval: i32 = opts
        .get("INTERVAL")
        .and_then(|s| s.parse().ok())
        .filter(|&n: &i32| n > 0)
        .ok_or_else(|| RruleError::BadRequest("INTERVAL must be > 0".into()))?;

    let count_opt: Option<usize> = opts.get("COUNT").and_then(|s| s.parse().ok());
    let until_opt: Option<NaiveDateTime> = match opts.get("UNTIL") {
        Some(u) => Some(parse_until_utc(u, tz).ok_or_else(|| {
            RruleError::BadRequest(format!("Failed parsing the event's recurrence rule: Invalid UNTIL '{u}'"))
        })?),
        None => None,
    };

    let wkst = match opts.get("WKST") {
        Some(w) => parse_weekday(w).ok_or_else(|| {
            RruleError::BadRequest(format!("Failed parsing the event's recurrence rule: Invalid WKST '{w}'"))
        })?,
        None => Weekday::Mon,
    };

    let byday = match opts.get("BYDAY") {
        Some(bd) => Some(parse_byday_list(bd).ok_or_else(|| {
            RruleError::BadRequest(format!("Failed parsing the event's recurrence rule: Invalid BYDAY '{bd}'"))
        })?),
        None => None,
    };

    let bymonthday: Option<Vec<i32>> = match opts.get("BYMONTHDAY") {
        Some(bmd) => {
            let mut v = Vec::new();
            for tok in bmd.split(',') {
                let n: i32 = tok.trim().parse().map_err(|_| {
                    RruleError::BadRequest(format!("Failed parsing the event's recurrence rule: Invalid BYMONTHDAY '{bmd}'"))
                })?;
                if n == 0 || n < -31 || n > 31 {
                    return Err(RruleError::BadRequest(format!(
                        "Failed parsing the event's recurrence rule: Invalid BYMONTHDAY '{bmd}'"
                    )));
                }
                v.push(n);
            }
            Some(v)
        }
        None => None,
    };

    let bymonth: Option<Vec<u32>> = match opts.get("BYMONTH") {
        Some(bm) => {
            let mut v = Vec::new();
            for tok in bm.split(',') {
                let m: u32 = tok.trim().parse().map_err(|_| {
                    RruleError::BadRequest(format!("Failed parsing the event's recurrence rule: Invalid BYMONTH '{bm}'"))
                })?;
                if !(1..=12).contains(&m) {
                    return Err(RruleError::BadRequest(format!(
                        "Failed parsing the event's recurrence rule: Invalid BYMONTH '{bm}'"
                    )));
                }
                v.push(m);
            }
            v.sort_unstable();
            v.dedup();
            Some(v)
        }
        None => None,
    };

    // BYSETPOS picks from each month's (MONTHLY) or year's (YEARLY) candidates
    let bysetpos: Option<Vec<i32>> = match opts.get("BYSETPOS") {
        None => None,
        Some(_) if !matches!(freq, Freq::Monthly | Freq::Yearly) => {
            return Err(RruleError::Unported("complex rrule parameter"));
        }
        Some(raw) => {
            let v: Option<Vec<i32>> = raw
                .split(',')
                .map(|t| t.trim().parse::<i32>().ok().filter(|n| *n != 0 && (-366..=366).contains(n)))
                .collect();
            Some(v.ok_or(RruleError::Unported("complex rrule parameter"))?)
        }
    };
    let set_pos = |dates: Vec<NaiveDate>| -> Vec<NaiveDate> {
        let Some(ps) = &bysetpos else { return dates };
        let n = dates.len() as i32;
        let mut picked: Vec<NaiveDate> = ps
            .iter()
            .filter_map(|&p| {
                let i = if p > 0 { p - 1 } else { n + p };
                (0..n).contains(&i).then(|| dates[i as usize])
            })
            .collect();
        picked.sort_unstable();
        picked.dedup();
        picked
    };

    let local_start = tz.utc_to_local(dtstart_utc);
    let start_date = local_start.date();
    let wall_time: NaiveTime = local_start.time();
    let check_limit = RECURRING_EVENT_LIMIT + 1;
    let target_count = count_opt.map(|c| c.min(check_limit)).unwrap_or(check_limit);

    let mut out: Vec<NaiveDateTime> = Vec::new();

    let push_date = |d: NaiveDate, out: &mut Vec<NaiveDateTime>| -> bool {
        let cand_utc = tz.local_to_utc(d.and_time(wall_time));
        if cand_utc < dtstart_utc {
            return true;
        }
        if let Some(until) = until_opt {
            if cand_utc > until {
                return false;
            }
        }
        out.push(cand_utc);
        out.len() < target_count
    };

    match freq {
        Freq::Daily => {
            let mut cur = start_date;
            for _ in 0..200_000 {
                let ok_month = bymonth.as_ref().is_none_or(|ms| ms.contains(&cur.month()));
                let ok_mday = bymonthday.as_ref().is_none_or(|mds| {
                    let dim = days_in_month(cur.year(), cur.month()) as i32;
                    mds.iter().any(|&m| {
                        let day = if m > 0 { m } else { dim + 1 + m };
                        day == cur.day() as i32
                    })
                });
                let ok_wday = byday.as_ref().is_none_or(|bds| bds.iter().any(|b| b.weekday == cur.weekday()));
                if ok_month && ok_mday && ok_wday {
                    if !push_date(cur, &mut out) {
                        break;
                    }
                } else if let Some(until) = until_opt {
                    if tz.local_to_utc(cur.and_time(wall_time)) > until {
                        break;
                    }
                }
                cur += Duration::days(interval as i64);
            }
        }
        Freq::Weekly => {
            // Find start of the week containing `start_date` based on `wkst`
            let offset = weekday_index_from_wkst(start_date.weekday(), wkst) as i64;
            let mut week_start = start_date - Duration::days(offset);
            let mut weekdays: Vec<Weekday> = match &byday {
                Some(bds) => bds.iter().map(|b| b.weekday).collect(),
                None => vec![start_date.weekday()],
            };
            weekdays.sort_by_key(|&w| weekday_index_from_wkst(w, wkst));
            weekdays.dedup();

            'outer_w: for _ in 0..50_000 {
                for &wd in &weekdays {
                    let d = week_start + Duration::days(weekday_index_from_wkst(wd, wkst) as i64);
                    if let Some(ref ms) = bymonth {
                        if !ms.contains(&d.month()) {
                            continue;
                        }
                    }
                    if !push_date(d, &mut out) {
                        break 'outer_w;
                    }
                }
                week_start += Duration::weeks(interval as i64);
                if let Some(until) = until_opt {
                    if tz.local_to_utc(week_start.and_time(wall_time)) > until {
                        break;
                    }
                }
            }
        }
        Freq::Monthly => {
            let mut year = start_date.year();
            let mut month = start_date.month();
            'outer_m: for _ in 0..10_000 {
                if bymonth.as_ref().is_none_or(|ms| ms.contains(&month)) {
                    let dates = set_pos(matching_dates_in_month(year, month, start_date.day(), &byday, &bymonthday));
                    for d in dates {
                        if !push_date(d, &mut out) {
                            break 'outer_m;
                        }
                    }
                }
                let (ny, nm) = add_months(year, month, interval);
                year = ny;
                month = nm;
                if let Some(until) = until_opt {
                    if let Some(first) = NaiveDate::from_ymd_opt(year, month, 1) {
                        if tz.local_to_utc(first.and_time(wall_time)) > until {
                            break;
                        }
                    }
                }
            }
        }
        Freq::Yearly => {
            let mut year = start_date.year();
            let months: Vec<u32> = bymonth.unwrap_or_else(|| vec![start_date.month()]);
            'outer_y: for _ in 0..2_000 {
                let mut dates = Vec::new();
                for &month in &months {
                    dates.extend(matching_dates_in_month(year, month, start_date.day(), &byday, &bymonthday));
                }
                for d in set_pos(dates) {
                    if !push_date(d, &mut out) {
                        break 'outer_y;
                    }
                }
                year += interval;
                if let Some(until) = until_opt {
                    if let Some(first) = NaiveDate::from_ymd_opt(year, 1, 1) {
                        if tz.local_to_utc(first.and_time(wall_time)) > until {
                            break;
                        }
                    }
                }
            }
        }
    }

    if out.len() > RECURRING_EVENT_LIMIT {
        return Err(RruleError::BadRequest(format!(
            "A maximum of {RECURRING_EVENT_LIMIT} events may be created"
        )));
    }
    out.truncate(max_take);
    Ok(out)
}

fn matching_dates_in_month(
    year: i32,
    month: u32,
    default_day: u32,
    byday: &Option<Vec<ByDay>>,
    bymonthday: &Option<Vec<i32>>,
) -> Vec<NaiveDate> {
    let dim = days_in_month(year, month);
    let mut dates = Vec::new();
    if let Some(bds) = byday {
        for bd in bds {
            let all_wd: Vec<NaiveDate> = (1..=dim)
                .filter_map(|d| NaiveDate::from_ymd_opt(year, month, d))
                .filter(|d| d.weekday() == bd.weekday)
                .collect();
            match bd.nth {
                None => dates.extend(all_wd),
                Some(n) if n > 0 => {
                    if let Some(&d) = all_wd.get((n - 1) as usize) {
                        dates.push(d);
                    }
                }
                Some(n) => {
                    let idx = all_wd.len() as i32 + n;
                    if idx >= 0 {
                        if let Some(&d) = all_wd.get(idx as usize) {
                            dates.push(d);
                        }
                    }
                }
            }
        }
        if let Some(mds) = bymonthday {
            dates.retain(|d| {
                mds.iter().any(|&m| {
                    let target = if m > 0 { m } else { dim as i32 + 1 + m };
                    target == d.day() as i32
                })
            });
        }
    } else if let Some(mds) = bymonthday {
        for &m in mds {
            let day = if m > 0 { m } else { dim as i32 + 1 + m };
            if day >= 1 && day <= dim as i32 {
                if let Some(d) = NaiveDate::from_ymd_opt(year, month, day as u32) {
                    dates.push(d);
                }
            }
        }
    } else if default_day <= dim {
        if let Some(d) = NaiveDate::from_ymd_opt(year, month, default_day) {
            dates.push(d);
        }
    }
    dates.sort_unstable();
    dates.dedup();
    dates
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_weekly_and_budapest_dst() {
        let utc = CalTz::utc();
        let start = NaiveDate::from_ymd_opt(2026, 1, 7).unwrap().and_hms_opt(9, 0, 0).unwrap();
        let list = validate_and_expand_rrule("FREQ=WEEKLY;INTERVAL=1;COUNT=3", start, &utc, 400).unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0], start);
        assert_eq!(list[1], start + Duration::weeks(1));
        assert_eq!(list[2], start + Duration::weeks(2));

        // Budapest all-day across DST: 2024-05-22 00:00 CEST = 2024-05-21T22:00:00Z
        // In winter (Nov), 00:00 CET = 23:00:00Z previous day!
        let budapest = CalTz::resolve(Some("Europe/Budapest")).unwrap();
        let b_start = NaiveDate::from_ymd_opt(2024, 5, 21).unwrap().and_hms_opt(22, 0, 0).unwrap();
        let b_list = validate_and_expand_rrule("FREQ=WEEKLY;COUNT=52;INTERVAL=1;BYDAY=WE", b_start, &budapest, 400).unwrap();
        assert_eq!(b_list.len(), 52);
        assert_eq!(b_list[0], b_start);
        // Every occurrence must be midnight in Budapest!
        for dt in &b_list {
            let local = budapest.utc_to_local(*dt);
            assert_eq!(local.time(), NaiveTime::from_hms_opt(0, 0, 0).unwrap());
            assert_eq!(local.weekday(), Weekday::Wed);
        }
    }

    #[test]
    fn validates_errors_and_updates_counts() {
        let utc = CalTz::utc();
        let start = NaiveDate::from_ymd_opt(2026, 1, 7).unwrap().and_hms_opt(9, 0, 0).unwrap();
        assert!(matches!(
            validate_and_expand_rrule("FREQ=WEEKLY;INTERVAL=1;", start, &utc, 400),
            Err(RruleError::BadRequest(m)) if m == "Missing COUNT or UNTIL"
        ));
        assert!(matches!(
            validate_and_expand_rrule("FREQ=WEEKLY;INTERVAL=1;COUNT=401", start, &utc, 400),
            Err(RruleError::BadRequest(m)) if m == "COUNT must be <= 400"
        ));
        assert_eq!(
            update_rrule_count("FREQ=WEEKLY;INTERVAL=1;COUNT=3", 1),
            "FREQ=WEEKLY;INTERVAL=1;COUNT=1"
        );
        assert_eq!(
            update_rrule_count_or_until("FREQ=DAILY;INTERVAL=1;UNTIL=20261231T000000Z", 5),
            "FREQ=DAILY;INTERVAL=1;COUNT=5"
        );
    }
}
