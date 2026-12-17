//! Fugit-compatible cron parser and scheduler (`Fugit::Cron`) plus ERB-backed
//! `config/periodic_jobs.yml` override loader.
//!
//! Supports 5-field and 6-field (leading seconds) expressions, aliases
//! (`@yearly`, `@annually`, `@monthly`, `@weekly`, `@daily`, `@midnight`,
//! `@noon`, `@hourly`), trailing IANA or fixed-offset timezones with DST
//! transitions, wrap-around ranges (`22-2`, `FRI-MON`), hour `24` -> `0`,
//! leading slash (`/15`), negative/last monthdays (`L`, `last`, `-1`),
//! Nth/last weekdays (`MON#1`, `FRI#L`, `FRI#-1`), modulo weekdays
//! (`MON%2`, `MON%2+1`), and `&` AND day matching (`13 * FRI&`).

use std::collections::HashMap;
use std::sync::Arc;

use canvas_core::timezone::{TzData, load_tz_cached, tzinfo_name};
use canvas_core::yaml::Value;
use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, Timelike};

use crate::erb::{self, Context};

const MAX_ITERATION_COUNT: usize = 2048;
/// `EtOrbi::EoTime::RWEEK_REF_DEFAULT = '2018-12-31'` (Monday).
const RWEEK_REF_ORDINAL_DAYS: i64 = 737_059; // NaiveDate::from_ymd_opt(2018, 12, 31).num_days_from_ce()

#[derive(Debug, Clone)]
enum CronTz {
    Utc,
    Fixed(i32),
    Iana(Arc<TzData>),
}

impl CronTz {
    fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim();
        if s.is_empty() {
            return None;
        }
        // Fixed offset delta: [-+]([01][0-9]|2[0-4]):?(00|15|30|45)
        if let Some(off) = parse_offset_delta(s) {
            return Some(CronTz::Fixed(off));
        }
        if matches!(s, "UTC" | "Etc/UTC" | "GMT" | "Etc/GMT" | "Z") {
            return Some(CronTz::Utc);
        }
        // Validate IANA/Rails timezone name via TZif loader
        let data = load_tz_cached(tzinfo_name(s)).or_else(|| load_tz_cached(s))?;
        Some(CronTz::Iana(data))
    }

    fn offset_at_utc(&self, utc_secs: i64) -> i32 {
        match self {
            CronTz::Utc => 0,
            CronTz::Fixed(off) => *off,
            CronTz::Iana(data) => data.offset_at_utc(utc_secs),
        }
    }

    /// Convert a local wall-clock timestamp `(y, m, d, 0, 0, 0)` to UTC unix seconds.
    /// Returns `None` if the local time falls in a DST spring-forward gap (`TZInfo::PeriodNotFound`).
    fn local_midnight_to_utc(&self, date: NaiveDate) -> Option<i64> {
        let local_secs = date.and_hms_opt(0, 0, 0)?.and_utc().timestamp();
        match self {
            CronTz::Utc => Some(local_secs),
            CronTz::Fixed(off) => Some(local_secs - i64::from(*off)),
            CronTz::Iana(data) => {
                // Probe offsets around local_secs to detect gap vs exact match
                let off_before = data.offset_at_utc(local_secs - 86_400);
                let off_after = data.offset_at_utc(local_secs + 86_400);
                let mut candidates = Vec::with_capacity(2);
                for off in [off_before, off_after] {
                    let cand = local_secs - i64::from(off);
                    if data.offset_at_utc(cand) == off && !candidates.contains(&cand) {
                        candidates.push(cand);
                    }
                }
                if candidates.is_empty() {
                    let off_mid = data.offset_at_utc(local_secs);
                    let cand_mid = local_secs - i64::from(off_mid);
                    if data.offset_at_utc(cand_mid) == off_mid {
                        return Some(cand_mid);
                    }
                    // Spring-forward gap at midnight
                    None
                } else {
                    candidates.sort_unstable();
                    Some(candidates[0])
                }
            }
        }
    }
}

