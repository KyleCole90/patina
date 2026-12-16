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
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::auth_rows::{self as db, AuthProviderRow};
use canvas_xmlsec::metadata::choose_endpoint;
use canvas_xmlsec::{xml_attr, xml_text};

use crate::AppState;
use crate::api::{Fallback, Params};
use crate::ctx::Ctx;
use crate::redirect;
use crate::routes::auth::Outcome;
use crate::routes::auth::login::run_web;
use crate::routes::auth::saml_binding;
use crate::routes::auth::session_cookie::{SessionHash, SessionVal};

const SAML_HTTP_REDIRECT_URN: &str = "urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect";
const SAML_HTTP_POST_URN: &str = "urn:oasis:names:tc:SAML:2.0:bindings:HTTP-POST";
const SAML_PROTOCOL_URN: &str = "urn:oasis:names:tc:SAML:2.0:protocol";
const SAML_MD_URN: &str = "urn:oasis:names:tc:SAML:2.0:metadata";
const SAML_ASSERTION_URN: &str = "urn:oasis:names:tc:SAML:2.0:assertion";
const SAML_NAMEID_UNSPECIFIED: &str = "urn:oasis:names:tc:SAML:1.1:nameid-format:unspecified";

fn header_str<'a>(h: &'a HeaderMap, n: &str) -> Option<&'a str> {
    h.get(n).and_then(|v| v.to_str().ok())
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

pub(super) fn key_info_xml(pem: &str) -> String {
    let x509 = xml_text(&canvas_xmlsec::saml::strip_pem_armor(pem));
    format!(
        "      <dsig:KeyInfo>\n        <dsig:X509Data>\n          <dsig:X509Certificate>{x509}</dsig:X509Certificate>\n        </dsig:X509Data>\n      </dsig:KeyInfo>\n"
    )
}

pub(super) fn signing_descriptor(key_info: &str) -> String {
    format!("    <md:KeyDescriptor use=\"signing\">\n{key_info}    </md:KeyDescriptor>\n")
}

pub(super) fn random_saml_id() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "_{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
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

/// A response that writes no session: a new session (none came in) has
/// no id to log.
pub(super) fn unwritten_session(ctx: &Ctx) {
    if ctx.session.is_none()
        && let Some(rc) = &ctx.request_context
    {
        rc.forget_session_id();
    }
}

/// `render status:, plain:` from the action itself, which Rails answers
/// uncacheable (`no-store` and `Pragma: no-cache`).
pub(super) fn plain_no_store(ctx: &Ctx, status: StatusCode, msg: &str) -> Outcome {
    let mut res = plain_status(ctx, status, msg)?;
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    Ok(res)
}

/// `render status:, plain:` (with the CSRF cookie every Rails answer sets).
pub(super) fn plain_status(ctx: &Ctx, status: StatusCode, msg: &str) -> Outcome {
    unwritten_session(ctx);
    let mut res = (status, msg.to_string()).into_response();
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
        HeaderValue::from_str(&crate::session::csrf_set_cookie(&masked)).expect("url-encoded token"),
    );
    Ok(res)
}

