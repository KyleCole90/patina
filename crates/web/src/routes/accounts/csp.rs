//! `CspSettingsController` endpoints for accounts and courses:
//! `get_csp_settings`, `set_csp_setting`, `set_csp_lock`,
//! `add_domain`, `add_multiple_domains`, `remove_domain`.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::id::GlobalId;
use canvas_core::yaml::{self, Value as YVal};
use canvas_db::accounts_ext_rows::{self as edb, CourseCspRow};
use canvas_db::accounts_rows::{self as adb, AccountRow};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use super::{
    Outcome, Perm, accept_language, english, english_account, param_to_bool, require_user,
    resolve_account, status_json, strip_json, unauthorized,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};

pub async fn get_account_csp(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve(app, req, move |call| get_account_csp_inner(call, account_id, al)).await
}

pub async fn set_account_csp(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve_json(app, req, move |call| set_account_csp_inner(call, account_id, al)).await
}

pub async fn set_account_csp_lock(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve_json(app, req, move |call| set_account_csp_lock_inner(call, account_id, al)).await
}

pub async fn add_domain(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve_json(app, req, move |call| add_domain_inner(call, account_id, al)).await
}

pub async fn add_multiple_domains(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve_json(app, req, move |call| add_multiple_domains_inner(call, account_id, al)).await
}

pub async fn remove_domain(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve_json(app, req, move |call| remove_domain_inner(call, account_id, al)).await
}

pub async fn get_course_csp(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve(app, req, move |call| get_course_csp_inner(call, course_id, al)).await
}

pub async fn set_course_csp(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    api::serve_json(app, req, move |call| set_course_csp_inner(call, course_id, al)).await
}

async fn get_account_csp_inner(call: Call, account_id: String, al: Option<String>) -> Outcome {
    english(&call, al.as_deref()).await?;

    let account = match resolve_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(r) => return Ok(r),
    };
    english_account(&call, account.id).await?;
    if let Some(r) = require_user(&call)? {
        return Ok(r);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id), AccountId(account.resolved_root_account_id())],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    if !perm
        .ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "read_as_admin"))
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let body = build_account_csp_json(&call, &account).await?;
    Ok(call.json(Value::Object(body)))
}

async fn set_account_csp_inner(call: Call, account_id: String, al: Option<String>) -> Outcome {
    english(&call, al.as_deref()).await?;

    let account = match resolve_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(r) => return Ok(r),
    };
    english_account(&call, account.id).await?;
    if let Some(r) = require_user(&call)? {
        return Ok(r);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id), AccountId(account.resolved_root_account_id())],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    if !perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(account.id)),
                Some(UserId(me)),
                "manage_account_settings",
            )
        })
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let state = load_account_csp_state(pool, &account).await?;
    let status = call.params.get("status").unwrap_or("");
    if matches!(status, "enabled" | "disabled") && state.inherited && state.locked {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "message": "cannot set when locked by parent account" }),
        ));
    }

    let now = call.ctx.clock.now_naive();
    let new_yaml = match status {
        "enabled" => set_account_csp_value(account.settings.as_deref(), true, account.id)?,
        "disabled" => set_account_csp_value(account.settings.as_deref(), false, account.id)?,
        "inherited" => delete_account_csp_setting(account.settings.as_deref())?,
        _ => {
            return Ok(status_json(
                &call,
                StatusCode::BAD_REQUEST,
                json!({ "message": "invalid setting" }),
            ));
        }
    };

    adb::update_account_settings(pool, account.id, &new_yaml, now).await?;
    // `after_save :invalidate_caches_if_changed` (an inheritable setting)
    invalidate_csp_caches(pool, account.id, account.settings.as_deref(), &new_yaml, now).await?;

    let updated = adb::find_account(pool, account.id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let body = build_account_csp_json(&call, &updated).await.map_err(Fallback::after_write)?;
    Ok(call.json(Value::Object(body)))
}

