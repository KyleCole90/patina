//! `SecurityController`: the public JWK sets and the LTI dynamic
//! registration `openid-configuration`.

pub use canvas_web_core::routes::security::*;
use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::get;
use base64::Engine as _;
use chrono::Datelike;
use sha2::Digest;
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
/// missing or bad `state` renders `reject!`'s 400 error page.
async fn redirect_proxy(State(app): State<AppState>, req: Request) -> Response {
    let xhr = is_xhr(&req);
    let rc = req.extensions().get::<crate::request_context::RequestContext>().cloned();
    let has_sess = super::misc::has_session_cookie(req.headers());
    let (mut parts, body) = req.into_parts();
    // `OAuthProxyController` skips `load_user`, so no `_csrf_token` cookie is set.
    parts.extensions.remove::<crate::session_sync::UserIdSlot>();
    let Ok(bytes) = axum::body::to_bytes(body, 1 << 20).await else {
        return axum::response::IntoResponse::into_response(StatusCode::PAYLOAD_TOO_LARGE);
    };
    let request_context = rc.clone();
    let res = crate::page::serve_error_page(app, parts, bytes, move |r| async move {
        let Some(state) = r.params.get("state") else {
            return redirect_proxy_400(r, "The state parameter is required", has_sess, rc).await;
        };
        let Ok(claims) = super::lti::crypto::decode_canvas_jwt(state, r.ctx.clock.now(), false) else {
            return redirect_proxy_400(r, "Invalid state parameter", has_sess, rc).await;
        };
        let Some(uri) = claims.get("redirect_uri").and_then(Value::as_str) else {
            crate::after_write::note_no_context();
            let value = api::Param::from_json(claims.get("redirect_uri").cloned().unwrap_or_default());
            let message = format!(
                "bad URI (is not URI?): {} caused by undefined method 'to_str' for {}",
                value.ruby_inspect(), api::raised::receiver(&value),
            );
            return Err(Fallback::raised("URI::InvalidURIError", message));
        };
        if !crate::ruby_uri::valid_reference(uri) {
            crate::after_write::note_no_context();
            let mut dumped = String::new();
            for ch in api::params::ruby_str_inspect(uri).chars() {
                match ch as u32 {
                    0..=127 => dumped.push(ch),
                    n @ 128..=65535 => dumped.push_str(&format!("\\u{n:04X}")),
                    n => dumped.push_str(&format!("\\u{{{n:X}}}")),
                }
            }
            let message = if uri.is_ascii() { "bad URI (is not URI?):" } else { "URI must be ascii only" };
            return Err(Fallback::raised("URI::InvalidURIError", format!("{message} {dumped}")));
        }
        let (uri, fragment) = uri.split_at(uri.find('#').unwrap_or(uri.len()));
        // `params.permit(:state, :code).to_h.to_query`: sorted, CGI-escaped
        let mut pairs = Vec::new();
        for k in ["code", "state"] {
            if let Some(api::Param::Str(v)) = r.params.value(k) {
                pairs.push(format!("{k}={}", api::params::cgi_escape(v)));
            }
        }
        let query = pairs.join("&");
        let url = match uri.split_once('?') {
            Some((base, q)) if !q.is_empty() => format!("{base}?{q}&{query}"),
            Some((base, _)) => format!("{base}?{query}"),
            None => format!("{uri}?{query}"),
        };
        let location = crate::redirect::location(&r.base_url(), &format!("{url}{fragment}"));
        Ok(crate::routes::auth::login_redirect::cache_buster(xhr, crate::redirect::found(&location)))
    })
    .await;
    public_response(res, request_context, has_sess)
}

/// Both controllers skip load_user. A public response does not need a
/// new session. Rendering an exception can still write the session, but
/// the shared page renderer's CSRF cookie does not apply here.
fn public_response(
    mut res: Response,
    rc: Option<crate::request_context::RequestContext>,
    has_sess: bool,
) -> Response {
    if res.extensions().get::<crate::proxy::Proxied>().is_some() {
        return res;
    }
    let kept: Vec<HeaderValue> = res
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter(|v| !v.as_bytes().starts_with(b"_csrf_token="))
        .cloned()
        .collect();
    res.headers_mut().remove(header::SET_COOKIE);
    for v in kept {
        res.headers_mut().append(header::SET_COOKIE, v);
    }
    if !has_sess && !res.headers().contains_key(header::SET_COOKIE)
        && let Some(rc) = rc
    {
        rc.forget_session_id();
    }
    res
}

