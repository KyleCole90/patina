//! Route group `dashboard` (`rust/docs/route-groups.md`):
//! `planner`, `planner_notes`, `planner_overrides`, `history`, `favorites`,
//! `course_nicknames`, `courses#activity_stream_summary`, and the dashboard
//! actions of `users` (`user_dashboard`, `dashboard_cards`, `dashboard_sidebar`,
//! `dashboard_stream_items`, `dashboard_view`, `show_k5_dashboard`,
//! `missing_submissions`, `todo_items`, `todo_item_count`, `ignore_item`,
//! `activity_stream`, `activity_stream_summary`, `ignore_stream_item`,
//! `ignore_all_stream_items`, `upcoming_events`, `get_dashboard_positions`,
//! `set_dashboard_positions`).

pub(crate) mod activity;
mod cards;
pub(crate) mod page_views;
mod planner;

use axum::Router;
use axum::response::Response;
use axum::routing::{delete, get, post, put};
use canvas_core::id::GlobalId;
use canvas_core::yaml::Value as Yaml;
use canvas_db::dashboard_rows as db;
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Facts;
use canvas_policy::ids::AccountId;
use chrono::{NaiveDate, NaiveDateTime};
use serde_json::{Map, Value};

use super::ported;
use crate::AppState;
use crate::api::{ApiError, Call, Fallback, Params};
use crate::policy_flags::PolicyFlags;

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

pub(crate) type Outcome = Result<Response, Fallback>;

/// `require_user`: returns `Ok(Ok(user_id))` when authenticated with a pseudonym,
/// `Ok(Err(401))` when anonymous, or `Err(Fallback)` when pseudonym is absent.
pub(crate) async fn require_user(call: &Call) -> Result<Result<i64, Response>, Fallback> {
    let Some(login) = &call.ctx.login else {
        return Ok(Err(call.error(ApiError::Unauthenticated)));
    };
    if login.pseudonym.is_none() {
        return Err(Fallback("require_user without a pseudonym"));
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

/// Parse a local integer ID (falling back on cross-shard or SIS/non-numeric IDs).
pub(crate) fn parse_local_id(raw: &str) -> Result<i64, Fallback> {
    let id = GlobalId::parse(raw).ok_or(Fallback("non-numeric id"))?;
    if id.shard() != 0 {
        return Err(Fallback("cross-shard id"));
    }
    Ok(id.0)
}

/// Parse a `user_id` param: `"self"` -> `me`, numeric -> local id.
pub(crate) fn parse_user_param(raw: &str, me: i64) -> Result<i64, Fallback> {
    if raw == "self" {
        Ok(me)
    } else {
        parse_local_id(raw)
    }
}

/// `Array(params[name])`: `name[]` list, else scalar as one item.
pub(crate) fn ruby_array(params: &Params, name: &str) -> Vec<String> {
    let list = params.list(name);
    if !list.is_empty() {
        return list.into_iter().map(str::to_string).collect();
    }
    params.get(name).map(|v| vec![v.to_string()]).unwrap_or_default()
}

/// `Canvas::Plugin` / `ApplicationController#value_to_boolean`.
pub(crate) fn value_to_bool(params: &Params, key: &str) -> bool {
    params.boolean(key)
}

/// Format a `NaiveDateTime` as Canvas API JSON ISO 8601 UTC (`YYYY-MM-DDTHH:MM:SSZ`).
pub(crate) fn fmt_time(t: NaiveDateTime) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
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

/// Resolves `Course#image` (`image_id` attachment public download URL, or `image_url`).
pub(crate) async fn resolve_course_image(
    pool: &canvas_db::PgPool,
    course_id: i64,
    settings: &canvas_policy::facts::Settings,
    origin: &str,
) -> Result<Option<String>, Fallback> {
    if let Some(raw_img_id) = settings
        .get("image_id")
        .filter(|v| !v.is_null() && v.as_str() != Some(""))
    {
        let att_id = raw_img_id
            .as_i64()
            .or_else(|| raw_img_id.as_str().and_then(|s| s.trim().parse::<i64>().ok()));
        let Some(att_id) = att_id else {
            return Err(Fallback("course image attachment"));
        };
        let rows = db::course_image_attachments(pool, &[att_id]).await?;
        let Some((_, ctx_id, uuid)) = rows.into_iter().find(|(id, ..)| *id == att_id) else {
            return Ok(None);
        };
        if ctx_id != Some(course_id) {
            return Ok(None);
        }
        let Some(verifier) = uuid.filter(|u| !u.is_empty()) else {
            return Err(Fallback("course image attachment"));
        };
        return Ok(Some(format!(
            "{origin}/courses/{course_id}/files/{att_id}/download?verifier={verifier}"
        )));
    }
    Ok(settings
        .get("image_url")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string))
}

/// One request's policy facts, with flags loaded lazily via `PolicyFlags`.
pub(crate) struct Perm<'a> {
    pub facts: Facts,
    flags: PolicyFlags<'a>,
    env: Env<'a>,
    pub now: NaiveDateTime,
}

impl<'a> Perm<'a> {
    pub async fn load(call: &'a Call, scope: &GroupScope) -> Result<Perm<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        let site_admin = canvas_db::accounts::special(pool, "site_admin")
            .await?
            .ok_or(Fallback("no site admin"))?
            .id;
        let mut scope = scope.clone();
        scope.accounts.extend([AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)]);
        Ok(Perm {
            facts: load_groups(pool, &scope).await?,
            flags: PolicyFlags::new(&app.flags),
            env: Env {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(call.ctx.domain_root_account.id),
                local: app.test_mode,
            },
            now: call.ctx.clock.now_naive(),
        })
    }

    pub async fn ask<T>(&mut self, mut ask: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        Ok(self
            .flags
            .settle(&self.env, |features| ask(&Policy::new(facts, features, now)))
            .await?)
    }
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

