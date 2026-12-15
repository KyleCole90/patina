//! `Login::SamlController#destroy` (an IdP's `LogoutRequest` or
//! `LogoutResponse`) and `AuthenticationProvider::SAML#user_logout_redirect`
//! (the `LogoutRequest` Canvas sends when a SAML user logs out).

use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use canvas_db::auth_rows::{self as db, AuthProviderRow};
use canvas_xmlsec::dsig::DigestAlg;
use canvas_xmlsec::keys::Certificate;
use canvas_xmlsec::metadata::{HTTP_REDIRECT, choose_endpoint};
use canvas_xmlsec::saml::Kind;
use canvas_xmlsec::slo;
use serde_json::Value;

use super::saml_binding::{self as binding, Failure, invalid};
use super::session_cookie::SessionHash;
use crate::api::{Fallback, Params};
use crate::ctx::Ctx;
use crate::routes::auth::Outcome;
use super::aac_debug::AacDebug;

const DEFLATE: &str = "urn:oasis:names:tc:SAML:2.0:bindings:URL-Encoding:DEFLATE";
const NAMEID_UNSPECIFIED: &str = "urn:oasis:names:tc:SAML:1.1:nameid-format:unspecified";
const STATUS_RESPONDER: &str = "urn:oasis:names:tc:SAML:2.0:status:Responder";

pub(super) async fn destroy(ctx: Ctx, parts: Parts, params: Params, origin: String, is_post: bool) -> Outcome {
    match run(&ctx, &parts, &params, &origin, is_post).await {
        Ok(r) => r,
        Err(f) => binding::answer(&ctx, f),
    }
}

fn nil_id() -> Failure {
    binding::no_idp("id")
}

/// The decoded message, its relay state, and the raw query a
/// redirect-bound signature covers.
struct Received {
    xml: String,
    relay_state: Option<String>,
    query: Option<(String, Vec<(String, String)>, &'static str)>,
}

fn receive(parts: &Parts, params: &Params, is_post: bool) -> Result<Received, Failure> {
    if is_post {
        let Some(b64) = params.get("SAMLRequest").or_else(|| params.get("SAMLResponse")) else {
            return Err(invalid("SAML2::MissingMessage"));
        };
        let xml = binding::post_decode(b64)?;
        return Ok(Received { xml, relay_state: params.get("RelayState").map(str::to_string), query: None });
    }
    // `HTTPRedirect.decode(request.url)`
    let Some(query) = parts.uri.query() else { return Err(invalid("SAML2::MissingMessage")) };
    let pairs = binding::decode_www_form(query);
    let assoc = |k: &str| pairs.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let (b64, param) = match (assoc("SAMLRequest"), assoc("SAMLResponse")) {
        (Some(b), _) => (b, "SAMLRequest"),
        (None, Some(b)) => (b, "SAMLResponse"),
        (None, None) => return Err(invalid("SAML2::MissingMessage")),
    };
    if assoc("SAMLEncoding").is_some_and(|e| e != DEFLATE) {
        return Err(invalid("SAML2::UnsupportedEncoding"));
    }
    let xml = binding::redirect_inflate(&b64)?;
    Ok(Received { xml, relay_state: assoc("RelayState"), query: Some((query.to_string(), pairs, param)) })
}

/// `find_raw_query_param`: the first occurrence of `param` through the next `&`.
fn raw_query_param<'q>(query: &'q str, param: &str) -> &'q str {
    let Some(start) = query.find(param) else { return "" };
    let from = (start + param.len() + 1).min(query.len());
    match query[from..].find('&') {
        Some(i) => &query[start..from + i],
        None => &query[start..],
    }
}

fn certificates(aac: &AuthProviderRow) -> Result<Vec<Certificate>, Failure> {
    binding::signing_certificates(aac)
        .iter()
        .map(|c| {
            Certificate::from_base64(c).map_err(|_| Failure::Certificate("PEM_read_bio_X509: no start line".into()))
        })
        .collect()
}

/// The redirect binding's query signature, checked with the provider's certificates.
fn check_query_signature(message_param: &str, query: &str, pairs: &[(String, String)], certs: &[Certificate]) -> Result<(), Failure> {
    let assoc = |k: &str| pairs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    let Some(signature) = assoc("Signature") else { return Err(invalid("SAML2::UnsignedMessage")) };
    let sig_alg = assoc("SigAlg");
    if !matches!(sig_alg, Some(binding::RSA_SHA1 | binding::RSA_SHA256 | "http://www.w3.org/2000/09/xmldsig#dsa-sha1")) {
        return Err(invalid("SAML2::UnsupportedSignatureAlgorithm"));
    }
    let signature = B64.decode(signature).map_err(|_| invalid("SAML2::CorruptMessage"))?;
    let mut base = raw_query_param(query, message_param).to_string();
    if assoc("RelayState").is_some() {
        base.push('&');
        base.push_str(raw_query_param(query, "RelayState"));
    }
    base.push('&');
    base.push_str(raw_query_param(query, "SigAlg"));
    let digest = if sig_alg == Some(binding::RSA_SHA256) { DigestAlg::Sha256 } else { DigestAlg::Sha1 };
    if certs.iter().any(|c| c.public_key.verify_rsa(digest, base.as_bytes(), &signature)) {
        Ok(())
    } else {
        Err(invalid("SAML2::InvalidSignature"))
    }
}

