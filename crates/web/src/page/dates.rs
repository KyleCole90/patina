//! Date presenters on HTML pages use Time.zone for the text and, where
//! requested, the course zone for a second line of the tooltip. API
//! timestamps and HTML input values remain in UTC.
use std::cell::RefCell;

use chrono::NaiveDateTime;
use crate::api::Fallback;
use crate::routes::calendar::tz::CalTz;
use super::Shell;

#[derive(Default)]
pub(super) struct Dates {
    viewer: Option<CalTz>,
    course: Option<CalTz>,
    locale: String,
}

tokio::task_local! {
    pub(super) static DATES: RefCell<Dates>;
}

pub(crate) fn configure(shell: &Shell, course: Option<&str>) -> Result<(), Fallback> {
    let dates = Dates {
        viewer: Some(shell.zone()?),
        course: course.map(|name| CalTz::resolve(Some(name))).transpose()?,
        locale: shell.locale.clone(),
    };
    let _ = DATES.try_with(|d| *d.borrow_mut() = dates);
    Ok(())
}

pub(crate) fn local(dt: NaiveDateTime) -> NaiveDateTime {
    DATES.try_with(|d| d.borrow().viewer.as_ref().map_or(dt, |z| z.utc_to_local(dt))).unwrap_or(dt)
}

pub(crate) fn with_lock_zone<T>(f: impl FnOnce() -> T) -> T {
    let zone = DATES.try_with(|d| d.borrow().viewer.clone()).ok().flatten();
    match zone {
        Some(zone) => canvas_serializers::locked_for::in_zone(crate::time_parse::to_local(&zone), f),
        None => f(),
    }
}

fn locale() -> String {
    DATES.try_with(|d| d.borrow().locale.clone()).ok().filter(|l| !l.is_empty()).unwrap_or_else(|| "en".into())
}

pub(crate) fn date(dt: NaiveDateTime, now: NaiveDateTime) -> String {
    crate::i18n::date_string(&locale(), local(dt), local(now))
}

pub(crate) fn event(dt: NaiveDateTime, now: NaiveDateTime) -> String {
    crate::i18n::datetime_string_event(&locale(), local(dt), local(now))
}

pub(crate) fn due(dt: NaiveDateTime, now: NaiveDateTime) -> String {
    let l = locale();
    let time = crate::i18n::time_string(&l, local(dt));
    crate::i18n::t(&l, "time.due_date", "%{date} by %{time}", &[("date", &date(dt, now)), ("time", &time)])
}

/// `context_sensitive_datetime_title`. Both labels are escaped before
/// appending Rails' safe line break.
pub(crate) fn title(dt: NaiveDateTime, now: NaiveDateTime) -> String {
    let l = locale();
    let local = event(dt, now);
    if let Some(zone) = DATES.try_with(|d| d.borrow().course.clone()).ok().flatten() {
        let course = crate::i18n::datetime_string_event(&l, zone.utc_to_local(dt), zone.utc_to_local(now));
        if local != course {
            let here = crate::i18n::t(&l, "helpers.local", "Local", &[]);
            let there = crate::i18n::t(&l, "helpers.course", "Course", &[]);
            let escape = crate::redirect::html_escape;
            return format!("{}<br>{}", escape(&format!("{here}: {local}")), escape(&format!("{there}: {course}")));
        }
    }
    local
}