/// Decode `users.preferences` YAML into mutable `(Yaml, Yaml)` pairs.
pub(crate) fn decode_prefs_hash(raw: Option<&str>) -> Result<Vec<(Yaml, Yaml)>, Fallback> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    match crate::api::raised::yaml(s)? {
        Yaml::Nil => Ok(vec![]),
        Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => Ok(entries),
        _ => Err(Fallback("non-hash user preferences")),
    }
}

pub(crate) fn pref_hash_get<'a>(entries: &'a [(Yaml, Yaml)], key: &str) -> Option<&'a Yaml> {
    entries.iter().find_map(|(k, v)| match k {
        Yaml::Symbol(s) | Yaml::Str(s) if s == key => Some(v),
        _ => None,
    })
}

pub(crate) fn pref_hash_set(entries: &mut Vec<(Yaml, Yaml)>, key: &str, value: Yaml) {
    if let Some((_, v)) = entries
        .iter_mut()
        .find(|(k, _)| matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == key))
    {
        *v = value;
    } else {
        entries.push((Yaml::Symbol(key.to_string()), value));
    }
}

/// Convert a YAML hash (e.g. `dashboard_positions` or `custom_colors`) to a JSON object.
pub(crate) fn yaml_hash_to_json(val: &Yaml) -> Result<Map<String, Value>, Fallback> {
    let entries = val.as_hash().ok_or(Fallback("non-hash preference value"))?;
    let mut map = Map::new();
    for (k, v) in entries {
        let ks = match k {
            Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
            Yaml::Int(n) => n.to_string(),
            _ => return Err(Fallback("non-string preference map key")),
        };
        let jv = match v {
            Yaml::Nil => Value::Null,
            Yaml::Bool(b) => Value::Bool(*b),
            Yaml::Int(n) => Value::Number((*n).into()),
            Yaml::Str(s) | Yaml::Symbol(s) => Value::String(s.clone()),
            _ => return Err(Fallback("complex preference value")),
        };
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

/// Read all course nicknames for `user_id` into a `course_id -> nickname` map.
pub(crate) async fn read_all_nicknames(
    pool: &canvas_db::PgPool,
    user_id: i64,
    prefs: &[(Yaml, Yaml)],
) -> Result<std::collections::HashMap<i64, String>, Fallback> {
    let mut map = std::collections::HashMap::new();
    match pref_hash_get(prefs, "course_nicknames") {
        None | Some(Yaml::Nil) => Ok(map),
        Some(Yaml::Symbol(s)) if s == "external" => {
            // `get_preference` reads the row as Rails does: a failing read is Rails' 500
            for row in db::list_pref_values(pool, user_id, "course_nicknames").await.map_err(crate::api::raised::db_err)? {
                let Some(sk) = row.sub_key.as_deref() else { continue };
                let cid: i64 = sk
                    .trim_matches('"')
                    .parse()
                    .map_err(|_| Fallback("non-numeric nickname sub_key"))?;
                if let Some(raw) = row.value.as_deref().filter(|v| !v.trim().is_empty()) {
                    let y = crate::api::raised::yaml(raw)?;
                    if let Yaml::Str(name) = y {
                        map.insert(cid, name);
                    }
                }
            }
            Ok(map)
        }
        Some(Yaml::Hash(entries)) | Some(Yaml::HashWithIndifferentAccess(entries)) => {
            for (k, v) in entries {
                let cid = match k {
                    Yaml::Int(n) => *n,
                    Yaml::Str(s) => s.parse().map_err(|_| Fallback("non-numeric nickname key"))?,
                    _ => continue,
                };
                if let Yaml::Str(name) = v {
                    map.insert(cid, name.clone());
                }
            }
            Ok(map)
        }
        _ => Err(Fallback("unexpected course_nicknames preference")),
    }
}

/// Natural case-insensitive ASCII sort key approximating `Canvas::ICU.collation_key`
/// (`und-u-kn-true`). Falls back to Rails only if non-ASCII sorting could differ.
pub(crate) fn ascii_natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < ab.len() && j < bb.len() {
        if ab[i].is_ascii_digit() && bb[j].is_ascii_digit() {
            let mut ai = i;
            while ai < ab.len() && ab[ai].is_ascii_digit() {
                ai += 1;
            }
            let mut bj = j;
            while bj < bb.len() && bb[bj].is_ascii_digit() {
                bj += 1;
            }
            let na = &a[i..ai].trim_start_matches('0');
            let nb = &b[j..bj].trim_start_matches('0');
            let ord = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
            i = ai;
            j = bj;
        } else {
            let ca = ab[i].to_ascii_lowercase();
            let cb = bb[j].to_ascii_lowercase();
            if ca != cb {
                return ca.cmp(&cb);
            }
            i += 1;
            j += 1;
        }
    }
    ab.len().cmp(&bb.len()).then_with(|| a.cmp(b))
}

/// Built-in role label (`Role#label`).
pub(crate) fn role_label(role_name: Option<&str>) -> &str {
    match role_name {
        Some("StudentEnrollment") | Some("StudentViewEnrollment") => "Student",
        Some("TeacherEnrollment") => "Teacher",
        Some("TaEnrollment") => "TA",
        Some("DesignerEnrollment") => "Designer",
        Some("ObserverEnrollment") => "Observer",
        Some("AccountAdmin") => "Account Admin",
        Some(other) => other,
        None => "",
    }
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
