//! Additional `users` and `profile` actions:
//! - `POST /api/v1/accounts/{account_id}/users` (`users#create` — 19 reqs)
//! - `POST /users` (`users#create` — 9 reqs)
//! - `POST /accounts/{account_id}/users` (`users#create` — 2 reqs)
//! - `POST /api/v1/accounts/{account_id}/self_registration` (`users#create_self_registered_user` — 6 reqs)
//! - `GET`/`POST /users/{user_id}/masquerade` (`users#masquerade` — 16 reqs)
//! - `GET /profile` & `GET /about/{id}` (`profile#show` — 13 reqs)
//! - `PUT /api/v1/users/{id}/merge_into/{destination_user_id}` (`users#merge_into` — 4 reqs)
//! - `PUT /api/v1/users/{id}/merge_into/accounts/{destination_account_id}/users/{destination_user_id}` (`users#merge_into` — 1 req)
//! - `POST /api/v1/users/{id}/split` (`users#split` — 3 reqs)
//! - `GET /users/{user_id}/teacher_activity/course/{course_id}` (`users#teacher_activity` — 4 reqs)
//! - `POST /courses/{course_id}/invite_users` (`users#invite_users` — 1 req)
//! - `GET /users/{user_id}/media_download` (`users#media_download` — 1 req)

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::yaml::{self, Value as YamlVal};
use canvas_db::users_rows as db;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::json;

use super::{Outcome, Perm, parse_local_id, parse_user_param, require_user, unauthorized};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};

// ============================================================================
// Route entrypoints
// ============================================================================

pub async fn api_account_users_create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        users_create_action(call, Some(account_id), true, false)
    })
    .await
}

pub async fn api_self_registration_create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        users_create_action(call, Some(account_id), true, true)
    })
    .await
}

pub async fn web_users_create(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, move |call| users_create_action(call, None, false, false)).await
}

pub async fn web_account_users_create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        users_create_action(call, Some(account_id), false, false)
    })
    .await
}

pub async fn masquerade_get(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| masquerade_action(call, user_id, false)).await
}

pub async fn masquerade_post(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| masquerade_action(call, user_id, true)).await
}

pub async fn profile_show_self(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, move |call| profile_show_action(call, None)).await
}

pub async fn profile_show_about(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| profile_show_action(call, Some(id))).await
}

pub async fn merge_into(
    State(app): State<AppState>,
    Path((id, dest_user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        merge_into_action(call, id, None, dest_user_id)
    })
    .await
}

pub async fn merge_into_account(
    State(app): State<AppState>,
    Path((id, dest_account_id, dest_user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        merge_into_action(call, id, Some(dest_account_id), dest_user_id)
    })
    .await
}

pub async fn split_user(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| split_user_action(call, id)).await
}

pub async fn teacher_activity_course(
    State(app): State<AppState>,
    Path((user_id, course_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        teacher_activity_action(call, user_id, course_id)
    })
    .await
}

pub async fn invite_users(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| invite_users_action(call, course_id)).await
}

pub async fn media_download(
    State(app): State<AppState>,
    Path(_user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |_call| async move {
        Err(Fallback("users#media_download Kaltura client"))
    })
    .await
}

// ============================================================================
// POST /api/v1/accounts/:account_id/users (`users#create` & `create_self_registered_user`)
// ============================================================================

fn param_bool(p: Option<&Param>) -> bool {
    match p.and_then(Param::text) {
        Some(s) => matches!(s, "1" | "true" | "t" | "yes" | "on"),
        None => false,
    }
}

fn param_map(p: Option<&Param>) -> Option<&indexmap::IndexMap<String, Param>> {
    match p {
        Some(Param::Hash(m)) => Some(m),
        _ => None,
    }
}

fn generate_hex(n_bytes: usize) -> Result<String, Fallback> {
    let mut buf = vec![0u8; n_bytes];
    getrandom::fill(&mut buf).map_err(|_| Fallback("getrandom failed"))?;
    let mut out = String::with_capacity(n_bytes * 2);
    for b in buf {
        out.push_str(&format!("{b:02x}"));
    }
    Ok(out)
}

