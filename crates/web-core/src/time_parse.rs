//! `ActiveSupport::TimeZone#parse`: Ruby's `Date._parse(str, false)` (the
//! non-tight `date_parse.c` of the date gem) and `parts_to_time`, with
//! `Time.new`'s validation and TimeWithZone's DST rules.
//!
//! `zone_parse` answers what `Time.zone.parse(str)` answers: `Ok(None)` for
//! nil (nothing recognized), `Err(Invalid)` for an `ArgumentError`, else the
//! UTC instant. `ar_cast` is a time-zone-aware ActiveRecord attribute's cast
//! of a string, which maps the ArgumentError to nil.

use std::sync::OnceLock;

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, Timelike};
use regex::Regex as StrRegex;
use regex::bytes::{Captures, Regex};

use crate::routes::calendar::tz::CalTz;

/// Why a parse has no time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invalid {
    /// `ArgumentError` from `Date._parse` or `Time.new`, with its message.
    Raised(String),
}

impl From<Invalid> for crate::api::Fallback {
    /// Rails raises the ArgumentError: its 500 and `ErrorReport`.
    fn from(e: Invalid) -> Self {
        crate::api::Fallback::after_write(e)
    }
}

fn raised(msg: &str) -> Invalid {
    Invalid::Raised(msg.to_string())
}

/// A UTC offset in seconds, possibly fractional (`num / den`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offset {
    pub num: i64,
    pub den: i64,
}

impl Offset {
    fn secs(s: i64) -> Self {
        Offset { num: s, den: 1 }
    }
}

/// The hash `Date._parse` returns, for the keys Canvas can produce.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parts {
    pub year: Option<i64>,
    pub mon: Option<i64>,
    pub mday: Option<i64>,
    pub hour: Option<i64>,
    pub min: Option<i64>,
    pub sec: Option<i64>,
    /// The fraction's digits: `sec_fraction` is `digits / 10**len`.
    pub sec_fraction: Option<String>,
    pub zone: Option<String>,
    pub offset: Option<Offset>,
    pub wday: Option<i64>,
    pub yday: Option<i64>,
    pub cwyear: Option<i64>,
    pub cweek: Option<i64>,
    pub cwday: Option<i64>,
    bc: bool,
}

impl Parts {
    pub fn is_empty(&self) -> bool {
        self.year.is_none()
            && self.mon.is_none()
            && self.mday.is_none()
            && self.hour.is_none()
            && self.min.is_none()
            && self.sec.is_none()
            && self.sec_fraction.is_none()
            && self.zone.is_none()
            && self.offset.is_none()
            && self.wday.is_none()
            && self.yday.is_none()
            && self.cwyear.is_none()
            && self.cweek.is_none()
            && self.cwday.is_none()
    }
}

/// `ApplicationController#set_time_zone`: the user's zone (the real user's
/// in Student View), else the domain root account's `default_time_zone`
/// (America/Denver when unset, UTC under the test harness). A name
/// `ActiveSupport::TimeZone[]` doesn't know reads as unset.
pub async fn request_zone(ctx: &crate::ctx::Ctx) -> Result<CalTz, crate::api::Fallback> {
    let pool = ctx.app.db.default_pool();
    if let Some(login) = &ctx.login {
        let mut user_id = login.user.id;
        if crate::auth::is_fake_student(pool, user_id).await? {
            user_id = login.real.as_ref().map_or(user_id, |r| r.user.id);
        }
        let user = canvas_db::users::profile(pool, user_id).await?;
        if let Some(z) = user.and_then(|u| u.time_zone).and_then(|z| known_zone(&z)) {
            return Ok(z);
        }
    }
    let root = canvas_db::accounts::layout(pool, ctx.domain_root_account.id).await?;
    Ok(account_zone(root.and_then(|r| r.default_time_zone).as_deref()))
}

/// A root account's `default_time_zone` (`time_zone_attribute` with its
/// default); an unknown name leaves `Time.zone` at the configured UTC.
pub fn account_zone(stored: Option<&str>) -> CalTz {
    let name = match stored {
        Some(z) => z,
        None if canvas_serializers::account::utc_default_time_zone() => "UTC",
        None => "America/Denver",
    };
    known_zone(name).unwrap_or_else(CalTz::utc)
}

/// `Course#time_zone`: its own known zone, else its root account's default.
pub async fn course_zone(pool: &canvas_db::PgPool, stored: Option<&str>, root_account_id: i64) -> Result<CalTz, crate::api::Fallback> {
    if let Some(z) = stored.and_then(known_zone) {
        return Ok(z);
    }
    let root = canvas_db::accounts::layout(pool, root_account_id).await?;
    Ok(account_zone(root.and_then(|r| r.default_time_zone).as_deref()))
}

/// `account.default_time_zone&.name`: the Rails name, `None` for a name
/// `ActiveSupport::TimeZone[]` doesn't know.
pub fn account_zone_name(stored: Option<&str>) -> Option<String> {
    rails_zone_name(stored.unwrap_or(if canvas_serializers::account::utc_default_time_zone() { "UTC" } else { "America/Denver" }))
}

/// `Pseudonym#login_assertions_for_user` for a user without a zone:
/// `user.time_zone = account.default_time_zone` (the reader, so its default
/// when unset), `||= Time.zone` (the configured UTC), saved by Rails name.
pub fn login_asserted_zone(account_stored: Option<&str>) -> String {
    account_zone_name(account_stored).unwrap_or_else(|| "UTC".into())
}

/// A `time_zone_attribute` reader's `.name`:
/// `TimeZoneHelper.rails_preferred_zone(TimeZone[stored])`, so `America/Denver`
/// reads as `Mountain Time (US & Canada)` and a Rails name reads as itself.
/// `None` when Rails doesn't know the zone.
pub fn rails_zone_name(stored: &str) -> Option<String> {
    if !rails_zone_exists(stored) {
        return None;
    }
    if canvas_serializers::course::rails_zone_iana(stored).is_some() {
        return Some(stored.to_string());
    }
    Some(crate::routes::calendar::tz::rails_preferred_name(stored))
}

/// `ActiveSupport::TimeZone[name]`, `None` for a name it doesn't know.
pub fn known_zone(name: &str) -> Option<CalTz> {
    if name.is_empty() {
        return None;
    }
    CalTz::try_resolve(name)
}

/// Whether `ActiveSupport::TimeZone[name]` finds a zone: a Rails name, or
/// an identifier TZInfo's `ZoneinfoDataSource` lists (exact, so no
/// surrounding spaces, and none of the files it skips).
pub fn rails_zone_exists(name: &str) -> bool {
    const SKIPPED: &[&str] =
        &["+VERSION", "leapseconds", "localtime", "posix", "posixrules", "right", "SECURITY", "src", "timeconfig"];
    if name.trim() != name || name.split('/').any(|seg| seg.is_empty() || seg == "." || seg == "..") {
        return false;
    }
    !SKIPPED.contains(&name.split('/').next().unwrap_or("")) && known_zone(name).is_some()
}

/// A `TimeWithZone` (in `zone`) through Oj's `to_json` (`render json:`, a
/// hash's `to_json`): to the second, `Z` only when the zone is UTC itself.
pub fn oj_time(zone: &CalTz, t: NaiveDateTime) -> String {
    if zone.is_utc() {
        return t.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    }
    let local = zone.utc_to_local(t);
    let off = (local - t).num_minutes();
    let sign = if off < 0 { '-' } else { '+' };
    format!("{}{sign}{:02}:{:02}", local.format("%Y-%m-%dT%H:%M:%S"), off.abs() / 60, off.abs() % 60)
}

/// `zone` for [`canvas_serializers::locked_for::in_zone`].
pub fn to_local(zone: &CalTz) -> canvas_serializers::locked_for::ToLocal {
    let zone = zone.clone();
    Box::new(move |t| zone.utc_to_local(t))
}

/// `TimeWithZone#to_s` (string interpolation): the wall time in `zone`, then
/// `formatted_offset(false, "UTC")`, so `+0530`, and `UTC` only in UTC itself.
pub fn twz_to_s(zone: &CalTz, t: NaiveDateTime) -> String {
    if zone.is_utc() {
        return t.format("%Y-%m-%d %H:%M:%S UTC").to_string();
    }
    let off = zone.offset_at_utc(t) as i64;
    let local = t + Duration::seconds(off);
    let sign = if off < 0 { '-' } else { '+' };
    format!("{} {sign}{:02}{:02}", local.format("%Y-%m-%d %H:%M:%S"), off.abs() / 3600, off.abs() % 3600 / 60)
}