async fn redirect_proxy_400(
    r: crate::page::Req,
    msg: &'static str,
    has_sess: bool,
    rc: Option<crate::request_context::RequestContext>,
) -> Outcome {
    let now = r.ctx.clock.now().timestamp();
    let app = r.ctx.app.clone();
    let mut res = super::misc::render_400_page_req(r, Some(msg), true).await?;
    if !has_sess {
        let sid = rc
            .as_ref()
            .and_then(|x| x.session_id())
            .unwrap_or_else(super::misc::fresh_session_id);
        let entries = vec![(
            canvas_core::marshal::Value::Str(std::rc::Rc::new(canvas_core::marshal::RString {
                bytes: b"session_id".to_vec(),
                encoding: canvas_core::marshal::Encoding::Utf8,
            })),
            canvas_core::marshal::Value::Str(std::rc::Rc::new(canvas_core::marshal::RString {
                bytes: sid.into_bytes(),
                encoding: canvas_core::marshal::Encoding::Utf8,
            })),
        )];
        if let Some(c) = crate::session::fresh(&app.cookie_key, now, entries)
            && let Ok(hv) = HeaderValue::from_str(&c)
        {
            res.headers_mut().append(header::SET_COOKIE, hv);
        }
    }
    Ok(res)
}

/// `SecurityController.key_storages_by_path`: each path's
/// `CanvasSecurity::KeyStorage` prefix.
async fn lti_jwks(State(app): State<AppState>, req: Request) -> Response {
    serve_jwks(app, req, "lti-keys").await
}

async fn services_jwks(State(app): State<AppState>, req: Request) -> Response {
    serve_jwks(app, req, "services-jwt").await
}

async fn oauth2_jwks(State(app): State<AppState>, req: Request) -> Response {
    serve_jwks(app, req, "oauth2-asymmetric").await
}

async fn serve_jwks(app: AppState, mut req: Request, prefix: &'static str) -> Response {
    let xhr = is_xhr(&req);
    let rc = req.extensions().get::<crate::request_context::RequestContext>().cloned();
    let has_sess = super::misc::has_session_cookie(req.headers());
    req.extensions_mut().remove::<crate::session_sync::UserIdSlot>();
    let (parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    let res = api::serve(app, req, move |call| jwks(call, prefix, xhr, parts)).await;
    public_response(res, rc, has_sess)
}
/// `KeyStorage::MAX_CACHE_AGE`: 10 days.
const MAX_CACHE_AGE: &str = "864000";

/// `response.set_header("Cache-Control", value)` as
/// `ActionDispatch::Http::Cache::Response#merge_and_normalize_cache_control!`
/// rewrites it when the response commits. Propagate exceptions raised by malformed directives.
fn normalized_cache_control(value: &str) -> Result<String, (&'static str, &'static str)> {
    const SPECIAL: [&str; 6] = ["no-store", "no-cache", "max-age", "public", "private", "must-revalidate"];
    /// `cache_control[:extras]`: the list, or what an `extras` directive put there.
    enum Extras<'a> {
        List(Vec<&'a str>),
        Text(String),
        True,
    }
    let squeezed = value.replace(' ', "");
    let mut segments: Vec<&str> = squeezed.split(',').collect();
    // Ruby's `split` drops trailing empty fields
    while segments.last() == Some(&"") {
        segments.pop();
    }
    let mut control: std::collections::HashMap<&str, Option<&str>> = std::collections::HashMap::new();
    let mut extras = Extras::List(Vec::new());
    for segment in segments {
        let (directive, argument) = match segment.split_once('=') {
            Some((d, a)) => (d, Some(a)),
            None => (segment, None),
        };
        if directive == "extras" {
            extras = argument.map_or(Extras::True, |a| Extras::Text(a.to_string()));
        } else if SPECIAL.contains(&directive) {
            control.insert(directive, argument);
        } else {
            match &mut extras {
                Extras::List(list) => list.push(segment),
                Extras::Text(text) => text.push_str(segment),
                // NoMethodError: undefined method '<<' for true
                Extras::True => return Err(("NoMethodError", "undefined method '<<' for true")),
            }
        }
    }
    let extras = |options: &mut Vec<String>| match &extras {
        Extras::List(list) => {
            options.extend(list.iter().map(|s| s.to_string()));
            Ok(())
        }
        Extras::Text(_) => Err(("TypeError", "no implicit conversion of String into Array")),
        Extras::True => Err(("TypeError", "no implicit conversion of true into Array")),
    };
    let mut options: Vec<String> = Vec::new();
    if control.contains_key("no-store") {
        if control.contains_key("private") {
            options.push("private".into());
        }
        options.push("no-store".into());
    } else if control.contains_key("no-cache") {
        if control.contains_key("public") {
            options.push("public".into());
        }
        options.push("no-cache".into());
        extras(&mut options)?;
    } else {
        if let Some(max_age) = control.get("max-age") {
            // NoMethodError: undefined method 'to_i' for true
            let max_age = max_age.ok_or_else(|| ("NoMethodError", "undefined method 'to_i' for true"))?;
            options.push(format!("max-age={}", ruby_to_i(max_age)));
        }
        options.push(if control.contains_key("public") { "public" } else { "private" }.into());
        if control.contains_key("must-revalidate") {
            options.push("must-revalidate".into());
        }
        extras(&mut options)?;
    }
    Ok(options.join(", "))
}

/// Ruby's `String#to_i`, digits kept as text (a Bignum prints in full).
fn ruby_to_i(s: &str) -> String {
    let s = s.trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    let (negative, rest) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let mut digits = String::new();
    let mut prev_digit = false;
    let mut chars = rest.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            digits.push(c);
            prev_digit = true;
        } else if c == '_' && prev_digit && chars.peek().is_some_and(char::is_ascii_digit) {
            prev_digit = false;
        } else {
            break;
        }
    }
    let digits = digits.trim_start_matches('0');
    match digits {
        "" => "0".into(),
        d if negative => format!("-{d}"),
        d => d.into(),
    }
}