// write-safety: persisting the default `saml_entity_id` is a lazy write Rails redoes identically
pub(super) async fn resolve_entity_id_and_hosts(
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

/// `GET /saml2` (`Login::SamlController#metadata`):
/// `sp_metadata_for_account(include_all_encryption_certificates: false).to_xml`
pub async fn metadata(State(app): State<AppState>, req: Request) -> Response {
    run_web(app, req, |ctx, parts, _params, _origin| async move {
        let pool = ctx.app.db.default_pool();
        let aps = db::list_active_auth_providers(pool, ctx.domain_root_account.id)
            .await
            .map_err(crate::api::raised::db_err)?;
        let saml_aps: Vec<&AuthProviderRow> = aps.iter().filter(|a| a.auth_type.as_deref() == Some("saml")).collect();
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

        let mut keys_xml = String::new();
        for (i, pem) in saml_binding::signing_certificate_files().iter().enumerate() {
            let key_info = key_info_xml(pem);
            if i == 0 {
                keys_xml.push_str(&format!(
                    "    <md:KeyDescriptor use=\"encryption\">\n{key_info}      <md:EncryptionMethod Algorithm=\"http://www.w3.org/2001/04/xmlenc#aes128-cbc\">\n        <xenc:KeySize>128</xenc:KeySize>\n      </md:EncryptionMethod>\n    </md:KeyDescriptor>\n"
                ));
            }
            keys_xml.push_str(&signing_descriptor(&key_info));
        }

        let first_host = hosts.first().map(String::as_str).unwrap_or("localhost");
        let mut acs_xml = String::new();
        for (i, h) in hosts.iter().enumerate() {
            acs_xml.push_str(&format!(
                "    <md:AssertionConsumerService Location=\"{loc}\" Binding=\"{SAML_HTTP_POST_URN}\" index=\"{i}\" isDefault=\"{def}\"/>\n",
                loc = xml_attr(&format!("{proto}://{h}/login/saml")),
                def = i == 0,
            ));
        }
        acs_xml.push_str(&attribute_consuming_services(&saml_aps));

        let (contact_name, contact_emails) = saml_binding::tech_contact();
        let mut contact_xml = format!("    <md:SurName>{}</md:SurName>\n", xml_text(&contact_name));
        for e in &contact_emails {
            contact_xml.push_str(&format!("    <md:EmailAddress>{}</md:EmailAddress>\n", xml_text(e)));
        }
        let slo = xml_attr(&format!("{proto}://{first_host}/login/saml/logout"));
        let id = random_saml_id();
        let xml = format!(
            "<?xml version=\"1.0\"?>\n\
             <md:EntityDescriptor xmlns:md=\"{SAML_MD_URN}\" xmlns:dsig=\"http://www.w3.org/2000/09/xmldsig#\" xmlns:xenc=\"http://www.w3.org/2001/04/xmlenc#\" entityID=\"{eid}\" ID=\"{id}\">\n\
             \x20 <md:SPSSODescriptor protocolSupportEnumeration=\"{SAML_PROTOCOL_URN}\"{signed_attr}>\n\
             {keys_xml}\
             \x20   <md:SingleLogoutService Location=\"{slo}\" Binding=\"{SAML_HTTP_REDIRECT_URN}\"/>\n\
             \x20   <md:SingleLogoutService Location=\"{slo}\" Binding=\"{SAML_HTTP_POST_URN}\"/>\n\
             {acs_xml}\
             \x20 </md:SPSSODescriptor>\n\
             \x20 <md:ContactPerson contactType=\"technical\">\n\
             {contact_xml}\
             \x20 </md:ContactPerson>\n\
             </md:EntityDescriptor>\n",
            eid = xml_attr(&entity_id),
        );

        let mut res = (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
            xml,
        )
            .into_response();
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        unwritten_session(&ctx);
        Ok(res)
    })
    .await
}

/// One `AttributeConsumingService` per distinct `federated_attributes`
/// (indexed by the first provider's id), each attribute requested by name.
fn attribute_consuming_services(aps: &[&AuthProviderRow]) -> String {
    let mut seen: Vec<serde_json::Value> = Vec::new();
    let mut out = String::new();
    for ap in aps {
        let settings: serde_json::Value = serde_json::from_str(&ap.settings).unwrap_or_default();
        let Some(fa) = settings.get("federated_attributes").and_then(|f| f.as_object()).filter(|o| !o.is_empty()) else {
            continue;
        };
        let fa_value = serde_json::Value::Object(fa.clone());
        if seen.contains(&fa_value) {
            continue;
        }
        seen.push(fa_value);
        out.push_str(&format!(
            "    <md:AttributeConsumingService index=\"{}\">\n      <md:ServiceName xml:lang=\"en\">Canvas</md:ServiceName>\n",
            ap.id
        ));
        for cfg in fa.values() {
            let name = cfg.get("attribute").and_then(|a| a.as_str()).unwrap_or_default();
            let x500 = canvas_xmlsec::saml::X500_OIDS.iter().find(|(oid, friendly)| *oid == name || *friendly == name);
            match x500 {
                Some((oid, friendly)) => out.push_str(&format!(
                    "      <md:RequestedAttribute Name=\"{oid}\" FriendlyName=\"{friendly}\" NameFormat=\"urn:oasis:names:tc:SAML:2.0:attrname-format:uri\"/>\n"
                )),
                None => out.push_str(&format!("      <md:RequestedAttribute Name=\"{}\"/>\n", xml_attr(name))),
            }
        }
        out.push_str("    </md:AttributeConsumingService>\n");
    }
    out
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
    // `fix_ms_office_redirects`
    if super::login_redirect::ms_office(header_str(&parts.headers, "user-agent")) {
        return Ok(super::login_redirect::ms_office_page(&ctx));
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
    // `idp_metadata.identity_providers.first.single_sign_on_services`
    let destination = match saml_binding::idp_metadata(aac) {
        Ok(Some(idp)) => choose_endpoint(&idp.sso, SAML_HTTP_REDIRECT_URN).and_then(|e| e.location.clone()),
        Ok(None) => None,
        Err(saml_binding::Failure::Raise(f)) => return Err(f),
        Err(saml_binding::Failure::Invalid(m) | saml_binding::Failure::Certificate(m)) => {
            return Err(Fallback::raised("RuntimeError", m));
        }
    };
    let signing = saml_binding::signing_key(aac)?;
    let key = &ctx.app.cookie_key;
    let now = ctx.clock.now();
    let mut sess = SessionHash::from_headers_with_expiry(key, &parts.headers, now.timestamp(), ctx.session_expire_after);
    let (entity_id, hosts, proto) = resolve_entity_id_and_hosts(&ctx, &parts.headers, true).await?;
    let first_host = hosts.first().map(String::as_str).unwrap_or("localhost");
    let acs_url = format!("{proto}://{first_host}/login/saml");
    let force_login = super::session_cookie::force_login_after_logout(&mut sess, now)
        || sess.get("parent_registration").is_some_and(|v| !matches!(v, SessionVal::Nil | SessionVal::Bool(false)))
        || params.get("force_login").is_some_and(|v| matches!(v, "1" | "true" | "on" | "yes" | "TRUE" | "True"));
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
                xml_text(ctx_ref)
            )
        })
        .unwrap_or_default();

    let xml = format!(
        "<samlp:AuthnRequest xmlns:samlp=\"{SAML_PROTOCOL_URN}\" xmlns:saml=\"{SAML_ASSERTION_URN}\" ID=\"{req_id}\" Version=\"2.0\" IssueInstant=\"{issue_instant}\"{dest} AssertionConsumerServiceURL=\"{acs}\"{force_attr} ProtocolBinding=\"{SAML_HTTP_POST_URN}\"><saml:Issuer>{eid}</saml:Issuer><samlp:NameIDPolicy Format=\"{fmt}\" AllowCreate=\"true\"/>{authn_ctx}</samlp:AuthnRequest>\n",
        dest = destination.as_deref().map(|d| format!(" Destination=\"{}\"", xml_attr(d))).unwrap_or_default(),
        acs = xml_attr(&acs_url),
        eid = xml_text(&entity_id),
        fmt = xml_attr(id_format),
    );

    let target = saml_binding::redirect_encode(
        destination.as_deref(),
        canvas_xmlsec::saml::Kind::AuthnRequest,
        &xml,
        None,
        signing.as_ref().map(|(k, a)| (k, a.as_str())),
    )?;
    debug_authn_request(&ctx, aac, &req_id, &target, &xml).await?;
    // `session.delete(:just_logged_out)` loads the session, so it is written
    let mut res = redirect::found(&target);
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now.timestamp()));
    Ok(res)
}