fn generate_uuid_v4() -> Result<String, Fallback> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|_| Fallback("getrandom failed"))?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    ))
}

fn looks_like_email(s: &str) -> bool {
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && domain.contains('.')
        && !s.chars().any(char::is_whitespace)
}

fn default_sortable_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.contains(',') {
        return trimmed.to_string();
    }
    if let Some((first, last)) = trimmed.rsplit_once(' ') {
        let f = first.trim();
        let l = last.trim();
        if !f.is_empty() && !l.is_empty() {
            return format!("{l}, {f}");
        }
    }
    trimmed.to_string()
}

async fn users_create_action(
    call: Call,
    account_id_raw: Option<String>,
    is_api: bool,
    is_self_reg: bool,
) -> Outcome {
    if !is_api {
        return Err(Fallback("users#create web form"));
    }
    let pool = call.ctx.app.db.default_pool();
    let root_id = if let Some(ref raw) = account_id_raw {
        let aid = if raw == "self" {
            call.ctx.domain_root_account.id
        } else {
            parse_local_id(raw)?
        };
        let Some((acct_root, _)) = db::account_root_and_settings(pool, aid).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        acct_root
    } else {
        call.ctx.domain_root_account.id
    };

    let (_, settings_raw) = db::account_root_and_settings(pool, root_id)
        .await?
        .ok_or(Fallback("root account missing"))?;
    let settings = settings_raw
        .as_deref()
        .and_then(|s| yaml::decode(s).ok())
        .and_then(|v| match v {
            YamlVal::Hash(m) | YamlVal::HashWithIndifferentAccess(m) => Some(m),
            _ => None,
        })
        .unwrap_or_default();

    let key_is = |k: &YamlVal, name: &str| {
        k.as_str() == Some(name) || matches!(k, YamlVal::Symbol(s) if s == name)
    };
    let self_reg_val = settings
        .iter()
        .find(|(k, _)| key_is(k, "self_registration"))
        .and_then(|(_, v)| v.as_str());
    let init_type = param_map(call.params.value("user"))
        .and_then(|m| m.get("initial_enrollment_type"))
        .and_then(Param::text);

    let self_reg_allowed = match self_reg_val {
        Some("all") => true,
        Some("observer") => init_type == Some("observer"),
        _ => false,
    };

    let me = if is_self_reg {
        None
    } else {
        call.ctx.login.as_ref().map(|l| l.user.id)
    };

    let (manage_user_logins, manage_sis, can_manage_students) = if let Some(uid) = me {
        let site_admin = canvas_db::accounts::special(pool, "site_admin")
            .await?
            .map(|a| a.id)
            .unwrap_or(2);
        let scope = GroupScope {
            users: vec![UserId(uid)],
            accounts: vec![AccountId(root_id), AccountId(site_admin)],
            ..GroupScope::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        perm.ask(|p| {
            let acc = p.account(AccountId(root_id));
            let sa = p.account(AccountId(site_admin));
            (
                p.grants(acc, Some(UserId(uid)), "manage_user_logins"),
                p.grants(acc, Some(UserId(uid)), "manage_sis"),
                p.grants(acc, Some(UserId(uid)), "manage_students")
                    || p.grants(sa, Some(UserId(uid)), "manage_students"),
            )
        })
        .await?
    } else {
        (false, false, false)
    };

    if !manage_user_logins && !self_reg_allowed {
        return Ok(call.error(ApiError::Json(StatusCode::FORBIDDEN, json!({}))));
    }

    // Only handle straightforward admin API user creation inline; fall back for self-registration,
    // passwords, SIS reactivation, confirmation emails, pairing codes, custom auth providers, etc.
    let Some(me_id) = me else {
        return Err(Fallback("users#create unauthenticated self_registration"));
    };
    if !manage_user_logins
        || is_self_reg
        || param_bool(call.params.value("enable_sis_reactivation"))
        || param_bool(call.params.value("force_validations"))
        || call.params.get("self_enrollment").is_some_and(|s| !s.is_empty())
        || call.params.value("pairing_code").is_some()
        || call.params.value("destination").is_some()
        || init_type == Some("observer")
    {
        return Err(Fallback("users#create advanced registration mode"));
    }

    let p_map = param_map(call.params.value("pseudonym"));
    let u_map = param_map(call.params.value("user"));
    let cc_map = param_map(call.params.value("communication_channel"));

    let Some(unique_id_raw) = p_map
        .and_then(|m| m.get("unique_id"))
        .and_then(Param::text)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Err(Fallback("users#create missing pseudonym unique_id"));
    };

    if p_map.is_some_and(|m| {
        m.contains_key("password")
            || m.contains_key("authentication_provider_id")
            || param_bool(m.get("send_confirmation"))
            || param_bool(m.get("force_self_registration"))
    }) {
        return Err(Fallback("users#create pseudonym password/confirmation/auth_provider"));
    }

    if u_map.is_some_and(|m| {
        m.contains_key("avatar_image")
            || m.contains_key("bio")
            || m.contains_key("show_user_services")
            || m.contains_key("subscribe_to_emails")
            || m.contains_key("time_zone")
            || m.contains_key("locale")
    }) {
        return Err(Fallback("users#create extra user attributes"));
    }

    let sis_user_id = if manage_sis {
        p_map
            .and_then(|m| m.get("sis_user_id"))
            .and_then(Param::text)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
    } else {
        None
    };
    let integration_id = if manage_sis {
        p_map
            .and_then(|m| m.get("integration_id"))
            .and_then(Param::text)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
    } else {
        None
    };

    let (cc_type, cc_addr, skip_confirmation) = if let Some(cm) = cc_map {
        if param_bool(cm.get("confirmation_url")) || cm.contains_key("confirmation_redirect") {
            return Err(Fallback("users#create cc confirmation_url/redirect"));
        }
        let ct = cm
            .get("type")
            .and_then(Param::text)
            .unwrap_or("email")
            .to_lowercase();
        if ct != "email" {
            return Err(Fallback("users#create non-email cc"));
        }
        let raw_addr = cm
            .get("address")
            .and_then(Param::text)
            .unwrap_or(unique_id_raw);
        let addr = looks_like_email(raw_addr).then(|| raw_addr.to_string());
        let skip = can_manage_students && param_bool(cm.get("skip_confirmation"));
        (ct, addr, skip)
    } else {
        let raw_addr = p_map
            .and_then(|m| m.get("path"))
            .and_then(Param::text)
            .unwrap_or(unique_id_raw);
        let addr = looks_like_email(raw_addr).then(|| raw_addr.to_string());
        ("email".to_string(), addr, false)
    };

    // If a confirmation notification would be dispatched, fall back to Rails.
    if cc_addr.is_some() && !skip_confirmation {
        return Err(Fallback("users#create dispatch confirmation notification"));
    }

    let unique_id_norm = unique_id_raw.to_lowercase();
    if db::active_pseudonym_exists_in_account(pool, root_id, &unique_id_norm).await? {
        return Err(Fallback("users#create duplicate unique_id validation"));
    }
    if let Some(ref sis) = sis_user_id {
        if db::active_sis_pseudonym_exists_in_account(pool, root_id, sis).await? {
            return Err(Fallback("users#create duplicate sis_user_id validation"));
        }
    }

    let name = u_map
        .and_then(|m| m.get("name"))
        .and_then(Param::text)
        .filter(|s| !s.is_empty())
        .unwrap_or(unique_id_raw)
        .to_string();
    let short_name = u_map
        .and_then(|m| m.get("short_name"))
        .and_then(Param::text)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| name.clone());
    let sortable_name = u_map
        .and_then(|m| m.get("sortable_name"))
        .and_then(Param::text)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| default_sortable_name(&name));
    let skip_reg = u_map.is_some_and(|m| param_bool(m.get("skip_registration")));
    let workflow_state = if skip_reg { "registered" } else { "pre_registered" };
    let terms_param = u_map.and_then(|m| m.get("terms_of_use"));
    let accepted_terms = terms_param.is_some_and(|p| param_bool(Some(p)));

    let now = call.ctx.clock.now_naive();
    let uuid = generate_uuid_v4()?;
    let lti_context_id = generate_hex(20)?;
    let crypted_password = generate_hex(64)?;
    let password_salt = generate_hex(16)?;
    let persistence_token = generate_hex(64)?;
    let single_access_token = generate_hex(16)?;
    let perishable_token = generate_hex(16)?;

    let prefs_yaml = if accepted_terms {
        let m = vec![(
            YamlVal::Symbol("accepted_terms".into()),
            YamlVal::Int(now.and_utc().timestamp()),
        )];
        Some(yaml::encode(&YamlVal::Hash(m)))
    } else {
        None
    };

    let created_uid = db::create_admin_user(
        pool,
        &db::NewAdminUser {
            root_account_id: root_id,
            name,
            short_name,
            sortable_name,
            workflow_state: workflow_state.to_string(),
            uuid,
            lti_context_id,
            preferences: prefs_yaml,
            unique_id: unique_id_raw.to_string(),
            unique_id_normalized: unique_id_norm,
            sis_user_id,
            integration_id,
            crypted_password,
            password_salt,
            persistence_token,
            single_access_token,
            perishable_token,
            cc_type,
            cc_addr,
            now,
        },
    )
    .await?;

    let mut includes = vec!["locale".to_string(), "uuid".to_string()];
    if terms_param.is_some() {
        includes.push("terms_of_use".to_string());
    }
    super::profile_api::render_user_json_by_id(&call, me_id, created_uid, root_id, &includes).await
}

