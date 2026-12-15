//! Pages a tool sends the browser back to without a launch:
//! `Lti::IMS::DeepLinkingController#deep_linking_cancel` and the
//! test-only `Test::MockLtiController` tool (`ui`, `jwks`).

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{Fallback, Param};
use crate::page::{self, Page, Shell};

/// `GET /deep_linking_cancel`: `skip_before_action :load_user`, so the page
/// renders logged out and `parent_frame_origin` is always nil.
pub async fn deep_linking_cancel(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, |mut req| async move {
        req.ctx.login = None;
        let shell = Shell::load_anonymous(&req).await?;
        let locale = shell.locale.clone();
        let text = |k: &str| -> Result<Option<String>, Fallback> {
            Ok(match req.params.value(k) {
                None | Some(Param::Null) => None,
                Some(p) => Some(super::ags_writes::ruby_param_to_s(p)),
            })
        };
        let said = |k: &str, default: &str| -> Result<Option<String>, Fallback> {
            Ok(text(k)?.map(|m| {
                let key = crate::i18n::inferred_key(default).unwrap_or_default();
                crate::i18n::t(&locale, &key, default, &[("message", &m)])
            }))
        };
        let mut resp = Map::new();
        if let Some(p) = text("placement")? {
            resp.insert("placement".into(), json!(p));
        }
        resp.insert("content_items".into(), json!([]));
        let fields = [
            ("msg", said("lti_msg", "Message from external tool: %{message}")?),
            ("log", text("lti_log")?),
            ("errormsg", said("lti_errormsg", "Error message from external tool: %{message}")?),
            ("errorlog", text("lti_errorlog")?),
        ];
        for (k, v) in fields {
            if let Some(v) = v {
                resp.insert(k.into(), json!(v));
            }
        }
        resp.insert("reloadpage".into(), json!(false));
        resp.insert("moduleCreated".into(), json!(false));
        resp.insert("replaceEditorContents".into(), json!(false));
        let mut page = Page {
            bare: true,
            content: "\n<div id=\"deepLinkingContent\"></div>\n".into(),
            ..Page::default()
        };
        page.js_bundles.push("deep_linking_response");
        page.env.insert("deep_link_response".into(), Value::Object(resp));
        page::render(&req, &shell, page).await
    })
    .await
}

/// `POST /test/mock_lti/subscription_handler`: `render status: :ok` with no
/// template raises `ActionView::MissingTemplate` (500 error page, logged out,
/// rescued at `:info` with no ErrorReport).
pub async fn mock_lti_subscription_handler(State(app): State<AppState>, req: Request) -> Response {
    let headers = req.headers().clone();
    page::serve_csrf_exempt(app, req, move |mut req| async move {
        if !req.ctx.app.test_mode {
            // the `Rails.env.test?` routes: no route elsewhere
            return Err(Fallback::NO_ROUTE);
        }
        req.ctx.login = None;
        let shell = Shell::load_anonymous(&req).await?;
        crate::page::error_pages::render_unreported(
            &mut req,
            Some(&shell),
            &headers,
            crate::page::error_pages::NotFound::default(),
            StatusCode::INTERNAL_SERVER_ERROR,
        )
        .await
    })
    .await
}