async fn set_account_csp_lock_inner(call: Call, account_id: String, al: Option<String>) -> Outcome {
    english(&call, al.as_deref()).await?;

    let account = match resolve_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(r) => return Ok(r),
    };
    english_account(&call, account.id).await?;
    if let Some(r) = require_user(&call)? {
        return Ok(r);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id), AccountId(account.resolved_root_account_id())],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    if !perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(account.id)),
                Some(UserId(me)),
                "manage_account_settings",
            )
        })
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let state = load_account_csp_state(pool, &account).await?;
    if state.inherited {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "message": "CSP must be explicitly set on this account" }),
        ));
    }
    let locked_val = match call.params.require("settings_locked") {
        Ok(v) => v,
        Err(e) => return Ok(call.error(e)),
    };
    let locked = param_to_bool(Some(locked_val))?;
    let new_yaml = set_account_csp_locked(account.settings.as_deref(), locked)?;
    let now = call.ctx.clock.now_naive();
    adb::update_account_settings(pool, account.id, &new_yaml, now).await?;
    // `after_save :invalidate_caches_if_changed` (an inheritable setting)
    invalidate_csp_caches(pool, account.id, account.settings.as_deref(), &new_yaml, now).await?;

    let updated = adb::find_account(pool, account.id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let body = build_account_csp_json(&call, &updated).await.map_err(Fallback::after_write)?;
    Ok(call.json(Value::Object(body)))
}

async fn add_domain_inner(call: Call, account_id: String, al: Option<String>) -> Outcome {
    english(&call, al.as_deref()).await?;

    let account = match resolve_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(r) => return Ok(r),
    };
    english_account(&call, account.id).await?;
    if let Some(r) = require_user(&call)? {
        return Ok(r);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id), AccountId(account.resolved_root_account_id())],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    if !perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(account.id)),
                Some(UserId(me)),
                "manage_account_settings",
            )
        })
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let dom_param = match call.params.require("domain") {
        Ok(v) => v,
        Err(e) => return Ok(call.error(e)),
    };
    let Param::Str(domain) = dom_param else {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "message": "invalid domain" }),
        ));
    };
    if domain.is_empty() || domain.chars().count() > 255 || !is_valid_ruby_uri(domain) {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "message": "invalid domain" }),
        ));
    }
    let pool = call.ctx.app.db.default_pool();
    edb::upsert_csp_domain(
        pool,
        account.id,
        &domain.to_ascii_lowercase(),
        call.ctx.clock.now_naive(),
    )
    .await?;
    let mut list = edb::active_csp_domains(pool, account.id).await?;
    list.sort();
    Ok(call.json(json!({ "current_account_whitelist": list })))
}

async fn add_multiple_domains_inner(call: Call, account_id: String, al: Option<String>) -> Outcome {
    english(&call, al.as_deref()).await?;

    let account = match resolve_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(r) => return Ok(r),
    };
    english_account(&call, account.id).await?;
    if let Some(r) = require_user(&call)? {
        return Ok(r);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id), AccountId(account.resolved_root_account_id())],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    if !perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(account.id)),
                Some(UserId(me)),
                "manage_account_settings",
            )
        })
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let list = match call.params.require("domains") {
        Ok(Param::List(l)) => l,
        // `Parameters#reject` yields the keys; `each` then yields `[key, value]`
        // pairs, which `add_domain!` can't `downcase`.
        Ok(p @ Param::Hash(h)) => {
            return Err(if h.keys().any(|k| !is_valid_ruby_uri(k)) {
                Fallback::no_method_on("join", p)
            } else {
                Fallback::no_method_on("downcase", &Param::List(Vec::new()))
            });
        }
        Ok(other) => return Err(Fallback::no_method_on("reject", other)),
        Err(e) => return Ok(call.error(e)),
    };
    // `URI.parse` raises `InvalidURIError` on anything but a string, so a
    // non-string item is always reported invalid, as `Array#join` prints it.
    let invalid: Vec<String> = list
        .iter()
        .filter(|item| !matches!(item, Param::Str(d) if is_valid_ruby_uri(d)))
        .map(ruby_join_s)
        .collect();
    let domains: Vec<String> = list.iter().filter_map(|i| i.text().map(str::to_string)).collect();
    if !invalid.is_empty() {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "message": format!("invalid domains: {}", invalid.join(", ")) }),
        ));
    }
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let mut failed: Vec<&str> = Vec::new();
    for d in &domains {
        if d.trim().is_empty() || d.chars().count() > 255 {
            failed.push(d.as_str());
        } else {
            edb::upsert_csp_domain(pool, account.id, &d.to_ascii_lowercase(), now).await?;
        }
    }
    if !failed.is_empty() {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "message": format!("failed adding some domains: {}", failed.join(", ")) }),
        ));
    }
    let mut active = edb::active_csp_domains(pool, account.id).await?;
    active.sort();
    Ok(call.json(json!({ "current_account_whitelist": active })))
}

