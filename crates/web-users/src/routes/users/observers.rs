//! Observees, Observer Alerts, Observer Alert Thresholds, and Observer Pairing Codes:
//! - `UserObserveesController` (`index`, `observers`, `create`, `show`, `show_observer`, `update`, `destroy`)
//! - `ObserverAlertsApiController` (`alerts_by_student`, `alerts_count`, `update`)
//! - `ObserverAlertThresholdsApiController` (`index`, `show`, `create`, `update`, `destroy`)
//! - `ObserverPairingCodesApiController` (`create`)

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use base64::Engine as _;
use canvas_db::users_rows as db;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::{Need, Rows, View};
use chrono::Duration;
use serde_json::{Map, Value, json};

use super::{Outcome, Perm, fmt_time, require_user, ruby_array, unauthorized};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};

const ALERT_TYPES_WITH_THRESHOLD: &[&str] = &[
    "assignment_grade_high",
    "assignment_grade_low",
    "course_grade_high",
    "course_grade_low",
];

const ALERT_TYPES_WITHOUT_THRESHOLD: &[&str] = &[
    "assignment_missing",
    "course_announcement",
    "institution_announcement",
];

// ============================================================================
// Route entrypoints
// ============================================================================

pub async fn observees_index(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| observees_index_action(call, user_id)).await
}

pub async fn observers_index(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| observers_index_action(call, user_id)).await
}

pub async fn observees_create(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    api::serve_body(app, req, 64 << 20, None, move |call, body, _| {
        observees_create_action(call, user_id, parts, body)
    }).await
}

pub async fn observees_show(
    State(app): State<AppState>,
    Path((user_id, observee_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| observees_show_action(call, user_id, observee_id)).await
}

pub async fn observers_show(
    State(app): State<AppState>,
    Path((user_id, observer_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| observers_show_action(call, user_id, observer_id)).await
}

pub async fn observees_update(
    State(app): State<AppState>,
    Path((user_id, observee_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| observees_update_action(call, user_id, observee_id)).await
}

pub async fn observees_destroy(
    State(app): State<AppState>,
    Path((user_id, observee_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| observees_destroy_action(call, user_id, observee_id)).await
}

pub async fn alerts_by_student(
    State(app): State<AppState>,
    Path((user_id, student_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| alerts_by_student_action(call, user_id, student_id)).await
}

pub async fn alerts_count(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| alerts_count_action(call, user_id)).await
}

pub async fn alerts_update(
    State(app): State<AppState>,
    Path((user_id, alert_id, workflow_state)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        alerts_update_action(call, user_id, alert_id, workflow_state)
    })
    .await
}

pub async fn thresholds_index(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| thresholds_index_action(call, user_id)).await
}

pub async fn thresholds_show(
    State(app): State<AppState>,
    Path((user_id, threshold_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| thresholds_show_action(call, user_id, threshold_id)).await
}

pub async fn thresholds_create(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| thresholds_create_action(call, user_id)).await
}

pub async fn thresholds_update(
    State(app): State<AppState>,
    Path((user_id, threshold_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| thresholds_update_action(call, user_id, threshold_id)).await
}

pub async fn thresholds_destroy(
    State(app): State<AppState>,
    Path((user_id, threshold_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| thresholds_destroy_action(call, user_id, threshold_id)).await
}

pub async fn pairing_codes_create(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| pairing_codes_create_action(call, user_id)).await
}

// ============================================================================
// UserObserveesController helpers & actions
// ============================================================================

async fn common_root_accounts_with_perms(
    call: &Call,
    me: i64,
    user_ids: &[i64],
    filter_ra: Option<i64>,
) -> Result<Option<Vec<i64>>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let matching = db::common_root_account_ids(pool, user_ids, filter_ra).await?;
    if matching.is_empty() {
        return Ok(None);
    }
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: matching.iter().copied().map(AccountId).collect(),
        ..GroupScope::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            matching
                .iter()
                .copied()
                .filter(|&aid| p.grants(p.account(AccountId(aid)), Some(UserId(me)), "manage_user_observers"))
                .collect::<Vec<_>>()
        })
        .await?;
    Ok(Some(allowed))
}

async fn resolve_new_link_root_account(call: &Call) -> Result<Result<Option<i64>, Response>, Fallback> {
    match call.params.get("root_account_id") {
        Some("all") => Ok(Ok(None)),
        None => Ok(Ok(Some(call.ctx.domain_root_account.id))),
        Some(raw) => {
            let aid = super::api_find_account(&call.ctx, raw).await?;
            let pool = call.ctx.app.db.default_pool();
            if canvas_db::accounts::find(pool, aid).await?.is_none() {
                return Ok(Err(call.error(ApiError::NotFound)));
            }
            Ok(Ok(Some(aid)))
        }
    }
}

async fn self_or_admin_check(
    call: &Call,
    me: i64,
    target_user_id: i64,
) -> Result<Result<Option<Vec<i64>>, Response>, Fallback> {
    if target_user_id == me {
        return Ok(Ok(None));
    }
    match common_root_accounts_with_perms(call, me, &[target_user_id], None).await? {
        None => Ok(Err(call.error(ApiError::NotFound))),
        Some(v) if v.is_empty() => Ok(Err(unauthorized(call))),
        Some(v) => Ok(Ok(Some(v))),
    }
}

async fn render_observed_users_json(
    call: &Call,
    me: i64,
    users_ids: &[i64],
    includes: &[String],
    for_observers_action: bool,
    primary_user_id: i64,
    admin_ra_filter: Option<&[i64]>,
) -> Result<Vec<Value>, Fallback> {
    render_observed_users_json_in(call, me, users_ids, includes, for_observers_action, primary_user_id, admin_ra_filter, false).await
}

