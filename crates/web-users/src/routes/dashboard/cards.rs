//! Dashboard cards, dashboard positions, course nicknames, and favorites.

pub use canvas_web_core::routes::dashboard::cards::*;
use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::dashboard_rows::{self as db, MenuCourseRow};
use canvas_db::nav_tabs;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::course::CourseArgs;
use canvas_serializers::{Need, Rows, ProjectionError, View};
use serde_json::{Map, Value, json};

use super::{
    Outcome, Perm, ascii_natural_cmp, check_limited_access_for_students, course_friendly_name,
    decode_prefs_hash, pref_hash_get, pref_hash_set,
    read_all_nicknames, read_pref_map, require_user, ruby_array, unauthorized,
    value_to_bool,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
use crate::page::nav::{
    self, CourseFacts, TAB_ANNOUNCEMENTS, TAB_ASSIGNMENTS, TAB_DISCUSSIONS, TAB_FILES, TabId,
};

// ============================================================================
// GET /api/v1/dashboard/dashboard_cards
// ============================================================================

pub async fn dashboard_cards(State(app): State<AppState>, req: Request) -> Response {
    let test_host = if app.test_mode {
        req.headers()
            .get("x-canvas-test-host")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    } else {
        None
    };
    api::serve(app, req, move |call| dashboard_cards_action(call, test_host)).await
}

async fn dashboard_cards_action(call: Call, test_host: Option<String>) -> Outcome {
    let locale = crate::api::locale::select(&call.ctx, crate::api::locale::Context::None).await?;
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let observee = match call.params.get("observed_user_id") {
        None => None,
        Some(raw) => {
            let obs_id: i64 = raw.trim().parse().unwrap_or(0);
            let exists = if obs_id > 0 {
                db::user_prefs(call.ctx.app.db.default_pool(), obs_id).await?.is_some()
            } else {
                false
            };
            Some(if exists { obs_id } else { me })
        }
    };
    let (courses, fav_set) = load_menu_courses(&call, me, observee, Some(50)).await?;
    let host = test_host.as_deref().unwrap_or("localhost");
    let pages_origin = format!("http://{host}");
    let json = map_courses_for_menu_parts(
        &call.ctx.app, locale, call.ctx.domain_root_account.id, call.ctx.clock.now_naive(),
        &pages_origin, me, &courses, &fav_set, true,
    ).await?;
    Ok(call.json(Value::Array(json)))
}

// ============================================================================
// Dashboard positions: GET / PUT /api/v1/users/:id/dashboard_positions
// ============================================================================

pub async fn get_dashboard_positions(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| get_dashboard_positions_action(call, id)).await
}

async fn get_dashboard_positions_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let target_id = super::api_find_user(&call, &raw_id).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = db::user_prefs(pool, target_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let ok = perm
        .ask(|p| p.grants(&p.facts.users[&UserId(target_id)], Some(UserId(me)), "read"))
        .await?;
    if !ok {
        return Ok(unauthorized(&call));
    }
    let prefs = decode_prefs_hash(user.preferences.as_deref())?;
    let positions = read_pref_map(pool, target_id, &prefs, "dashboard_positions").await?;
    Ok(call.json(json!({ "dashboard_positions": positions })))
}

pub async fn set_dashboard_positions(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| set_dashboard_positions_action(call, id)).await
}

