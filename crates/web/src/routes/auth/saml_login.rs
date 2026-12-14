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

    // what the port can't answer goes to Rails before the first write
    unported(ctx, aac, &settings, &sess, gid).await?;
    let host = super::oidc::host_with_port(parts).1;
    let return_to_ok = {
        let mut scratch = SessionHash::default();
        let default_host = crate::routes::modules::default_host(ctx);
        let scheme = super::oidc::host_with_port(parts).0;
        super::oidc::set_return_to_from_provider(&mut scratch, &scheme, &host, default_host.as_deref(), params.get("RelayState")).is_some()
    };
    if !return_to_ok {
        return Err(Fallback("saml RelayState for a trusted domain").into());
    }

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
    if !errors.is_empty() {
        tracing::error!(errors = errors.join("\n"), "Failed to verify SAML signature");
        return Ok(super::oidc::flash_redirect(ctx, sess, origin, &login_error));
    }

    sess.reset_saving_keys(super::oidc::LOGIN_SAVED_SESSION_KEYS);
    let found = match unique_id.as_deref() {
        Some(u) => super::oidc_login::find_login(pool, ctx.domain_root_account.id, aac.id, true, u).await?,
        None => None,
    };
    let Some((ps, user)) = found else {
        let msg = t("Canvas doesn't have an account for user: %{user}", &[("user", unique_id.as_deref().unwrap_or_default())]);
        return Ok(super::oidc_login::unknown_user_url(ctx, sess, origin, root.as_ref(), &msg));
    };
    Ok(log_in(ctx, parts, origin, sess, root.as_ref(), aac, ps, &user, unique_id.as_deref(), &data, params.get("RelayState")).await)
}

/// The Rails answers this port leaves to Rails, decided before any write.
async fn unported(ctx: &Ctx, aac: &AuthProviderRow, settings: &Value, sess: &SessionHash, gid: i64) -> Result<(), Failure> {
    let debugging = RedisClient::connect(ctx.app.test_mode)
        .ok()
        .and_then(|mut r| r.get(&format!("auth_provider_debugging/{gid}/debugging")).ok().flatten())
        .is_some();
    if debugging {
        // the debug data holds Nokogiri's re-serialized response
        return Err(Fallback("saml create while debugging").into());
    }
    if aac.jit_provisioning || settings.get("federated_attributes").is_some_and(|f| f.as_object().is_none_or(|o| !o.is_empty())) {
        return Err(Fallback("saml jit provisioning or federated attributes").into());
    }
    if sess.get("parent_registration").is_some_and(|v| !matches!(v, SessionVal::Nil)) {
        return Err(Fallback("saml parent registration").into());
    }
    // `persist_saml_signing_certificates` regenerates the synthetic metadata
    let synthetic = settings.get("metadata_source").and_then(Value::as_str) == Some("generated");
    if synthetic && aac.certificate_fingerprint.as_deref().is_some_and(|f| !f.trim().is_empty()) {
        let pool = ctx.app.db.default_pool();
        let site_admin = crate::site_admin::id(ctx).await?;
        let env = canvas_flags::Env {
            pool,
            registry: &ctx.app.flags,
            site_admin_id: Some(site_admin),
            domain_root_account_id: Some(ctx.domain_root_account.id),
            local: ctx.app.test_mode,
        };
        let target = canvas_flags::Target::account(&env, site_admin).await.map_err(Fallback::from)?;
        if env.feature_enabled(&target, "record_saml_certificates").await.map_err(Fallback::from)? {
            return Err(Fallback("saml record_saml_certificates").into());
        }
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
) -> Outcome {
    super::oidc_login::start_session(ctx, parts, &mut sess, ps.clone(), user).await?;
    let opt = |v: Option<&str>| v.map_or(SessionVal::Nil, SessionVal::str_utf8);
    let nid = data.name_id.as_ref();
    sess.set("saml_unique_id", opt(unique_id));
    sess.set("name_id", opt(nid.map(|n| n.id.as_str())));
    sess.set("name_identifier_format", opt(nid.and_then(|n| n.format.as_deref())));
    sess.set("name_qualifier", opt(nid.and_then(|n| n.name_qualifier.as_deref())));
    sess.set("sp_name_qualifier", opt(nid.and_then(|n| n.sp_name_qualifier.as_deref())));
    sess.set("session_index", opt(data.session_index.as_deref()));
    sess.set_i64("login_aac", aac.id);
    let (scheme, host) = super::oidc::host_with_port(parts);
    let default_host = crate::routes::modules::default_host(ctx);
    // checked before the writes: a URL for this host, a path, or nothing
    let _ = super::oidc::set_return_to_from_provider(&mut sess, &scheme, &host, default_host.as_deref(), relay_state);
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