/// `ActiveSupport::TimeZone[name].tzinfo.name` (a zone's `as_json`): the
/// mapped IANA name for a Rails zone name, else the TZInfo name as given
/// (`GMT`, `Zulu`, `US/Mountain` and `Asia/Calcutta` keep their own).
pub fn tzinfo_name(name: &str) -> Option<String> {
    if let Some(iana) = canvas_serializers::course::rails_zone_iana(name) {
        return Some(iana.to_string());
    }
    rails_zone_exists(name).then(|| name.to_string())
}

/// UserProfile uses the first zone known to ActiveSupport.
pub fn profile_zone_name(user: Option<&str>, root: Option<&str>) -> String {
    user.and_then(tzinfo_name)
        .or_else(|| account_zone_name(root).as_deref().and_then(tzinfo_name))
        .unwrap_or_else(|| "UTC".into())
}

/// Adapter for attributes stored in chrono-backed rows.
pub fn chrono_zone_parse(zone: &CalTz, s: &str, now_utc: NaiveDateTime) -> Result<Option<NaiveDateTime>, Invalid> {
    Ok(zone_parse(zone, s, now_utc)?.and_then(WideTime::naive))
}

pub use canvas_db::civil_date::WideTime;

/// TimeWithZone#as_json. Keep the actual year across the UTC-to-local
/// conversion, including in the first and last hours of the year.
pub fn wide_oj_time(zone: &CalTz, time: WideTime) -> String {
    let local = zone.utc_to_local(time.representative);
    let year = time.year.saturating_add(i64::from(local.year()) - i64::from(time.representative.year()));
    let rendered = oj_time(zone, time.representative);
    let suffix = rendered.trim_start_matches(['-', '+']).trim_start_matches(|c: char| c.is_ascii_digit());
    format!("{}{:04}{suffix}", if year < 0 { "-" } else { "" }, year.unsigned_abs())
}

pub fn yaml_year(instant: WideTime, clock: NaiveDateTime) -> Result<i32, crate::api::Fallback> {
    instant.with_clock(clock).year.try_into()
        .map_err(|_| crate::api::Fallback::raised("RangeError", "year out of range".into()))
}

pub fn yaml_time(instant: WideTime, clock: NaiveDateTime) -> Result<canvas_core::yaml::Time, crate::api::Fallback> {
    let mut value = canvas_jobs::ruby::naive_utc_to_yaml_time(clock);
    value.year = yaml_year(instant, clock)?;
    Ok(value)
}

/// `Time.zone.parse(str)` with `Time.zone.now` at `now_utc`.
pub fn zone_parse(zone: &CalTz, s: &str, now_utc: NaiveDateTime) -> Result<Option<WideTime>, Invalid> {
    let parts = date_parse(s)?;
    if parts.is_empty() {
        return Ok(None);
    }
    parts_to_time(zone, &parts, now_utc).map(Some)
}

/// ActiveSupport's `String#to_time` (`:local`, the process zone being
/// UTC): nil when `Date._parse` finds no date or time field; a missing day
/// is today's, unlike `Time.zone.parse`.
pub fn string_to_time(s: &str, now_utc: NaiveDateTime) -> Result<Option<WideTime>, Invalid> {
    let mut p = date_parse(s)?;
    let used = [p.year, p.mon, p.mday, p.hour, p.min, p.sec].iter().any(Option::is_some)
        || p.sec_fraction.is_some()
        || p.offset.is_some();
    if !used {
        return Ok(None);
    }
    p.mday = p.mday.or(Some(now_utc.day() as i64));
    parts_to_time(&CalTz::utc(), &p, now_utc).map(Some)
}

/// `CanvasTime.try_parse(params[name])` in the request's `Time.zone`; a
/// missing param is nil.
pub async fn param_try_parse(ctx: &crate::ctx::Ctx, raw: Option<&str>) -> Result<Option<WideTime>, crate::api::Fallback> {
    let Some(s) = raw else { return Ok(None) };
    Ok(zone_parse(&request_zone(ctx).await?, s, ctx.clock.now_naive()).ok().flatten())
}

/// A time-zone-aware datetime attribute assigned a string: `Time.zone.parse`,
/// nil on ArgumentError, truncated to the column's microseconds.
pub fn wide_ar_cast(zone: &CalTz, s: &str, now_utc: NaiveDateTime) -> Option<WideTime> {
    let t = zone_parse(zone, s, now_utc).ok()??;
    let nanos = t.representative.nanosecond() / 1000 * 1000;
    Some(t.with_clock(t.representative.with_nanosecond(nanos)?))
}

/// `ActiveRecord::Type::DateTime` casting a string outside an attribute (a
/// `where` value): `Date._parse`'s fields read as UTC, no `Time.zone` and no
/// defaults from now; nil without a year or when `Time.utc` raises.
pub fn chrono_db_cast(s: &str) -> Result<Option<NaiveDateTime>, Invalid> {
    Ok(db_cast(s)?.and_then(WideTime::naive))
}

pub fn db_cast(s: &str) -> Result<Option<WideTime>, Invalid> {
    if s.is_empty() {
        return Ok(None);
    }
    let p = date_parse(s)?;
    let Some(year) = p.year else { return Ok(None) };
    if year == 0 && p.mon == Some(0) && p.mday == Some(0) {
        return Ok(None);
    }
    // `sec_fraction * 1_000_000` truncated to microseconds
    let micros = p.sec_fraction.as_deref().map(fraction_nanos).unwrap_or(0) / 1000;
    let wall = match time_new(
        year,
        p.mon.unwrap_or(1),
        p.mday.unwrap_or(1),
        p.hour.unwrap_or(0),
        p.min.unwrap_or(0),
        p.sec.unwrap_or(0),
        micros * 1000,
    ) {
        Ok(t) => t,
        Err(Invalid::Raised(_)) => return Ok(None),
    };
    Ok(Some(match p.offset {
        None => wall,
        Some(off) => {
            let whole = off.num.div_euclid(off.den);
            let rem_nanos = (off.num.rem_euclid(off.den) as i128 * 1_000_000_000 / off.den as i128) as i64;
            wall.with_clock(wall.representative - Duration::seconds(whole) - Duration::nanoseconds(rem_nanos))
        }
    }))
}

pub use canvas_db::civil_date::CivilDate;

/// `ActiveModel::Type::Date` casting a string: nil for a missing
/// component or a day outside the civil calendar.
pub fn civil_date(s: &str) -> Result<Option<CivilDate>, Invalid> {
    if s.is_empty() {
        return Ok(None);
    }
    let p = match date_parse(s) {
        Ok(p) => p,
        Err(Invalid::Raised(_)) => return Ok(None),
    };
    let (Some(y), Some(m), Some(d)) = (p.year, p.mon, p.mday) else { return Ok(None) };
    let (Ok(year), Ok(month), Ok(day)) = (y.try_into(), m.try_into(), d.try_into()) else {
        return Ok(None);
    };
    Ok(CivilDate::from_ymd_opt(year, month, day))
}

/// `ActiveSupport::TimeZone#parts_to_time` (without `:seconds`, which only
/// `strptime` produces).
pub fn parts_to_time(zone: &CalTz, p: &Parts, now_utc: NaiveDateTime) -> Result<WideTime, Invalid> {
    let now = zone.utc_to_local(now_utc);
    let year = p.year.unwrap_or(now.year() as i64);
    let mon = p.mon.unwrap_or(now.month() as i64);
    let mday = p.mday.unwrap_or(if p.year.is_some() || p.mon.is_some() { 1 } else { now.day() as i64 });
    let nanos = p.sec_fraction.as_deref().map(fraction_nanos).unwrap_or(0);
    let wall = time_new(year, mon, mday, p.hour.unwrap_or(0), p.min.unwrap_or(0), p.sec.unwrap_or(0), nanos)?;
    match p.offset {
        Some(off) => {
            // `validate_utc_offset`: -86400 < offset < 86400
            if off.num <= -86_400 * off.den || off.num >= 86_400 * off.den {
                return Err(raised("utc_offset out of range"));
            }
            let whole = off.num.div_euclid(off.den);
            let rem_nanos = (off.num.rem_euclid(off.den) as i128 * 1_000_000_000 / off.den as i128) as i64;
            Ok(wall.with_clock(wall.representative - Duration::seconds(whole) - Duration::nanoseconds(rem_nanos)))
        }
        None => Ok(wall.with_clock(local_to_utc(zone, wall.representative))),
    }
}

