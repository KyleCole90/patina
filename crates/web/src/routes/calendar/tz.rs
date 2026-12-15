//! Pure-Rust TZif (v1/v2/v3) timezone support matching Rails `ActiveSupport::TimeZone`.
//!
//! Reads `/usr/share/zoneinfo/<iana>` (cached per zone name) and maps Rails friendly
//! zone names via `ActiveSupport::TimeZone::MAPPING`. Falls back cleanly if a zone
//! cannot be resolved.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Utc, Weekday};

use crate::api::Fallback;

/// Resolved timezone: either fixed UTC or a parsed TZif zone.
#[derive(Clone, Debug)]
pub(crate) struct CalTz {
    pub iana: String,
    inner: Option<Arc<TzData>>,
}

impl CalTz {
    pub fn utc() -> Self {
        Self {
            iana: "Etc/UTC".to_string(),
            inner: None,
        }
    }

    pub fn is_utc(&self) -> bool {
        self.inner.is_none()
    }

    /// Resolve a Rails or IANA timezone name. `None`/empty/UTC/Etc/UTC -> UTC.
    pub fn resolve(name: Option<&str>) -> Result<Self, Fallback> {
        let Some(raw) = name.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(Self::utc());
        };
        if matches!(raw, "UTC" | "Etc/UTC" | "GMT" | "Etc/GMT") {
            return Ok(Self::utc());
        }
        let iana = rails_to_iana(raw).unwrap_or(raw);
        if matches!(iana, "UTC" | "Etc/UTC" | "GMT" | "Etc/GMT") {
            return Ok(Self::utc());
        }
        // Each caller outside the calendar reads an unknown name its own
        // way in Rails; the calendar's own callers check `known_zone` first
        Self::lookup(iana).ok_or(Fallback("unknown time zone"))
    }

    /// The zone of an IANA name, or `None` (TZInfo has no such zone).
    fn lookup(iana: &str) -> Option<Self> {
        if iana.contains("..") || iana.starts_with('/') || iana.contains('\0') {
            return None;
        }
        Some(Self { iana: iana.to_string(), inner: Some(load_tz_cached(iana)?) })
    }

    /// `ActiveSupport::TimeZone[name]`: `None` for a name it doesn't know.
    pub fn known(name: &str) -> Option<Self> {
        crate::time_parse::rails_zone_exists(name).then(|| crate::time_parse::known_zone(name)).flatten()
    }

    /// A `time_zone_attribute` read with no default: the named zone, else UTC.
    pub fn known_or_utc(name: Option<&str>) -> CalTz {
        name.and_then(Self::known).unwrap_or_else(Self::utc)
    }

    /// `CalendarEvent#edited_in_zone`: the event's `time_zone_edited` when
    /// `ActiveSupport::TimeZone` knows it, else `zone` (`Time.zone`).
    pub fn edited_in(name: Option<&str>, zone: &CalTz) -> CalTz {
        name.and_then(Self::known).unwrap_or_else(|| zone.clone())
    }

    /// Resolve Canvas request timezone (`set_time_zone`): the user's zone,
    /// else the root account's, else UTC. A stored name
    /// `ActiveSupport::TimeZone` doesn't know reads as nil (`time_zone_attribute`).
    pub fn for_request(user_tz: Option<&str>, root_tz: Option<&str>) -> Result<Self, Fallback> {
        Ok(user_tz.and_then(Self::known).or_else(|| root_tz.and_then(Self::known)).unwrap_or_else(Self::utc))
    }

    /// UTC offset in seconds at the given UTC instant.
    pub fn offset_at_utc(&self, utc: NaiveDateTime) -> i32 {
        match &self.inner {
            None => 0,
            Some(tz) => tz.offset_at_utc(utc.and_utc().timestamp()),
        }
    }

    /// Convert a UTC `NaiveDateTime` to local wall-clock `NaiveDateTime`.
    pub fn utc_to_local(&self, utc: NaiveDateTime) -> NaiveDateTime {
        let off = self.offset_at_utc(utc) as i64;
        utc + Duration::seconds(off)
    }

    /// Convert a local wall-clock `NaiveDateTime` to UTC `NaiveDateTime`.
    /// Matches Rails `ActiveSupport::TimeZone#local` / TZInfo:
    /// - Ambiguous (fall-back): chooses the earlier (DST) instant.
    /// - Nonexistent (spring-forward gap): shifts forward by the transition delta.
    pub fn local_to_utc(&self, local: NaiveDateTime) -> NaiveDateTime {
        let Some(tz) = &self.inner else {
            return local;
        };
        let local_secs = local.and_utc().timestamp();
        let sub_nanos = local.and_utc().timestamp_subsec_nanos();
        let utc_secs = tz.local_to_utc_secs(local_secs);
        DateTime::<Utc>::from_timestamp(utc_secs, sub_nanos)
            .map(|dt| dt.naive_utc())
            .unwrap_or(local)
    }

    /// Today's date in this timezone given UTC `now`.
    pub fn today(&self, now_utc: NaiveDateTime) -> NaiveDate {
        self.utc_to_local(now_utc).date()
    }

    /// Start of local date `d` (00:00:00.000000) converted to UTC.
    pub fn beginning_of_day_utc(&self, d: NaiveDate) -> NaiveDateTime {
        self.local_to_utc(d.and_time(NaiveTime::from_hms_opt(0, 0, 0).unwrap()))
    }

    /// End of local date `d` (23:59:59.999999) converted to UTC.
    pub fn end_of_day_utc(&self, d: NaiveDate) -> NaiveDateTime {
        self.local_to_utc(d.and_time(NaiveTime::from_hms_micro_opt(23, 59, 59, 999_999).unwrap()))
    }

    /// Parse `YYYY-MM-DD` (or `YYYY/MM/DD`, etc.) or ISO8601 timestamp in this timezone.
    /// Explicit offset (`Z` or `±HH:MM`) is respected; naive timestamps use `self`.
    pub fn parse_iso8601(&self, raw: &str) -> Option<NaiveDateTime> {
        if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
            return Some(dt.with_timezone(&Utc).naive_utc());
        }
        // Handle ISO8601 with space or without colon in offset (e.g. +0000)
        if let Ok(dt) = DateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.f%z") {
            return Some(dt.with_timezone(&Utc).naive_utc());
        }
        if let Ok(dt) = DateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S%.f %z") {
            return Some(dt.with_timezone(&Utc).naive_utc());
        }
        if let Ok(ndt) = NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.f") {
            return Some(self.local_to_utc(ndt));
        }
        if let Ok(ndt) = NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S") {
            return Some(self.local_to_utc(ndt));
        }
        if let Ok(ndt) = NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M") {
            return Some(self.local_to_utc(ndt));
        }
        None
    }

    /// Parse write timestamp (`start_at`/`end_at`) in this timezone.
    pub fn parse_write_timestamp(&self, raw: &str) -> Option<NaiveDateTime> {
        let s = raw.trim();
        if s.is_empty() {
            return None;
        }
        if let Some(dt) = self.parse_iso8601(s) {
            return Some(dt);
        }
        if let Some(d) = super::parse_api_date(s) {
            return Some(self.beginning_of_day_utc(d));
        }
        if let Ok(ndt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") {
            return Some(self.local_to_utc(ndt));
        }
        if let Ok(ndt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S UTC") {
            return Some(ndt);
        }
        if let Ok(dt) = DateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S %z") {
            return Some(dt.with_timezone(&Utc).naive_utc());
        }
        None
    }
}