async fn jwks(
    call: Call,
    prefix: &'static str,
    xhr: bool,
    mut parts: axum::http::request::Parts,
) -> Outcome {
    // SecurityController skips load_user. Parsing keys can raise before
    // render chooses a response content type.
    let keys = private_keys(call.ctx.app.db.default_pool(), call.ctx.app.test_mode, prefix).await.inspect_err(|_| {
        crate::after_write::note_who(None, call.ctx.domain_root_account.id);
        crate::after_write::note_error_at(crate::page::error_pages::ErrorAt {
            before_format: true,
            ..Default::default()
        });
    })?;
    let public: Vec<Value> = keys.iter().map(public_jwk).collect::<Result<_, _>>()?;
    if call.params.has("rotation_check") {
        let now = call.ctx.clock.now_naive();
        let today = now.date();
        let zone = crate::time_parse::request_zone(&call.ctx).await?;
        let mut reports = Vec::new();
        for (i, key) in public.iter().enumerate() {
            // JWKKeyPair.time_from_kid uses Time.zone.parse on the first field.
            let kid = key["kid"].as_str().ok_or_else(|| {
                crate::after_write::note_no_context();
                Fallback::no_method_on("split", &api::Param::from_json(key["kid"].clone()))
            })?;
            let stamp = kid.split('_').next().unwrap_or_default();
            let date = crate::time_parse::zone_parse(&zone, stamp, now)
                .map_err(|_| Fallback::raised("ArgumentError", "invalid date".into()))?
                .ok_or_else(|| Fallback::nil_method("utc"))?
                .date();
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
    let pool = call.ctx.app.db.default_pool();
    let age = canvas_db::settings::get(pool, "public_jwk_cache_age_in_seconds")
        .await?
        .unwrap_or_else(|| MAX_CACHE_AGE.to_string());
    let mut res = call.json(json!({ "keys": public }));
    // `cache_buster` replaces the header outside the API unless it's an XHR
    if call.ctx.api || xhr {
        let value = match normalized_cache_control(&format!("max-age={age}")) {
            Ok(value) => value,
            Err((class, message)) => {
                // ShowExceptions re-enters the controller stack after the
                // response commit failed, outside Rack::ETag.
                parts.extensions.insert(crate::api::error_report::OriginalRequestPath(parts.uri.path().into()));
                parts.method = axum::http::Method::GET;
                parts.uri = parts.uri.query().and_then(|q| format!("/500?{q}").parse().ok())
                    .unwrap_or_else(|| axum::http::Uri::from_static("/500"));
                let params: &'static [(&str, &str)] = if call.ctx.api {
                    &[("format", "json"), ("controller", "security"), ("action", "jwks")]
                } else {
                    &[("controller", "security"), ("action", "jwks")]
                };
                let mut error = crate::page::error_pages::exception_page(
                    call.ctx.app.clone(), parts, axum::body::Bytes::new(), class, message.into(),
                    "o=security;n=jwks;o=security;n=jwks;", params,
                ).await;
                error.extensions_mut().insert(crate::conditional::OutsideEtag);
                return Ok(error);
            }
        };
        // Rack refuses a header value with a newline before it reaches the client
        let value = HeaderValue::from_str(&value)
            .map_err(|_| Fallback::raised("ArgumentError", format!("invalid header value: {value:?}")))?;
        res.headers_mut().insert(header::CACHE_CONTROL, value);
    } else {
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
    let claims = match super::lti::crypto::decode_canvas_jwt(token, call.ctx.clock.now(), false) {
        Err(_) => return Ok(call.error(ApiError::Status(StatusCode::UNAUTHORIZED))),
        Ok(c) => c,
    };
    let pool = call.ctx.app.db.default_pool();
    let raw_id = claims.get("root_account_global_id").cloned().unwrap_or(Value::Null);
    let account = match account_id_from_claim(pool, &raw_id).await? {
        Some(id) => canvas_db::misc_rows::openid_account(pool, id).await?,
        None => None,
    };
    let Some(account) = account else {
        // `"Account #{token["root_account_global_id"]} not found."`
        let shown = match &raw_id {
            Value::Null => String::new(),
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        return Ok(call.error(ApiError::Json(StatusCode::NOT_FOUND, json!({ "error": format!("Account {shown} not found.") }))));
    };
    // `Lti::Oidc.auth_domain(account.environment_specific_domain)`: the
    // account's host (`HostUrl.default_host`) in local envs, else lti_iss's host
    let iss = crate::security_yml::lti_iss();
    let context_host = super::modules::default_host(&call.ctx).unwrap_or_default();
    let host = crate::security_yml::oidc_auth_domain(&context_host);
    let origin = crate::security_yml::oidc_origin(&call.origin, &host);
    let url = |path: &str| format!("{origin}{path}");
    let root_id = account.root_account_id.filter(|r| *r != 0).unwrap_or(account.id);
    let root = canvas_db::feature_flags::ContextRef::Account(root_id);
    let flag = async |name: &str| crate::policy_flags::enabled(&call.ctx, root, name).await;
    let asset_processor = flag("lti_asset_processor").await?;
    let asset_processor_discussions = flag("lti_asset_processor_discussions").await?;
    let top_navigation = flag("top_navigation_placement").await?;
    let scopes: Vec<Value> = std::iter::once(json!("openid"))
        .chain(
            super::context_pages::LTI_SCOPES
                .iter()
                .filter(|(s, _)| asset_processor || !super::context_pages::ASSET_PROCESSOR_SCOPES.contains(s))
                .map(|(s, _)| json!(s)),
        )
        .collect();
    // `SecurityController.messages_supported`
    let placements = |message_type: &str, all: &[&str]| -> Vec<Value> {
        let mut out: Vec<Value> = all
            .iter()
            .filter(|p| **p != "resource_selection")
            .filter(|p| **p != "ActivityAssetProcessor" || asset_processor)
            .filter(|p| **p != "ActivityAssetProcessorContribution" || asset_processor_discussions)
            .filter(|p| **p != "top_navigation" || top_navigation)
            .map(|p| {
                if STANDARD_PLACEMENTS.contains(p) {
                    json!(p)
                } else {
                    json!(format!("https://canvas.instructure.com/lti/{p}"))
                }
            })
            .collect();
        out.push(json!("ContentArea"));
        if message_type == "LtiDeepLinkingRequest" {
            out.push(json!("RichTextEditor"));
        }
        out
    };
    let messages = json!([
        { "type": "LtiResourceLinkRequest", "placements": placements("LtiResourceLinkRequest", RESOURCE_LINK_PLACEMENTS) },
        { "type": "LtiDeepLinkingRequest", "placements": placements("LtiDeepLinkingRequest", DEEP_LINKING_PLACEMENTS) },
        { "type": "LtiEulaRequest" },
    ]);
    // `lti_platform_configuration(..).compact`
    let mut platform = Map::new();
    platform.insert("product_family_code".into(), json!("canvas"));
    platform.insert("version".into(), json!("OpenSource"));
    platform.insert("messages_supported".into(), messages);
    platform.insert("notice_types_supported".into(), json!(NOTICE_TYPES));
    platform.insert("variables".into(), json!(super::lti::ims_services::expansion_keys()));
    let optional = [
        ("https://canvas.instructure.com/lti/account_name", account.name.map(Value::from)),
        ("https://canvas.instructure.com/lti/account_lti_guid", account.lti_guid.map(Value::from)),
        ("https://canvas.instructure.com/lti/account_domain", claims.get("root_account_domain").filter(|v| !v.is_null()).cloned()),
    ];
    for (k, v) in optional {
        if let Some(v) = v {
            platform.insert(k.into(), v);
        }
    }
    Ok(call.json(json!({
        "issuer": iss,
        "authorization_endpoint": url("/api/lti/authorize_redirect"),
        "registration_endpoint": url("/api/lti/registrations"),
        "jwks_uri": url("/api/lti/security/jwks"),
        "token_endpoint": url("/login/oauth2/token"),
        "token_endpoint_auth_methods_supported": ["private_key_jwt"],
        "token_endpoint_auth_signing_alg_values_supported": ["RS256"],
        "scopes_supported": scopes,
        "response_types_supported": ["id_token"],
        "id_token_signing_alg_values_supported": ["RS256"],
        "claims_supported": ["sub", "picture", "email", "name", "given_name", "family_name", "locale"],
        "subject_types_supported": ["public"],
        "authorization_server": host,
        "https://purl.imsglobal.org/spec/lti-platform-configuration": platform,
    })))
}

/// `Account.find_by(id: token["root_account_global_id"])`: a local id, or a
/// global one on the default shard. A string casts as ActiveRecord's integer
/// type does (`"12abc"` is 12, `"abc"` finds nothing).
async fn account_id_from_claim(pool: &canvas_db::PgPool, raw: &Value) -> Result<Option<i64>, Fallback> {
    // `Account.find_by(id:)` takes Switchman's integral ids only: `"2abc"` finds nothing
    let id = match raw {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => crate::api::find::find_id(s)?,
        _ => None,
    };
    let Some(id) = id else { return Ok(None) };
    let gid = canvas_core::id::GlobalId(id);
    if gid.shard() == 0 {
        return Ok(Some(id));
    }
    if gid.shard() == canvas_db::default_shard_id(pool).await? {
        return Ok(Some(gid.local()));
    }
    Ok(None)
}

/// `Lti::ResourcePlacement::STANDARD_PLACEMENTS`
const STANDARD_PLACEMENTS: &[&str] = &["ActivityAssetProcessor", "ActivityAssetProcessorContribution"];

/// `PLACEMENTS_BY_MESSAGE_TYPE["LtiResourceLinkRequest"]`
const RESOURCE_LINK_PLACEMENTS: &[&str] = &[
    "account_navigation",
    "analytics_hub",
    "assignment_edit",
    "assignment_group_menu",
    "assignment_index_menu",
    "assignment_menu",
    "assignment_selection",
    "assignment_view",
    "collaboration",
    "conference_selection",
    "course_assignments_menu",
    "course_home_sub_navigation",
    "course_navigation",
    "course_settings_sub_navigation",
    "discussion_topic_index_menu",
    "discussion_topic_menu",
    "file_index_menu",
    "file_menu",
    "global_navigation",
    "homework_submission",
    "link_selection",
    "migration_selection",
    "module_group_menu",
    "module_index_menu",
    "module_index_menu_modal",
    "module_menu_modal",
    "module_menu",
    "post_grades",
    "quiz_index_menu",
    "quiz_menu",
    "resource_selection",
    "similarity_detection",
    "student_context_card",
    "submission_type_selection",
    "tool_configuration",
    "top_navigation",
    "user_navigation",
    "wiki_index_menu",
    "wiki_page_menu",
];

/// `PLACEMENTS_BY_MESSAGE_TYPE["LtiDeepLinkingRequest"]`
const DEEP_LINKING_PLACEMENTS: &[&str] = &[
    "assignment_selection",
    "ActivityAssetProcessor",
    "ActivityAssetProcessorContribution",
    "collaboration",
    "conference_selection",
    "course_assignments_menu",
    "editor_button",
    "homework_submission",
    "link_selection",
    "migration_selection",
    "module_index_menu_modal",
    "module_menu_modal",
    "resource_selection",
    "submission_type_selection",
];

/// `Lti::Pns::NoticeTypes::ALL`
const NOTICE_TYPES: &[&str] =
    &["LtiHelloWorldNotice", "LtiAssetProcessorSubmissionNotice", "LtiContextCopyNotice", "LtiAssetProcessorContributionNotice"];
