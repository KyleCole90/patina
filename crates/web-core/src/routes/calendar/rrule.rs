//! The part of `routes::calendar::rrule` other areas use; the rest is in
//! rust/crates/web-groups/src/routes/calendar/rrule.rs.

use std::collections::HashMap;

use chrono::{Datelike, NaiveDate};
use crate::api::paginate::ruby_to_i128;
use crate::time_parse::Invalid;

pub const RECURRING_EVENT_LIMIT: usize = 400;

#[derive(Debug)]
pub enum RruleError {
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

/// A Ruby exception: its class and message.
#[derive(Debug)]
pub struct Exc(pub &'static str, pub String);

impl Exc {
    pub fn nil(method: &str) -> Self {
        Exc("NoMethodError", format!("undefined method '{method}' for nil"))
    }

    pub fn coerce_nil() -> Self {
        Exc("TypeError", "nil can't be coerced into Integer".into())
    }
}

/// `String#split` on a literal: trailing empty fields dropped.
pub fn ruby_split(s: &str, sep: impl Fn(char) -> bool) -> Vec<&str> {
    let mut v: Vec<&str> = s.split(sep).collect();
    while v.last() == Some(&"") {
        v.pop();
    }
    v
}

/// `RruleHelper#rrule_parse`: `Hash[*rrule.sub(/^RRULE:/, "").split(/[;=]/)]`.
pub fn rrule_parse(rrule: &str) -> Result<HashMap<String, String>, Exc> {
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
pub fn validate_common_opts(opts: &HashMap<String, String>) -> Result<(), String> {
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
pub fn rrule_parse_fields(rrule: &str) -> Option<HashMap<String, String>> {
    let fields = rrule_parse(rrule).ok()?;
    validate_common_opts(&fields).ok()?;
    Some(fields)
}

/// `RruleHelper#format_date`: `I18n.l(Date.new(...), format: :medium)`.
pub fn format_date(raw: &str) -> Option<String> {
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
pub fn format_date_parts(raw: &str) -> Option<(i128, i128, i128)> {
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
pub fn format_date_ok(raw: &str) -> bool {
    format_date_parts(raw).is_some_and(|(y, m, d)| valid_civil(y, m, d))
}

/// `Date.valid_civil?` under the Italian reform (Julian before 1582-10-15),
/// with negative months and days counting from the end.
pub fn valid_civil(year: i128, mon: i128, day: i128) -> bool {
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

pub fn end_of_month(d: NaiveDate) -> NaiveDate {
    let (y, m) = if d.month() == 12 { (d.year() + 1, 1) } else { (d.year(), d.month() + 1) };
    NaiveDate::from_ymd_opt(y, m, 1).map_or(d, |n| n.pred_opt().unwrap_or(n))
}
