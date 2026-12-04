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
    page::serve(app, req, move |req| communication_page(req, headers)).await
}

pub async fn past_global_announcements(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, past_global_announcements_page).await
}

/// `Notification::ALLOWED_PUSH_NOTIFICATION_CATEGORIES`.
const PUSH_CATEGORIES: &str = "announcement,appointment_availability,appointment_cancelations,\
calendar,conversation_message,course_content,discussion_mention,reported_reply,due_date,grading,\
invitation,student_appointment_signups,submission_comment,discussion,discussion_entry";

async fn communication_page(mut req: Req, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    // `require_password_session`
    if req.ctx.session.as_ref().is_some_and(|s| s.used_remember_me_token) {
        return Err(Fallback("require_password_session"));
    }
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    // reject_student_view_student
    if shell.fake_student() {
        return crate::routes::users::reject_student_view_page(&req, &shell, &headers).await;
    }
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
    let categories = canvas_db::settings::get(pool, "allowed_push_notification_categories")
        .await?
        .unwrap_or_else(|| PUSH_CATEGORIES.into());
    let l = shell.locale.as_str();
    let grading = canvas_db::notifications::first_in_category(pool, "Grading").await?;
    let send_scores = match grading {
        Some(id) if shell.root_settings.not_false("allow_sending_scores_in_emails") => json!({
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
    let login_account = canvas_db::users::first_login_account(pool, shell.user.id).await?.unwrap_or(0);
    let (weekday, start, end) =
        weekly_range(l, req.ctx.clock.now(), weekly_bucket(shell.shard, login_account, shell.user.id));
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
        active_tab: Some("notifications"),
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
        .ok_or(Fallback("root account row"))?;
    let list =
        crate::routes::accounts::notifications_for_user_and_account(&req.ctx, shell.user.id, &root_row, true).await?;
    if !list.is_empty() && l != "en" {
        return Err(Fallback("past_global_announcements non-empty in locale"));
    }
    let now = req.ctx.clock.now_naive();
    let (current, past): (Vec<_>, Vec<_>) = list.into_iter().partition(|n| n.end_at >= now);
    let mut pages = serde_json::Map::new();
    for (key, rows) in [("current", current), ("past", past)] {
        let mut out = Vec::new();
        for chunk in rows.chunks(5) {
            out.push(Value::String(
                crate::routes::dashboard::page_views::render_account_notifications(pool, &req.host, shell.user.id, chunk, true)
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
        active_tab: Some("past_global_announcements"),
        instui_topnav: true,
        context_asset: Some(format!("user_{}", shell.user.id)),
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

/// A preference or setting the page prints as is: nil, a boolean, or a string.
fn yaml_scalar(s: &canvas_policy::facts::Settings, key: &str) -> Result<Value, Fallback> {
    use yaml_rust2::Yaml;
    Ok(match s.get(key) {
        None => Value::Null,
        Some(Yaml::Boolean(b)) => json!(b),
        Some(Yaml::String(v)) => json!(v),
        Some(_) => return Err(Fallback("preference value")),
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
fn weekly_range(locale: &str, now: DateTime<Utc>, bucket: i64) -> (String, String, String) {
    const EST: i64 = -5;
    const MST: i64 = -7;
    let year = (now + Duration::hours(EST)).year();
    let jan1 = NaiveDate::from_ymd_opt(year, 1, 1).expect("January 1st");
    let monday = jan1 - Duration::days(i64::from(jan1.weekday().num_days_from_monday())) + Duration::days(7);
    // Saturday midnight Eastern, as UTC, plus the bucket
    let saturday = Utc.from_utc_datetime(&(monday - Duration::days(2)).and_hms_opt(0, 0, 0).expect("midnight"))
        - Duration::hours(EST);
    let target = saturday + Duration::minutes(bucket) - Duration::minutes(30);
    let start = target.with_minute(0).and_then(|t| t.with_second(0)).expect("on the hour");
    let end = start + Duration::hours(2);
    let tiny = |t: DateTime<Utc>| crate::i18n::time_string(locale, (t + Duration::hours(MST)).naive_utc());
    (
        crate::i18n::date_format(locale, start.naive_utc(), "weekday", "%A"),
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
        assert_eq!(weekly_range("en", now, bucket), ("Saturday".into(), "2am".into(), "4am".into()));
    }
}