/// TimeWithZone for a wall time: an ambiguous time takes the DST period
/// (the earlier instant); a time in a spring-forward gap moves forward an
/// hour until it exists (`get_period_and_ensure_valid_local_time`).
pub fn local_to_utc(zone: &CalTz, local: NaiveDateTime) -> NaiveDateTime {
    if zone.is_utc() {
        return local;
    }
    let mut local = local;
    for _ in 0..48 {
        let mut found: Option<NaiveDateTime> = None;
        for probe in [local - Duration::days(1), local + Duration::days(1)] {
            let off = zone.offset_at_utc(probe);
            let cand = local - Duration::seconds(off as i64);
            if zone.offset_at_utc(cand) == off && found.is_none_or(|f| cand < f) {
                found = Some(cand);
            }
        }
        let off = zone.offset_at_utc(local);
        let cand = local - Duration::seconds(off as i64);
        if zone.offset_at_utc(cand) == off && found.is_none_or(|f| cand < f) {
            found = Some(cand);
        }
        if let Some(t) = found {
            return t;
        }
        local += Duration::hours(1);
    }
    zone.local_to_utc(local)
}

/// The first nine digits of a fraction, as nanoseconds (Time keeps the
/// exact Rational; its nsec floors it).
fn fraction_nanos(digits: &str) -> i64 {
    let mut n = 0i64;
    for i in 0..9 {
        n = n * 10 + digits.as_bytes().get(i).map_or(0, |b| (b - b'0') as i64);
    }
    n
}

/// `Time.new(year, mon, mday, hour, min, sec)`: `obj2ubits`, the month-day
/// normalization and `validate_vtm`, then a leap second or hour 24 rolls over.
pub fn time_new(year: i64, mon: i64, mday: i64, hour: i64, min: i64, sec: i64, nanos: i64) -> Result<WideTime, Invalid> {
    let ubits = |v: i64, bits: u32| if v < 0 || v > (1 << bits) - 1 { Err(raised("argument out of range")) } else { Ok(v) };
    let (mut mon, mut mday) = (ubits(mon, 4)?, ubits(mday, 5)?);
    let (hour, min, sec) = (ubits(hour, 5)?, ubits(min, 6)?, ubits(sec, 6)?);
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    match mon {
        2 => {
            let max = if leap { 29 } else { 28 };
            if mday > max {
                mday -= max;
                mon += 1;
            }
        }
        4 | 6 | 9 | 11 if mday == 31 => {
            mon += 1;
            mday = 1;
        }
        _ => {}
    }
    // `validate_vtm`
    let checks = [
        ((1..=12).contains(&mon), "mon"),
        ((1..=31).contains(&mday), "mday"),
        ((0..=24).contains(&hour), "hour"),
        (min <= if hour == 24 { 0 } else { 59 }, "min"),
        (sec <= if hour == 24 { 0 } else { 60 }, "sec"),
    ];
    if let Some((_, field)) = checks.iter().find(|(ok, _)| !ok) {
        return Err(raised(&format!("{field} out of range")));
    }
    let base = NaiveDate::from_ymd_opt(WideTime::clock_year(year), mon as u32, mday as u32)
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .ok_or_else(|| raised("mday out of range"))?;
    let adjusted = base + Duration::seconds(hour * 3600 + min * 60 + sec) + Duration::nanoseconds(nanos);
    Ok(WideTime { year, representative: base }.with_clock(adjusted))
}

macro_rules! re {
    ($src:expr) => {{
        static R: OnceLock<Regex> = OnceLock::new();
        R.get_or_init(|| Regex::new($src).expect($src))
    }};
}

const ABBR_MONTHS: &str = "jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec";
const ABBR_DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

/// `Date._parse(str, false)`, including its 128-character limit.
pub fn date_parse(input: &str) -> Result<Parts, Invalid> {
    if input.len() > 128 {
        return Err(Invalid::Raised(format!("string length ({}) exceeds the limit 128", input.len())));
    }
    static CLEAN: OnceLock<StrRegex> = OnceLock::new();
    let clean = CLEAN.get_or_init(|| StrRegex::new(r"[^-+',./:@\[\]\p{Alphabetic}\p{Nd}]+").unwrap());
    let mut s: Vec<u8> = clean.replace_all(input, " ").into_owned().into_bytes();
    let mut h = Parts::default();

    if has(&s, ALPHA) {
        parse_day(&mut s, &mut h);
    }
    if has(&s, DIGIT) {
        parse_time(&mut s, &mut h);
    }
    let matched = (has(&s, ALPHA | DIGIT) && (parse_eu(&mut s, &mut h) || parse_us(&mut s, &mut h)))
        || (has(&s, DIGIT | DASH) && parse_iso(&mut s, &mut h))
        || (has(&s, DIGIT | DOT) && parse_jis(&mut s, &mut h))
        || (has(&s, ALPHA | DIGIT | DASH) && parse_vms(&mut s, &mut h))
        || (has(&s, DIGIT | SLASH) && parse_sla(&mut s, &mut h))
        || (has(&s, DIGIT | DOT) && parse_dot(&mut s, &mut h))
        || (has(&s, DIGIT) && parse_iso2(&mut s, &mut h))
        || (has(&s, DIGIT) && parse_year(&mut s, &mut h))
        || (has(&s, ALPHA) && parse_mon(&mut s, &mut h))
        || (has(&s, DIGIT) && parse_mday(&mut s, &mut h))
        || (has(&s, DIGIT) && parse_ddd(&mut s, &mut h));
    let _ = matched;
    if has(&s, ALPHA) {
        parse_bc(&mut s, &mut h);
    }
    if has(&s, DIGIT) {
        parse_frag(&mut s, &mut h);
    }
    if std::mem::take(&mut h.bc) {
        h.cwyear = h.cwyear.map(|y| 1 - y);
        h.year = h.year.map(|y| 1 - y);
    }
    if h.offset.is_none() {
        if let Some(z) = &h.zone {
            h.offset = zone_to_diff(z.as_bytes());
        }
    }
    Ok(h)
}

const ALPHA: u8 = 1;
const DIGIT: u8 = 2;
const DASH: u8 = 4;
const DOT: u8 = 8;
const SLASH: u8 = 16;

fn has(s: &[u8], want: u8) -> bool {
    let mut f = 0;
    for &c in s {
        if c.is_ascii_alphabetic() {
            f |= ALPHA;
        }
        if c.is_ascii_digit() {
            f |= DIGIT;
        }
        match c {
            b'-' => f |= DASH,
            b'.' => f |= DOT,
            b'/' => f |= SLASH,
            _ => {}
        }
    }
    f & want == want
}

/// `subx`: match, replace the whole match with one space, run the callback.
fn subs(s: &mut Vec<u8>, re: &Regex, cb: impl FnOnce(&Captures, &mut Vec<u8>)) -> bool {
    let owned = s.clone();
    let Some(c) = re.captures(&owned) else {
        return false;
    };
    let m = c.get(0).unwrap();
    s.splice(m.start()..m.end(), [b' ']);
    cb(&c, s);
    true
}

fn cap(c: &Captures, i: usize) -> Option<String> {
    c.get(i).map(|m| String::from_utf8_lossy(m.as_bytes()).into_owned())
}

/// `str2num`: Ruby's `String#to_i`, saturating.
fn num(s: &str) -> i64 {
    let b = s.as_bytes();
    let (neg, mut i) = match b.first() {
        Some(b'-') => (true, 1),
        Some(b'+') => (false, 1),
        _ => (false, 0),
    };
    let mut v: i64 = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        v = v.saturating_mul(10).saturating_add((b[i] - b'0') as i64);
        i += 1;
    }
    if neg { -v } else { v }
}

fn mon_num(s: &str) -> i64 {
    let l = s.to_ascii_lowercase();
    ABBR_MONTHS.split('|').position(|m| l.starts_with(m)).map_or(13, |i| i as i64 + 1)
}

fn parse_day(s: &mut Vec<u8>, h: &mut Parts) -> bool {
    let re = re!(r"(?i-u)\b(sun|mon|tue|wed|thu|fri|sat)[^-/\d\s]*");
    subs(s, re, |c, _| {
        let d = cap(c, 1).unwrap().to_ascii_lowercase();
        h.wday = ABBR_DAYS.iter().position(|x| d.starts_with(x)).map(|i| i as i64);
    })
}

fn parse_time(s: &mut Vec<u8>, h: &mut Parts) -> bool {
    let re = re!(concat!(
        r"(?i-u)(\d+\s*(?:(?::\s*\d+(?:\s*:\s*\d+(?:[,.]\d*)?)?|h(?:\s*\d+m?(?:\s*\d+s?)?)?)",
        r"(?:\s*[ap](?:m\b|\.m\.))?|[ap](?:m\b|\.m\.)))",
        r"(?:\s*((?:gmt|utc?)?[-+]\d+(?:[,.:]\d+(?::\d+)?)?",
        r"|(?-i:[[:alpha:]\x80-\xff.\s]+)(?:standard|daylight)\stime\b",
        r"|(?-i:[[:alpha:]\x80-\xff]+)(?:\sdst)?\b))?"
    ));
    let inner = re!(r"(?i-u)\A(\d+)h?(?:\s*:?\s*(\d+)m?(?:\s*:?\s*(\d+)(?:[,.](\d+))?s?)?)?(?:\s*([ap])(?:m\b|\.m\.))?");
    subs(s, re, |c, _| {
        if let Some(z) = cap(c, 2) {
            h.zone = Some(z);
        }
        let t = c.get(1).unwrap().as_bytes();
        if let Some(m) = inner.captures(t) {
            let mut hour = num(&cap(&m, 1).unwrap());
            if let Some(p) = cap(&m, 5) {
                hour %= 12;
                if p.eq_ignore_ascii_case("p") {
                    hour += 12;
                }
            }
            h.hour = Some(hour);
            if let Some(v) = cap(&m, 2) {
                h.min = Some(num(&v));
            }
            if let Some(v) = cap(&m, 3) {
                h.sec = Some(num(&v));
            }
            if let Some(v) = cap(&m, 4) {
                h.sec_fraction = Some(v);
            }
        }
    })
}