/// `GET /test/mock_lti/jwks`: a fresh 2048-bit key each request.
pub async fn mock_lti_jwks(State(app): State<AppState>, req: Request) -> Response {
    if !app.test_mode {
        return crate::api::format::no_route(&app, req).await;
    }
    let jwk = tokio::task::spawn_blocking(fresh_rsa_jwk).await.ok().flatten();
    match jwk {
        Some(jwk) => (
            StatusCode::OK,
            [(axum::http::header::CONTENT_TYPE, "application/json; charset=utf-8")],
            json!({ "keys": [jwk] }).to_string(),
        )
            .into_response(),
        None => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// `JSON::JWK.new(rsa_public_key)`: `kty`, `e`, `n`, then the RFC 7638
/// thumbprint as `kid`.
fn fresh_rsa_jwk() -> Option<Value> {
    use base64::Engine as _;
    use rsa::traits::PublicKeyParts;
    use sha2::Digest;
    let key = rsa::RsaPrivateKey::new(&mut SysRng, 2048).ok()?;
    let b64 = |b: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b);
    let e = b64(&key.e().to_bytes_be());
    let n = b64(&key.n().to_bytes_be());
    let thumb = format!("{{\"e\":\"{e}\",\"kty\":\"RSA\",\"n\":\"{n}\"}}");
    let kid = b64(&sha2::Sha256::digest(thumb.as_bytes()));
    Some(json!({ "kty": "RSA", "e": e, "n": n, "kid": kid }))
}

/// The OS generator, as `OpenSSL::PKey::RSA.new` seeds from it.
struct SysRng;

impl rsa::rand_core::RngCore for SysRng {
    fn next_u32(&mut self) -> u32 {
        let mut b = [0u8; 4];
        self.fill_bytes(&mut b);
        u32::from_le_bytes(b)
    }
    fn next_u64(&mut self) -> u64 {
        let mut b = [0u8; 8];
        self.fill_bytes(&mut b);
        u64::from_le_bytes(b)
    }
    fn fill_bytes(&mut self, dest: &mut [u8]) {
        getrandom::fill(dest).expect("OS random source");
    }
    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rsa::rand_core::Error> {
        self.fill_bytes(dest);
        Ok(())
    }
}

impl rsa::rand_core::CryptoRng for SysRng {}

const MOCK_UI_ERB: &str = include_str!("../../../../../../app/views/test/mock_lti/ui.html.erb");

/// `POST /test/mock_lti/ui` (`ui.html.erb`, no layout): the id_token's
/// claims, unverified, as the buttons' requests.
pub async fn mock_lti_ui(State(app): State<AppState>, req: Request) -> Response {
    page::serve_csrf_exempt(app, req, |req| async move {
        if !req.ctx.app.test_mode {
            // the `Rails.env.test?` routes: no route elsewhere
            return Err(Fallback::NO_ROUTE);
        }
        // The test controller skips load_user, including when decoding raises.
        crate::after_write::note_who(None, req.ctx.domain_root_account.id);
        let token = match req.params.value("id_token") {
            None | Some(Param::Null | Param::Bool(false)) => return Err(decode_error("Nil JSON web token")),
            Some(Param::Str(token)) => token,
            _ => return Err(Fallback::raised("ArgumentError", "Provided JWT must be a String".into())),
        };
        let claims = unverified_claims(token)?;
        // The controller calls Hash#dig for eulaservice, but &.dig on the other claims.
        let hash = |k: &str| -> Result<Option<&Map<String, Value>>, Fallback> {
            match claims.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::Object(m)) => Ok(Some(m)),
                Some(Value::Array(_)) => Err(Fallback::raised("TypeError", "no implicit conversion of String into Integer".into())),
                Some(v) if k.ends_with("/eulaservice") => {
                    let class = match v {
                        Value::Bool(true) => "TrueClass",
                        Value::Bool(false) => "FalseClass",
                        Value::Number(n) if n.is_f64() => "Float",
                        Value::Number(_) => "Integer",
                        _ => "String",
                    };
                    Err(Fallback::raised("TypeError", format!("{class} does not have #dig method")))
                }
                Some(v) => Err(Fallback::raised("NoMethodError", format!("undefined method 'dig' for {}", super::schema::receiver(v)))),
            }
        };
        let dl = hash("https://purl.imsglobal.org/spec/lti-dl/claim/deep_linking_settings")?;
        let eula = hash("https://purl.imsglobal.org/spec/lti/claim/eulaservice")?;
        let pns = hash("https://purl.imsglobal.org/spec/lti/claim/platformnotificationservice")?;
        let get = |m: Option<&Map<String, Value>>, k: &str| m.and_then(|m| m.get(k)).cloned().unwrap_or(Value::Null);
        let eula_url = super::reg_services::ruby_to_s(&get(eula, "url"));
        let data = match get(dl, "data") {
            Value::Null | Value::Bool(false) => json!(""),
            v => v,
        };
        let host = req.test_host.clone().unwrap_or_else(|| "localhost".into());
        let bearer = format!("Bearer {token}");
        let requests = json!({
            "pns_subscribe": {
                "url": get(pns, "platform_notification_service_url"),
                "method": "PUT",
                "headers": { "Content-Type": "application/json", "Authorization": bearer },
                "body": {
                    "handler": format!("http://{host}/test/mock_lti/subscription_handler"),
                    "notice_type": "LtiAssetProcessorSubmissionNotice",
                },
            },
            "eula_service": {
                "url": format!("{eula_url}/user"),
                "method": "POST",
                "headers": { "Content-Type": "application/json", "Authorization": bearer },
                "body": { "userId": claims.get("sub").cloned().unwrap_or(Value::Null), "accepted": true },
            },
            "deep_link": {
                "url": get(dl, "deep_link_return_url"),
                "method": "POST",
                "headers": { "Content-Type": "application/x-www-form-urlencoded" },
                "body": { "JWT": deep_link_jwt(data) },
                "form_encoded": true,
            },
        });
        let encoded = crate::api::json::escape_html_entities(&requests.to_string());
        let body = MOCK_UI_ERB.replace("<%= raw(@requests.to_json) %>", &encoded);
        let mut res = (StatusCode::OK, body).into_response();
        res.headers_mut().insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("text/html; charset=utf-8"),
        );
        Ok(super::ims_services::with_no_store(res))
    })
    .await
}