fn parse_offset_delta(s: &str) -> Option<i32> {
    let bytes = s.as_bytes();
    let sign = match *bytes.first()? {
        b'+' => 1i32,
        b'-' => -1i32,
        _ => return None,
    };
    let rest = &s[1..];
    let (h_str, m_str) = if let Some((h, m)) = rest.split_once(':') {
        (h, m)
    } else if rest.len() == 4 {
        (&rest[..2], &rest[2..])
    } else {
        return None;
    };
    if h_str.len() != 2 || m_str.len() != 2 {
        return None;
    }
    let h: i32 = h_str.parse().ok()?;
    let m: i32 = m_str.parse().ok()?;
    if h > 24 || !matches!(m, 0 | 15 | 30 | 45) {
        return None;
    }
    Some(sign * (h * 3600 + m * 60))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum WeekdayRule {
    Any(u32),
    /// Positive (1..=5 from start of month) or negative (-5..=-1 from end of month).
    NthInMonth(u32, i32),
    /// `(wday, modulus, offset)` matching `(rweek % modulus) == (offset % modulus)`.
    Modulo(u32, i64, i64),
}

#[derive(Debug, Clone)]
pub struct Cron {
    seconds: Vec<u32>,
    minutes: Option<u64>,
    hours: Option<u64>,
    /// Positive (1..=31) or negative (-31..=-1 where -1 = last day of month). `None` means `*`.
    monthdays: Option<Vec<i32>>,
    months: Option<u64>,
    weekdays: Option<Vec<WeekdayRule>>,
    day_and: bool,
    tz: CronTz,
}

const MONTH_NAMES: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const WEEKDAY_NAMES: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
const MAX_DAYS: [i32; 13] = [0, 31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

fn parse_named_or_int(raw: &str, min: i32, max: i32, names: &[&str], allow_last: bool) -> Option<i32> {
    let s = raw.trim();
    if allow_last && (s.eq_ignore_ascii_case("l") || s.eq_ignore_ascii_case("last")) {
        return Some(-1);
    }
    if let Ok(n) = s.parse::<i32>() {
        if allow_last && n < 0 {
            return ((-max)..=-min).contains(&n).then_some(n);
        }
        return (min..=max).contains(&n).then_some(n);
    }
    names
        .iter()
        .position(|name| name.eq_ignore_ascii_case(s))
        .map(|idx| idx as i32 + min)
}

fn expand_range(min: i32, max: i32, start: i32, end: i32, step: usize) -> Option<Vec<i32>> {
    if step == 0 {
        return None;
    }
    if (start < 0 && end > 0) || (end < 0 && start > 0) {
        return None;
    }
    let (rmin, rmax) = if start < 0 { (-max, -1) } else { (min, max) };
    let mut seq = Vec::new();
    let mut cur = start;
    let mut target = end;
    let limit = (2 * max.abs()) as usize + 4;
    loop {
        seq.push(cur);
        if cur == target {
            break;
        }
        cur += 1;
        if cur > rmax {
            cur = rmin;
            if target > rmax {
                target = target - rmax - 1;
            }
        }
        if seq.len() > limit {
            return None;
        }
    }
    let mut out = Vec::new();
    for (i, v) in seq.into_iter().enumerate() {
        if i % step == 0 && !out.contains(&v) {
            out.push(v);
        }
    }
    Some(out)
}

/// Returns `Ok(None)` for wildcard (`*`), `Ok(Some(values))` for restricted list.
fn parse_numeric_field(
    field: &str,
    min: i32,
    max: i32,
    names: &[&str],
    allow_last: bool,
    hour_24_to_0: bool,
) -> Option<Option<Vec<i32>>> {
    let mut is_any = false;
    let mut values = Vec::new();
    let parts: Vec<&str> = field.split(',').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return None;
    }
    for item in parts {
        let (range_part, step_opt) = if let Some((l, r)) = item.split_once('/') {
            let step: usize = r.parse().ok()?;
            if step == 0 {
                return None;
            }
            (l, Some(step))
        } else {
            (item, None)
        };
        let step = step_opt.unwrap_or(1);
        if range_part.is_empty() || range_part == "*" {
            if step == 1 {
                is_any = true;
            } else {
                let cap = if hour_24_to_0 { 23 } else { max };
                values.extend(expand_range(min, cap, min, cap, step)?);
            }
        } else if let Some((a, b)) = split_range_dash(range_part) {
            let sta = parse_named_or_int(a, min, max, names, allow_last)?;
            let edn = parse_named_or_int(b, min, max, names, allow_last)?;
            let cap = if hour_24_to_0 { 23 } else { max };
            let sta_norm = if hour_24_to_0 && sta == 24 { 0 } else { sta };
            let edn_norm = if hour_24_to_0 && edn == 24 { 0 } else { edn };
            if sta_norm == min && edn_norm == cap && step == 1 {
                is_any = true;
            } else {
                values.extend(expand_range(min, cap, sta_norm, edn_norm, step)?);
            }
        } else {
            let mut n = parse_named_or_int(range_part, min, max, names, allow_last)?;
            if hour_24_to_0 && n == 24 {
                n = 0;
            }
            if step_opt.is_some() {
                let cap = if hour_24_to_0 { 23 } else { max };
                let end = if n < 0 { -1 } else { cap };
                values.extend(expand_range(min, cap, n, end, step)?);
            } else {
                values.push(n);
            }
        }
    }
    if is_any {
        return Some(None);
    }
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    values.dedup();
    Some(Some(values))
}

/// Split `a-b`, handling negative numbers like `-3--1` or `-1` (no range!).
fn split_range_dash(s: &str) -> Option<(&str, &str)> {
    let bytes = s.as_bytes();
    // Skip a leading `-` belonging to a negative start bound
    let start = usize::from(bytes.first() == Some(&b'-'));
    let rel = s[start..].find('-')?;
    let idx = start + rel;
    Some((&s[..idx], &s[idx + 1..]))
}

fn parse_weekdays(field: &str) -> Option<Option<Vec<WeekdayRule>>> {
    let parts: Vec<&str> = field.split(',').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return None;
    }
    let mut rules = Vec::new();
    let mut is_any = false;
    let parse_dow = |s: &str| -> Option<u32> {
        let n = parse_named_or_int(s, 0, 7, &WEEKDAY_NAMES, false)?;
        Some(if n == 7 { 0 } else { n as u32 })
    };
    for item in parts {
        if let Some((day_s, hash_s)) = item.split_once('#') {
            let wd = parse_dow(day_s)?;
            let nth = if hash_s.eq_ignore_ascii_case("l") || hash_s.eq_ignore_ascii_case("last") {
                -1
            } else {
                let v: i32 = hash_s.parse().ok()?;
                if !((-5..=-1).contains(&v) || (1..=5).contains(&v)) {
                    return None;
                }
                v
            };
            rules.push(WeekdayRule::NthInMonth(wd, nth));
            continue;
        }
        if let Some((day_s, mod_s)) = item.split_once('%') {
            let wd = parse_dow(day_s)?;
            let (m_str, off_str) = mod_s.split_once('+').unwrap_or((mod_s, "0"));
            let modulus: i64 = m_str.parse().ok()?;
            if modulus <= 0 {
                return None;
            }
            let offset: i64 = off_str.parse().ok()?;
            rules.push(WeekdayRule::Modulo(wd, modulus, offset));
            continue;
        }
        let (range_part, step_opt) = if let Some((l, r)) = item.split_once('/') {
            let step: usize = r.parse().ok()?;
            if step == 0 {
                return None;
            }
            (l, Some(step))
        } else {
            (item, None)
        };
        let step = step_opt.unwrap_or(1);
        if range_part.is_empty() || range_part == "*" {
            if step == 1 {
                is_any = true;
            } else {
                for d in (0..=6).step_by(step) {
                    rules.push(WeekdayRule::Any(d));
                }
            }
        } else if let Some((a, b)) = range_part.split_once('-') {
            let sta = parse_named_or_int(a, 0, 7, &WEEKDAY_NAMES, false)?;
            let mut edn = parse_named_or_int(b, 0, 7, &WEEKDAY_NAMES, false)?;
            if sta > edn {
                edn += 7;
            }
            for d in (sta..=edn).step_by(step) {
                let wd = (d % 7) as u32;
                rules.push(WeekdayRule::Any(wd));
            }
        } else {
            let wd = parse_dow(range_part)?;
            if step_opt.is_some() {
                // Fugit `determine_weekdays`: `(a..a).step(sl)` -> just `a`
                rules.push(WeekdayRule::Any(wd));
            } else {
                rules.push(WeekdayRule::Any(wd));
            }
        }
    }
    if is_any {
        return Some(None);
    }
    if rules.is_empty() {
        return None;
    }
    Some(Some(rules))
}