// ============================================================================
// GET / POST /users/:user_id/masquerade (`users#masquerade`)
// ============================================================================

async fn masquerade_action(call: Call, user_id_raw: String, is_post: bool) -> Outcome {
    let me = super::require_session_user(&call).await?;
    let target_id = parse_user_param(&user_id_raw, me)?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_user(pool, target_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    if target_id != me {
        let root_id = call.ctx.domain_root_account.id;
        let scope = GroupScope {
            users: vec![UserId(me)],
            accounts: vec![AccountId(root_id)],
            ..GroupScope::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        let can_become = perm
            .ask(|p| p.grants(p.account(AccountId(root_id)), Some(UserId(me)), "become_user"))
            .await?;
        if !can_become {
            return Ok(unauthorized(&call));
        }
    }
    if is_post {
        Err(Fallback("users#masquerade POST session mutation"))
    } else {
        Err(Fallback("users#masquerade GET bare layout"))
    }
}

// ============================================================================
// GET /profile & GET /about/:id (`profile#show`)
// ============================================================================

async fn profile_show_action(call: Call, raw_id: Option<String>) -> Outcome {
    if let Some(ref s) = raw_id {
        let _ = parse_local_id(s)?;
    }
    if call.ctx.login.is_none() {
        return Err(Fallback("profile#show unauthenticated"));
    }
    Err(Fallback("profile#show HTML page"))
}

// ============================================================================
// PUT /api/v1/users/:id/merge_into/... (`users#merge_into`)
// ============================================================================

async fn merge_into_action(
    call: Call,
    raw_id: String,
    dest_account_raw: Option<String>,
    dest_user_raw: String,
) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let src_id = parse_user_param(&raw_id, me)?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_user(pool, src_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let scope = GroupScope {
        users: vec![UserId(me), UserId(src_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_merge_src = perm
        .ask(|p| p.grants(&p.facts.users[&UserId(src_id)], Some(UserId(me)), "merge"))
        .await?;
    if !can_merge_src {
        return Ok(unauthorized(&call));
    }
    if dest_account_raw.is_some() {
        return Err(Fallback("users#merge_into destination_account lookup"));
    }
    let dst_id = parse_user_param(&dest_user_raw, me)?;
    if db::find_user(pool, dst_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let scope2 = GroupScope {
        users: vec![UserId(me), UserId(dst_id)],
        ..GroupScope::default()
    };
    let mut perm2 = Perm::load(&call, &scope2).await?;
    let can_merge_dst = perm2
        .ask(|p| p.grants(&p.facts.users[&UserId(dst_id)], Some(UserId(me)), "merge"))
        .await?;
    if !can_merge_dst {
        return Ok(unauthorized(&call));
    }
    Err(Fallback("users#merge_into UserMerge"))
}

// ============================================================================
// POST /api/v1/users/:id/split (`users#split`)
// ============================================================================

async fn split_user_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let uid = parse_user_param(&raw_id, me)?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_user(pool, uid).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let now = call.ctx.clock.now_naive();
    if !db::user_has_splitable_merge_data(pool, uid, now).await? {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Nothing to split off of this user" }),
        )));
    }
    let scope = GroupScope {
        users: vec![UserId(me), UserId(uid)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_merge = perm
        .ask(|p| p.grants(&p.facts.users[&UserId(uid)], Some(UserId(me)), "merge"))
        .await?;
    if !can_merge {
        return Ok(unauthorized(&call));
    }
    Err(Fallback("users#split SplitUsers"))
}

// ============================================================================
// GET /users/:user_id/teacher_activity/course/:course_id (`users#teacher_activity`)
// ============================================================================

async fn teacher_activity_action(
    call: Call,
    raw_user: String,
    raw_course: String,
) -> Outcome {
    let me = super::require_session_user(&call).await?;
    let teacher_id = parse_local_id(&raw_user)?;
    let course_id = parse_local_id(&raw_course)?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_user(pool, teacher_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    if teacher_id != me {
        let scope = GroupScope {
            users: vec![UserId(me), UserId(teacher_id)],
            ..GroupScope::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        let allowed = perm
            .ask(|p| p.grants(&p.facts.users[&UserId(teacher_id)], Some(UserId(me)), "read_reports"))
            .await?;
        if !allowed {
            return Ok(unauthorized(&call));
        }
    }
    let _ = course_id;
    Err(Fallback("users#teacher_activity HTML report"))
}

// ============================================================================
// POST /courses/:course_id/invite_users (`users#invite_users`)
// ============================================================================

async fn invite_users_action(call: Call, raw_course: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let cid = parse_local_id(&raw_course)?;
    let pool = call.ctx.app.db.default_pool();
    let Some((acct_id, root_id)) = db::course_root_account_id(pool, cid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(cid)],
        accounts: vec![AccountId(acct_id), AccountId(root_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let (course_ok, can_manage_logins) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(cid)];
            let ok = p.grants(c, Some(UserId(me)), "manage_students")
                || p.grants(c, Some(UserId(me)), "allow_course_admin_actions");
            let logins = p.grants(p.account(AccountId(root_id)), Some(UserId(me)), "manage_user_logins");
            (ok, logins)
        })
        .await?;
    if !course_ok {
        return Ok(unauthorized(&call));
    }
    let (_, settings_raw) = db::account_root_and_settings(pool, root_id)
        .await?
        .ok_or(Fallback("root account missing"))?;
    let open_reg = settings_raw
        .as_deref()
        .and_then(|s| yaml::decode(s).ok())
        .and_then(|v| match v {
            YamlVal::Hash(m) | YamlVal::HashWithIndifferentAccess(m) => m
                .into_iter()
                .find(|(k, _)| {
                    k.as_str() == Some("open_registration")
                        || matches!(k, YamlVal::Symbol(s) if s == "open_registration")
                })
                .and_then(|(_, v)| v.as_bool()),
            _ => None,
        })
        .unwrap_or(false);
    if !open_reg && !can_manage_logins {
        return Ok(unauthorized(&call));
    }
    Err(Fallback("users#invite_users user creation"))
}