/// `generate_authn_request_redirect`'s debug data, when debugging.
async fn debug_authn_request(ctx: &Ctx, aac: &AuthProviderRow, req_id: &str, url: &str, xml: &str) -> Result<(), Fallback> {
    let base = crate::session_sync::global_base(ctx.app.db.default_pool()).await.map_err(crate::api::raised::db_err)?;
    let gid = base + aac.id;
    let k = |name: &str| format!("auth_provider_debugging/{gid}/{name}");
    let Ok(mut r) = super::redis_client::RedisClient::connect(ctx.app.test_mode) else { return Ok(()) };
    if r.get(&k("debugging")).ok().flatten().is_none() {
        return Ok(());
    }
    let ttl = "1800";
    let set = r.cmd(&["SET", &k("request_id"), req_id, "EX", ttl, "NX"]);
    if !matches!(set, Ok(super::redis_client::Resp::Simple(_))) {
        return Ok(());
    }
    for (name, v) in [("to_idp_url", url), ("to_idp_xml", xml), ("debugging", "Forwarding user to IdP for authentication")] {
        let _ = r.cmd(&["SET", &k(name), v, "EX", ttl]);
    }
    Ok(())
}

/// `POST /login/saml` and `POST /saml_consume` (`Login::SamlController#create`)
pub async fn create(State(app): State<AppState>, req: Request) -> Response {
    run_web(app, req, super::saml_login::create).await
}

/// `GET/POST /login/saml/logout` and `GET /saml_logout` (`Login::SamlController#destroy`)
pub async fn destroy(State(app): State<AppState>, req: Request) -> Response {
    let is_post = req.method() == axum::http::Method::POST;
    run_web(app, req, move |ctx, parts, params, origin| super::saml_slo::destroy(ctx, parts, params, origin, is_post)).await
}

/// `GET /saml_observee` (`Login::SamlController#observee_validation`)
pub async fn observee_validation(State(app): State<AppState>, req: Request) -> Response {
    run_web(app, req, |_ctx, _parts, _params, origin| async move {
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
    idp_discovery(app, req, Some(id)).await
}

pub(super) async fn idp_discovery(app: AppState, req: Request, id: Option<String>) -> Response {
    run_web(app, req, move |ctx, parts, params, origin| async move {
        // `fix_ms_office_redirects`
        if super::login_redirect::ms_office(header_str(&parts.headers, "user-agent")) {
            return Ok(super::login_redirect::ms_office_page(&ctx));
        }
        let pool = ctx.app.db.default_pool();
        let root = ctx.domain_root_account.id;
        let provider = if let Some(raw) = id.as_deref().or_else(|| params.get("id")) {
            let Some(pid) = crate::api::find::find_id(raw)? else {
                return super::login::not_found_page(ctx, &parts).await;
            };
            db::find_active_auth_provider_by_id(pool, root, pid).await
                .map_err(crate::api::raised::db_err)?
                .filter(|ap| ap.auth_type.as_deref() == Some("saml_idp_discovery"))
        } else {
            db::find_active_auth_provider_by_type(pool, root, "saml_idp_discovery").await
                .map_err(crate::api::raised::db_err)?
        };
        let Some(ap) = provider else {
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
        // The discovery redirect never saves a new session.
        super::login::forget_unsaved_session(&ctx);
        Ok(super::login_redirect::cache_buster(false, redirect::found(&target)))
    })
    .await
}