#[derive(Debug)]
struct TzData {
    transitions: Vec<(i64, i32, bool)>,
    initial_offset: i32,
    posix_footer: Option<PosixTz>,
}

/// I18nTimeZone#formatted_offset uses the current and next periods,
/// including transitions that don't change the offset (TZif's 2038
/// sentinel). A DST period is always displayed second.
pub(crate) fn zone_label(name: &str, now: NaiveDateTime) -> String {
    let Some(tz) = canvas_serializers::course::rails_zone_iana(name).and_then(load_tz_cached) else {
        return name.to_owned();
    };
    let offset = |seconds: i32| {
        let sign = if seconds < 0 { '-' } else { '+' };
        let minutes = seconds.unsigned_abs() / 60;
        format!("{sign}{:02}:{:02}", minutes / 60, minutes % 60)
    };
    let ts = now.and_utc().timestamp();
    let i = tz.transitions.partition_point(|&(at, ..)| at <= ts);
    let pair = if let Some(&(_, next, dst)) = tz.transitions.get(i) {
        let current = tz.offset_at_utc(ts);
        let was_dst = i > 0 && tz.transitions[i - 1].2;
        Some(if was_dst && !dst { (next, current) } else { (current, next) })
    } else {
        tz.posix_footer.as_ref().and_then(|rule| rule.dst.as_ref().map(|dst| (rule.std_offset, dst.dst_offset)))
    };
    match pair {
        Some((a, b)) => format!("{name} ({}/{})", offset(a), offset(b)),
        None => format!("{name} ({})", offset(tz.offset_at_utc(ts))),
    }
}

impl TzData {
    fn offset_at_utc(&self, utc_secs: i64) -> i32 {
        if self.transitions.is_empty() {
            return self
                .posix_footer
                .as_ref()
                .map_or(self.initial_offset, |p| p.offset_at_utc(utc_secs));
        }
        // Check if past last transition and POSIX footer exists
        if let Some(&(last_t, ..)) = self.transitions.last() {
            if utc_secs >= last_t {
                if let Some(ref posix) = self.posix_footer {
                    return posix.offset_at_utc(utc_secs);
                }
            }
        }
        match self.transitions.binary_search_by_key(&utc_secs, |&(t, ..)| t) {
            Ok(idx) => self.transitions[idx].1,
            Err(0) => self.initial_offset,
            Err(idx) => self.transitions[idx - 1].1,
        }
    }

