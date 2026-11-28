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
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use canvas_core::yaml::{self, Value as YamlVal};
use canvas_db::users_rows as db;
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::json;

use super::{Outcome, Perm, parse_local_id, parse_user_param, require_user, unauthorized};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::routes::auth::session_cookie::{SessionHash, SessionVal, clean_return_to};

// ============================================================================
// Route entrypoints
// ============================================================================

pub async fn api_account_users_create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| {
        super::create::create(call, headers, super::create::Target { account_raw: Some(account_id), is_api: true })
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
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| {
        super::create::create(call, headers, super::create::Target { account_raw: None, is_api: false })
    })
    .await
}

pub async fn web_account_users_create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| {
        super::create::create(call, headers, super::create::Target { account_raw: Some(account_id), is_api: false })
    })
    .await
}

pub async fn masquerade_get(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    let stop = form_urlencoded::parse(req.uri().query().unwrap_or("").as_bytes())
        .any(|(k, v)| k == "stop_acting_as_user" && v == "true");
    if !prefers_json(&headers) && !stop {
        return crate::page::serve(app, req, move |r| masquerade_page(r, user_id, headers)).await;
    }
    api::serve(app, req, move |call| async move {
        let res = masquerade_action(&call, user_id, false, headers).await?;
        if res.extensions().get::<MasqueradePage>().is_some() {
            return Err(Fallback("users#masquerade GET bare layout"));
        }
        Ok(res)
    })
    .await
}

/// `users#masquerade` GET: `render html: ..., layout: "layouts/bare"` with
/// `act_as_user_data` for the act-as modal.
async fn masquerade_page(r: crate::page::Req, user_id: String, headers: HeaderMap) -> Outcome {
    let crate::page::Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format } = r;
    let call = Call { ctx, params, enc: api::Encoding::from_headers(&headers), origin: format!("{scheme}://{host}") };
    let res = masquerade_action(&call, user_id, false, headers).await?;
    let Some(&MasqueradePage(target_id)) = res.extensions().get::<MasqueradePage>() else {
        return Ok(res);
    };
    let Call { ctx, params, .. } = call;
    let req = crate::page::Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format };
    let shell = crate::page::Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    let user = canvas_db::users::profile(pool, target_id).await?.ok_or(Fallback("masquerade target row"))?;
    let sortable_name = canvas_db::auth_rows::user_sortable_name(pool, target_id)
        .await?
        .flatten()
        .ok_or(Fallback("masquerade target without sortable_name"))?;
    let email = canvas_db::users::email(pool, target_id).await?;
    let rows = canvas_db::auth_rows::active_pseudonyms_by_position(pool, target_id).await?;
    // `acts_as_list` orders by position alone
    if rows.windows(2).any(|w| w[0].0 == w[1].0) {
        return Err(Fallback("masquerade target pseudonyms share a position"));
    }
    let pseudonyms: Vec<serde_json::Value> = rows
        .into_iter()
        .map(|(_, login_id, sis_id, integration_id)| json!({ "login_id": login_id, "sis_id": sis_id, "integration_id": integration_id }))
        .collect();
    let mut env = serde_json::Map::new();
    env.insert(
        "act_as_user_data".into(),
        json!({ "user": {
            "name": user.name,
            "pronouns": user.pronouns,
            "short_name": user.short_name(),
            "id": user.id,
            "avatar_image_url": user.avatar_image_url,
            "sortable_name": sortable_name,
            "email": email,
            "pseudonyms": pseudonyms,
        } }),
    );
    let page = crate::page::Page {
        title: Some(format!("Act as {}", user.short_name())),
        css_bundles: vec!["act_as_modal"],
        env,
        content: r#"<div id="application"></div><div id="act_as_modal"></div>"#.into(),
        bare: true,
        ..Default::default()
    };
    crate::page::render(&req, &shell, page).await
}

pub async fn masquerade_post(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| async move {
        let res = masquerade_action(&call, user_id, true, headers).await?;
        if res.extensions().get::<MasqueradePage>().is_some() {
            return Err(Fallback("users#masquerade GET bare layout"));
        }
        Ok(res)
    })
    .await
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

    let init_type = param_map(call.params.value("user"))
        .and_then(|m| m.get("initial_enrollment_type"))
        .and_then(Param::text);

    let self_reg_allowed = match db::canvas_auth_provider_self_registration(pool, root_id).await? {
        Some((true, filter)) => filter.as_deref() == Some("all") || filter.as_deref() == init_type,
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

    let name = match u_map.and_then(|m| m.get("name")) {
        Some(Param::Null) | None => unique_id_raw.to_string(),
        Some(p) => p.text().unwrap_or("").to_string(),
    };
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

fn prefers_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("application/json") && !a.contains("text/html"))
}

