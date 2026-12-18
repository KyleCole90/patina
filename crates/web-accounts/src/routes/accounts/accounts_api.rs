//! `AccountsController` API actions & `SubAccountsController` write actions:
//! `index`, `horizon_accounts`, `manageable_accounts`, `course_accounts`,
//! `show`, `show_settings`, `environment`, `permissions`, `sub_accounts`,
//! `manually_created_courses_account`, `acceptable_use_policy`, `update` (API),
//! plus `sub_accounts#{create,destroy}`.

use std::collections::{BTreeSet, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::accounts_ext_rows as xdb;
use canvas_db::accounts_rows::{self as adb, AccountRow};
use canvas_policy::Model;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use canvas_serializers::{Need, Rows};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
use crate::routes::accounts::{
    Outcome, Perm, accept_language, apply_test_mode_default_tz, build_account_json, english,
    english_account, account_json_includes, generate_uuid,
    paginate_bookmarked_accounts, param_to_bool, reject_student_view,
    require_user, resolve_account, ruby_array, status_json, strip_json, unauthorized,
    validate_time_zone, view,
};

const MB: i64 = 1_000_000;
const MAX_QUOTA_MB: i64 = (1_i64 << 62) / MB;
const SIS_ASSIGNMENT_NAME_LENGTH_DEFAULT: i64 = 255;

pub async fn index(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| index_action(call, lang)).await
}

pub async fn horizon_accounts(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| horizon_accounts_action(call, lang)).await
}

pub async fn manageable_accounts(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| manageable_accounts_action(call, lang)).await
}

pub async fn course_accounts(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| course_accounts_action(call, lang)).await
}

pub async fn show(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| show_action(call, id, lang)).await
}

pub async fn show_settings(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| show_settings_action(call, account_id, lang)).await
}

pub async fn environment(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| environment_action(call, lang)).await
}

pub async fn permissions(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| permissions_action(call, account_id, lang)).await
}

pub async fn sub_accounts(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| sub_accounts_action(call, account_id, lang)).await
}

pub async fn manually_created_courses_account(
    State(app): State<AppState>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        manually_created_courses_account_action(call, lang)
    })
    .await
}

pub async fn acceptable_use_policy(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| acceptable_use_policy_action(call, lang)).await
}

pub async fn update(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| update_api_action(call, id, lang)).await
}

pub async fn create_sub_account(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        create_sub_account_action(call, account_id, lang)
    })
    .await
}

pub async fn destroy_sub_account(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        destroy_sub_account_action(call, account_id, id, lang)
    })
    .await
}

pub async fn create_sub_account_web(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        create_sub_account_action(call, account_id, lang)
    })
    .await
}

/// `GET /accounts/:account_id/sub_accounts/:id` (`sub_accounts#show`): JSON
/// outside `/api`. Its errors render HTML there (the login redirect, the 401
/// and 404 pages), so only a logged-in JSON request is served here.
pub async fn sub_account_show_web(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let json = req.uri().path().ends_with(".json")
        || req
            .headers()
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|a| a.starts_with("application/json"));
    let xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    api::serve(app, req, move |call| async move {
        let res = crate::routes::auth::login_redirect::web_not_found(sub_account_show_action(call, account_id, id, json, lang).await?)?;
        Ok(crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res))
    })
    .await
}

async fn sub_account_show_action(call: Call, raw_account: String, raw_id: String, json: bool, lang: Option<String>) -> Outcome {
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }

    english(&call, lang.as_deref()).await?;
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return if json { Ok(res) } else { Err(Fallback::NOT_FOUND) },
    };
    english_account(&call, account.id).await?;
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    // `require_account_management`
    let can_manage = perm
        .ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "manage_account_settings"))
        .await?;
    if !can_manage {
        return if json {
            Ok(unauthorized(&call))
        } else {
            Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
                page_no_cache: true,
                ..crate::page::error_pages::ErrorAt::new("Account", account.id, None)
            }))
        };
    }
    // `subaccount_or_self(params[:id])`: `to_i`, then `find_child`
    let sub_id = crate::api::paginate::ruby_to_i(strip_json(&raw_id));
    if sub_id != account.id {
        let chain = adb::account_chain(pool, sub_id).await?;
        if chain.is_empty() || !chain.iter().any(|a| a.id == account.id) {
            return if json {
                Ok(call.error(ApiError::NotFound))
            } else {
                Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new(
                    "Account",
                    account.id,
                    None,
                )))
            };
        }
    }
    let one = |a: &adb::AccountCounts| {
        json!({ "account": { "id": a.id, "name": a.name, "course_count": a.course_count, "sub_account_count": a.sub_account_count } })
    };
    let Some(row) = adb::account_counts(pool, sub_id).await? else {
        return if json {
            Ok(call.error(ApiError::NotFound))
        } else {
            Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new(
                "Account",
                account.id,
                None,
            )))
        };
    };
    let subs: Vec<Value> = adb::sub_account_counts(pool, sub_id).await?.iter().map(one).collect();
    let mut out = one(&row);
    out["account"]["sub_accounts"] = Value::Array(subs);
    Ok(call.json(out))
}

pub async fn destroy_sub_account_web(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        destroy_sub_account_action(call, account_id, id, lang)
    })
    .await
}

pub async fn update_sub_account_web(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let json = req.uri().path().ends_with(".json")
        || (xhr
            && req
                .headers()
                .get(header::ACCEPT)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|a| a.starts_with("application/json")));
    api::serve_json(app, req, move |call| async move {
        let res = update_sub_account_action(call, account_id, id, json, lang).await?;
        Ok(crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res))
    })
    .await
}

async fn update_sub_account_action(
    call: Call,
    raw_account: String,
    raw_id: String,
    json_req: bool,
    lang: Option<String>,
) -> Outcome {
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    english(&call, lang.as_deref()).await?;
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => {
            return if json_req { Ok(res) } else { Err(Fallback::NOT_FOUND) };
        }
    };
    english_account(&call, account.id).await?;
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_manage = perm
        .ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "manage_account_settings"))
        .await?;
    if !can_manage {
        return if json_req {
            Ok(unauthorized(&call))
        } else {
            Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
                page_no_cache: true,
                ..crate::page::error_pages::ErrorAt::new("Account", account.id, None)
            }))
        };
    }

    let clean_id = strip_json(&raw_id);
    let sub_id = crate::api::paginate::ruby_to_i(clean_id);
    let sub = if sub_id == account.id {
        account.clone()
    } else {
        let chain = adb::account_chain(pool, sub_id).await?;
        if chain.is_empty() || !chain.iter().any(|a| a.id == account.id) {
            return if json_req {
                Ok(call.error(ApiError::NotFound))
            } else {
                Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new(
                    "Account",
                    account.id,
                    None,
                )))
            };
        }
        chain.into_iter().next().unwrap()
    };

    // `params[:account].delete(:parent_account_id)`
    let Some(account_param) = call.params.value("account") else {
        return Err(Fallback::nil_method("delete"));
    };
    let Param::Hash(am) = account_param else {
        return match account_param {
            Param::Null => Err(Fallback::nil_method("delete")),
            // `String#delete` takes strings only
            Param::Str(_) => Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into String".into())),
            // `Array#delete` is fine; `account_params` then requires and permits
            Param::List(l) if l.is_empty() => Err(Fallback::PARAMETER_MISSING),
            Param::List(_) => Err(Fallback::no_method_on("permit", account_param)),
            other => Err(Fallback::no_method_on("delete", other)),
        };
    };

    let new_name = match am.get("name") {
        None => sub.name.clone(),
        Some(Param::Null) => None,
        Some(p) => Some(param_to_ruby_str(p)),
    };
    let parse_quota_mb = |key: &str, cur: Option<i64>| -> Option<i64> {
        match am.get(key) {
            None => cur,
            Some(Param::Null) => None,
            Some(p) => {
                let s = param_to_ruby_str(p);
                let n = crate::api::paginate::ruby_to_i(&s);
                if n > 0 { Some(n.saturating_mul(MB)) } else { None }
            }
        }
    };
    let new_dq = parse_quota_mb("default_storage_quota_mb", sub.default_storage_quota);
    let new_uq = parse_quota_mb("default_user_storage_quota_mb", sub.default_user_storage_quota);
    let new_gq = parse_quota_mb("default_group_storage_quota_mb", sub.default_group_storage_quota);

    if let Some(ref n) = new_name {
        if n.chars().count() > 255 {
            return Ok(status_json(
                &call,
                StatusCode::BAD_REQUEST,
                json!({
                    "name": [{
                        "attribute": "name",
                        "type": "too_long",
                        "message": "is too long (maximum is 255 characters)"
                    }]
                }),
            ));
        }
    }

    let changed = new_name != sub.name
        || new_dq != sub.default_storage_quota
        || new_uq != sub.default_user_storage_quota
        || new_gq != sub.default_group_storage_quota;
    if changed {
        let now = call.ctx.clock.now_naive();
        let new_stuck = if new_name != sub.name {
            let mut set: BTreeSet<String> = sub
                .stuck_sis_fields
                .as_deref()
                .unwrap_or("")
                .split(',')
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
            set.insert("name".to_string());
            Some(set.into_iter().collect::<Vec<_>>().join(","))
        } else {
            sub.stuck_sis_fields.clone()
        };
        adb::update_sub_account(pool, sub.id, new_name.as_deref(), new_dq, new_uq, new_gq, new_stuck.as_deref(), now)
            .await?;
        let dq_changed = new_dq != sub.default_storage_quota;
        let gq_changed = new_gq != sub.default_group_storage_quota;
        if dq_changed || gq_changed {
            crate::routes::accounts::web_update::invalidate_inherited_caches(
                pool,
                sub.id,
                dq_changed,
                gq_changed,
                &[],
                &[],
                now,
            )
            .await
            .map_err(Fallback::after_write)?;
        }
    }

    let mut list = render_accounts_list(&call, &[sub.id], &[], false).await?;
    Ok(call.json(list.pop().unwrap_or(Value::Null)))
}