async fn set_dashboard_positions_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let target_id = super::api_find_user(&call, &raw_id).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = db::user_prefs(pool, target_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_manage = perm
        .ask(|p| {
            let u = &p.facts.users[&UserId(target_id)];
            p.grants(u, Some(UserId(me)), "manage")
                || p.grants(u, Some(UserId(me)), "manage_user_details")
        })
        .await?;
    if !can_manage {
        return Ok(unauthorized(&call));
    }

    // Extract dashboard_positions hash from params (form/query or JSON).
    let incoming = extract_positions_param(&call)?;
    use crate::routes::calendar::{ContextRef, context_grants};
    let mut contexts = Vec::with_capacity(incoming.len());
    let mut scope = GroupScope { users: vec![UserId(me)], ..Default::default() };
    for key in incoming.keys() {
        let Some(ctx) = ContextRef::parse(key)? else {
            return Ok(call.error(ApiError::NotFound));
        };
        match ctx {
            ContextRef::Course(id) => scope.courses.push(CourseId(id)),
            ContextRef::Group(id) => scope.groups.push(id),
            ContextRef::User(id) => scope.users.push(UserId(id)),
            ContextRef::Account(id) => scope.accounts.push(AccountId(id)),
            ContextRef::CourseSection(id) => scope.course_sections.push(id),
            ContextRef::AppointmentGroup(_) => return Ok(call.error(ApiError::NotFound)),
        }
        contexts.push((key, ctx));
    }
    let mut perm = Perm::load(&call, &scope).await?;
    for (key, ctx) in contexts {
        let read = perm.ask(|p| {
            let exists = match ctx {
                ContextRef::Course(id) => p.facts.courses.get(&CourseId(id))
                    .is_some_and(|c| c.state != canvas_policy::facts::CourseState::Deleted),
                ContextRef::Group(id) => p.facts.group_facts.groups.contains_key(&id),
                ContextRef::User(id) => p.facts.users.contains_key(&UserId(id)),
                ContextRef::Account(id) => p.facts.accounts.contains_key(&AccountId(id)),
                ContextRef::CourseSection(id) => p.facts.group_facts.course_sections.contains_key(&id),
                ContextRef::AppointmentGroup(_) => false,
            };
            exists.then(|| context_grants(p, ctx, Some(UserId(me)), "read", None))
        }).await?;
        match read {
            None => return Ok(call.error(ApiError::NotFound)),
            Some(false) => return Ok(unauthorized(&call)),
            Some(true) => {}
        }
        let val = &incoming[key];
        let pos: i64 = match val {
            Value::Number(n) => match n.as_i64() {
                Some(i) => i,
                None => {
                    return Ok(call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({ "message": "Invalid position provided" }),
                    )));
                }
            },
            Value::String(s) => match parse_ruby_integer(s) {
                Some(i) => i,
                None => {
                    return Ok(call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({ "message": "Invalid position provided" }),
                    )));
                }
            },
            // `Integer(val)` raises `TypeError` (not the rescued `ArgumentError`)
            other => {
                let class = match other {
                    Value::Array(_) => "Array",
                    Value::Object(_) => "ActionController::Parameters",
                    Value::Bool(true) => "true",
                    Value::Bool(false) => "false",
                    _ => "nil",
                };
                return Err(Fallback::raised("TypeError", format!("can't convert {class} into Integer")));
            }
        };
        if pos.abs() > 1_000 {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({
                    "message": format!("Position {pos} is too high. Your dashboard cards can probably be sorted with numbers 1-5, you could even use a 0.")
                }),
            )));
        }
    }

    let mut prefs = decode_prefs_hash(user.preferences.as_deref())?;
    let mut merged = read_pref_map(pool, target_id, &prefs, "dashboard_positions").await?;
    for (k, v) in incoming {
        merged.insert(k, v);
    }

    let yaml_entries: Vec<(Yaml, Yaml)> = merged
        .iter()
        .map(|(k, v)| {
            let yv = match v {
                Value::Number(n) => Yaml::Int(n.as_i64().unwrap_or(0)),
                Value::String(s) => Yaml::Str(s.clone()),
                _ => Yaml::Nil,
            };
            (Yaml::Str(k.clone()), yv)
        })
        .collect();
    let encoded = yaml::encode(&Yaml::Hash(yaml_entries));
    let now = call.ctx.clock.now_naive();
    if merged.is_empty() {
        pref_hash_set(&mut prefs, "dashboard_positions", Yaml::Hash(vec![]));
        db::update_user_preferences(pool, target_id, &yaml::encode(&Yaml::Hash(prefs)), now).await?;
    } else {
        db::upsert_pref_value(pool, target_id, "dashboard_positions", None, &encoded).await?;
        let needs_ext = !matches!(
            pref_hash_get(&prefs, "dashboard_positions"),
            Some(Yaml::Symbol(s)) if s == "external"
        );
        if needs_ext {
            pref_hash_set(&mut prefs, "dashboard_positions", Yaml::Symbol("external".into()));
            db::update_user_preferences(pool, target_id, &yaml::encode(&Yaml::Hash(prefs)), now).await?;
        }
    }

    Ok(call.json(json!({ "dashboard_positions": merged })))
}

