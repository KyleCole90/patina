//! `AlertsController` (`POST`/`PUT`/`PATCH`/`DELETE /accounts/:id/alerts(/:id)`
//! and `/courses/:id/alerts(/:id)`).

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_core::id::GlobalId;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::accounts_ext_rows::{self as edb, AlertCriterionRow, AlertRow};
use canvas_db::accounts_roles_rows as rdb;
use canvas_db::accounts_rows as adb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use super::{
    Outcome, Perm, accept_language, english, english_account, require_user, resolve_account,
    status_json, strip_json, unauthorized,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::page::error_pages::ErrorAt;
use crate::routes::auth::login_redirect::cache_buster_after_action;

pub async fn account_create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let html = !crate::routes::inbox::wants_json(&req);
    api::serve_json(app, req, move |call| async move {
        create_inner(call, AlertCtx::Account(account_id), al, html).await.map(|res| cache_buster_after_action(xhr, res))
    })
    .await
}

pub async fn account_update(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let html = !crate::routes::inbox::wants_json(&req);
    api::serve_json(app, req, move |call| async move {
        update_inner(call, AlertCtx::Account(account_id), id, al, html).await.map(|res| cache_buster_after_action(xhr, res))
    })
    .await
}

pub async fn account_destroy(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let html = !crate::routes::inbox::wants_json(&req);
    api::serve_json(app, req, move |call| async move {
        destroy_inner(call, AlertCtx::Account(account_id), id, al, html).await.map(|res| cache_buster_after_action(xhr, res))
    })
    .await
}

pub async fn course_create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let html = !crate::routes::inbox::wants_json(&req);
    api::serve_json(app, req, move |call| async move {
        create_inner(call, AlertCtx::Course(course_id), al, html).await.map(|res| cache_buster_after_action(xhr, res))
    })
    .await
}

pub async fn course_update(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let html = !crate::routes::inbox::wants_json(&req);
    api::serve_json(app, req, move |call| async move {
        update_inner(call, AlertCtx::Course(course_id), id, al, html).await.map(|res| cache_buster_after_action(xhr, res))
    })
    .await
}

