//! Ruby Date counts consecutive Julian days across the Italian reform.
//! PostgreSQL DATE instead stores the same written fields on the proleptic
//! Gregorian calendar, as an i32 day offset from 2000-01-01.
use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Weekday};
use sqlx::encode::IsNull;
use sqlx::error::BoxDynError;
use sqlx::postgres::{PgArgumentBuffer, PgTypeInfo, PgValueFormat, PgValueRef};
use sqlx::{Decode, Encode, Postgres, Type};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct CivilDate(i32, u32, u32);

const PG_EPOCH: i64 = 2451545;
const REFORM: i64 = 2299161;

impl CivilDate {
    pub const MIN: Self = Self(i32::MIN, 1, 1);
    pub const MAX: Self = Self(i32::MAX, 12, 31);

    pub fn from_ymd_opt(year: i32, month: u32, day: u32) -> Option<Self> {
        let d = Self(year, month, day);
        if !(1..=12).contains(&month) || (year == 1582 && month == 10 && (5..=14).contains(&day)) {
            return None;
        }
        (1..=d.month_length()).contains(&day).then_some(d)
    }

    pub fn year(self) -> i32 {
        self.0
    }
    pub fn month(self) -> u32 {
        self.1
    }
    pub fn day(self) -> u32 {
        self.2
    }

    pub fn month_length(self) -> u32 {
        let y = self.0;
        match self.1 {
            2 if y % 4 == 0 && (y < 1582 || y % 100 != 0 || y % 400 == 0) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        }
    }

    pub fn julian_day(self) -> i64 {
        self.day_number(self < Self(1582, 10, 15))
    }

    // March-based year, with the leap day at the end of the cycle.
    fn day_number(self, julian: bool) -> i64 {
        let a = (14 - i64::from(self.1)) / 12;
        let y = i64::from(self.0) + 4800 - a;
        let m = i64::from(self.1) + 12 * a - 3;
        let base = i64::from(self.2) + (153 * m + 2) / 5 + 365 * y + y.div_euclid(4);
        if julian {
            base - 32083
        } else {
            base - y.div_euclid(100) + y.div_euclid(400) - 32045
        }
    }

    fn from_day_number(jd: i64, julian: bool) -> Option<Self> {
        let (centuries, rest) = if julian {
            (0, jd + 32082)
        } else {
            let a = jd + 32044;
            let b = (4 * a + 3).div_euclid(146097);
            (b, a - (146097 * b).div_euclid(4))
        };
        let years = (4 * rest + 3).div_euclid(1461);
        let days = rest - (1461 * years).div_euclid(4);
        let m = (5 * days + 2) / 153;
        let year = 100 * centuries + years - 4800 + m / 10;
        Some(Self(
            year.try_into().ok()?,
            (m + 3 - 12 * (m / 10)) as u32,
            (days - (153 * m + 2) / 5 + 1) as u32,
        ))
    }

    pub fn weekday(self) -> Weekday {
        Weekday::try_from(self.julian_day().rem_euclid(7) as u8).unwrap()
    }

    pub fn shift(self, days: i64) -> Option<Self> {
        let jd = self.julian_day().checked_add(days)?;
        if !(Self::MIN.julian_day()..=Self::MAX.julian_day()).contains(&jd) {
            return None;
        }
        Self::from_day_number(jd, jd < REFORM)
    }

    /// Time.new uses Gregorian fields, normalizing Julian-only leap days to March 1.
    pub fn midnight_seconds(self) -> i64 {
        (self.day_number(false) - 2440588) * 86400
    }

    pub fn from_unix_day(days: i64) -> Self {
        Self::from_day_number(days + 2440588, false).expect("day within civil year range")
    }

    pub fn pg_literal(self) -> String {
        if self.0 <= 0 {
            format!(
                "{:04}-{:02}-{:02} BC",
                1 - i64::from(self.0),
                self.1,
                self.2
            )
        } else {
            self.to_string()
        }
    }

    pub fn from_pg_text(raw: &str) -> Option<Self> {
        let (date, bc) = raw.strip_suffix(" BC").map_or((raw, false), |s| (s, true));
        let (year, rest) = date.split_once('-')?;
        let (month, day) = rest.split_once('-')?;
        let year = year.parse::<i32>().ok()?;
        Some(Self(
            if bc { 1 - year } else { year },
            month.parse().ok()?,
            day.parse().ok()?,
        ))
    }

    pub fn pg_error(self) -> Option<&'static str> {
        if self.1 == 2 && self.2 == 29 && self.0 % 100 == 0 && self.0 % 400 != 0 {
            Some("date/time field value out of range")
        } else if self.day_number(false) < 0 || self.0 > 5874897 {
            Some("date out of range")
        } else {
            None
        }
    }
}

impl From<NaiveDate> for CivilDate {
    fn from(d: NaiveDate) -> Self {
        Self(d.year(), d.month(), d.day())
    }
}

