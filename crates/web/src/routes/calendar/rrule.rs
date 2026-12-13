//! `CalendarEventsApiController#validate_and_parse_rrule` (with
//! `RruleHelper`'s checks) and the rrule 0.8.0 gem's `RRule::Rule#all`,
//! ported step for step: `Rule#parse_options`, `Context`, the filters, the
//! frequencies and the generators.

use std::collections::HashMap;

use chrono::{Datelike, Duration, Months, NaiveDate, NaiveDateTime, Timelike};

use super::tz::CalTz;
use crate::api::paginate::ruby_to_i128;
use crate::time_parse::{Invalid, Parts};

pub(crate) const RECURRING_EVENT_LIMIT: usize = 400;

#[derive(Debug)]
pub(crate) enum RruleError {
    /// The 400 `{message:}` the controller renders.
    BadRequest(String),
    /// A Ruby exception outside the controller's rescue: its 500.
    Raised(&'static str, String),
    /// A date before the Gregorian reform, where Ruby's `Date` is Julian.
    Unmodeled,
}

impl From<RruleError> for crate::api::Fallback {
    /// The 500s; a 400 is the caller's to render.
    fn from(e: RruleError) -> Self {
        match e {
            RruleError::Raised(class, message) => crate::api::Fallback::raised(class, message),
            RruleError::BadRequest(_) | RruleError::Unmodeled => Invalid::Unmodeled.into(),
        }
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

/// `update_rrule_count`: `old_rrule.sub(/(COUNT=)(\d+)/, "\\1#{new_count}")`.
pub(crate) fn update_rrule_count(old_rrule: &str, new_count: usize) -> String {
    let mut from = 0;
    while let Some(pos) = old_rrule[from..].find("COUNT=").map(|p| p + from) {
        let after = &old_rrule[pos + 6..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 {
            return format!("{}{new_count}{}", &old_rrule[..pos + 6], &after[digits..]);
        }
        from = pos + 1;
    }
    old_rrule.to_string()
}

/// `update_rrule_count_or_until`: else `gsub(/UNTIL=[^;]+/, "COUNT=#{new_count}")`.
pub(crate) fn update_rrule_count_or_until(old_rrule: &str, new_count: usize) -> String {
    if old_rrule.contains("COUNT") {
        return update_rrule_count(old_rrule, new_count);
    }
    let mut out = String::with_capacity(old_rrule.len());
    let mut rest = old_rrule;
    while let Some(pos) = rest.find("UNTIL=") {
        let after = &rest[pos + 6..];
        let end = after.find(';').unwrap_or(after.len());
        if end == 0 {
            out.push_str(&rest[..pos + 6]);
            rest = after;
            continue;
        }
        out.push_str(&rest[..pos]);
        out.push_str(&format!("COUNT={new_count}"));
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// A Ruby exception: its class and message.
#[derive(Debug)]
struct Exc(&'static str, String);

impl Exc {
    fn nil(method: &str) -> Self {
        Exc("NoMethodError", format!("undefined method '{method}' for nil"))
    }

    fn coerce_nil() -> Self {
        Exc("TypeError", "nil can't be coerced into Integer".into())
    }
}

/// `String#split` on a literal: trailing empty fields dropped.
fn ruby_split(s: &str, sep: impl Fn(char) -> bool) -> Vec<&str> {
    let mut v: Vec<&str> = s.split(sep).collect();
    while v.last() == Some(&"") {
        v.pop();
    }
    v
}

/// `RruleHelper#rrule_parse`: `Hash[*rrule.sub(/^RRULE:/, "").split(/[;=]/)]`.
fn rrule_parse(rrule: &str) -> Result<HashMap<String, String>, Exc> {
    let mut s = rrule.to_string();
    if let Some(i) = std::iter::once(0)
        .chain(rrule.match_indices('\n').map(|(i, _)| i + 1))
        .find(|&i| rrule[i..].starts_with("RRULE:"))
    {
        s.replace_range(i..i + 6, "");
    }
    let parts = ruby_split(&s, |c| c == ';' || c == '=');
    if parts.len() % 2 == 1 {
        return Err(Exc("ArgumentError", "odd number of arguments for Hash".into()));
    }
    Ok(parts.chunks(2).map(|p| (p[0].to_string(), p[1].to_string())).collect())
}

/// `RruleHelper#rrule_validate_common_opts`.
fn validate_common_opts(opts: &HashMap<String, String>) -> Result<(), String> {
    let Some(interval) = opts.get("INTERVAL") else {
        return Err("Missing INTERVAL".into());
    };
    if ruby_to_i128(interval) <= 0 {
        return Err("INTERVAL must be > 0".into());
    }
    if !opts.contains_key("COUNT") && !opts.contains_key("UNTIL") {
        return Err("Missing COUNT or UNTIL".into());
    }
    if let Some(count) = opts.get("COUNT") {
        let n = ruby_to_i128(count);
        if n <= 0 {
            return Err("COUNT must be > 0".into());
        }
        if n > RECURRING_EVENT_LIMIT as i128 {
            return Err(format!("COUNT must be <= {RECURRING_EVENT_LIMIT}"));
        }
    } else if let Some(until) = opts.get("UNTIL")
        && !format_date_ok(until)
    {
        return Err(format!("Invalid UNTIL '{until}'"));
    }
    Ok(())
}

/// `rrule_parse` then `rrule_validate_common_opts`, for
/// `rrule_to_natural_language` (which reads any raise as nil).
pub(super) fn rrule_parse_fields(rrule: &str) -> Option<HashMap<String, String>> {
    let fields = rrule_parse(rrule).ok()?;
    validate_common_opts(&fields).ok()?;
    Some(fields)
}

/// `RruleHelper#format_date`: `I18n.l(Date.new(...), format: :medium)`.
pub(super) fn format_date(raw: &str) -> Option<String> {
    let (y, m, d) = format_date_parts(raw)?;
    if !valid_civil(y, m, d) {
        return None;
    }
    let mon = if m < 0 { m + 13 } else { m };
    let first = NaiveDate::from_ymd_opt(i32::try_from(y).ok()?, mon as u32, 1)?;
    let day = if d < 0 { end_of_month(first).day() as i128 + d + 1 } else { d };
    Some(first.with_day(day as u32)?.format("%b %-d, %Y").to_string())
}

/// The `to_i` of characters 0-3, 4-5 and 6-7 of the part before the first `T`.
fn format_date_parts(raw: &str) -> Option<(i128, i128, i128)> {
    let date = ruby_split(raw, |c| c == 'T').first().copied()?;
    let chars: Vec<char> = date.chars().collect();
    // `str[start, len]`: nil past the end, which `to_i`s to 0
    let piece = |start: usize, len: usize| -> i128 {
        if start > chars.len() {
            return 0;
        }
        ruby_to_i128(&chars[start..(start + len).min(chars.len())].iter().collect::<String>())
    };
    Some((piece(0, 4), piece(4, 2), piece(6, 2)))
}

/// Whether `RruleHelper#format_date` returns.
fn format_date_ok(raw: &str) -> bool {
    format_date_parts(raw).is_some_and(|(y, m, d)| valid_civil(y, m, d))
}

/// `Date.valid_civil?` under the Italian reform (Julian before 1582-10-15),
/// with negative months and days counting from the end.
fn valid_civil(year: i128, mon: i128, day: i128) -> bool {
    let mon = if mon < 0 { mon + 13 } else { mon };
    if !(1..=12).contains(&mon) {
        return false;
    }
    let julian = year < 1582 || (year == 1582 && mon < 10);
    let leap = if julian { year.rem_euclid(4) == 0 } else { (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 };
    let dim = match mon {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    let day = if day < 0 { dim + day + 1 } else { day };
    if !(1..=dim).contains(&day) {
        return false;
    }
    !(year == 1582 && mon == 10 && (5..=14).contains(&day))
}

/// `Integer(str)`: `None` is its ArgumentError. Saturates where Ruby would
/// grow a Bignum.
fn ruby_integer(raw: &str) -> Option<i128> {
    let s = raw.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r'));
    let (neg, s) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let lower = s.to_ascii_lowercase();
    let (radix, digits) = if let Some(d) = lower.strip_prefix("0x") {
        (16, d)
    } else if let Some(d) = lower.strip_prefix("0b") {
        (2, d)
    } else if let Some(d) = lower.strip_prefix("0o") {
        (8, d)
    } else if let Some(d) = lower.strip_prefix("0d") {
        (10, d)
    } else if lower.len() > 1 && lower.starts_with('0') {
        (8, lower.strip_prefix("0_").unwrap_or(&lower[1..]))
    } else {
        (10, lower.as_str())
    };
    if digits.is_empty() || digits.starts_with('_') || digits.ends_with('_') || digits.contains("__") {
        return None;
    }
    let mut n: i128 = 0;
    for c in digits.chars().filter(|&c| c != '_') {
        let d = c.to_digit(radix)? as i128;
        n = n.saturating_mul(radix as i128).saturating_add(d);
    }
    Some(if neg { -n } else { n })
}

/// `String#inspect` for the messages that quote their input.
fn ruby_inspect(s: &str) -> String {
    let mut out = String::from("\"");
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\x0c' => out.push_str("\\f"),
            '\x0b' => out.push_str("\\v"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\x1b' => out.push_str("\\e"),
            '#' if matches!(chars.peek(), Some('{' | '$' | '@')) => out.push_str("\\#"),
            c if (c as u32) < 0x20 || c == '\x7f' => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `Time.zone_offset(zone)` with the process zone UTC.
fn zone_offset(zone: &str) -> Option<i64> {
    let z = zone.to_ascii_uppercase();
    let b = z.as_bytes();
    let digits = |r: std::ops::Range<usize>| b.get(r.clone()).filter(|d| d.iter().all(u8::is_ascii_digit)).map(|_| z[r].parse::<i64>().unwrap());
    let sign = match b.first() {
        Some(b'+') => Some(1),
        Some(b'-') => Some(-1),
        _ => None,
    };
    if let Some(sign) = sign {
        if let (Some(h), Some(_)) = (digits(1..3), b.get(3)) {
            let colon = b[3] == b':';
            let m_at = if colon { 4 } else { 3 };
            if let Some(m) = digits(m_at..m_at + 2) {
                let end = m_at + 2;
                if b.len() == end {
                    return Some(sign * (h * 60 + m) * 60);
                }
                let s_at = if colon { end + 1 } else { end };
                if (!colon || b.get(end) == Some(&b':')) && b.len() == s_at + 2 {
                    if let Some(sec) = digits(s_at..s_at + 2) {
                        return Some(sign * ((h * 60 + m) * 60 + sec));
                    }
                }
            }
        }
        if b.len() == 3 && digits(1..3).is_some() {
            return Some(sign * digits(1..3).unwrap() * 3600);
        }
    }
    let hours = match z.as_str() {
        "UTC" | "Z" | "UT" | "GMT" => 0,
        "EST" => -5,
        "EDT" => -4,
        "CST" => -6,
        "CDT" => -5,
        "MST" => -7,
        "MDT" => -6,
        "PST" => -8,
        "PDT" => -7,
        s if s.len() == 1 => match s.as_bytes()[0] {
            c @ b'A'..=b'I' => (c - b'A' + 1) as i64,
            c @ b'K'..=b'M' => (c - b'K' + 10) as i64,
            c @ b'N'..=b'Y' => -((c - b'N' + 1) as i64),
            _ => return None,
        },
        _ => return None,
    };
    Some(hours * 3600)
}

fn month_days(year: i64, mon: i64) -> Option<i64> {
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    Some(match mon {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    })
}

/// `Time#apply_offset`.
fn apply_offset(f: &mut [i64; 6], off: i64) {
    let [year, mon, day, hour, min, sec] = f;
    let carry = |v: &mut i64, base: i64, delta: i64| -> i64 {
        *v += delta;
        let o = v.div_euclid(base);
        *v = v.rem_euclid(base);
        o
    };
    if off < 0 {
        let mut off = -off;
        let o = off.rem_euclid(60);
        off /= 60;
        if o != 0 {
            off += carry(sec, 60, o);
        }
        let o = off % 60;
        off /= 60;
        if o != 0 {
            off += carry(min, 60, o);
        }
        let o = off % 24;
        off /= 24;
        if o != 0 {
            off += carry(hour, 24, o);
        }
        if off != 0 {
            *day += off;
            if month_days(*year, *mon).is_some_and(|days| days < *day) {
                *mon += 1;
                if *mon > 12 {
                    *mon = 1;
                    *year += 1;
                }
                *day = 1;
            }
        }
    } else if off > 0 {
        let mut off = off;
        let o = off % 60;
        off /= 60;
        if o != 0 {
            off -= carry(sec, 60, -o);
        }
        let o = off % 60;
        off /= 60;
        if o != 0 {
            off -= carry(min, 60, -o);
        }
        let o = off % 24;
        off /= 24;
        if o != 0 {
            off -= carry(hour, 24, -o);
        }
        if off != 0 {
            *day -= off;
            if *day < 1 {
                *mon -= 1;
                if *mon < 1 {
                    *year -= 1;
                    *mon = 12;
                }
                *day = month_days(*year, *mon).unwrap_or(1);
            }
        }
    }
}

/// A parsed UNTIL: an instant, or past either end of chrono's range.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Bound {
    Before,
    At(NaiveDateTime),
    After,
}

/// `Time.utc(...)` (`Time.local` too, the process zone being UTC).
fn time_utc(f: [i64; 6], nanos: i64) -> Result<Bound, Exc> {
    let [year, mon, day, hour, min, sec] = f;
    match crate::time_parse::time_new(year, mon, day, hour, min, sec, nanos) {
        Ok(t) => Ok(Bound::At(t)),
        Err(Invalid::Raised(m)) => Err(Exc("ArgumentError", m)),
        Err(Invalid::Unmodeled) => Ok(if year > 0 { Bound::After } else { Bound::Before }),
    }
}

/// `Time.parse(str)` (`Date._parse(str, true)` and `make_time`), with the
/// process zone UTC.
fn time_parse(raw: &str, now_utc: NaiveDateTime) -> Result<Bound, Exc> {
    let mut p = crate::time_parse::date_parse(raw).map_err(|e| match e {
        Invalid::Raised(m) => Exc("ArgumentError", m),
        Invalid::Unmodeled => Exc("ArgumentError", String::new()),
    })?;
    // `_comp`: a two-digit year in the 20th or 21st century
    if let Some(y) = p.year.filter(|y| (0..=99).contains(y)) && two_digit_year(raw) {
        p.year = Some(if y >= 69 { y + 1900 } else { y + 2000 });
    }
    make_time(raw, &p, p.year, p.yday, p.mon, p.mday, now_utc)
}

/// Whether the year `Date._parse` read was written with two digits (the
/// `_comp` rule): the first run of digits is `yy`, `yymmdd` or `yymmddhhmmss`.
fn two_digit_year(raw: &str) -> bool {
    let first = raw.split(|c: char| !c.is_ascii_digit()).find(|run| !run.is_empty()).unwrap_or("");
    matches!(first.len(), 1 | 2 | 6 | 12)
}

fn make_time(
    raw: &str,
    p: &Parts,
    year: Option<i64>,
    yday: Option<i64>,
    mon: Option<i64>,
    day: Option<i64>,
    now_utc: NaiveDateTime,
) -> Result<Bound, Exc> {
    if year.is_none()
        && yday.is_none()
        && mon.is_none()
        && day.is_none()
        && p.hour.is_none()
        && p.min.is_none()
        && p.sec.is_none()
        && p.sec_fraction.is_none()
    {
        return Err(Exc("ArgumentError", format!("no time information in {}", ruby_inspect(raw))));
    }
    let off = p.zone.as_deref().and_then(zone_offset);
    let now = now_utc + Duration::seconds(off.unwrap_or(0));
    let off_year = year.unwrap_or(now.year() as i64);
    if let Some(yday) = yday {
        if !(1..=366).contains(&yday) {
            return Err(Exc("ArgumentError", format!("yday {yday} out of range")));
        }
        let (mut mon, mut day) = ((yday - 1) / 31 + 1, (yday - 1) % 31 + 1);
        let t = make_time(raw, p, year, None, Some(mon), Some(day), now_utc)?;
        let Bound::At(t) = t else { return Ok(t) };
        let t_yday = (t + Duration::seconds(off.unwrap_or(0))).ordinal() as i64;
        let diff = yday - t_yday;
        if diff == 0 {
            return Ok(Bound::At(t));
        }
        day += diff;
        if day > 28 && let Some(mday) = month_days(off_year, mon).filter(|&m| day > m) {
            mon += 1;
            if mon > 12 {
                return Err(Exc("ArgumentError", format!("yday {yday} out of range")));
            }
            day -= mday;
        }
        return make_time(raw, p, year, None, Some(mon), Some(day), now_utc);
    }
    let frac_nanos = p.sec_fraction.as_deref().map(|d| {
        (0..9).fold(0i64, |n, i| n * 10 + d.as_bytes().get(i).map_or(0, |b| (b - b'0') as i64))
    });
    let mut fields = [year, mon, day, p.hour, p.min, p.sec];
    let mut nanos = frac_nanos;
    let from_now = [
        now.year() as i64,
        now.month() as i64,
        now.day() as i64,
        now.hour() as i64,
        now.minute() as i64,
        now.second() as i64,
    ];
    match fields.iter().position(Option::is_some) {
        Some(first) => {
            for i in 0..first {
                fields[i] = Some(from_now[i]);
            }
        }
        None if nanos.is_none() => {
            fields = from_now.map(Some);
            nanos = Some(now.nanosecond() as i64 / 1000 * 1000);
        }
        None => fields = from_now.map(Some),
    }
    let defaults = [1970, 1, 1, 0, 0, 0];
    let mut f = [0i64; 6];
    for i in 0..6 {
        f[i] = fields[i].unwrap_or(defaults[i]);
    }
    if let Some(off) = off {
        apply_offset(&mut f, off);
    }
    time_utc(f, nanos.unwrap_or(0))
}

/// An `RRule::Weekday`: `index` into `SU MO ... SA`, and its ordinal.
#[derive(Clone, Copy, Debug)]
struct Weekday {
    index: Option<i64>,
    ordinal: Option<i64>,
}

const WEEKDAYS: [&str; 7] = ["SU", "MO", "TU", "WE", "TH", "FR", "SA"];

impl Weekday {
    /// `Weekday.parse`: the first match of `/([+-]?\d+)?([A-Z]{2})/`.
    fn parse(s: &str) -> Result<Self, Exc> {
        let b = s.as_bytes();
        let letters = |i: usize| b.get(i).is_some_and(u8::is_ascii_uppercase) && b.get(i + 1).is_some_and(u8::is_ascii_uppercase);
        for start in 0..b.len() {
            let mut i = start;
            if matches!(b[i], b'+' | b'-') {
                i += 1;
            }
            let digits_end = i + b[i.min(b.len())..].iter().take_while(|c| c.is_ascii_digit()).count();
            if digits_end > i && letters(digits_end) {
                let name = &s[digits_end..digits_end + 2];
                return Ok(Weekday {
                    index: WEEKDAYS.iter().position(|w| *w == name).map(|i| i as i64),
                    ordinal: Some(sat(ruby_to_i128(&s[start..digits_end]))),
                });
            }
            if letters(start) {
                let name = &s[start..start + 2];
                return Ok(Weekday { index: WEEKDAYS.iter().position(|w| *w == name).map(|i| i as i64), ordinal: None });
            }
        }
        Err(Exc::nil("[]"))
    }
}

fn sat(n: i128) -> i64 {
    n.clamp(i64::MIN.into(), i64::MAX.into()) as i64
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Freq {
    Secondly,
    Minutely,
    Hourly,
    Daily,
    Weekly,
    SimpleWeekly,
    Monthly,
    Yearly,
}

/// `Rule#parse_options`' result.
#[derive(Default)]
struct Options {
    freq: Option<String>,
    count: Option<i64>,
    until: Option<Bound>,
    interval: i64,
    byhour: Option<Vec<i64>>,
    byminute: Option<Vec<i64>>,
    bysecond: Option<Vec<i64>>,
    byweekday: Option<Vec<Weekday>>,
    bynweekday: Option<Vec<Weekday>>,
    bysetpos: Option<Vec<i64>>,
    wkst: Option<i64>,
    bymonth: Option<Vec<i64>>,
    bymonthday: Option<Vec<i64>>,
    byweekno: Option<Vec<i64>>,
    byyearday: Option<Vec<i64>>,
    simple_weekly: bool,
    /// The timeset's hours, minutes and seconds, each sorted.
    timeset: [Vec<i64>; 3],
}

fn to_i_list(value: Option<&str>) -> Result<Vec<i64>, Exc> {
    let v = value.ok_or_else(|| Exc::nil("split"))?;
    Ok(ruby_split(v, |c| c == ',').into_iter().map(|s| sat(ruby_to_i128(s))).collect())
}

/// `Rule#parse_options`, for a `dtstart` (local wall time) that is a Time.
fn parse_options(rule: &str, dtstart: NaiveDateTime, now_utc: NaiveDateTime) -> Result<Options, Exc> {
    let mut o = Options { interval: 1, wkst: Some(1), ..Default::default() };
    for param in ruby_split(rule.strip_prefix("RRULE:").unwrap_or(rule), |c| c == ';') {
        let mut kv = ruby_split(param, |c| c == '=').into_iter();
        let (option, value) = (kv.next(), kv.next());
        match option {
            Some("FREQ") => o.freq = value.map(str::to_string),
            Some("COUNT") => {
                let v = value.ok_or_else(|| Exc("TypeError", "can't convert nil into Integer".into()))?;
                let invalid = || Exc("RRule::InvalidRRule", "COUNT must be a non-negative integer".into());
                let i = ruby_integer(v).ok_or_else(invalid)?;
                if i < 0 {
                    return Err(invalid());
                }
                o.count = Some(sat(i));
            }
            Some("UNTIL") => {
                let v = value.ok_or_else(|| Exc("TypeError", "no implicit conversion of nil into String".into()))?;
                o.until = Some(time_parse(v, now_utc)?);
            }
            Some("INTERVAL") => {
                let i = value.and_then(ruby_integer).unwrap_or(0);
                if i <= 0 {
                    return Err(Exc("RRule::InvalidRRule", "INTERVAL must be a positive integer".into()));
                }
                o.interval = sat(i);
            }
            Some("BYHOUR") => o.byhour = Some(to_i_list(value)?),
            Some("BYMINUTE") => o.byminute = Some(to_i_list(value)?),
            Some("BYSECOND") => o.bysecond = Some(to_i_list(value)?),
            Some("BYDAY") => {
                let v = value.ok_or_else(|| Exc::nil("split"))?;
                o.byweekday = Some(ruby_split(v, |c| c == ',').into_iter().map(Weekday::parse).collect::<Result<_, _>>()?);
            }
            Some("BYSETPOS") => o.bysetpos = Some(to_i_list(value)?),
            Some("WKST") => o.wkst = value.and_then(|v| WEEKDAYS.iter().position(|w| *w == v)).map(|i| i as i64),
            Some("BYMONTH") => o.bymonth = Some(to_i_list(value)?),
            Some("BYMONTHDAY") => o.bymonthday = Some(to_i_list(value)?),
            Some("BYWEEKNO") => o.byweekno = Some(to_i_list(value)?),
            Some("BYYEARDAY") => o.byyearday = Some(to_i_list(value)?),
            _ => {}
        }
    }
    if o.byweekno.is_none() && o.byyearday.is_none() && o.byweekday.is_none() {
        match o.freq.as_deref() {
            Some("YEARLY") => {
                if o.bymonth.is_none() && !(o.bymonthday.is_some() && o.count.is_some()) {
                    o.bymonth = Some(vec![dtstart.month() as i64]);
                }
                o.bymonthday.get_or_insert_with(|| vec![dtstart.day() as i64]);
            }
            Some("MONTHLY") => {
                o.bymonthday.get_or_insert_with(|| vec![dtstart.day() as i64]);
            }
            Some("WEEKLY") => {
                o.simple_weekly = true;
                let wday = dtstart.weekday().num_days_from_sunday() as i64;
                o.byweekday = Some(vec![Weekday { index: Some(wday), ordinal: None }]);
            }
            _ => {}
        }
    }
    if let Some(all) = o.byweekday.take() {
        let (plain, nth): (Vec<_>, Vec<_>) = all.into_iter().partition(|w| w.ordinal.is_none());
        o.byweekday = Some(plain);
        o.bynweekday = Some(nth);
    }
    let pick = |list: &Option<Vec<i64>>, own: u32| -> Vec<i64> {
        let mut v = list.clone().filter(|l| !l.is_empty()).unwrap_or_else(|| vec![own as i64]);
        v.sort_unstable();
        v
    };
    o.timeset = [pick(&o.byhour, dtstart.hour()), pick(&o.byminute, dtstart.minute()), pick(&o.bysecond, dtstart.second())];
    Ok(o)
}

/// `Frequency.for_options`.
fn frequency_for(o: &Options) -> Result<Freq, Exc> {
    Ok(match o.freq.as_deref() {
        Some("SECONDLY") => Freq::Secondly,
        Some("MINUTELY") => Freq::Minutely,
        Some("HOURLY") => Freq::Hourly,
        Some("DAILY") => Freq::Daily,
        Some("WEEKLY") if o.simple_weekly && o.bymonth.is_none() => Freq::SimpleWeekly,
        Some("WEEKLY") => Freq::Weekly,
        Some("MONTHLY") => Freq::Monthly,
        Some("YEARLY") => Freq::Yearly,
        _ => return Err(Exc("RRule::InvalidRRule", "Valid FREQ value is required".into())),
    })
}

/// `Context`'s per-year tables.
struct Year {
    len: i64,
    next_len: i64,
    first_day: NaiveDate,
    first_wday: i64,
    /// Per index of `days_in_year` (January 1 through December 31 + 7 days).
    month: Vec<i64>,
    mday: Vec<i64>,
    neg_mday: Vec<i64>,
    week: Vec<i64>,
    neg_week: Vec<i64>,
    elapsed: Vec<i64>,
}

fn year_len(year: i32) -> i64 {
    if NaiveDate::from_ymd_opt(year, 2, 29).is_some() { 366 } else { 365 }
}

fn end_of_month(d: NaiveDate) -> NaiveDate {
    let (y, m) = if d.month() == 12 { (d.year() + 1, 1) } else { (d.year(), d.month() + 1) };
    NaiveDate::from_ymd_opt(y, m, 1).map_or(d, |n| n.pred_opt().unwrap_or(n))
}

impl Year {
    fn new(year: i32) -> Option<Self> {
        let first_day = NaiveDate::from_ymd_opt(year, 1, 1)?;
        let len = year_len(year);
        let (mut month, mut mday, mut neg_mday, mut week, mut neg_week) = (vec![], vec![], vec![], vec![], vec![]);
        for i in 0..len + 7 {
            let d = first_day.checked_add_signed(Duration::days(i))?;
            month.push(d.month() as i64);
            mday.push(d.day() as i64);
            neg_mday.push(d.day() as i64 - end_of_month(d).day() as i64 - 1);
            let iso = d.iso_week();
            week.push(iso.week() as i64);
            let last = NaiveDate::from_ymd_opt(iso.year(), 12, 28)?.iso_week().week() as i64;
            neg_week.push(iso.week() as i64 - last - 1);
        }
        let mut elapsed = vec![0];
        for m in 1..=12 {
            elapsed.push(end_of_month(NaiveDate::from_ymd_opt(year, m, 1)?).ordinal() as i64);
        }
        Some(Year {
            len,
            next_len: year_len(year + 1),
            first_day,
            first_wday: first_day.weekday().num_days_from_sunday() as i64,
            month,
            mday,
            neg_mday,
            week,
            neg_week,
            elapsed,
        })
    }

    /// `weekday_by_day_of_year[i]`: `((0..6).to_a * 54).drop(first_wday)`,
    /// negative indexes from the end.
    fn weekday(&self, i: i64) -> Option<i64> {
        let len = 378 - self.first_wday;
        let idx = if i < 0 { i.checked_add(len)? } else { i };
        (0..len).contains(&idx).then(|| (self.first_wday + idx) % 7)
    }

    fn at(v: &[i64], i: i64) -> Option<i64> {
        usize::try_from(i).ok().and_then(|i| v.get(i).copied())
    }

    /// `Context#day_of_year_within_range`.
    fn day_within(&self, wd: &Weekday, start: i64, end: i64) -> Result<Option<i64>, Exc> {
        let ordinal = wd.ordinal.unwrap_or(0);
        let doy = if ordinal < 0 {
            let doy = end.saturating_add(ordinal.saturating_add(1).saturating_mul(7));
            let w = self.weekday(doy).ok_or_else(|| Exc::nil("-"))?;
            let wday = wd.index.ok_or_else(Exc::coerce_nil)?;
            doy - (w - wday).rem_euclid(7)
        } else {
            let doy = start.saturating_add(ordinal.saturating_sub(1).saturating_mul(7));
            let w = self.weekday(doy).ok_or_else(Exc::coerce_nil)?;
            let wday = wd.index.ok_or_else(Exc::coerce_nil)?;
            doy + (7 - w + wday).rem_euclid(7)
        };
        Ok((start <= doy && doy <= end).then_some(doy))
    }
}

/// `arr[a..b]` on an Array.
fn ruby_range(arr: &[i64], a: i64, b: i64) -> Option<Vec<i64>> {
    let len = arr.len() as i64;
    let a = if a < 0 { a + len } else { a };
    if a < 0 || a > len {
        return None;
    }
    let b = if b < 0 { b + len } else { b };
    if b < a {
        return Some(vec![]);
    }
    Some(arr[a as usize..((b + 1).min(len)) as usize].to_vec())
}

/// `RRule::Context`.
struct Context<'a> {
    o: &'a Options,
    year: Option<Year>,
    last: Option<(i64, i64)>,
    mask: Option<Vec<bool>>,
}

impl Context<'_> {
    fn tables(&self) -> &Year {
        self.year.as_ref().expect("rebuilt before use")
    }

    /// `Context#rebuild`.
    fn rebuild(&mut self, year: i64, month: i64) -> Result<(), RruleError> {
        if self.last.is_none_or(|(y, _)| y != year) {
            let y = i32::try_from(year).ok().and_then(Year::new).ok_or(RruleError::Unmodeled)?;
            self.year = Some(y);
        }
        let o = self.o;
        let nth = o.bynweekday.as_deref().unwrap_or_default();
        if !nth.is_empty() && self.last != Some((year, month)) {
            let t = self.tables();
            let ranges: Vec<Option<Vec<i64>>> = match o.freq.as_deref() {
                Some("YEARLY") => match &o.bymonth {
                    Some(months) => months.iter().map(|&m| ruby_range(&t.elapsed, m.saturating_sub(1), m)).collect(),
                    None => vec![Some(vec![0, t.len])],
                },
                Some("MONTHLY") => vec![ruby_range(&t.elapsed, month - 1, month)],
                _ => vec![],
            };
            if !ranges.is_empty() {
                let mut mask = vec![false; t.len as usize];
                for range in ranges {
                    let range = range.ok_or_else(|| raise(Exc::nil("[]")))?;
                    let start = range.first().copied();
                    let end = range.get(1).copied().ok_or_else(|| raise(Exc::nil("-")))? - 1;
                    let start = start.expect("two elements");
                    for wd in nth {
                        if let Some(d) = t.day_within(wd, start, end).map_err(raise)? {
                            if let Some(slot) = mask.get_mut(d as usize) {
                                *slot = true;
                            }
                        }
                    }
                }
                self.mask = Some(mask);
            }
        }
        self.last = Some((year, month));
        Ok(())
    }

    /// Whether any filter (`ByMonth`, `ByWeekNumber`, `ByWeekDay`,
    /// `ByYearDay`, `ByMonthDay`) rejects day `i`.
    fn reject(&self, i: i64) -> bool {
        let o = self.o;
        let t = self.tables();
        let has = |list: &[i64], v: Option<i64>| v.is_some_and(|v| list.contains(&v));
        if let Some(months) = &o.bymonth
            && !has(months, Year::at(&t.month, i))
        {
            return true;
        }
        if let Some(weeks) = &o.byweekno
            && !has(weeks, Year::at(&t.week, i))
            && !has(weeks, Year::at(&t.neg_week, i))
        {
            return true;
        }
        if let Some(days) = &o.byweekday {
            let masked = self.mask.as_ref().is_none_or(|m| m.is_empty() || !usize::try_from(i).ok().and_then(|i| m.get(i)).copied().unwrap_or(false));
            let w = t.weekday(i);
            let matches = !days.is_empty() && days.iter().any(|d| d.index == w);
            if masked && !matches {
                return true;
            }
        }
        if let Some(yd) = &o.byyearday {
            let (len, next) = (t.len, t.next_len);
            let reject = !yd.is_empty()
                && if i < len {
                    !yd.contains(&(i + 1)) && !yd.contains(&(i - len))
                } else {
                    !yd.contains(&(i + 1 - len)) && !yd.contains(&(i - len - next))
                };
            if reject {
                return true;
            }
        }
        if let Some(md) = &o.bymonthday {
            let pos = md.iter().any(|&d| d > 0 && Some(d) == Year::at(&t.mday, i));
            let neg = md.iter().any(|&d| d <= 0 && Some(d) == Year::at(&t.neg_mday, i));
            if !pos && !neg {
                return true;
            }
        }
        false
    }
}

fn raise(e: Exc) -> RruleError {
    RruleError::Raised(e.0, e.1)
}

/// `Generator#process_timeset`: `Time.zone.local` for each hour, minute
/// and second.
fn process_timeset(zone: &CalTz, date: NaiveDate, ts: &[Vec<i64>; 3], out: &mut Vec<NaiveDateTime>) -> Result<(), RruleError> {
    for &h in &ts[0] {
        for &m in &ts[1] {
            for &s in &ts[2] {
                let f = [date.year() as i64, date.month() as i64, date.day() as i64, h, m, s];
                match time_utc(f, 0).map_err(raise)? {
                    Bound::At(wall) => out.push(crate::time_parse::local_to_utc(zone, wall)),
                    _ => return Err(RruleError::Unmodeled),
                }
            }
        }
    }
    Ok(())
}

/// `Time#advance` by whole days, months or years on a wall time, then
/// back into the zone (a wall time in a gap moves forward).
fn advance_wall(zone: &CalTz, wall: NaiveDateTime, years: i64, months: i64, days: i64) -> Option<NaiveDateTime> {
    let mut d = wall.date();
    let total_months = years.checked_mul(12)?.checked_add(months)?;
    if total_months != 0 {
        let m = Months::new(u32::try_from(total_months.unsigned_abs()).ok()?);
        d = if total_months > 0 { d.checked_add_months(m)? } else { d.checked_sub_months(m)? };
    }
    d = d.checked_add_signed(Duration::try_days(days)?)?;
    Some(zone.utc_to_local(crate::time_parse::local_to_utc(zone, d.and_time(wall.time()))))
}

/// `Rule#each`, collected through `all_until(limit:)`'s `take_while`.
fn all(o: &Options, freq: Freq, zone: &CalTz, dtstart: NaiveDateTime, limit: usize) -> Result<Vec<NaiveDateTime>, RruleError> {
    // `DateTime.new(9999)`
    let max_date = NaiveDate::from_ymd_opt(9999, 1, 1).unwrap().and_hms_opt(0, 0, 0).unwrap();
    let start_local = zone.utc_to_local(dtstart);
    if start_local.year() < 1583 {
        return Err(RruleError::Unmodeled);
    }
    let mut ctx = Context { o, year: None, last: None, mask: None };
    ctx.rebuild(start_local.year() as i64, start_local.month() as i64)?;
    let mut count = o.count;
    let mut out = Vec::new();
    // The frequency's `current_date`: an instant for the sub-daily ones,
    // else a wall time
    let mut cur_utc = dtstart;
    let mut cur = start_local;
    let step = match freq {
        Freq::Hourly => Duration::try_hours(o.interval),
        Freq::Minutely => Duration::try_minutes(o.interval),
        Freq::Secondly => Duration::try_seconds(o.interval),
        _ => None,
    };
    let sub_daily = matches!(freq, Freq::Hourly | Freq::Minutely | Freq::Secondly);
    loop {
        if cur.year() > 9999 {
            return Ok(out);
        }
        let mut batch = Vec::new();
        let next;
        if freq == Freq::SimpleWeekly {
            let target = o.byweekday.as_ref().and_then(|w| w.first()).and_then(|w| w.index);
            while Some(cur.weekday().num_days_from_sunday() as i64) != target {
                cur = advance_wall(zone, cur, 0, 0, 1).ok_or(RruleError::Unmodeled)?;
            }
            process_timeset(zone, cur.date(), &o.timeset, &mut batch)?;
            next = o.interval.checked_mul(7).and_then(|d| advance_wall(zone, cur, 0, 0, d));
        } else {
            let t = ctx.tables();
            let yday = cur.ordinal0() as i64;
            let mut days: Vec<i64> = match freq {
                Freq::Weekly => {
                    let mut v = Vec::new();
                    let mut i = yday;
                    for _ in 0..7 {
                        v.push(i);
                        i += 1;
                        if t.weekday(i) == o.wkst {
                            break;
                        }
                    }
                    v
                }
                Freq::Monthly => {
                    let first = cur.date().with_day(1).unwrap().ordinal0() as i64;
                    let last = end_of_month(cur.date()).ordinal0() as i64;
                    (first..=last).collect()
                }
                Freq::Yearly => (0..t.len).collect(),
                _ => vec![yday],
            };
            let filtered = o.bymonth.is_some()
                || o.byweekno.is_some()
                || o.byweekday.is_some()
                || o.byyearday.is_some()
                || o.bymonthday.is_some();
            if filtered {
                days.retain(|&i| !ctx.reject(i));
            }
            let dates: Vec<NaiveDate> = match &o.bysetpos {
                Some(positions) => positions
                    .iter()
                    .filter_map(|&p| {
                        let p = if p > 0 { p - 1 } else { p };
                        let len = days.len() as i64;
                        let idx = if p < 0 { p + len } else { p };
                        (0..len).contains(&idx).then(|| days[idx as usize])
                    })
                    .map(|i| t.first_day + Duration::days(i))
                    .collect(),
                None => days.iter().map(|&i| t.first_day + Duration::days(i)).collect(),
            };
            let mut ts = o.timeset.clone();
            match freq {
                Freq::Hourly => ts[0] = vec![cur.hour() as i64],
                Freq::Minutely => ts[..2].clone_from_slice(&[vec![cur.hour() as i64], vec![cur.minute() as i64]]),
                Freq::Secondly => ts = [vec![cur.hour() as i64], vec![cur.minute() as i64], vec![cur.second() as i64]],
                _ => {}
            }
            for d in &dates {
                process_timeset(zone, *d, &ts, &mut batch)?;
            }
            // `Frequency#advance`
            next = if sub_daily {
                let step = step.ok_or(RruleError::Unmodeled);
                // A day with no dates gives none at any time of it: step past it
                let skip = if dates.is_empty() {
                    let next_day = cur.date().succ_opt().map(|d| crate::time_parse::local_to_utc(zone, d.and_hms_opt(0, 0, 0).unwrap()));
                    match (next_day, &step) {
                        (Some(nd), Ok(s)) if s.num_seconds() > 0 => ((nd - cur_utc).num_seconds() + s.num_seconds() - 1) / s.num_seconds(),
                        _ => 1,
                    }
                    .max(1)
                } else {
                    1
                };
                match step {
                    Ok(s) => s.checked_mul(i32::try_from(skip).unwrap_or(i32::MAX)).and_then(|s| cur_utc.checked_add_signed(s)),
                    Err(_) => None,
                }
                .map(|u| {
                    cur_utc = u;
                    zone.utc_to_local(u)
                })
            } else {
                match freq {
                    Freq::Daily => advance_wall(zone, cur, 0, 0, o.interval),
                    Freq::Weekly => {
                        let wkst = o.wkst.ok_or_else(|| raise(Exc::nil(">")))?;
                        let wday = cur.weekday().num_days_from_sunday() as i64;
                        let back = if wkst > wday { wday + 1 + (6 - wkst) } else { wday - wkst };
                        o.interval.checked_mul(7).and_then(|d| advance_wall(zone, cur, 0, 0, d - back))
                    }
                    Freq::Monthly => advance_wall(zone, cur, 0, o.interval, 0),
                    _ => advance_wall(zone, cur, o.interval, 0, 0),
                }
            };
            if let Some(n) = next
                && (n.year(), n.month()) != (cur.year(), cur.month())
            {
                ctx.rebuild(n.year() as i64, n.month() as i64)?;
            }
        }
        for r in batch {
            if r < dtstart {
                continue;
            }
            if o.until.is_some_and(|u| Bound::At(r) > u) {
                return Ok(out);
            }
            if let Some(c) = count.as_mut() {
                *c -= 1;
                if *c < 0 {
                    return Ok(out);
                }
            }
            if r > max_date || out.len() >= limit {
                return Ok(out);
            }
            out.push(r);
        }
        // Past chrono's range is past year 9999
        let Some(n) = next else { return Ok(out) };
        cur = n;
    }
}

/// `validate_and_parse_rrule(rrule, dtstart:, tzid:)` then
/// `rr.all(limit: max_take)`: the UTC start of each event.
pub(crate) fn validate_and_expand_rrule(
    rrule: &str,
    dtstart_utc: NaiveDateTime,
    tzid: &str,
    max_take: usize,
    now_utc: NaiveDateTime,
) -> Result<Vec<NaiveDateTime>, RruleError> {
    let fields = rrule_parse(rrule).map_err(raise)?;
    validate_common_opts(&fields).map_err(RruleError::BadRequest)?;
    let failed = |e: Exc| RruleError::BadRequest(format!("Failed parsing the event's recurrence rule: {}", e.1));
    // `RRule::Rule.new`: the zone, then the options, then the frequency
    let zone = CalTz::known(tzid).ok_or_else(|| failed(Exc("ArgumentError", format!("Invalid Timezone: {tzid}"))))?;
    let dtstart = dtstart_utc.with_nanosecond(0).unwrap_or(dtstart_utc);
    let options = parse_options(rrule, zone.utc_to_local(dtstart), now_utc).map_err(failed)?;
    let freq = frequency_for(&options).map_err(failed)?;
    let list = all(&options, freq, &zone, dtstart, RECURRING_EVENT_LIMIT + 1)?;
    if list.len() > RECURRING_EVENT_LIMIT {
        return Err(RruleError::BadRequest(format!("A maximum of {RECURRING_EVENT_LIMIT} events may be created")));
    }
    Ok(list.into_iter().take(max_take).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").unwrap()
    }

    fn now() -> NaiveDateTime {
        at("2026-06-01T12:00:00")
    }

    #[test]
    fn expands_weekly_and_budapest_dst() {
        let start = at("2026-01-07T09:00:00");
        let list = validate_and_expand_rrule("FREQ=WEEKLY;INTERVAL=1;COUNT=3", start, "UTC", 400, now()).unwrap();
        assert_eq!(list, vec![start, start + Duration::weeks(1), start + Duration::weeks(2)]);

        // Midnight in Budapest on each Wednesday, across the DST change
        let budapest = CalTz::known("Europe/Budapest").unwrap();
        let b_start = at("2024-05-21T22:00:00");
        let b_list = validate_and_expand_rrule("FREQ=WEEKLY;COUNT=52;INTERVAL=1;BYDAY=WE", b_start, "Europe/Budapest", 400, now()).unwrap();
        assert_eq!(b_list.len(), 52);
        assert_eq!(b_list[0], b_start);
        for dt in &b_list {
            let local = budapest.utc_to_local(*dt);
            assert_eq!((local.hour(), local.weekday()), (0, chrono::Weekday::Wed));
        }
    }

    #[test]
    fn validates_errors_and_updates_counts() {
        let start = at("2026-01-07T09:00:00");
        let msg = |r: &str| match validate_and_expand_rrule(r, start, "UTC", 400, now()) {
            Err(RruleError::BadRequest(m)) => m,
            other => panic!("{other:?}"),
        };
        assert_eq!(msg("FREQ=WEEKLY;INTERVAL=1;"), "Missing COUNT or UNTIL");
        assert_eq!(msg("FREQ=WEEKLY;INTERVAL=1;COUNT=401"), "COUNT must be <= 400");
        assert_eq!(msg("FREQ=FOO;INTERVAL=1;COUNT=4"), "Failed parsing the event's recurrence rule: Valid FREQ value is required");
        assert_eq!(update_rrule_count("FREQ=WEEKLY;INTERVAL=1;COUNT=3", 1), "FREQ=WEEKLY;INTERVAL=1;COUNT=1");
        assert_eq!(
            update_rrule_count_or_until("FREQ=DAILY;INTERVAL=1;UNTIL=20261231T000000Z", 5),
            "FREQ=DAILY;INTERVAL=1;COUNT=5"
        );
    }
}