pub async fn course_destroy(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let al = accept_language(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let html = !crate::routes::inbox::wants_json(&req);
    api::serve_json(app, req, move |call| async move {
        destroy_inner(call, AlertCtx::Course(course_id), id, al, html).await.map(|res| cache_buster_after_action(xhr, res))
    })
    .await
}

enum AlertCtx {
    Account(String),
    Course(String),
}

struct ResolvedCtx {
    context_type: &'static str,
    context_id: i64,
    account_id: i64,
    root_account_id: i64,
    location_prefix: String,
}

/// `html`: a refusal renders Rails' 401 page in the context.
async fn resolve_and_authorize(
    call: &Call,
    ctx_kind: AlertCtx,
    html: bool,
) -> Result<Result<ResolvedCtx, Response>, Fallback> {
    if let Some(r) = require_user(call)? {
        return Ok(Err(r));
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    match ctx_kind {
        AlertCtx::Account(raw) => {
            let acct = match resolve_account(call, &raw).await? {
                Ok(a) => a,
                Err(r) => return Ok(Err(r)),
            };
            english_account(call, acct.id).await?;
            let root_id = acct.resolved_root_account_id();
            let scope = GroupScope {
                users: vec![UserId(me)],
                accounts: vec![AccountId(acct.id), AccountId(root_id)],
                ..Default::default()
            };
            let mut perm = Perm::load(call, &scope).await?;
            if !perm
                .ask(|p| {
                    p.grants(
                        p.account(AccountId(acct.id)),
                        Some(UserId(me)),
                        "manage_interaction_alerts",
                    )
                })
                .await?
            {
                if html {
                    return Err(Fallback::unauthorized_at(ErrorAt::new("Account", acct.id, None)));
                }
                return Ok(Err(unauthorized(call)));
            }
            Ok(Ok(ResolvedCtx {
                context_type: "Account",
                context_id: acct.id,
                account_id: acct.id,
                root_account_id: root_id,
                location_prefix: format!("/accounts/{}/alerts", acct.id),
            }))
        }
        AlertCtx::Course(raw) => {
            let raw = strip_json(&raw);
            // `get_context` raises outside /api: Rails' page 404, no context
            let Some(id) = crate::api::find::course_id(call, raw).await? else {
                return Err(Fallback::not_found_at(ErrorAt::default()));
            };
            let Some(course) = edb::find_course_csp(pool, id).await? else {
                return Ok(Err(call.error(ApiError::NotFound)));
            };
            english_account(call, course.account_id).await?;
            let scope = GroupScope {
                users: vec![UserId(me)],
                courses: vec![CourseId(course.id)],
                accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
                ..Default::default()
            };
            let mut perm = Perm::load(call, &scope).await?;
            if !perm
                .ask(|p| {
                    let Some(c) = p.facts.courses.get(&CourseId(course.id)) else {
                        return false;
                    };
                    p.grants(c, Some(UserId(me)), "manage_interaction_alerts")
                })
                .await?
            {
                if html {
                    return Err(Fallback::unauthorized_at(ErrorAt::new("Course", course.id, None)));
                }
                return Ok(Err(unauthorized(call)));
            }
            Ok(Ok(ResolvedCtx {
                context_type: "Course",
                context_id: course.id,
                account_id: course.account_id,
                root_account_id: course.root_account_id,
                location_prefix: format!("/courses/{}/alerts", course.id),
            }))
        }
    }
}

async fn load_account_roles_for_ctx(
    pool: &canvas_db::PgPool,
    account_id: i64,
    root_account_id: i64,
) -> Result<Vec<rdb::RoleRow>, Fallback> {
    let chain = adb::account_chain(pool, account_id).await?;
    let chain_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let mut roles = rdb::built_in_roles(pool, root_account_id).await?;
    let custom = rdb::custom_roles_in_accounts(pool, &chain_ids, &["active"]).await?;
    roles.extend(custom);
    Ok(roles)
}

struct ParsedAlertInput {
    recipients_yaml: String,
    repetition: Option<Option<i32>>,
    criteria: Option<Vec<(String, f64)>>,
    errors: Map<String, Value>,
}

/// `params[:alert][:recipients]` in `convert_recipients`.
fn alert_hash(call: &Call) -> Result<&indexmap::IndexMap<String, Param>, Fallback> {
    match call.params.value("alert") {
        Some(Param::Hash(m)) => Ok(m),
        None | Some(Param::Null) => Err(Fallback::nil_method("[]")),
        // `String#[]` / `Array#[]` with a Symbol
        Some(Param::Str(_) | Param::List(_)) => {
            Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()))
        }
        Some(_) => Err(Fallback("non-hash alert param")),
    }
}