/// `users_json(users, @current_user, session, includes, @domain_root_account)`
/// when `in_root_account` (the index actions), else `user_json` with no context.
#[allow(clippy::too_many_arguments)]
async fn render_observed_users_json_in(
    call: &Call,
    me: i64,
    users_ids: &[i64],
    includes: &[String],
    for_observers_action: bool,
    primary_user_id: i64,
    admin_ra_filter: Option<&[i64]>,
    in_root_account: bool,
) -> Result<Vec<Value>, Fallback> {
    if users_ids.is_empty() {
        return Ok(vec![]);
    }
    let pool = call.ctx.app.db.default_pool();
    let root_id = call.ctx.domain_root_account.id;
    let need = Need {
        users: users_ids.to_vec(),
        viewer: Some(me),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, root_id).await?;
    let pscope = rows.policy_scope(Some(me), root_id);
    let mut perm = Perm::load(call, &pscope).await?;
    let links = if for_observers_action {
        db::observation_links_for_student(pool, primary_user_id, users_ids, admin_ra_filter).await?
    } else {
        db::observation_links_for_observer(pool, primary_user_id, users_ids, admin_ra_filter).await?
    };
    // A cross-shard link has a row on each shard; Rails reads one of them
    let mut ra_map: HashMap<i64, Vec<Value>> = HashMap::new();
    for (uid, ra_id) in links {
        let ids = ra_map.entry(uid).or_default();
        let ra_id = Value::from(ra_id);
        if !ids.contains(&ra_id) {
            ids.push(ra_id);
        }
    }

    let mut extra = HashMap::new();
    let mut lti_ids = HashMap::new();
    let mut past_uuids = HashMap::new();
    let mut includes = includes.to_vec();
    if in_root_account {
        if includes.iter().any(|s| s == "confirmation_url")
            && !perm.ask(|p| p.grants(p.account(AccountId(root_id)), Some(UserId(me)), "manage_user_logins")).await?
        {
            includes.retain(|s| s != "confirmation_url");
        }
        for &uid in users_ids {
            let user = db::find_user(pool, uid).await?.ok_or(Fallback::NOT_FOUND)?;
            extra.insert(uid, super::profile_api::load_extra_user_data(
                call, &mut perm, &rows, me, &user, root_id, &includes,
            ).await?);
            if includes.iter().any(|s| s == "lti_id") {
                let old = canvas_db::lti_rows::find_past_lti_id(pool, uid, "Account", root_id).await?;
                lti_ids.insert(uid, old.or(user.lti_context_id));
            }
            if includes.iter().any(|s| s == "uuid") && rows.users[&uid].has_past_lti_ids {
                if let Some(old) = db::user_past_lti_uuid(pool, uid, root_id, "Account").await? {
                    if Some(&old) != user.uuid.as_ref() {
                        past_uuids.insert(uid, old);
                    }
                }
            }
        }
    }

    let origin = call.origin.as_str();
    let out = perm
        .ask(|p| {
            let view = View {
                p,
                rows: &rows,
                viewer: Some(me),
                domain_root: root_id,
                origin,
            };
            let mut out = Vec::with_capacity(users_ids.len());
            for &uid in users_ids {
                let mut obj = if let Some(data) = extra.get(&uid) {
                    super::profile_api::build_user_json_full(&view, uid, root_id, &includes, data)
                } else {
                    view.user_json_plain(uid)
                };
                if let Some(lti_id) = lti_ids.get(&uid) {
                    obj.insert("lti_id".into(), json!(lti_id));
                }
                if let Some(past) = past_uuids.get(&uid) {
                    obj.insert("past_uuid".into(), json!(past));
                }
                let ra_ids = ra_map.get(&uid).cloned().unwrap_or_default();
                obj.insert("observation_link_root_account_ids".into(), Value::Array(ra_ids));
                out.push(Value::Object(obj));
            }
            out
        })
        .await?;
    Ok(out)
}

async fn observees_index_action(call: Call, user_id_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let observer_id = super::api_find_user(&call.ctx, &user_id_raw).await?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_active_user(pool, observer_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let admin_ras = match self_or_admin_check(&call, me, observer_id).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let includes = ruby_array(&call.params, "include");
    if includes.iter().any(|s| s == "uuid" || s == "lti_id") {
        crate::after_write::note_no_context();
        // Rails `UserObserveesController#index` has a NameError bug referencing `users` instead of `observed_users`
        return Err(Fallback::raised(
            "NameError",
            "undefined local variable or method 'users' for an instance of UserObserveesController".into(),
        ));
    }
    let mut ids = db::linked_student_ids(pool, observer_id).await?;
    if ids.len() > 1 {
        let need = Need { users: ids.clone(), ..Need::default() };
        let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
        ids.sort_by(|a, b| {
            let sa = rows.users.get(a).map(canvas_serializers::user::sortable_name).unwrap_or_default();
            let sb = rows.users.get(b).map(canvas_serializers::user::sortable_name).unwrap_or_default();
            sa.to_lowercase().cmp(&sb.to_lowercase()).then_with(|| a.cmp(b))
        });
    }
    let Some(page) = Page::from_params(&call.params, ids.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let slice = page.slice(&ids);
    let data = render_observed_users_json_in(
        &call,
        me,
        slice,
        &includes,
        false,
        observer_id,
        admin_ras.as_deref(),
        true,
    )
    .await?;
    let base = format!("{}/api/v1/users/{user_id_raw}/observees", call.origin);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(data)), &link))
}

async fn observers_index_action(call: Call, user_id_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let student_id = super::api_find_user(&call.ctx, &user_id_raw).await?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_active_user(pool, student_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let admin_ras = match self_or_admin_check(&call, me, student_id).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let includes = ruby_array(&call.params, "include");
    let mut ids = db::linked_observer_ids(pool, student_id).await?;
    if ids.len() > 1 {
        let need = Need { users: ids.clone(), ..Need::default() };
        let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
        ids.sort_by(|a, b| {
            let sa = rows.users.get(a).map(canvas_serializers::user::sortable_name).unwrap_or_default();
            let sb = rows.users.get(b).map(canvas_serializers::user::sortable_name).unwrap_or_default();
            sa.to_lowercase().cmp(&sb.to_lowercase()).then_with(|| a.cmp(b))
        });
    }
    let Some(page) = Page::from_params(&call.params, ids.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let slice = page.slice(&ids);
    let data = render_observed_users_json_in(
        &call,
        me,
        slice,
        &includes,
        true,
        student_id,
        admin_ras.as_deref(),
        true,
    )
    .await?;
    let base = format!("{}/api/v1/users/{user_id_raw}/observers", call.origin);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(data)), &link))
}