fn is_b(era: &Option<String>) -> bool {
    era.as_deref().is_some_and(|b| b.starts_with(['b', 'B']))
}

fn parse_eu(s: &mut Vec<u8>, h: &mut Parts) -> bool {
    let re = re!(concat!(
        r"(?i-u)(('?\d+)[^-\d\s]*\s*(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[^-\d\s']*)",
        r"(?:\s*(?:\b(c(?:e|\.e\.)|b(?:ce|\.c\.e\.)|a(?:d|\.d\.)|b(?:c|\.c\.)))?\s*('?-?\d+(?:(?:st|nd|rd|th)\b)?))?"
    ));
    let owned = s.clone();
    let Some(c) = re.captures(&owned) else {
        return false;
    };
    // END_ERA, `(?!(?<!\.)[a-z])`: an era followed by a letter fails the
    // whole optional year group
    let era_ok = c.get(4).is_none_or(|e| {
        e.as_bytes().ends_with(b".") || !owned.get(e.end()).is_some_and(|b| b.is_ascii_alphabetic())
    });
    let (end, era, year) = if era_ok {
        (c.get(0).unwrap().end(), cap(&c, 4), cap(&c, 5))
    } else {
        (c.get(1).unwrap().end(), None, None)
    };
    s.splice(c.get(0).unwrap().start()..end, [b' ']);
    let mon = mon_num(&cap(&c, 3).unwrap());
    s3e(h, year, Some(mon.to_string()), cap(&c, 2), is_b(&era));
    true
}

fn parse_us(s: &mut Vec<u8>, h: &mut Parts) -> bool {
    let re = re!(concat!(
        r"(?i-u)\b(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[^-\d\s']*\s*('?\d+)[^-\d\s']*",
        r"(?:\s*,?\s*(c(?:e|\.e\.)|b(?:ce|\.c\.e\.)|a(?:d|\.d\.)|b(?:c|\.c\.))?\s*('?-?\d+))?"
    ));
    subs(s, re, |c, _| {
        let mon = mon_num(&cap(c, 1).unwrap());
        s3e(h, cap(c, 4), Some(mon.to_string()), cap(c, 2), is_b(&cap(c, 3)));
    })
}

fn parse_iso(s: &mut Vec<u8>, h: &mut Parts) -> bool {
    let re = re!(r"(?-u)('?[-+]?\d+)-(\d+)-('?-?\d+)");
    subs(s, re, |c, _| s3e(h, cap(c, 1), cap(c, 2), cap(c, 3), false))
}

fn parse_jis(s: &mut Vec<u8>, h: &mut Parts) -> bool {
    let re = re!(r"(?i-u)\b([mtshr])(\d+)\.(\d+)\.(\d+)");
    subs(s, re, |c, _| {
        let era = match cap(c, 1).unwrap().to_ascii_lowercase().as_str() {
            "m" => 1867,
            "t" => 1911,
            "s" => 1925,
            "h" => 1988,
            _ => 2018,
        };
        h.year = Some(num(&cap(c, 2).unwrap()) + era);
        h.mon = Some(num(&cap(c, 3).unwrap()));
        h.mday = Some(num(&cap(c, 4).unwrap()));
    })
}

fn parse_vms(s: &mut Vec<u8>, h: &mut Parts) -> bool {
    let re11 = re!(r"(?i-u)('?-?\d+)-(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[^-/.]*-('?-?\d+)");
    let re12 = re!(r"(?i-u)\b(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[^-/.]*-('?-?\d+)(?:-('?-?\d+))?");
    subs(s, re11, |c, _| {
        let mon = mon_num(&cap(c, 2).unwrap());
        s3e(h, cap(c, 3), Some(mon.to_string()), cap(c, 1), false);
    }) || subs(s, re12, |c, _| {
        let mon = mon_num(&cap(c, 1).unwrap());
        s3e(h, cap(c, 3), Some(mon.to_string()), cap(c, 2), false);
    })
}

fn parse_sla(s: &mut Vec<u8>, h: &mut Parts) -> bool {
    let re = re!(r"(?i-u)('?-?\d+)/\s*('?\d+)(?:\D\s*('?-?\d+))?");
    subs(s, re, |c, _| s3e(h, cap(c, 1), cap(c, 2), cap(c, 3), false))
}

fn parse_dot(s: &mut Vec<u8>, h: &mut Parts) -> bool {
    let re = re!(r"(?i-u)('?-?\d+)\.\s*('?\d+)\.\s*('?-?\d+)");
    subs(s, re, |c, _| s3e(h, cap(c, 1), cap(c, 2), cap(c, 3), false))
}

fn parse_iso2(s: &mut Vec<u8>, h: &mut Parts) -> bool {
    let re21 = re!(r"(?i-u)\b(\d{2}|\d{4})?-?w(\d{2})(?:-?(\d))?\b");
    let re22 = re!(r"(?i-u)-w-(\d)\b");
    let re23 = re!(r"(?-u)--(\d{2})?-(\d{2})\b");
    let re24 = re!(r"(?-u)--(\d{2})(\d{2})?\b");
    let re25_0 = re!(r"(?-u)[,.](\d{2}|\d{4})-\d{3}\b");
    let re25 = re!(r"(?-u)\b(\d{2}|\d{4})-(\d{3})\b");
    let re26_0 = re!(r"(?-u)\d-\d{3}\b");
    let re26 = re!(r"(?-u)\b-(\d{3})\b");
    if subs(s, re21, |c, _| {
        if let Some(y) = cap(c, 1) {
            h.cwyear = Some(num(&y));
        }
        h.cweek = Some(num(&cap(c, 2).unwrap()));
        if let Some(d) = cap(c, 3) {
            h.cwday = Some(num(&d));
        }
    }) || subs(s, re22, |c, _| h.cwday = Some(num(&cap(c, 1).unwrap())))
        || subs(s, re23, |c, _| {
            if let Some(m) = cap(c, 1) {
                h.mon = Some(num(&m));
            }
            h.mday = Some(num(&cap(c, 2).unwrap()));
        })
        || subs(s, re24, |c, _| {
            h.mon = Some(num(&cap(c, 1).unwrap()));
            if let Some(d) = cap(c, 2) {
                h.mday = Some(num(&d));
            }
        })
    {
        return true;
    }
    if !re25_0.is_match(s)
        && subs(s, re25, |c, _| {
            h.year = Some(num(&cap(c, 1).unwrap()));
            h.yday = Some(num(&cap(c, 2).unwrap()));
        })
    {
        return true;
    }
    !re26_0.is_match(s) && subs(s, re26, |c, _| h.yday = Some(num(&cap(c, 1).unwrap())))
}

fn parse_year(s: &mut Vec<u8>, h: &mut Parts) -> bool {
    subs(s, re!(r"(?-u)'(\d+)\b"), |c, _| h.year = Some(num(&cap(c, 1).unwrap())))
}

fn parse_mon(s: &mut Vec<u8>, h: &mut Parts) -> bool {
    let re = re!(r"(?i-u)\b(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)\S*");
    subs(s, re, |c, _| h.mon = Some(mon_num(&cap(c, 1).unwrap())))
}

fn parse_mday(s: &mut Vec<u8>, h: &mut Parts) -> bool {
    subs(s, re!(r"(?i-u)(\d+)(st|nd|rd|th)\b"), |c, _| h.mday = Some(num(&cap(c, 1).unwrap())))
}

fn n2i(s: &[u8], f: usize, w: usize) -> i64 {
    s[f..f + w].iter().fold(0, |v, b| v * 10 + (b - b'0') as i64)
}

