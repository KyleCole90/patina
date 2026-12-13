//! `pseudonyms#change_password`: a new password from a reset link.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use canvas_db::password_reset_rows as db;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::routes::auth::crypto::{authlogic_hex_token, canvas_slug, friendly_token, scrypt_encrypt};
use crate::routes::auth::session_cookie::{SessionHash, fresh_csrf_cookie};

pub(super) async fn change_password(
    State(app): State<AppState>,
    Path((pseudonym_id, nonce)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    let ip = crate::remote_ip::remote_ip(&headers, crate::remote_ip::peer(&req));
    api::serve_json(app, req, move |call| async move { change(call, pseudonym_id, nonce, headers, ip).await.map(no_store) }).await
}

/// The attributes in the order this save leaves them: `password=` writes
/// `password_auto_generated` first, then the validations read the rest
/// (ActiveModel's lazy attribute set keeps first-touch order).
const SAVED_ORDER: [&str; 27] = [
    "password_auto_generated", "workflow_state", "unique_id", "id", "integration_id", "sis_user_id",
    "account_id", "login_count", "failed_login_count", "user_id", "last_request_at", "last_login_at",
    "current_login_at", "last_login_ip", "current_login_ip", "position", "created_at", "updated_at",
    "deleted_at", "sis_batch_id", "communication_channel_id", "sis_communication_channel_id",
    "stuck_sis_fields", "authentication_provider_id", "declared_user_type", "unique_ids", "unique_id_normalized",
];

fn saved_order(mut body: Value) -> Value {
    if let Some(Value::Object(m)) = body.get_mut("pseudonym") {
        let mut out = Map::new();
        for k in SAVED_ORDER {
            if let Some(v) = m.shift_remove(k) {
                out.insert(k.into(), v);
            }
        }
        out.append(m);
        *m = out;
    }
    body
}

/// `change_password` answers with `Cache-Control: no-store` and `Pragma: no-cache`.
fn no_store(mut res: Response) -> Response {
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    h.insert(header::PRAGMA, header::HeaderValue::from_static("no-cache"));
    res
}

async fn change(call: Call, raw_id: String, nonce: String, headers: HeaderMap, ip: Option<std::net::IpAddr>) -> Result<Response, Fallback> {
    // `Pseudonym.find(params[:pseudonym][:id] || params[:pseudonym_id])`
    use api::Param;
    let pseudo = match call.params.value("pseudonym") {
        Some(Param::Hash(hash)) => hash,
        None | Some(Param::Null) => return Err(Fallback::nil_method("[]")),
        Some(Param::Str(_) | Param::List(_)) => {
            return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()));
        }
        Some(other) => return Err(Fallback::no_method_on("[]", other)),
    };
    let raw = match pseudo.get("id") {
        None | Some(Param::Bool(false) | Param::Null) => raw_id,
        Some(Param::List(ids)) => {
            if ids.is_empty() {
                return Err(Fallback::raised("NoMethodError", "undefined method 'user' for an instance of Array".into()));
            }
            for id in ids {
                let id = api::find::find_id(&id.ruby_to_s())?.ok_or(Fallback::NOT_FOUND)?;
                db::pseudonym_owner(call.ctx.app.db.default_pool(), id).await?.ok_or(Fallback::NOT_FOUND)?;
            }
            return Err(Fallback::raised("NoMethodError", "undefined method 'user' for an instance of Array".into()));
        }
        Some(id) => id.ruby_to_s(),
    };
    let id = api::find::find_id(&raw)?.ok_or(Fallback::NOT_FOUND)?;
    let pool = call.ctx.app.db.default_pool();
    let Some((user_id, account_id)) = db::pseudonym_owner(pool, id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let now = call.ctx.clock.now_naive();
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let Some(cc) = db::channel_for_nonce(pool, user_id, &nonce, now).await? else {
        let body = json!({ "errors": { "nonce": "expired" } });
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, body)));
    };
    let pw = pseudo.get("password").and_then(Param::text).unwrap_or_default();
    let conf = pseudo.get("password_confirmation").and_then(Param::text);
    // Authlogic stores a blank password as nil. Confirmation runs before
    // password policy, and presence adds a second error for an empty string.
    let mut errors = Map::new();
    if conf.is_some_and(|v| pw.is_empty() || v != pw) {
        errors.insert(
            "password_confirmation".into(),
            json!([super::err("password_confirmation", "confirmation", "doesn't match Password")]),
        );
    }
    let account = canvas_db::auth_rows::find_account(pool, account_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    if let Some(codes) = crate::routes::auth::validate_password_policy(&call.ctx, &account, pw).await? {
        errors.insert("password".into(), Value::Array(codes.iter().map(|c| super::err("password", c, c)).collect()));
    }
    if conf.is_none_or(|c| c.trim().is_empty()) {
        let list = errors.entry("password_confirmation").or_insert_with(|| json!([]));
        if let Value::Array(list) = list {
            list.push(super::err("password_confirmation", "blank", "can't be blank"));
        }
    }
    if !errors.is_empty() {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "pseudonym": errors }))));
    }
    let user = canvas_db::auth_rows::find_user(pool, user_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let confirm = cc.workflow_state == "unconfirmed";
    let salt = friendly_token(20);
    let crypted = scrypt_encrypt(pw, &salt);
    let persistence = authlogic_hex_token();
    let code = canvas_slug(None, if cc.path_type == "email" { 25 } else { 4 });
    let login = super::confirmation_login(&call.ctx, cc.build_pseudonym_on_confirm == Some(true) && (confirm || cc.workflow_state == "active"), ip).await?;
    db::reset_password(
        pool,
        &db::Reset {
            pseudonym_id: id,
            crypted: &crypted,
            salt: &salt,
            persistence_token: &persistence,
            cc_id: cc.id,
            new_code: &code,
            confirm,
            login: login.as_ref(),
            notifications_disabled: super::notifications_disabled(&user),
            register_user: matches!(user.workflow_state.as_str(), "pre_registered" | "creation_pending").then_some(user_id),
            now,
        },
    )
    .await?;

    // write-safety: the rows are committed; a failure here is Rails' 500
    let body = crate::routes::users::model_json::pseudonym(pool, &zone, id).await.map_err(Fallback::after_write)?;
    let mut res = call.json(saved_order(body));
    // `reset_session`; the `PseudonymSession` is built but never saved
    {
        let key = &call.ctx.app.cookie_key;
        let now_ts = call.ctx.clock.now().timestamp();
        let mut sess = SessionHash::from_headers_with_expiry(key, &headers, now_ts, call.ctx.session_expire_after);
        sess.reset_saving_keys(&[]);
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
        res.headers_mut().append(header::SET_COOKIE, fresh_csrf_cookie().1);
    }
    Ok(res)
}