impl std::fmt::Display for CivilDate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sign = if self.0 < 0 { "-" } else { "" };
        write!(
            f,
            "{sign}{:04}-{:02}-{:02}",
            self.0.unsigned_abs(),
            self.1,
            self.2
        )
    }
}

impl std::ops::Sub for CivilDate {
    type Output = i64;
    fn sub(self, other: Self) -> i64 {
        self.julian_day() - other.julian_day()
    }
}

impl Type<Postgres> for CivilDate {
    fn type_info() -> PgTypeInfo {
        <NaiveDate as Type<Postgres>>::type_info()
    }
}

impl Encode<'_, Postgres> for CivilDate {
    fn encode_by_ref(&self, buf: &mut PgArgumentBuffer) -> Result<IsNull, BoxDynError> {
        if let Some(error) = self.pg_error() {
            return Err(error.into());
        }
        let days = i32::try_from(self.day_number(false) - PG_EPOCH)?;
        Encode::<Postgres>::encode(days, buf)
    }
}

impl Decode<'_, Postgres> for CivilDate {
    fn decode(value: PgValueRef<'_>) -> Result<Self, BoxDynError> {
        match value.format() {
            PgValueFormat::Binary => {
                let days: i32 = Decode::<Postgres>::decode(value)?;
                let jd = i64::from(days) + PG_EPOCH;
                Self::from_day_number(jd, false).ok_or_else(|| "invalid date".into())
            }
            PgValueFormat::Text => {
                Self::from_pg_text(value.as_str()?).ok_or_else(|| "invalid date".into())
            }
        }
    }
}

/// A UTC instant whose Gregorian year can exceed chrono's range. The
/// representative carries the clock and the position in the 400-year
/// Gregorian cycle. Only the year differs, even across offset rollovers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WideTime {
    pub year: i64,
    pub representative: NaiveDateTime,
}

impl From<NaiveDateTime> for WideTime {
    fn from(t: NaiveDateTime) -> Self {
        Self {
            year: t.year().into(),
            representative: t,
        }
    }
}

impl WideTime {
    /// Leave a year of room for clock normalization and offset changes.
    /// A complete Gregorian cycle also repeats the POSIX weekday rules.
    pub fn clock_year(year: i64) -> i32 {
        if year <= i64::from(NaiveDate::MIN.year()) || year >= i64::from(NaiveDate::MAX.year()) {
            (if year < 0 { -2400 } else { 2400 }) + year.rem_euclid(400) as i32
        } else {
            year as i32
        }
    }

    /// Carry a clock adjustment (such as a UTC offset) across a year boundary.
    pub fn with_clock(self, dt: NaiveDateTime) -> Self {
        let delta = i64::from(dt.year()) - i64::from(self.representative.year());
        let year = self.year.saturating_add(delta);
        let representative = dt
            .with_year(Self::clock_year(year))
            .expect("equivalent Gregorian year");
        Self {
            year,
            representative,
        }
    }

    pub fn naive(self) -> Option<NaiveDateTime> {
        self.representative.with_year(self.year.try_into().ok()?)
    }

    pub fn unix_seconds(self) -> i128 {
        let cycles = (i128::from(self.year) - i128::from(self.representative.year())) / 400;
        cycles * 146097 * 86400 + i128::from(self.representative.and_utc().timestamp())
    }

    pub fn unix_nanos(self) -> i128 {
        self.unix_seconds() * 1_000_000_000
            + i128::from(self.representative.and_utc().timestamp_subsec_nanos())
    }

    /// Apply an elapsed duration on the Gregorian time line, including
    /// recurrences spanning more than chrono's range.
    pub fn checked_add_nanos(self, delta: i128) -> Option<Self> {
        const DAY: i128 = 86_400_000_000_000;
        let nanos = self.unix_nanos().checked_add(delta)?;
        let day = nanos.div_euclid(DAY).checked_add(2440588)?.try_into().ok()?;
        let date = CivilDate::from_day_number(day, false)?;
        let clock = nanos.rem_euclid(DAY);
        let time = NaiveTime::from_num_seconds_from_midnight_opt(
            (clock / 1_000_000_000) as u32,
            (clock % 1_000_000_000) as u32,
        )?;
        Self::from_fields(date, time)
    }

    pub fn civil_date(self) -> CivilDate {
        CivilDate(
            self.year as i32,
            self.representative.month(),
            self.representative.day(),
        )
    }

    /// Time#to_date preserves the Julian day across Ruby's calendar reform.
    pub fn ruby_date(self) -> CivilDate {
        let jd = self.civil_date().day_number(false);
        CivilDate::from_day_number(jd, jd < REFORM).expect("time within civil year range")
    }

    pub fn seconds_since(self, earlier: Self) -> i64 {
        ((self.unix_nanos() - earlier.unix_nanos()) / 1_000_000_000) as i64
    }

    pub fn iso_year(self) -> String {
        let sign = if self.year < 0 { "-" } else { "" };
        format!("{sign}{:04}", self.year.unsigned_abs())
    }

    pub fn utc_iso(self) -> String {
        format!("{}-{}", self.iso_year(), self.representative.format("%m-%dT%H:%M:%SZ"))
    }