fn parse_ddd(s: &mut Vec<u8>, h: &mut Parts) -> bool {
    let re = re!(concat!(
        r"(?i-u)([-+]?)(\d{2,14})(?:\s*t?\s*(\d{2,6})?(?:[,.](\d*))?)?",
        r"(?:\s*(z\b|[-+]\d{1,4}\b|\[[-+]?\d[^\]]*\]))?"
    ));
    subs(s, re, |c, _| {
        let neg = c.get(1).is_some_and(|m| m.as_bytes() == b"-");
        let signed = |y: i64| if neg { -y } else { y };
        let s2 = c.get(2).unwrap().as_bytes();
        let l2 = s2.len();
        let s3 = c.get(3).map(|m| m.as_bytes());
        let has4 = c.get(4).is_some();
        let time_only = s3.is_none() && has4;
        match l2 {
            2 => {
                if time_only {
                    h.sec = Some(n2i(s2, 0, 2));
                } else {
                    h.mday = Some(n2i(s2, 0, 2));
                }
            }
            4 => {
                if time_only {
                    h.sec = Some(n2i(s2, 2, 2));
                    h.min = Some(n2i(s2, 0, 2));
                } else {
                    h.mon = Some(n2i(s2, 0, 2));
                    h.mday = Some(n2i(s2, 2, 2));
                }
            }
            6 => {
                if time_only {
                    h.sec = Some(n2i(s2, 4, 2));
                    h.min = Some(n2i(s2, 2, 2));
                    h.hour = Some(n2i(s2, 0, 2));
                } else {
                    h.year = Some(signed(n2i(s2, 0, 2)));
                    h.mon = Some(n2i(s2, 2, 2));
                    h.mday = Some(n2i(s2, 4, 2));
                }
            }
            8 | 10 | 12 | 14 => {
                if time_only {
                    h.sec = Some(n2i(s2, l2 - 2, 2));
                    h.min = Some(n2i(s2, l2 - 4, 2));
                    h.hour = Some(n2i(s2, l2 - 6, 2));
                    h.mday = Some(n2i(s2, l2 - 8, 2));
                    if l2 >= 10 {
                        h.mon = Some(n2i(s2, l2 - 10, 2));
                    }
                    if l2 == 12 {
                        h.year = Some(signed(n2i(s2, 0, 2)));
                    }
                    if l2 == 14 {
                        h.year = Some(signed(n2i(s2, 0, 4)));
                    }
                } else {
                    h.year = Some(signed(n2i(s2, 0, 4)));
                    h.mon = Some(n2i(s2, 4, 2));
                    h.mday = Some(n2i(s2, 6, 2));
                    if l2 >= 10 {
                        h.hour = Some(n2i(s2, 8, 2));
                    }
                    if l2 >= 12 {
                        h.min = Some(n2i(s2, 10, 2));
                    }
                    if l2 >= 14 {
                        h.sec = Some(n2i(s2, 12, 2));
                    }
                }
            }
            3 => {
                if time_only {
                    h.sec = Some(n2i(s2, 1, 2));
                    h.min = Some(n2i(s2, 0, 1));
                } else {
                    h.yday = Some(n2i(s2, 0, 3));
                }
            }
            5 => {
                if time_only {
                    h.sec = Some(n2i(s2, 3, 2));
                    h.min = Some(n2i(s2, 1, 2));
                    h.hour = Some(n2i(s2, 0, 1));
                } else {
                    h.year = Some(signed(n2i(s2, 0, 2)));
                    h.yday = Some(n2i(s2, 2, 3));
                }
            }
            7 => {
                if time_only {
                    h.sec = Some(n2i(s2, 5, 2));
                    h.min = Some(n2i(s2, 3, 2));
                    h.hour = Some(n2i(s2, 1, 2));
                    h.mday = Some(n2i(s2, 0, 1));
                } else {
                    h.year = Some(signed(n2i(s2, 0, 4)));
                    h.yday = Some(n2i(s2, 4, 3));
                }
            }
            _ => {}
        }
        if let Some(s3) = s3 {
            let l3 = s3.len();
            if matches!(l3, 2 | 4 | 6) {
                if has4 {
                    h.sec = Some(n2i(s3, l3 - 2, 2));
                    if l3 >= 4 {
                        h.min = Some(n2i(s3, l3 - 4, 2));
                    }
                    if l3 >= 6 {
                        h.hour = Some(n2i(s3, l3 - 6, 2));
                    }
                } else {
                    h.hour = Some(n2i(s3, 0, 2));
                    if l3 >= 4 {
                        h.min = Some(n2i(s3, 2, 2));
                    }
                    if l3 >= 6 {
                        h.sec = Some(n2i(s3, 4, 2));
                    }
                }
            }
        }
        if let Some(f) = cap(c, 4) {
            h.sec_fraction = Some(f);
        }
        if let Some(z) = c.get(5).map(|m| m.as_bytes()) {
            h.zone = Some(String::from_utf8_lossy(z).into_owned());
            if z.first() == Some(&b'[') {
                let inner = &z[1..z.len() - 1];
                let (zone, s5): (Vec<u8>, Vec<u8>) = match inner.iter().position(|&b| b == b':') {
                    Some(i) => (inner[i + 1..].to_vec(), inner[..i].to_vec()),
                    None => {
                        let s5 = if inner.first().is_some_and(u8::is_ascii_digit) {
                            [b"+".as_slice(), inner].concat()
                        } else {
                            inner.to_vec()
                        };
                        (inner.to_vec(), s5)
                    }
                };
                h.zone = Some(String::from_utf8_lossy(&zone).into_owned());
                h.offset = zone_to_diff(&s5);
            }
        }
    })
}

fn parse_bc(s: &mut Vec<u8>, h: &mut Parts) -> bool {
    subs(s, re!(r"(?i-u)\b(bc\b|bce\b|b\.c\.|b\.c\.e\.)"), |_, _| h.bc = true)
}

fn parse_frag(s: &mut Vec<u8>, h: &mut Parts) -> bool {
    subs(s, re!(r"(?i-u)\A\s*(\d{1,2})\s*\z"), |c, _| {
        let n = num(&cap(c, 1).unwrap());
        if h.hour.is_some() && h.mday.is_none() && (1..=31).contains(&n) {
            h.mday = Some(n);
        }
        if h.mday.is_some() && h.hour.is_none() && (0..=24).contains(&n) {
            h.hour = Some(n);
        }
    })
}

/// `s3e`: decide which of three captured numbers is the year, month and day.
fn s3e(h: &mut Parts, y: Option<String>, m: Option<String>, d: Option<String>, bc: bool) {
    let (mut y, mut m, mut d) = (y, m, d);
    if y.is_some() && m.is_some() && d.is_none() {
        (y, m, d) = (d, y, m);
    }
    if y.is_none() {
        if d.as_ref().is_some_and(|d| d.len() > 2) {
            y = d.take();
        }
        if d.as_ref().is_some_and(|d| d.starts_with('\'')) {
            y = d.take();
        }
    }
    if let Some(ys) = y.clone() {
        let b = ys.as_bytes();
        let mut i = 0;
        while i < b.len() && !matches!(b[i], b'-' | b'+') && !b[i].is_ascii_digit() {
            i += 1;
        }
        if i < b.len() {
            let bp = i;
            if matches!(b[i], b'-' | b'+') {
                i += 1;
            }
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            if i < b.len() {
                y = d.take();
                d = Some(ys[bp..i].to_string());
            }
        }
    }
    if m.as_ref().is_some_and(|m| m.starts_with('\'') || m.len() > 2) {
        (y, m, d) = (m, d, y);
    }
    if d.as_ref().is_some_and(|d| d.starts_with('\'') || d.len() > 2) {
        (y, d) = (d, y);
    }
    if let Some(ys) = y {
        let b = ys.as_bytes();
        let mut i = 0;
        while i < b.len() && !matches!(b[i], b'-' | b'+') && !b[i].is_ascii_digit() {
            i += 1;
        }
        if i < b.len() {
            let bp = i;
            if matches!(b[i], b'-' | b'+') {
                i += 1;
            }
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            h.year = Some(num(&ys[bp..i]));
        }
    }
    if bc {
        h.bc = true;
    }
    let digits = |v: &str| -> Option<i64> {
        let b = v.as_bytes();
        let start = b.iter().position(u8::is_ascii_digit)?;
        let end = b[start..].iter().position(|c| !c.is_ascii_digit()).map_or(b.len(), |e| start + e);
        Some(num(&v[start..end]))
    };
    if let Some(v) = m.as_deref().and_then(digits) {
        h.mon = Some(v);
    }
    if let Some(v) = d.as_deref().and_then(digits) {
        h.mday = Some(v);
    }
}