fn extract_positions_param(call: &Call) -> Result<Map<String, Value>, Fallback> {
    let h = match call.params.value("dashboard_positions") {
        Some(Param::Hash(h)) => h,
        None | Some(Param::Null) => return Err(Fallback::nil_method("each")),
        Some(other) => return Err(Fallback::no_method_on("each", other)),
    };

    let mut out = Map::new();
    for (k, v) in h {
        let jv = match v {
            Param::Str(s) => Value::String(s.clone()),
            Param::Num(s) => match s.parse::<i64>() {
                Ok(n) => Value::Number(n.into()),
                Err(_) => Value::String(s.clone()),
            },
            // kept for `Integer(val)`'s `TypeError` at this key's turn
            Param::List(_) => Value::Array(vec![]),
            Param::Hash(_) => Value::Object(Map::new()),
            Param::Null => Value::Null,
            Param::Bool(b) => Value::Bool(*b),
        };
        out.insert(k.clone(), jv);
    }
    Ok(out)
}

fn parse_ruby_integer(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    // Ruby's Integer("08") raises ArgumentError, handle normal base-10 ints.
    let (neg, digits) = if let Some(rest) = s.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = s.strip_prefix('+') {
        (false, rest)
    } else {
        (false, s)
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if digits.len() > 1 && digits.starts_with('0') {
        return None;
    }
    let n: i64 = digits.parse().ok()?;
    Some(if neg { -n } else { n })
}

// ============================================================================
// Course Nicknames: index, show, update, delete, clear
// ============================================================================

pub async fn nicknames_index(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, nicknames_index_action).await
}

async fn nicknames_index_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let rows = db::list_pref_values(pool, me, "course_nicknames").await?;
    let Some(page) = Page::from_params(&call.params, rows.len()) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let slice = page.slice(&rows);
    let mut parsed = Vec::with_capacity(slice.len());
    let mut cids = Vec::with_capacity(slice.len());
    for row in slice {
        let Some(sk) = row.sub_key.as_deref() else { continue };
        let Ok(cid) = sk.trim_matches('"').parse::<i64>() else {
            continue;
        };
        let val = match row.value.as_deref().filter(|v| !v.trim().is_empty()) {
            Some(raw) => match crate::api::raised::yaml(raw)? {
                Yaml::Nil => None,
                other => Some(crate::api::raised::yaml_as_json(&other)?),
            },
            None => None,
        };
        if let Some(nick) = val {
            cids.push(cid);
            parsed.push((cid, nick));
        }
    }
    let names: HashMap<i64, Option<String>> = db::course_names(pool, &cids).await?.into_iter().collect();
    let items: Vec<Value> = parsed
        .into_iter()
        .filter_map(|(cid, nick)| {
            let name = names.get(&cid)?;
            Some(json!({ "course_id": cid, "name": name, "nickname": nick }))
        })
        .collect();
    let base = format!("{}/api/v1/users/self/course_nicknames", call.origin);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(items)), &link))
}

pub async fn nicknames_show(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| nicknames_show_action(call, course_id)).await
}

async fn nicknames_show_action(call: Call, raw_cid: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let cid = super::api_find_course(&call, &raw_cid).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some((_, name, _, _, _, ws)) = db::course_basic_info(pool, &[cid]).await?.pop() else {
        return Ok(call.error(ApiError::NotFound));
    };
    if ws == "deleted" {
        return Ok(call.error(ApiError::NotFound));
    }
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(cid)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_read = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(cid)], Some(UserId(me)), "read"))
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }
    let user = db::user_prefs(pool, me).await?.ok_or(Fallback::NOT_FOUND)?;
    let prefs = decode_prefs_hash(user.preferences.as_deref())?;
    let nicks = read_all_nicknames(pool, me, &prefs).await?;
    let nick = nicks.get(&cid).cloned();
    Ok(call.json(json!({ "course_id": cid, "name": name, "nickname": nick })))
}

pub async fn nicknames_update(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| nicknames_update_action(call, course_id)).await
}

