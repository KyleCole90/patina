//! `GET /api/lti/authorize` (`Lti::IMS::AuthenticationController#authorize`),
//! the second step of an LTI 1.3 launch: it validates the OIDC request,
//! takes the cached launch out of Redis, and signs the id_token with
//! `Lti::KeyStorage.present_key`. With no key configured for the Rails
//! environment (no consul, no `lti-keys` in `dynamic_settings.yml`, no
//! `dynamic_settings:` Setting override) the signing raises `NoMethodError`
//! and Rails answers the API 500 with its ErrorReport; that is the path
//! ported here. Every OIDC error page, and a configured key, go to Rails
//! before the cached launch is consumed.

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::Response;
use canvas_core::id::IDS_PER_SHARD;
use canvas_db::lti_rows as db;
use serde_json::{Value, json};

use super::Outcome;
use super::crypto::{RedisClient, decode_canvas_jwt};
use crate::AppState;
use crate::api::{self, Call, Fallback};

const REQUIRED_PARAMS: [&str; 9] =
    ["client_id", "login_hint", "lti_message_hint", "nonce", "prompt", "redirect_uri", "response_mode", "response_type", "scope"];

pub async fn authorize(State(app): State<AppState>, req: Request) -> Response {
    let parts = super::ims_services::parts_snapshot(&req);
    api::serve(app, req, move |call| async move { authorize_action(call, parts).await }).await
}

/// `Lti::KeyStorage.present_key` would be found: consul configured for the
/// environment, or a `jwk-present.json` in the fallback data or its
/// `dynamic_settings:` Setting override.
async fn present_key_configured(pool: &canvas_db::PgPool) -> Result<bool, Fallback> {
    let env = api::outgoing_mail::rails_env();
    let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
    let load = |name: &str| -> Option<yaml_rust2::Yaml> {
        let text = std::fs::read_to_string(std::path::Path::new(&root).join(format!("config/{name}.yml"))).ok()?;
        let doc = yaml_rust2::YamlLoader::load_from_str(&text).ok()?.into_iter().next()?;
        let section = doc[env.as_str()].clone();
        (!section.is_badvalue() && !section.is_null()).then_some(section)
    };
    if load("consul").is_some() {
        return Ok(true);
    }
    if let Some(section) = load("dynamic_settings") {
        let key = &section["store"]["canvas"]["lti-keys"]["jwk-present.json"];
        if !key.is_badvalue() && !key.is_null() && key.as_str() != Some("") {
            return Ok(true);
        }
    }
    let over = canvas_db::settings::get(pool, "dynamic_settings:store/canvas/lti-keys/jwk-present.json").await?;
    Ok(over.is_some_and(|v| !v.is_empty()))
}