    /// The PostgreSQL adapter uses one-based BC numbering. Bind as
    /// text and cast in SQL so PostgreSQL validates its own limits.
    pub fn pg_literal(self) -> String {
        let (year, era) = if self.year > 0 {
            (i128::from(self.year), "")
        } else {
            (1 - i128::from(self.year), " BC")
        };
        let fmt = if self.representative.and_utc().timestamp_subsec_micros() == 0 {
            "%m-%d %H:%M:%S"
        } else {
            "%m-%d %H:%M:%S%.6f"
        };
        format!("{year:04}-{}{era}", self.representative.format(fmt))
    }

    pub fn from_pg_text(raw: &str) -> Option<Self> {
        let (stamp, bc) = raw.strip_suffix(" BC").map_or((raw, false), |s| (s, true));
        let (day, clock) = stamp.split_once(' ')?;
        let mut date = CivilDate::from_pg_text(day)?;
        if bc {
            date.0 = 1 - date.0;
        }
        let time = NaiveTime::parse_from_str(clock, "%H:%M:%S%.f").ok()?;
        Self::from_fields(date, time)
    }

    fn from_fields(date: CivilDate, time: NaiveTime) -> Option<Self> {
        let year = date.year();
        let representative =
            NaiveDate::from_ymd_opt(Self::clock_year(year.into()), date.month(), date.day())?
                .and_time(time);
        Some(Self {
            year: year.into(),
            representative,
        })
    }

    fn from_pg_micros(micros: i64) -> Result<Self, BoxDynError> {
        const DAY: i64 = 86_400_000_000;
        let date = CivilDate::from_day_number(PG_EPOCH + micros.div_euclid(DAY), false)
            .ok_or("invalid timestamp")?;
        let us = micros.rem_euclid(DAY);
        let time = NaiveTime::from_num_seconds_from_midnight_opt(
            (us / 1_000_000) as u32,
            (us % 1_000_000) as u32 * 1000,
        )
        .ok_or("invalid timestamp")?;
        Self::from_fields(date, time).ok_or_else(|| "invalid timestamp".into())
    }
}

impl Type<Postgres> for WideTime {
    fn type_info() -> PgTypeInfo {
        <NaiveDateTime as Type<Postgres>>::type_info()
    }
}

impl Encode<'_, Postgres> for WideTime {
    fn encode_by_ref(&self, buf: &mut PgArgumentBuffer) -> Result<IsNull, BoxDynError> {
        let micros = self.unix_nanos().div_euclid(1_000) - 946_684_800_000_000;
        Encode::<Postgres>::encode(i64::try_from(micros)?, buf)
    }
}

impl Decode<'_, Postgres> for WideTime {
    fn decode(value: PgValueRef<'_>) -> Result<Self, BoxDynError> {
        match value.format() {
            PgValueFormat::Binary => Self::from_pg_micros(Decode::<Postgres>::decode(value)?),
            PgValueFormat::Text => {
                Self::from_pg_text(value.as_str()?).ok_or_else(|| "invalid timestamp".into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postgres_timestamp_preserves_microseconds_and_era() {
        assert_eq!(
            WideTime::from_pg_micros(-1).unwrap().pg_literal(),
            "1999-12-31 23:59:59.999999"
        );
        let micros = |date: CivilDate| (date.day_number(false) - PG_EPOCH) * 86_400_000_000;
        let bce = WideTime::from_pg_micros(micros(CivilDate(-1, 1, 1))).unwrap();
        assert_eq!(bce.pg_literal(), "0002-01-01 00:00:00 BC");
        assert_eq!(bce.utc_iso(), "-0001-01-01T00:00:00Z");
        let last =
            WideTime::from_pg_micros(micros(CivilDate(294276, 12, 31)) + 86_399_999_999).unwrap();
        for time in [bce, last] {
            assert_eq!(WideTime::from_pg_text(&time.pg_literal()), Some(time));
        }
        assert_eq!(last.pg_literal(), "294276-12-31 23:59:59.999999");
    }

    #[test]
    fn civil_arithmetic_and_postgres_use_different_calendars() {
        let last = CivilDate(1582, 10, 4);
        let next = last.shift(1).unwrap();
        assert_eq!(next, CivilDate(1582, 10, 15));
        assert_eq!(last.weekday(), Weekday::Thu);
        assert_eq!(next.day_number(false) - last.day_number(false), 11);
        assert_eq!(
            CivilDate(1500, 3, 1).shift(-1),
            Some(CivilDate(1500, 2, 29))
        );
        assert_eq!(
            CivilDate(0, 1, 1).shift(-1).unwrap().to_string(),
            "-0001-12-31"
        );
        for date in [
            CivilDate(-4713, 11, 24),
            CivilDate(0, 2, 29),
            last,
            next,
            CivilDate(5874897, 12, 31),
        ] {
            assert_eq!(
                CivilDate::from_day_number(date.day_number(false), false),
                Some(date)
            );
            assert_eq!(date.shift(0), Some(date));
        }
    }
}