async fn remove_domain_inner(call: Call, account_id: String, al: Option<String>) -> Outcome {
    english(&call, al.as_deref()).await?;

    let account = match resolve_account(&call, &account_id).await? {
        Ok(a) => a,
        Err(r) => return Ok(r),
    };
    english_account(&call, account.id).await?;
    if let Some(r) = require_user(&call)? {
        return Ok(r);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id), AccountId(account.resolved_root_account_id())],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    if !perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(account.id)),
                Some(UserId(me)),
                "manage_account_settings",
            )
        })
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let dom_param = match call.params.require("domain") {
        Ok(v) => v,
        Err(e) => return Ok(call.error(e)),
    };
    let Param::Str(domain) = dom_param else {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "message": "invalid domain" }),
        ));
    };
    let pool = call.ctx.app.db.default_pool();
    edb::soft_delete_csp_domain(
        pool,
        account.id,
        &domain.to_ascii_lowercase(),
        call.ctx.clock.now_naive(),
    )
    .await?;
    let mut active = edb::active_csp_domains(pool, account.id).await?;
    active.sort();
    Ok(call.json(json!({ "current_account_whitelist": active })))
}

async fn get_course_csp_inner(call: Call, course_id: String, al: Option<String>) -> Outcome {
    english(&call, al.as_deref()).await?;

    let Some(cid) = GlobalId::parse(strip_json(&course_id)).map(|g| g.0) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(course) = edb::find_course_csp(pool, cid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Some(r) = require_user(&call)? {
        return Ok(r);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    if !perm
        .ask(|p| {
            p.facts
                .courses
                .get(&CourseId(course.id))
                .is_some_and(|c| p.grants(c, Some(UserId(me)), "read_as_admin"))
        })
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let body = build_course_csp_json(&call, &course).await?;
    Ok(call.json(Value::Object(body)))
}

async fn set_course_csp_inner(call: Call, course_id: String, al: Option<String>) -> Outcome {
    english(&call, al.as_deref()).await?;

    let Some(cid) = GlobalId::parse(strip_json(&course_id)).map(|g| g.0) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(course) = edb::find_course_csp(pool, cid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if let Some(r) = require_user(&call)? {
        return Ok(r);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    if !perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(course.account_id)),
                Some(UserId(me)),
                "manage_account_settings",
            )
        })
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let account = adb::find_account(pool, course.account_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let acct_state = load_account_csp_state(pool, &account).await?;
    let course_disabled = course_csp_disabled(course.settings.as_deref());
    let course_inherited = acct_state.locked || !course_disabled;

    let status = call.params.get("status").unwrap_or("");
    if matches!(status, "enabled" | "disabled") && course_inherited && acct_state.locked {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "message": "cannot set when locked by parent account" }),
        ));
    }

    let new_disabled = match status {
        "enabled" => {
            if acct_state.enabled {
                false
            } else {
                return Ok(status_json(
                    &call,
                    StatusCode::BAD_REQUEST,
                    json!({ "message": "must be enabled on account-level first" }),
                ));
            }
        }
        "disabled" => true,
        "inherited" => false,
        _ => {
            return Ok(status_json(
                &call,
                StatusCode::BAD_REQUEST,
                json!({ "message": "invalid setting" }),
            ));
        }
    };

    let new_yaml = set_course_csp_disabled(course.settings.as_deref(), new_disabled)?;
    edb::update_course_settings_yaml(
        pool,
        course.id,
        Some(&new_yaml),
        call.ctx.clock.now_naive(),
    )
    .await?;
    let updated = edb::find_course_csp(pool, course.id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let body = build_course_csp_json(&call, &updated)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    Ok(call.json(Value::Object(body)))
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

struct AccountCspState {
    enabled: bool,
    csp_account_id: i64,
    inherited: bool,
    locked: bool,
}

async fn load_account_csp_state(
    pool: &canvas_db::PgPool,
    account: &AccountRow,
) -> Result<AccountCspState, Fallback> {
    let mut chain = adb::account_chain(pool, account.id).await?;
    // `account_chain` returns [self, parent, ..., root]; reverse to walk root -> self
    chain.reverse();

    let mut chosen: Option<(bool, Option<i64>, bool)> = None;
    for a in &chain {
        let Some(parsed) = parse_csp_inherited_data(a.settings.as_deref())? else {
            continue;
        };
        chosen = Some(parsed);
        if parsed.2 {
            break;
        }
    }

    let (enabled, csp_acct_id, locked) = match chosen {
        Some((en, acct_id, lk)) => (en, acct_id, lk),
        None => (false, None, false),
    };
    let inherited = csp_acct_id != Some(account.id);
    Ok(AccountCspState {
        enabled,
        csp_account_id: csp_acct_id.unwrap_or(account.id),
        inherited,
        locked,
    })
}

fn parse_csp_inherited_data(
    settings_yaml: Option<&str>,
) -> Result<Option<(bool, Option<i64>, bool)>, Fallback> {
    let Some(s) = settings_yaml else {
        return Ok(None);
    };
    if s.trim().is_empty() {
        return Ok(None);
    }
    let parsed = crate::api::raised::yaml(s)?;
    let Some(data) = parsed.get("csp_inherited_data") else {
        return Ok(None);
    };
    let locked = data.get("locked").and_then(YVal::as_bool).unwrap_or(false);
    let (enabled, acct_id) = match data.get("value").and_then(YVal::as_array) {
        Some(items) if items.len() == 2 => (
            items[0].as_bool().unwrap_or(false),
            items[1].as_i64(),
        ),
        _ => (false, None),
    };
    Ok(Some((enabled, acct_id, locked)))
}

fn set_account_csp_value(
    settings_yaml: Option<&str>,
    enabled: bool,
    account_id: i64,
) -> Result<String, Fallback> {
    let mut pairs = parse_yaml_hash_pairs(settings_yaml)?;
    let mut inner: Vec<(YVal, YVal)> = pairs
        .iter()
        .find(|(k, _)| matches!(k, YVal::Symbol(s) | YVal::Str(s) if s == "csp_inherited_data"))
        .and_then(|(_, v)| v.as_hash().map(|h| h.to_vec()))
        .unwrap_or_default();
    let val = YVal::Array(vec![YVal::Bool(enabled), YVal::Int(account_id)]);
    upsert_sym(&mut inner, "value", val);
    upsert_sym(&mut pairs, "csp_inherited_data", YVal::Hash(inner));
    Ok(yaml::encode(&YVal::Hash(pairs)))
}

fn set_account_csp_locked(settings_yaml: Option<&str>, locked: bool) -> Result<String, Fallback> {
    let mut pairs = parse_yaml_hash_pairs(settings_yaml)?;
    let mut inner: Vec<(YVal, YVal)> = pairs
        .iter()
        .find(|(k, _)| matches!(k, YVal::Symbol(s) | YVal::Str(s) if s == "csp_inherited_data"))
        .and_then(|(_, v)| v.as_hash().map(|h| h.to_vec()))
        // `set_csp_locked!`: `raise "csp not explicitly set"`, before the save.
        .ok_or_else(|| Fallback::raised("RuntimeError", "csp not explicitly set".into()))?;
    upsert_sym(&mut inner, "locked", YVal::Bool(locked));
    upsert_sym(&mut pairs, "csp_inherited_data", YVal::Hash(inner));
    Ok(yaml::encode(&YVal::Hash(pairs)))
}

fn delete_account_csp_setting(settings_yaml: Option<&str>) -> Result<String, Fallback> {
    let mut pairs = parse_yaml_hash_pairs(settings_yaml)?;
    pairs.retain(|(k, _)| !matches!(k, YVal::Symbol(s) | YVal::Str(s) if s == "csp_inherited_data"));
    Ok(yaml::encode(&YVal::Hash(pairs)))
}

fn course_csp_disabled(settings_yaml: Option<&str>) -> bool {
    let Some(s) = settings_yaml else { return false };
    yaml::decode(s)
        .ok()
        .and_then(|v| v.get("csp_disabled").and_then(YVal::as_bool))
        .unwrap_or(false)
}

fn set_course_csp_disabled(settings_yaml: Option<&str>, disabled: bool) -> Result<String, Fallback> {
    let mut pairs = parse_yaml_hash_pairs(settings_yaml)?;
    upsert_sym(&mut pairs, "csp_disabled", YVal::Bool(disabled));
    Ok(yaml::encode(&YVal::Hash(pairs)))
}

fn parse_yaml_hash_pairs(raw: Option<&str>) -> Result<Vec<(YVal, YVal)>, Fallback> {
    match raw {
        Some(s) if !s.trim().is_empty() => match crate::api::raised::yaml(s)? {
            YVal::Hash(h) | YVal::HashWithIndifferentAccess(h) => Ok(h),
            YVal::Nil => Ok(Vec::new()),
            // `serialize :settings, type: Hash`
            _ => Err(Fallback::raised(
                "ActiveRecord::SerializationTypeMismatch",
                "Attribute was supposed to be a Hash".into(),
            )),
        },
        _ => Ok(Vec::new()),
    }
}

fn upsert_sym(pairs: &mut Vec<(YVal, YVal)>, key: &str, val: YVal) {
    if let Some(pos) = pairs
        .iter()
        .position(|(k, _)| matches!(k, YVal::Symbol(s) | YVal::Str(s) if s == key))
    {
        pairs[pos].1 = val;
    } else {
        pairs.push((YVal::Symbol(key.into()), val));
    }
}

async fn invalidate_csp_caches(
    pool: &canvas_db::PgPool,
    account_id: i64,
    old: Option<&str>,
    new: &str,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let old = super::web_update::parse_settings_entries(old).map_err(Fallback::after_write)?;
    let new = super::web_update::parse_settings_entries(Some(new)).map_err(Fallback::after_write)?;
    super::web_update::invalidate_inherited_caches(pool, account_id, false, false, &old, &new, now)
        .await
        .map_err(Fallback::after_write)
}

async fn build_account_csp_json(
    call: &Call,
    account: &AccountRow,
) -> Result<Map<String, Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let chain_ids: Vec<i64> = adb::account_chain(pool, account.id)
        .await?
        .into_iter()
        .map(|a| a.id)
        .collect();
    let tools = tool_domains(call, None, &chain_ids).await?;

    let state = load_account_csp_state(pool, account).await?;
    let mut obj = Map::new();
    obj.insert("enabled".into(), state.enabled.into());
    obj.insert("inherited".into(), state.inherited.into());
    obj.insert("settings_locked".into(), state.locked.into());

    if state.enabled {
        let mut eff = edb::active_csp_domains(pool, state.csp_account_id).await?;
        let host = default_account_host(call);
        if !host.is_empty() {
            eff.push(host);
        }
        if let Some(global_wl) = edb::setting_get(pool, "csp.global_whitelist").await? {
            for part in global_wl.split(',') {
                let t = part.trim();
                if !t.is_empty() {
                    eff.push(t.to_string());
                }
            }
        }
        eff.extend(tools.iter().map(|(d, _)| d.clone()));
        eff.sort();
        eff.dedup();
        obj.insert(
            "effective_whitelist".into(),
            Value::Array(eff.into_iter().map(Value::String).collect()),
        );
    }

    let mut tw = Map::new();
    for (domain, ts) in &tools {
        let list = ts.iter().map(|t| json!({ "id": t.id, "name": t.name, "account_id": t.context_id })).collect();
        tw.insert(domain.clone(), Value::Array(list));
    }
    obj.insert("tools_whitelist".into(), Value::Object(tw));
    let mut current_wl = edb::active_csp_domains(pool, account.id).await?;
    current_wl.sort();
    obj.insert(
        "current_account_whitelist".into(),
        Value::Array(current_wl.into_iter().map(Value::String).collect()),
    );
    Ok(obj)
}