/// The zones `Date._parse` knows (`zonetab.list`), lowercase.
const ZONES: &[(&str, i64)] = &[
    ("ut", 0), ("gmt", 0), ("est", -5 * 3600), ("edt", -4 * 3600), ("cst", -6 * 3600), ("cdt", -5 * 3600),
    ("mst", -7 * 3600), ("mdt", -6 * 3600), ("pst", -8 * 3600), ("pdt", -7 * 3600),
    ("a", 3600), ("b", 2 * 3600), ("c", 3 * 3600), ("d", 4 * 3600), ("e", 5 * 3600), ("f", 6 * 3600),
    ("g", 7 * 3600), ("h", 8 * 3600), ("i", 9 * 3600), ("k", 10 * 3600), ("l", 11 * 3600), ("m", 12 * 3600),
    ("n", -3600), ("o", -2 * 3600), ("p", -3 * 3600), ("q", -4 * 3600), ("r", -5 * 3600), ("s", -6 * 3600),
    ("t", -7 * 3600), ("u", -8 * 3600), ("v", -9 * 3600), ("w", -10 * 3600), ("x", -11 * 3600),
    ("y", -12 * 3600), ("z", 0), ("utc", 0), ("wet", 0), ("at", -2 * 3600), ("brst", -2 * 3600),
    ("ndt", -(3600 + 1800)), ("art", -3 * 3600), ("adt", -3 * 3600), ("brt", -3 * 3600),
    ("clst", -3 * 3600), ("nst", -(2 * 3600 + 1800)), ("ast", -4 * 3600), ("clt", -4 * 3600),
    ("akdt", -8 * 3600), ("ydt", -8 * 3600), ("akst", -9 * 3600), ("hadt", -9 * 3600), ("hdt", -9 * 3600),
    ("yst", -9 * 3600), ("ahst", -10 * 3600), ("cat", 2 * 3600), ("hast", -10 * 3600), ("hst", -10 * 3600),
    ("nt", -11 * 3600), ("idlw", -12 * 3600), ("bst", 3600), ("cet", 3600), ("fwt", 3600), ("met", 3600),
    ("mewt", 3600), ("mez", 3600), ("swt", 3600), ("wat", 3600), ("west", 3600), ("cest", 2 * 3600),
    ("eet", 2 * 3600), ("fst", 2 * 3600), ("mest", 2 * 3600), ("mesz", 2 * 3600), ("sast", 2 * 3600),
    ("sst", -11 * 3600), ("bt", 3 * 3600), ("eat", 3 * 3600), ("eest", 3 * 3600), ("msk", 3 * 3600),
    ("msd", 4 * 3600), ("zp4", 4 * 3600), ("zp5", 5 * 3600), ("ist", 5 * 3600 + 1800), ("zp6", 6 * 3600),
    ("wast", 2 * 3600), ("cct", 6 * 3600 + 1800), ("sgt", 8 * 3600), ("wadt", 8 * 3600), ("jst", 9 * 3600),
    ("kst", 9 * 3600), ("east", -6 * 3600), ("gst", 10 * 3600), ("eadt", 11 * 3600), ("idle", 12 * 3600),
    ("nzst", 12 * 3600), ("nzt", 12 * 3600), ("nzdt", 13 * 3600),
    ("afghanistan", 16200), ("alaskan", -32400), ("arab", 10800), ("arabian", 14400), ("arabic", 10800),
    ("atlantic", -14400), ("aus central", 34200), ("aus eastern", 36000), ("azores", -3600),
    ("canada central", -21600), ("cape verde", -3600), ("caucasus", 14400), ("cen. australia", 34200),
    ("central america", -21600), ("central asia", 21600), ("central europe", 3600),
    ("central european", 3600), ("central pacific", 39600), ("central", -21600), ("china", 28800),
    ("dateline", -43200), ("e. africa", 10800), ("e. australia", 36000), ("e. europe", 7200),
    ("e. south america", -10800), ("eastern", -18000), ("egypt", 7200), ("ekaterinburg", 18000),
    ("fiji", 43200), ("fle", 7200), ("greenland", -10800), ("greenwich", 0), ("gtb", 7200),
    ("hawaiian", -36000), ("india", 19800), ("iran", 12600), ("jerusalem", 7200), ("korea", 32400),
    ("mexico", -21600), ("mid-atlantic", -7200), ("mountain", -25200), ("myanmar", 23400),
    ("n. central asia", 21600), ("nepal", 20700), ("new zealand", 43200), ("newfoundland", -12600),
    ("north asia east", 28800), ("north asia", 25200), ("pacific sa", -14400), ("pacific", -28800),
    ("romance", 3600), ("russian", 10800), ("sa eastern", -10800), ("sa pacific", -18000),
    ("sa western", -14400), ("samoa", -39600), ("se asia", 25200), ("malay peninsula", 28800),
    ("south africa", 7200), ("sri lanka", 21600), ("taipei", 28800), ("tasmania", 36000), ("tokyo", 32400),
    ("tonga", 46800), ("us eastern", -18000), ("us mountain", -25200), ("vladivostok", 36000),
    ("w. australia", 28800), ("w. central africa", 3600), ("w. europe", 3600), ("west asia", 18000),
    ("west pacific", 36000), ("yakutsk", 32400),
    ("acdt", 37800), ("acst", 34200), ("act", -18000), ("acwst", 31500), ("aedt", 39600), ("aest", 36000),
    ("aft", 16200), ("almt", 21600), ("anast", 43200), ("anat", 43200), ("aoe", -43200), ("aqtt", 18000),
    ("awdt", 32400), ("awst", 28800), ("azost", 0), ("azot", -3600), ("azst", 18000), ("azt", 14400),
    ("bnt", 28800), ("bot", -14400), ("btt", 21600), ("cast", 28800), ("chadt", 49500), ("chast", 45900),
    ("chost", 32400), ("chot", 28800), ("chst", 36000), ("chut", 36000), ("cidst", -14400), ("cist", -18000),
    ("ckt", -36000), ("cot", -18000), ("cvt", -3600), ("cxt", 25200), ("davt", 25200), ("ddut", 36000),
    ("easst", -18000), ("ect", -18000), ("egst", 0), ("egt", -3600), ("fet", 10800), ("fjst", 46800),
    ("fjt", 43200), ("fkst", -10800), ("fkt", -14400), ("fnt", -7200), ("galt", -21600), ("gamt", -32400),
    ("get", 14400), ("gft", -10800), ("gilt", 43200), ("gyt", -14400), ("hkt", 28800), ("hovst", 28800),
    ("hovt", 25200), ("ict", 25200), ("idt", 10800), ("iot", 21600), ("irdt", 16200), ("irkst", 32400),
    ("irkt", 28800), ("irst", 12600), ("kgt", 21600), ("kost", 39600), ("krast", 28800), ("krat", 25200),
    ("kuyt", 14400), ("lhdt", 39600), ("lhst", 37800), ("lint", 50400), ("magst", 43200), ("magt", 39600),
    ("mart", -30600), ("mawt", 18000), ("mht", 43200), ("mmt", 23400), ("mut", 14400), ("mvt", 18000),
    ("myt", 28800), ("nct", 39600), ("nfdt", 43200), ("nft", 39600), ("novst", 25200), ("novt", 25200),
    ("npt", 20700), ("nrt", 43200), ("nut", -39600), ("omsst", 25200), ("omst", 21600), ("orat", 18000),
    ("pet", -18000), ("petst", 43200), ("pett", 43200), ("pgt", 36000), ("phot", 46800), ("pht", 28800),
    ("pkt", 18000), ("pmdt", -7200), ("pmst", -10800), ("pont", 39600), ("pwt", 32400), ("pyst", -10800),
    ("qyzt", 21600), ("ret", 14400), ("rott", -10800), ("sakt", 39600), ("samt", 14400), ("sbt", 39600),
    ("sct", 14400), ("sret", 39600), ("srt", -10800), ("syot", 10800), ("taht", -36000), ("tft", 18000),
    ("tjt", 18000), ("tkt", 46800), ("tlt", 32400), ("tmt", 18000), ("tost", 50400), ("tot", 46800),
    ("trt", 10800), ("tvt", 43200), ("ulast", 32400), ("ulat", 28800), ("uyst", -7200), ("uyt", -10800),
    ("uzt", 18000), ("vet", -14400), ("vlast", 39600), ("vlat", 36000), ("vost", 21600), ("vut", 39600),
    ("wakt", 43200), ("warst", -10800), ("wft", 43200), ("wgst", -3600), ("wgt", -7200), ("wib", 25200),
    ("wit", 32400), ("wita", 28800), ("wt", 0), ("yakst", 36000), ("yakt", 32400), ("yapt", 36000),
    ("yekst", 21600), ("yekt", 18000),
];

const MAX_WORD_LENGTH: usize = 17;

fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// `str_end_with_word`: the word's length plus the spaces before it, or 0.
fn end_with_word(s: &[u8], l: usize, w: &str) -> usize {
    let mut n = w.len();
    if l <= n || !is_space(s[l - n - 1]) || !s[l - n..l].eq_ignore_ascii_case(w.as_bytes()) {
        return 0;
    }
    loop {
        n += 1;
        if !(l > n && is_space(s[l - n - 1])) {
            break;
        }
    }
    n
}