fn values_to_mask(vals: Option<Vec<i32>>) -> Option<u64> {
    vals.map(|vs| {
        let mut mask = 0u64;
        for v in vs {
            if (0..64).contains(&v) {
                mask |= 1u64 << v;
            }
        }
        mask
    })
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let next = if month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(year, month + 1, 1)
    };
    next.and_then(|d| d.pred_opt()).map_or(30, |d| d.day())
}

impl Cron {
    pub fn parse(line: &str) -> Option<Self> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }
        // Expand Fugit `@alias` (preserving any trailing timezone token)
        let expanded: String;
        let effective = if trimmed.starts_with('@') {
            let mut split = trimmed.splitn(2, char::is_whitespace);
            let alias = split.next()?;
            let rest = split.next().map(str::trim).unwrap_or("");
            let base = match alias {
                "@hourly" => "0 * * * *",
                "@daily" | "@midnight" => "0 0 * * *",
                "@noon" => "0 12 * * *",
                "@weekly" => "0 0 * * 0",
                "@monthly" => "0 0 1 * *",
                "@yearly" | "@annually" => "0 0 1 1 *",
                _ => return None,
            };
            if rest.is_empty() {
                base
            } else {
                expanded = format!("{base} {rest}");
                &expanded
            }
        } else {
            trimmed
        };

        let fields: Vec<&str> = effective.split_whitespace().collect();
        match fields.as_slice() {
            [min, hou, dom, mon, dow] => Self::build(None, min, hou, dom, mon, dow, None),
            [a, b, c, d, e, f] => {
                // Try 6-field (seconds) first (matching Fugit's `alt(:second_cron, :classic_cron)`),
                // then 5-field + trailing timezone.
                Self::build(Some(a), b, c, d, e, f, None)
                    .or_else(|| Self::build(None, a, b, c, d, e, Some(f)))
            }
            [sec, min, hou, dom, mon, dow, tz] => {
                Self::build(Some(sec), min, hou, dom, mon, dow, Some(tz))
            }
            _ => None,
        }
    }

    fn build(
        sec: Option<&str>,
        min: &str,
        hou: &str,
        dom_raw: &str,
        mon: &str,
        dow_raw: &str,
        tz_raw: Option<&str>,
    ) -> Option<Self> {
        let tz = match tz_raw {
            None => CronTz::Utc,
            Some(s) => CronTz::parse(s)?,
        };
        let mut day_and = false;
        let dom = if let Some(stripped) = dom_raw.strip_suffix('&') {
            day_and = true;
            stripped
        } else {
            dom_raw
        };
        let dow = if let Some(stripped) = dow_raw.strip_suffix('&') {
            day_and = true;
            stripped
        } else {
            dow_raw
        };

        let seconds: Vec<u32> = match sec {
            None => vec![0],
            Some(s) => match parse_numeric_field(s, 0, 59, &[], false, false)? {
                None => (0..60).collect(),
                Some(vs) => vs.into_iter().map(|v| v as u32).collect(),
            },
        };
        let minutes = values_to_mask(parse_numeric_field(min, 0, 59, &[], false, false)?);
        let hours = values_to_mask(parse_numeric_field(hou, 0, 24, &[], false, true)?);
        let mut monthdays = parse_numeric_field(dom, 1, 31, &[], true, false)?;
        let mut months = values_to_mask(parse_numeric_field(mon, 1, 12, &MONTH_NAMES, false, false)?);
        let weekdays = parse_weekdays(dow)?;

        // Fugit `compact_month_days`: reject impossible (month, day) pairs like Feb 30 / Apr 31.
        if let (Some(mon_mask), Some(doms)) = (months, &monthdays) {
            let mut valid_months = 0u64;
            let mut valid_days = Vec::new();
            for m in 1..=12usize {
                if mon_mask & (1u64 << m) == 0 {
                    continue;
                }
                for &d in doms {
                    if d > MAX_DAYS[m] {
                        continue;
                    }
                    valid_months |= 1u64 << m;
                    if !valid_days.contains(&d) {
                        valid_days.push(d);
                    }
                }
            }
            if valid_months == 0 || valid_days.is_empty() {
                return None;
            }
            valid_days.sort_unstable();
            months = Some(valid_months);
            monthdays = Some(valid_days);
        }

        Some(Self {
            seconds,
            minutes,
            hours,
            monthdays,
            months,
            weekdays,
            day_and,
            tz,
        })
    }

    fn month_matches(&self, month: u32) -> bool {
        self.months.is_none_or(|m| m & (1u64 << month) != 0)
    }

    fn hour_matches(&self, hour: u32) -> bool {
        self.hours.is_none_or(|h| h & (1u64 << hour) != 0)
    }

    fn minute_matches(&self, min: u32) -> bool {
        self.minutes.is_none_or(|m| m & (1u64 << min) != 0)
    }

    fn second_matches(&self, sec: u32) -> bool {
        self.seconds.binary_search(&sec).is_ok()
    }

    fn monthday_matches(&self, date: NaiveDate) -> bool {
        let Some(ref doms) = self.monthdays else {
            return true;
        };
        let last_plus_one = days_in_month(date.year(), date.month()) as i32 + 1;
        let d = date.day() as i32;
        doms.iter()
            .any(|&spec| (if spec < 1 { last_plus_one + spec } else { spec }) == d)
    }

    fn weekday_matches(&self, date: NaiveDate) -> bool {
        let Some(ref rules) = self.weekdays else {
            return true;
        };
        let wday = date.weekday().num_days_from_sunday();
        let day = date.day() as i32;
        let dim = days_in_month(date.year(), date.month()) as i32;
        let pos_nth = 1 + (day - 1) / 7;
        let neg_nth = -1 - (dim - day) / 7;
        let rday = i64::from(date.num_days_from_ce()) - RWEEK_REF_ORDINAL_DAYS;
        let rweek = rday.div_euclid(7);
        rules.iter().any(|rule| match *rule {
            WeekdayRule::Any(w) => w == wday,
            WeekdayRule::NthInMonth(w, nth) => w == wday && (nth == pos_nth || nth == neg_nth),
            WeekdayRule::Modulo(w, m, off) => {
                w == wday && rweek.rem_euclid(m) == off.rem_euclid(m)
            }
        })
    }

    fn day_matches(&self, date: NaiveDate) -> bool {
        if self.monthdays.is_some() && self.weekdays.is_some() {
            if self.day_and {
                self.weekday_matches(date) && self.monthday_matches(date)
            } else {
                self.weekday_matches(date) || self.monthday_matches(date)
            }
        } else {
            self.weekday_matches(date) && self.monthday_matches(date)
        }
    }

    /// Compute the next UTC timestamp strictly after `now` (UTC), matching
    /// `Fugit::Cron#next_time(from).utc`.
    pub fn next(&self, now: NaiveDateTime) -> Option<NaiveDateTime> {
        let mut ifrom = now.and_utc().timestamp();
        let mut sfrom = (
            now.year(),
            now.month(),
            now.day(),
            now.hour(),
            now.minute(),
            now.second(),
        );
        let mut t_utc = ifrom;
        let mut zfrom = self.tz.offset_at_utc(t_utc);

        for _ in 0..MAX_ITERATION_COUNT {
            if t_utc == ifrom {
                t_utc += 1;
                continue;
            }
            let off = self.tz.offset_at_utc(t_utc);
            let local = DateTime::from_timestamp(t_utc + i64::from(off), 0)?.naive_utc();
            let date = local.date();

            if !self.month_matches(local.month()) {
                let (ny, nm) = if local.month() == 12 {
                    (local.year() + 1, 1)
                } else {
                    (local.year(), local.month() + 1)
                };
                let target_date = NaiveDate::from_ymd_opt(ny, nm, 1)?;
                t_utc = match self.tz.local_midnight_to_utc(target_date) {
                    Some(u) => u,
                    None => target_date.and_hms_opt(0, 0, 0)?.and_utc().timestamp() - i64::from(off),
                };
                continue;
            }
            if !self.day_matches(date) {
                // Fugit TimeCursor#inc_day: advance to next local midnight, handling DST gaps.
                t_utc += i64::from(24 - local.hour()) * 3600
                    - i64::from(local.minute()) * 60
                    - i64::from(local.second());
                let off2 = self.tz.offset_at_utc(t_utc);
                let local2 = DateTime::from_timestamp(t_utc + i64::from(off2), 0)?.naive_utc();
                if local2.hour() != 0 {
                    if local2.hour() < 12 {
                        if let Some(mid) = self.tz.local_midnight_to_utc(local2.date()) {
                            t_utc = mid;
                        } else {
                            t_utc += i64::from(24 - local2.hour()) * 3600;
                        }
                    } else {
                        t_utc += i64::from(24 - local2.hour()) * 3600;
                    }
                }
                continue;
            }
            if !self.hour_matches(local.hour()) {
                t_utc += i64::from(60 - local.minute()) * 60 - i64::from(local.second());
                continue;
            }
            if !self.minute_matches(local.minute()) {
                t_utc += i64::from(60 - local.second());
                continue;
            }
            if !self.second_matches(local.second()) {
                let sec = local.second();
                if let Some(&next_sec) = self.seconds.iter().find(|&&s| s > sec) {
                    t_utc += i64::from(next_sec - sec);
                } else {
                    t_utc += i64::from(60 - sec + self.seconds[0]);
                }
                continue;
            }

            let st = (
                local.year(),
                local.month(),
                local.day(),
                local.hour(),
                local.minute(),
                local.second(),
            );
            if st == sfrom && off != zfrom {
                ifrom = t_utc;
                sfrom = st;
                zfrom = off;
                continue;
            }
            return Some(DateTime::from_timestamp(t_utc, 0)?.naive_utc());
        }
        None
    }
}