async fn run(ctx: &Ctx, parts: &Parts, params: &Params, origin: &str, is_post: bool) -> Result<Outcome, Failure> {
    let received = receive(parts, params, is_post)?;
    let msg = slo::parse(&received.xml)?;
    let issuer = msg.issuer.clone().ok_or_else(nil_id)?;
    let pool = ctx.app.db.default_pool();
    let aps = db::list_active_auth_providers(pool, ctx.domain_root_account.id).await.map_err(crate::api::raised::db_err)?;
    let Some(aac) = aps.iter().find(|a| a.idp_entity_id.as_deref() == Some(issuer.as_str())) else {
        return Ok(super::saml::plain_no_store(ctx, StatusCode::BAD_REQUEST, "Could not find SAML Entity"));
    };
    let kind = msg.kind.unwrap_or(Kind::Request);
    // only `LogoutRequest`s need a signature, and (by redirect) only when
    // the provider has certificates on file
    if kind == Kind::LogoutRequest {
        match &received.query {
            None => {
                let certs = certificates(aac)?;
                if !slo::signed(&received.xml) {
                    return Err(invalid("SAML2::UnsignedMessage"));
                }
                if !slo::validate_signature(&received.xml, &certs)?.is_empty() {
                    return Err(invalid("SAML2::InvalidSignature"));
                }
            }
            Some((query, pairs, param)) => {
                let certs = certificates(aac)?;
                if !certs.is_empty() {
                    check_query_signature(param, query, pairs, &certs)?;
                }
            }
        }
    }
    let settings = binding::settings(aac);
    if !slo::valid_schema(&received.xml) && matches!(settings.get("ignore_slo_schema_errors"), None | Some(Value::Null) | Some(Value::Bool(false))) {
        return Ok(super::saml::plain_status(ctx, StatusCode::BAD_REQUEST, "Invalid SAML message"));
    }
    let base = crate::session_sync::global_base(pool).await.map_err(crate::api::raised::db_err)?;
    let gid = base + aac.id;
    let key = &ctx.app.cookie_key;
    let now = ctx.clock.now();
    let mut sess = SessionHash::from_headers_with_expiry(key, &parts.headers, now.timestamp(), ctx.session_expire_after);
    match kind {
        Kind::LogoutResponse => {
            let mut debug = AacDebug::new(ctx.app.test_mode, gid);
            if debug.debugging() && debug.get("logout_request_id") == msg.in_response_to {
                let locale = crate::api::locale::infer(ctx, crate::api::locale::Context::None).await?;
                let text = crate::i18n::t_inferred(&locale, "Received LogoutResponse from IdP", &[]);
                debug.set("idp_logout_response_encoded", params.get("SAMLResponse").unwrap_or_default(), true);
                debug.set("idp_logout_response_xml_encrypted", &canvas_xmlsec::saml::debug_xml(&received.xml), true);
                debug.set("idp_logout_response_in_response_to", msg.in_response_to.as_deref().unwrap_or_default(), true);
                debug.set("idp_logout_response_destination", msg.destination.as_deref().unwrap_or_default(), true);
                debug.set("debugging", &text, true);
            }
            if !msg.success() {
                let locale = crate::api::locale::infer(ctx, crate::api::locale::Context::None).await?;
                let m = crate::i18n::t_inferred(&locale, "There was a failure logging out at your IdP", &[]);
                return Ok(super::oidc::flash_redirect(ctx, sess, origin, &m));
            }
            // Both Rails entry points store ActionController::Parameters
            // in parent_registration. The cookie commit raises "can't dump
            // IO" before either can redirect to the SAML flow.
            sess.delete("parent_registration");
            let url = format!("{origin}/login/saml/{}", aac.id);
            Ok(super::oidc::rails_redirect(ctx, &url, sess.to_set_cookie(key, now.timestamp())))
        }
        Kind::LogoutRequest => handle_slo_request(ctx, parts, origin, aac, gid, &msg, received.relay_state.as_deref(), &sess).await,
        other => Ok(super::saml::plain_status(ctx, StatusCode::BAD_REQUEST, &format!("Unexpected SAML message: {}", other.class_name()))),
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_slo_request(
    ctx: &Ctx,
    parts: &Parts,
    origin: &str,
    aac: &AuthProviderRow,
    gid: i64,
    msg: &slo::Message,
    relay_state: Option<&str>,
    sess: &SessionHash,
) -> Result<Outcome, Failure> {
    // `aac.debug_get(:logged_in_user_id) == @current_user.id`: a String
    // never equals an Integer, and no user raises
    if ctx.login.is_none() && AacDebug::new(ctx.app.test_mode, gid).debugging() {
        return Err(nil_id());
    }
    let idp = binding::idp_metadata(aac)?.ok_or_else(|| binding::no_idp("single_logout_services"))?;
    if idp.slo.is_empty() {
        return Ok(super::saml::plain_status(ctx, StatusCode::BAD_REQUEST, "IDP Metadata contains no destination to send a logout response"));
    }
    let (status, error_message) = match &ctx.login {
        None => (STATUS_RESPONDER, Some("No current session")),
        Some(_) => {
            let nid = msg.name_id.as_ref().ok_or_else(nil_id)?;
            let s = |k: &str| sess.get_str(k);
            let fmt = |v: Option<String>| v.unwrap_or_else(|| NAMEID_UNSPECIFIED.into());
            if Some(nid.id.clone()) != s("name_id")
                || fmt(nid.format.clone()) != fmt(s("name_identifier_format"))
                || nid.name_qualifier != s("name_qualifier")
                || nid.sp_name_qualifier != s("sp_name_qualifier")
            {
                (STATUS_RESPONDER, Some("NameID does not match current session"))
            } else {
                (canvas_xmlsec::saml::STATUS_SUCCESS, None)
            }
        }
    };
    let (entity_id, _, _) = super::saml::resolve_entity_id_and_hosts(ctx, &parts.headers, true).await?;
    let destination = choose_endpoint(&idp.slo, HTTP_REDIRECT).and_then(|e| e.effective_response_location());
    let issue_instant = ctx.clock.now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let xml = slo::logout_response_xml(
        &super::saml::random_saml_id(),
        &issue_instant,
        destination,
        msg.id.as_deref(),
        &entity_id,
        status,
        error_message,
    );
    let signing = binding::signing_key(aac)?;
    let url = binding::redirect_encode(destination, Kind::LogoutResponse, &xml, relay_state, signing.as_ref().map(|(k, a)| (k, a.as_str())))?;
    let mut cookies = Vec::new();
    if status == canvas_xmlsec::saml::STATUS_SUCCESS {
        let login = ctx.login.as_ref().map(|l| (l.user.id, l.pseudonym.as_ref().map(|p| (p.id, p.account_id))));
        // the IdP's own logout redirect is ignored: it would loop back
        let (_, set) = super::login::logout_current_user_for_idp(ctx, parts, origin, login).await?;
        cookies = set;
    }
    if cookies.is_empty() {
        super::saml::unwritten_session(ctx);
        return Ok(super::login::cache_busted_redirect(ctx, &url, None));
    }
    // the logout's cookies: a fresh session and CSRF token
    let mut res = crate::redirect::found(&url);
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
    h.insert(header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
    for c in cookies {
        h.append(header::SET_COOKIE, c);
    }
    Ok(Ok(res))
}

/// `AuthenticationProvider::SAML#user_logout_redirect`: a `LogoutRequest`
/// for the session's NameID, or `None` (`super`) when the IdP has no
/// single logout service.
pub(super) async fn user_logout_redirect(ctx: &Ctx, parts: &Parts, sess: &SessionHash, aac: &AuthProviderRow) -> Result<Option<String>, Fallback> {
    let idp = match binding::idp_metadata(aac) {
        Ok(Some(idp)) => idp,
        Ok(None) => return Err(Fallback::raised("NoMethodError", "undefined method 'single_logout_services' for nil".into())),
        Err(Failure::Raise(f)) => return Err(f),
        Err(Failure::Invalid(m) | Failure::Certificate(m)) => return Err(Fallback::raised("RuntimeError", m)),
    };
    if idp.slo.is_empty() {
        return Ok(None);
    }
    let (entity_id, _, _) = super::saml::resolve_entity_id_and_hosts(ctx, &parts.headers, true).await?;
    let s = |k: &str| sess.get_str(k);
    let name_id = slo::NameIdOut {
        id: s("name_id"),
        format: s("name_identifier_format"),
        name_qualifier: s("name_qualifier"),
        sp_name_qualifier: s("sp_name_qualifier"),
    };
    let session_index: Vec<String> = s("session_index").into_iter().collect();
    let destination = choose_endpoint(&idp.slo, HTTP_REDIRECT).and_then(|e| e.location.as_deref());
    let issue_instant = ctx.clock.now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let xml = slo::logout_request_xml(&super::saml::random_saml_id(), &issue_instant, destination, &entity_id, &name_id, &session_index);
    let signing = binding::signing_key(aac)?;
    binding::redirect_encode(destination, Kind::LogoutRequest, &xml, None, signing.as_ref().map(|(k, a)| (k, a.as_str()))).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_query_param_like_saml2() {
        let q = "SAMLRequest=abc%2B&RelayState=r&SigAlg=x&Signature=s";
        assert_eq!(raw_query_param(q, "SAMLRequest"), "SAMLRequest=abc%2B");
        assert_eq!(raw_query_param(q, "SigAlg"), "SigAlg=x");
        assert_eq!(raw_query_param("SigAlg=x", "SigAlg"), "SigAlg=x");
    }
}