/// `ruby_scan_digits` for up to `n` decimal digits.
fn scan_digits(s: &[u8], n: usize) -> (i64, usize) {
    let mut v = 0i64;
    let mut i = 0;
    while i < n && i < s.len() && s[i].is_ascii_digit() {
        v = v.saturating_mul(10).saturating_add((s[i] - b'0') as i64);
        i += 1;
    }
    (v, i)
}

/// `ruby_strtoul` in base 10 from the start of `s`: (value, bytes read).
fn strtoul(s: &[u8]) -> (i64, usize) {
    let mut i = 0;
    while i < s.len() && is_space(s[i]) {
        i += 1;
    }
    let neg = match s.get(i) {
        Some(b'-') => {
            i += 1;
            true
        }
        Some(b'+') => {
            i += 1;
            false
        }
        _ => false,
    };
    let start = i;
    let (v, n) = scan_digits(&s[i..], usize::MAX);
    if n == 0 {
        return (0, 0);
    }
    (if neg { v.wrapping_neg() } else { v }, start + n)
}

/// `date_zone_to_diff`.
pub fn zone_to_diff(str: &[u8]) -> Option<Offset> {
    let mut l = str.len();
    let mut s: &[u8] = str;
    let mut dst = false;
    let w = end_with_word(s, l, "time");
    if w > 0 {
        let wtime = w;
        l -= w;
        let w2 = end_with_word(s, l, "standard");
        if w2 > 0 {
            l -= w2;
        } else {
            let w3 = end_with_word(s, l, "daylight");
            if w3 > 0 {
                l -= w3;
                dst = true;
            } else {
                l += wtime;
            }
        }
    } else {
        let w = end_with_word(s, l, "dst");
        if w > 0 {
            l -= w;
            dst = true;
        }
    }
    {
        // shrunk_size / shrink_space
        let mut shrunk = Vec::with_capacity(l);
        let mut sp = false;
        for &c in &s[..l] {
            if !is_space(c) {
                if sp {
                    shrunk.push(b' ');
                }
                sp = false;
                shrunk.push(c);
            } else {
                sp = true;
            }
        }
        let name: &[u8] = if shrunk.len() < l && !shrunk.is_empty() && shrunk.len() <= MAX_WORD_LENGTH {
            &shrunk
        } else {
            &s[..l]
        };
        if !name.is_empty() && name.len() <= MAX_WORD_LENGTH {
            if let Some((_, off)) = ZONES.iter().find(|(z, _)| z.as_bytes().eq_ignore_ascii_case(name)) {
                return Some(Offset::secs(off + if dst { 3600 } else { 0 }));
            }
        }
    }
    if l > 3 && (s[..3].eq_ignore_ascii_case(b"gmt") || s[..3].eq_ignore_ascii_case(b"utc")) {
        s = &s[3..];
        l -= 3;
    }
    let first = *s.first()?;
    if !matches!(first, b'-' | b'+') {
        return None;
    }
    let neg = first == b'-';
    s = &s[1..];
    l -= 1;
    let s = &s[..l];
    let out_of_range = |v: i64, max: i64| !(0..=max).contains(&v);
    let (mut hour, p) = strtoul(s);
    let (mut min, mut sec) = (0i64, 0i64);
    match s.get(p) {
        Some(b':') => {
            if out_of_range(hour, 23) {
                return None;
            }
            let rest = &s[p + 1..];
            let (m, p2) = strtoul(rest);
            min = m;
            if out_of_range(min, 59) {
                return None;
            }
            if rest.get(p2) == Some(&b':') {
                let (sv, _) = strtoul(&rest[p2 + 1..]);
                sec = sv;
                if out_of_range(sec, 59) {
                    return None;
                }
            }
        }
        Some(b',' | b'.') => {
            if out_of_range(hour, 23) {
                return None;
            }
            let frac = &s[p + 1..];
            let (mut fsec, n) = scan_digits(frac, 7.min(frac.len()));
            if let Some(&next) = frac.get(n) {
                if next >= b'5' + (fsec & 1 == 0) as u8 && next <= b'9' {
                    fsec += 1;
                }
            }
            fsec *= 36;
            if neg {
                hour = -hour;
                fsec = -fsec;
            }
            if n <= 2 {
                if n == 1 {
                    fsec *= 10;
                }
                return Some(Offset::secs(fsec + hour * 3600));
            }
            let den = 10i64.pow(n as u32 - 2);
            let num = fsec + hour * 3600 * den;
            let g = gcd(num.abs(), den);
            return Some(Offset { num: num / g, den: den / g });
        }
        _ if l > 2 => {
            let odd = l % 2;
            hour = scan_digits(s, 2 - odd).0;
            if l >= 3 {
                min = scan_digits(&s[2 - odd..], 2).0;
            }
            if l >= 5 {
                sec = scan_digits(&s[4 - odd..], 2).0;
            }
        }
        _ => {}
    }
    let mut total = sec + min * 60 + hour * 3600;
    if neg {
        total = -total;
    }
    Some(Offset::secs(total))
}

fn gcd(a: i64, b: i64) -> i64 {
    if b == 0 { a.max(1) } else { gcd(b, a % b) }
}

