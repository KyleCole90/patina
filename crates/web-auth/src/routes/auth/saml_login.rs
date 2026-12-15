//! `Login::SamlController#create` after `parse_response`: the IdP's
//! response checked by `canvas-xmlsec` as `valid_response?` checks it, then
//! the login (`for_auth_configuration` and `successful_login`).

use axum::http::request::Parts;
use canvas_db::auth_rows::{self as db, AuthAccountRow, AuthProviderRow};
use canvas_xmlsec::saml::{self, AttrValue, Kind, Sp};
use serde_json::Value;

use super::saml_binding::{self as binding, Failure, invalid};
use super::session_cookie::{SessionHash, SessionVal};
use crate::api::{Fallback, Params};
use crate::ctx::Ctx;
use crate::routes::auth::Outcome;
use crate::routes::auth::redis_client::{RedisClient, Resp};

pub(super) async fn create(ctx: Ctx, parts: Parts, params: Params, origin: String) -> Outcome {
    match run(&ctx, &parts, &params, &origin).await {
        Ok(r) => r,
        Err(f) => binding::answer(&ctx, f),
    }
}

/// Ruby truthiness of a settings value.
fn truthy(v: Option<&Value>) -> bool {
    !matches!(v, None | Some(Value::Null) | Some(Value::Bool(false)))
}