// ============================================================================
// Helper: render a list of accounts via `account_json`
// ============================================================================

pub(super) async fn render_accounts_list(
    call: &Call,
    ids: &[i64],
    includes: &[String],
    read_only: bool,
) -> Result<Vec<Value>, Fallback> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let need = Need {
        account_json: ids.to_vec(),
        viewer: me,
        ..Need::default()
    };
    let mut rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    apply_test_mode_default_tz(call, &mut rows);
    normalize_rails_tz_in_rows(&mut rows);
    let mut perm = Perm::load(
        call,
        &rows.policy_scope(me, call.ctx.domain_root_account.id),
    )
    .await?;
    // `Shard.default` as the request finds it (the spec DB changes under
    // a running server, so not the once-per-process `global_base`)
    let global_base = canvas_db::default_shard_id(pool).await? * canvas_core::id::IDS_PER_SHARD;
    perm.ask(|p| {
        let v = view(call, p, &rows);
        ids.iter()
            .map(|&id| Ok(Value::Object(build_account_json(&v, id, includes, read_only, global_base)?)))
            .collect::<Result<Vec<Value>, Fallback>>()
    })
    .await?
}

fn normalize_rails_tz_in_rows(rows: &mut Rows) {
    for a in rows.account_details.values_mut() {
        if let Some(ref tz) = a.default_time_zone {
            if let Some(iana) = crate::time_parse::tzinfo_name(tz) {
                a.default_time_zone = Some(iana);
            }
        }
    }
}

// ============================================================================
// `GET /api/v1/accounts`
// ============================================================================

