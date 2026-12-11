//! `Lti::PublicJwkController#update`: the token's own developer key gets a
//! new `public_jwk` through `update!`, then `developer_key_json` with no
//! user and site admin as the context. The save runs the key's
//! callbacks and validations; a key any of them would change or reject
//! falls back before the write.

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::dev_keys_store as store;
use serde_json::{Map, Value};

use super::advantage::{self, all_of};
use super::ags_line_items::{cache_headers, json_with};
use super::ims_services::{ServiceCall, serve_lti_service};
use crate::AppState;
use crate::api::Fallback;
use crate::routes::dev_keys::input::{Attrs, blank, valid_url};
use crate::routes::dev_keys::json::{Lti, Opts, key_json};

const UPDATE: &str = "https://canvas.instructure.com/lti/public_jwk/scope/update";
const MIME_TYPE: &str = "application/vnd.ims.lis.v2.publicjwk+json; charset=utf-8";
/// The fields `developer_key_json` shows only to a manager or the key's user.
pub(super) const SECRET: [&str; 10] = [
    "api_key", "redirect_uri", "redirect_uris", "access_token_count", "last_used_at",
    "unified_tool_id", "vendor_code", "public_jwk", "public_jwk_url", "allow_includes",
];

pub async fn update(State(app): State<AppState>, req: Request) -> Response {
    let rc = req.extensions().get::<crate::request_context::RequestContext>().cloned();
    if let Some(rc) = &rc {
        rc.store_request_meta(req.method().as_str(), req.uri().path());
    }
    cache_headers(serve_lti_service(app, req, move |call| async move { update_action(&call, rc.as_ref()).await }).await)
}

/// Ruby's `blank?` on the hash's JSON value.
fn value_blank(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Bool(b) => !b,
        Value::String(s) => blank(s),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        Value::Number(_) => false,
    }
}