async fn build_course_csp_json(
    call: &Call,
    course: &CourseCspRow,
) -> Result<Map<String, Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let account = adb::find_account(pool, course.account_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let chain_ids: Vec<i64> = adb::account_chain(pool, account.id)
        .await?
        .into_iter()
        .map(|a| a.id)
        .collect();

    let acct_state = load_account_csp_state(pool, &account).await?;
    let disabled = course_csp_disabled(course.settings.as_deref());
    let inherited = acct_state.locked || !disabled;
    let enabled = acct_state.enabled && inherited;

    let mut obj = Map::new();
    obj.insert("enabled".into(), enabled.into());
    obj.insert("inherited".into(), inherited.into());
    obj.insert("settings_locked".into(), acct_state.locked.into());

    if enabled {
        let tools = tool_domains(call, Some(course.id), &chain_ids).await?;
        let mut eff = edb::active_csp_domains(pool, acct_state.csp_account_id).await?;
        let host = default_account_host(call);
        if !host.is_empty() {
            eff.push(host);
        }
        if let Some(global_wl) = edb::setting_get(pool, "csp.global_whitelist").await? {
            for part in global_wl.split(',') {
                let t = part.trim();
                if !t.is_empty() {
                    eff.push(t.to_string());
                }
            }
        }
        eff.extend(tools.iter().map(|(d, _)| d.clone()));
        eff.sort();
        eff.dedup();
        obj.insert(
            "effective_whitelist".into(),
            Value::Array(eff.into_iter().map(Value::String).collect()),
        );
    }
    Ok(obj)
}

