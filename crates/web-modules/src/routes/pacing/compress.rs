//! Pure date-calculation and hard-end-date compression algorithms for Course
//! Pacing (`lib/course_paces_date_helpers.rb`,
//! `lib/course_pace_due_dates_calculator.rb`,
//! `lib/course_pace_hard_end_date_compressor.rb`).

use std::collections::HashMap;

use canvas_db::civil_date::CivilDate;
use chrono::Weekday;

use crate::api::Fallback;

const ROUNDING_BREAKPOINT: f64 = 0.75;

/// Calendar configuration for `CoursePacesDateHelpers`.
#[derive(Clone, Debug)]
pub struct DateConfig {
    /// Enabled days of week.
    pub work_days: [bool; 7], // indexed by Weekday::num_days_from_sunday() (0=Sun..6=Sat)
    /// Disjoint, sorted, merged inclusive blackout/holiday ranges `[start, end]`.
    pub holidays: Vec<(CivilDate, CivilDate)>,
}

impl DateConfig {
    /// `CoursePacesDateHelpers.business_time_config`.
    pub fn build(
        skip_selected_days_enabled: bool,
        selected_days_to_skip: &[String],
        exclude_weekends: bool,
        blackout_ranges: &[(CivilDate, CivilDate)],
    ) -> Result<DateConfig, Fallback> {
        let mut work_days = [true; 7];
        if skip_selected_days_enabled {
            for day in selected_days_to_skip {
                match day.to_ascii_lowercase().as_str() {
                    "sun" => work_days[0] = false,
                    "mon" => work_days[1] = false,
                    "tue" => work_days[2] = false,
                    "wed" => work_days[3] = false,
                    "thu" => work_days[4] = false,
                    "fri" => work_days[5] = false,
                    "sat" => work_days[6] = false,
                    _ => {}
                }
            }
        } else if exclude_weekends {
            work_days[0] = false; // sun
            work_days[6] = false; // sat
        }
        let mut spans: Vec<(CivilDate, CivilDate)> = blackout_ranges
            .iter()
            .copied()
            .filter(|&(start, end)| end >= start)
            .collect();
        spans.sort_unstable();
        let mut holidays: Vec<(CivilDate, CivilDate)> = Vec::with_capacity(spans.len());
        for (start, end) in spans {
            if let Some(last) = holidays.last_mut() {
                if last.1.shift(1).is_none_or(|next| start <= next) {
                    if end > last.1 {
                        last.1 = end;
                    }
                    continue;
                }
            }
            holidays.push((start, end));
        }
        Ok(DateConfig { work_days, holidays })
    }

    fn work_days_per_week(&self) -> i64 {
        self.work_days.iter().filter(|&&d| d).count() as i64
    }

    fn holiday_containing(&self, date: CivilDate) -> Option<(CivilDate, CivilDate)> {
        let idx = self.holidays.partition_point(|&(s, _)| s <= date);
        if idx > 0 {
            let span = self.holidays[idx - 1];
            if date <= span.1 {
                return Some(span);
            }
        }
        None
    }

    fn next_holiday_start(&self, date: CivilDate) -> Option<CivilDate> {
        let idx = self.holidays.partition_point(|&(s, _)| s <= date);
        self.holidays.get(idx).map(|&(s, _)| s)
    }

    fn prev_holiday_end(&self, date: CivilDate) -> Option<CivilDate> {
        let idx = self.holidays.partition_point(|&(_, e)| e < date);
        if idx > 0 { Some(self.holidays[idx - 1].1) } else { None }
    }

    pub fn is_enabled(&self, date: CivilDate) -> bool {
        let idx = date.weekday().num_days_from_sunday() as usize;
        self.work_days[idx] && self.holiday_containing(date).is_none()
    }

    pub fn first_enabled_day(&self, mut date: CivilDate) -> Result<CivilDate, Fallback> {
        if self.work_days_per_week() == 0 {
            return Err(Fallback::raised("RangeError", "no enabled weekday in work_week".to_string()));
        }
        loop {
            if let Some((_, end)) = self.holiday_containing(date) {
                date = end.shift(1).ok_or_else(|| Fallback::raised("RangeError", "date overflow".to_string()))?;
                continue;
            }
            if self.is_enabled(date) {
                return Ok(date);
            }
            date = date.shift(1).ok_or_else(|| Fallback::raised("RangeError", "date overflow".to_string()))?;
        }
    }

