//! `Api::V1::Locked#locked_json`, `LockedFor#locked_for?`, and
//! `Canvas::LockExplanation#lock_explanation`.

use std::cell::RefCell;

use canvas_db::civil_date::WideTime;
use chrono::{Datelike, NaiveDateTime, Timelike};
use serde_json::{Map, Value};

use crate::{ProjectionError, opt, time};

/// A UTC time to its wall time in `Time.zone`.
pub type ToLocal = Box<dyn Fn(NaiveDateTime) -> NaiveDateTime>;

thread_local! {
    static TO_LOCAL: RefCell<Option<ToLocal>> = const { RefCell::new(None) };
}

/// Runs `f` (synchronous, so it stays on this thread) with lock explanations
/// printed in `Time.zone`, given as `to_local`. Outside it they print UTC.
pub fn in_zone<R>(to_local: ToLocal, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<ToLocal>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TO_LOCAL.with(|z| *z.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(TO_LOCAL.with(|z| z.borrow_mut().replace(to_local)));
    f()
}

/// Whether an [`in_zone`] scope is active.
pub fn zone_given() -> bool {
    TO_LOCAL.with(|z| z.borrow().is_some())
}

/// `t` in the [`in_zone`] zone (UTC outside one).
pub fn local(t: NaiveDateTime) -> NaiveDateTime {
    TO_LOCAL.with(|z| z.borrow().as_ref().map_or(t, |f| f(t)))
}

#[derive(Clone, Debug)]
pub struct ContextModuleLock {
    pub id: i64,
    pub name: Option<String>,
    pub context_type: String,
    pub context_id: i64,
    pub workflow_state: String,
    pub unlock_at: Option<WideTime>,
}

/// The Ruby hash `LockedFor#locked_for?` returns when an object is locked.
#[derive(Clone, Debug)]
pub struct LockInfo {
    pub asset_string: String,
    pub unlock_at: Option<WideTime>,
    pub lock_at: Option<WideTime>,
    pub can_view: Option<bool>,
    pub context_module: Option<ContextModuleLock>,
    pub manually_locked: Option<bool>,
    pub missing_permission: Option<String>,
}

impl LockInfo {
    /// Serializes `LockInfo` in Ruby's key insertion order.
    pub fn to_json(&self) -> Map<String, Value> {
        let mut m = Map::new();
        if let Some(u) = self.unlock_at {
            m.insert("unlock_at".into(), u.utc_iso().into());
        }
        if let Some(l) = self.lock_at {
            m.insert("lock_at".into(), l.utc_iso().into());
        }
        if let Some(cv) = self.can_view {
            m.insert("can_view".into(), cv.into());
        }
        if let Some(ml) = self.manually_locked {
            m.insert("manually_locked".into(), ml.into());
        }
        if let Some(mp) = &self.missing_permission {
            m.insert("missing_permission".into(), Value::String(mp.clone()));
        }
        m.insert("asset_string".into(), Value::String(self.asset_string.clone()));
        if let Some(cm) = &self.context_module {
            let mut cm_map = Map::new();
            cm_map.insert("id".into(), cm.id.into());
            cm_map.insert("name".into(), opt(cm.name.clone()));
            cm_map.insert("context_type".into(), cm.context_type.clone().into());
            cm_map.insert("context_id".into(), cm.context_id.into());
            cm_map.insert("workflow_state".into(), cm.workflow_state.clone().into());
            cm_map.insert("unlock_at".into(), time(cm.unlock_at));
            m.insert("context_module".into(), Value::Object(cm_map));
        }
        m
    }

    pub fn can_view_description(&self) -> bool {
        self.can_view == Some(true) && self.context_module.is_none()
    }
}

/// `Api::V1::Locked#locked_json(hash, object, user, type)`.
pub fn locked_json(
    hash: &mut Map<String, Value>,
    lock_info: Option<&LockInfo>,
    item_type: &str,
    course_id: Option<i64>,
    origin: &str,
    now: NaiveDateTime,
) -> Result<(), ProjectionError> {
    insert_lock_fields(hash, lock_info, item_type, course_id, origin, now);
    Ok(())
}

/// Infallible form for serializers that also implement LockedSerializer.
pub fn insert_lock_fields(
    hash: &mut Map<String, Value>,
    lock_info: Option<&LockInfo>,
    item_type: &str,
    course_id: Option<i64>,
    origin: &str,
    now: NaiveDateTime,
) {
    hash.insert("locked_for_user".into(), lock_info.is_some().into());
    if let Some(info) = lock_info {
        hash.insert("lock_info".into(), Value::Object(info.to_json()));
        let explanation = explanation(info, item_type, course_id, origin, now);
        hash.insert("lock_explanation".into(), Value::String(explanation));
    }
}

/// The same prerequisites lookup is used by the API and localized item page.
pub fn append_prerequisites(
    html: &mut String,
    origin: &str,
    cid: i64,
    module_id: i64,
    asset: &str,
    translate: impl FnOnce(&str) -> String,
) {
    let modules_url = format!("{origin}/courses/{cid}/modules#module_{module_id}");
    let prereq_path = format!("/courses/{cid}/modules/{module_id}/prerequisites/{asset}");
    html.push_str("<br><div class=\"spinner\"></div>");
    html.push_str(&translate(&format!(
        "<a style='display: none;' class='module_prerequisites_fallback' href='{modules_url}'>\\1</a>"
    )));
    html.push_str(&format!(
        "<a x-canvaslms-trusted-url=\"{prereq_path}\" style=\"display: none;\" id=\"module_prerequisites_lookup_link\">&nbsp;</a>"
    ));
}

/// `Canvas::LockExplanation#lock_explanation` in English, its times in the
/// [`in_zone`] zone.
pub fn lock_explanation(
    info: &LockInfo,
    item_type: &str,
    course_id: Option<i64>,
    origin: &str,
    now: NaiveDateTime,
) -> Result<String, ProjectionError> {
    Ok(explanation(info, item_type, course_id, origin, now))
}

fn explanation(
    info: &LockInfo,
    item_type: &str,
    course_id: Option<i64>,
    origin: &str,
    now: NaiveDateTime,
) -> String {
    if let Some(lock_at) = info.lock_at {
        let at = wide_datetime_string_event(lock_at, now);
        return match item_type {
            "quiz" => format!("This quiz was locked {at}."),
            "assignment" => format!("This assignment was locked {at}."),
            "topic" => format!("This topic was locked {at}."),
            "file" => format!("This file was locked {at}."),
            "page" => format!("This page was locked {at}."),
            _ => format!("This content was locked {at}."),
        };
    }
    if let Some(unlock_at) = info.unlock_at {
        let date = wide_datetime_string_event(unlock_at, now);
        return match item_type {
            "quiz" => format!("This quiz is locked until {date}."),
            "assignment" => format!("This assignment is locked until {date}."),
            "topic" => format!("This topic is locked until {date}."),
            "file" => format!("This file is locked until {date}."),
            "page" => format!("This page is locked until {date}."),
            _ => format!("This content is locked until {date}."),
        };
    }
    if let Some(cm) = &info.context_module {
        let name = cm.name.as_deref().unwrap_or("");
        let mut html = if cm.workflow_state == "unpublished" {
            match item_type {
                "quiz" => "This quiz is part of an unpublished module and is not available yet.".to_string(),
                "assignment" => "This assignment is part of an unpublished module and is not available yet.".to_string(),
                "topic" => "This topic is part of an unpublished module and is not available yet.".to_string(),
                "file" => "This file is part of an unpublished module and is not available yet.".to_string(),
                "page" => "This page is part of an unpublished module and is not available yet.".to_string(),
                _ => "This content is part of an unpublished module and is not available yet.".to_string(),
            }
        } else if let Some(u) = cm.unlock_at.filter(|u| *u > now.into()) {
            let unlock_time = wide_datetime_string_event(u, now);
            let esc_name = html_escape(name);
            match item_type {
                "quiz" => format!("This quiz is part of the module <b>{esc_name}</b>, which is locked until {unlock_time}."),
                "assignment" => format!("This assignment is part of the module <b>{esc_name}</b>, which is locked until {unlock_time}."),
                "topic" => format!("This topic is part of the module <b>{esc_name}</b>, which is locked until {unlock_time}."),
                "file" => format!("This file is part of the module <b>{esc_name}</b>, which is locked until {unlock_time}."),
                "page" => format!("This page is part of the module <b>{esc_name}</b>, which is locked until {unlock_time}."),
                _ => format!("This content is part of the module <b>{esc_name}</b>, which is locked until {unlock_time}."),
            }
        } else {
            let esc_name = html_escape(name);
            match item_type {
                "quiz" => format!("This quiz is part of the module <b>{esc_name}</b> and hasn&#39;t been unlocked yet."),
                "assignment" => format!("This assignment is part of the module <b>{esc_name}</b> and hasn&#39;t been unlocked yet."),
                "topic" => format!("This topic is part of the module <b>{esc_name}</b> and hasn&#39;t been unlocked yet."),
                "file" => format!("This file is part of the module <b>{esc_name}</b> and hasn&#39;t been unlocked yet."),
                "page" => format!("This page is part of the module <b>{esc_name}</b> and hasn&#39;t been unlocked yet."),
                _ => format!("This content is part of the module <b>{esc_name}</b> and hasn&#39;t been unlocked yet."),
            }
        };
        if let Some(cid) = course_id {
            if cm.workflow_state != "unpublished" {
                append_prerequisites(&mut html, origin, cid, cm.id, &info.asset_string, |wrapper| {
                    wrapper.replace(
                        "\\1",
                        "Visit the course modules page for information on how to unlock this content.",
                    )
                });
            }
        }
        return html;
    }
    match item_type {
        "quiz" => "This quiz is currently locked.",
        "assignment" => "This assignment is currently locked.",
        "topic" => "This topic is closed for comments.",
        "file" => "This file is currently locked.",
        "page" => "This page is currently locked.",
        _ => "This quiz is currently locked.",
    }
    .to_string()
}

/// `TextHelper#datetime_string(dt, :event)` in English, in the [`in_zone`]
/// zone. Matches `Utils::DatetimeRangePresenter` with
/// `Utils::DatePresenter(:no_words)` and `Utils::TimePresenter`.
pub fn datetime_string_event(dt: impl Into<WideTime>, now: NaiveDateTime) -> String {
    wide_datetime_string_event(dt.into(), now)
}

fn wide_datetime_string_event(time: WideTime, now: NaiveDateTime) -> String {
    let (dt, now) = (local(time.representative), local(now));
    let year = time.with_clock(dt).year;
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mon = MONTHS[(dt.month() - 1) as usize];
    let day = dt.day();
    let date = if year == i64::from(now.year()) {
        format!("{mon} {day}")
    } else {
        format!("{mon} {day}, {year}")
    };
    let hour24 = dt.hour();
    let (hour12, ampm) = match hour24 {
        0 => (12, "am"),
        1..=11 => (hour24, "am"),
        12 => (12, "pm"),
        _ => (hour24 - 12, "pm"),
    };
    let min = dt.minute();
    let time = if min == 0 {
        format!("{hour12}{ampm}")
    } else {
        format!("{hour12}:{min:02}{ampm}")
    };
    format!("{date} at {time}")
}

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn formats_datetime_like_rails() {
        let now = NaiveDate::from_ymd_opt(2026, 11, 23).unwrap().and_hms_opt(12, 0, 0).unwrap();
        let same_year_hour = NaiveDate::from_ymd_opt(2026, 5, 4).unwrap().and_hms_opt(0, 0, 0).unwrap();
        assert_eq!(datetime_string_event(same_year_hour, now), "May 4 at 12am");
        let same_year_min = NaiveDate::from_ymd_opt(2026, 11, 25).unwrap().and_hms_opt(17, 30, 0).unwrap();
        assert_eq!(datetime_string_event(same_year_min, now), "Nov 25 at 5:30pm");
        let other_year = NaiveDate::from_ymd_opt(2025, 1, 9).unwrap().and_hms_opt(12, 5, 0).unwrap();
        assert_eq!(datetime_string_event(other_year, now), "Jan 9, 2025 at 12:05pm");
        // a -7h zone moves both the time and "now" across New Year
        let new_year = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap().and_hms_opt(3, 0, 0).unwrap();
        let minus7: ToLocal = Box::new(|t| t - chrono::Duration::hours(7));
        assert_eq!(in_zone(minus7, || datetime_string_event(new_year, new_year)), "Dec 31 at 8pm");
        assert_eq!(datetime_string_event(new_year, now), "Jan 1, 2027 at 3am");
    }
}