async fn index_action(call: Call, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    if let Some(res) = reject_student_view(&call).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let includes = account_json_includes(&call.params);

    let all_ids = adb::user_adminable_account_ids(pool, me, true).await?;
    let Some(page) = Page::from_params(&call.params, all_ids.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let slice = page.slice(&all_ids);
    let link = page.link_header(&format!("{}/api/v1/accounts", call.origin), &call.params);
    let body = render_accounts_list(&call, slice, &includes, false).await?;
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

// ============================================================================
// `GET /api/v1/horizon_accounts`
// ============================================================================

async fn horizon_accounts_action(call: Call, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = reject_student_view(&call).await? {
        return Ok(res);
    }
    let Some(me) = call.ctx.login.as_ref().map(|l| l.user.id) else {
        return Ok(call.json(Value::Array(vec![])));
    };
    let pool = call.ctx.app.db.default_pool();

    let adminable_ids = adb::user_adminable_account_ids(pool, me, false).await?;
    let adminable_set: HashSet<i64> = adminable_ids.iter().copied().collect();
    let root_accounts = adb::root_accounts_for_ids(pool, &adminable_ids).await?;

    let mut horizon_ids: BTreeSet<i64> = BTreeSet::new();
    for root in &root_accounts {
        let Some(ref raw_settings) = root.settings else {
            continue;
        };
        let Ok(val) = yaml::decode(raw_settings) else {
            continue;
        };
        let Some(arr) = val.get("horizon_account_ids").and_then(Yaml::as_array) else {
            continue;
        };
        let parent_ids: Vec<i64> = arr.iter().filter_map(Yaml::as_i64).collect();
        if parent_ids.is_empty() {
            continue;
        }
        let all_horizon = adb::multi_parent_sub_accounts_recursive_ids(pool, &parent_ids).await?;
        for hid in all_horizon {
            if adminable_set.contains(&hid) {
                horizon_ids.insert(hid);
            }
        }
    }

    if !horizon_ids.is_empty() {
        if let Some(sa) = canvas_db::accounts::special(pool, "site_admin").await? {
            if adb::user_has_active_account_user(pool, me, sa.id).await? {
                horizon_ids.insert(sa.id);
            }
        }
    }

    let id_vec: Vec<i64> = horizon_ids.into_iter().collect();
    let ordered = adb::active_account_ids_ordered_by_name(pool, &id_vec).await?;
    let Some(page) = Page::from_params(&call.params, ordered.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let slice = page.slice(&ordered);
    let link = page.link_header(
        &format!("{}/api/v1/horizon_accounts", call.origin),
        &call.params,
    );
    let includes = account_json_includes(&call.params);
    let body = render_accounts_list(&call, slice, &includes, false).await?;
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

// ============================================================================
// `GET /api/v1/manageable_accounts`
// ============================================================================

async fn manageable_accounts_action(call: Call, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = reject_student_view(&call).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();

    let mut all_ids: Vec<i64> = Vec::new();
    let mut seen: HashSet<i64> = HashSet::new();

    if let Some(me) = call.ctx.login.as_ref().map(|l| l.user.id) {
        let adminable = adb::user_adminable_account_ids(pool, me, false).await?;
        if !adminable.is_empty() {
            let scope = GroupScope {
                users: vec![UserId(me)],
                accounts: adminable.iter().copied().map(AccountId).collect(),
                ..Default::default()
            };
            let mut perm = Perm::load(&call, &scope).await?;
            let granted: Vec<i64> = perm
                .ask(|p| {
                    adminable
                        .iter()
                        .copied()
                        .filter(|&aid| {
                            let a = p.account(AccountId(aid));
                            p.grants(a, Some(UserId(me)), "manage_courses_admin")
                                || p.grants(a, Some(UserId(me)), "create_courses")
                        })
                        .collect()
                })
                .await?;
            for aid in granted {
                if seen.insert(aid) {
                    all_ids.push(aid);
                }
                for sub_id in adb::all_sub_accounts_recursive_ids(pool, aid).await? {
                    if seen.insert(sub_id) {
                        all_ids.push(sub_id);
                    }
                }
            }
        }
    }

    let Some(page) = Page::from_params(&call.params, all_ids.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let slice = page.slice(&all_ids);
    let link = page.link_header(
        &format!("{}/api/v1/manageable_accounts", call.origin),
        &call.params,
    );
    let body = render_accounts_list(&call, slice, &[], false).await?;
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

// ============================================================================
// `GET /api/v1/course_accounts`
// ============================================================================

async fn course_accounts_action(call: Call, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = reject_student_view(&call).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let Some(me) = call.ctx.login.as_ref().map(|l| l.user.id) else {
        return Ok(call.json(Value::Array(vec![])));
    };
    let items = adb::course_accounts_for_user(pool, me).await?;
    let (page_ids, link) = match paginate_bookmarked_accounts(&call, "/api/v1/course_accounts", &items)? {
        Ok(page) => page,
        Err(e) => return Ok(call.error(e)),
    };
    let includes = ruby_array(&call.params, "includes").unwrap_or_default();
    let body = render_accounts_list(&call, &page_ids, &includes, true).await?;
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

// ============================================================================
// `GET /api/v1/accounts/:id`
// ============================================================================

async fn show_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    if let Some(res) = reject_student_view(&call).await? {
        return Ok(res);
    }
    let account = match resolve_account(&call, &raw_id).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    english_account(&call, account.id).await?;

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let (can_read, can_manage) = perm
        .ask(|p| {
            let a = p.account(AccountId(account.id));
            (
                p.grants(a, Some(UserId(me)), "read"),
                p.grants(a, Some(UserId(me)), "manage"),
            )
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let includes = ruby_array(&call.params, "includes").unwrap_or_default();
    let mut list = render_accounts_list(&call, &[account.id], &includes, !can_manage).await?;
    Ok(call.json(list.pop().unwrap_or(Value::Null)))
}

// ============================================================================
// `GET /api/v1/accounts/:account_id/settings`
// ============================================================================

async fn show_settings_action(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    if let Some(res) = reject_student_view(&call).await? {
        return Ok(res);
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    english_account(&call, account.id).await?;

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_manage = perm
        .ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "manage_account_settings"))
        .await?;
    if !can_manage {
        return Ok(unauthorized(&call));
    }

    let site_admin_id = perm.facts.site_admin.0;
    let password_complexity = if account.is_root() && account.id != site_admin_id {
        perm.feature_enabled_account(account.id, "password_complexity")
            .await?
    } else {
        false
    };

    const PUBLIC_ATTRS: &[&str] = &[
        "microsoft_sync_enabled",
        "microsoft_sync_tenant",
        "microsoft_sync_login_attribute",
        "microsoft_sync_login_attribute_suffix",
        "microsoft_sync_remote_attribute",
        "enable_as_k5_account",
        "use_classic_font_in_k5",
        "allow_assign_to_differentiation_tags",
        "horizon_account",
    ];

    let parsed = match account.settings.as_deref() {
        Some(s) if !s.trim().is_empty() => crate::api::raised::yaml(s)?,
        _ => Yaml::Hash(vec![]),
    };

    let mut out = Map::new();
    for &key in PUBLIC_ATTRS {
        if let Some(val) = parsed.get(key) {
            if !matches!(val, Yaml::Nil) {
                out.insert(key.into(), yaml_to_json(val)?);
            }
        }
    }
    if password_complexity {
        let mut policy = Map::new();
        policy.insert("minimum_character_length".into(), json!("8"));
        policy.insert("maximum_login_attempts".into(), json!("10"));
        if let Some(Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries)) =
            parsed.get("password_policy")
        {
            for (k, v) in entries {
                if let Yaml::Str(ks) | Yaml::Symbol(ks) = k {
                    policy.insert(ks.clone(), yaml_to_json(v)?);
                }
            }
        }
        out.insert("password_policy".into(), Value::Object(policy));
    }

    Ok(call.json(Value::Object(out)))
}

// ============================================================================
// `GET /api/v1/settings/environment`
// ============================================================================

async fn environment_action(call: Call, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    if let Some(res) = reject_student_view(&call).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let root = adb::find_account(pool, call.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;

    let scope = GroupScope {
        accounts: vec![AccountId(root.id)],
        ..Default::default()
    };
    let perm = Perm::load(&call, &scope).await?;
    let inbox_settings_on = perm
        .feature_enabled_account(perm.facts.site_admin.0, "inbox_settings")
        .await?;

    let mut keys: Vec<&str> = vec!["calendar_contexts_limit", "open_registration"];
    if inbox_settings_on {
        keys.extend_from_slice(&[
            "enable_inbox_signature_block",
            "disable_inbox_signature_block_for_students",
            "enable_inbox_auto_response",
            "disable_inbox_auto_response_for_students",
        ]);
    }

    let parsed = match root.settings.as_deref() {
        Some(s) if !s.trim().is_empty() => crate::api::raised::yaml(s)?,
        _ => Yaml::Hash(vec![]),
    };

    let mut out = Map::new();
    for key in keys {
        if let Some(val) = parsed.get(key) {
            out.insert(key.into(), yaml_to_json(val)?);
        }
    }
    Ok(call.json(Value::Object(out)))
}

// ============================================================================
// `GET /api/v1/accounts/:account_id/permissions`
// ============================================================================

async fn permissions_action(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    if let Some(res) = reject_student_view(&call).await? {
        return Ok(res);
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    english_account(&call, account.id).await?;

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_read = perm
        .ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "read"))
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let requested = ruby_array(&call.params, "permissions").unwrap_or_default();
    let result = perm
        .ask(|p| {
            let a = p.account(AccountId(account.id));
            let mut out = Map::new();
            if requested.is_empty() {
                for r in canvas_policy::facts::Account::rights() {
                    out.insert((*r).into(), p.grants(a, Some(UserId(me)), r).into());
                }
            } else {
                for name in &requested {
                    let allowed = if canvas_policy::facts::Account::right(name).is_some() {
                        p.grants(a, Some(UserId(me)), name)
                    } else {
                        false
                    };
                    out.insert(name.clone(), allowed.into());
                }
            }
            out
        })
        .await?;

    Ok(call.json(Value::Object(result)))
}

// ============================================================================
// `GET /api/v1/accounts/:account_id/sub_accounts`
// ============================================================================

async fn sub_accounts_action(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    if let Some(res) = reject_student_view(&call).await? {
        return Ok(res);
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    english_account(&call, account.id).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_read = perm
        .ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "read"))
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let recursive = param_to_bool(call.params.value("recursive"))?;
    let route_path = format!("/api/v1/accounts/{}/sub_accounts", account.id);
    let (page_ids, link) = if recursive {
        let Some(page) = Page::from_params(&call.params, 0) else {
            return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
        };
        let offset = ((page.current - 1).saturating_mul(i128::from(page.per_page)))
            .min(i128::from(i64::MAX)) as i64;
        let mut ids =
            adb::sub_accounts_recursive_ids(pool, account.id, offset, page.per_page + 1).await?;
        let has_next = ids.len() > page.per_page as usize;
        if has_next {
            ids.truncate(page.per_page as usize);
        }
        let link = built_collection_links(&call, &route_path, &page, has_next);
        (ids, link)
    } else {
        let order_by_name = call.params.get("order") == Some("name");
        let all_ids = adb::sub_accounts_direct(pool, account.id, order_by_name).await?;
        let Some(page) = Page::from_params(&call.params, all_ids.len()) else {
            return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
        };
        let slice = page.slice(&all_ids).to_vec();
        let link = page.link_header(&format!("{}{route_path}", call.origin), &call.params);
        (slice, link)
    };

    const SUPPORTED: &[&str] = &["course_count", "sub_account_count", "horizon_account"];
    let includes: Vec<String> = ruby_array(&call.params, "include")
        .unwrap_or_default()
        .into_iter()
        .filter(|i| SUPPORTED.contains(&i.as_str()))
        .collect();

    let body = render_accounts_list(&call, &page_ids, &includes, false).await?;
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

/// `Api.paginate` links for the `PaginatedCollection.build` pager of a
/// recursive listing: the pager knows its `current_page` (and so a `last`
/// on the final page) only from a `page` param, never a `prev` or `first`,
/// and a `next_page` when the query found one more row.
fn built_collection_links(call: &Call, path: &str, page: &Page, has_next: bool) -> String {
    let mut base = format!("{}{path}?", call.origin);
    let query = call.params.to_query(&["page", "per_page", "access_token", "api_key"]);
    if !query.is_empty() {
        base.push_str(&query);
        base.push('&');
    }
    let given = call.params.get("page").is_some_and(|p| !p.is_empty());
    let link = |rel: &str, n: i128| format!("<{base}page={n}&per_page={}>; rel=\"{rel}\"", page.per_page);
    let mut out = Vec::new();
    if given {
        out.push(link("current", page.current));
    }
    if has_next {
        out.push(link("next", page.current + 1));
    } else if given {
        out.push(link("last", page.current));
    }
    out.join(",")
}

// ============================================================================
// `GET /api/v1/manually_created_courses_account`
// ============================================================================

async fn manually_created_courses_account_action(call: Call, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    if let Some(res) = reject_student_view(&call).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();

    let root = adb::find_account(pool, call.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;

    let mcc = manual_course_account(&call, &root).await?;
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(mcc.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await.map_err(Fallback::after_write)?;
    let can_read = perm
        .ask(|p| p.grants(p.account(AccountId(mcc.id)), Some(UserId(me)), "read"))
        .await.map_err(Fallback::after_write)?;

    let mut list = render_accounts_list(&call, &[mcc.id], &[], !can_read).await.map_err(Fallback::after_write)?;
    Ok(call.json(list.pop().unwrap_or(Value::Null)))
}

pub(super) async fn manual_course_account(call: &Call, root: &AccountRow) -> Result<AccountRow, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let mut parsed_settings = parse_settings_entries(root.settings.as_deref())?;
    let setting_id = find_setting(&parsed_settings, "manually_created_courses_account_id")
        .and_then(Yaml::as_i64);

    let mut mcc: Option<AccountRow> = if let Some(cid) = setting_id {
        adb::find_direct_sub_account_by_id(pool, root.id, cid)
            .await?
            .filter(|a| a.root_account_id == root.id)
    } else {
        None
    };

    if mcc.is_none() {
        let existing = adb::find_direct_sub_account_by_name(pool, root.id, "Manually-Created Courses").await?;
        let now = call.ctx.clock.now_naive();
        let acct = if let Some(a) = existing {
            a
        } else {
            let uuid = generate_uuid();
            let new_id = adb::create_sub_account(
                pool,
                "Manually-Created Courses",
                root.id,
                root.id,
                None,
                None,
                None,
                None,
                &uuid,
                now,
            )
            .await?;
            super::invalidate_inherited_caches_on_create(pool, new_id, now).await.map_err(Fallback::after_write)?;
            adb::find_account(pool, new_id)
                .await?
                .ok_or(crate::api::Fallback::AFTER_WRITE)?
        };
        if setting_id != Some(acct.id) {
            set_setting(
                &mut parsed_settings,
                "manually_created_courses_account_id",
                Yaml::Int(acct.id),
            );
            let encoded = yaml::encode(&Yaml::Hash(parsed_settings));
            adb::update_account_settings(pool, root.id, &encoded, now).await?;
        }
        mcc = Some(acct);
    }

    mcc.ok_or(Fallback::AFTER_WRITE)
}

// ============================================================================
// `GET /api/v1/acceptable_use_policy`
// ============================================================================

async fn acceptable_use_policy_action(call: Call, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = reject_student_view(&call).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let root_id = call.ctx.domain_root_account.id;
    let mut tos = adb::find_terms_of_service(pool, root_id).await?;
    if tos.is_none() && root_id != 0 {
        let terms_req = canvas_db::settings::get(pool, "terms_required")
            .await?
            .unwrap_or_else(|| "true".into());
        let root = adb::find_account(pool, root_id).await?;
        let acct_terms_req = root
            .as_ref()
            .and_then(|r| r.settings.as_deref())
            .and_then(|s| yaml::decode(s).ok())
            .and_then(|v| v.get("terms_required").cloned())
            .map(|v| !matches!(v, Yaml::Bool(false) | Yaml::Nil))
            .unwrap_or(true);
        let passive = !(terms_req == "true" && acct_terms_req);
        adb::create_default_terms_of_service(pool, root_id, passive, call.ctx.clock.now_naive())
            .await?;
        tos = adb::find_terms_of_service(pool, root_id).await?;
    }

    // In test mode (`Rails.env.test?`), `TermsOfService.external_url` always returns nil.
    if !call.ctx.app.test_mode {
        if let Some(ref row) = tos {
            if let Some(kind) = row.terms_type.strip_prefix("built_in:") {
                if let Some(ext) =
                    canvas_db::settings::get(pool, &format!("external_aup_url_for_{kind}")).await?
                {
                    return Ok(call.json(json!({ "redirectUrl": ext })));
                }
            }
        }
    }

    let content = tos.and_then(|t| t.content);
    Ok(call.json(json!({ "content": content })))
}

// ============================================================================
// `PUT /api/v1/accounts/:id` (`accounts#update_api`)
// ============================================================================

async fn update_api_action(call: Call, raw_id: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    if let Some(res) = reject_student_view(&call).await? {
        return Ok(res);
    }
    super::account_param_dig(&call.params)?;
    let account = match resolve_account(&call, &raw_id).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    crate::after_write::note_context("Account", account.id);
    english_account(&call, account.id).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let root_id = account.resolved_root_account_id();

    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id), AccountId(root_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let (can_manage_settings, can_manage_quotas, can_manage_sis) = perm
        .ask(|p| {
            let a = p.account(AccountId(account.id));
            let r = p.account(AccountId(root_id));
            (
                p.grants(a, Some(UserId(me)), "manage_account_settings"),
                p.grants(a, Some(UserId(me)), "manage_storage_quotas"),
                p.grants(r, Some(UserId(me)), "manage_sis"),
            )
        })
        .await?;
    if !can_manage_settings && !can_manage_quotas {
        return Ok(unauthorized(&call));
    }

    let account_map = match call.params.value("account") {
        Some(Param::Hash(m)) => Some(m),
        // `account_param_dig` raised for any other shape
        _ => None,
    };

    let mut new_allowed_services = account.allowed_services.clone();
    let mut services_json: Option<Map<String, Value>> = None;
    if let Some(services) = account_map.and_then(|m| m.get("services")) {
        if !can_manage_settings {
            return Ok(unauthorized(&call));
        }
        let can_site = perm
            .ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "manage_site_settings"))
            .await?;
        let exposed = super::web_update::apply_exposed_services(&mut new_allowed_services, services, can_site, true)?;
        services_json = Some(exposed.into_iter().map(|k| {
            let on = super::settings_page::service_enabled(new_allowed_services.as_deref(), k);
            (k.to_string(), Value::Bool(on))
        }).collect());
    }
    let force_dashboards = param_to_bool(call.params.value("account[settings][force_default_dashboard_view]"))?;

    let override_sis_stickiness = if call.params.has("override_sis_stickiness") {
        param_to_bool(call.params.value("override_sis_stickiness"))?
    } else {
        true
    };
    let stuck_fields: Vec<String> = if !override_sis_stickiness {
        account
            .stuck_sis_fields
            .as_deref()
            .unwrap_or("")
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    } else {
        vec![]
    };
    let is_stuck = |field: &str| stuck_fields.iter().any(|f| f == field);

    let mut errors: Map<String, Value> = Map::new();
    let mut add_err = |field: &str, msg: &str| {
        let entry = errors
            .entry(field.to_string())
            .or_insert_with(|| Value::Array(vec![]));
        if let Value::Array(arr) = entry {
            arr.push(json!({ "attribute": field, "type": msg, "message": msg }));
        }
    };
    let mut unauthorized_flag = false;

    let mut new_name = account.name.clone();
    let mut new_sis_source_id = account.sis_source_id.clone();
    let mut new_tz = account.default_time_zone.clone();
    let mut new_default_quota = account.default_storage_quota;
    let mut new_user_quota = account.default_user_storage_quota;
    let mut new_group_quota = account.default_group_storage_quota;
    let mut new_template_id = account.course_template_id;
    let mut new_parent_id: Option<i64> = None;
    let mut settings_entries = parse_settings_entries(account.settings.as_deref())?;
    let old_settings = settings_entries.clone();
    let mut horizon_change = None;
    let mut tenant_job = None;
    let mut settings_changed = false;
    let mut k5_changed: Option<(bool, bool)> = None;

    if let Some(m) = account_map {
        // 0. `set_default_dashboard_view` (runs before `account_settings`)
        if let Some(Param::Hash(sm)) = m.get("settings") {
            if let Some(ddv_param) = sm.get("default_dashboard_view") {
                let new_view = param_to_opt_str(ddv_param);
                let cur_view = find_setting(&settings_entries, "default_dashboard_view")
                    .and_then(Yaml::as_str)
                    .map(str::to_string);
                if new_view != cur_view {
                    if !can_manage_settings {
                        return Ok(unauthorized(&call));
                    }
                    if let Some(v) = new_view.as_deref() {
                        if matches!(v, "activity" | "cards" | "planner") {
                            set_setting(
                                &mut settings_entries,
                                "default_dashboard_view",
                                Yaml::Str(v.to_string()),
                            );
                            settings_changed = true;
                        }
                    }
                }
            }
        }

        // 1. `sis_account_id`
        if let Some(sis_param) = m.get("sis_account_id") {
            if can_manage_sis && !account.is_root() {
                let s = param_to_opt_str(sis_param);
                new_sis_source_id = s.filter(|v| !v.is_empty());
            } else {
                if account.is_root() {
                    add_err("unauthorized", "Cannot set sis_account_id on a root_account.");
                } else {
                    add_err(
                        "unauthorized",
                        "To change sis_account_id the user must have manage_sis permission.",
                    );
                }
                unauthorized_flag = true;
            }
        }

        // 1b. `parent_account_id`: the refusals, and a move whose
        // `update_account_associations` has nothing to rebuild
        if let Some(pp) = m.get("parent_account_id") {
            let parent_ok = match account.parent_account_id {
                Some(pid) if !account.is_root() => {
                    let sc = GroupScope {
                        users: vec![UserId(me)],
                        accounts: vec![AccountId(pid), AccountId(root_id)],
                        ..GroupScope::default()
                    };
                    let mut pperm = Perm::load(&call, &sc).await?;
                    pperm
                        .ask(|p| p.grants(p.account(AccountId(pid)), Some(UserId(me)), "manage_account_settings"))
                        .await?
                }
                _ => false,
            };
            if parent_ok {
                // `api_find(@account.root_account.all_accounts.active, ...)`
                let acct_root = account.root_account_id;
                let raw = param_to_opt_str(pp).unwrap_or_default();
                let dest = match crate::api::find::account_id(&call.ctx, &raw).await? {
                    Some(id) => adb::find_account(pool, id)
                        .await?
                        .filter(|a| a.root_account_id == acct_root && a.workflow_state != "deleted"),
                    None => None,
                };
                let Some(dest) = dest else {
                    return Ok(call.error(ApiError::NotFound));
                };
                let sc = GroupScope {
                    users: vec![UserId(me)],
                    accounts: vec![AccountId(dest.id), AccountId(root_id)],
                    ..GroupScope::default()
                };
                let mut dperm = Perm::load(&call, &sc).await?;
                if dperm
                    .ask(|p| p.grants(p.account(AccountId(dest.id)), Some(UserId(me)), "manage_account_settings"))
                    .await?
                {
                    if adb::account_chain(pool, dest.id).await?.iter().any(|a| a.id == account.id) {
                        let source = account.sis_source_id.clone().unwrap_or_else(|| account.id.to_string());
                        let parent = dest.sis_source_id.clone().unwrap_or_else(|| dest.id.to_string());
                        add_err("parent_account_id", &format!("Setting account {source}'s parent to {parent} would create a loop"));
                    } else if account.parent_account_id != Some(dest.id) {
                        new_parent_id = Some(dest.id);
                    }
                } else {
                    add_err("unauthorized", "You are not authorized to manage the destination parent account.");
                    unauthorized_flag = true;
                }
            } else {
                if account.is_root() {
                    add_err("unauthorized", "You cannot move a root account.");
                } else {
                    add_err("unauthorized", "You are not authorized to manage the source parent account.");
                }
                unauthorized_flag = true;
            }
        }

        // 2. `course_template_id`
        if let Some(ct_param) = m.get("course_template_id") {
            let raw_ct = param_to_opt_str(ct_param).unwrap_or_default();
            if raw_ct.trim().is_empty() {
                if account.course_template_id.is_some() {
                    let ok = perm
                        .ask(|p| {
                            let a = p.account(AccountId(account.id));
                            p.grants(a, Some(UserId(me)), "delete_course_template")
                                || p.grants(a, Some(UserId(me)), "edit_course_template")
                        })
                        .await?;
                    if !ok {
                        unauthorized_flag = true;
                    } else {
                        new_template_id = None;
                    }
                }
            } else if raw_ct == "0" {
                if account.course_template_id != Some(0) {
                    let ok = perm
                        .ask(|p| {
                            let a = p.account(AccountId(account.id));
                            p.grants(a, Some(UserId(me)), "delete_course_template")
                                || p.grants(a, Some(UserId(me)), "edit_course_template")
                        })
                        .await?;
                    if !ok {
                        unauthorized_flag = true;
                    } else {
                        new_template_id = Some(0);
                    }
                }
            } else {
                // `return if @account.course_template_id == param.to_i`, then `api_find`
                if account.course_template_id != Some(crate::api::paginate::ruby_to_i(&raw_ct)) {
                    let Some(id) = crate::api::find::course_id_in(&call.ctx, &raw_ct).await? else {
                        return Ok(call.error(ApiError::NotFound));
                    };
                    let Some(cid) = adb::find_template_course(pool, root_id, id).await? else {
                        return Ok(call.error(ApiError::NotFound));
                    };
                    let ok = perm
                        .ask(|p| {
                            let a = p.account(AccountId(account.id));
                            if account.course_template_id.is_none() {
                                p.grants(a, Some(UserId(me)), "add_course_template")
                                    || p.grants(a, Some(UserId(me)), "edit_course_template")
                            } else {
                                p.grants(a, Some(UserId(me)), "edit_course_template")
                            }
                        })
                        .await?;
                    if !ok {
                        unauthorized_flag = true;
                    } else {
                        new_template_id = Some(cid);
                    }
                }
            }
        }

        // 3. `account_settings` (`name`, `default_time_zone`, `settings`)
        let has_name = m.contains_key("name") && !is_stuck("name");
        let has_tz = m.contains_key("default_time_zone") && !is_stuck("default_time_zone");
        // Check if `settings` has anything besides `default_dashboard_view` (which was deleted before slice)
        let has_settings = match m.get("settings") {
            Some(Param::Hash(sm)) if !is_stuck("settings") => {
                sm.keys().any(|k| k != "default_dashboard_view")
            }
            Some(_) if !is_stuck("settings") => true,
            _ => false,
        };
        if has_name || has_tz || has_settings {
            if can_manage_settings {
                if has_name {
                    let n = param_to_opt_str(m.get("name").unwrap()).unwrap_or_default();
                    if n.trim().is_empty() {
                        add_err("name", "The account name cannot be blank");
                    } else {
                        new_name = Some(n);
                    }
                }
                if has_tz {
                    let tz =
                        param_to_opt_str(m.get("default_time_zone").unwrap()).unwrap_or_default();
                    match validate_time_zone(&tz)? {
                        Some(_) => {
                            new_tz = Some(tz);
                        }
                        None => {
                            let msg = format!("'{tz}' is not a recognized time zone");
                            add_err("default_time_zone", &msg);
                        }
                    }
                }
                if let Some(Param::Hash(sm)) = m.get("settings") {
                    if !is_stuck("settings") {
                        // `password_policy` (when root account has `password_complexity` enabled)
                        if let Some(Param::Hash(pp_map)) = sm.get("password_policy") {
                            let pw_enabled = account.is_root()
                                && perm
                                    .feature_enabled_account(account.id, "password_complexity")
                                    .await?;
                            if pw_enabled {
                                const PERMITTED_PP: &[&str] = &[
                                    "allow_login_suspension",
                                    "minimum_character_length",
                                    "maximum_login_attempts",
                                    "require_number_characters",
                                    "require_symbol_characters",
                                    "common_passwords_attachment_id",
                                    "common_passwords_folder_id",
                                ];
                                for &(key, min_v, max_v) in &[
                                    ("minimum_character_length", 8_i64, 255_i64),
                                    ("maximum_login_attempts", 3_i64, 20_i64),
                                ] {
                                    if let Some(val_p) = pp_map.get(key) {
                                        let s = param_to_ruby_str(val_p);
                                        if is_signed_int(&s) {
                                            match s.parse::<i64>() {
                                                Ok(n) => {
                                                    if n < 0 {
                                                        add_err(key, "Value must be positive");
                                                    }
                                                    if n < min_v {
                                                        add_err(
                                                            key,
                                                            &format!("Must be at least {min_v} or greater"),
                                                        );
                                                    } else if n > max_v {
                                                        add_err(
                                                            key,
                                                            &format!("Must not exceed {max_v}"),
                                                        );
                                                    }
                                                }
                                                Err(_) => {
                                                    add_err(key, &format!("Must not exceed {max_v}"));
                                                }
                                            }
                                        } else {
                                            add_err(key, "An integer value is required");
                                        }
                                    }
                                }
                                let mut pp_entries: Vec<(Yaml, Yaml)> = Vec::new();
                                for (k, v) in pp_map {
                                    if !PERMITTED_PP.contains(&k.as_str()) {
                                        continue;
                                    }
                                    let s = param_to_ruby_str(v);
                                    let yv = if s.trim().is_empty() {
                                        Yaml::Nil
                                    } else {
                                        Yaml::Str(s)
                                    };
                                    pp_entries.push((Yaml::Symbol(k.clone()), yv));
                                }
                                if pp_entries.is_empty() {
                                    remove_setting(&mut settings_entries, "password_policy");
                                } else {
                                    set_setting(
                                        &mut settings_entries,
                                        "password_policy",
                                        Yaml::Hash(pp_entries),
                                    );
                                }
                                settings_changed = true;
                            }
                        }

                        // `K5::EnablementService` (`enable_as_k5_account`, `use_classic_font_in_k5`)
                        let k5_val_param = sm.get("enable_as_k5_account").and_then(|p| match p {
                            Param::Hash(h) => h.get("value"),
                            _ => None,
                        });
                        let font_val_param = sm.get("use_classic_font_in_k5").and_then(|p| match p {
                            Param::Hash(h) => h.get("value"),
                            _ => None,
                        });
                        if k5_val_param.is_some() || font_val_param.is_some() {
                            let chain = adb::account_chain(pool, account.id).await?;
                            let chain_settings: Vec<Vec<(Yaml, Yaml)>> = chain
                                .iter()
                                .map(|a| parse_settings_entries(a.settings.as_deref()))
                                .collect::<Result<Vec<_>, _>>()?;
                            let cur_k5 = resolve_inherited_bool(&chain_settings, "enable_as_k5_account", false);
                            let cur_font = resolve_inherited_bool(&chain_settings, "use_classic_font_in_k5", false);
                            // Match Ruby `param || current`: JSON `false` falls through to `current`, `"false"` is truthy and parses to false
                            let enable_k5 = match k5_val_param {
                                Some(Param::Null | Param::Bool(false)) | None => cur_k5,
                                Some(other) => param_to_bool(Some(other))?,
                            };
                            let use_classic = match font_val_param {
                                Some(Param::Null | Param::Bool(false)) | None => cur_font,
                                Some(other) => param_to_bool(Some(other))?,
                            };
                            if enable_k5 != cur_k5 || use_classic != cur_font {
                                set_setting(
                                    &mut settings_entries,
                                    "enable_as_k5_account",
                                    Yaml::Hash(vec![
                                        (Yaml::Symbol("locked".into()), Yaml::Bool(enable_k5)),
                                        (Yaml::Symbol("value".into()), Yaml::Bool(enable_k5)),
                                    ]),
                                );
                                if enable_k5 {
                                    set_setting(
                                        &mut settings_entries,
                                        "use_classic_font_in_k5",
                                        Yaml::Hash(vec![
                                            (Yaml::Symbol("locked".into()), Yaml::Bool(true)),
                                            (Yaml::Symbol("value".into()), Yaml::Bool(use_classic)),
                                        ]),
                                    );
                                } else {
                                    remove_setting(&mut settings_entries, "use_classic_font_in_k5");
                                }
                                if account.is_root() {
                                    update_id_set_setting(&mut settings_entries, "k5_accounts", account.id, enable_k5);
                                    update_id_set_setting(
                                        &mut settings_entries,
                                        "k5_classic_font_accounts",
                                        account.id,
                                        enable_k5 && use_classic,
                                    );
                                }
                                k5_changed = Some((enable_k5, use_classic));
                                settings_changed = true;
                            }
                        }

                        super::check_hash_dig(sm.get("horizon_account"))?;
                        if let Some(value) = sm.get("horizon_account").and_then(|p| p.get("value"))
                            .filter(|v| !matches!(v, Param::Null))
                        {
                            let enabled = param_to_bool(Some(value))?;
                            let root = adb::find_account(pool, root_id).await?.ok_or(Fallback::NOT_FOUND)?;
                            let root_settings = parse_settings_entries(root.settings.as_deref())?;
                            let count = match find_setting(&root_settings, "horizon_account_ids") {
                                Some(Yaml::Array(ids)) => ids.len(),
                                _ => 0,
                            };
                            if enabled && count >= 100 {
                                add_err("horizon_account", "You cannot enable horizon_account on more than 100 accounts");
                            } else {
                                tenant_job = match (enabled, count) {
                                    (true, 0) => Some("provision_horizon_tenants"),
                                    (false, 1) => Some("delete_horizon_tenants"),
                                    _ => None,
                                };
                                let next = Yaml::Hash(vec![
                                    (Yaml::Symbol("locked".into()), Yaml::Bool(enabled)),
                                    (Yaml::Symbol("value".into()), Yaml::Bool(enabled)),
                                ]);
                                if find_setting(&settings_entries, "horizon_account") != Some(&next) {
                                    set_setting(&mut settings_entries, "horizon_account", next);
                                    horizon_change = Some(enabled);
                                    settings_changed = true;
                                }
                            }
                        }

                        // `suppress_notifications`
                        if let Some(sn) = sm.get("suppress_notifications") {
                            if !matches!(sn, Param::Null) {
                                let new_val = match sn {
                                    Param::List(list) => {
                                        let cats = adb::notification_categories(pool).await?;
                                        let valid_slugs: HashSet<String> = cats
                                            .into_iter()
                                            .map(|c| c.to_ascii_lowercase().replace(' ', "_"))
                                            .collect();
                                        let filtered: Vec<Yaml> = list
                                            .iter()
                                            .filter_map(param_to_opt_str)
                                            .filter(|s| valid_slugs.contains(s))
                                            .map(Yaml::Str)
                                            .collect();
                                        if filtered.is_empty() {
                                            Yaml::Bool(false)
                                        } else {
                                            Yaml::Array(filtered)
                                        }
                                    }
                                    other => Yaml::Bool(param_to_bool(Some(other))?),
                                };
                                set_setting(&mut settings_entries, "suppress_notifications", new_val);
                                settings_changed = true;
                            }
                        }

                        // `sis_assignment_name_length_input`
                        if let Some(Param::Hash(len_map)) = sm.get("sis_assignment_name_length_input")
                        {
                            let raw_val = len_map.get("value").and_then(param_to_opt_str);
                            let normalized = match raw_val.as_deref() {
                                Some(s) => match s.parse::<i64>() {
                                    Ok(n)
                                        if n.to_string() == s
                                            && (0..=SIS_ASSIGNMENT_NAME_LENGTH_DEFAULT)
                                                .contains(&n) =>
                                    {
                                        Yaml::Str(n.to_string())
                                    }
                                    _ => Yaml::Str(SIS_ASSIGNMENT_NAME_LENGTH_DEFAULT.to_string()),
                                },
                                None => Yaml::Str(SIS_ASSIGNMENT_NAME_LENGTH_DEFAULT.to_string()),
                            };
                            set_setting(
                                &mut settings_entries,
                                "sis_assignment_name_length_input",
                                Yaml::Hash(vec![(Yaml::Symbol("value".into()), normalized)]),
                            );
                            settings_changed = true;
                        }

                        // Inheritable boolean `{value, locked}` settings
                        const INHERITABLE_BOOL_KEYS: &[&str] = &[
                            "restrict_student_past_view",
                            "restrict_student_future_view",
                            "restrict_student_future_listing",
                            "restrict_quantitative_data",
                            "lock_all_announcements",
                            "conditional_release",
                            "enable_course_paces",
                        ];
                        for &key in INHERITABLE_BOOL_KEYS {
                            if let Some(Param::Hash(km)) = sm.get(key) {
                                // Account settings with inheritable flags trigger cache invalidation jobs
                                // on subaccounts; if this account has active children, fallback to Rails
                                // or update settings cleanly. Check if `value`/`locked` are set.
                                let mut inner = Vec::new();
                                if let Some(v) = km.get("value") {
                                    inner.push((
                                        Yaml::Symbol("value".into()),
                                        Yaml::Bool(param_to_bool(Some(v))?),
                                    ));
                                }
                                if let Some(l) = km.get("locked") {
                                    inner.push((
                                        Yaml::Symbol("locked".into()),
                                        Yaml::Bool(param_to_bool(Some(l))?),
                                    ));
                                }
                                if !inner.is_empty() {
                                    set_setting(&mut settings_entries, key, Yaml::Hash(inner));
                                    settings_changed = true;
                                }
                            }
                        }
                    }
                }
            } else {
                if has_name {
                    add_err("name", "You are not allowed to manage account settings");
                }
                if has_tz {
                    add_err(
                        "default_time_zone",
                        "You are not allowed to manage account settings",
                    );
                }
                if has_settings {
                    add_err("settings", "You are not allowed to manage account settings");
                }
                unauthorized_flag = true;
            }
        }

        // 3b. `MicrosoftSync::SettingsValidator`
        if let Some(Param::Hash(sm)) = m.get("settings") {
            const SYNC_KEYS: &[&str] = &[
                "microsoft_sync_enabled",
                "microsoft_sync_tenant",
                "microsoft_sync_login_attribute",
                "microsoft_sync_login_attribute_suffix",
                "microsoft_sync_remote_attribute",
            ];
            let mut sync_map: indexmap::IndexMap<&str, String> = indexmap::IndexMap::new();
            let mut sync_enabled: Option<bool> = None;
            for &k in SYNC_KEYS {
                if let Some(v) = sm.get(k) {
                    if k == "microsoft_sync_enabled" {
                        sync_enabled = match v {
                            Param::Null => None,
                            Param::Str(s) if s.is_empty() => None,
                            other => Some(param_to_bool(Some(other))?),
                        };
                        if let Some(b) = sync_enabled {
                            sync_map.insert(k, b.to_string());
                        }
                    } else {
                        sync_map.insert(k, param_to_ruby_str(v));
                    }
                }
            }
            if !sync_map.is_empty() || sm.contains_key("microsoft_sync_enabled") {
                let ms_ff = perm
                    .feature_enabled_account(root_id, "microsoft_group_enrollments_syncing")
                    .await?;
                let mut ms_valid = true;
                if !ms_ff {
                    add_err(
                        "bad_request",
                        "This account does not allow for Microsoft Teams sync to be enabled. Please enable the \"Microsoft Group enrollment syncing\" feature flag before editing any settings.",
                    );
                    ms_valid = false;
                } else {
                    let tenant = sync_map.get("microsoft_sync_tenant").map(String::as_str);
                    let login_attr = sync_map.get("microsoft_sync_login_attribute").map(String::as_str);
                    let suffix = sync_map.get("microsoft_sync_login_attribute_suffix").map(String::as_str);
                    let remote_attr = sync_map.get("microsoft_sync_remote_attribute").map(String::as_str);
                    if sync_enabled.is_none() {
                        add_err(
                            "bad_request",
                            "Please specify whether to enable or disable Microsoft Teams sync.",
                        );
                        ms_valid = false;
                    } else if sync_enabled == Some(true) && sync_map.len() == 1 {
                        add_err(
                            "bad_request",
                            "To enable Microsoft Teams Sync, please provide a tenant, login attribute, and remote attribute.",
                        );
                        ms_valid = false;
                    } else if sync_enabled == Some(true) && !is_valid_ms_tenant(tenant) {
                        add_err(
                            "bad_request",
                            "Invalid Microsoft Sync tenant given. Please validate your tenant.",
                        );
                        ms_valid = false;
                    } else if sync_enabled == Some(true)
                        && !matches!(
                            login_attr,
                            Some("email" | "preferred_username" | "sis_user_id" | "integration_id")
                        )
                    {
                        add_err(
                            "bad_request",
                            "Invalid Microsoft Teams Sync login attribute. Valid login attributes: email, preferred_username, sis_user_id, or integration_id",
                        );
                        ms_valid = false;
                    } else if sync_enabled == Some(true)
                        && suffix.is_some_and(|s| s.chars().count() >= 255 || s.chars().any(char::is_whitespace))
                    {
                        add_err(
                            "bad_request",
                            "Invalid Microsoft Teams Sync login attribute suffix. A suffix must be less than 255 characters and cannot have any whitespace.",
                        );
                        ms_valid = false;
                    } else if sync_enabled == Some(true)
                        && !matches!(
                            remote_attr,
                            Some("userPrincipalName" | "mail" | "mailNickname")
                        )
                    {
                        add_err(
                            "bad_request",
                            "Invalid Microsoft Team Sync remote attribute. Valid remote attributes: userPrincipalName, mail, or mailNickname",
                        );
                        ms_valid = false;
                    }
                }
                if ms_valid {
                    if let Some(b) = sync_enabled {
                        set_setting(&mut settings_entries, "microsoft_sync_enabled", Yaml::Bool(b));
                    }
                    for (k, v) in sync_map {
                        if k != "microsoft_sync_enabled" {
                            set_setting(&mut settings_entries, k, Yaml::Str(v));
                        }
                    }
                    settings_changed = true;
                }
            }
        }

        // 4. Quotas (`default_storage_quota_mb`, `default_user_storage_quota_mb`, `default_group_storage_quota_mb`)
        const QUOTA_FIELDS: &[&str] = &[
            "default_storage_quota_mb",
            "default_user_storage_quota_mb",
            "default_group_storage_quota_mb",
        ];
        let present_quotas: Vec<&str> = QUOTA_FIELDS
            .iter()
            .copied()
            .filter(|f| m.contains_key(*f) && !is_stuck(f))
            .collect();
        if !present_quotas.is_empty() {
            if can_manage_quotas {
                let parent_quotas = if let Some(pid) = account.parent_account_id {
                    let chain = adb::account_chain(pool, pid).await?;
                    let pq = chain
                        .iter()
                        .find_map(|a| a.default_storage_quota)
                        .unwrap_or(500 * MB);
                    let pgq = chain
                        .iter()
                        .find_map(|a| a.default_group_storage_quota)
                        .unwrap_or(50 * MB);
                    Some((pq, pgq))
                } else {
                    None
                };

                for field in present_quotas {
                    let raw = param_to_opt_str(m.get(field).unwrap())
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    if is_signed_int(&raw) {
                        match raw.parse::<i64>() {
                            Ok(n) if n < 0 => add_err(field, "Value must be positive"),
                            Ok(n) if n >= MAX_QUOTA_MB => add_err(field, "Value too large"),
                            Ok(n) => {
                                let bytes = if n <= 0 { None } else { Some(n * MB) };
                                match field {
                                    "default_storage_quota_mb" => {
                                        new_default_quota = match (bytes, parent_quotas) {
                                            (Some(b), Some((pq, _))) if b == pq => None,
                                            (b, _) => b,
                                        };
                                    }
                                    "default_user_storage_quota_mb" => {
                                        new_user_quota = bytes;
                                    }
                                    "default_group_storage_quota_mb" => {
                                        new_group_quota = match (bytes, parent_quotas) {
                                            (Some(b), Some((_, pgq))) if b == pgq => None,
                                            (b, _) => b,
                                        };
                                    }
                                    _ => {}
                                }
                            }
                            Err(_) => add_err(field, "Value too large"),
                        }
                    } else {
                        add_err(field, "An integer value is required");
                    }
                }
            } else {
                for field in present_quotas {
                    add_err(field, "You are not allowed to manage quota settings");
                }
                unauthorized_flag = true;
            }
        }
    }

    if unauthorized_flag {
        return Ok(status_json(
            &call,
            StatusCode::UNAUTHORIZED,
            json!({ "errors": Value::Object(errors) }),
        ));
    }

    if !errors.is_empty() {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "errors": Value::Object(errors) }),
        ));
    }

    // Check SIS uniqueness if sis_source_id changed
    if new_sis_source_id != account.sis_source_id {
        if let Some(ref sis) = new_sis_source_id {
            if adb::sis_source_id_taken(pool, root_id, sis, Some(account.id)).await? {
                return Ok(status_json(
                    &call,
                    StatusCode::BAD_REQUEST,
                    json!({
                        "errors": {
                            "sis_source_id": [{
                                "attribute": "sis_source_id",
                                "type": "taken",
                                "message": format!("SIS ID \"{sis}\" is already in use")
                            }]
                        }
                    }),
                ));
            }
        }
    }

    let domain_id = call.ctx.domain_root_account.id;
    let tenant_task = if let Some(method) = tenant_job {
        let uuid = canvas_db::accounts::uuid(pool, domain_id).await?.unwrap_or_default();
        let shard = canvas_db::default_shard_id(pool).await?;
        Some((method, uuid, shard))
    } else {
        None
    };
    let now = call.ctx.clock.now_naive();
    if let Some((enable_k5, use_classic)) = k5_changed {
        let desc_ids = adb::all_sub_accounts_recursive_ids(pool, account.id).await?;
        if !account.is_root() {
            if let Some(root_row) = adb::find_account(pool, root_id).await? {
                let mut root_s = parse_settings_entries(root_row.settings.as_deref())?;
                update_id_set_setting(&mut root_s, "k5_accounts", account.id, enable_k5);
                update_id_set_setting(
                    &mut root_s,
                    "k5_classic_font_accounts",
                    account.id,
                    enable_k5 && use_classic,
                );
                unset_k5_font_in_descendants(pool, &desc_ids, &mut root_s, now).await?;
                let enc = yaml::encode(&Yaml::Hash(root_s));
                adb::update_account_settings(pool, root_id, &enc, now).await?;
            }
        } else {
            unset_k5_font_in_descendants(pool, &desc_ids, &mut settings_entries, now).await.map_err(Fallback::after_write)?;
        }
    }

    if let Some((method, uuid, shard)) = tenant_task {
        use canvas_core::yaml::RubyValue;
        use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions};
        let job = PerformableMethod::on_record("Account", account.id, method)
            .arg(RubyValue::ActiveRecord { class: "Account".into(), id: domain_id })
            .arg(RubyValue::ActiveRecord { class: "User".into(), id: me })
            .sender(ruby::Sender::Other);
        let options = RubyOptions {
            singleton: Some(format!("{method}:{uuid}")),
            shard_id: ruby::shard_id_from_default(shard),
            ..Default::default()
        };
        let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
        ruby::enqueue(&mut conn, &RubyJob::PerformableMethod(job), &options, now).await.map_err(Fallback::after_write)?;
    }
    if let Some(enabled) = horizon_change {
        if account.is_root() {
            update_id_set_setting(&mut settings_entries, "horizon_account_ids", account.id, enabled);
        } else {
            let root = adb::find_account(pool, root_id).await.map_err(Fallback::after_write)?
                .ok_or_else(|| Fallback::after_write("account root missing"))?;
            let mut settings = parse_settings_entries(root.settings.as_deref()).map_err(Fallback::after_write)?;
            update_id_set_setting(&mut settings, "horizon_account_ids", account.id, enabled);
            adb::update_account_settings(pool, root_id, &yaml::encode(&Yaml::Hash(settings)), now)
                .await.map_err(Fallback::after_write)?;
        }
        if !enabled {
            xdb::disable_horizon_courses(pool, account.id).await.map_err(Fallback::after_write)?;
        }
    }
    let encoded_settings = if settings_changed {
        Some(yaml::encode(&Yaml::Hash(settings_entries.clone())))
    } else {
        account.settings.clone()
    };

    adb::update_account_row(
        pool,
        account.id,
        new_name.as_deref(),
        new_sis_source_id.as_deref(),
        new_tz.as_deref(),
        new_default_quota,
        new_user_quota,
        new_group_quota,
        new_allowed_services.as_deref(),
        encoded_settings.as_deref(),
        new_template_id,
        now,
    )
    .await.map_err(Fallback::after_write)?;

    if let Some(parent) = new_parent_id {
        xdb::set_parent_account(pool, account.id, parent, now).await.map_err(Fallback::after_write)?;
        super::invalidate_inherited_caches_on_create(pool, account.id, now).await.map_err(Fallback::after_write)?;
    } else {
        super::web_update::invalidate_inherited_caches(
            pool, account.id, new_default_quota != account.default_storage_quota,
            new_group_quota != account.default_group_storage_quota, &old_settings, &settings_entries, now,
        ).await.map_err(Fallback::after_write)?;
    }
    if force_dashboards {
        super::web_update::enqueue_update_user_dashboards(pool, account.id, now).await.map_err(Fallback::after_write)?;
    }

    let includes = ruby_array(&call.params, "includes").unwrap_or_default();
    let mut list = render_accounts_list(&call, &[account.id], &includes, false).await.map_err(Fallback::after_write)?;
    let mut body = list.pop().unwrap_or(Value::Null);
    if let (Some(services), Value::Object(h)) = (services_json, &mut body) {
        // account_json puts "services" right after "course_template_id"
        let mut out = Map::new();
        for (k, v) in std::mem::take(h) {
            let after = k == "course_template_id";
            out.insert(k, v);
            if after {
                out.insert("services".into(), Value::Object(services.clone()));
            }
        }
        *h = out;
    }
    Ok(call.json(body))
}