async fn run(ctx: &Ctx, parts: &Parts, params: &Params, origin: &str) -> Result<Outcome, Failure> {
    // `parse_response`: `HTTP_POST.decode(request.request_parameters)`
    let Some(b64) = params.get("SAMLRequest").or_else(|| params.get("SAMLResponse")) else {
        return Err(invalid("SAML2::MissingMessage"));
    };
    let xml = binding::post_decode(b64)?;
    let kind = saml::message_kind(&xml)?;
    if kind != Kind::Response {
        return Err(Failure::Invalid(format!("Invalid SAML operation for this endpoint: {}", kind.class_name())));
    }
    let before = saml::response_data(&xml).ok_or_else(|| invalid("SAML2::CorruptMessage"))?;
    let pool = ctx.app.db.default_pool();
    let aps = db::list_active_auth_providers(pool, ctx.domain_root_account.id).await.map_err(crate::api::raised::db_err)?;
    let aac = aps.iter().find(|a| a.auth_type.as_deref() == Some("saml") && a.idp_entity_id == before.issuer);

    let root = db::find_account(pool, ctx.domain_root_account.id).await.map_err(crate::api::raised::db_err)?;
    let locale = crate::api::locale::infer(ctx, crate::api::locale::Context::None).await?;
    let t = |s: &str, vars: &[(&str, &str)]| crate::i18n::t_inferred(&locale, s, vars);
    let name = root.as_ref().and_then(|r| r.name.clone()).unwrap_or_default();
    let login_error = t("There was a problem logging in at %{institution}", &[("institution", &name)]);
    let key = &ctx.app.cookie_key;
    let now = ctx.clock.now();
    let mut sess = SessionHash::from_headers_with_expiry(key, &parts.headers, now.timestamp(), ctx.session_expire_after);

    let Some(aac) = aac else {
        let discovery = super::login::auth_discovery_url(root.as_ref().and_then(|r| r.settings.as_deref()))?;
        let has_own_issuer = before.response_issuer.is_some();
        let msg = if discovery.is_some_and(|d| !matches!(d, canvas_core::yaml::Value::Nil | canvas_core::yaml::Value::Bool(false))) {
            t("Canvas did not recognize your identity provider", &[])
        } else if has_own_issuer {
            t("Canvas is not configured to receive logins from %{issuer}.", &[("issuer", before.issuer.as_deref().unwrap_or_default())])
        } else {
            t("The institution you logged in from is not configured on this account.", &[])
        };
        return Ok(super::oidc::flash_redirect(ctx, sess, origin, &msg));
    };
    let settings = binding::settings(aac);
    let base = crate::session_sync::global_base(pool).await.map_err(crate::api::raised::db_err)?;
    let gid = base + aac.id;

    let mut debug = super::aac_debug::AacDebug::new(ctx.app.test_mode, gid);
    let debugging = debug.debugging() && match before.in_response_to.as_deref() {
        Some(id) => debug.get("request_id").as_deref() == Some(id),
        None => debug.set("request_id", &t("IdP Initiated", &[]), false),
    };
    // `aac.sp_metadata(request.host_with_port).valid_response?`
    let (entity_id, _, _) = super::saml::resolve_entity_id_and_hosts(ctx, &parts.headers, true).await?;
    let sp = Sp {
        entity_id,
        private_keys: binding::private_keys()?,
        encryption_certs: binding::certificate_files(true)
            .iter()
            .filter_map(|pem| canvas_xmlsec::keys::Certificate::from_pem_or_der(pem.as_bytes()).ok())
            .collect(),
    };
    let idp = binding::idp_metadata(aac)?.ok_or_else(|| binding::no_idp("signing_keys"))?.to_idp()?;
    let clock = (now.timestamp(), now.timestamp_subsec_nanos());
    let ignore_audience = truthy(settings.get("ignore_audience_condition"));
    let validated = saml::validate_response(&xml, &sp, &idp, clock, None, ignore_audience)?;
    let mut errors = validated.errors;
    let data = saml::response_data(&validated.xml).unwrap_or_default();

    if debugging {
        debug.set("debugging", &t("Received LoginResponse from IdP", &[]), true);
        debug.set("idp_response_encoded", params.get("SAMLResponse").unwrap_or_default(), true);
        debug.set("idp_response_xml_encrypted", &saml::debug_xml(&xml), true);
        debug.set("idp_response_xml_decrypted", &saml::debug_xml(&validated.xml), true);
        debug.set("idp_in_response_to", data.in_response_to.as_deref().unwrap_or_default(), true);
        debug.set("idp_login_destination", data.destination.as_deref().unwrap_or_default(), true);
        debug.set("login_to_canvas_success", "false", true);
    }
    collect_response(ctx, &settings, gid, b64, &errors);

    let attrs = data.attributes.clone().unwrap_or_default();
    let login_attribute = match aac.login_attribute.as_deref() {
        None | Some("nameid") => "NameID",
        Some("eduPersonPrincipalName_stripped") => "eduPersonPrincipalName",
        Some(a) => a,
    };
    let mut unique_id = if login_attribute == "NameID" {
        data.name_id.as_ref().map(|n| n.id.clone())
    } else {
        match attrs.iter().find(|(k, _)| k == login_attribute).map(|(_, v)| v) {
            None | Some(AttrValue::Nil) => None,
            Some(AttrValue::Str(s)) => Some(s.clone()),
            Some(_) => return Err(Fallback::after_write("saml login attribute that isn't a string").into()),
        }
    };
    let strip = aac.login_attribute.as_deref() == Some("eduPersonPrincipalName_stripped")
        || truthy(settings.get("strip_domain_from_login_attribute"));
    if strip {
        // `split("@", 2)[0]`: `"".split` is empty, so nil
        unique_id = unique_id.filter(|u| !u.is_empty()).map(|u| u.split('@').next().unwrap_or_default().to_string());
    }

    // `handle_one_time_use`
    if data.has_assertion && data.one_time_use && duplicate_response(ctx, gid, data.id.as_deref(), data.not_on_or_after, now.timestamp())? {
        errors.push("OneTimeUse condition violated".into());
    }
    if debugging {
        debug.set("is_valid_login_response", if errors.is_empty() { "true" } else { "false" }, true);
        if !errors.is_empty() {
            debug.set("login_response_validation_error", &errors.join("\n"), true);
        }
    }
    if !errors.is_empty() {
        tracing::error!(errors = errors.join("\n"), "Failed to verify SAML signature");
        return Ok(super::oidc::flash_redirect(ctx, sess, origin, &login_error));
    }

    persist_certificates(ctx, aac, &settings, &data).await?;
    // Neither Rails parent registration endpoint can persist its
    // ActionController::Parameters in the session (see otp_extra).
    sess.reset_saving_keys(super::oidc::LOGIN_SAVED_SESSION_KEYS);
    let found = match unique_id.as_deref() {
        Some(id) => federate(ctx, parts, aac, &settings, id, &attrs).await?,
        None => None,
    };
    let Some((ps, user)) = found else {
        if debugging {
            let message = format!("Received SAML login request for unknown user: {}", unique_id.as_deref().unwrap_or_default());
            debug.set("canvas_login_fail_message", &message, true);
        }
        let msg = t("Canvas doesn't have an account for user: %{user}", &[("user", unique_id.as_deref().unwrap_or_default())]);
        return Ok(super::oidc_login::unknown_user_url(ctx, sess, origin, root.as_ref(), &msg));
    };
    Ok(log_in(ctx, parts, origin, sess, root.as_ref(), aac, ps, &user, unique_id.as_deref(), &data, params.get("RelayState"), debugging.then_some(debug)).await)
}

