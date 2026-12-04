//! `SecurityController`: the public JWK sets and the LTI dynamic
//! registration `openid-configuration`.

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::get;
use chrono::Datelike;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::routes::ported;

type Outcome = Result<Response, Fallback>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/lti/security/jwks", ported(get(lti_jwks)))
        .route("/internal/services/jwks", ported(get(services_jwks)))
        .route("/login/oauth2/jwks", ported(get(oauth2_jwks)))
        .route("/api/lti/security/openid-configuration", ported(get(openid_configuration)))
        .route("/oauth/redirect_proxy", ported(get(redirect_proxy)))
}

/// `OAuthProxyController#redirect_proxy`: sends the browser to the
/// `redirect_uri` signed into `state`, with `code` and `state` added. A
/// missing or bad `state` is `reject!`'s error page, which Rails renders.
async fn redirect_proxy(State(app): State<AppState>, req: Request) -> Response {
    let xhr = is_xhr(&req);
    api::serve(app, req, move |call| async move {
        let Some(state) = call.params.get("state") else {
            return Err(Fallback("redirect_proxy missing state"));
        };
        let claims = super::lti::crypto::decode_canvas_jwt(state, call.ctx.clock.now(), false)
            .map_err(|_| Fallback("redirect_proxy invalid state"))?;
        let Some(uri) = claims.get("redirect_uri").and_then(Value::as_str) else {
            return Err(Fallback("redirect_proxy state without redirect_uri"));
        };
        if uri.contains('#') || uri.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(Fallback("redirect_proxy redirect_uri shape"));
        }
        // `params.permit(:state, :code).to_h.to_query`: sorted, CGI-escaped
        let mut pairs = Vec::new();
        for k in ["code", "state"] {
            if let Some(api::Param::Str(v)) = call.params.value(k) {
                pairs.push(format!("{k}={}", api::params::cgi_escape(v)));
            }
        }
        let query = pairs.join("&");
        let url = match uri.split_once('?') {
            Some((base, q)) if !q.is_empty() => format!("{base}?{q}&{query}"),
            Some((base, _)) => format!("{base}?{query}"),
            None => format!("{uri}?{query}"),
        };
        Ok(crate::routes::auth::login_redirect::cache_buster(xhr, crate::redirect::found(&url)))
    })
    .await
}

/// `SecurityController.key_storages_by_path`: each path's
/// `CanvasSecurity::KeyStorage` prefix.
async fn lti_jwks(State(app): State<AppState>, req: Request) -> Response {
    let xhr = is_xhr(&req);
    api::serve(app, req, move |call| jwks(call, "lti-keys", xhr)).await
}

async fn services_jwks(State(app): State<AppState>, req: Request) -> Response {
    let xhr = is_xhr(&req);
    api::serve(app, req, move |call| jwks(call, "services-jwt", xhr)).await
}

async fn oauth2_jwks(State(app): State<AppState>, req: Request) -> Response {
    let xhr = is_xhr(&req);
    api::serve(app, req, move |call| jwks(call, "oauth2-asymmetric", xhr)).await
}

const KEY_NAMES: [&str; 3] = ["jwk-past.json", "jwk-present.json", "jwk-future.json"];
/// `KeyStorage::MAX_CACHE_AGE`: 10 days.
const MAX_CACHE_AGE: &str = "864000";

/// `KeyStorage#retrieve_keys` without the nil ones: each stored private JWK.
async fn private_keys(call: &Call, prefix: &str) -> Result<Vec<Map<String, Value>>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let proxy = crate::dynamic_settings::find(Some(prefix)).tree("store");
    let mut keys = Vec::new();
    for name in KEY_NAMES {
        let raw = proxy
            .fetch(Some(pool), call.ctx.app.test_mode, name, None)
            .await
            .map_err(|_| Fallback("jwks consul error"))?;
        // `get_key`: `JSON::JWK.new(JSON.parse(value)) if value.present?`
        let Some(raw) = raw.filter(|v| !v.trim().is_empty()) else { continue };
        let Ok(Value::Object(jwk)) = serde_json::from_str::<Value>(&raw) else {
            return Err(Fallback("jwks stored key is not a JSON object"));
        };
        keys.push(jwk);
    }
    Ok(keys)
}