async fn authorize_action(call: Call, parts: Parts) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    // `validate_oidc_params!`
    let param = |k: &str| call.params.get(k);
    if REQUIRED_PARAMS.iter().any(|k| param(k).is_none()) || param("scope") != Some("openid") {
        return Err(Fallback("authorize oidc params error page"));
    }
    // `decoded_jwt`
    let now = call.ctx.clock.now();
    let hint = decode_canvas_jwt(param("lti_message_hint").unwrap_or_default(), now, false)
        .map_err(|_| Fallback("authorize invalid lti_message_hint"))?;
    if hint.get("parent_frame_context").is_some_and(|v| !v.is_null()) {
        return Err(Fallback("authorize parent_frame_context csp"));
    }
    let verifier = hint.get("verifier").and_then(Value::as_str).ok_or(Fallback("authorize hint without verifier"))?;
    let shard = canvas_db::default_shard_id(pool).await?;
    let local = |gid: i64| if gid >= shard * IDS_PER_SHARD && gid < (shard + 1) * IDS_PER_SHARD { Some(gid - shard * IDS_PER_SHARD) } else { None };
    let ctx_gid = hint.get("context_id").and_then(Value::as_i64).ok_or(Fallback("authorize hint context_id"))?;
    let ctx_id = local(ctx_gid).ok_or(Fallback("authorize cross-shard context"))?;
    let kind = match hint.get("context_type").and_then(Value::as_str) {
        Some("Course") => "Course",
        Some("Account") => "Account",
        _ => return Err(Fallback("authorize context type")),
    };
    // `context`, and the account `validate_client_id!` binds against
    let (binding_account, root_account_id) = match kind {
        "Course" => {
            let course = db::find_course(pool, ctx_id).await?.ok_or(Fallback("authorize course not found"))?;
            (course.account_id, course.root_account_id)
        }
        _ => {
            let a = db::find_account(pool, ctx_id).await?.ok_or(Fallback("authorize account not found"))?;
            let root = a.root_account_id.filter(|r| *r != 0 && a.parent_account_id.is_some()).unwrap_or(a.id);
            (a.id, root)
        }
    };
    // `validate_current_user!`: a signed-in user whose opaque id is the login hint
    let Some(login) = call.ctx.login.as_ref() else {
        return Err(Fallback("authorize without a user"));
    };
    let me = login.user.id;
    let expected = match db::find_past_lti_id(pool, me, kind, ctx_id).await? {
        Some(old) => Some(old),
        None => db::user_lti_ids(pool, me).await?.1,
    };
    if expected.as_deref() != param("login_hint") {
        return Err(Fallback("authorize login_required error page"));
    }
    // `validate_client_id!`: `developer_key.usable_in_context?`
    let client_gid: i64 = param("client_id").unwrap_or_default().parse().map_err(|_| Fallback("authorize client_id"))?;
    let dk_id = local(client_gid).ok_or(Fallback("authorize cross-shard developer key"))?;
    let dk = db::find_developer_key(pool, dk_id).await?.ok_or(Fallback("authorize developer key not found"))?;
    if dk.test_cluster_only || dk.workflow_state != "active" {
        return Err(Fallback("authorize developer key usability"));
    }
    let env = super::Env::new(&call).await?;
    let usable = if dk.is_lti_key && env.account_flag(root_account_id, "lti_deactivate_registrations").await? {
        // `usable? && lti_registration&.active?`
        match dk.lti_registration_id {
            Some(rid) => canvas_db::lti13_launch::registration_state(pool, rid).await?.as_deref() == Some("active"),
            None => false,
        }
    } else {
        let key = canvas_db::developer_keys::find(pool, dk_id).await?.ok_or(Fallback("authorize developer key"))?;
        let chain = db::account_chain(pool, binding_account).await?;
        let chain_root_first: Vec<i64> = chain.iter().rev().map(|a| a.id).collect();
        let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
        canvas_db::developer_keys::binding_state(pool, &key, site_admin, &chain_root_first).await?.as_deref() == Some("on")
    };
    if !usable {
        return Err(Fallback("authorize unauthorized_client error page"));
    }
    if present_key_configured(pool).await? {
        return Err(Fallback("authorize RS256 id_token signing"));
    }
    // `validate_launch_eligibility!` → `cached_launch_with_nonce`
    let redis_key = format!("{kind}:external_tool:id_token:{verifier}");
    let mut redis = RedisClient::connect().ok_or(Fallback("redis unavailable"))?;
    let Some(payload) = redis.get(&redis_key) else {
        return Err(Fallback("authorize launch_no_longer_valid error page"));
    };
    let launch: Value = serde_json::from_str(&payload).map_err(|_| Fallback("authorize unparseable cached launch"))?;
    if launch.get("post_payload").is_none_or(|p| !p.is_object()) {
        return Err(Fallback("authorize cached launch shape"));
    }
    // `fetch_and_delete_launch`: the launch is consumed before signing
    redis.del(&redis_key);
    // `JwtMessage.generate_id_token` → `create_jws(body, nil)`
    let path_parameters = [("format", "json"), ("controller", "lti/ims/authentication"), ("action", "authorize")];
    // `context` loaded the launch context, which tags the request
    let meta_headers = format!("o=lti/ims/authentication;n=authorize;t={kind};i={ctx_id};");
    let raised = api::error_report::Raised {
        class: "NoMethodError",
        message: "undefined method 'sign' for nil",
        response_code: 500,
        meta_headers: &meta_headers,
        path_parameters: &path_parameters,
        request_parameters: "{}",
        json: true,
    };
    let id = api::error_report::log(&call.ctx, &parts, &raised, &api::error_report::request_context_id()).await?;
    Ok(call.enc.render(
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({ "errors": [{ "message": "An error occurred.", "error_code": "internal_server_error" }], "error_report_id": id }),
    ))
}