    pub fn previous_enabled_day(&self, mut date: CivilDate) -> Result<CivilDate, Fallback> {
        if self.work_days_per_week() == 0 {
            return Err(Fallback::raised("RangeError", "no enabled weekday in work_week".to_string()));
        }
        loop {
            if let Some((start, _)) = self.holiday_containing(date) {
                date = start.shift(-1).ok_or_else(|| Fallback::raised("RangeError", "date underflow".to_string()))?;
                continue;
            }
            if self.is_enabled(date) {
                return Ok(date);
            }
            date = date.shift(-1).ok_or_else(|| Fallback::raised("RangeError", "date underflow".to_string()))?;
        }
    }

    /// `duration.business_days.after(start_date)` on a `Date` or midnight UTC `Time`.
    pub fn add_days(&self, mut date: CivilDate, duration: i32) -> Result<CivilDate, Fallback> {
        let per_week = self.work_days_per_week();
        if per_week == 0 {
            return Err(Fallback::raised("RangeError", "no enabled weekday in work_week".to_string()));
        }
        if duration >= 0 {
            let mut days = i64::from(duration);
            loop {
                if let Some((_, end)) = self.holiday_containing(date) {
                    date = end.shift(1).ok_or_else(|| Fallback::raised("RangeError", "date overflow".to_string()))?;
                    continue;
                }
                if days <= 0 {
                    if self.is_enabled(date) {
                        return Ok(date);
                    }
                    date = date.shift(1).ok_or_else(|| Fallback::raised("RangeError", "date overflow".to_string()))?;
                    continue;
                }
                // Skip whole holiday-free weeks in O(1) when many days remain
                if days >= per_week {
                    let gap_days = match self.next_holiday_start(date) {
                        Some(h_start) => h_start - date,
                        None => CivilDate::MAX - date,
                    };
                    let weeks = (days / per_week).min(gap_days / 7);
                    if weeks > 0 {
                        let jump = weeks * 7;
                        date = date.shift(jump).ok_or_else(|| Fallback::raised("RangeError", "date overflow".to_string()))?;
                        days -= weeks * per_week;
                        continue;
                    }
                }
                if self.is_enabled(date) {
                    days -= 1;
                }
                date = date.shift(1).ok_or_else(|| Fallback::raised("RangeError", "date overflow".to_string()))?;
            }
        } else {
            let mut days = -i64::from(duration);
            loop {
                if let Some((start, _)) = self.holiday_containing(date) {
                    date = start.shift(-1).ok_or_else(|| Fallback::raised("RangeError", "date underflow".to_string()))?;
                    continue;
                }
                if days <= 0 {
                    if self.is_enabled(date) {
                        return Ok(date);
                    }
                    date = date.shift(-1).ok_or_else(|| Fallback::raised("RangeError", "date underflow".to_string()))?;
                    continue;
                }
                if days >= per_week {
                    let gap_days = match self.prev_holiday_end(date) {
                        Some(h_end) => (date - h_end) - 1,
                        None => date - CivilDate::MIN,
                    };
                    let weeks = (days / per_week).min(gap_days.max(0) / 7);
                    if weeks > 0 {
                        let jump = weeks * 7;
                        date = date.shift(-jump).ok_or_else(|| Fallback::raised("RangeError", "date underflow".to_string()))?;
                        days -= weeks * per_week;
                        continue;
                    }
                }
                if self.is_enabled(date) {
                    days -= 1;
                }
                date = date.shift(-1).ok_or_else(|| Fallback::raised("RangeError", "date underflow".to_string()))?;
            }
        }
    }

    /// `start_date.business_days_until(end_date, inclusive_end)`.
    pub fn days_between(&self, start: CivilDate, end: CivilDate, inclusive_end: bool) -> i64 {
        let last = if inclusive_end {
            end
        } else {
            match end.shift(-1) {
                Some(d) => d,
                None => return 0,
            }
        };
        if last < start {
            return 0;
        }
        let per_week = self.work_days_per_week();
        if per_week == 0 {
            return 0;
        }
        // Count enabled weekdays in `[start, last]`, then subtract enabled weekdays inside holiday intersections.
        let count_weekdays = |a: CivilDate, b: CivilDate| -> i64 {
            if b < a {
                return 0;
            }
            let total = (b - a) + 1;
            let full_weeks = total / 7;
            let rem = total % 7;
            let mut n = full_weeks * per_week;
            let start_wd = a.weekday().num_days_from_sunday() as usize;
            for i in 0..rem as usize {
                if self.work_days[(start_wd + i) % 7] {
                    n += 1;
                }
            }
            n
        };
        let mut count = count_weekdays(start, last);
        let first_idx = self.holidays.partition_point(|&(_, e)| e < start);
        for &(hs, he) in &self.holidays[first_idx..] {
            if hs > last {
                break;
            }
            count -= count_weekdays(hs.max(start), he.min(last));
        }
        count
    }
}

