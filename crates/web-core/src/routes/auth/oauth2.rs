//! The part of `routes::auth::oauth2` other areas use; the rest is in
//! rust/crates/web-auth/src/routes/auth/oauth2.rs.

use canvas_db::auth_rows as db;
use canvas_db::auth_rows::AuthDeveloperKeyRow;
use serde_json::json;
use crate::api::Fallback;
use crate::ctx::Ctx;
use crate::routes::auth::crypto::random_hex;
use crate::routes::auth::redis_client::RedisClient;
use crate::routes::auth::session_cookie::{SessionHash, SessionVal, hash_get_str, hash_get_vec_str};
use crate::routes::auth::tokens::parse_yaml_string_array;
use crate::routes::auth::parse_local_id;
pub const OOB_URI: &str = "urn:ietf:wg:oauth:2.0:oob";
pub const OAUTH2_REDIS_PREFIX: &str = "oauth2:";
pub const PKCE_REDIS_PREFIX: &str = "oauth2/pkce:";
pub const CODE_TTL_SECS: i64 = 600;

pub async fn load_valid_dev_key(
    pool: &canvas_db::PgPool,
    raw_client_id: Option<&str>,
) -> Result<Option<AuthDeveloperKeyRow>, Fallback> {
    let Some(raw) = raw_client_id.filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };
    let Some(id) = parse_local_id(raw)? else {
        return Ok(None);
    };
    let key = db::find_developer_key(pool, id)
        .await
        .map_err(crate::api::raised::db_err)?;
    Ok(key.filter(|k| k.workflow_state == "active"))
}

pub fn build_final_redirect(
    sess: &mut SessionHash,
    origin: &str,
    redirect_uri: &str,
    params: &[(&str, String)],
) -> String {
    sess.delete("oauth2");
    let mut sorted: Vec<(&str, &str)> = params
        .iter()
        .map(|(k, v)| (*k, v.as_str()))
        .collect();
    // Ruby `Hash#to_query` sorts keys lexicographically!
    sorted.sort_by_key(|(k, _)| *k);
    let qs: String = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(sorted)
        .finish();
    if redirect_uri == OOB_URI {
        format!("{origin}/login/oauth2/auth?{qs}")
    } else if redirect_uri.contains('?') {
        format!("{redirect_uri}&{qs}")
    } else {
        format!("{redirect_uri}?{qs}")
    }
}

pub fn generate_code_in_redis(
    test_mode: bool,
    user_id: i64,
    real_user_id: Option<i64>,
    client_id: &str,
    scopes: &[String],
    purpose: Option<&str>,
    remember_access: bool,
    code_challenge: Option<&str>,
    code_challenge_method: Option<&str>,
) -> Result<String, Fallback> {
    let mut redis = RedisClient::connect_or_raise(test_mode)?;
    let code = random_hex(64);
    let payload = json!({
        "user": user_id,
        "real_user": real_user_id,
        "client_id": client_id,
        "scopes": scopes,
        "purpose": purpose,
        "remember_access": remember_access,
    });
    redis
        .setex(
            &format!("{OAUTH2_REDIS_PREFIX}{code}"),
            CODE_TTL_SECS,
            &payload.to_string(),
        )
        .map_err(|e| e.raised(test_mode))?;
    if let (Some(ch), Some(method)) = (code_challenge, code_challenge_method)
        && method == "S256"
        && !ch.is_empty()
    {
        redis
            .setex(&format!("{PKCE_REDIS_PREFIX}{code}"), CODE_TTL_SECS, ch)
            .map_err(|e| e.raised(test_mode))?;
    }
    Ok(code)
}

/// Called by `login::canvas_create_action` when `session[:oauth2]` is present after login!
pub async fn confirmation_redirect_after_login(
    ctx: &Ctx,
    sess: &mut SessionHash,
    oauth2_val: &SessionVal,
    user_id: i64,
    origin: &str,
) -> Result<String, Fallback> {
    let pool = ctx.app.db.default_pool();
    let client_id = hash_get_str(oauth2_val, "client_id").unwrap_or_default();
    let redirect_uri = hash_get_str(oauth2_val, "redirect_uri").unwrap_or_default();
    let scopes = hash_get_vec_str(oauth2_val, "scopes");
    let purpose = hash_get_str(oauth2_val, "purpose");
    let state = hash_get_str(oauth2_val, "state");
    let code_challenge = hash_get_str(oauth2_val, "code_challenge");
    let code_challenge_method = hash_get_str(oauth2_val, "code_challenge_method");

    let key = load_valid_dev_key(pool, Some(&client_id)).await?;
    let auto_authorized = if redirect_uri == OOB_URI {
        false
    } else if let Some(ref k) = key {
        k.trusted.unwrap_or(false)
            || find_reusable_token(pool, user_id, k, &scopes, purpose.as_deref(), None, ctx.clock.now_naive())
                .await?
                .is_some()
    } else {
        false
    };

    if auto_authorized {
        let code = generate_code_in_redis(
            ctx.app.test_mode,
            user_id,
            None,
            &client_id,
            &scopes,
            purpose.as_deref(),
            false,
            code_challenge.as_deref(),
            code_challenge_method.as_deref(),
        )?;
        let mut q = vec![("code", code)];
        if let Some(st) = state {
            q.push(("state", st));
        }
        Ok(build_final_redirect(sess, origin, &redirect_uri, &q))
    } else {
        Ok(format!("{origin}/login/oauth2/confirm"))
    }
}

pub async fn find_reusable_token(
    pool: &canvas_db::PgPool,
    user_id: i64,
    key: &AuthDeveloperKeyRow,
    scopes: &[String],
    purpose: Option<&str>,
    real_user_id: Option<i64>,
    now: chrono::NaiveDateTime,
) -> Result<Option<db::AuthAccessTokenRow>, Fallback> {
    let is_userinfo = scopes_match(scopes, &["userinfo"]);
    if !key.force_token_reuse.unwrap_or(false) && !is_userinfo {
        return Ok(None);
    }
    let eff_real = real_user_id.filter(|&r| r != user_id);
    let rows = db::list_active_tokens_for_reuse(pool, user_id, key.id, purpose, eff_real, now)
        .await
        .map_err(crate::api::raised::db_err)?;
    let req_refs: Vec<&str> = scopes.iter().map(String::as_str).collect();
    for row in rows {
        if !key.force_token_reuse.unwrap_or(false) && is_userinfo && row.remember_access != Some(true) {
            continue;
        }
        let row_scopes = parse_yaml_string_array(row.scopes.as_deref());
        if scopes_match(&row_scopes, &req_refs) {
            return Ok(Some(row));
        }
    }
    Ok(None)
}

pub fn scopes_match(scopes: &[String], req_scopes: &[&str]) -> bool {
    if scopes.len() != req_scopes.len() {
        return false;
    }
    scopes.iter().all(|s| {
        req_scopes.iter().any(|req| {
            s == req || s.ends_with(&format!("/{req}"))
        })
    })
}