/// Oj's JSON parser distinguishes empty input from a truncated container.
/// Keep the input in the diagnostic, as Rails does in ErrorReport.
pub(super) fn parse_error(raw: &[u8], error: serde_json::Error) -> String {
    let input = String::from_utf8_lossy(raw);
    if input.is_empty() {
        return "An empty string is not a valid JSON string.".into();
    }
    if error.line() == 1 && error.column() == 1 {
        let prefix = match input.as_ref() {
            "{" => "unexpected character (after ) at line 1, column 1 [parse.c:863]",
            "[" => "unexpected character (after [0]) at line 1, column 1 [parse.c:863]",
            _ => "Empty input (after ) at line 1, column 1 [parse.c:1239]",
        };
        return format!("{prefix} in '{input}");
    }
    error.to_string()
}

fn decode_error(message: &str) -> Fallback {
    Fallback::raised("JWT::DecodeError", message.into())
}

/// JWT.decode(token, nil, false) accepts an omitted signature but still
/// decodes the header to check for a detached, unencoded payload.
fn unverified_claims(token: &str) -> Result<Value, Fallback> {
    use base64::Engine as _;
    let mut parts = token.split('.');
    let header = parts.next().unwrap_or_default();
    let payload = parts.next().ok_or_else(|| decode_error("Not enough or too many segments"))?;
    if parts.nth(1).is_some() {
        return Err(decode_error("Not enough or too many segments"));
    }
    let parse = |s: &str| -> Result<Value, Fallback> {
        let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s.trim_end_matches('='))
            .map_err(|_| Fallback::raised("JWT::Base64DecodeError", "Invalid base64 encoding caused by invalid base64".into()))?;
        serde_json::from_slice(&raw).map_err(|e| decode_error(&format!("Invalid segment encoding caused by {}", parse_error(&raw, e))))
    };
    if payload.is_empty() {
        return Err(decode_error("Encoded payload is empty"));
    }
    let claims = if parse(header)?["b64"] == false {
        serde_json::from_str(payload).map_err(|_| decode_error("Invalid segment encoding"))?
    } else {
        parse(payload)?
    };
    match claims {
        Value::Object(_) => Ok(claims),
        Value::Array(_) => Err(Fallback::raised("TypeError", "no implicit conversion of String into Integer".into())),
        Value::Number(ref n) if n.is_i64() => Err(Fallback::raised("TypeError", "no implicit conversion of String into Integer".into())),
        _ => {
            let method = if claims.is_string() { "dig" } else { "[]" };
            Err(Fallback::raised("NoMethodError", format!("undefined method '{method}' for {}", super::schema::receiver(&claims))))
        }
    }
}

/// `create_deep_link_jwt`: an unsigned (`alg: none`) deep linking response.
fn deep_link_jwt(data: Value) -> String {
    use base64::Engine as _;
    let b64 = |s: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(s.as_bytes());
    let header = json!({ "alg": "none", "typ": "JWT" });
    let payload = json!({
        "https://purl.imsglobal.org/spec/lti/claim/message_type": "LtiDeepLinkingResponse",
        "https://purl.imsglobal.org/spec/lti/claim/version": "1.3.0",
        "https://purl.imsglobal.org/spec/lti-dl/claim/content_items": [
            { "type": "ltiResourceLink", "title": "Asset Processor", "custom": {} }
        ],
        "https://purl.imsglobal.org/spec/lti-dl/claim/data": data,
    });
    let enc = |v: &Value| b64(&crate::api::json::escape_html_entities(&v.to_string()));
    format!("{}.{}.", enc(&header), enc(&payload))
}