fn attribute(v: &AttrValue) -> Value {
    match v {
        AttrValue::Str(s) | AttrValue::Date(s) => Value::String(s.clone()),
        AttrValue::Bool(v) => Value::Bool(*v),
        AttrValue::Time(t) => Value::String(saml::time_to_s(*t)),
        AttrValue::List(items) => Value::Array(items.iter().map(attribute).collect()),
        AttrValue::Nil => Value::Null,
    }
}

async fn federate(
    ctx: &Ctx,
    parts: &Parts,
    aac: &AuthProviderRow,
    settings: &Value,
    id: &str,
    attrs: &[(String, AttrValue)],
) -> Result<Option<(db::AuthPseudonymRow, db::AuthUserRow)>, Fallback> {
    let pool = ctx.app.db.default_pool();
    let ps = match super::crypto::normalize_unique_id(id) {
        Ok(n) => canvas_db::auth_login_rows::find_provider_login(pool, ctx.domain_root_account.id, aac.id, true, &n, true)
            .await.map_err(Fallback::after_write)?,
        Err(_) => None,
    };
    let claims = attrs.iter().map(|(k, v)| (k.clone(), attribute(v))).collect();
    let result = match ps {
        Some(p) if p.workflow_state == "suspended" => return Ok(None),
        Some(p) => super::federated::apply(ctx, settings, true, &p, &claims).await?.map(|()| p),
        None if aac.jit_provisioning => super::federated::provision(ctx, parts, aac, settings, true, id, &claims).await?,
        None => return Ok(None),
    };
    let ps = result.map_err(|e| crate::after_write::page_exception(e, Default::default()))?;
    let user = db::find_user(pool, ps.user_id).await.map_err(Fallback::after_write)?.filter(|u| u.workflow_state != "deleted");
    Ok(user.map(|u| (ps, u)))
}

/// Only a validated response can add a certificate, and only for a
/// fingerprint already configured on this synthetic metadata provider.
async fn persist_certificates(
    ctx: &Ctx,
    aac: &AuthProviderRow,
    settings: &Value,
    data: &saml::ResponseData,
) -> Result<(), Failure> {
    use canvas_xmlsec::keys::{Certificate, format_fingerprint};

    let Some(raw) = aac.certificate_fingerprint.as_deref().filter(|v| !v.trim().is_empty()) else { return Ok(()) };
    if settings.get("metadata_source").and_then(Value::as_str) != Some("generated") {
        return Ok(());
    }
    let pool = ctx.app.db.default_pool();
    let site_admin = crate::site_admin::id(ctx).await.map_err(Fallback::after_write)?;
    let env = canvas_flags::Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let target = canvas_flags::Target::account(&env, site_admin).await.map_err(Fallback::after_write)?;
    if !env.feature_enabled(&target, "record_saml_certificates").await.map_err(Fallback::after_write)? {
        return Ok(());
    }
    // saml2 3.3.1 Signable#signing_key calls signature.at_xpath on
    // every response and assertion, including unsigned ones.
    if data.missing_signature {
        return Err(Fallback::raised("NoMethodError", "undefined method 'at_xpath' for nil".into()).into());
    }
    if data.signing_certs.is_empty() {
        return Ok(());
    }
    let allowed: Vec<_> = raw.split_whitespace().map(format_fingerprint).collect();
    let mut certs = Vec::new();
    let mut fingerprints = Vec::new();
    let fingerprint = |s: &str| Certificate::from_base64(s).map(|c| c.fingerprint())
        .map_err(|_| Failure::Certificate("PEM_read_bio_X509: no start line".into()));
    for cert in binding::signing_certificates(aac) {
        let fp = fingerprint(&cert)?;
        if allowed.contains(&fp) {
            fingerprints.push(fp);
            certs.push(cert);
        }
    }
    let old_len = certs.len();
    for cert in &data.signing_certs {
        let fp = fingerprint(cert)?;
        if allowed.contains(&fp) && !fingerprints.contains(&fp) {
            fingerprints.push(fp);
            certs.push(cert.clone());
        }
    }
    if old_len != certs.len() {
        let mut saved = settings.clone();
        saved["metadata"] = Value::String(super::providers::build_synthetic_saml_metadata(aac, &certs));
        saved["signing_certificates"] = serde_json::json!(certs);
        db::update_auth_provider_settings(pool, aac.id, &saved.to_string(), ctx.clock.now().naive_utc())
            .await.map_err(Fallback::after_write)?;
    }
    Ok(())
}