fn parse_alert_params(
    call: &Call,
    roles: &[rdb::RoleRow],
    require_criteria: bool,
) -> Result<ParsedAlertInput, Fallback> {
    // `convert_recipients`: `params[:alert][:recipients]`
    let alert_map = alert_hash(call)?;
    let mut errors = Map::new();

    // Recipients (`convert_recipients`)
    let mut yaml_recipients: Vec<Yaml> = Vec::new();
    if let Some(rec_param) = alert_map.get("recipients") {
        let items: Vec<&Param> = match rec_param {
            Param::List(list) => list.iter().collect(),
            Param::Null => Vec::new(),
            other => vec![other],
        };
        for item in items {
            let Some(s) = item.text() else {
                return Err(Fallback("non-scalar alert recipient"));
            };
            if let Some(sym) = s.strip_prefix(':') {
                yaml_recipients.push(Yaml::Symbol(sym.to_string()));
            } else if let Ok(rid) = s.parse::<i64>() {
                if let Some(role) = roles.iter().find(|r| r.id == rid) {
                    yaml_recipients.push(Yaml::Hash(vec![(
                        Yaml::Symbol("role_id".into()),
                        Yaml::Int(role.id),
                    )]));
                }
            }
        }
    }
    if yaml_recipients.is_empty() {
        errors.insert(
            "recipients".into(),
            json!([{ "attribute": "recipients", "type": "blank", "message": "can't be blank" }]),
        );
    }

    // Repetition (`infer_defaults`: blank -> nil)
    let repetition = match alert_map.get("repetition") {
        None => None,
        Some(Param::Null) => Some(None),
        Some(p) => {
            let s = p.text().unwrap_or("").trim();
            if s.is_empty() {
                Some(None)
            } else {
                Some(Some(
                    s.parse::<i32>()
                        .map_err(|_| Fallback("non-integer alert repetition"))?,
                ))
            }
        }
    };

    // Criteria
    let mut bad_threshold = false;
    let criteria = if let Some(crit_param) = alert_map.get("criteria") {
        let mut list_out: Vec<(String, f64)> = Vec::new();
        let list = match crit_param {
            Param::List(l) => l.as_slice(),
            Param::Null => &[],
            _ => return Err(Fallback("non-list alert criteria")),
        };
        for item in list {
            let Param::Hash(m) = item else {
                return Err(Fallback("non-hash alert criterion"));
            };
            let ctype = m
                .get("criterion_type")
                .and_then(Param::text)
                .unwrap_or("")
                .to_string();
            let thresh_str = m.get("threshold").and_then(Param::text).unwrap_or("");
            let thresh = thresh_str.trim().parse::<f64>().unwrap_or(-1.0);
            if !thresh.is_finite() || thresh < 0.0 {
                bad_threshold = true;
            }
            list_out.push((ctype, thresh));
        }
        if list_out.is_empty() {
            errors.insert(
                "criteria".into(),
                json!([{ "attribute": "criteria", "type": "blank", "message": "can't be blank" }]),
            );
        } else if bad_threshold {
            errors.insert(
                "criteria.threshold".into(),
                json!([{
                    "attribute": "criteria.threshold",
                    "type": "greater_than_or_equal_to",
                    "message": "must be greater than or equal to 0"
                }]),
            );
        }
        Some(list_out)
    } else {
        if require_criteria {
            errors.insert(
                "criteria".into(),
                json!([{ "attribute": "criteria", "type": "blank", "message": "can't be blank" }]),
            );
        }
        None
    };

    let recipients_yaml = yaml::encode(&Yaml::Array(yaml_recipients));
    Ok(ParsedAlertInput {
        recipients_yaml,
        repetition,
        criteria,
        errors,
    })
}

/// Serialize `Alert#as_json`, shared between `AlertsController` and `accounts#settings`.
pub(crate) fn alert_as_json(
    alert: &AlertRow,
    criteria: &[AlertCriterionRow],
    roles: &[rdb::RoleRow],
) -> Result<Value, Fallback> {
    let raw_rec = crate::api::raised::yaml(&alert.recipients)?;
    let rec_list = match raw_rec {
        Yaml::Array(a) => a,
        Yaml::Nil => Vec::new(),
        _ => return Err(Fallback("unexpected alert recipients yaml shape")),
    };
    let mut converted: Vec<Value> = Vec::with_capacity(rec_list.len());
    for r in rec_list {
        match r {
            Yaml::Symbol(sym) => converted.push(json!(format!(":{sym}"))),
            Yaml::Str(role_name) => {
                let role = roles
                    .iter()
                    .find(|ro| ro.name == role_name)
                    .ok_or(Fallback("alert recipient role_name missing"))?;
                converted.push(json!(role.id));
            }
            Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => {
                let rid = entries.iter().find_map(|(k, v)| match (k, v) {
                    (Yaml::Symbol(s) | Yaml::Str(s), Yaml::Int(n)) if s == "role_id" => Some(*n),
                    _ => None,
                });
                let rid = rid.ok_or(Fallback("alert recipient hash missing role_id"))?;
                converted.push(json!(rid));
            }
            _ => return Err(Fallback("unsupported alert recipient yaml item")),
        }
    }
    let crit_json: Vec<Value> = criteria
        .iter()
        .map(|c| {
            json!({
                "id": c.id,
                "alert_id": c.alert_id,
                "criterion_type": c.criterion_type,
                "threshold": c.threshold,
            })
        })
        .collect();
    Ok(json!({
        "id": alert.id,
        "criteria": crit_json,
        "recipients": converted,
        "repetition": alert.repetition,
    }))
}