// ============================================================================
// `POST /api/v1/accounts/:account_id/sub_accounts` & web equivalent
// ============================================================================

async fn create_sub_account_action(
    call: Call,
    raw_account: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    // `get_context`'s `params.dig(:account, :event)`, before `@context` and
    // the permission check
    if let Err(e) = super::account_param_dig(&call.params) {
        crate::after_write::note_no_context();
        return Err(e);
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    english_account(&call, account.id).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let root_id = account.resolved_root_account_id();

    // `before_action :require_account_management` -> `:manage_account_settings` on `@account`
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id), AccountId(root_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_manage = perm
        .ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "manage_account_settings"))
        .await?;
    if !can_manage {
        return Ok(unauthorized(&call));
    }

    let am = match call.params.require("account") {
        Ok(Param::Hash(h)) => h,
        Ok(_) => unreachable!("account_param_dig refused every other shape"),
        Err(e) => return Ok(call.error(e)),
    };

    // `params[:account].delete(:parent_account_id)` when truthy, then
    // `subaccount_or_self`'s `account_id.to_i` and `find_child`'s cast
    let parent_id = match am.get("parent_account_id") {
        None | Some(Param::Null | Param::Bool(false)) => account.id,
        Some(p @ (Param::Bool(true) | Param::List(_) | Param::Hash(_))) => {
            return Err(Fallback::no_method_on("to_i", p));
        }
        Some(Param::Num(n)) if n.contains(['.', 'e', 'E']) => {
            let value = n.parse::<f64>().map_err(api::raised::db_err)?.trunc();
            api::find::associated_id(&format!("{value:.0}"))?.unwrap_or(0)
        }
        Some(Param::Num(n) | Param::Str(n)) => {
            // String#to_i consumes a signed decimal prefix with single
            // underscores between digits. Keep arbitrary precision for
            // ActiveModel's range error, which prints the complete integer.
            let n = n.trim_start();
            let digits = n.strip_prefix(['+', '-']).unwrap_or(n);
            let mut chars = digits.chars().peekable();
            let mut value = String::new();
            while let Some(ch) = chars.next() {
                if ch.is_ascii_digit() {
                    value.push(ch);
                } else if ch != '_' || value.is_empty() || !chars.peek().is_some_and(char::is_ascii_digit) {
                    break;
                }
            }
            let value = value.trim_start_matches('0');
            let sign = if n.starts_with('-') { "-" } else { "" };
            api::find::associated_id(&format!("{sign}{value}"))?.unwrap_or(0)
        }
    };

    let parent = if parent_id == account.id {
        account.clone()
    } else {
        let chain = adb::account_chain(pool, parent_id).await?;
        if chain.is_empty() || !chain.iter().any(|a| a.id == account.id) {
            return Ok(call.error(ApiError::NotFound));
        }
        chain.into_iter().next().unwrap()
    };

    let can_manage_parent = if parent.id == account.id {
        true
    } else {
        let pscope = GroupScope {
            users: vec![UserId(me)],
            accounts: vec![AccountId(parent.id)],
            ..Default::default()
        };
        let mut pperm = Perm::load(&call, &pscope).await?;
        pperm
            .ask(|p| {
                p.grants(
                    p.account(AccountId(parent.id)),
                    Some(UserId(me)),
                    "manage_account_settings",
                )
            })
            .await?
    };
    if !can_manage_parent {
        return Ok(unauthorized(&call));
    }

    let name = am
        .get("name")
        .and_then(param_to_opt_str)
        .unwrap_or_default();
    if name.trim().is_empty() {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "message": "Account name is required" }),
        ));
    }

    let mut sis_source_id: Option<String> = None;
    if let Some(sis_p) = am.get("sis_account_id") {
        if !matches!(sis_p, Param::Null) {
            let can_sis = perm
                .ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "manage_sis"))
                .await?;
            if !can_sis {
                return Ok(status_json(
                    &call,
                    StatusCode::UNAUTHORIZED,
                    json!({ "message": "user not authorized to manage SIS data - account[sis_account_id]" }),
                ));
            }
            let s = param_to_opt_str(sis_p).unwrap_or_default();
            if !s.is_empty() && adb::sis_source_id_taken(pool, root_id, &s, None).await? {
                return Ok(status_json(
                    &call,
                    StatusCode::BAD_REQUEST,
                    json!({
                        "sis_source_id": [{
                            "attribute": "sis_source_id",
                            "type": "taken",
                            "message": format!("SIS ID \"{s}\" is already in use")
                        }]
                    }),
                ));
            }
            sis_source_id = if s.is_empty() { None } else { Some(s) };
        }
    }

    let parse_quota = |key: &str| -> Option<i64> {
        let s = am.get(key).and_then(param_to_opt_str)?;
        let n = crate::api::paginate::ruby_to_i(&s);
        if n > 0 { Some(n * MB) } else { None }
    };
    let d_quota = parse_quota("default_storage_quota_mb");
    let u_quota = parse_quota("default_user_storage_quota_mb");
    let g_quota = parse_quota("default_group_storage_quota_mb");

    let uuid = generate_uuid();
    let now = call.ctx.clock.now_naive();
    let new_id = adb::create_sub_account(
        pool,
        &name,
        parent.id,
        root_id,
        sis_source_id.as_deref(),
        d_quota,
        u_quota,
        g_quota,
        &uuid,
        now,
    )
    .await?;
    super::invalidate_inherited_caches_on_create(pool, new_id, now).await.map_err(Fallback::after_write)?;

    let mut list = render_accounts_list(&call, &[new_id], &[], false).await.map_err(Fallback::after_write)?;
    Ok(call.json(list.pop().unwrap_or(Value::Null)))
}