    fn local_to_utc_secs(&self, local_secs: i64) -> i64 {
        // Test candidate offsets around local_secs: try +/- 1 day to bracket any transition.
        let off_before = self.offset_at_utc(local_secs - 86_400);
        let off_after = self.offset_at_utc(local_secs + 86_400);
        let mut candidates: Vec<i64> = Vec::with_capacity(2);
        for off in [off_before, off_after] {
            let cand = local_secs - off as i64;
            if self.offset_at_utc(cand) == off && !candidates.contains(&cand) {
                candidates.push(cand);
            }
        }
        if !candidates.is_empty() {
            // Ambiguous (fall-back): pick earlier UTC instant (DST) matching Rails/TZInfo.
            candidates.sort_unstable();
            return candidates[0];
        }
        // Also test exact probe
        let off_mid = self.offset_at_utc(local_secs);
        let cand_mid = local_secs - off_mid as i64;
        if self.offset_at_utc(cand_mid) == off_mid {
            return cand_mid;
        }
        // Nonexistent local time (spring-forward gap): Rails/TZInfo adds the gap (uses the post-transition offset
        // applied to the pre-transition interpretation, i.e., `local_secs - off_before`).
        local_secs - off_before as i64
    }
}

#[derive(Debug, Clone)]
struct PosixTz {
    std_offset: i32,
    dst: Option<PosixDst>,
}

#[derive(Debug, Clone)]
struct PosixDst {
    dst_offset: i32,
    start: PosixRule,
    end: PosixRule,
}

#[derive(Debug, Clone)]
enum PosixRule {
    /// `Mm.w.d[/time]` (1-indexed month, week 1..=5 where 5=last, weekday 0=Sun..=6=Sat)
    MonthWeekDay { month: u32, week: u32, weekday: u32, secs: i64 },
    /// `Jn` (1..=365 ignoring Feb 29)
    Julian1(u32, i64),
    /// `n` (0..=365 including Feb 29)
    Julian0(u32, i64),
}

impl PosixTz {
    fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim();
        if s.is_empty() {
            return None;
        }
        let mut pos = 0;
        let _std_name = parse_tz_name(s, &mut pos)?;
        let std_posix = parse_posix_offset(s, &mut pos)?;
        // POSIX sign is inverted from UTC offset (e.g. MST7 = UTC-7)
        let std_offset = -std_posix;
        if pos >= s.len() {
            return Some(PosixTz { std_offset, dst: None });
        }
        let _dst_name = parse_tz_name(s, &mut pos)?;
        let dst_offset = if pos < s.len() && !s.as_bytes()[pos..].starts_with(b",") {
            -parse_posix_offset(s, &mut pos)?
        } else {
            std_offset + 3600
        };
        if pos >= s.len() || s.as_bytes()[pos] != b',' {
            return Some(PosixTz { std_offset, dst: None });
        }
        pos += 1;
        let rest = &s[pos..];
        let (start_s, end_s) = rest.split_once(',')?;
        let start = PosixRule::parse(start_s)?;
        let end = PosixRule::parse(end_s)?;
        Some(PosixTz {
            std_offset,
            dst: Some(PosixDst { dst_offset, start, end }),
        })
    }

    fn offset_at_utc(&self, utc_secs: i64) -> i32 {
        let Some(ref dst) = self.dst else {
            return self.std_offset;
        };
        let year = DateTime::<Utc>::from_timestamp(utc_secs, 0)
            .map(|dt| dt.year())
            .unwrap_or(2026);
        let start_utc = dst.start.transition_local_secs(year) - self.std_offset as i64;
        let end_utc = dst.end.transition_local_secs(year) - dst.dst_offset as i64;
        let in_dst = if start_utc < end_utc {
            utc_secs >= start_utc && utc_secs < end_utc
        } else {
            // Southern hemisphere
            utc_secs >= start_utc || utc_secs < end_utc
        };
        if in_dst { dst.dst_offset } else { self.std_offset }
    }
}