/// `Time.zone.iso8601(s)`: ActiveSupport's `TimeZone#iso8601` over
/// `Date._iso8601`, as UTC; `None` where it raises `ArgumentError`. Only the
/// calendar and ordinal forms carry a year; week dates, times alone and
/// anything else are `invalid date`. `Time.new`'s ranges apply (a day past
/// the month's end rolls over, `24:00:00` and second 60 roll forward); a zone
/// `date_zone_to_diff` can't read leaves the time local to `zone`.
pub fn zone_iso8601(zone: &CalTz, s: &str) -> Option<NaiveDateTime> {
    const WS: &str = r"[ \t\n\x0b\x0c\r]*";
    static EXT: OnceLock<Regex> = OnceLock::new();
    static BAS: OnceLock<Regex> = OnceLock::new();
    // `Date._iso8601`'s length limit is an `ArgumentError` too
    if s.len() > 128 {
        return None;
    }
    let ext = EXT.get_or_init(|| {
        Regex::new(&format!(
            r"(?i)\A{WS}(?:([-+]?[0-9]{{2,}}|-)-([0-9]{{2}})?(?:-([0-9]{{2}}))?|([-+]?[0-9]{{2,}})?-([0-9]{{3}})|([0-9]{{4}}|[0-9]{{2}})?-w([0-9]{{2}})-([0-9])|-w-([0-9]))(?:t([0-9]{{2}}):([0-9]{{2}})(?::([0-9]{{2}})(?:[,.]([0-9]+))?)?(z|[-+][0-9]{{2}}(?::?[0-9]{{2}})?)?)?{WS}\z"
        ))
        .expect("iso8601 ext regex")
    });
    let bas = BAS.get_or_init(|| {
        Regex::new(&format!(
            r"(?i)\A{WS}(?:([-+]?(?:[0-9]{{4}}|[0-9]{{2}})|--)([0-9]{{2}}|-)([0-9]{{2}})|([-+]?(?:[0-9]{{4}}|[0-9]{{2}}))([0-9]{{3}})|-([0-9]{{3}})|([0-9]{{4}}|[0-9]{{2}})w([0-9]{{2}})([0-9])|-w([0-9]{{2}})([0-9])|-w-([0-9]))(?:t?([0-9]{{2}})([0-9]{{2}})(?:([0-9]{{2}})(?:[,.]([0-9]+))?)?(z|[-+][0-9]{{2}}(?:[0-9]{{2}})?)?)?{WS}\z"
        ))
        .expect("iso8601 basic regex")
    });
    fn text<'a>(c: &Captures<'a>, i: usize) -> Option<&'a str> {
        c.get(i).map(|m| std::str::from_utf8(m.as_bytes()).unwrap_or(""))
    }
    let num = |t: &str| t.parse::<i64>().ok();
    // `comp_year69` for a year written with fewer than 4 characters
    let year = |t: &str| num(t).map(|y| if t.len() < 4 { if y >= 69 { y + 1900 } else { y + 2000 } } else { y });
    struct Found<'a> {
        year: Option<i64>,
        mon: Option<i64>,
        mday: Option<i64>,
        yday: Option<i64>,
        time: [Option<&'a str>; 5],
    }
    let bytes = s.as_bytes();
    let ext_found = ext.captures(bytes).and_then(|c| {
        let mut f = Found { year: None, mon: None, mday: None, yday: None, time: [10, 11, 12, 13, 14].map(|i| text(&c, i)) };
        if let Some(y) = text(&c, 1) {
            f.mday = text(&c, 3).and_then(num);
            if y != "-" {
                f.year = Some(year(y)?);
            }
            match text(&c, 2) {
                // the callback fails, and the basic pattern gets its turn
                None if y != "-" => return None,
                None => {}
                Some(m) => f.mon = num(m),
            }
        } else if let Some(yd) = text(&c, 5) {
            f.yday = num(yd);
            f.year = match text(&c, 4) {
                Some(y) => Some(year(y)?),
                None => None,
            };
        }
        Some(f)
    });
    let found = match ext_found {
        Some(f) => f,
        None => {
            let c = bas.captures(bytes)?;
            let mut f = Found { year: None, mon: None, mday: None, yday: None, time: [13, 14, 15, 16, 17].map(|i| text(&c, i)) };
            if let Some(d) = text(&c, 3) {
                let y = text(&c, 1).unwrap_or("");
                f.mday = num(d);
                if y != "--" {
                    f.year = Some(year(y)?);
                }
                match text(&c, 2) {
                    Some(m) if m.starts_with('-') => {
                        if y != "--" {
                            return None;
                        }
                    }
                    Some(m) => f.mon = num(m),
                    None => {}
                }
            } else if let Some(yd) = text(&c, 5) {
                f.yday = num(yd);
                f.year = Some(year(text(&c, 4).unwrap_or(""))?);
            } else if let Some(yd) = text(&c, 6) {
                f.yday = num(yd);
            }
            f
        }
    };
    // `parts.fetch(:year)`, then `Date.ordinal` or `parts.fetch(:mon)`/`(:mday)`
    let year = i32::try_from(found.year?).ok()?;
    let (mon, mday) = match found.yday {
        Some(yd) => {
            let d = NaiveDate::from_yo_opt(year, u32::try_from(yd).ok()?)?;
            (i64::from(d.month()), i64::from(d.day()))
        }
        None => (found.mon?, found.mday?),
    };
    let [hour, min, sec, frac, zone_text] = found.time;
    let (hour, min, sec) = (hour.and_then(num).unwrap_or(0), min.and_then(num).unwrap_or(0), sec.and_then(num).unwrap_or(0));
    let nanos = frac.map_or(0, |f| {
        let digits: String = f.chars().chain(std::iter::repeat('0')).take(9).collect();
        digits.parse::<i64>().unwrap_or(0)
    });
    // `Time.new`'s argument checks
    if !(1..=12).contains(&mon) || !(1..=31).contains(&mday) || !(0..=24).contains(&hour) || !(0..=59).contains(&min) || !(0..=60).contains(&sec) {
        return None;
    }
    if hour == 24 && (min != 0 || sec != 0 || nanos != 0) {
        return None;
    }
    let first = NaiveDate::from_ymd_opt(year, u32::try_from(mon).ok()?, 1)?;
    let local = (first + Duration::days(mday - 1)).and_hms_opt(0, 0, 0)?
        + Duration::hours(hour)
        + Duration::minutes(min)
        + Duration::seconds(sec)
        + Duration::nanoseconds(nanos);
    match zone_text.and_then(|z| zone_to_diff(z.as_bytes())) {
        Some(off) => {
            if off.num.abs() >= 86_400 * off.den {
                return None;
            }
            Some(local - Duration::seconds(off.num / off.den))
        }
        None => Some(local_to_utc(zone, local)),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn attribute_cast_keeps_extended_years_and_truncates_at_microseconds() {
        let now = NaiveDateTime::default();
        for year in ["294275", "-0001", "1582"] {
            let raw = format!("{year}-01-01T00:00:00.123456789Z");
            let cast = wide_ar_cast(&CalTz::utc(), &raw, now).unwrap();
            assert_eq!(cast.utc_iso(), format!("{year}-01-01T00:00:00Z"));
            assert_eq!(cast.representative.nanosecond(), 123456000);
        }
        assert!(wide_ar_cast(&CalTz::utc(), "invalid", now).is_none());
    }
    #[test]
    fn extended_year_offsets_roll_across_new_year() {
        let now = NaiveDateTime::default();
        for (s, year) in [("294276-01-01T01:00:00+02:00", 294275), ("-262144-01-01T01:00:00+02:00", -262145)] {
            let t = zone_parse(&CalTz::utc(), s, now).unwrap().unwrap();
            assert_eq!(t.year, year);
            assert_eq!(t.representative.format("%m-%d %H:%M").to_string(), "12-31 23:00");
        }
    }

    #[test]
    fn civil_dates_include_bce_and_postgres_extended_years() {
        for (s, year) in [("-0001-01-01", -1), ("0000-02-29", 0), ("262143-03-01", 262143), ("5874897-12-31", 5874897)] {
            assert_eq!(civil_date(s).unwrap().unwrap().year(), year);
        }
        for s in ["1582-10-10", "1700-02-29", "262143-02-29"] {
            assert_eq!(civil_date(s), Ok(None));
        }
    }
    use super::*;

    /// Inputs run through Rails (`rust/scripts/timeparse/corpus.rb`): each
    /// case's `Date._parse` hash and `Time.zone.parse` in a zone.
    #[test]
    fn matches_rails_corpus() {
        let corpus: serde_json::Value = serde_json::from_str(include_str!("time_parse_corpus.json")).unwrap();
        let now = NaiveDateTime::parse_from_str(corpus["now"].as_str().unwrap(), "%Y-%m-%dT%H:%M:%S").unwrap();
        let mut failures = vec![];
        for case in corpus["cases"].as_array().unwrap() {
            let input = case["input"].as_str().unwrap();
            let zone = CalTz::resolve(Some(case["zone"].as_str().unwrap())).unwrap();
            let got = match zone_parse(&zone, input, now) {
                Err(Invalid::Raised(_)) => "ArgumentError".to_string(),
                Ok(None) => "nil".to_string(),
                Ok(Some(t)) => t.representative.format("%Y-%m-%dT%H:%M:%S%.9fZ").to_string(),
            };
            let want = case["result"].as_str().unwrap();
            if got != want {
                failures.push(format!("{:?} in {}: rails {want}, rust {got}", input, case["zone"]));
            }
        }
        assert!(failures.is_empty(), "{} mismatches:\n{}", failures.len(), failures.join("\n"));
    }

    #[test]
    fn zone_iso8601_matches_rails() {
        let denver = super::known_zone("America/Denver").expect("zone");
        let cases = [
            ("2025-02-30T10:00:00Z", Some("2025-03-02T10:00:00.000000000")),
            ("2025-02-32T00:00:00Z", None),
            ("2025-13-01T00:00:00Z", None),
            ("2025-01-01T24:00:00Z", Some("2025-01-02T00:00:00.000000000")),
            ("2025-01-01T24:00:01Z", None),
            ("2025-01-01T23:59:60Z", Some("2025-01-02T00:00:00.000000000")),
            ("2025-01-01T23:60:00Z", None),
            ("2025-01-01", Some("2025-01-01T07:00:00.000000000")),
            ("2025-01", None),
            ("2025-032", Some("2025-02-01T07:00:00.000000000")),
            ("2025032T101010Z", Some("2025-02-01T10:10:10.000000000")),
            ("20250124T175653.221+0000", Some("2025-01-24T17:56:53.221000000")),
            ("25-01-24T10:00", Some("2025-01-24T17:00:00.000000000")),
            ("-12-01-24T10:00Z", Some("1988-01-24T10:00:00.000000000")),
            ("2025-01-24T10:00:00+25:00", Some("2025-01-24T17:00:00.000000000")),
            ("2025-01-24T10:00:00.123456789-07", Some("2025-01-24T17:00:00.123456789")),
            (" 2025-01-24t10:00:00z ", Some("2025-01-24T10:00:00.000000000")),
            ("2025-W03-5", None),
            ("T10:00", None),
            ("2025-03-09T02:30:00", Some("2025-03-09T09:30:00.000000000")),
            ("2025-01-24T10:00:00,5Z", Some("2025-01-24T10:00:00.500000000")),
            ("1999-366", None),
            ("2000-366", Some("2000-12-31T07:00:00.000000000")),
            ("2025-000", None),
            ("2025-01-00T00:00:00Z", None),
            ("2025-1-24T10:00Z", None),
            ("+2025-01-24T10:00Z", Some("2025-01-24T10:00:00.000000000")),
            ("12025-01-24T10:00Z", Some("+12025-01-24T10:00:00.000000000")),
            ("2025-01-24T10Z", None),
            ("2025-01-24T1000Z", None),
            ("2025-01-24T10:00:00+0530", Some("2025-01-24T04:30:00.000000000")),
        ];
        for (input, want) in cases {
            let got = super::zone_iso8601(&denver, input).map(|t| t.format("%Y-%m-%dT%H:%M:%S%.9f").to_string());
            assert_eq!(got.as_deref(), want, "{input}");
        }
    }
}