async fn nicknames_update_action(call: Call, raw_cid: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access_for_students(&call, me).await? {
        return Ok(res);
    }
    let cid = super::api_find_course(&call, &raw_cid).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some((_, name, _, _, _, ws)) = db::course_basic_info(pool, &[cid]).await?.pop() else {
        return Ok(call.error(ApiError::NotFound));
    };
    if ws == "deleted" {
        return Ok(call.error(ApiError::NotFound));
    }
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(cid)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_read = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(cid)], Some(UserId(me)), "read"))
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let nick = call.params.get("nickname").map(str::to_string);
    let Some(nick) = nick.filter(|s| !s.trim().is_empty()) else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "missing nickname" }),
        )));
    };
    if nick.chars().count() >= 60 {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "nickname too long" }),
        )));
    }

    let sub_key = cid.to_string();
    let encoded_val = yaml::encode(&Yaml::Str(nick.clone()));
    db::upsert_pref_value(pool, me, "course_nicknames", Some(&sub_key), &encoded_val).await?;

    let user = db::user_prefs(pool, me).await?.ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let mut prefs = decode_prefs_hash(user.preferences.as_deref())?;
    let is_ext = matches!(
        pref_hash_get(&prefs, "course_nicknames"),
        Some(Yaml::Symbol(s)) if s == "external"
    );
    if !is_ext {
        pref_hash_set(&mut prefs, "course_nicknames", Yaml::Symbol("external".into()));
        db::update_user_preferences(
            pool,
            me,
            &yaml::encode(&Yaml::Hash(prefs)),
            call.ctx.clock.now_naive(),
        )
        .await?;
    }

    Ok(call.json(json!({ "course_id": cid, "name": name, "nickname": nick })))
}

pub async fn nicknames_delete(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| nicknames_delete_action(call, course_id)).await
}

async fn nicknames_delete_action(call: Call, raw_cid: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access_for_students(&call, me).await? {
        return Ok(res);
    }
    let cid = super::api_find_course(&call, &raw_cid).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some((_, name, _, _, _, ws)) = db::course_basic_info(pool, &[cid]).await?.pop() else {
        return Ok(call.error(ApiError::NotFound));
    };
    if ws == "deleted" {
        return Ok(call.error(ApiError::NotFound));
    }
    let user = db::user_prefs(pool, me).await?.ok_or(Fallback::NOT_FOUND)?;
    let mut prefs = decode_prefs_hash(user.preferences.as_deref())?;
    let nicks = read_all_nicknames(pool, me, &prefs).await?;
    if !nicks.contains_key(&cid) {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": "no nickname exists for course" }),
        )));
    }
    let sub_key = cid.to_string();
    db::delete_pref_value(pool, me, "course_nicknames", Some(&sub_key)).await?;
    let is_ext = matches!(
        pref_hash_get(&prefs, "course_nicknames"),
        Some(Yaml::Symbol(s)) if s == "external"
    );
    if !is_ext {
        pref_hash_set(&mut prefs, "course_nicknames", Yaml::Symbol("external".into()));
        db::update_user_preferences(
            pool,
            me,
            &yaml::encode(&Yaml::Hash(prefs)),
            call.ctx.clock.now_naive(),
        )
        .await?;
    }
    Ok(call.json(json!({ "course_id": cid, "name": name, "nickname": Value::Null })))
}

pub async fn nicknames_clear(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, nicknames_clear_action).await
}

async fn nicknames_clear_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access_for_students(&call, me).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    db::delete_all_pref_values(pool, me, "course_nicknames").await?;
    let user = db::user_prefs(pool, me).await?.ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let mut prefs = decode_prefs_hash(user.preferences.as_deref())?;
    pref_hash_set(&mut prefs, "course_nicknames", Yaml::Hash(vec![]));
    db::update_user_preferences(
        pool,
        me,
        &yaml::encode(&Yaml::Hash(prefs)),
        call.ctx.clock.now_naive(),
    )
    .await?;
    Ok(call.json(json!({ "message": "OK" })))
}

// ============================================================================
// Favorites: courses & groups
// ============================================================================

pub async fn list_favorite_courses(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, list_favorite_courses_action).await
}