fn default_account_host(call: &Call) -> String {
    if call.ctx.app.test_mode {
        "localhost".into()
    } else {
        call.origin
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .to_string()
    }
}

/// How `Array#join(", ")` prints one param item: nested lists join in
/// place.
fn ruby_join_s(p: &Param) -> String {
    match p {
        Param::List(items) => items.iter().map(ruby_join_s).collect::<Vec<_>>().join(", "),
        p => p.ruby_to_s(),
    }
}

fn is_valid_ruby_uri(s: &str) -> bool {
    if s.is_empty() {
        return true;
    }
    if s.matches('#').count() > 1 {
        return false;
    }
    let bytes = s.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'%' {
            if i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit()
            {
                return false;
            }
        }
    }
    !s.chars().any(|c| {
        c.is_ascii_control()
            || c.is_whitespace()
            || matches!(c, '<' | '>' | '"' | '{' | '}' | '|' | '\\' | '^' | '`')
    })
}

/// `csp_tools_grouped_by_domain` (the account's tools), then for a course
/// its own (`cached_tool_domains`): each tool's `Csp::Domain.domains_for_tool`,
/// keyed in the order the tools come back. `account_chain` runs self to root.
async fn tool_domains(
    call: &Call,
    course_id: Option<i64>,
    account_chain: &[i64],
) -> Result<Vec<(String, Vec<canvas_db::csp_tools::CspTool>)>, Fallback> {
    use canvas_db::csp_tools;
    let pool = call.ctx.app.db.default_pool();
    let mut tools = csp_tools::tools_for(pool, "Account", account_chain).await?;
    // `filter_by_unavailable_context_controls`: under the root's
    // `lti_registrations_next`, 1.3 tools need an available deployment
    if tools.iter().any(|t| t.lti_version.as_deref() != Some("1.1")) {
        if let Some(&root) = account_chain.last() {
            if registrations_next(call, root).await? {
                let mut paths = Vec::with_capacity(account_chain.len());
                let mut path = String::new();
                for a in account_chain.iter().rev() {
                    path.push_str(&format!("a{a}."));
                    paths.push(path.clone());
                }
                let available = canvas_db::nav_tabs::available_deployment_ids(pool, &paths).await?;
                tools.retain(|t| t.lti_version.as_deref() == Some("1.1") || available.contains(&t.id));
            }
        }
    }
    if let Some(cid) = course_id {
        tools.extend(csp_tools::tools_for(pool, "Course", &[cid]).await?);
    }
    let mut out: Vec<(String, Vec<csp_tools::CspTool>)> = Vec::new();
    for tool in tools {
        // `ApplicationController.test_cluster?` is false, so no
        // `environments` overrides apply
        let base = match tool.domain.as_deref() {
            Some(d) => url_host(d)?.unwrap_or_else(|| d.to_string()),
            None => match tool.url.as_deref() {
                Some(u) => match url_host(u)? {
                    Some(h) => h,
                    None => continue,
                },
                None => continue,
            },
        };
        let base = base.to_lowercase();
        for domain in [base.clone(), format!("*.{base}")] {
            match out.iter_mut().find(|(d, _)| *d == domain) {
                Some((_, ts)) => ts.push(tool.clone()),
                None => out.push((domain, vec![tool.clone()])),
            }
        }
    }
    Ok(out)
}