async fn update_action(call: &ServiceCall, rc: Option<&crate::request_context::RequestContext>) -> Result<Response, Fallback> {
    let pool = &call.pool;
    let authed = match advantage::authenticate(call, all_of(&[UPDATE])).await? {
        Ok(k) => k,
        Err(res) => return Ok(res),
    };
    let key = authed.key;
    // `verify_developer_key`'s meta header
    if let Some(rc) = rc {
        rc.add_meta("dk", call.default_shard().await? * canvas_core::id::IDS_PER_SHARD + key.id);
    }
    // a raise below reports with no `@current_user`, on the domain root account
    let domain_root = match call.domain_root_account_id {
        Some(id) => id,
        None => crate::site_admin::default_at(&call.app, call.clock.now_naive()).await?.id,
    };
    crate::after_write::note_who(None, domain_root);
    // `params.require(:developer_key)[:public_jwk]&.to_unsafe_h`
    if !call.content_type.as_deref().is_some_and(|c| c.starts_with("application/json")) {
        return Err(Fallback("public_jwk non-JSON body"));
    }
    let body: Map<String, Value> = serde_json::from_slice(&call.raw_body).map_err(|_| Fallback("public_jwk body"))?;
    let dk = match body.get("developer_key") {
        Some(Value::Object(dk)) if !dk.is_empty() => dk,
        // `false` passes `require`, then `false[:public_jwk]` raises
        Some(Value::Bool(false)) => return Err(Fallback::raised("NoMethodError", "undefined method '[]' for false".into())),
        // `require` hands back the scalar or list, then `[:public_jwk]`
        Some(v) if !value_blank(v) => {
            return Err(match v {
                Value::Bool(_) => Fallback::raised("NoMethodError", "undefined method '[]' for true".into()),
                Value::Number(n) if n.is_f64() => {
                    Fallback::raised("NoMethodError", "undefined method '[]' for an instance of Float".into())
                }
                _ => Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()),
            });
        }
        _ => return Ok(crate::api::ApiError::param_missing("developer_key").render(call.enc)),
    };
    let jwk = match dk.get("public_jwk") {
        None | Some(Value::Null) => None,
        Some(Value::Object(h)) => Some(h),
        // `&.to_unsafe_h` on a scalar or a list
        Some(v) => {
            let on = match v {
                Value::Bool(true) => "true".to_string(),
                Value::Bool(false) => "false".to_string(),
                Value::String(_) => "an instance of String".to_string(),
                Value::Array(_) => "an instance of Array".to_string(),
                Value::Number(n) if n.is_f64() => "an instance of Float".to_string(),
                _ => "an instance of Integer".to_string(),
            };
            return Err(Fallback::raised("NoMethodError", format!("undefined method 'to_unsafe_h' for {on}")));
        }
    };
    // `normalize_public_jwk`, `validate_public_jwk`, `validate_lti_fields`
    let jwk = jwk.filter(|h| !h.is_empty());
    let mut rec_errs: Vec<(Option<&str>, String, String)> = Vec::new();
    if let Some(h) = jwk {
        for msg in super::launches::public_jwk_validation_errors(h) {
            rec_errs.push((Some("public_jwk"), msg.clone(), msg));
        }
    }
    let jwk_url = key.public_jwk_url.as_deref().filter(|u| !blank(u));
    if key.is_lti_key && jwk.is_none() && jwk_url.is_none() {
        let msg = "developer key must have public jwk or public jwk url".to_string();
        rec_errs.push((Some("lti_key"), msg.clone(), msg));
    }
    if !rec_errs.is_empty() {
        return Ok(super::ags_writes::record_invalid_owned(&rec_errs));
    }
    // the other validations and callbacks must leave the stored row as it is
    if !matches!(key.client_type.as_str(), "public" | "confidential")
        || (key.auto_expire_tokens && key.force_token_reuse == Some(true))
        || key.authorized_flows.iter().any(|f| f != "service_user_client_credentials")
        || key.authorized_flows.len() > 1
        || key.public_jwk_url.as_deref().is_some_and(|u| blank(u))
    {
        return Err(Fallback("developer key validation the port doesn't run"));
    }
    for url in [key.oidc_initiation_url.as_deref(), jwk_url].into_iter().flatten() {
        valid_url(url)?;
    }
    let old = Attrs::of(&key)?;
    let has_jwk = jwk.is_some() || jwk_url.is_some();
    let saved = old.clone().saved(has_jwk, Some(&old))?;
    let require_scopes = saved.fields.require_scopes;
    let mut unchanged = saved.clone();
    unchanged.fields.require_scopes = old.fields.require_scopes;
    if unchanged.differs(&old) {
        return Err(Fallback("developer key save callbacks change other columns"));
    }
    // `changed?`: jsonb compares as values
    let stored: Option<Value> = match &key.public_jwk {
        Some(text) => Some(serde_json::from_str(text).map_err(|_| Fallback("stored public_jwk"))?),
        None => None,
    };
    let new_jwk = jwk.map(|h| Value::Object(h.clone()));
    if stored != new_jwk || require_scopes != old.fields.require_scopes {
        let text = new_jwk.as_ref().map(Value::to_string);
        canvas_db::lti_ags::update_public_jwk(pool, key.id, text.as_deref(), require_scopes, call.now_naive()).await?;
    }
    // after_save :clear_cache (MultiCache); test and development have no cache store
    // `developer_key_json(developer_key, nil, session, Account.site_admin)`
    let key = store::find(pool, key.id).await?.ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id).ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let binding = store::binding_for(pool, &key, site_admin, &[site_admin]).await?;
    let checks = canvas_db::settings::get(pool, "dev_key_test_cluster_checks_enabled").await?;
    let opts = Opts {
        context: site_admin,
        context_is_root: true,
        inherited: false,
        include_tool_config: false,
        test_cluster_checks: checks.is_some_and(|v| !blank(&v)),
        shard: call.default_shard().await?,
    };
    let registration_workflow_state = if key.is_lti_key && advantage::root_flag(call, site_admin, "lti_deactivate_registrations").await? {
        match key.lti_registration_id {
            Some(id) => {
                let r = canvas_db::dev_keys_lti::registration(pool, id).await?.ok_or(crate::api::Fallback::AFTER_WRITE)?;
                Some(serde_json::json!(r.workflow_state))
            }
            None => Some(Value::Null),
        }
    } else {
        None
    };
    let lti = Lti {
        registration_workflow_state,
        tool_configuration: Value::Null,
        ims_registration: Value::Null,
        has_ims_registration: !canvas_db::dev_keys_lti::ims_for_key(pool, key.id).await?.is_empty(),
    };
    let mut out = key_json(&key, binding.as_ref(), &opts, lti)?;
    // the record in memory holds the request's hash, in its key order (jsonb sorts)
    if let Value::Object(h) = &mut out
        && let Some(v) = h.get_mut("public_jwk")
    {
        *v = new_jwk.clone().unwrap_or(Value::Null);
    }
    // `user.try(:id) == key.user_id`: a nil user sees them only on a key without one
    if key.user_id.is_some()
        && let Value::Object(h) = &mut out
    {
        for k in SECRET {
            h.remove(k);
        }
    }
    Ok(json_with(StatusCode::OK, &out, MIME_TYPE))
}
