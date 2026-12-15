//! Route group `dashboard` (`rust/docs/route-groups.md`):
//! `planner`, `planner_notes`, `planner_overrides`, `history`, `favorites`,
//! `course_nicknames`, `courses#activity_stream_summary`, and the dashboard
//! actions of `users` (`user_dashboard`, `dashboard_cards`, `dashboard_sidebar`,
//! `dashboard_stream_items`, `dashboard_view`, `show_k5_dashboard`,
//! `missing_submissions`, `todo_items`, `todo_item_count`, `ignore_item`,
//! `activity_stream`, `activity_stream_summary`, `ignore_stream_item`,
//! `ignore_all_stream_items`, `upcoming_events`, `get_dashboard_positions`,
//! `set_dashboard_positions`).

pub use canvas_web_core::routes::dashboard::*;
pub(crate) mod activity;
mod cards;
pub(crate) mod page_views;
mod planner;

use axum::Router;
use axum::response::Response;
use axum::routing::{delete, get, post, put};
use canvas_core::yaml::Value as Yaml;
use canvas_db::dashboard_rows as db;
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::AccountId;
use chrono::{NaiveDate, NaiveDateTime};
use serde_json::{Map, Value};

use super::ported;
use crate::AppState;
use crate::api::find::NO_ROW;
use crate::api::{ApiError, Call, Fallback};

pub fn routes() -> Router<AppState> {
    Router::new()
        // HTML / dashboard views
        .route("/", ported(get(page_views::user_dashboard)))
        .route("/dashboard", ported(get(page_views::dashboard_redirect)))
        .route("/dashboard-sidebar", ported(get(page_views::dashboard_sidebar)))
        .route("/dashboard/stream_items", ported(get(page_views::dashboard_stream_items)))
        .route("/dashboard/view", ported(put(page_views::dashboard_view)))
        .route("/dashboard/dashboard_cards", ported(get(cards::dashboard_cards)))
        .route(
            "/dashboard/ignore_stream_item/{id}",
            ported(
                delete(activity::ignore_stream_item)
                    .post(activity::ignore_stream_item_method_override),
            ),
        )
        .route("/api/v1/show_k5_dashboard", ported(get(page_views::show_k5_dashboard)))
        // Dashboard cards & positions
        .route("/api/v1/dashboard/dashboard_cards", ported(get(cards::dashboard_cards)))
        .route(
            "/api/v1/users/{id}/dashboard_positions",
            ported(get(cards::get_dashboard_positions).put(cards::set_dashboard_positions)),
        )
        // Course nicknames
        .route(
            "/api/v1/users/self/course_nicknames",
            ported(get(cards::nicknames_index).delete(cards::nicknames_clear)),
        )
        .route(
            "/api/v1/users/self/course_nicknames/{course_id}",
            ported(
                get(cards::nicknames_show)
                    .put(cards::nicknames_update)
                    .delete(cards::nicknames_delete),
            ),
        )
        // Favorites
        .route(
            "/api/v1/users/self/favorites/courses",
            ported(get(cards::list_favorite_courses).delete(cards::reset_course_favorites)),
        )
        .route(
            "/api/v1/users/self/favorites/courses/{id}",
            ported(post(cards::add_favorite_course).delete(cards::remove_favorite_course)),
        )
        .route(
            "/api/v1/users/self/favorites/groups",
            ported(get(cards::list_favorite_groups).delete(cards::reset_groups_favorites)),
        )
        .route(
            "/api/v1/users/self/favorites/groups/{id}",
            ported(post(cards::add_favorite_groups).delete(cards::remove_favorite_groups)),
        )
        // Planner items, notes, overrides
        .route("/api/v1/planner/items", ported(get(planner::items_index)))
        .route("/api/v1/users/{user_id}/planner/items", ported(get(planner::user_items_index)))
        .route(
            "/api/v1/planner_notes",
            ported(get(planner::notes_index).post(planner::notes_create)),
        )
        .route(
            "/api/v1/planner_notes/{id}",
            ported(
                get(planner::notes_show)
                    .put(planner::notes_update)
                    .delete(planner::notes_destroy)
                    .post(planner::notes_method_override),
            ),
        )
        .route(
            "/api/v1/planner/overrides",
            ported(get(planner::overrides_index).post(planner::overrides_create)),
        )
        .route(
            "/api/v1/planner/overrides/{id}",
            ported(
                get(planner::overrides_show)
                    .put(planner::overrides_update)
                    .delete(planner::overrides_destroy),
            ),
        )
        // Activity stream, missing submissions, todo, upcoming events, history
        .route(
            "/api/v1/courses/{course_id}/activity_stream/summary",
            ported(get(activity::course_stream_summary)),
        )
        .route(
            "/api/v1/courses/{course_id}/activity_stream/summary.json",
            ported(get(activity::course_stream_summary)),
        )
        .route(
            "/api/v1/users/self/activity_stream/summary",
            ported(get(activity::user_stream_summary)),
        )
        .route(
            "/api/v1/users/self/activity_stream/summary.json",
            ported(get(activity::user_stream_summary)),
        )
        .route(
            "/api/v1/users/self/activity_stream",
            ported(get(activity::user_activity_stream).delete(activity::ignore_all_stream_items)),
        )
        .route(
            "/api/v1/users/activity_stream",
            ported(get(activity::user_activity_stream)),
        )
        .route(
            "/api/v1/users/activity_stream.json",
            ported(get(activity::user_activity_stream)),
        )
        .route(
            "/api/v1/users/self/activity_stream/{id}",
            ported(delete(activity::ignore_stream_item)),
        )
        .route(
            "/api/v1/users/{user_id}/missing_submissions",
            ported(get(activity::missing_submissions)),
        )
        .route("/api/v1/users/self/todo", ported(get(activity::todo_items)))
        .route("/api/v1/users/self/todo_item_count", ported(get(activity::todo_item_count)))
        .route(
            "/api/v1/users/self/todo/{asset_string}/{purpose}",
            ported(
                delete(activity::ignore_item).post(activity::ignore_item_method_override),
            ),
        )
        .route("/api/v1/users/self/upcoming_events", ported(get(activity::upcoming_events)))
        .route("/api/v1/users/{user_id}/history", ported(get(activity::history_index)))
}

