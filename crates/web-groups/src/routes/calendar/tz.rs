//! Pure-Rust TZif (v1/v2/v3) timezone support matching Rails `ActiveSupport::TimeZone`.
//!
//! Reads `/usr/share/zoneinfo/<iana>` (cached per zone name) and maps Rails friendly
//! zone names via `ActiveSupport::TimeZone::MAPPING`. Falls back cleanly if a zone
//! cannot be resolved.

pub use canvas_web_core::routes::calendar::tz::*;

use chrono::{Datelike, NaiveDate};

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
