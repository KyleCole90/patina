//! `Login::SamlController` (9 routes):
//! - `GET  /saml2` (`metadata`)
//! - `GET  /login/saml` (`new`)
//! - `GET  /login/saml/{id}` (`new`)
//! - `POST /login/saml` (`create`)
//! - `POST /saml_consume` (`create`)
//! - `GET  /login/saml/logout` (`destroy`)
//! - `POST /login/saml/logout` (`destroy`)
//! - `GET  /saml_logout` (`destroy`)
//! - `GET  /saml_observee` (`observee_validation`)

use axum::extract::{Path, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::auth_rows::{self as db, AuthProviderRow};

use crate::AppState;
use crate::api::{Fallback, Params};
use crate::ctx::Ctx;
use crate::redirect;
use crate::routes::auth::Outcome;
use crate::routes::auth::login::run_web;

const SAML_HTTP_REDIRECT_URN: &str = "urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect";
const SAML_HTTP_POST_URN: &str = "urn:oasis:names:tc:SAML:2.0:bindings:HTTP-POST";
const SAML_PROTOCOL_URN: &str = "urn:oasis:names:tc:SAML:2.0:protocol";
const SAML_MD_URN: &str = "urn:oasis:names:tc:SAML:2.0:metadata";
const SAML_ASSERTION_URN: &str = "urn:oasis:names:tc:SAML:2.0:assertion";
const SAML_NAMEID_UNSPECIFIED: &str = "urn:oasis:names:tc:SAML:1.1:nameid-format:unspecified";

fn header_str<'a>(h: &'a HeaderMap, n: &str) -> Option<&'a str> {
    h.get(n).and_then(|v| v.to_str().ok())
}