/// `require_user`: returns `Ok(Ok(user_id))` when authenticated with a pseudonym,
/// `Ok(Err(401))` when anonymous, or `Err(Fallback)` when pseudonym is absent.
pub(crate) async fn require_user(call: &Call) -> Result<Result<i64, Response>, Fallback> {
    let Some(login) = &call.ctx.login else {
        return Ok(Err(call.error(ApiError::Unauthenticated)));
    };
    if login.pseudonym.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    Ok(Ok(login.user.id))
}

/// `render_unauthorized_action`.
pub(crate) fn unauthorized(call: &Call) -> Response {
    call.error(if call.ctx.login.is_some() {
        ApiError::Unauthorized
    } else {
        ApiError::Unauthenticated
    })
}

/// `render_json_unauthorized`: as [`unauthorized`] without
/// `set_no_cache_headers`.
pub(crate) fn json_unauthorized(call: &Call) -> Response {
    if call.ctx.login.is_none() {
        return call.error(ApiError::Unauthenticated);
    }
    call.error(ApiError::Json(
        axum::http::StatusCode::FORBIDDEN,
        serde_json::json!({"status": "unauthorized", "errors": [{"message": "user not authorized to perform that action"}]}),
    ))
}

/// `Model.find(raw)`'s id, [`NO_ROW`] for `RecordNotFound`.
pub(crate) fn find_id(raw: &str) -> Result<i64, Fallback> {
    crate::routes::users::find_id(raw)
}

/// `api_find(User, raw)`'s id, [`NO_ROW`] for `RecordNotFound`.
pub(crate) async fn api_find_user(call: &Call, raw: &str) -> Result<i64, Fallback> {
    crate::routes::users::api_find_user(&call.ctx, raw).await
}

/// `api_find(Course, raw)`'s id, [`NO_ROW`] for `RecordNotFound`.
pub(crate) async fn api_find_course(call: &Call, raw: &str) -> Result<i64, Fallback> {
    Ok(crate::api::find::course_id(call, raw).await?.unwrap_or(NO_ROW))
}