async fn observees_show_action(call: Call, user_id_raw: String, observee_id_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let observer_id = super::api_find_user(&call.ctx, &user_id_raw).await?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_active_user(pool, observer_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let admin_ras = match self_or_admin_check(&call, me, observer_id).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let student_id = super::api_find_user(&call.ctx, &observee_id_raw).await?;
    if db::find_active_user(pool, student_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    if !db::has_observation_link(pool, observer_id, student_id, None).await? {
        return Ok(call.error(ApiError::NotFound));
    }
    let mut data = render_observed_users_json(
        &call,
        me,
        &[student_id],
        &[],
        false,
        observer_id,
        admin_ras.as_deref(),
    )
    .await?;
    Ok(call.json(data.pop().unwrap()))
}

async fn observers_show_action(call: Call, user_id_raw: String, observer_id_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let student_id = super::api_find_user(&call.ctx, &user_id_raw).await?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_active_user(pool, student_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let admin_ras = match self_or_admin_check(&call, me, student_id).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let observer_id = super::api_find_user(&call.ctx, &observer_id_raw).await?;
    if db::find_active_user(pool, observer_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    if !db::has_observation_link(pool, observer_id, student_id, None).await? {
        return Ok(call.error(ApiError::NotFound));
    }
    let mut data = render_observed_users_json(
        &call,
        me,
        &[observer_id],
        &[],
        true,
        student_id,
        admin_ras.as_deref(),
    )
    .await?;
    Ok(call.json(data.pop().unwrap()))
}

async fn observees_create_action(
    call: Call, user_id_raw: String, parts: axum::http::request::Parts, body: axum::body::Bytes,
) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let observer_id = super::api_find_user(&call.ctx, &user_id_raw).await?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_active_user(pool, observer_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let admin_ras = match self_or_admin_check(&call, me, observer_id).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };

    let now = call.ctx.clock.now_naive();
    let (student_id, pairing_code_id) = if let Some(tok) = call.params.get("access_token") {
        // `AccessToken.authenticate(params[:access_token])&.user`
        let hashes: Vec<String> =
            call.ctx.app.encryption_keys.iter().map(|k| canvas_core::token::hashed(tok, k)).collect();
        let unknown = || call.error(ApiError::Json(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "errors": [{ "message": "Unknown observee." }] }),
        ));
        let Some(token) = canvas_db::respondus_rows::token_by_crypted(pool, &hashes).await? else {
            return Ok(unknown());
        };
        let blocked = crate::routes::lti::dev_key_test_cluster_blocked(pool, token.key_test_cluster_only.unwrap_or(false)).await?;
        // AccessToken.authenticate rotates the digest before checking
        // usability, even when the token turns out to have expired.
        if let Some(hash) = hashes.first().filter(|h| Some(h.as_str()) != token.crypted_token.as_deref()) {
            canvas_db::respondus_rows::rehash_access_token(pool, token.id, hash, now).await?;
        }
        let usable = !blocked
            && !token.permanent_expires_at.is_some_and(|x| x < now)
            && token.workflow_state != "pending"
            && (token.developer_key_id.is_none() || token.key_workflow_state.as_deref() == Some("active"))
            && !(token.key_auto_expire_tokens == Some(true) && token.expires_at.is_some_and(|x| x < now));
        let Some(student) = token.user_id.filter(|_| usable) else {
            return Ok(unknown());
        };
        return link_verified_observee(&call, me, observer_id, student, admin_ras, None).await.map_err(Fallback::after_write);
    } else if let Some(code_str) = call.params.get("pairing_code") {
        let Some(code_row) = db::find_active_pairing_code(pool, code_str, now).await? else {
            return Ok(call.error(ApiError::Json(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "errors": [{ "message": "Invalid pairing code." }] }),
            )));
        };
        (code_row.user_id, Some(code_row.id))
    } else {
        return observees_create_by_credentials(call, me, observer_id, admin_ras, parts, body).await;
    };
    link_verified_observee(&call, me, observer_id, student_id, admin_ras, pairing_code_id).await
}

async fn link_verified_observee(
    call: &Call,
    me: i64,
    observer_id: i64,
    student_id: i64,
    admin_ras: Option<Vec<i64>>,
    pairing_code_id: Option<i64>,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let filter_ra = match resolve_new_link_root_account(call).await? {
        Ok(ra) => ra,
        Err(res) => return Ok(res),
    };
    let mut common_ras =
        db::common_root_account_ids(pool, &[observer_id, student_id], filter_ra).await?;
    if observer_id != me {
        let allowed_set: HashSet<i64> = admin_ras.clone().unwrap_or_default().into_iter().collect();
        common_ras.retain(|ra| allowed_set.contains(ra));
        if common_ras.is_empty() {
            // Rails destroys the pairing code before checking admin perms on common_root_accounts
            if let Some(id) = pairing_code_id {
                db::soft_delete_pairing_code(pool, id, now).await?;
            }
            return Ok(unauthorized(call));
        }
    }
    add_observation_links(call, observer_id, student_id, &common_ras, now).await?;
    if let Some(id) = pairing_code_id {
        db::soft_delete_pairing_code(pool, id, now).await.map_err(Fallback::after_write)?;
    }
    let mut data = render_observed_users_json(
        call,
        me,
        &[student_id],
        &[],
        false,
        observer_id,
        admin_ras.as_deref(),
    )
    .await.map_err(Fallback::after_write)?;
    Ok(call.json(data.pop().unwrap()))
}

