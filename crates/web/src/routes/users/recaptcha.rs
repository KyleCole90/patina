//! reCAPTCHA on self-registration: `recaptcha_enabled?`,
//! `Account#recaptcha_key` and `UsersController#validate_recaptcha`.

use serde_json::{Value, json};
use yaml_rust2::Yaml;

use crate::after_write::RubyError;
use crate::api::Fallback;
use crate::api::raised::db_err;
use crate::ctx::Ctx;

const SITEVERIFY: &str = "https://www.google.com/recaptcha/api/siteverify";

/// `Rails.application.credentials.recaptcha_keys`, when present.
fn keys(ctx: &Ctx) -> Result<Option<Yaml>, Fallback> {
    crate::vault::credential("recaptcha_keys", ctx.app.test_mode)
}

/// `Account#self_registration_captcha?`: the canvas login's
/// `enable_captcha`, which defaults on with Site Admin's
/// `default_recaptcha_registration_enable`.
pub(crate) async fn self_registration_captcha(ctx: &Ctx, root_id: i64) -> Result<bool, Fallback> {
    let pool = ctx.app.db.default_pool();
    let aps = canvas_db::auth_rows::list_active_auth_providers(pool, root_id).await.map_err(db_err)?;
    let Some(ap) = aps.iter().find(|ap| ap.auth_type.as_deref() == Some("canvas")) else {
        return Ok(false);
    };
    let setting = serde_json::from_str::<Value>(&ap.settings).ok().and_then(|v| v.get("enable_captcha").cloned());
    if let Some(Value::Bool(on)) = setting {
        return Ok(on);
    }
    // anything else is `!= false` with the flag on, `== true` without it
    let sa = crate::site_admin::id_at(&ctx.app, ctx.clock.now_naive()).await?;
    let flag = "default_recaptcha_registration_enable";
    crate::routes::auth::eval_policy(ctx, &[], &[sa], |p| p.feature_enabled(canvas_policy::ids::AccountId(sa), flag)).await
}

/// `recaptcha_enabled?` and `Account#recaptcha_key` for the root account.
pub(crate) struct Captcha {
    pub enabled: bool,
    pub site_key: Option<String>,
    server_key: Option<String>,
}

pub(crate) async fn load(ctx: &Ctx, root_id: i64) -> Result<Captcha, Fallback> {
    // without keys, `recaptcha_enabled?` is false and the site key nil
    // (the YAML isn't `Send`: read the keys before awaiting)
    let Some((client_key, server_key)) =
        keys(ctx)?.map(|k| (k["client_key"].as_str().map(str::to_string), k["server_key"].as_str().map(str::to_string)))
    else {
        return Ok(Captcha { enabled: false, site_key: None, server_key: None });
    };
    let on = self_registration_captcha(ctx, root_id).await?;
    Ok(Captcha { enabled: on, site_key: client_key.filter(|_| on), server_key })
}

impl Captcha {
    /// `validate_recaptcha`: Google's `error-codes` (`{ errors: }`) when it
    /// doesn't pass the response, `None` when it does, or what
    /// `CanvasHttp.post`, `JSON.parse` or the answer's `[]` raise.
    pub(crate) async fn verify(
        &self,
        ctx: &Ctx,
        host: &str,
        response: Option<&str>,
    ) -> Result<Result<Option<Value>, RubyError>, Fallback> {
        let form = {
            let mut form = form_urlencoded::Serializer::new(String::new());
            match self.server_key.as_deref() {
                Some(k) => form.append_pair("secret", k),
                None => form.append_key_only("secret"),
            };
            match response {
                Some(r) => form.append_pair("response", r),
                None => form.append_key_only("response"),
            };
            form.finish()
        };
        let res = match crate::canvas_http::request_authorized("POST", SITEVERIFY, 3, ctx.app.test_mode, None, Some(&form)).await {
            Ok(res) => res,
            Err(e) => {
                let (class, message) = crate::canvas_http::ruby_error(&e, SITEVERIFY);
                return Ok(Err(RubyError { class, message }));
            }
        };
        if res.status != 200 {
            // `raise "Error connecting to recaptcha #{response}"`
            let message = format!("Error connecting to recaptcha {}", ruby_response_to_s(res.status));
            return Ok(Err(RubyError { class: "RuntimeError", message }));
        }
        let parsed = match crate::api::json::ruby_parse(&res.body) {
            Ok(v) => v,
            Err(e) => return Ok(Err(e)),
        };
        let index = |key: &str| -> Result<Value, RubyError> {
            let type_error = || RubyError { class: "TypeError", message: "no implicit conversion of String into Integer".into() };
            match &parsed {
                Value::Object(m) => Ok(m.get(key).cloned().unwrap_or(Value::Null)),
                // `String#[]` finds a substring
                Value::String(s) => Ok(if s.contains(key) { key.into() } else { Value::Null }),
                Value::Array(_) => Err(type_error()),
                Value::Number(n) if !n.is_f64() => Err(type_error()),
                other => Err(RubyError::no_method_on("[]", &crate::api::params::Param::from_json(other.clone()))),
            }
        };
        Ok((|| {
            if matches!(index("success")?, Value::Null | Value::Bool(false)) {
                return Ok(Some(json!({ "errors": index("error-codes")? })));
            }
            if index("hostname")?.as_str() != Some(host) {
                return Ok(Some(json!({ "errors": ["invalid-hostname"] })));
            }
            Ok(None)
        })())
    }
}