impl PosixRule {
    fn parse(raw: &str) -> Option<Self> {
        let (date_part, time_part) = match raw.split_once('/') {
            Some((d, t)) => (d, Some(t)),
            None => (raw, None),
        };
        let secs = match time_part {
            Some(t) => parse_hms_signed(t)?,
            None => 2 * 3600,
        };
        if let Some(mrest) = date_part.strip_prefix('M') {
            let mut it = mrest.split('.');
            let month: u32 = it.next()?.parse().ok()?;
            let week: u32 = it.next()?.parse().ok()?;
            let weekday: u32 = it.next()?.parse().ok()?;
            Some(PosixRule::MonthWeekDay { month, week, weekday, secs })
        } else if let Some(jrest) = date_part.strip_prefix('J') {
            let d: u32 = jrest.parse().ok()?;
            Some(PosixRule::Julian1(d, secs))
        } else {
            let d: u32 = date_part.parse().ok()?;
            Some(PosixRule::Julian0(d, secs))
        }
    }

    fn transition_local_secs(&self, year: i32) -> i64 {
        let date = match *self {
            PosixRule::MonthWeekDay { month, week, weekday, .. } => {
                let target_wd = match weekday {
                    0 => Weekday::Sun,
                    1 => Weekday::Mon,
                    2 => Weekday::Tue,
                    3 => Weekday::Wed,
                    4 => Weekday::Thu,
                    5 => Weekday::Fri,
                    _ => Weekday::Sat,
                };
                if week >= 5 {
                    let last_day = last_day_of_month(year, month);
                    let mut d = NaiveDate::from_ymd_opt(year, month, last_day).unwrap();
                    while d.weekday() != target_wd {
                        d = d.pred_opt().unwrap();
                    }
                    d
                } else {
                    let mut d = NaiveDate::from_ymd_opt(year, month, 1).unwrap();
                    while d.weekday() != target_wd {
                        d = d.succ_opt().unwrap();
                    }
                    d + Duration::weeks((week.saturating_sub(1)) as i64)
                }
            }
            PosixRule::Julian1(j, _) => {
                let leap = is_leap_year(year);
                let ord = if leap && j >= 60 { j + 1 } else { j };
                NaiveDate::from_yo_opt(year, ord).unwrap()
            }
            PosixRule::Julian0(j, _) => NaiveDate::from_yo_opt(year, j + 1).unwrap(),
        };
        let secs = match *self {
            PosixRule::MonthWeekDay { secs, .. }
            | PosixRule::Julian1(_, secs)
            | PosixRule::Julian0(_, secs) => secs,
        };
        date.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp() + secs
    }
}

fn is_leap_year(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0)
}

fn last_day_of_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => if is_leap_year(year) { 29 } else { 28 },
        _ => 30,
    }
}

fn parse_tz_name<'a>(s: &'a str, pos: &mut usize) -> Option<&'a str> {
    let bytes = s.as_bytes();
    if *pos >= bytes.len() {
        return None;
    }
    if bytes[*pos] == b'<' {
        let start = *pos + 1;
        let end = s[start..].find('>')? + start;
        *pos = end + 1;
        Some(&s[start..end])
    } else {
        let start = *pos;
        while *pos < bytes.len() && bytes[*pos].is_ascii_alphabetic() {
            *pos += 1;
        }
        if *pos == start {
            return None;
        }
        Some(&s[start..*pos])
    }
}

fn parse_posix_offset(s: &str, pos: &mut usize) -> Option<i32> {
    let bytes = s.as_bytes();
    let mut sign = 1_i32;
    if *pos < bytes.len() && bytes[*pos] == b'-' {
        sign = -1;
        *pos += 1;
    } else if *pos < bytes.len() && bytes[*pos] == b'+' {
        *pos += 1;
    }
    let start = *pos;
    while *pos < bytes.len() && (bytes[*pos].is_ascii_digit() || bytes[*pos] == b':') {
        *pos += 1;
    }
    let slice = &s[start..*pos];
    let secs = parse_hms_unsigned(slice)?;
    Some(sign * secs as i32)
}

fn parse_hms_signed(s: &str) -> Option<i64> {
    let (sign, rest) = if let Some(r) = s.strip_prefix('-') {
        (-1_i64, r)
    } else if let Some(r) = s.strip_prefix('+') {
        (1_i64, r)
    } else {
        (1_i64, s)
    };
    Some(sign * parse_hms_unsigned(rest)?)
}

fn parse_hms_unsigned(s: &str) -> Option<i64> {
    let mut parts = s.split(':');
    let h: i64 = parts.next()?.parse().ok()?;
    let m: i64 = match parts.next() {
        Some(v) => v.parse().ok()?,
        None => 0,
    };
    let sec: i64 = match parts.next() {
        Some(v) => v.parse().ok()?,
        None => 0,
    };
    Some(h * 3600 + m * 60 + sec)
}

fn load_tz_cached(iana: &str) -> Option<Arc<TzData>> {
    static CACHE: OnceLock<RwLock<HashMap<String, Option<Arc<TzData>>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    if let Ok(guard) = cache.read() {
        if let Some(found) = guard.get(iana) {
            return found.clone();
        }
    }
    let path = format!("/usr/share/zoneinfo/{iana}");
    let parsed = std::fs::read(&path).ok().and_then(|bytes| parse_tzif(&bytes)).map(Arc::new);
    if let Ok(mut guard) = cache.write() {
        guard.insert(iana.to_string(), parsed.clone());
    }
    parsed
}