/// One item fed to `CoursePaceHardEndDateCompressor` and `CoursePaceDueDatesCalculator`.
#[derive(Clone, Debug)]
pub struct CompressItem {
    pub id: Option<i64>,
    pub module_item_id: i64,
    pub duration: i32,
    pub module_position: i32,
    pub item_position: i32,
}

impl CompressItem {
    fn key(&self, persisted: bool) -> i64 {
        if persisted {
            self.id.unwrap_or(self.module_item_id)
        } else {
            self.module_item_id
        }
    }
}

/// `CoursePaceDueDatesCalculator#get_due_dates` (returning `(key, date)` in item order).
pub fn get_due_dates(
    cfg: &DateConfig,
    items: &[CompressItem],
    persisted: bool,
    start_date: CivilDate,
) -> Result<Vec<(i64, CivilDate)>, Fallback> {
    let mut cur = if cfg.is_enabled(start_date) {
        start_date
    } else {
        cfg.first_enabled_day(start_date)?
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let due = cfg.add_days(cur, item.duration)?;
        out.push((item.key(persisted), due));
        cur = due;
    }
    Ok(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dir {
    None,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug)]
struct PaceDuration {
    duration: i64,
    dir: Dir,
    remainder: f64,
}

impl PaceDuration {
    fn increment(&mut self) {
        self.duration += 1;
        self.dir = Dir::Up;
    }

    fn decrement(&mut self) {
        self.duration -= 1;
        self.dir = Dir::Down;
    }
}

fn round_durations(durations: &[f64], plan_length: i64) -> Vec<PaceDuration> {
    let mut rounded: Vec<PaceDuration> = durations
        .iter()
        .map(|&d| {
            if d == 0.0 {
                return PaceDuration { duration: 0, dir: Dir::None, remainder: 0.0 };
            }
            let rem = d - d.floor();
            if rem >= ROUNDING_BREAKPOINT {
                PaceDuration { duration: d.ceil() as i64, dir: Dir::Up, remainder: rem }
            } else {
                PaceDuration { duration: d.floor() as i64, dir: Dir::Down, remainder: rem }
            }
        })
        .collect();

    let mut zero_start: Option<usize> = None;
    let mut zero_rem_sum = 0.0f64;
    for i in 0..rounded.len() {
        if rounded[i].duration == 0 {
            if zero_start.is_none() {
                zero_start = Some(i);
            }
            zero_rem_sum += rounded[i].remainder;
            if zero_rem_sum >= ROUNDING_BREAKPOINT {
                if let Some(start) = zero_start {
                    rounded[start].duration = 1;
                }
                zero_start = None;
                zero_rem_sum = 0.0;
            }
        } else {
            zero_start = None;
            zero_rem_sum = 0.0;
        }
    }

    let mut new_plan_length: i64 = rounded.iter().map(|d| d.duration).sum();
    if new_plan_length != plan_length {
        for d in rounded.iter_mut().rev() {
            if d.dir == Dir::Down && new_plan_length < plan_length {
                d.increment();
                new_plan_length += 1;
            } else if d.dir == Dir::Up && new_plan_length > plan_length {
                d.decrement();
                new_plan_length -= 1;
            }
        }
    }
    rounded
}

fn shift_durations_down(mut durations: Vec<PaceDuration>, mut days_over: i64) -> Vec<PaceDuration> {
    for d in durations.iter_mut().rev() {
        while d.duration > 0 && days_over > 0 {
            d.decrement();
            days_over -= 1;
        }
    }
    durations
}

/// `CoursePaceHardEndDateCompressor.compress` (for `compress_items_after: nil, save: false`).
pub fn compress(
    cfg: &DateConfig,
    mut items: Vec<CompressItem>,
    persisted: bool,
    start_date: CivilDate,
    end_date: Option<CivilDate>,
) -> Result<Vec<CompressItem>, Fallback> {
    if items.is_empty() {
        return Ok(items);
    }
    items.sort_by_key(|i| (i.module_position, i.item_position));

    let start_date_of_item_group = if cfg.is_enabled(start_date) {
        start_date
    } else {
        cfg.first_enabled_day(start_date)?
    };
    let end_date = match end_date {
        None => return Ok(items),
        Some(e) if cfg.is_enabled(e) => e,
        Some(e) => cfg.previous_enabled_day(e)?,
    };

    let due_dates = get_due_dates(cfg, &items, persisted, start_date_of_item_group)?;
    let due_map: HashMap<i64, CivilDate> = due_dates.into_iter().collect();
    let last_key = items.last().expect("non-empty").key(persisted);
    let final_item_due_date = due_map[&last_key];

    if final_item_due_date < end_date {
        return Ok(items);
    }

    let actual_plan_length = cfg.days_between(start_date_of_item_group, end_date, true);
    let plan_length_with_items = cfg.days_between(
        start_date_of_item_group,
        start_date_of_item_group.max(final_item_due_date),
        true,
    );
    let compression_percentage = if plan_length_with_items == 0 {
        0.0
    } else {
        actual_plan_length as f64 / plan_length_with_items as f64
    };
    let unrounded: Vec<f64> = items.iter().map(|i| i.duration as f64 * compression_percentage).collect();
    let rounded = round_durations(&unrounded, actual_plan_length);
    for (item, d) in items.iter_mut().zip(&rounded) {
        item.duration = d.duration as i32;
    }

    let new_due_dates = get_due_dates(cfg, &items, persisted, start_date_of_item_group)?;
    let new_due_map: HashMap<i64, CivilDate> = new_due_dates.into_iter().collect();
    let last_key = items.last().expect("non-empty").key(persisted);
    if new_due_map[&last_key] > end_date {
        let days_over = cfg.days_between(end_date, new_due_map[&last_key], false);
        let adjusted = shift_durations_down(rounded, days_over);
        for (item, d) in items.iter_mut().zip(&adjusted) {
            item.duration = d.duration as i32;
        }
    }
    Ok(items)
}

#[allow(dead_code)]
pub fn weekday_name(w: Weekday) -> &'static str {
    match w {
        Weekday::Sun => "sun",
        Weekday::Mon => "mon",
        Weekday::Tue => "tue",
        Weekday::Wed => "wed",
        Weekday::Thu => "thu",
        Weekday::Fri => "fri",
        Weekday::Sat => "sat",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> CivilDate {
        CivilDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn skips_blackouts_across_the_reform_and_counts_julian_leap_days() {
        let cfg = DateConfig::build(false, &[], false, &[(d(1582, 10, 15), d(1582, 10, 16))]).unwrap();
        assert_eq!(cfg.add_days(d(1582, 10, 4), 1).unwrap(), d(1582, 10, 17));
        assert_eq!(cfg.add_days(d(1500, 2, 28), 1).unwrap(), d(1500, 2, 29));
        assert_eq!(cfg.add_days(d(262142, 12, 31), 1).unwrap(), d(262143, 1, 1));
    }

    #[test]
    fn compresses_to_match_rails_example() {
        // UTC: start 2026-05-04 (Mon), end 2026-05-10 (Sun -> prev enabled Fri 2026-05-08),
        // exclude_weekends: true, items durations 15 and 5 -> rounded [3, 2] -> shifted down 1 to [3, 1]
        // -> due 2026-05-07 (Thu) and 2026-05-08 (Fri).
        let cfg = DateConfig::build(false, &[], true, &[]).unwrap();
        let items = vec![
            CompressItem { id: None, module_item_id: 4113, duration: 15, module_position: 1, item_position: 1 },
            CompressItem { id: None, module_item_id: 4114, duration: 5, module_position: 1, item_position: 2 },
        ];
        let compressed = compress(&cfg, items, false, d(2026, 5, 4), Some(d(2026, 5, 10))).unwrap();
        let dates = get_due_dates(&cfg, &compressed, false, d(2026, 5, 4)).unwrap();
        assert_eq!(dates, vec![(4113, d(2026, 5, 7)), (4114, d(2026, 5, 8))]);
    }
}