/// `aac.collect_response`: an `XADD` of the raw response and its errors.
fn collect_response(ctx: &Ctx, settings: &Value, gid: i64, raw: &str, errors: &[String]) {
    let Some(v) = settings.get("collect_responses").filter(|v| truthy(Some(v))) else { return };
    let maxlen = v.as_i64().filter(|n| *n > 0).unwrap_or(10).to_string();
    let key = format!("saml:collected_responses:{gid}");
    let errors = errors.join("\n");
    if let Ok(mut r) = RedisClient::connect(ctx.app.test_mode) {
        let _ = r.cmd(&["XADD", &key, "MAXLEN", &maxlen, "*", "xml", raw, "errors", &errors]);
    }
}

/// `duplicate_response?`: `SET key true NX EXAT` fails for a replay.
fn duplicate_response(ctx: &Ctx, gid: i64, id: Option<&str>, not_on_or_after: Option<saml::Time>, now: i64) -> Result<bool, Failure> {
    let Some(id) = id else {
        return Err(Fallback::after_write("saml one-time-use response without an ID").into());
    };
    let key = format!("saml_one_time_use_{gid}_{}", crate::routes::migrations::md5_hex(id.as_bytes()));
    let exat = (not_on_or_after.map_or(now, |t| t.0) + 300).to_string();
    let Ok(mut r) = RedisClient::connect(ctx.app.test_mode) else { return Ok(false) };
    match r.cmd(&["SET", &key, "true", "NX", "EXAT", &exat]) {
        Ok(Resp::Bulk(None)) => Ok(true),
        _ => Ok(false),
    }
}

/// `PseudonymSession.create!`, the SAML session keys, and `successful_login`.
#[allow(clippy::too_many_arguments)]
async fn log_in(
    ctx: &Ctx,
    parts: &Parts,
    origin: &str,
    mut sess: SessionHash,
    root: Option<&AuthAccountRow>,
    aac: &AuthProviderRow,
    ps: db::AuthPseudonymRow,
    user: &db::AuthUserRow,
    unique_id: Option<&str>,
    data: &saml::ResponseData,
    relay_state: Option<&str>,
    mut debug: Option<super::aac_debug::AacDebug>,
) -> Outcome {
    super::oidc_login::start_session(ctx, parts, &mut sess, ps.clone(), user).await?;
    if let Some(debug) = &mut debug {
        debug.set("login_to_canvas_success", "true", true);
        debug.set("logged_in_user_id", &user.id.to_string(), true);
    }
    let opt = |v: Option<&str>| v.map_or(SessionVal::Nil, SessionVal::str_utf8);
    let nid = data.name_id.as_ref();
    sess.set("saml_unique_id", opt(unique_id));
    sess.set("name_id", opt(nid.map(|n| n.id.as_str())));
    sess.set("name_identifier_format", opt(nid.and_then(|n| n.format.as_deref())));
    sess.set("name_qualifier", opt(nid.and_then(|n| n.name_qualifier.as_deref())));
    sess.set("sp_name_qualifier", opt(nid.and_then(|n| n.sp_name_qualifier.as_deref())));
    sess.set("session_index", opt(data.session_index.as_deref()));
    sess.set_i64("login_aac", aac.id);
    let base = crate::session_sync::global_base(ctx.app.db.default_pool()).await.map_err(Fallback::after_write)?;
    super::oidc::set_return_to(ctx, parts, &mut sess, Some((base + ps.id, base + user.id)), relay_state)
        .await.map_err(Fallback::after_write)?;
    // `pseudonym.infer_auth_provider(aac)` saves only an unchanged
    // pseudonym, and the login just changed it: nothing is written
    super::login_success::successful_login(super::login_success::Success {
        ctx,
        parts,
        origin,
        is_json: false,
        sess,
        user,
        pseudonym_id: ps.id,
        pseudonym_account_id: ps.account_id,
        login_aac_id: aac.id,
        root_row: root,
        otp_passed: false,
        cookies: Vec::new(),
        json_pseudonym: Value::Null,
    })
    .await
}