fn read_u32(buf: &[u8], off: usize) -> Option<u32> {
    let b: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_be_bytes(b))
}

fn read_i32(buf: &[u8], off: usize) -> Option<i32> {
    let b: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(i32::from_be_bytes(b))
}

fn read_i64(buf: &[u8], off: usize) -> Option<i64> {
    let b: [u8; 8] = buf.get(off..off + 8)?.try_into().ok()?;
    Some(i64::from_be_bytes(b))
}

fn parse_tzif(buf: &[u8]) -> Option<TzData> {
    if buf.len() < 44 || &buf[0..4] != b"TZif" {
        return None;
    }
    let version = buf[4];
    let isutcnt = read_u32(buf, 20)? as usize;
    let isstdcnt = read_u32(buf, 24)? as usize;
    let leapcnt = read_u32(buf, 28)? as usize;
    let timecnt = read_u32(buf, 32)? as usize;
    let typecnt = read_u32(buf, 36)? as usize;
    let charcnt = read_u32(buf, 40)? as usize;

    let v1_data_len = timecnt
        .checked_mul(5)?
        .checked_add(typecnt.checked_mul(6)?)?
        .checked_add(charcnt)?
        .checked_add(leapcnt.checked_mul(8)?)?
        .checked_add(isstdcnt)?
        .checked_add(isutcnt)?;

    if version >= b'2' {
        let v2_start = 44usize.checked_add(v1_data_len)?;
        if buf.len() >= v2_start + 44 && &buf[v2_start..v2_start + 4] == b"TZif" {
            return parse_tzif_block(&buf[v2_start..], true);
        }
    }
    parse_tzif_block(buf, false)
}

fn parse_tzif_block(buf: &[u8], is_64: bool) -> Option<TzData> {
    if buf.len() < 44 {
        return None;
    }
    let isutcnt = read_u32(buf, 20)? as usize;
    let isstdcnt = read_u32(buf, 24)? as usize;
    let leapcnt = read_u32(buf, 28)? as usize;
    let timecnt = read_u32(buf, 32)? as usize;
    let typecnt = read_u32(buf, 36)? as usize;
    let charcnt = read_u32(buf, 40)? as usize;

    let mut off = 44usize;
    let mut times = Vec::with_capacity(timecnt);
    for _ in 0..timecnt {
        let t = if is_64 {
            let v = read_i64(buf, off)?;
            off += 8;
            v
        } else {
            let v = read_i32(buf, off)? as i64;
            off += 4;
            v
        };
        times.push(t);
    }
    let type_indices = buf.get(off..off + timecnt)?.to_vec();
    off += timecnt;

    let mut ttinfos = Vec::with_capacity(typecnt);
    for _ in 0..typecnt {
        let utoff = read_i32(buf, off)?;
        let isdst = *buf.get(off + 4)?;
        ttinfos.push((utoff, isdst));
        off += 6;
    }
    let initial_offset = ttinfos
        .iter()
        .find(|(_, isdst)| *isdst == 0)
        .or_else(|| ttinfos.first())
        .map_or(0, |(utoff, _)| *utoff);

    let mut transitions = Vec::with_capacity(timecnt);
    for (t, ti) in times.into_iter().zip(type_indices.into_iter()) {
        let (utoff, dst) = *ttinfos.get(ti as usize)?;
        transitions.push((t, utoff, dst != 0));
    }

    let tail_start = off
        .checked_add(charcnt)?
        .checked_add(leapcnt.checked_mul(if is_64 { 12 } else { 8 })?)?
        .checked_add(isstdcnt)?
        .checked_add(isutcnt)?;
    let posix_footer = if is_64 && tail_start < buf.len() {
        let tail = std::str::from_utf8(&buf[tail_start..]).ok()?;
        let trimmed = tail.trim();
        if trimmed.is_empty() {
            None
        } else {
            PosixTz::parse(trimmed)
        }
    } else {
        None
    };

    Some(TzData {
        transitions,
        initial_offset,
        posix_footer,
    })
}

/// Exact copy of Rails `ActiveSupport::TimeZone::MAPPING`.
/// `ActiveSupport::TimeZone[name].tzinfo.name`: the identifier a Rails
/// friendly name maps to, else the name itself.
pub(crate) fn tzinfo_name(name: &str) -> &str {
    rails_to_iana(name).unwrap_or(name)
}