/// `api_find(Group, raw)`'s id, [`NO_ROW`] for `RecordNotFound`.
pub(crate) async fn api_find_group(call: &Call, raw: &str) -> Result<i64, Fallback> {
    Ok(crate::api::find::group_id(&call.ctx, raw).await?.unwrap_or(NO_ROW))
}

pub(crate) fn opt_time(t: Option<NaiveDateTime>) -> Value {
    t.map_or(Value::Null, |dt| Value::String(fmt_time(dt)))
}

/// Parse `formatted_planner_date` in the given `CalTz`.
/// Supports `YYYY-MM-DD`, ISO 8601 `YYYY-MM-DDTHH:MM:SS(.sss)?(Z|+HH:MM|-HH:MM|-HH)`,
/// space-separated `YYYY-MM-DD HH:MM:SS`, and JS `Date#toString()` (`Tue Dec 08 2026 23:59:00 GMT+0000 (...)`).
pub(crate) fn parse_planner_date_in_tz(
    field: &str,
    raw: Option<&str>,
    default: Option<NaiveDateTime>,
    end_of_day: bool,
    tz: &crate::routes::calendar::tz::CalTz,
) -> Result<Option<NaiveDateTime>, String> {
    let Some(val) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(default);
    };
    if val.len() == 10 && val.as_bytes()[4] == b'-' && val.as_bytes()[7] == b'-' {
        if let Ok(d) = NaiveDate::parse_from_str(val, "%Y-%m-%d") {
            let dt = if end_of_day {
                tz.end_of_day_utc(d)
            } else {
                tz.beginning_of_day_utc(d)
            };
            return Ok(Some(dt));
        }
    }
    if let Some(dt) = tz.parse_iso8601(val) {
        return Ok(Some(dt));
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(val, "%Y-%m-%d %H:%M:%S") {
        return Ok(Some(tz.local_to_utc(ndt)));
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(val, "%Y-%m-%d %H:%M:%S UTC") {
        return Ok(Some(ndt));
    }
    // 2-digit offset like `2017-07-22T00:00:00-05`
    if val.len() >= 22 {
        let tail = &val[val.len() - 3..];
        if (tail.starts_with('+') || tail.starts_with('-'))
            && tail[1..].bytes().all(|b| b.is_ascii_digit())
        {
            let expanded = format!("{val}:00");
            if let Some(dt) = tz.parse_iso8601(&expanded) {
                return Ok(Some(dt));
            }
        }
    }
    // JS Date.prototype.toString(): "Tue Dec 08 2026 23:59:00 GMT+0000 (Coordinated Universal Time)"
    let js_core = val.split_once(" (").map_or(val, |(head, _)| head).trim();
    if let Ok(dt) = chrono::DateTime::parse_from_str(js_core, "%a %b %d %Y %H:%M:%S GMT%z") {
        return Ok(Some(dt.with_timezone(&chrono::Utc).naive_utc()));
    }
    Err(format!("Invalid date or datetime for {field}"))
}

/// Parse `formatted_planner_date` in UTC (for endpoints that don't need request TZ).
pub(crate) fn parse_planner_date(
    field: &str,
    raw: Option<&str>,
    default: Option<NaiveDateTime>,
    end_of_day: bool,
) -> Result<Option<NaiveDateTime>, String> {
    parse_planner_date_in_tz(
        field,
        raw,
        default,
        end_of_day,
        &crate::routes::calendar::tz::CalTz::utc(),
    )
}

/// `ApplicationController#check_limited_access_for_students`:
/// returns `Ok(Some(403))` if access is blocked, `Ok(None)` if allowed.
pub(crate) async fn check_limited_access_for_students(
    call: &Call,
    user_id: i64,
) -> Result<Option<Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let root_id = call.ctx.domain_root_account.id;
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let env = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: Some(root_id),
        local: call.ctx.app.test_mode,
    };
    let target = Target::account(&env, root_id).await?;
    if !env.feature_enabled(&target, "allow_limited_access_for_students").await? {
        return Ok(None);
    }
    let account_ids = db::student_course_account_ids(pool, user_id).await?;
    if account_ids.is_empty() {
        return Ok(None);
    }
    let scope = GroupScope {
        accounts: account_ids.iter().copied().map(AccountId).collect(),
        ..GroupScope::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    let limited = perm
        .ask(|p| {
            account_ids
                .iter()
                .any(|&aid| p.inherited_setting(AccountId(aid), "enable_limited_access_for_students", false).0)
        })
        .await?;
    if limited {
        Ok(Some(unauthorized(call)))
    } else {
        Ok(None)
    }
}