/// `UserObserveesController#create` with `observee[unique_id]` and
/// `observee[password]`: the observee's login in the domain root account,
/// then `Pseudonym.authenticate` against the root and its trusted accounts.
async fn observees_create_by_credentials(
    call: Call,
    me: i64,
    observer_id: i64,
    admin_ras: Option<Vec<i64>>,
    parts: axum::http::request::Parts,
    body: axum::body::Bytes,
) -> Outcome {
    use canvas_db::auth_rows as adb;
    use crate::routes::auth::crypto::verify_pseudonym_password;
    let pool = call.ctx.app.db.default_pool();
    let root_id = call.ctx.domain_root_account.id;
    let unknown = || {
        call.error(ApiError::Json(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "errors": [{ "message": "Unknown observee." }] }),
        ))
    };
    let (unique_id, password) = match call.params.value("observee") {
        None | Some(Param::Null) => return Err(Fallback::nil_method("[]")),
        Some(Param::Hash(h)) => {
            let Some(u) = h.get("unique_id").and_then(Param::text) else {
                return Ok(unknown());
            };
            let pw = h.get("password").and_then(Param::text).unwrap_or("");
            (u, pw)
        }
        Some(Param::Str(_) | Param::List(_)) => {
            return Err(Fallback::raised(
                "TypeError",
                "no implicit conversion of Symbol into Integer".into(),
            ));
        }
        Some(other) => return Err(Fallback::no_method_on("[]", other)),
    };
    let norm = unique_id.trim().to_lowercase();
    // `@domain_root_account.pseudonyms.active_only.by_unique_id(...).first`
    let Some(observee) = adb::find_pseudonyms_in_accounts_by_unique_id(pool, &[root_id], &norm).await?.into_iter().next() else {
        return Ok(unknown());
    };
    let student_id = observee.user_id;
    let filter_ra = match resolve_new_link_root_account(&call).await? {
        Ok(ra) => ra,
        Err(res) => return Ok(res),
    };
    let mut common_ras = db::common_root_account_ids(pool, &[observer_id, student_id], filter_ra).await?;
    if common_ras.is_empty() {
        return Ok(unknown());
    }
    if adb::parent_registration(pool, root_id).await? {
        // The session includes ActionController::Parameters, which Marshal
        // can't dump. ShowExceptions rescues the cookie middleware's TypeError.
        return Ok(crate::page::error_pages::dispatch_exception(
            call.ctx.app.clone(), parts, body, "TypeError", "can't dump IO", true,
        ).await);
    }
    // `Pseudonym.authenticate(params[:observee], [root] + trusted_account_ids)`
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let mut accounts = vec![root_id];
    accounts.extend(site_admin.filter(|&sa| sa != root_id));
    let mut matched: Vec<(i64, i64)> = Vec::new();
    let mut attempts = Vec::new();
    if !unique_id.trim().is_empty() && !password.trim().is_empty() {
        if unique_id.len() > 255 {
            return Ok(unknown());
        }
        for ps in adb::find_pseudonyms_in_accounts_by_unique_id(pool, &accounts, &norm).await? {
            let acct = adb::find_account(pool, ps.account_id).await?;
            if let Some(provider) = crate::routes::auth::ldap_provider_for_password(&call.ctx, &ps, password).await? {
                let infer = ps.authentication_provider_id.is_none().then_some(provider);
                attempts.push((ps, true, false, infer, acct));
                continue;
            }
            if ps.authentication_provider_type.as_deref().is_some_and(|t| t != "canvas") {
                attempts.push((ps, false, false, None, acct));
                continue;
            }
            let canvas_ids = canvas_db::users_profile_form::active_provider_ids(pool, ps.account_id, "canvas").await?;
            if ps.authentication_provider_id.is_none() && canvas_ids.is_empty() {
                continue;
            }
            let (valid, needs_rehash) = verify_pseudonym_password(
                &ps.crypted_password,
                &ps.password_salt,
                ps.sis_ssha.as_deref(),
                ps.password_auto_generated.unwrap_or(false),
                password,
            );
            let provider = if valid && ps.authentication_provider_id.is_none() {
                super::profile_update::inferred_canvas_provider(&call, ps.account_id, &canvas_ids).await?
            } else {
                None
            };
            attempts.push((ps, valid, needs_rehash, provider, acct));
        }
    }
    let now = call.ctx.clock.now_naive();
    for (ps, valid, needs_rehash, provider, acct) in attempts {
        if valid && needs_rehash {
            super::profile_update::save_password(&call, ps.id, password, provider, None).await.map_err(Fallback::after_write)?;
        } else if let Some(id) = provider {
            canvas_db::users_profile_form::set_inferred_provider(pool, ps.id, id, now).await.map_err(Fallback::after_write)?;
        }
        if crate::routes::auth::audit_login_registry(pool, call.ctx.app.test_mode, &ps, acct.as_ref(), valid, now)
            .await
            .is_some()
        {
            // Stop at the first login limit. A registry refusal must
            // not authorize an observer link or replay the login attempt.
            return Ok(call.error(ApiError::Json(StatusCode::UNAUTHORIZED,
                json!({ "errors": [{ "message": "Invalid credentials provided." }] }))));
        }
        if valid {
            matched.push((ps.user_id, ps.account_id));
        }
    }
    let one_user = matched.iter().map(|m| m.0).collect::<HashSet<_>>().len() == 1;
    let has_site_admin = matched.iter().any(|m| Some(m.1) == site_admin);
    if !(one_user || has_site_admin) {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNAUTHORIZED,
            json!({ "errors": [{ "message": "Invalid credentials provided." }] }),
        )));
    }
    if observer_id != me {
        let allowed_set: HashSet<i64> = admin_ras.clone().unwrap_or_default().into_iter().collect();
        common_ras.retain(|ra| allowed_set.contains(ra));
        if common_ras.is_empty() {
            return Ok(unauthorized(&call));
        }
    }
    let now = call.ctx.clock.now_naive();
    add_observation_links(&call, observer_id, student_id, &common_ras, now).await.map_err(Fallback::after_write)?;
    let mut data = render_observed_users_json(&call, me, &[student_id], &[], false, observer_id, admin_ras.as_deref())
        .await.map_err(Fallback::after_write)?;
    Ok(call.json(data.pop().unwrap()))
}

async fn add_observation_links(
    call: &Call,
    observer_id: i64,
    student_id: i64,
    roots: &[i64],
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let mut new_roots = Vec::new();
    for &ra in roots {
        if !db::has_observation_link(pool, observer_id, student_id, Some(ra)).await? {
            new_roots.push(ra);
        }
    }
    if !new_roots.is_empty() {
        for &ra in &new_roots {
            db::create_or_restore_observation_link(pool, student_id, observer_id, ra, now)
                .await.map_err(Fallback::after_write)?;
            db::touch_user(pool, student_id, now).await.map_err(Fallback::after_write)?;
        }
        db::touch_user(pool, observer_id, now).await.map_err(Fallback::after_write)?;
        create_linked_enrollments(call, observer_id, student_id, &new_roots, now)
            .await.map_err(Fallback::after_write)?;
    }
    Ok(())
}

/// `UserObservationLink#create_linked_enrollments`, after the links commit.
pub(super) async fn create_linked_enrollments(
    call: &Call,
    observer_id: i64,
    student_id: i64,
    root_ids: &[i64],
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_db::enrollments_store as store;
    let pool = call.ctx.app.db.default_pool();
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let mut roots = root_ids.to_vec();
    if let Some(sa) = site_admin {
        if root_ids.iter().any(|&r| r != sa) {
            roots.push(sa);
        }
    }
    let pending = db::find_active_user(pool, observer_id).await?.is_some_and(|u| u.workflow_state == "creation_pending");
    let fake = crate::auth::is_fake_student(pool, observer_id).await?;
    let mut todo = Vec::new();
    for e in db::linkable_student_enrollments(pool, student_id, &roots).await? {
        let existing = match db::observer_enrollment_in_section(pool, observer_id, student_id, e.course_section_id).await? {
            Some((_, ws)) if ws != "deleted" && ws != "inactive" => continue,
            Some((id, _)) => Some(id),
            None => None,
        };
        if !store::user_has_pseudonym_in_account(pool, observer_id, e.root_account_id).await?
            && !(pending && store::user_has_enrollment_in_course(pool, observer_id, e.course_id).await?)
        {
            continue;
        }
        let Some(course) = store::course_by_id(pool, e.course_id).await? else { continue };
        let Some(section) = store::section_by_id(pool, e.course_section_id).await? else { continue };
        let term = store::term_by_id(pool, course.root_account_id, course.enrollment_term_id).await?;
        let overrides = store::term_overrides(pool, &[course.enrollment_term_id]).await?;
        let workflow = if e.workflow_state == "invited" { "active" } else { &e.workflow_state };
        let state = crate::routes::enrollments::api::compute_enrollment_state(
            workflow, "ObserverEnrollment", e.start_at.map(Into::into), e.end_at.map(Into::into), &course, &section, term.as_ref(), &overrides, now,
        );
        let role = store::built_in_role(pool, "ObserverEnrollment", e.root_account_id)
            .await?.ok_or_else(|| Fallback::nil_method("id"))?;
        let restricted = super::restricted_access(&course, &state.0, "ObserverEnrollment");
        todo.push((e, existing, role.id, state, restricted));
    }
    let mut tx = pool.begin().await?;
    for (e, existing, role_id, (state, started_at, valid_until), restricted) in todo {
        let workflow = if e.workflow_state == "invited" { "active" } else { &e.workflow_state };
        let id = if let Some(id) = existing {
            db::restore_observer_enrollment(&mut tx, id, &e, workflow, now).await?;
            id
        } else {
            store::insert_enrollment(
                &mut tx,
                &store::NewEnrollment {
                    user_id: observer_id,
                    course_id: e.course_id,
                    kind: "ObserverEnrollment",
                    uuid: &super::profile_api::securish_uuid(),
                    workflow_state: workflow,
                    course_section_id: e.course_section_id,
                    root_account_id: e.root_account_id,
                    role_id,
                    associated_user_id: Some(student_id),
                    self_enrolled: None,
                    limit_privileges_to_course_section: false,
                    start_at: e.start_at.map(Into::into),
                    end_at: e.end_at.map(Into::into),
                    temporary_enrollment_source_user_id: None,
                    temporary_enrollment_pairing_id: None,
                },
                now,
            ).await?
        };
        // A new enrollment also saves the state in its create callback.
        for _ in 0..if existing.is_some() { 1 } else { 2 } {
            store::upsert_enrollment_state(&mut tx, id, e.root_account_id, &state, started_at, valid_until, restricted, now).await?;
        }
    }
    let gained = canvas_db::courses_rows::sync_user_account_associations(&mut tx, observer_id, fake, now).await?;
    tx.commit().await?;
    super::sync_new_roots(call, observer_id, gained).await
}

