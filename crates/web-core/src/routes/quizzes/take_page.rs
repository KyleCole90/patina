//! The part of `routes::quizzes::take_page` other areas use; the rest is in
//! rust/crates/web-quizzes/src/routes/quizzes/take_page.rs.

use chrono::NaiveDateTime;

pub fn take_yaml_time(dt: NaiveDateTime) -> canvas_core::yaml::Value {
    use chrono::{Datelike, Timelike};
    canvas_core::yaml::Value::Time(canvas_core::yaml::Time {
        year: dt.year(),
        month: dt.month() as u8,
        day: dt.day() as u8,
        hour: dt.hour() as u8,
        min: dt.minute() as u8,
        sec: dt.second() as u8,
        nsec: dt.nanosecond(),
        utc: true,
        utc_offset: 0,
    })
}
