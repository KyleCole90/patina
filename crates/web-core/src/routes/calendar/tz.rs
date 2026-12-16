//! The part of `routes::calendar::tz` other areas use; the rest is in
//! rust/crates/web-groups/src/routes/calendar/tz.rs.

use std::sync::Arc;
pub use canvas_core::timezone::*;

use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, NaiveTime, Utc};

use crate::api::Fallback;

/// Resolved timezone: either fixed UTC or a parsed TZif zone.
#[derive(Clone, Debug)]
pub struct CalTz {
    pub iana: String,
    pub inner: Option<Arc<TzData>>,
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
        let Some(raw) = name else { return Ok(Self::utc()) };
        Self::try_resolve(raw).ok_or_else(|| Fallback::raised("ArgumentError", format!("Invalid Timezone: {raw}")))
    }

    /// A lookup used as a predicate must not record a rescued exception.
    pub fn try_resolve(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        let iana = rails_to_iana(raw).unwrap_or(raw);
        if matches!(iana, "" | "UTC" | "Etc/UTC" | "GMT" | "Etc/GMT") {
            return Some(Self::utc());
        }
        Self::lookup(iana)
    }

    /// The zone of an IANA name, or `None` (TZInfo has no such zone).
    pub fn lookup(iana: &str) -> Option<Self> {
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

/// I18nTimeZone#formatted_offset uses the current and next periods,
/// including transitions that don't change the offset (TZif's 2038
/// sentinel). A DST period is always displayed second.
pub fn zone_label(name: &str, now: NaiveDateTime) -> String {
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

/// Every name `rails_to_iana` knows (`ActiveSupport::TimeZone::MAPPING`).
pub const RAILS_ZONE_NAMES: &[&str] = &[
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
pub fn rails_preferred_name(iana: &str) -> String {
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
