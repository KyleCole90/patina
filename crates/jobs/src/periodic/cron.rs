//! Five-field Canvas schedules. Invalid operator overrides must fail the
//! audit, never panic the worker or trap it in an unbounded search.
use canvas_core::yaml::Value;
use chrono::{Datelike, NaiveDateTime, TimeDelta, Timelike};
use std::collections::HashMap;

#[derive(Debug)]
pub(super) struct Cron {
    seconds: u64,
    minutes: u64,
    hours: u64,
    days: u64,
    months: u64,
    weekdays: u64,
    either_day: bool,
}

fn mask(field: &str, min: u32, max: u32, names: &[&str]) -> Option<u64> {
    let number = |s: &str| {
        let n = s.parse::<u32>().ok().or_else(|| {
            names
                .iter()
                .position(|v| v.eq_ignore_ascii_case(s))
                .map(|i| i as u32 + min)
        })?;
        (min..=max).contains(&n).then_some(n)
    };
    let mut bits = 0;
    for item in field.split(',') {
        let (range, step) = item.split_once('/').unwrap_or((item, "1"));
        let step = step.parse::<usize>().ok().filter(|v| *v > 0)?;
        let (start, stop) = if range == "*" {
            (min, max)
        } else if let Some((a, b)) = range.split_once('-') {
            (number(a)?, number(b)?)
        } else {
            let n = number(range)?;
            (n, if item.contains('/') { max } else { n })
        };
        for n in (start..=stop).step_by(step) {
            bits |= 1 << n;
        }
    }
    (bits != 0).then_some(bits)
}

impl Cron {
    pub(super) fn parse(line: &str) -> Option<Self> {
        let line = match line.trim() {
            "@hourly" => "0 * * * *",
            "@daily" | "@midnight" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            "@yearly" | "@annually" => "0 0 1 1 *",
            line => line,
        };
        let fields: Vec<_> = line.split_whitespace().collect();
        let (second, minute, hour, day, month, weekday) = match fields.as_slice() {
            [minute, hour, day, month, weekday] => ("0", *minute, *hour, *day, *month, *weekday),
            [second, minute, hour, day, month, weekday] => (*second, *minute, *hour, *day, *month, *weekday),
            _ => return None,
        };
        let weekdays = mask(weekday, 0, 7, &["sun", "mon", "tue", "wed", "thu", "fri", "sat"])?;
        let cron = Self {
            seconds: mask(second, 0, 59, &[])?,
            minutes: mask(minute, 0, 59, &[])?,
            hours: mask(hour, 0, 23, &[])?,
            days: mask(day, 1, 31, &[])?,
            months: mask(
                month,
                1,
                12,
                &[
                    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
                ],
            )?,
            weekdays: weekdays | ((weekdays >> 7) & 1),
            either_day: day != "*" && weekday != "*",
        };
        let lengths = [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
        lengths
            .iter()
            .enumerate()
            .any(|(i, len)| cron.months & (2 << i) != 0 && cron.days.trailing_zeros() <= *len)
            .then_some(cron)
    }

    pub(super) fn next(&self, now: NaiveDateTime) -> Option<NaiveDateTime> {
        let mut t = if self.seconds == 1 {
            now.with_second(0)?
                .with_nanosecond(0)?
                .checked_add_signed(TimeDelta::minutes(1))?
        } else {
            now.with_nanosecond(0)?
                .checked_add_signed(TimeDelta::seconds(1))?
        };
        // February 29 can be eight years apart across a century.
        while t.year() - now.year() <= 8 {
            let dom = self.days & (1 << t.day()) != 0;
            let dow = self.weekdays & (1 << t.weekday().num_days_from_sunday()) != 0;
            let day_matches = if self.either_day { dom || dow } else { dom && dow };
            if !day_matches || self.months & (1 << t.month()) == 0 {
                t = t.date().succ_opt()?.and_hms_opt(0, 0, 0)?;
            } else if self.hours & (1 << t.hour()) == 0 {
                t = t.with_minute(0)?.with_second(0)?.checked_add_signed(TimeDelta::hours(1))?;
            } else if self.minutes & (1 << t.minute()) == 0 {
                t = t.with_second(0)?.checked_add_signed(TimeDelta::minutes(1))?;
            } else if self.seconds & (1 << t.second()) == 0 {
                t = t.checked_add_signed(TimeDelta::seconds(1))?;
            } else {
                return Some(t);
            }
        }
        None
    }
}

pub(super) fn overrides(local: bool) -> Result<HashMap<String, Cron>, sqlx::Error> {
    let path = std::path::PathBuf::from(std::env::var_os("CANVAS_ROOT").unwrap_or_else(|| ".".into()))
        .join("config/periodic_jobs.yml");
    let config = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(e) => return Err(e.into()),
    };
    let env = std::env::var("RAILS_ENV").unwrap_or_else(|_| if local { "test".into() } else { "production".into() });
    parse_overrides(&config, &env).map_err(|message| sqlx::Error::Configuration(message.into()))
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
        for line in ["*/0 * * * *", "0 0 31 2 *", "0 0 0 * *", "0 25 * * *", "bad"] {
            assert!(parse_overrides(&format!("test:\n  MyJob: '{line}'"), "test").is_err());
        }
    }

    #[test]
    fn matches_fugit_for_named_days_steps_and_leap_years() {
        let now = "2027-03-15T12:00:00".parse().unwrap();
        for (line, expected) in [
            ("0 7 1 * MON", "2027-03-22T07:00:00"),
            ("17,31 4-18/2 * * 1-5", "2027-03-15T12:17:00"),
            ("0/15 * * * *", "2027-03-15T12:15:00"),
            ("0 0 29 feb *", "2028-02-29T00:00:00"),
            ("0 0 * * 7", "2027-03-21T00:00:00"),
            ("0 0 * * SAT,SUN", "2027-03-20T00:00:00"),
            ("@daily", "2027-03-16T00:00:00"),
            ("30 * * * * *", "2027-03-15T12:00:30"),
            ("*/15 * * * * *", "2027-03-15T12:00:15"),
            ("5 0 13 * * *", "2027-03-15T13:00:05"),
        ] {
            let config = format!("test:\n  MyJob: '{line}'\nproduction:\n  MyJob: '0 6 * * *'");
            let overrides = parse_overrides(&config, "test").unwrap();
            assert_eq!(overrides["MyJob"].next(now), Some(expected.parse().unwrap()));
        }
    }
}