async fn observees_update_action(call: Call, user_id_raw: String, observee_id_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let observer_id = super::api_find_user(&call.ctx, &user_id_raw).await?;
    let student_id = super::api_find_user(&call.ctx, &observee_id_raw).await?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_active_user(pool, observer_id).await?.is_none()
        || db::find_active_user(pool, student_id).await?.is_none()
    {
        return Ok(call.error(ApiError::NotFound));
    }
    let filter_ra = match resolve_new_link_root_account(&call).await? {
        Ok(ra) => ra,
        Err(res) => return Ok(res),
    };
    let root_accounts =
        match common_root_accounts_with_perms(&call, me, &[observer_id, student_id], filter_ra).await? {
            None => return Ok(call.error(ApiError::NotFound)),
            Some(v) if v.is_empty() => return Ok(unauthorized(&call)),
            Some(v) => v,
        };
    add_observation_links(&call, observer_id, student_id, &root_accounts, call.ctx.clock.now_naive()).await?;
    let admin_ras = if observer_id != me {
        common_root_accounts_with_perms(&call, me, &[observer_id], None).await.map_err(Fallback::after_write)?
    } else {
        None
    };
    let mut data = render_observed_users_json(
        &call,
        me,
        &[student_id],
        &[],
        false,
        observer_id,
        admin_ras.as_deref(),
    )
    .await.map_err(Fallback::after_write)?;
    Ok(call.json(data.pop().unwrap()))
}