/// `private_jwk.to_key.public_key.to_jwk.merge(private_jwk.slice("alg", "use", "kid"))`:
/// json-jwt's public RSA JWK is `kty, e, n` plus a thumbprint `kid`, which
/// the stored `kid` replaces in place.
fn public_jwk(private: &Map<String, Value>) -> Result<Value, Fallback> {
    if private.get("kty").and_then(Value::as_str) != Some("RSA") {
        return Err(Fallback("jwks non-RSA key"));
    }
    let (Some(e), Some(n), Some(kid)) = (private.get("e"), private.get("n"), private.get("kid")) else {
        return Err(Fallback("jwks key without e, n or kid"));
    };
    let mut out = Map::new();
    out.insert("kty".into(), json!("RSA"));
    out.insert("e".into(), e.clone());
    out.insert("n".into(), n.clone());
    out.insert("kid".into(), kid.clone());
    for k in ["alg", "use"] {
        if let Some(v) = private.get(k) {
            out.insert(k.into(), v.clone());
        }
    }
    Ok(Value::Object(out))
}

async fn jwks(call: Call, prefix: &'static str, xhr: bool) -> Outcome {
    let keys = private_keys(&call, prefix).await?;
    if call.params.has("rotation_check") {
        let today = call.ctx.clock.now().date_naive();
        let mut reports = Vec::new();
        for (i, key) in keys.iter().enumerate() {
            // `JWKKeyPair.time_from_kid`: the iso8601 time before the first `_`
            let kid = key.get("kid").and_then(Value::as_str).ok_or(Fallback("jwks rotation_check kid"))?;
            let stamp = kid.split('_').next().unwrap_or_default();
            let date = chrono::DateTime::parse_from_rfc3339(stamp)
                .map_err(|_| Fallback("jwks rotation_check unparsed kid"))?
                .with_timezone(&chrono::Utc)
                .date_naive();
            let this_month = (today.year_ce(), today.month()) == (date.year_ce(), date.month());
            reports.push(json!(format!(
                "today is day {} and key {i} is {}from this month",
                today.day(),
                if this_month { "" } else { "not " }
            )));
        }
        let mut res = call.json(Value::Array(reports));
        if !call.ctx.api && !xhr {
            no_store(&mut res);
        }
        return Ok(res);
    }
    let public: Vec<Value> = keys.iter().map(public_jwk).collect::<Result<_, _>>()?;
    let pool = call.ctx.app.db.default_pool();
    let age = canvas_db::settings::get(pool, "public_jwk_cache_age_in_seconds")
        .await?
        .unwrap_or_else(|| MAX_CACHE_AGE.to_string());
    let mut res = call.json(json!({ "keys": public }));
    if call.ctx.api {
        let value = HeaderValue::from_str(&format!("max-age={age}, private")).map_err(|_| Fallback("jwks cache age header"))?;
        res.headers_mut().insert(header::CACHE_CONTROL, value);
    } else if !xhr {
        no_store(&mut res);
    }
    Ok(res)
}

fn is_xhr(req: &Request) -> bool {
    req.headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
}

/// `cache_buster`: outside `/api`, a non-XHR answer gets
/// `Cache-Control: no-store` and `Pragma: no-cache`.
fn no_store(res: &mut Response) {
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
}

async fn openid_configuration(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, openid_configuration_action).await
}

async fn openid_configuration_action(call: Call) -> Outcome {
    let Some(token) = call.params.get("registration_token") else {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "Access token missing (You must include the registration_token parameter)." }),
        )));
    };
    // `Canvas::Security.decode_jwt`: every failure is an `AuthenticationError`,
    // whose `response_status` is a plain 401
    match super::lti::crypto::decode_canvas_jwt(token, call.ctx.clock.now(), false) {
        Err(_) => Ok(call.error(ApiError::Status(StatusCode::UNAUTHORIZED))),
        Ok(_) => Err(Fallback("openid_configuration body")),
    }
}