async fn registrations_next(call: &Call, root: i64) -> Result<bool, Fallback> {
    let env = canvas_flags::Env {
        pool: call.ctx.app.db.default_pool(),
        registry: &call.ctx.app.flags,
        site_admin_id: Some(crate::site_admin::id(&call.ctx).await?),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let target = canvas_flags::Target::account(&env, root).await.map_err(crate::api::raised::db_err)?;
    env.feature_enabled(&target, "lti_registrations_next").await.map_err(crate::routes::courses::flag_error)
}

/// `Csp::Domain.domain_from_url`: `Addressable::URI.parse(url).normalize.host`,
/// `None` where that raises (rescued) or finds no host.
fn url_host(s: &str) -> Result<Option<String>, Fallback> {
    // RFC 3986 appendix B: `^(([^:/?#]+):)?(//([^/?#]*))?([^?#]*)...`
    let (scheme, rest) = match s.find([':', '/', '?', '#']) {
        Some(i) if i > 0 && s.as_bytes()[i] == b':' => (Some(&s[..i]), &s[i + 1..]),
        _ => (None, s),
    };
    if let Some(sc) = scheme {
        let mut cs = sc.chars();
        let valid = cs.next().is_some_and(|c| c.is_ascii_alphabetic())
            && cs.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
        if !valid {
            return Ok(None); // "Invalid scheme format"
        }
    }
    let Some(after) = rest.strip_prefix("//") else { return Ok(None) };
    let end = after.find(['/', '?', '#']).unwrap_or(after.len());
    let authority = &after[..end];
    let path_empty = !after[end..].starts_with('/');
    // userinfo: `^([^\[\]]*)@`
    let bracket = authority.find(['[', ']']).unwrap_or(authority.len());
    let host_port = match authority[..bracket].rfind('@') {
        Some(i) => &authority[i + 1..],
        None => authority,
    };
    // port: `:([^:@\[\]]*?)$`
    let host = match host_port.rfind(':') {
        Some(i) if !host_port[i + 1..].contains(['@', '[', ']']) => {
            let port = &host_port[i + 1..];
            if !port.bytes().all(|b| b.is_ascii_digit()) {
                return Ok(None); // "Invalid port number"
            }
            &host_port[..i]
        }
        _ => host_port,
    };
    if host.contains(['<', '>', '{', '}', '/', '\\', '?', '#', '@', '"']) || host.chars().any(char::is_whitespace) {
        return Ok(None); // "Invalid character in host"
    }
    if let Some(inner) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        if !inner.chars().all(|c| c.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:".contains(c)) {
            return Ok(None);
        }
    }
    const IP_BASED: [&str; 13] = [
        "http", "https", "ftp", "tftp", "sftp", "ssh", "svn+ssh", "telnet", "nntp", "gopher", "wais", "ldap", "prospero",
    ];
    if host.is_empty() && path_empty && scheme.is_some_and(|sc| IP_BASED.contains(&sc.to_ascii_lowercase().as_str())) {
        return Ok(None); // "Absolute URI missing hierarchical segment"
    }
    if host.trim().is_empty() {
        return Ok(Some(String::new()));
    }
    // `normalized_host`: unencode, IDNA, one trailing dot off, then
    // `normalize_component` (unencode again, encode outside the HOST class)
    let mut first = unencode(&host.trim().to_lowercase());
    if first.len() > 1 && first.ends_with('.') && !first.ends_with("..") {
        first.pop();
    }
    let h = unencode(&first);
    if !first.is_ascii() || !h.is_ascii() {
        return Err(Fallback("csp_settings tool url with an IDNA host"));
    }
    let mut out = String::with_capacity(h.len());
    for b in h.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=[:]".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    Ok(Some(out))
}

/// `Addressable::URI.unencode_component`: each `%XX` to its byte.
fn unencode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("00");
            out.push(u8::from_str_radix(hex, 16).unwrap_or(0));
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