async fn observees_destroy_action(call: Call, user_id_raw: String, observee_id_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let observer_id = super::api_find_user(&call.ctx, &user_id_raw).await?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_active_user(pool, observer_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let admin_ras = match self_or_admin_check(&call, me, observer_id).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let student_id = super::api_find_user(&call.ctx, &observee_id_raw).await?;
    if db::find_active_user(pool, student_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let now = call.ctx.clock.now_naive();
    if db::observer_has_linked_enrollments(pool, observer_id, student_id, admin_ras.as_deref()).await? {
        // `UserObservationLink#remove_linked_enrollments`: per link, the
        // observer's enrollments for the student in the link's root account
        // (and its trusted site admin) are saved as deleted, then the
        // observer's account associations are recomputed
        use canvas_db::enrollments_store as store;
        let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
        let mut roots: Vec<i64> = Vec::new();
        for r in db::observation_link_roots(pool, observer_id, student_id, admin_ras.as_deref()).await? {
            let r = r.ok_or_else(|| Fallback::nil_method("id"))?;
            roots.push(r);
            if let Some(sa) = site_admin.filter(|&sa| sa != r) {
                roots.push(sa);
            }
        }
        let enrollments = db::linked_observer_enrollments(pool, observer_id, student_id, &roots).await?;
        let fake = crate::auth::is_fake_student(pool, observer_id).await?;
        let mut tx = pool.begin().await?;
        for &(id, root) in &enrollments {
            store::update_enrollment_workflow_state(&mut *tx, id, "deleted", None, now).await?;
            store::upsert_enrollment_state(&mut *tx, id, root, "deleted", None, None, false, now).await?;
        }
        let gained = canvas_db::courses_rows::sync_user_account_associations(&mut tx, observer_id, fake, now).await?;
        tx.commit().await?;
        super::sync_new_roots(&call, observer_id, gained).await?;
    }
    let deleted = db::soft_delete_observation_links(
        pool,
        observer_id,
        student_id,
        admin_ras.as_deref(),
        now,
    )
    .await?;
    if deleted == 0 {
        return Ok(call.error(ApiError::NotFound));
    }
    db::touch_user(pool, observer_id, now).await?;
    let mut data = render_observed_users_json(
        &call,
        me,
        &[student_id],
        &[],
        false,
        observer_id,
        admin_ras.as_deref(),
    )
    .await?;
    Ok(call.json(data.pop().unwrap()))
}

// ============================================================================
// ObserverAlertsApiController
// ============================================================================

async fn require_observer_alert_user(
    call: &Call,
    me: i64,
    user_id_raw: &str,
) -> Result<Result<i64, Response>, Fallback> {
    let observer_id = super::api_find_user(&call.ctx, user_id_raw).await?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_user(pool, observer_id).await?.is_none() {
        return Ok(Err(call.error(ApiError::NotFound)));
    }
    // Note Rails line: `@current_user.grants_right?(@observer, :read_observer_alerts)`
    // In User policy, `:read_observer_alerts` is granted iff `observer == current_user`.
    if me != observer_id {
        return Ok(Err(unauthorized(call)));
    }
    Ok(Ok(observer_id))
}

async fn observer_alert_json(
    call: &Call,
    observer_id: i64,
    alert: &db::ObserverAlertRow,
) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let (html_url, locked_for_user) = match (alert.context_type.as_deref(), alert.context_id) {
        (None, _) | (_, None) => (Value::Null, false),
        (Some("AccountNotification"), _) => (Value::Null, false),
        (Some(ct), Some(cid)) => {
            let Some((course_id, assign_id)) = db::resolve_alert_context_course(pool, ct, cid).await? else {
                crate::after_write::note_no_context();
                return Err(match ct {
                    "DiscussionTopic" | "Assignment" => Fallback::nil_method("context_id"),
                    "Submission" => Fallback::nil_method("assignment"),
                    "Course" => Fallback::raised("ActionController::UrlGenerationError",
                        "No route matches {action: \"show\", controller: \"courses\", id: nil}, missing required keys: [:id]".into()),
                    _ => Fallback::NOT_FOUND,
                });
            };
            let url = match ct {
                "DiscussionTopic" => format!("{}/courses/{course_id}/discussion_topics/{cid}", call.origin),
                "Assignment" => format!(
                    "{}/courses/{course_id}/assignments/{}",
                    call.origin,
                    assign_id.unwrap_or(cid)
                ),
                "Course" => format!("{}/courses/{course_id}", call.origin),
                "Submission" => format!(
                    "{}/courses/{course_id}/assignments/{}",
                    call.origin,
                    assign_id.unwrap_or(cid)
                ),
                _ => unreachable!("only course-backed contexts resolve to a course"),
            };
            // Check `alert.context.grants_right?(observer, :read)`.
            let locked = match ct {
                "Course" => {
                    let scope = GroupScope {
                        users: vec![UserId(observer_id)],
                        courses: vec![CourseId(course_id)],
                        ..GroupScope::default()
                    };
                    let mut perm = Perm::load(call, &scope).await?;
                    let can_read = perm
                        .ask(|p| {
                            p.grants(
                                &p.facts.courses[&CourseId(course_id)],
                                Some(UserId(observer_id)),
                                "read",
                            )
                        })
                        .await?;
                    !can_read
                }
                "Assignment" => {
                    let scope = GroupScope {
                        users: vec![UserId(observer_id)],
                        courses: vec![CourseId(course_id)],
                        ..GroupScope::default()
                    };
                    let mut perm = Perm::load(call, &scope).await?;
                    coursework_facts::load(
                        pool,
                        &mut perm.facts,
                        &CourseworkScope {
                            assignments: vec![cid],
                            ..Default::default()
                        },
                    )
                    .await?;
                    if !perm.facts.coursework.assignments.contains_key(&cid) {
                        return Err(Fallback::nil_method("context_id"));
                    }
                    let can_read = perm
                        .ask(|p| {
                            p.grants(
                                &p.facts.coursework.assignments[&cid],
                                Some(UserId(observer_id)),
                                "read",
                            )
                        })
                        .await?;
                    !can_read
                }
                "Submission" => {
                    let aid = assign_id.ok_or_else(|| Fallback::nil_method("context_id"))?;
                    let scope = GroupScope {
                        users: vec![UserId(observer_id)],
                        courses: vec![CourseId(course_id)],
                        ..GroupScope::default()
                    };
                    let mut perm = Perm::load(call, &scope).await?;
                    coursework_facts::load(
                        pool,
                        &mut perm.facts,
                        &CourseworkScope {
                            assignments: vec![aid],
                            submissions: vec![cid],
                            ..Default::default()
                        },
                    )
                    .await?;
                    if !perm.facts.coursework.submissions.contains_key(&cid) {
                        return Err(Fallback::nil_method("assignment"));
                    }
                    let can_read = perm
                        .ask(|p| {
                            p.grants(
                                &p.facts.coursework.submissions[&cid],
                                Some(UserId(observer_id)),
                                "read",
                            )
                        })
                        .await?;
                    !can_read
                }
                "DiscussionTopic" => {
                    let scope = GroupScope {
                        users: vec![UserId(observer_id)],
                        courses: vec![CourseId(course_id)],
                        ..GroupScope::default()
                    };
                    let mut perm = Perm::load(call, &scope).await?;
                    coursework_facts::load(
                        pool,
                        &mut perm.facts,
                        &CourseworkScope {
                            discussion_topics: vec![cid],
                            ..Default::default()
                        },
                    )
                    .await?;
                    if !perm.facts.coursework.discussion_topics.contains_key(&cid) {
                        return Err(Fallback::nil_method("context_id"));
                    }
                    let can_read = perm
                        .ask(|p| {
                            p.grants(
                                &p.facts.coursework.discussion_topics[&cid],
                                Some(UserId(observer_id)),
                                "read",
                            )
                        })
                        .await?;
                    !can_read
                }
                _ => unreachable!("the context_type match above returned for any other type"),
            };
            (Value::String(url), locked)
        }
    };
    let mut m = Map::new();
    m.insert("id".into(), alert.id.into());
    m.insert("title".into(), Value::String(alert.title.clone()));
    m.insert("user_id".into(), alert.user_id.into());
    m.insert("observer_id".into(), alert.observer_id.into());
    m.insert("observer_alert_threshold_id".into(), alert.observer_alert_threshold_id.into());
    m.insert("alert_type".into(), Value::String(alert.alert_type.clone()));
    m.insert(
        "context_type".into(),
        alert.context_type.clone().map_or(Value::Null, Value::String),
    );
    m.insert("context_id".into(), alert.context_id.map_or(Value::Null, Into::into));
    m.insert("workflow_state".into(), Value::String(alert.workflow_state.clone()));
    m.insert("action_date".into(), Value::String(fmt_time(alert.action_date)));
    m.insert("locked_for_user".into(), Value::Bool(locked_for_user));
    m.insert("html_url".into(), html_url);
    Ok(Value::Object(m))
}

async fn alerts_by_student_action(call: Call, user_id_raw: String, student_id_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let observer_id = match require_observer_alert_user(&call, me, &user_id_raw).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let student_id = super::find_id(&student_id_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let all = db::list_active_observer_alerts_by_student(pool, observer_id, student_id).await?;
    let filtered = if all.is_empty() || !db::users_are_still_linked(pool, observer_id, student_id).await? {
        vec![]
    } else {
        if db::find_user(pool, student_id).await?.is_none() {
            return Ok(call.error(ApiError::NotFound));
        }
        let an_ids: Vec<i64> = all
            .iter()
            .filter(|a| a.context_type.as_deref() == Some("AccountNotification"))
            .filter_map(|a| a.context_id)
            .collect();
        let bad_an: HashSet<i64> =
            db::deleted_or_expired_account_notifications(pool, &an_ids, call.ctx.clock.now_naive())
                .await?
                .into_iter()
                .collect();
        let enrolled_courses: HashSet<i64> = db::student_active_or_pending_course_ids(pool, student_id)
            .await?
            .into_iter()
            .collect();
        let mut kept = Vec::new();
        for alert in all {
            match (alert.context_type.as_deref(), alert.context_id) {
                (Some("AccountNotification"), Some(cid)) => {
                    if !bad_an.contains(&cid) {
                        kept.push(alert);
                    }
                }
                (Some("AccountNotification"), None) => kept.push(alert),
                (Some(ct @ ("DiscussionTopic" | "Assignment" | "Submission" | "Course")), Some(cid)) => {
                    let (course_id, _) = db::resolve_alert_context_course(pool, ct, cid).await?.ok_or(Fallback::NOT_FOUND)?;
                    if enrolled_courses.contains(&course_id) {
                        kept.push(alert);
                    }
                }
                _ => {}
            }
        }
        kept
    };

    let Some(page) = Page::from_params(&call.params, filtered.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let mut out = Vec::new();
    for alert in page.slice(&filtered) {
        out.push(observer_alert_json(&call, observer_id, alert).await?);
    }
    let base = format!("{}/api/v1/users/{user_id_raw}/observer_alerts/{student_id_raw}", call.origin);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

async fn alerts_count_action(call: Call, user_id_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let observer_id = match require_observer_alert_user(&call, me, &user_id_raw).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let student_id = match call.params.get("student_id") {
        Some(raw) if !raw.is_empty() => Some(super::where_id(raw)),
        _ => None,
    };
    let pool = call.ctx.app.db.default_pool();
    let alert_students = db::list_unread_observer_alert_students(pool, observer_id, student_id).await?;
    let mut linked_cache: HashMap<i64, bool> = HashMap::new();
    let mut count = 0usize;
    for sid in alert_students {
        let linked = match linked_cache.get(&sid) {
            Some(&v) => v,
            None => {
                let v = db::users_are_still_linked(pool, observer_id, sid).await?;
                linked_cache.insert(sid, v);
                v
            }
        };
        if linked {
            count += 1;
        }
    }
    Ok(call.json(json!({ "unread_count": count })))
}

async fn alerts_update_action(
    call: Call,
    user_id_raw: String,
    alert_id_raw: String,
    workflow_state: String,
) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let observer_id = match require_observer_alert_user(&call, me, &user_id_raw).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let alert_id = super::find_id(&alert_id_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(mut alert) = db::find_observer_alert(pool, alert_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if alert.observer_id != observer_id
        || !db::users_are_still_linked(pool, observer_id, alert.user_id).await?
    {
        return Ok(unauthorized(&call));
    }
    let new_state = match workflow_state.as_str() {
        "read" => "read",
        "dismissed" => "dismissed",
        _ => alert.workflow_state.as_str(),
    };
    // Rails saves the state even if a vanished context then fails URL generation.
    if new_state != alert.workflow_state {
        db::update_observer_alert_state(pool, alert.id, new_state, call.ctx.clock.now_naive()).await?;
        alert.workflow_state = new_state.to_string();
    }
    let body = observer_alert_json(&call, observer_id, &alert).await.map_err(Fallback::after_write)?;
    Ok(call.json(body))
}

// ============================================================================
// ObserverAlertThresholdsApiController
// ============================================================================

fn threshold_json(t: &db::ObserverAlertThresholdRow) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), t.id.into());
    m.insert("user_id".into(), t.user_id.into());
    m.insert("observer_id".into(), t.observer_id.into());
    m.insert("alert_type".into(), Value::String(t.alert_type.clone()));
    m.insert("threshold".into(), t.threshold.clone().map_or(Value::Null, Value::String));
    m.insert("workflow_state".into(), Value::String(t.workflow_state.clone()));
    Value::Object(m)
}

async fn thresholds_index_action(call: Call, _user_id_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let student_id = match call.params.get("student_id") {
        Some(raw) if !raw.is_empty() => Some(super::where_id(raw)),
        _ => None,
    };
    let pool = call.ctx.app.db.default_pool();
    let rows = db::list_active_thresholds(pool, me, student_id).await?;
    let mut linked_cache: HashMap<i64, bool> = HashMap::new();
    let mut out = Vec::new();
    for t in &rows {
        let linked = match linked_cache.get(&t.user_id) {
            Some(&v) => v,
            None => {
                let v = db::users_are_still_linked(pool, me, t.user_id).await?;
                linked_cache.insert(t.user_id, v);
                v
            }
        };
        if linked {
            out.push(threshold_json(t));
        }
    }
    Ok(call.json(Value::Array(out)))
}

async fn thresholds_show_action(call: Call, _user_id_raw: String, threshold_id_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let tid = super::find_id(&threshold_id_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(t) = db::find_active_threshold(pool, tid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if t.observer_id != me || !db::users_are_still_linked(pool, me, t.user_id).await? {
        return Ok(unauthorized(&call));
    }
    Ok(call.json(threshold_json(&t)))
}

async fn validate_threshold_input(
    pool: &canvas_db::PgPool,
    observer_id: i64,
    student_id: i64,
    alert_type: &str,
    threshold: Option<&str>,
) -> Result<Result<(), Value>, Fallback> {
    let mut errors: Map<String, Value> = Map::new();
    let mut add = |field: &str, msg: &str, err_type: &str| {
        let mut entry = Map::new();
        entry.insert("attribute".into(), Value::String(field.to_string()));
        entry.insert("type".into(), Value::String(err_type.to_string()));
        entry.insert("message".into(), Value::String(msg.to_string()));
        errors
            .entry(field.to_string())
            .or_insert_with(|| Value::Array(vec![]))
            .as_array_mut()
            .unwrap()
            .push(Value::Object(entry));
    };

    let with_t = ALERT_TYPES_WITH_THRESHOLD.contains(&alert_type);
    let without_t = ALERT_TYPES_WITHOUT_THRESHOLD.contains(&alert_type);
    if !with_t && !without_t {
        add("alert_type", "is not included in the list", "inclusion");
    }
    if alert_type.is_empty() {
        add("alert_type", "can't be blank", "blank");
    }

    if let Some(t_str) = threshold {
        // ActiveModel numericality: only_integer, 0..=100
        match t_str.trim().parse::<i64>() {
            Ok(n) if (0..=100).contains(&n) => {}
            Ok(n) if n < 0 => add("threshold", "must be greater than or equal to 0", "greater_than_or_equal_to"),
            Ok(_) => add("threshold", "must be less than or equal to 100", "less_than_or_equal_to"),
            Err(_) => {
                if t_str.trim().parse::<f64>().is_ok() {
                    add("threshold", "must be an integer", "not_an_integer");
                } else {
                    add("threshold", "is not a number", "not_a_number");
                }
            }
        }
        if !with_t {
            let msg = format!(
                "Threshold is only applicable to the following alert types: {}",
                ALERT_TYPES_WITH_THRESHOLD.join(", ")
            );
            add("threshold", &msg, &msg);
        }
    } else if !without_t {
        let msg = "Threshold is required for the provided alert_type.";
        add("threshold", msg, msg);
    }

    if with_t {
        let opposite_type = if alert_type.contains("high") {
            alert_type.replace("high", "low")
        } else {
            alert_type.replace("low", "high")
        };
        if let Some(opp_val) = db::find_opposite_threshold(pool, observer_id, &opposite_type).await? {
            let new_n = threshold.map_or(0, api::paginate::ruby_to_i);
            let opp_n = opp_val.as_deref().map_or(0, api::paginate::ruby_to_i);
            if alert_type.contains("high") && new_n <= opp_n {
                let msg = "You cannot set a high threshold that is lower or equal to a previously set low threshold.";
                add("threshold", msg, msg);
            } else if alert_type.contains("low") && new_n >= opp_n {
                let msg = "You cannot set a low threshold that is higher or equal to a previously set high threshold.";
                add("threshold", msg, msg);
            }
        }
    }

    if !db::users_are_still_linked(pool, observer_id, student_id).await? {
        let msg = "Observer must be linked to Student";
        add("observer_id", msg, msg);
    }

    if errors.is_empty() {
        Ok(Ok(()))
    } else {
        Ok(Err(json!({ "errors": errors })))
    }
}

/// `ActionController::ParameterMissing` in the API.
fn parameter_missing(call: &Call, param: &str) -> Response {
    call.error(ApiError::Json(
        StatusCode::BAD_REQUEST,
        json!({ "errors": [{ "message": format!("{param} is missing") }] }),
    ))
}

async fn thresholds_create_action(call: Call, _user_id_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    // `params.require(:observer_alert_threshold)`: a blank value is
    // `ParameterMissing`, rescued as a 400
    let attrs = match call.params.value("observer_alert_threshold") {
        Some(Param::Hash(h)) if !h.is_empty() => h,
        None | Some(Param::Null | Param::Hash(_)) => return Ok(parameter_missing(&call, "observer_alert_threshold")),
        Some(Param::Str(t)) if t.trim().is_empty() => return Ok(parameter_missing(&call, "observer_alert_threshold")),
        Some(Param::List(l)) if l.is_empty() => return Ok(parameter_missing(&call, "observer_alert_threshold")),
        Some(other) => return Err(Fallback::no_method_on("permit", other)),
    };
    let uid_raw = attrs.get("user_id").and_then(Param::text);
    let pool = call.ctx.app.db.default_pool();
    let student_id = match uid_raw {
        Some(raw) => match super::api_find_user(&call.ctx, raw).await {
            Ok(id) => match db::find_user(pool, id).await? {
                Some(_) => id,
                None => {
                    return Ok(call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({ "errors": ["user_id is invalid"] }),
                    )));
                }
            },
            Err(_) => {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "errors": ["user_id is invalid"] }),
                )));
            }
        },
        None => {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "errors": ["user_id is invalid"] }),
            )));
        }
    };

    let alert_type = attrs.get("alert_type").and_then(Param::text).unwrap_or("");
    let threshold = attrs
        .get("threshold")
        .and_then(|p| match p {
            Param::Null => None,
            other => other.text(),
        });

    if let Err(err_json) =
        validate_threshold_input(pool, me, student_id, alert_type, threshold).await?
    {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, err_json)));
    }

    let now = call.ctx.clock.now_naive();
    let row = match db::find_threshold_by_key(pool, me, student_id, alert_type).await? {
        Some(existing) => db::update_threshold(pool, existing.id, threshold, "active", now).await?,
        None => db::insert_threshold(pool, me, student_id, alert_type, threshold, now).await?,
    };
    Ok(call.json(threshold_json(&row)))
}