async fn masquerade_action(
    call: &Call,
    user_id_raw: String,
    is_post: bool,
    headers: HeaderMap,
) -> Outcome {
    let Some(login) = &call.ctx.login else {
        return Err(Fallback("non-api route unauthenticated"));
    };
    if !matches!(login.source, crate::Source::Session) {
        return Err(Fallback("non-api route bearer token"));
    }
    if login.pseudonym.is_none()
        && login
            .real
            .as_ref()
            .and_then(|r| r.pseudonym.as_ref())
            .is_none()
    {
        return Err(Fallback("require_user without a pseudonym"));
    }
    let pool = call.ctx.app.db.default_pool();
    if canvas_db::settings::get(pool, "enable_page_views")
        .await?
        .is_some_and(|v| v != "false")
    {
        return Err(Fallback("page views"));
    }

    let me = login.user.id;
    let accept_json = prefers_json(&headers);

    // `before_action :reject_student_view_student`
    let (me_prefs, me_has_sv) = canvas_db::chrome_counts::fake_student_facts(pool, me).await?;
    if me_has_sv && Settings::parse(me_prefs.as_deref()).truthy("fake_student") {
        return Err(Fallback("student view student rejected"));
    }

    // `before_action :require_password_session`
    let now_ts = call.ctx.clock.now().timestamp();
    let mut sh = match call.ctx.app.cookie_key.as_ref() {
        Some(key) => Some(SessionHash::from_headers(key, &headers, now_ts)),
        None => None,
    };
    if let Some(ref s) = sh
        && matches!(
            s.get("used_remember_me_token"),
            Some(v) if !matches!(v, SessionVal::Nil | SessionVal::Bool(false))
        )
    {
        return Err(Fallback("require_password_session"));
    }

    let target_id = parse_user_param(&user_id_raw, me)?;
    if db::find_user(pool, target_id).await?.is_none() {
        return if accept_json {
            Ok(call.error(ApiError::NotFound))
        } else {
            Err(Fallback("masquerade user not found"))
        };
    }

    // `@user.can_masquerade?(@real_current_user || @current_user, @domain_root_account)`
    let masquerader_id = login.real.as_ref().map(|r| r.user.id).unwrap_or(me);
    let can_masquerade = if target_id == masquerader_id {
        true
    } else {
        let (t_prefs, t_has_sv) =
            canvas_db::chrome_counts::fake_student_facts(pool, target_id).await?;
        if t_has_sv && Settings::parse(t_prefs.as_deref()).truthy("fake_student") {
            true
        } else {
            let root_id = call.ctx.domain_root_account.id;
            let scope = GroupScope {
                users: vec![UserId(masquerader_id)],
                accounts: vec![AccountId(root_id)],
                ..GroupScope::default()
            };
            let mut perm = Perm::load(call, &scope).await?;
            let can_become = perm
                .ask(|p| {
                    p.grants(
                        p.account(AccountId(root_id)),
                        Some(UserId(masquerader_id)),
                        "become_user",
                    )
                })
                .await?;
            if !can_become {
                false
            } else {
                let has_pseudonym = canvas_db::pseudonyms::sis_for(pool, target_id, root_id)
                    .await?
                    .is_some()
                    || !db::active_pseudonyms_for_merge(pool, target_id)
                        .await?
                        .is_empty();
                if !has_pseudonym {
                    return Err(Fallback("masquerade target sis_pseudonym check"));
                }
                let site_admin_id = canvas_db::accounts::special(pool, "site_admin")
                    .await?
                    .map(|a| a.id);
                let env = FlagEnv {
                    pool,
                    registry: &call.ctx.app.flags,
                    site_admin_id,
                    domain_root_account_id: Some(root_id),
                    local: call.ctx.app.test_mode,
                };
                let root_target = Target::account(&env, root_id).await?;
                if env
                    .feature_enabled(&root_target, "course_admin_role_masquerade_permission_check")
                    .await?
                {
                    return Err(Fallback("course_admin_role_masquerade_permission_check"));
                }
                if canvas_db::nav_tabs::user_has_account_users_in_root(
                    pool,
                    target_id,
                    root_id,
                    site_admin_id,
                )
                .await?
                {
                    return Err(Fallback("masquerade as account admin"));
                }
                true
            }
        }
    };

    if !can_masquerade {
        return if accept_json {
            Ok(unauthorized(call))
        } else {
            Err(Fallback("users#masquerade unauthorized HTML"))
        };
    }

    let stop_acting = call.params.get("stop_acting_as_user") == Some("true");
    if is_post || stop_acting {
        let Some(key) = call.ctx.app.cookie_key.as_ref() else {
            return Err(Fallback("masquerade missing cookie key"));
        };
        let sh = sh
            .as_mut()
            .ok_or(Fallback("masquerade missing session hash"))?;
        if login.real.as_ref().is_some_and(|r| r.user.id == target_id) {
            sh.delete("become_user_id");
            sh.delete("enrollment_uuid");
        } else {
            sh.set_str("become_user_id", &user_id_raw);
        }
        let return_url = sh.delete("masquerade_return_to").and_then(|v| v.as_str());
        let referer = headers.get(header::REFERER).and_then(|v| v.to_str().ok());
        let masquerade_needle = format!("/users/{target_id}/masquerade");
        let referer_is_masquerade = referer.is_some_and(|r| r.contains(&masquerade_needle));
        let dashboard_url = format!("{}/", call.origin);
        let fallback_url = if referer_is_masquerade {
            dashboard_url.as_str()
        } else {
            referer.unwrap_or(dashboard_url.as_str())
        };
        let dest = return_url
            .as_deref()
            .and_then(|u| clean_return_to(u, &call.origin))
            .or_else(|| clean_return_to(fallback_url, &call.origin))
            .unwrap_or(dashboard_url);
        let mut res = crate::redirect::found(&dest);
        let set_cookie = sh.to_set_cookie(key, now_ts);
        res.headers_mut().append(header::SET_COOKIE, set_cookie);
        Ok(res)
    } else {
        // the act-as page renders in the bare layout, which needs the page
        // request: hand the target to `masquerade_page`
        let mut res = Response::default();
        res.extensions_mut().insert(MasqueradePage(target_id));
        Ok(res)
    }
}