fn rails_to_iana(name: &str) -> Option<&'static str> {
    Some(match name {
        "International Date Line West" => "Etc/GMT+12",
        "Midway Island" => "Pacific/Midway",
        "American Samoa" => "Pacific/Pago_Pago",
        "Hawaii" => "Pacific/Honolulu",
        "Alaska" => "America/Juneau",
        "Pacific Time (US & Canada)" => "America/Los_Angeles",
        "Tijuana" => "America/Tijuana",
        "Mountain Time (US & Canada)" => "America/Denver",
        "Arizona" => "America/Phoenix",
        "Chihuahua" => "America/Chihuahua",
        "Mazatlan" => "America/Mazatlan",
        "Central Time (US & Canada)" => "America/Chicago",
        "Saskatchewan" => "America/Regina",
        "Guadalajara" => "America/Mexico_City",
        "Mexico City" => "America/Mexico_City",
        "Monterrey" => "America/Monterrey",
        "Central America" => "America/Guatemala",
        "Eastern Time (US & Canada)" => "America/New_York",
        "Indiana (East)" => "America/Indiana/Indianapolis",
        "Bogota" => "America/Bogota",
        "Lima" => "America/Lima",
        "Quito" => "America/Lima",
        "Atlantic Time (Canada)" => "America/Halifax",
        "Caracas" => "America/Caracas",
        "La Paz" => "America/La_Paz",
        "Santiago" => "America/Santiago",
        "Newfoundland" => "America/St_Johns",
        "Brasilia" => "America/Sao_Paulo",
        "Buenos Aires" => "America/Argentina/Buenos_Aires",
        "Montevideo" => "America/Montevideo",
        "Georgetown" => "America/Guyana",
        "Puerto Rico" => "America/Puerto_Rico",
        "Greenland" => "America/Godthab",
        "Mid-Atlantic" => "Atlantic/South_Georgia",
        "Azores" => "Atlantic/Azores",
        "Cape Verde Is." => "Atlantic/Cape_Verde",
        "Dublin" => "Europe/Dublin",
        "Edinburgh" => "Europe/London",
        "Lisbon" => "Europe/Lisbon",
        "London" => "Europe/London",
        "Casablanca" => "Africa/Casablanca",
        "Monrovia" => "Africa/Monrovia",
        "UTC" => "Etc/UTC",
        "Belgrade" => "Europe/Belgrade",
        "Bratislava" => "Europe/Bratislava",
        "Budapest" => "Europe/Budapest",
        "Ljubljana" => "Europe/Ljubljana",
        "Prague" => "Europe/Prague",
        "Sarajevo" => "Europe/Sarajevo",
        "Skopje" => "Europe/Skopje",
        "Warsaw" => "Europe/Warsaw",
        "Zagreb" => "Europe/Zagreb",
        "Brussels" => "Europe/Brussels",
        "Copenhagen" => "Europe/Copenhagen",
        "Madrid" => "Europe/Madrid",
        "Paris" => "Europe/Paris",
        "Amsterdam" => "Europe/Amsterdam",
        "Berlin" => "Europe/Berlin",
        "Bern" => "Europe/Zurich",
        "Zurich" => "Europe/Zurich",
        "Rome" => "Europe/Rome",
        "Stockholm" => "Europe/Stockholm",
        "Vienna" => "Europe/Vienna",
        "West Central Africa" => "Africa/Algiers",
        "Bucharest" => "Europe/Bucharest",
        "Cairo" => "Africa/Cairo",
        "Helsinki" => "Europe/Helsinki",
        "Kyiv" => "Europe/Kiev",
        "Riga" => "Europe/Riga",
        "Sofia" => "Europe/Sofia",
        "Tallinn" => "Europe/Tallinn",
        "Vilnius" => "Europe/Vilnius",
        "Athens" => "Europe/Athens",
        "Istanbul" => "Europe/Istanbul",
        "Minsk" => "Europe/Minsk",
        "Jerusalem" => "Asia/Jerusalem",
        "Harare" => "Africa/Harare",
        "Pretoria" => "Africa/Johannesburg",
        "Kaliningrad" => "Europe/Kaliningrad",
        "Moscow" => "Europe/Moscow",
        "St. Petersburg" => "Europe/Moscow",
        "Volgograd" => "Europe/Volgograd",
        "Samara" => "Europe/Samara",
        "Kuwait" => "Asia/Kuwait",
        "Riyadh" => "Asia/Riyadh",
        "Nairobi" => "Africa/Nairobi",
        "Baghdad" => "Asia/Baghdad",
        "Tehran" => "Asia/Tehran",
        "Abu Dhabi" => "Asia/Muscat",
        "Muscat" => "Asia/Muscat",
        "Baku" => "Asia/Baku",
        "Tbilisi" => "Asia/Tbilisi",
        "Yerevan" => "Asia/Yerevan",
        "Kabul" => "Asia/Kabul",
        "Ekaterinburg" => "Asia/Yekaterinburg",
        "Islamabad" => "Asia/Karachi",
        "Karachi" => "Asia/Karachi",
        "Tashkent" => "Asia/Tashkent",
        "Chennai" => "Asia/Kolkata",
        "Kolkata" => "Asia/Kolkata",
        "Mumbai" => "Asia/Kolkata",
        "New Delhi" => "Asia/Kolkata",
        "Kathmandu" => "Asia/Kathmandu",
        "Dhaka" => "Asia/Dhaka",
        "Sri Jayawardenepura" => "Asia/Colombo",
        "Almaty" => "Asia/Almaty",
        "Astana" => "Asia/Almaty",
        "Novosibirsk" => "Asia/Novosibirsk",
        "Rangoon" => "Asia/Rangoon",
        "Bangkok" => "Asia/Bangkok",
        "Hanoi" => "Asia/Bangkok",
        "Jakarta" => "Asia/Jakarta",
        "Krasnoyarsk" => "Asia/Krasnoyarsk",
        "Beijing" => "Asia/Shanghai",
        "Chongqing" => "Asia/Chongqing",
        "Hong Kong" => "Asia/Hong_Kong",
        "Urumqi" => "Asia/Urumqi",
        "Kuala Lumpur" => "Asia/Kuala_Lumpur",
        "Singapore" => "Asia/Singapore",
        "Taipei" => "Asia/Taipei",
        "Perth" => "Australia/Perth",
        "Irkutsk" => "Asia/Irkutsk",
        "Ulaanbaatar" => "Asia/Ulaanbaatar",
        "Seoul" => "Asia/Seoul",
        "Osaka" => "Asia/Tokyo",
        "Sapporo" => "Asia/Tokyo",
        "Tokyo" => "Asia/Tokyo",
        "Yakutsk" => "Asia/Yakutsk",
        "Darwin" => "Australia/Darwin",
        "Adelaide" => "Australia/Adelaide",
        "Canberra" => "Australia/Canberra",
        "Melbourne" => "Australia/Melbourne",
        "Sydney" => "Australia/Sydney",
        "Brisbane" => "Australia/Brisbane",
        "Hobart" => "Australia/Hobart",
        "Vladivostok" => "Asia/Vladivostok",
        "Guam" => "Pacific/Guam",
        "Port Moresby" => "Pacific/Port_Moresby",
        "Magadan" => "Asia/Magadan",
        "Srednekolymsk" => "Asia/Srednekolymsk",
        "Solomon Is." => "Pacific/Guadalcanal",
        "New Caledonia" => "Pacific/Noumea",
        "Fiji" => "Pacific/Fiji",
        "Kamchatka" => "Asia/Kamchatka",
        "Marshall Is." => "Pacific/Majuro",
        "Auckland" => "Pacific/Auckland",
        "Wellington" => "Pacific/Auckland",
        "Nuku'alofa" => "Pacific/Tongatapu",
        "Tokelau Is." => "Pacific/Fakaofo",
        "Chatham Is." => "Pacific/Chatham",
        "Samoa" => "Pacific/Apia",
        _ => return None,
    })
}