pub(super) fn overrides(local: bool) -> Result<HashMap<String, Cron>, sqlx::Error> {
    let root = std::path::PathBuf::from(std::env::var_os("CANVAS_ROOT").unwrap_or_else(|| ".".into()));
    let path = root.join("config/periodic_jobs.yml");
    let config = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(e) => return Err(e.into()),
    };
    let env_name = std::env::var("RAILS_ENV")
        .unwrap_or_else(|_| if local { "test".into() } else { "production".into() });
    let ctx = Context::from_system(&env_name, &root);
    parse_overrides_with_erb(&config, &env_name, &ctx)
        .map_err(|message| sqlx::Error::Configuration(message.into()))
}

pub fn parse_overrides_with_erb(
    config: &str,
    environment: &str,
    ctx: &Context<'_>,
) -> Result<HashMap<String, Cron>, String> {
    let rendered = erb::render(config, ctx)?;
    parse_overrides(&rendered, environment)
}

fn parse_overrides(config: &str, environment: &str) -> Result<HashMap<String, Cron>, String> {
    let doc = canvas_core::yaml::decode(config).map_err(|e| e.to_string())?;
    let section = match doc.get(environment) {
        None | Some(Value::Nil) => return Ok(HashMap::new()),
        Some(section) => section.as_hash().ok_or("Expected periodic job mapping")?,
    };
    let mut entries = HashMap::new();
    for (key, value) in section {
        let name = key.as_str().ok_or("Invalid periodic job name")?;
        let cron = value
            .as_str()
            .and_then(Cron::parse)
            .ok_or_else(|| format!("Invalid cron override for {name}"))?;
        entries.insert(name.to_owned(), cron);
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_schedules_before_enqueuing() {
        for line in [
            "*/0 * * * *",
            "0 0 31 2 *",
            "0 0 30 2 *",
            "0 0 0 * *",
            "0 25 * * *",
            "@reboot",
            "0 0 * * * Mars/Olympus",
            "bad",
        ] {
            assert!(
                parse_overrides(&format!("test:\n  MyJob: '{line}'"), "test").is_err(),
                "expected error for {line}"
            );
        }
    }

    #[test]
    fn matches_fugit_for_named_days_steps_and_leap_years() {
        let now = "2027-03-15T12:00:00".parse().unwrap();
        for (line, expected) in [
            ("0 7 1 * MON", "2027-03-22T07:00:00"),
            ("17,31 4-18/2 * * 1-5", "2027-03-15T12:17:00"),
            ("0/15 * * * *", "2027-03-15T12:15:00"),
            ("/15 * * * *", "2027-03-15T12:15:00"),
            ("0 0 29 feb *", "2028-02-29T00:00:00"),
            ("0 0 * * 7", "2027-03-21T00:00:00"),
            ("0 0 * * SAT,SUN", "2027-03-20T00:00:00"),
            ("@daily", "2027-03-16T00:00:00"),
            ("@noon", "2027-03-16T12:00:00"),
            ("30 * * * * *", "2027-03-15T12:00:30"),
            ("*/15 * * * * *", "2027-03-15T12:00:15"),
            ("5 0 13 * * *", "2027-03-15T13:00:05"),
            ("0 22-2 * * *", "2027-03-15T22:00:00"),
            ("0 24 * * *", "2027-03-16T00:00:00"),
        ] {
            let config = format!("test:\n  MyJob: '{line}'\nproduction:\n  MyJob: '0 6 * * *'");
            let overrides = parse_overrides(&config, "test").unwrap();
            assert_eq!(
                overrides["MyJob"].next(now),
                Some(expected.parse().unwrap()),
                "cron={line}"
            );
        }
    }

    #[test]
    fn matches_fugit_timezones_dst_last_nth_modulo_and_and_operator() {
        for (line, from, expected) in [
            // DST spring-forward: 02:00 does not exist on 2026-03-08 in America/New_York
            (
                "0 2 * * * America/New_York",
                "2026-03-08T06:00:00",
                "2026-03-09T06:00:00",
            ),
            // DST fall-back
            (
                "0 1 * * * America/New_York",
                "2026-11-01T05:00:00",
                "2026-11-01T06:00:00",
            ),
            // Alias with timezone
            (
                "@daily America/New_York",
                "2026-07-04T03:00:00",
                "2026-07-04T04:00:00",
            ),
            // 6-field with fixed offset
            (
                "30 0 12 * * * +09:00",
                "2026-03-15T02:00:00",
                "2026-03-15T03:00:30",
            ),
            // Nth and last weekday
            ("0 0 * * MON#1", "2026-03-01T00:00:00", "2026-03-02T00:00:00"),
            ("0 0 * * FRI#L", "2026-03-01T00:00:00", "2026-03-27T00:00:00"),
            // Last day of month
            ("0 0 L * *", "2026-02-01T00:00:00", "2026-02-28T00:00:00"),
            // Friday the 13th (& AND)
            ("0 0 13 * FRI&", "2026-01-01T00:00:00", "2026-02-13T00:00:00"),
            // Modulo weekday (%2 and %2+1)
            ("0 0 * * MON%2", "2026-03-01T00:00:00", "2026-03-02T00:00:00"),
            ("0 0 * * MON%2+1", "2026-03-01T00:00:00", "2026-03-09T00:00:00"),
            // Additional Ruby Fugit oracle cases
            ("0 22-2 * * *", "2026-03-15T23:30:00", "2026-03-16T00:00:00"),
            ("50-10/5 * * * *", "2026-03-15T12:52:00", "2026-03-15T12:55:00"),
            ("0 0 * * FRI-MON", "2026-03-14T12:00:00", "2026-03-15T00:00:00"),
            ("0 0 1 NOV-FEB *", "2026-12-02T00:00:00", "2027-01-01T00:00:00"),
            ("0 0 -2 * *", "2026-02-01T00:00:00", "2026-02-27T00:00:00"),
            ("0 0 -3--1 * *", "2026-02-01T00:00:00", "2026-02-26T00:00:00"),
            ("0 0 * * MON#-1", "2026-03-01T00:00:00", "2026-03-30T00:00:00"),
            ("0 0 15 * MON&", "2026-01-01T00:00:00", "2026-06-15T00:00:00"),
            ("0 0 15 * MON", "2026-01-01T00:00:00", "2026-01-05T00:00:00"),
            ("0 12 * * * Europe/Paris", "2026-03-29T00:00:00", "2026-03-29T10:00:00"),
            ("0 2 * * * Europe/Paris", "2026-03-29T00:00:00", "2026-03-30T00:00:00"),
            ("@noon -05:00", "2026-06-01T16:00:00", "2026-06-01T17:00:00"),
            (
                "15,45 */2 9-17 * * 1-5 America/Denver",
                "2026-07-03T14:59:00",
                "2026-07-03T15:00:15",
            ),
        ] {
            let cron = Cron::parse(line).unwrap_or_else(|| panic!("failed to parse {line}"));
            let got = cron.next(from.parse().unwrap());
            assert_eq!(got, Some(expected.parse().unwrap()), "cron={line}");
        }
    }

    #[test]
    fn renders_erb_in_periodic_jobs_yml() {
        let lookup = |k: &str| (k == "REPORT_TZ").then(|| "America/New_York".to_string());
        let ctx = Context::with_lookup("production", ".", &lookup);
        let raw = r#"
production:
  Reporting::CountsReport.process: "<%= ENV['REPORT_CRON'] || '30 0 6 * * *' %> <%= ENV.fetch('REPORT_TZ', 'UTC') %>"
"#;
        let map = parse_overrides_with_erb(raw, "production", &ctx).unwrap();
        let next = map["Reporting::CountsReport.process"]
            .next("2026-07-04T09:00:00".parse().unwrap())
            .unwrap();
        // 06:00:30 EDT (UTC-4) == 10:00:30 UTC
        assert_eq!(next, "2026-07-04T10:00:30".parse().unwrap());
    }
}
