//! `ProfileController#communication` and
//! `AccountNotificationsController#render_past_global_announcements`: pages
//! in the user's profile navigation, rendered by the layout around an empty
//! body the frontend fills in.

use axum::extract::{Request, State};
use axum::response::Response;
use chrono::{DateTime, Datelike, Duration, NaiveDate, TimeZone, Timelike, Utc};
use serde_json::{Value, json};

use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, Crumb, Page, Req, Shell, nav};

pub async fn communication(State(app): State<AppState>, req: Request) -> Response {
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| communication_page(req, headers)).await
}

pub async fn past_global_announcements(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, past_global_announcements_page).await
}

/// `Notification::ALLOWED_PUSH_NOTIFICATION_CATEGORIES`.
const PUSH_CATEGORIES: &str = "announcement,appointment_availability,appointment_cancelations,\
calendar,conversation_message,course_content,discussion_mention,reported_reply,due_date,grading,\
invitation,student_appointment_signups,submission_comment,discussion,discussion_entry";

/// The two notification preferences shared by the profile and course views.
pub(super) async fn notification_options(pool: &canvas_db::PgPool, shell: &Shell) -> Result<(String, Value), Fallback> {
    let categories = canvas_db::settings::get(pool, "allowed_push_notification_categories")
        .await?
        .unwrap_or_else(|| PUSH_CATEGORIES.into());
    let l = shell.locale.as_str();
    let grading = canvas_db::notifications::first_in_category(pool, "Grading").await?;
    let send_scores = match grading {
        Some(id) if !shell.anonymous && shell.root_settings.not_false("allow_sending_scores_in_emails") => json!({
            "name": "send_scores_in_emails",
            "value": yaml_scalar(&shell.prefs, "send_scores_in_emails")?,
            "label": crate::i18n::t(
                l,
                "include_scores_when_alerting_about_grades_if_your__b221c2c8",
                "Include scores when alerting about grades.\nIf your email is not an institution email this means sensitive content will be sent outside of the institution.",
                &[],
            ),
            "id": format!("cat_{id}_option"),
        }),
        _ => Value::Null,
    };
    Ok((categories, send_scores))
}