fn forbid_on_files_domain(headers: &HeaderMap) -> Result<(), Fallback> {
    let host = header_str(headers, "host").unwrap_or("localhost");
    if header_str(headers, "x-canvas-test-host").is_some_and(|th| !th.is_empty() && th != host) {
        return Err(Fallback("forbid_on_files_domain"));
    }
    Ok(())
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn cgi_escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn random_saml_id() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "_{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

fn ruby_decode64(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => continue,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

fn setting_str(settings: Option<&str>, key: &str) -> Option<String> {
    let s = settings?;
    let v = yaml::decode(s).ok()?;
    match v.get(key) {
        Some(Yaml::Str(val)) if !val.is_empty() => Some(val.clone()),
        _ => None,
    }
}

fn ap_setting_str(settings_json: &str, key: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(settings_json).ok()?;
    v.get(key)
        .and_then(|val| val.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn ap_has_federated_attributes(settings_json: &str) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(settings_json) else {
        return false;
    };
    v.get("federated_attributes")
        .and_then(|val| val.as_object())
        .is_some_and(|m| !m.is_empty())
}

fn saml_config_exists() -> bool {
    let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
    std::path::Path::new(&format!("{root}/config/saml.yml")).exists()
}

fn plain_bad_request(ctx: &Ctx, msg: &str) -> Result<Response, Fallback> {
    let mut res = (StatusCode::BAD_REQUEST, msg.to_string()).into_response();
    let h = res.headers_mut();
    for (k, v) in [
        ("content-type", "text/plain; charset=utf-8"),
        ("cache-control", "no-cache"),
        ("vary", "Accept"),
        ("x-content-type-options", "nosniff"),
        ("x-xss-protection", "1; mode=block"),
        ("referrer-policy", "no-referrer-when-downgrade"),
        ("x-download-options", "noopen"),
        ("x-permitted-cross-domain-policies", "none"),
    ] {
        h.insert(k, HeaderValue::from_static(v));
    }
    let masked = crate::session::masked_csrf_token(&ctx.csrf.token);
    h.append(
        header::SET_COOKIE,
        HeaderValue::from_str(&crate::session::csrf_set_cookie(&masked))
            .map_err(|_| Fallback("csrf cookie"))?,
    );
    Ok(res)
}

async fn resolve_entity_id_and_hosts(
    ctx: &Ctx,
    headers: &HeaderMap,
    persist_if_missing: bool,
) -> Result<(String, Vec<String>, String), Fallback> {
    let pool = ctx.app.db.default_pool();
    let root_id = ctx.domain_root_account.id;
    let acct = db::find_account(pool, root_id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let default_host = header_str(headers, "x-canvas-test-host")
        .filter(|s| !s.is_empty())
        .unwrap_or("localhost")
        .to_string();
    let domains = canvas_db::auth_admin_rows::active_account_domain_hosts(pool, root_id).await;
    let context_host = domains.first().cloned().unwrap_or_else(|| default_host.clone());
    let mut hosts = if domains.is_empty() {
        vec![default_host.clone()]
    } else {
        domains
    };
    let req_host = header_str(headers, "host")
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(rh) = req_host {
        if !hosts.iter().any(|h| h == &rh) && !ctx.app.test_mode {
            hosts.push(rh);
        }
    }
    let existing_entity_id = acct
        .as_ref()
        .and_then(|a| setting_str(a.settings.as_deref(), "saml_entity_id"));
    let entity_id = match existing_entity_id {
        Some(eid) => eid,
        None => {
            let new_eid = format!("http://{context_host}/saml2");
            if persist_if_missing {
                if let Some(a) = acct.as_ref() {
                    let mut map = match a.settings.as_deref().and_then(|s| yaml::decode(s).ok()) {
                        Some(Yaml::Hash(m) | Yaml::HashWithIndifferentAccess(m)) => m,
                        _ => Vec::new(),
                    };
                    map.push((Yaml::Symbol("saml_entity_id".into()), Yaml::Str(new_eid.clone())));
                    let encoded = yaml::encode(&Yaml::Hash(map));
                    let _ = canvas_db::auth_admin_rows::update_account_settings_raw(pool, root_id, &encoded).await;
                }
            }
            new_eid
        }
    };
    let proto = if header_str(headers, "x-forwarded-proto") == Some("https") {
        "https"
    } else {
        "http"
    };
    Ok((entity_id, hosts, proto.to_string()))
}

/// `GET /saml2` (`Login::SamlController#metadata`)
pub async fn metadata(State(app): State<AppState>, req: Request) -> Response {
    run_web(app, req, |ctx, parts, _params, _origin| async move {
        forbid_on_files_domain(&parts.headers)?;
        if saml_config_exists() {
            return Err(Fallback("saml config/saml.yml present"));
        }
        let pool = ctx.app.db.default_pool();
        let aps = db::list_active_auth_providers(pool, ctx.domain_root_account.id)
            .await
            .map_err(crate::api::raised::db_err)?;
        let saml_aps: Vec<&AuthProviderRow> = aps.iter().filter(|a| a.auth_type.as_deref() == Some("saml")).collect();
        if saml_aps.iter().any(|a| ap_has_federated_attributes(&a.settings)) {
            return Err(Fallback("saml metadata federated_attributes"));
        }
        let (entity_id, hosts, proto) =
            resolve_entity_id_and_hosts(&ctx, &parts.headers, !saml_aps.is_empty()).await?;

        let signed_attr = if saml_aps.is_empty() {
            ""
        } else if saml_aps.iter().all(|a| ap_setting_str(&a.settings, "sig_alg").is_some()) {
            " AuthnRequestsSigned=\"true\""
        } else if saml_aps.iter().all(|a| ap_setting_str(&a.settings, "sig_alg").is_none()) {
            " AuthnRequestsSigned=\"false\""
        } else {
            ""
        };

        let first_host = hosts.first().map(String::as_str).unwrap_or("localhost");
        let mut acs_xml = String::new();
        for (i, h) in hosts.iter().enumerate() {
            let def = if i == 0 { " isDefault=\"true\"" } else { "" };
            acs_xml.push_str(&format!(
                "    <md:AssertionConsumerService Location=\"{proto}://{host}/login/saml\" Binding=\"{SAML_HTTP_POST_URN}\" index=\"{i}\"{def}/>\n",
                host = xml_escape(h),
            ));
        }

        let id = random_saml_id();
        let xml = format!(
            "<?xml version=\"1.0\"?>\n\
             <md:EntityDescriptor xmlns:md=\"{SAML_MD_URN}\" xmlns:dsig=\"http://www.w3.org/2000/09/xmldsig#\" xmlns:xenc=\"http://www.w3.org/2001/04/xmlenc#\" entityID=\"{eid}\" ID=\"{id}\">\n\
             \x20 <md:SPSSODescriptor protocolSupportEnumeration=\"{SAML_PROTOCOL_URN}\"{signed_attr}>\n\
             \x20   <md:SingleLogoutService Location=\"{proto}://{fh}/login/saml/logout\" Binding=\"{SAML_HTTP_REDIRECT_URN}\"/>\n\
             \x20   <md:SingleLogoutService Location=\"{proto}://{fh}/login/saml/logout\" Binding=\"{SAML_HTTP_POST_URN}\"/>\n\
             {acs_xml}\
             \x20 </md:SPSSODescriptor>\n\
             \x20 <md:ContactPerson contactType=\"technical\">\n\
             \x20   <md:SurName>Webmaster</md:SurName>\n\
             \x20 </md:ContactPerson>\n\
             </md:EntityDescriptor>\n",
            eid = xml_escape(&entity_id),
            fh = xml_escape(first_host),
        );

        let mut res = (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
            xml,
        )
            .into_response();
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        Ok(res)
    })
    .await
}

/// `GET /login/saml` and `GET /login/saml/{id}` (`Login::SamlController#new`)
pub async fn new_no_id(State(app): State<AppState>, req: Request) -> Response {
    run_web(app, req, |ctx, parts, params, _origin| async move {
        new_inner(ctx, parts, params, None).await
    })
    .await
}

pub async fn new_with_id(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    run_web(app, req, move |ctx, parts, params, _origin| async move {
        new_inner(ctx, parts, params, Some(id)).await
    })
    .await
}

pub async fn new_inner(
    ctx: Ctx,
    parts: Parts,
    params: Params,
    path_id: Option<String>,
) -> Outcome {
    forbid_on_files_domain(&parts.headers)?;
    if header_str(&parts.headers, "user-agent")
        .is_some_and(|ua| ua.contains("ms-office") || ua.contains("Microsoft Office"))
    {
        return Err(Fallback("saml ms office"));
    }
    let pool = ctx.app.db.default_pool();
    let aps = db::list_active_auth_providers(pool, ctx.domain_root_account.id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let saml_aps: Vec<&AuthProviderRow> = aps.iter().filter(|a| a.auth_type.as_deref() == Some("saml")).collect();
    let selector = path_id.or_else(|| params.get("entityID").map(str::to_string));
    let aac = match selector.as_deref() {
        None => saml_aps.first().copied(),
        Some(sel) => {
            if let Ok(num) = sel.parse::<i64>() {
                if num == 0 {
                    saml_aps.iter().find(|a| a.idp_entity_id.as_deref() == Some(sel)).copied()
                } else {
                    saml_aps.iter().find(|a| a.id == num).copied()
                }
            } else {
                saml_aps.iter().find(|a| a.idp_entity_id.as_deref() == Some(sel)).copied()
            }
        }
    };
    let Some(aac) = aac else {
        return crate::routes::auth::login::not_found_page(ctx, &parts).await;
    };
    if ap_setting_str(&aac.settings, "sig_alg").is_some() && saml_config_exists() {
        return Err(Fallback("saml signed authn request with config/saml.yml"));
    }
    let Some(log_in_url) = aac.log_in_url.as_deref().filter(|s| !s.is_empty()) else {
        return Err(Fallback("saml missing log_in_url"));
    };
    let (entity_id, hosts, proto) = resolve_entity_id_and_hosts(&ctx, &parts.headers, true).await?;
    let first_host = hosts.first().map(String::as_str).unwrap_or("localhost");
    let acs_url = format!("{proto}://{first_host}/login/saml");
    let force_login = params
        .get("force_login")
        .is_some_and(|v| matches!(v, "1" | "true" | "on" | "yes" | "TRUE" | "True"));
    let force_attr = if force_login { " ForceAuthn=\"true\"" } else { "" };
    let req_id = random_saml_id();
    let issue_instant = ctx.clock.now().format("%Y-%m-%dT%H:%M:%SZ");
    let id_format = aac
        .identifier_format
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(SAML_NAMEID_UNSPECIFIED);
    let authn_ctx = aac
        .requested_authn_context
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|ctx_ref| {
            format!(
                "<samlp:RequestedAuthnContext Comparison=\"exact\"><saml:AuthnContextClassRef>{}</saml:AuthnContextClassRef></samlp:RequestedAuthnContext>",
                xml_escape(ctx_ref)
            )
        })
        .unwrap_or_default();

    let xml = format!(
        "<samlp:AuthnRequest xmlns:samlp=\"{SAML_PROTOCOL_URN}\" xmlns:saml=\"{SAML_ASSERTION_URN}\" ID=\"{req_id}\" Version=\"2.0\" IssueInstant=\"{issue_instant}\" Destination=\"{dest}\" AssertionConsumerServiceURL=\"{acs}\" ProtocolBinding=\"{SAML_HTTP_POST_URN}\"{force_attr}><saml:Issuer>{eid}</saml:Issuer><samlp:NameIDPolicy Format=\"{fmt}\" AllowCreate=\"true\"/>{authn_ctx}</samlp:AuthnRequest>\n",
        dest = xml_escape(log_in_url),
        acs = xml_escape(&acs_url),
        eid = xml_escape(&entity_id),
        fmt = xml_escape(id_format),
    );

    let deflated = canvas_core::cookie::raw_deflate(xml.as_bytes());
    let b64 = B64.encode(&deflated);
    let sep = if log_in_url.contains('?') { "&" } else { "?" };
    let target = format!("{log_in_url}{sep}SAMLRequest={}", cgi_escape(&b64));
    Ok(redirect::found(&target))
}

/// `POST /login/saml` and `POST /saml_consume` (`Login::SamlController#create`)
pub async fn create(State(app): State<AppState>, req: Request) -> Response {
    run_web(app, req, |ctx, parts, params, origin| async move {
        forbid_on_files_domain(&parts.headers)?;
        let Some(b64) = params.get("SAMLRequest").or_else(|| params.get("SAMLResponse")) else {
            return plain_bad_request(&ctx, "SAML2::MissingMessage");
        };
        if b64.len() > 65536 {
            return Err(Fallback("saml create large message"));
        }
        let xml_bytes = ruby_decode64(b64);
        if xml_bytes
            .first()
            .is_none_or(|b| !matches!(b, b'<' | b' ' | b'\t' | b'\n' | b'\r' | 0xEF | 0xFE | 0xFF))
        {
            return plain_bad_request(&ctx, "SAML2::CorruptMessage");
        }
        // Valid-looking XML goes to Rails for full XMLDSig / encrypted assertion processing
        // before any write happens.
        let _ = origin;
        Err(Fallback("saml create xml response"))
    })
    .await
}

/// `GET/POST /login/saml/logout` and `GET /saml_logout` (`Login::SamlController#destroy`)
pub async fn destroy(State(app): State<AppState>, req: Request) -> Response {
    let is_post = req.method() == axum::http::Method::POST;
    run_web(app, req, move |ctx, parts, params, _origin| async move {
        forbid_on_files_domain(&parts.headers)?;
        let Some(b64) = params.get("SAMLRequest").or_else(|| params.get("SAMLResponse")) else {
            return plain_bad_request(&ctx, "SAML2::MissingMessage");
        };
        if b64.is_empty() {
            return plain_bad_request(&ctx, "SAML2::CorruptMessage");
        }
        let decoded = ruby_decode64(b64);
        let xml_bytes = if is_post {
            decoded
        } else {
            match canvas_core::cookie::raw_inflate(&decoded) {
                Ok(v) => v,
                Err(_) => return plain_bad_request(&ctx, "SAML2::CorruptMessage"),
            }
        };
        if xml_bytes
            .first()
            .is_none_or(|b| !matches!(b, b'<' | b' ' | b'\t' | b'\n' | b'\r'))
        {
            return plain_bad_request(&ctx, "SAML2::CorruptMessage");
        }
        Err(Fallback("saml destroy xml message"))
    })
    .await
}

/// `GET /saml_observee` (`Login::SamlController#observee_validation`)
pub async fn observee_validation(State(app): State<AppState>, req: Request) -> Response {
    run_web(app, req, |_ctx, parts, _params, origin| async move {
        forbid_on_files_domain(&parts.headers)?;
        // Rails' `Login::SamlController#observee_validation` invokes `redirect_to`
        // with no arguments on line 425 (self-redirect to `/saml_observee`).
        Ok(redirect::found(&format!("{origin}/saml_observee")))
    })
    .await
}

/// `GET /login/saml_idp_discovery/{id}` (`Login::SamlIdpDiscoveryController#new`)
pub async fn idp_discovery_with_id(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    run_web(app, req, move |ctx, parts, _params, origin| async move {
        forbid_on_files_domain(&parts.headers)?;
        if header_str(&parts.headers, "user-agent")
            .is_some_and(|ua| ua.contains("ms-office") || ua.contains("Microsoft Office"))
        {
            return Err(Fallback("saml_idp_discovery ms office"));
        }
        let pool = ctx.app.db.default_pool();
        let Some(pid) = crate::api::find::find_id(&id)? else {
            return super::login::not_found_page(ctx, &parts).await;
        };
        let Some(ap) = db::find_active_auth_provider_by_id(pool, ctx.domain_root_account.id, pid)
            .await
            .map_err(crate::api::raised::db_err)?
            .filter(|ap| ap.auth_type.as_deref() == Some("saml_idp_discovery"))
        else {
            return super::login::not_found_page(ctx, &parts).await;
        };
        let Some(base_url) = ap.log_in_url.as_deref().filter(|u| !u.is_empty()) else {
            return Err(Fallback::raised("URI::InvalidURIError", "bad URI(is not URI?): nil".into()));
        };
        let (entity_id, _, _) = resolve_entity_id_and_hosts(&ctx, &parts.headers, false).await?;
        let return_url = format!("{origin}/login/saml");
        let (before_frag, frag) = match base_url.split_once('#') {
            Some((b, f)) => (b, Some(f)),
            None => (base_url, None),
        };
        let (path_part, existing_q) = match before_frag.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (before_frag, None),
        };
        let mut pairs: Vec<(String, String)> = match existing_q {
            Some(q) if !q.is_empty() => form_urlencoded::parse(q.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect(),
            _ => Vec::new(),
        };
        pairs.push(("entityID".into(), entity_id));
        pairs.push(("return".into(), return_url));
        let qs: String = pairs
            .iter()
            .map(|(k, v)| format!("{}={}", cgi_escape(k), cgi_escape(v)))
            .collect::<Vec<_>>()
            .join("&");
        let target = match frag {
            Some(f) => format!("{path_part}?{qs}#{f}"),
            None => format!("{path_part}?{qs}"),
        };
        Ok(super::login_redirect::cache_buster(false, redirect::found(&target)))
    })
    .await
}