// ============================================================================
// `DELETE /api/v1/accounts/:account_id/sub_accounts/:id` & web equivalent
// ============================================================================

async fn destroy_sub_account_action(
    call: Call,
    raw_account: String,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    english_account(&call, account.id).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_manage = perm
        .ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "manage_account_settings"))
        .await?;
    if !can_manage {
        return Ok(unauthorized(&call));
    }

    let clean_id = strip_json(&raw_id);
    let sub_id = crate::api::paginate::ruby_to_i(clean_id);
    let sub = if sub_id == account.id {
        account.clone()
    } else {
        let chain = adb::account_chain(pool, sub_id).await?;
        if chain.is_empty() || !chain.iter().any(|a| a.id == account.id) {
            return Ok(call.error(ApiError::NotFound));
        }
        chain.into_iter().next().unwrap()
    };

    if adb::sub_account_has_active_courses(pool, sub.id, sub.is_root()).await? {
        return Ok(status_json(
            &call,
            StatusCode::CONFLICT,
            json!({ "message": "You can't delete a sub-account that has courses in it." }),
        ));
    }
    if adb::sub_account_has_active_children(pool, sub.id).await? {
        return Ok(status_json(
            &call,
            StatusCode::CONFLICT,
            json!({ "message": "You can't delete a sub-account that has sub-accounts in it." }),
        ));
    }
    if sub.is_root() {
        return Ok(status_json(
            &call,
            StatusCode::UNAUTHORIZED,
            json!({ "message": "You can't delete a root_account." }),
        ));
    }

    adb::destroy_sub_account(pool, sub.id, call.ctx.clock.now_naive()).await?;

    let mut list = render_accounts_list(&call, &[sub.id], &[], false).await?;
    let mut res = call.json(list.pop().unwrap_or(Value::Null));
    // Ensure consistent content-type
    let _ = res.headers_mut().entry(header::CONTENT_TYPE).or_insert_with(|| {
        HeaderValue::from_static("application/json; charset=utf-8")
    });
    Ok(res)
}