async fn list_favorite_courses_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let observee = match call.params.get("observed_user_id") {
        None => None,
        Some(raw) => {
            let obs_id: i64 = raw.trim().parse().unwrap_or(0);
            let exists = if obs_id > 0 {
                db::user_prefs(pool, obs_id).await?.is_some()
            } else {
                false
            };
            Some(if exists { obs_id } else { me })
        }
    };

    let (mut courses, _) = load_menu_courses(&call, me, observee, None).await?;
    if !courses.is_empty() && value_to_bool(&call.params, "exclude_blueprint_courses") {
        let cids: Vec<i64> = courses.iter().map(|c| c.id).collect();
        let bps: HashSet<i64> = db::blueprint_course_ids(pool, &cids).await?.into_iter().collect();
        courses.retain(|c| !bps.contains(&c.id));
    }

    if courses.is_empty() {
        return Ok(call.json(json!([])));
    }

    let includes = ruby_array(&call.params, "include");
    let excludes = ruby_array(&call.params, "exclude");
    let exclude_enrollments = excludes.iter().any(|s| s == "enrollments");
    let include_observed = includes.iter().any(|s| s == "observed_users");

    if call.params.get("sort") == Some("nickname") {
        let user = db::user_prefs(pool, me).await?.ok_or(Fallback::NOT_FOUND)?;
        let prefs = decode_prefs_hash(user.preferences.as_deref())?;
        let nicks = read_all_nicknames(pool, me, &prefs).await?;
        courses.sort_by(|a, b| {
            let na = nicks
                .get(&a.id)
                .map(String::as_str)
                .unwrap_or(a.name.as_deref().unwrap_or(""));
            let nb = nicks
                .get(&b.id)
                .map(String::as_str)
                .unwrap_or(b.name.as_deref().unwrap_or(""));
            a.primary_enrollment_rank
                .cmp(&b.primary_enrollment_rank)
                .then_with(|| ascii_natural_cmp(na, nb))
        });
    }

    let cids: Vec<i64> = courses.iter().map(|c| c.id).collect();
    let mut enrollments_by_course: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut all_enrollment_ids = Vec::new();
    if !exclude_enrollments {
        let mut has_assigned_observer: HashSet<i64> = HashSet::new();
        for (eid, cid, etype, assoc) in db::user_current_enrollments_in_courses(pool, me, &cids).await? {
            if etype == "ObserverEnrollment" && assoc.is_some() {
                has_assigned_observer.insert(cid);
            }
            enrollments_by_course.entry(cid).or_default().push(eid);
            all_enrollment_ids.push(eid);
        }
        if include_observed && !has_assigned_observer.is_empty() {
            let obs_cids: Vec<i64> = has_assigned_observer.into_iter().collect();
            for (eid, cid) in db::observed_enrollments_for_courses(pool, &obs_cids, me).await? {
                enrollments_by_course.entry(cid).or_default().push(eid);
                all_enrollment_ids.push(eid);
            }
        }
    }

    let need = Need {
        course_json: cids.clone(),
        enrollments: all_enrollment_ids,
        viewer: Some(me),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    let scope = rows.policy_scope(Some(me), call.ctx.domain_root_account.id);
    let mut perm = Perm::load(&call, &scope).await?;
    let serialized: Result<Vec<Value>, ProjectionError> = perm
        .ask(|p| {
            let view = View {
                p,
                rows: &rows,
                viewer: Some(me),
                domain_root: call.ctx.domain_root_account.id,
                origin: &call.origin,
            };
            courses
                .iter()
                .map(|c| {
                    let enr = if exclude_enrollments {
                        None
                    } else {
                        Some(enrollments_by_course.get(&c.id).map(Vec::as_slice).unwrap_or(&[]))
                    };
                    let mut obj = view.course_json(&CourseArgs {
                        course: c.id,
                        includes: &includes,
                        enrollments: enr,
                        prefer_friendly_name: true,
                    })?;
                    let c_tz_none = rows
                        .course_details
                        .get(&c.id)
                        .is_none_or(|cd| cd.time_zone.is_none());
                    let root_tz_none = rows
                        .account_details
                        .get(&c.root_account_id)
                        .is_none_or(|ad| ad.default_time_zone.is_none());
                    if c_tz_none && root_tz_none {
                        obj.insert("time_zone".into(), json!("Etc/UTC"));
                    }
                    Ok(Value::Object(obj))
                })
                .collect()
        })
        .await?;
    Ok(call.json(Value::Array(serialized?)))
}

pub async fn add_favorite_course(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| add_favorite_course_action(call, id)).await
}