/// Convert a YAML hash (e.g. `dashboard_positions` or `custom_colors`) to a JSON object.
pub(crate) fn yaml_hash_to_json(val: &Yaml) -> Result<Map<String, Value>, Fallback> {
    let Some(entries) = val.as_hash() else {
        return Ok(Map::new());
    };
    let mut map = Map::new();
    for (k, v) in entries {
        let ks = crate::api::raised::yaml_key(k)?;
        let jv = crate::api::raised::yaml_as_json(v)?;
        map.insert(ks, jv);
    }
    Ok(map)
}

/// Read an external-or-inline user preference map (`dashboard_positions`, `custom_colors`, etc.).
pub(crate) async fn read_pref_map(
    pool: &canvas_db::PgPool,
    user_id: i64,
    prefs: &[(Yaml, Yaml)],
    key: &str,
) -> Result<Map<String, Value>, Fallback> {
    match pref_hash_get(prefs, key) {
        None | Some(Yaml::Nil) => Ok(Map::new()),
        Some(Yaml::Symbol(s)) if s == "external" => {
            let Some(row) = db::get_pref_value(pool, user_id, key, None).await? else {
                return Ok(Map::new());
            };
            let Some(raw) = row.value.filter(|v| !v.trim().is_empty()) else {
                return Ok(Map::new());
            };
            let parsed = crate::api::raised::yaml(&raw)?;
            if parsed == Yaml::Nil {
                return Ok(Map::new());
            }
            yaml_hash_to_json(&parsed)
        }
        Some(other) => yaml_hash_to_json(other),
    }
}

/// Built-in role label (`Role#label`).
/// `Role#label` for a course role in `l`: `EnrollmentTypes` labels
/// (`roles.*`), `roles.account_admin`, else the role's own name.
pub(crate) fn role_label_in(l: &str, role_name: Option<&str>) -> String {
    let key = match role_name {
        Some("StudentEnrollment" | "StudentViewEnrollment") => "roles.student",
        Some("TeacherEnrollment") => "roles.teacher",
        Some("TaEnrollment") => "roles.ta",
        Some("DesignerEnrollment") => "roles.designer",
        Some("ObserverEnrollment") => "roles.observer",
        Some("AccountAdmin") => "roles.account_admin",
        other => return other.unwrap_or("").to_string(),
    };
    crate::i18n::t(l, key, role_label(role_name), &[])
}

/// `Course#friendly_name` if `enable_as_k5_account` is on.
pub(crate) fn course_friendly_name(
    p: &Policy,
    account_id: i64,
    course_settings: &canvas_policy::facts::Settings,
) -> Option<String> {
    if !p.inherited_setting(AccountId(account_id), "enable_as_k5_account", false).0 {
        return None;
    }
    course_settings
        .get("alt_name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// `render_unauthorized_action` for a request an API-style handler took:
/// `parts` served again as an HTML page (`shared/unauthorized`, no context).
/// `require_user` on a page request with nobody logged in:
/// `redirect_to_login` (a non-HTML format goes to Rails).
pub(crate) async fn login_page(app: AppState, parts: axum::http::request::Parts) -> Response {
    let cookie = parts.headers.get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok()).map(str::to_string);
    let req = axum::extract::Request::from_parts(parts, axum::body::Body::empty());
    crate::page::serve(app, req, move |req| async move {
        crate::routes::auth::login_redirect::redirect_to_login(&req, cookie.as_deref())
    })
    .await
}

pub(crate) async fn unauthorized_page(app: AppState, parts: axum::http::request::Parts) -> Response {
    let headers = parts.headers.clone();
    let req = axum::extract::Request::from_parts(parts, axum::body::Body::empty());
    crate::page::serve(app, req, move |req| async move {
        let shell = crate::page::Shell::load(&req).await?;
        crate::routes::groups_collab::pages::render_unauthorized_no_context(&req, &shell, &headers)
            .await
    })
    .await
}