async fn thresholds_update_action(
    call: Call,
    _user_id_raw: String,
    threshold_id_raw: String,
) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let tid = super::find_id(&threshold_id_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(t) = db::find_active_threshold(pool, tid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if t.observer_id != me || !db::users_are_still_linked(pool, me, t.user_id).await? {
        return Ok(unauthorized(&call));
    }
    let threshold = call.params.get("threshold");
    if validate_threshold_input(pool, me, t.user_id, &t.alert_type, threshold)
        .await?
        .is_err()
    {
        // Note: Rails `threshold.update(threshold: params[:threshold])` ignores failed save
        // and still renders `observer_alert_threshold_json(threshold)` with the unsaved attr.
        let mut preview = t.clone();
        preview.threshold = threshold.map(str::to_string);
        return Ok(call.json(threshold_json(&preview)));
    }
    let updated = db::update_threshold(pool, t.id, threshold, &t.workflow_state, call.ctx.clock.now_naive()).await?;
    Ok(call.json(threshold_json(&updated)))
}

async fn thresholds_destroy_action(
    call: Call,
    _user_id_raw: String,
    threshold_id_raw: String,
) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let tid = super::find_id(&threshold_id_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(t) = db::find_active_threshold(pool, tid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if t.observer_id != me || !db::users_are_still_linked(pool, me, t.user_id).await? {
        return Ok(unauthorized(&call));
    }
    let updated = db::update_threshold(
        pool,
        t.id,
        t.threshold.as_deref(),
        "deleted",
        call.ctx.clock.now_naive(),
    )
    .await?;
    Ok(call.json(threshold_json(&updated)))
}

// ============================================================================
// ObserverPairingCodesApiController#create
// ============================================================================

fn generate_code_candidate() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("OS randomness");
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    b64.chars().filter(|c| c.is_ascii_alphanumeric()).take(6).collect()
}

async fn pairing_codes_create_action(call: Call, user_id_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let target_id = super::api_find_user(&call.ctx, &user_id_raw).await?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_user(pool, target_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let has_student = db::user_has_student_enrollment(pool, target_id).await?;
    let self_reg = db::account_has_self_registration(pool, call.ctx.domain_root_account.id).await?;
    if !has_student || !self_reg {
        return Ok(unauthorized(&call));
    }
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                &p.facts.users[&UserId(target_id)],
                Some(UserId(me)),
                "generate_observer_pairing_code",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let now = call.ctx.clock.now_naive();
    // `generate_observer_pairing_code`: draw until no active code has it
    let code = loop {
        let cand = generate_code_candidate();
        if db::find_active_pairing_code(pool, &cand, now).await?.is_none() {
            break cand;
        }
    };
    let expires_at = now + Duration::days(7);
    let row = db::insert_pairing_code(pool, target_id, &code, expires_at, now).await?;
    Ok(call.json(json!({
        "user_id": row.user_id,
        "code": row.code,
        "expires_at": fmt_time(row.expires_at),
        "workflow_state": row.workflow_state,
    })))
}