// ============================================================================
// YAML & Param helpers
// ============================================================================

use super::web_update::parse_settings_entries;

fn find_setting<'a>(entries: &'a [(Yaml, Yaml)], key: &str) -> Option<&'a Yaml> {
    entries.iter().find_map(|(k, v)| match k {
        Yaml::Symbol(s) | Yaml::Str(s) if s == key => Some(v),
        _ => None,
    })
}

fn set_setting(entries: &mut Vec<(Yaml, Yaml)>, key: &str, value: Yaml) {
    for (k, v) in entries.iter_mut() {
        if matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == key) {
            *v = value;
            return;
        }
    }
    entries.push((Yaml::Symbol(key.to_string()), value));
}

fn yaml_to_json(v: &Yaml) -> Result<Value, Fallback> {
    // `as_json`, as checked against Rails in canvas-core's psych_diff
    crate::api::raised::yaml_json(v)
}

fn param_to_opt_str(p: &Param) -> Option<String> {
    p.text().map(str::to_string)
}

fn remove_setting(entries: &mut Vec<(Yaml, Yaml)>, key: &str) {
    entries.retain(|(k, _)| !matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == key));
}

fn param_to_ruby_str(p: &Param) -> String {
    match p {
        Param::Null => String::new(),
        Param::Bool(b) => b.to_string(),
        Param::Str(s) => s.clone(),
        _ => p.text().unwrap_or("").to_string(),
    }
}