/// `Net::HTTPResponse#to_s`: Ruby's default `#<Class:0x…>`. The object
/// address can't be Rails', so it is a fixed one.
fn ruby_response_to_s(status: u16) -> String {
    let class = match status {
        100 => "HTTPContinue", 101 => "HTTPSwitchProtocol", 102 => "HTTPProcessing", 103 => "HTTPEarlyHints",
        200 => "HTTPOK", 201 => "HTTPCreated", 202 => "HTTPAccepted", 203 => "HTTPNonAuthoritativeInformation",
        204 => "HTTPNoContent", 205 => "HTTPResetContent", 206 => "HTTPPartialContent", 207 => "HTTPMultiStatus",
        208 => "HTTPAlreadyReported", 226 => "HTTPIMUsed", 300 => "HTTPMultipleChoices", 301 => "HTTPMovedPermanently",
        302 => "HTTPFound", 303 => "HTTPSeeOther", 304 => "HTTPNotModified", 305 => "HTTPUseProxy",
        307 => "HTTPTemporaryRedirect", 308 => "HTTPPermanentRedirect", 400 => "HTTPBadRequest", 401 => "HTTPUnauthorized",
        402 => "HTTPPaymentRequired", 403 => "HTTPForbidden", 404 => "HTTPNotFound", 405 => "HTTPMethodNotAllowed",
        406 => "HTTPNotAcceptable", 407 => "HTTPProxyAuthenticationRequired", 408 => "HTTPRequestTimeout",
        409 => "HTTPConflict", 410 => "HTTPGone", 411 => "HTTPLengthRequired", 412 => "HTTPPreconditionFailed",
        413 => "HTTPPayloadTooLarge", 414 => "HTTPURITooLong", 415 => "HTTPUnsupportedMediaType",
        416 => "HTTPRangeNotSatisfiable", 417 => "HTTPExpectationFailed", 421 => "HTTPMisdirectedRequest",
        422 => "HTTPUnprocessableEntity", 423 => "HTTPLocked", 424 => "HTTPFailedDependency", 426 => "HTTPUpgradeRequired",
        428 => "HTTPPreconditionRequired", 429 => "HTTPTooManyRequests", 431 => "HTTPRequestHeaderFieldsTooLarge",
        451 => "HTTPUnavailableForLegalReasons", 500 => "HTTPInternalServerError", 501 => "HTTPNotImplemented",
        502 => "HTTPBadGateway", 503 => "HTTPServiceUnavailable", 504 => "HTTPGatewayTimeout",
        505 => "HTTPVersionNotSupported", 506 => "HTTPVariantAlsoNegotiates", 507 => "HTTPInsufficientStorage",
        508 => "HTTPLoopDetected", 510 => "HTTPNotExtended", 511 => "HTTPNetworkAuthenticationRequired",
        100..=199 => "HTTPInformation", 200..=299 => "HTTPSuccess", 300..=399 => "HTTPRedirection",
        400..=499 => "HTTPClientError", 500..=599 => "HTTPServerError", _ => "HTTPUnknownResponse",
    };
    format!("#<Net::{class}:0x00007f0000000000>")
}