/// Every name `rails_to_iana` knows (`ActiveSupport::TimeZone::MAPPING`).
const RAILS_ZONE_NAMES: &[&str] = &[
    "International Date Line West",
    "Midway Island",
    "American Samoa",
    "Hawaii",
    "Alaska",
    "Pacific Time (US & Canada)",
    "Tijuana",
    "Mountain Time (US & Canada)",
    "Arizona",
    "Chihuahua",
    "Mazatlan",
    "Central Time (US & Canada)",
    "Saskatchewan",
    "Guadalajara",
    "Mexico City",
    "Monterrey",
    "Central America",
    "Eastern Time (US & Canada)",
    "Indiana (East)",
    "Bogota",
    "Lima",
    "Quito",
    "Atlantic Time (Canada)",
    "Caracas",
    "La Paz",
    "Santiago",
    "Newfoundland",
    "Brasilia",
    "Buenos Aires",
    "Montevideo",
    "Georgetown",
    "Puerto Rico",
    "Greenland",
    "Mid-Atlantic",
    "Azores",
    "Cape Verde Is.",
    "Dublin",
    "Edinburgh",
    "Lisbon",
    "London",
    "Casablanca",
    "Monrovia",
    "UTC",
    "Belgrade",
    "Bratislava",
    "Budapest",
    "Ljubljana",
    "Prague",
    "Sarajevo",
    "Skopje",
    "Warsaw",
    "Zagreb",
    "Brussels",
    "Copenhagen",
    "Madrid",
    "Paris",
    "Amsterdam",
    "Berlin",
    "Bern",
    "Zurich",
    "Rome",
    "Stockholm",
    "Vienna",
    "West Central Africa",
    "Bucharest",
    "Cairo",
    "Helsinki",
    "Kyiv",
    "Riga",
    "Sofia",
    "Tallinn",
    "Vilnius",
    "Athens",
    "Istanbul",
    "Minsk",
    "Jerusalem",
    "Harare",
    "Pretoria",
    "Kaliningrad",
    "Moscow",
    "St. Petersburg",
    "Volgograd",
    "Samara",
    "Kuwait",
    "Riyadh",
    "Nairobi",
    "Baghdad",
    "Tehran",
    "Abu Dhabi",
    "Muscat",
    "Baku",
    "Tbilisi",
    "Yerevan",
    "Kabul",
    "Ekaterinburg",
    "Islamabad",
    "Karachi",
    "Tashkent",
    "Chennai",
    "Kolkata",
    "Mumbai",
    "New Delhi",
    "Kathmandu",
    "Dhaka",
    "Sri Jayawardenepura",
    "Almaty",
    "Astana",
    "Novosibirsk",
    "Rangoon",
    "Bangkok",
    "Hanoi",
    "Jakarta",
    "Krasnoyarsk",
    "Beijing",
    "Chongqing",
    "Hong Kong",
    "Urumqi",
    "Kuala Lumpur",
    "Singapore",
    "Taipei",
    "Perth",
    "Irkutsk",
    "Ulaanbaatar",
    "Seoul",
    "Osaka",
    "Sapporo",
    "Tokyo",
    "Yakutsk",
    "Darwin",
    "Adelaide",
    "Canberra",
    "Melbourne",
    "Sydney",
    "Brisbane",
    "Hobart",
    "Vladivostok",
    "Guam",
    "Port Moresby",
    "Magadan",
    "Srednekolymsk",
    "Solomon Is.",
    "New Caledonia",
    "Fiji",
    "Kamchatka",
    "Marshall Is.",
    "Auckland",
    "Wellington",
    "Nuku'alofa",
    "Tokelau Is.",
    "Chatham Is.",
    "Samoa",
];