/// `masquerade_action` passed every check for a GET of the act-as page.
#[derive(Clone, Copy)]
struct MasqueradePage(i64);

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
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let Some(src_id) = merge_user_param(pool, &raw_id, me, domain_root).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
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
    // `Account.find_by_domain(id) || Account.find(id)`, numeric ids only
    let dest_account = match dest_account_raw.as_deref() {
        None => domain_root,
        Some(raw) => {
            let id = parse_local_id(raw).map_err(|_| Fallback("users#merge_into destination_account by domain"))?;
            match canvas_db::accounts_rows::find_account(pool, id).await? {
                Some(a) => a.id,
                None => return Ok(call.error(ApiError::NotFound)),
            }
        }
    };
    let dest_root = canvas_db::accounts_rows::find_account(pool, dest_account)
        .await?
        .map(|a| a.resolved_root_account_id())
        .ok_or(Fallback("users#merge_into destination account"))?;
    let Some(dst_id) = merge_user_param(pool, &dest_user_raw, me, dest_root).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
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
    Ok(call.json(super::merge::merge(&call, me, src_id, dst_id, dest_account).await?))
}

/// `api_find(User, id, account:)` for an id, `self`, or `sis_user_id:<value>`.
async fn merge_user_param(pool: &canvas_db::PgPool, raw: &str, me: i64, root_id: i64) -> Result<Option<i64>, Fallback> {
    match raw.strip_prefix("sis_user_id:") {
        None => parse_user_param(raw, me).map(Some),
        Some(sis) => match db::users_by_sis_id(pool, root_id, sis).await?.as_slice() {
            [] => Ok(None),
            [one] => Ok(Some(*one)),
            _ => Err(Fallback("users#merge_into ambiguous sis_user_id")),
        },
    }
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
    Ok(call.json(super::merge::split(&call, uid).await?))
}

// ============================================================================
// GET /users/:user_id/teacher_activity/course/:course_id (`users#teacher_activity`)
// ============================================================================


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