async fn add_favorite_course_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let cid = super::api_find_course(&call, &raw_id).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some((_, _, _, _, root_account_id, ws)) = db::course_basic_info(pool, &[cid]).await?.pop() else {
        return Ok(call.error(ApiError::NotFound));
    };
    if ws == "deleted" {
        return Ok(call.error(ApiError::NotFound));
    }
    let now = call.ctx.clock.now_naive();
    let fav = db::create_or_find_favorite(pool, me, "Course", cid, root_account_id, now).await?;
    db::touch_user(pool, me, now).await?;
    Ok(call.json(json!({ "context_id": fav.context_id, "context_type": fav.context_type })))
}

pub async fn remove_favorite_course(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| remove_favorite_course_action(call, id)).await
}

async fn remove_favorite_course_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    // before_action :check_defaults
    if !db::has_any_favorites(pool, me).await? {
        let (menu, _) = load_menu_courses(&call, me, None, None).await?;
        for c in menu {
            let _ = db::create_or_find_favorite(pool, me, "Course", c.id, c.root_account_id, now).await?;
        }
    }
    let cid = super::api_find_course(&call, &raw_id).await?;
    let Some((_, _, _, _, _, ws)) = db::course_basic_info(pool, &[cid]).await?.pop() else {
        return Ok(call.error(ApiError::NotFound));
    };
    if ws == "deleted" {
        return Ok(call.error(ApiError::NotFound));
    }
    let res = if let Some(fav) = db::find_favorite(pool, me, "Course", cid).await? {
        db::delete_favorite(pool, fav.id).await?;
        json!({ "context_id": fav.context_id, "context_type": fav.context_type })
    } else {
        json!({})
    };
    db::touch_user(pool, me, now).await?;
    Ok(call.json(res))
}

pub async fn reset_course_favorites(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, reset_course_favorites_action).await
}

async fn reset_course_favorites_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    db::delete_favorites_by_type(pool, me, "Course").await?;
    db::touch_user(pool, me, call.ctx.clock.now_naive()).await?;
    Ok(call.json(json!({ "status": "ok" })))
}

pub async fn list_favorite_groups(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, list_favorite_groups_action).await
}

async fn list_favorite_groups_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let fav_ids = db::favorite_context_ids(pool, me, "Group").await?;
    let fav_groups = if fav_ids.is_empty() {
        vec![]
    } else {
        db::user_active_groups(pool, me, Some(&fav_ids)).await?
    };
    let groups = if !fav_groups.is_empty() {
        fav_groups
    } else {
        db::user_active_groups(pool, me, None).await?
    };
    if groups.is_empty() {
        return Ok(call.json(json!([])));
    }
    // Reuse group_json for section visibility, leaders, thumbnails and SIS fields.
    let ids: Vec<_> = groups.iter().map(|g| g.id).collect();
    let mut by_id: HashMap<_, _> = canvas_db::groups_collab_store::groups_by_ids(pool, &ids)
        .await?.into_iter().map(|row| (row.id, row)).collect();
    let rows: Vec<_> = ids.iter().filter_map(|id| by_id.remove(id)).collect();
    let out = crate::routes::groups_collab::render_groups_json(&call, &rows, &[], false, None).await?;
    Ok(call.json(json!(out)))
}

pub async fn add_favorite_groups(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| add_favorite_groups_action(call, id)).await
}

async fn add_favorite_groups_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let gid = super::api_find_group(&call, &raw_id).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(group) = db::find_group(pool, gid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let now = call.ctx.clock.now_naive();
    let fav = db::create_or_find_favorite(pool, me, "Group", gid, group.root_account_id, now).await?;
    db::touch_user(pool, me, now).await?;
    Ok(call.json(json!({ "context_id": fav.context_id, "context_type": fav.context_type })))
}

pub async fn remove_favorite_groups(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| remove_favorite_groups_action(call, id)).await
}

async fn remove_favorite_groups_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let gid = super::api_find_group(&call, &raw_id).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(_) = db::find_group(pool, gid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let res = if let Some(fav) = db::find_favorite(pool, me, "Group", gid).await? {
        db::delete_favorite(pool, fav.id).await?;
        json!({ "context_id": fav.context_id, "context_type": fav.context_type })
    } else {
        json!({})
    };
    Ok(call.json(res))
}

pub async fn reset_groups_favorites(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, reset_groups_favorites_action).await
}

async fn reset_groups_favorites_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    db::delete_favorites_by_type(pool, me, "Group").await?;
    Ok(call.json(json!({ "status": "ok" })))
}