async fn communication_page(mut req: Req, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    // reject_student_view_student
    if shell.fake_student() {
        return crate::routes::users::reject_student_view_page(&req, &shell, &headers).await;
    }
    // `require_password_session`
    if req.ctx.session.as_ref().is_some_and(|s| s.used_remember_me_token) {
        return crate::routes::users::password_session_redirect(&req, &headers, &shell.locale);
    }
    // `@current_user.time_zone || ActiveSupport::TimeZone["America/Denver"]`
    let notify = match shell.user.time_zone.as_deref().and_then(crate::time_parse::known_zone) {
        Some(z) => z,
        None => crate::routes::calendar::tz::CalTz::resolve(Some("America/Denver"))?,
    };
    let pool = req.ctx.app.db.default_pool();
    // `@current_user.used_feature(:cc_prefs)` saves the user the first time
    let used = shell.user.features_used.as_deref().unwrap_or("");
    let mut features: Vec<&str> = used.split(',').filter(|f| !f.is_empty()).collect();
    if !features.contains(&"cc_prefs") {
        features.push("cc_prefs");
        let list = features.join(",");
        let now = req.ctx.clock.now_naive();
        // write-safety: nothing written when false; Rails' rerun finds it set
        if !canvas_db::users::set_features_used(pool, shell.user.id, &list, now).await? {
            return Err(Fallback("used_feature save with callbacks"));
        }
    }
    let l = shell.locale.as_str();
    let (categories, send_scores) = notification_options(pool, &shell).await?;
    let login_account = canvas_db::users::first_login_account(pool, shell.user.id).await?.unwrap_or(0);
    let (weekday, start, end) =
        weekly_range(l, req.ctx.clock.now(), weekly_bucket(shell.shard, login_account, shell.user.id), &shell.zone()?, &notify);
    let daily_dt = NaiveDate::from_ymd_opt(2020, 1, 1)
        .expect("date")
        .and_hms_opt(18, 0, 0)
        .expect("6pm");
    let mut env = serde_json::Map::new();
    env.insert(
        "NOTIFICATION_PREFERENCES_OPTIONS".into(),
        json!({
            "allowed_push_categories": categories.split(',').collect::<Vec<_>>(),
            "send_scores_in_emails_text": send_scores,
            // 6pm in the user's zone, America/Denver for a user without one
            "daily_notification_time": crate::i18n::time_string(l, daily_dt),
            "weekly_notification_range": { "weekday": weekday, "start_time": start, "end_time": end },
            "read_privacy_info": yaml_scalar(&shell.prefs, "read_notification_privacy_info")?,
            "account_privacy_notice": yaml_scalar(&shell.root_settings, "external_notification_warning")?,
        }),
    );
    let short_name = shell.user.short_name().to_string();
    let page = Page {
        title: Some(crate::i18n::t(
            l,
            "profile.account_notification_settings_title",
            "Notification Settings",
            &[],
        )),
        js_bundles: vec!["account_notification_settings"],
        env,
        crumbs: vec![
            Crumb::link(short_name, "/profile"),
            Crumb::text(crate::i18n::t_inferred(l, "Notification Settings", &[])),
        ],
        tabs: Some(nav::profile_tabs(&shell)),
        active_tab: Some("notifications".into()),
        context_asset: Some(format!("user_{}", shell.user.id)),
        context_in_env: true,
        instui_topnav: true,
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

async fn past_global_announcements_page(mut req: Req) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let l = shell.locale.as_str();
    let pool = req.ctx.app.db.default_pool();
    // `html_to_string`: the user's notifications, current and from the near
    // past, each in pages of 5 rendered `@for_display`
    let root_row = canvas_db::accounts_rows::find_account(pool, req.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let list =
        crate::routes::accounts::notifications_for_user_and_account(&req.ctx, shell.user.id, &root_row, true).await?;
    let now = req.ctx.clock.now_naive();
    let (current, past): (Vec<_>, Vec<_>) = list.into_iter().partition(|n| n.end_at >= now);
    let mut pages = serde_json::Map::new();
    for (key, rows) in [("current", current), ("past", past)] {
        let mut out = Vec::new();
        for chunk in rows.chunks(5) {
            out.push(Value::String(
                crate::routes::dashboard::page_views::render_account_notifications_in(pool, l, &req.host, shell.user.id, chunk, true)
                    .await?,
            ));
        }
        pages.insert(key.into(), Value::Array(out));
    }
    let mut env = serde_json::Map::new();
    env.insert("global_notifications".into(), Value::Object(pages));
    let short_name = shell.user.short_name().to_string();
    let page = Page {
        js_bundles: vec!["past_global_announcements"],
        env,
        crumbs: vec![
            Crumb::link(short_name, "/profile"),
            Crumb::text(crate::i18n::t_inferred(l, "Global Announcements", &[])),
        ],
        tabs: Some(nav::profile_tabs(&shell)),
        active_tab: Some("past_global_announcements".into()),
        instui_topnav: true,
        context_asset: Some(format!("user_{}", shell.user.id)),
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

/// A preference or setting the page prints as is, through `to_json`.
fn yaml_scalar(s: &canvas_policy::facts::Settings, key: &str) -> Result<Value, Fallback> {
    match s.get(key) {
        None => Ok(Value::Null),
        Some(v) => yaml_json(v).ok_or(Fallback("preference value")),
    }
}

/// `as_json` of a loaded YAML value (symbol keys lose their `:`); `None`
/// for a float whose `Float#to_s` serde wouldn't print the same.
fn yaml_json(v: &yaml_rust2::Yaml) -> Option<Value> {
    use yaml_rust2::Yaml;
    Some(match v {
        Yaml::Null => Value::Null,
        Yaml::Boolean(b) => json!(b),
        Yaml::String(v) => json!(v),
        Yaml::Integer(i) => json!(i),
        Yaml::Real(r) => {
            let f = r.parse::<f64>().ok()?;
            if f != 0.0 && !(1e-4..1e16).contains(&f.abs()) {
                return None;
            }
            json!(f)
        }
        Yaml::Array(a) => Value::Array(a.iter().map(yaml_json).collect::<Option<_>>()?),
        Yaml::Hash(h) => {
            let mut m = serde_json::Map::new();
            for (k, v) in h {
                let k = match k {
                    Yaml::String(k) => k.strip_prefix(':').unwrap_or(k).to_string(),
                    Yaml::Integer(i) => i.to_string(),
                    _ => return None,
                };
                m.insert(k, yaml_json(v)?);
            }
            Value::Object(m)
        }
        _ => return None,
    })
}

/// `User#weekly_notification_bucket`: the account's 6-hour window, then the
/// user's minute in it.
fn weekly_bucket(shard: i64, login_account: i64, user: i64) -> i64 {
    const BUCKETS: i64 = 4;
    const MINUTES: i64 = 24 * 60 / BUCKETS;
    ((shard + login_account) % BUCKETS) * MINUTES + user % MINUTES
}

/// `User#weekly_notification_range` as the page prints it: the UTC weekday,
/// and the start and end hours in America/Denver. The range is taken in
/// January, so Eastern is UTC-5 and Denver UTC-7 with no DST.
/// `weekly_notification_range`: the weekday in `Time.zone` (`zone`), the hours
/// in the user's zone or Denver (`notify`).
fn weekly_range(
    locale: &str,
    now: DateTime<Utc>,
    bucket: i64,
    zone: &crate::routes::calendar::tz::CalTz,
    notify: &crate::routes::calendar::tz::CalTz,
) -> (String, String, String) {
    const EST: i64 = -5;
    let year = (now + Duration::hours(EST)).year();
    let jan1 = NaiveDate::from_ymd_opt(year, 1, 1).expect("January 1st");
    let monday = jan1 - Duration::days(i64::from(jan1.weekday().num_days_from_monday())) + Duration::days(7);
    // Saturday midnight Eastern, as UTC, plus the bucket
    let saturday = Utc.from_utc_datetime(&(monday - Duration::days(2)).and_hms_opt(0, 0, 0).expect("midnight"))
        - Duration::hours(EST);
    let target = saturday + Duration::minutes(bucket) - Duration::minutes(30);
    let start = target.with_minute(0).and_then(|t| t.with_second(0)).expect("on the hour");
    let end = start + Duration::hours(2);
    let tiny = |t: DateTime<Utc>| crate::i18n::time_string(locale, notify.utc_to_local(t.naive_utc()));
    (
        crate::i18n::date_format(locale, zone.utc_to_local(start.naive_utc()), "weekday", "%A"),
        tiny(start),
        tiny(end),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weekly_range_matches_rails() {
        // Rails printed Saturday 2am-4am for user 24791, login account 13426, shard 86
        let bucket = weekly_bucket(86, 13426, 24791);
        let now = Utc.with_ymd_and_hms(2026, 11, 23, 7, 0, 0).unwrap();
        let utc = crate::routes::calendar::tz::CalTz::utc();
        let denver = crate::routes::calendar::tz::CalTz::resolve(Some("America/Denver")).unwrap();
        assert_eq!(weekly_range("en", now, bucket, &utc, &denver), ("Saturday".into(), "2am".into(), "4am".into()));
    }

    #[test]
    fn weekly_range_in_zones_matches_rails() {
        // `weekly_notification_range` and the page's formatting, from Rails at
        // 2026-12-04 22:00 UTC: (bucket, user zone, Time.zone, weekday, start, end)
        let now = Utc.with_ymd_and_hms(2026, 12, 4, 22, 0, 0).unwrap();
        let tz = |n: &str| crate::routes::calendar::tz::CalTz::resolve(Some(n)).unwrap();
        for (bucket, notify, zone, weekday, start, end) in [
            (0, "America/Denver", "UTC", "Saturday", "9pm", "11pm"),
            (0, "America/Denver", "Asia/Tokyo", "Saturday", "9pm", "11pm"),
            (0, "Pacific/Auckland", "UTC", "Saturday", "5pm", "7pm"),
            (0, "Pacific/Auckland", "Asia/Tokyo", "Saturday", "5pm", "7pm"),
            (0, "Europe/London", "UTC", "Saturday", "4am", "6am"),
            (0, "Europe/London", "Asia/Tokyo", "Saturday", "4am", "6am"),
            (0, "Asia/Tokyo", "UTC", "Saturday", "1pm", "3pm"),
            (0, "Asia/Tokyo", "Asia/Tokyo", "Saturday", "1pm", "3pm"),
            (299, "America/Denver", "UTC", "Saturday", "2am", "4am"),
            (299, "America/Denver", "Asia/Tokyo", "Saturday", "2am", "4am"),
            (299, "Pacific/Auckland", "UTC", "Saturday", "10pm", "12am"),
            (299, "Pacific/Auckland", "Asia/Tokyo", "Saturday", "10pm", "12am"),
            (299, "Europe/London", "UTC", "Saturday", "9am", "11am"),
            (299, "Europe/London", "Asia/Tokyo", "Saturday", "9am", "11am"),
            (299, "Asia/Tokyo", "UTC", "Saturday", "6pm", "8pm"),
            (299, "Asia/Tokyo", "Asia/Tokyo", "Saturday", "6pm", "8pm"),
            (1235, "America/Denver", "UTC", "Sunday", "6pm", "8pm"),
            (1235, "America/Denver", "Asia/Tokyo", "Sunday", "6pm", "8pm"),
            (1235, "Pacific/Auckland", "UTC", "Sunday", "2pm", "4pm"),
            (1235, "Pacific/Auckland", "Asia/Tokyo", "Sunday", "2pm", "4pm"),
            (1235, "Europe/London", "UTC", "Sunday", "1am", "3am"),
            (1235, "Europe/London", "Asia/Tokyo", "Sunday", "1am", "3am"),
            (1235, "Asia/Tokyo", "UTC", "Sunday", "10am", "12pm"),
            (1235, "Asia/Tokyo", "Asia/Tokyo", "Sunday", "10am", "12pm"),
            (1439, "America/Denver", "UTC", "Sunday", "9pm", "11pm"),
            (1439, "America/Denver", "Asia/Tokyo", "Sunday", "9pm", "11pm"),
            (1439, "Pacific/Auckland", "UTC", "Sunday", "5pm", "7pm"),
            (1439, "Pacific/Auckland", "Asia/Tokyo", "Sunday", "5pm", "7pm"),
            (1439, "Europe/London", "UTC", "Sunday", "4am", "6am"),
            (1439, "Europe/London", "Asia/Tokyo", "Sunday", "4am", "6am"),
            (1439, "Asia/Tokyo", "UTC", "Sunday", "1pm", "3pm"),
            (1439, "Asia/Tokyo", "Asia/Tokyo", "Sunday", "1pm", "3pm"),
        ] {
            let got = weekly_range("en", now, bucket, &tz(zone), &tz(notify));
            assert_eq!(got, (weekday.into(), start.into(), end.into()), "{bucket} {notify} {zone}");
        }
    }
}