/// `TimeZoneHelper.rails_preferred_zone(zone).name`: the Rails name for an IANA
/// zone (aliases excluded, the last by name among equals, as `TimeZone.all.to_h`
/// keeps it), else the IANA name itself.
pub(crate) fn rails_preferred_name(iana: &str) -> String {
    const ALIASES: &[&str] = &[
        "International Date Line West", "Guadalajara", "Quito", "Edinburgh", "Bern", "St. Petersburg", "Volgograd",
        "Abu Dhabi", "Islamabad", "Chennai", "Mumbai", "New Delhi", "Astana", "Hanoi", "Osaka", "Sapporo",
        "Canberra", "Solomon Is.", "Wellington",
    ];
    RAILS_ZONE_NAMES
        .iter()
        .filter(|n| !ALIASES.contains(n) && rails_to_iana(n) == Some(iana))
        .max()
        .map_or_else(|| iana.to_string(), |n| (*n).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_and_converts_dst_zones() {
        let denver = CalTz::resolve(Some("America/Denver")).unwrap();
        // Winter: MST = UTC-7
        let winter = NaiveDate::from_ymd_opt(2026, 1, 15).unwrap().and_hms_opt(12, 0, 0).unwrap();
        assert_eq!(denver.offset_at_utc(winter), -7 * 3600);
        assert_eq!(
            denver.beginning_of_day_utc(NaiveDate::from_ymd_opt(2026, 1, 15).unwrap()),
            NaiveDate::from_ymd_opt(2026, 1, 15).unwrap().and_hms_opt(7, 0, 0).unwrap()
        );
        // Summer: MDT = UTC-6
        let summer = NaiveDate::from_ymd_opt(2026, 7, 15).unwrap().and_hms_opt(12, 0, 0).unwrap();
        assert_eq!(denver.offset_at_utc(summer), -6 * 3600);
        assert_eq!(
            denver.beginning_of_day_utc(NaiveDate::from_ymd_opt(2026, 7, 15).unwrap()),
            NaiveDate::from_ymd_opt(2026, 7, 15).unwrap().and_hms_opt(6, 0, 0).unwrap()
        );

        // Friendly Rails names
        let alaska = CalTz::resolve(Some("Alaska")).unwrap();
        assert_eq!(alaska.iana, "America/Juneau");
        let tokyo = CalTz::resolve(Some("Asia/Tokyo")).unwrap();
        assert_eq!(tokyo.offset_at_utc(winter), 9 * 3600);
        let minsk = CalTz::resolve(Some("Minsk")).unwrap();
        assert_eq!(minsk.offset_at_utc(winter), 3 * 3600);
        let budapest = CalTz::resolve(Some("Europe/Budapest")).unwrap();
        assert_eq!(budapest.offset_at_utc(winter), 1 * 3600);
        assert_eq!(budapest.offset_at_utc(summer), 2 * 3600);
    }
}