async fn create_inner(call: Call, ctx_kind: AlertCtx, al: Option<String>, html: bool) -> Outcome {
    english(&call, al.as_deref()).await?;
    let ctx = match resolve_and_authorize(&call, ctx_kind, html).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    let pool = call.ctx.app.db.default_pool();
    let roles = load_account_roles_for_ctx(pool, ctx.account_id, ctx.root_account_id).await?;
    let parsed = parse_alert_params(&call, &roles, true)?;
    if !parsed.errors.is_empty() {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "errors": Value::Object(parsed.errors) }),
        ));
    }
    let now = call.ctx.clock.now_naive();
    let (alert, criteria) = edb::insert_alert(
        pool,
        ctx.context_type,
        ctx.context_id,
        &parsed.recipients_yaml,
        parsed.repetition.flatten(),
        parsed.criteria.as_deref().unwrap_or(&[]),
        now,
    )
    .await?;
    let body =
        alert_as_json(&alert, &criteria, &roles).map_err(crate::api::Fallback::after_write)?;
    let mut res = call.json(body);
    let loc = format!("{}/{}", ctx.location_prefix, alert.id);
    if let Ok(hv) = HeaderValue::from_str(&loc) {
        res.headers_mut().insert(header::LOCATION, hv);
    }
    Ok(res)
}

async fn update_inner(
    call: Call,
    ctx_kind: AlertCtx,
    id_raw: String,
    al: Option<String>,
    html: bool,
) -> Outcome {
    english(&call, al.as_deref()).await?;
    let ctx = match resolve_and_authorize(&call, ctx_kind, html).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    // `convert_recipients` runs before the `find`
    alert_hash(&call)?;
    let Some(aid) = GlobalId::parse(strip_json(&id_raw)).filter(|g| g.shard() == 0).map(|g| g.0) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) =
        edb::find_alert_in_context(pool, aid, ctx.context_type, ctx.context_id).await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    let roles = load_account_roles_for_ctx(pool, ctx.account_id, ctx.root_account_id).await?;
    let parsed = parse_alert_params(&call, &roles, false)?;
    if !parsed.errors.is_empty() {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "errors": Value::Object(parsed.errors) }),
        ));
    }
    let now = call.ctx.clock.now_naive();
    let final_rep = match parsed.repetition {
        Some(v) => v,
        None => existing.repetition,
    };
    let (alert, criteria) = edb::update_alert(
        pool,
        aid,
        &parsed.recipients_yaml,
        final_rep,
        parsed.criteria.as_deref(),
        now,
    )
    .await?;
    let body =
        alert_as_json(&alert, &criteria, &roles).map_err(crate::api::Fallback::after_write)?;
    let mut res = call.json(body);
    let loc = format!("{}/{}", ctx.location_prefix, alert.id);
    if let Ok(hv) = HeaderValue::from_str(&loc) {
        res.headers_mut().insert(header::LOCATION, hv);
    }
    Ok(res)
}

async fn destroy_inner(
    call: Call,
    ctx_kind: AlertCtx,
    id_raw: String,
    al: Option<String>,
    html: bool,
) -> Outcome {
    english(&call, al.as_deref()).await?;
    let ctx = match resolve_and_authorize(&call, ctx_kind, html).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    let Some(aid) = GlobalId::parse(strip_json(&id_raw)).filter(|g| g.shard() == 0).map(|g| g.0) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) =
        edb::find_alert_in_context(pool, aid, ctx.context_type, ctx.context_id).await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    let criteria = edb::load_alert_criteria(pool, &[existing.id]).await?;
    let roles = load_account_roles_for_ctx(pool, ctx.account_id, ctx.root_account_id).await?;
    let body = alert_as_json(&existing, &criteria, &roles)?;
    edb::delete_alert(pool, existing.id).await?;
    Ok(call.json(body))
}