fn is_valid_ms_tenant(tenant: Option<&str>) -> bool {
    let Some(t) = tenant else {
        return false;
    };
    let parts: Vec<&str> = t.split('.').collect();
    if parts.len() < 2 {
        return false;
    }
    parts.iter().all(|part| {
        !part.is_empty()
            && !part.starts_with('-')
            && !part.ends_with('-')
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

fn ybool_val(v: Option<&Yaml>, default: bool) -> bool {
    match v {
        None | Some(Yaml::Nil) => default,
        Some(Yaml::Bool(b)) => *b,
        Some(Yaml::Str(s)) => !matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "" | "0" | "f" | "false" | "off" | "no" | "n"
        ),
        Some(Yaml::Int(n)) => *n != 0,
        _ => true,
    }
}

fn resolve_inherited_bool(chain_settings: &[Vec<(Yaml, Yaml)>], key: &str, default: bool) -> bool {
    let mut cur = default;
    let len = chain_settings.len();
    for (rev_idx, entries) in chain_settings.iter().rev().enumerate() {
        let is_self = rev_idx + 1 == len;
        if let Some(Yaml::Hash(h) | Yaml::HashWithIndifferentAccess(h)) = find_setting(entries, key) {
            let v = find_setting(h, "value").map(|val| ybool_val(Some(val), default));
            let l = ybool_val(find_setting(h, "locked"), false);
            if let Some(bv) = v {
                cur = bv;
                if is_self || l {
                    return bv;
                }
            }
        } else if let Some(raw) = find_setting(entries, key).filter(|v| !matches!(v, Yaml::Nil)) {
            let bv = ybool_val(Some(raw), default);
            cur = bv;
            if is_self {
                return bv;
            }
        }
    }
    cur
}

fn update_id_set_setting(entries: &mut Vec<(Yaml, Yaml)>, key: &str, id: i64, add: bool) {
    let mut ids: BTreeSet<i64> = match find_setting(entries, key) {
        Some(Yaml::Array(arr)) => arr.iter().filter_map(Yaml::as_i64).collect(),
        _ => BTreeSet::new(),
    };
    if add {
        ids.insert(id);
    } else {
        ids.remove(&id);
    }
    set_setting(entries, key, Yaml::Array(ids.into_iter().map(Yaml::Int).collect()));
}

async fn unset_k5_font_in_descendants(
    pool: &canvas_db::PgPool,
    desc_ids: &[i64],
    root_settings: &mut Vec<(Yaml, Yaml)>,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let font_ids: HashSet<i64> = match find_setting(root_settings, "k5_classic_font_accounts") {
        Some(Yaml::Array(arr)) => arr.iter().filter_map(Yaml::as_i64).collect(),
        _ => return Ok(()),
    };
    for &id in desc_ids {
        if !font_ids.contains(&id) {
            continue;
        }
        if let Some(sub) = adb::find_account(pool, id).await? {
            let mut sub_s = parse_settings_entries(sub.settings.as_deref())?;
            remove_setting(&mut sub_s, "use_classic_font_in_k5");
            let enc = yaml::encode(&Yaml::Hash(sub_s));
            adb::update_account_settings(pool, id, &enc, now).await?;
            update_id_set_setting(root_settings, "k5_classic_font_accounts", id, false);
        }
    }
    Ok(())
}

fn is_signed_int(s: &str) -> bool {
    let rest = s
        .strip_prefix('+')
        .or_else(|| s.strip_prefix('-'))
        .unwrap_or(s);
    !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
}
