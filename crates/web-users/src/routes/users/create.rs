//! `users#create` (`UsersController#create_user`) for the web form
//! (`POST /users`, `POST /accounts/:id/users`) and the API
//! (`POST /api/v1/accounts/:id/users`).
//!
//! Ported: self-registration (teacher, student with a join code, parent with
//! a pairing code), admin creation, Rails-style validation errors, the login
//! a self-registration starts, notifications, and destination session tokens.

use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use canvas_core::yaml::{self, Time as YamlTime, Value as Yaml};
use canvas_db::users_rows as cdb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, UserId};
use chrono::{Datelike, NaiveDateTime, Timelike};
use indexmap::IndexMap;
use serde_json::{Map, Value, json};

use super::model_json;
use super::{Outcome, Perm};
use crate::api::{ApiError, Call, Fallback, Param};
use crate::routes::auth::crypto::{canvas_slug, friendly_token, random_hex, scrypt_encrypt};
use crate::routes::auth::session_cookie::SessionHash;

/// One `ActiveModel::Errors` entry as `Api::Errors::Reporter` renders it.
/// Account#self_registration_allowed_for? uses the canvas provider's
/// JIT setting and its registration filter on both the form and POST.
pub(super) fn self_registration_allowed(provider: &Option<(bool, Option<String>)>, kind: Option<&str>) -> bool {
    matches!(provider, Some((true, filter)) if filter.as_deref() == Some("all") || filter.as_deref() == kind)
}

fn err(attr: &str, ty: &str, message: &str) -> Value {
    json!({ "attribute": attr, "message": message, "type": ty })
}

fn text<'a>(m: Option<&'a IndexMap<String, Param>>, k: &str) -> Option<&'a str> {
    m.and_then(|m| m.get(k)).and_then(Param::text)
}

fn map(p: Option<&Param>) -> Option<&IndexMap<String, Param>> {
    match p {
        Some(Param::Hash(m)) => Some(m),
        _ => None,
    }
}

/// `Canvas::Plugin.value_to_boolean`.
fn truthy(v: Option<&str>) -> bool {
    matches!(v.map(str::trim), Some("1" | "true" | "yes" | "on" | "t" | "y"))
}

pub(super) fn yaml_time(t: NaiveDateTime) -> YamlTime {
    YamlTime {
        year: t.year(),
        month: t.month() as u8,
        day: t.day() as u8,
        hour: t.hour() as u8,
        min: t.minute() as u8,
        sec: t.second() as u8,
        nsec: t.nanosecond(),
        utc: true,
        utc_offset: 0,
    }
}

pub(super) struct Target {
    pub(super) account_raw: Option<String>,
    pub(super) is_api: bool,
    pub(super) peer: Option<std::net::IpAddr>,
}

pub(super) async fn create(call: Call, headers: HeaderMap, target: Target) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    // `after_action :cache_buster`, on the action's own renders
    let xhr = headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().contains("xmlhttprequest"));
    let cache_buster = |res: Response| crate::routes::auth::login_redirect::cache_buster(xhr || target.is_api, res);
    // `render json:` prints the models in the request's `Time.zone`
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let now = call.ctx.clock.now_naive();
    // `require_self_registration`: the context's root account
    let root_id = match target.account_raw.as_deref() {
        None => call.ctx.domain_root_account.id,
        Some(raw) => {
            let raw = raw.trim_end_matches(".json");
            let aid = if raw == "self" { call.ctx.domain_root_account.id } else { super::api_find_account(&call.ctx, raw).await? };
            match canvas_db::users_rows::account_root_and_settings(pool, aid).await? {
                Some((r, _)) => r,
                None => return Ok(call.error(ApiError::NotFound)),
            }
        }
    };
    // `@context` for the error report's `meta_headers`
    crate::after_write::note_context("Account", root_id);
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let domain_id = call.ctx.domain_root_account.id;
    let root = canvas_db::accounts_rows::find_account(pool, root_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let root_settings = if domain_id == root_id {
        Settings::parse(root.settings.as_deref())
    } else {
        let domain = canvas_db::accounts_rows::find_account(pool, domain_id).await?.ok_or(Fallback::NOT_FOUND)?;
        Settings::parse(domain.settings.as_deref())
    };
    let params = &call.params;
    let user_p = map(params.value("user"));
    let ps_p = map(params.value("pseudonym"));
    let cc_p = map(params.value("communication_channel"));
    let init_type = text(user_p, "initial_enrollment_type");

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let site_admin = site_admin_id;
    let (manage_user_logins, manage_sis, can_manage_students) = match me {
        Some(uid) => {
            let mut accounts = vec![AccountId(root_id)];
            accounts.extend(site_admin.map(AccountId));
            let scope = GroupScope { users: vec![UserId(uid)], accounts, ..GroupScope::default() };
            let mut perm = Perm::load(&call, &scope).await?;
            perm.ask(|p| {
                let a = p.account(AccountId(root_id));
                let sa_students = site_admin.is_some_and(|s| p.grants(p.account(AccountId(s)), Some(UserId(uid)), "manage_students"));
                (
                    p.grants(a, Some(UserId(uid)), "manage_user_logins"),
                    p.grants(a, Some(UserId(uid)), "manage_sis"),
                    sa_students || p.grants(a, Some(UserId(uid)), "manage_students"),
                )
            })
            .await?
        }
        None => (false, false, false),
    };
    let self_reg = canvas_db::users_rows::canvas_auth_provider_self_registration(pool, root_id).await?;
    let self_registration_on = if domain_id == root_id {
        matches!(self_reg, Some((true, _)))
    } else {
        matches!(cdb::canvas_auth_provider_self_registration(pool, domain_id).await?, Some((true, _)))
    };
    let self_reg_allowed = self_registration_allowed(&self_reg, init_type);
    if !manage_user_logins && !self_reg_allowed {
        // `require_self_registration`: `flash[:error]`, then the JSON 403
        let locale = crate::api::locale::infer(&call.ctx, crate::api::locale::Context::Account(root_id)).await?;
        let msg = crate::i18n::t(&locale, "users.no_self_registration", "Self registration has not been enabled for this account", &[]);
        let res = call.error(ApiError::Json(StatusCode::FORBIDDEN, json!({})));
        // `require_self_registration` halts the chain
        let mut res = crate::routes::auth::session_cookie::with_flash(&call.ctx, res, "error", &msg);
        res.extensions_mut().insert(crate::session_sync::Filters::Halted);
        return Ok(res);
    }

    // `create_user`: strong params drops non-scalar unique_id
    let unique_id: Option<String> = ps_p
        .and_then(|m| m.get("unique_id"))
        .and_then(Param::text)
        .map(|s| s.trim().to_string());
    let (sis_user_id, integration_id) = if manage_sis {
        (
            text(ps_p, "sis_user_id").filter(|s| !s.trim().is_empty()).map(str::to_string),
            text(ps_p, "integration_id").filter(|s| !s.trim().is_empty()).map(str::to_string),
        )
    } else {
        (None, None)
    };
    let reactivation = if let Some(sis) = sis_user_id.as_deref().filter(|_| params.boolean("enable_sis_reactivation")) {
        cdb::deleted_sis_login(pool, root_id, sis).await?.map(|(user_id, login_id, token)| {
            // The reactivation branch checks Ruby truthiness before the
            // regular skip_registration and skip_confirmation coercions.
            let present = |v: Option<&Param>| !matches!(v, None | Some(Param::Null | Param::Bool(false)));
            let relink = present(user_p.and_then(|m| m.get("skip_registration")))
                && present(cc_p.and_then(|m| m.get("skip_confirmation")));
            (cdb::SisReactivation { user_id, login_id, account_id: root_id, sis, relink }, token)
        })
    } else {
        None
    };
    let normalized = unique_id.as_deref().map(|id| {
        crate::routes::auth::crypto::normalize_unique_id_ascii(id).unwrap_or_else(|| id.to_lowercase())
    }).unwrap_or_default();
    let (reactivate, incomplete) = match reactivation {
        Some((w, token)) => (Some(w), Some((w.user_id, w.login_id, token))),
        None => (None, cdb::incomplete_registration(pool, root_id, &normalized).await?),
    };
    let existing = incomplete.as_ref().map(|(user, login, _)| (*user, *login));
    let previous = match existing {
        Some((user, _)) => cdb::find_user(pool, user).await?,
        None => None,
    };

    let use_pairing_code = init_type == Some("observer") && self_registration_on;
    let force_validations = truthy(params.get("force_validations"));
    let self_enrollment = params.get("self_enrollment").is_some_and(|s| !s.trim().is_empty());
    let allow_non_email =
        (!force_validations && manage_user_logins) || (self_enrollment && params.get("pseudonym_type") == Some("username"));
    let require_password = self_enrollment && allow_non_email;
    let allow_password = require_password || manage_user_logins || use_pairing_code;
    let send_confirmation = truthy(text(ps_p, "send_confirmation"));
    let force_self_registration = truthy(text(ps_p, "force_self_registration"));
    let is_self_registration = force_self_registration || !manage_user_logins;
    // `@context.authentication_providers.active.find(...)`
    let provider_id = match text(ps_p, "authentication_provider_id") {
        None => None,
        Some(key) => match cdb::active_auth_providers(pool, root_id, key).await?.as_slice() {
            [] => return Ok(call.error(ApiError::NotFound)),
            // AuthenticationProvider.find(auth_type) uses first!.
            [one, ..] => Some(*one),
        },
    };

    let mut includes: Vec<&str> = vec!["locale", "uuid"];
    let mut skip_confirmation = false;
    let (cc_type, cc_addr) = if let Some(cm) = cc_p {
        let ty = text(Some(cm), "type").unwrap_or("email").to_lowercase();
        let addr = text(Some(cm), "address").map(str::to_string).or(unique_id.clone());
        let addr = match addr {
            Some(a) if a.trim().is_empty() => None,
            Some(a) if ty != "email" => Some(a),
            Some(a) if super::email_address_valid(&a) => Some(a),
            _ => None,
        };
        if can_manage_students || use_pairing_code {
            skip_confirmation = truthy(text(Some(cm), "skip_confirmation"));
        }
        if can_manage_students && ty == "email" && truthy(text(Some(cm), "confirmation_url")) {
            includes.push("confirmation_url");
        }
        // No confirmation redirect trust policies are installed in
        // Canvas. CommunicationChannel#assert_path_type runs on save.
        let ty = match ty.as_str() {
            "email" | "sms" | "personal_email" | "slack" | "twitter" | "push" => ty,
            _ => "email".into(),
        };
        (ty, addr)
    } else {
        let addr = text(ps_p, "path").map(str::to_string).or(unique_id.clone());
        let addr = match addr {
            Some(a) if super::email_address_valid(&a) => Some(a),
            _ => None,
        };
        ("email".to_string(), addr)
    };

    // user params
    let scalar = |key: &str| {
        user_p.and_then(|m| m.get(key)).filter(|v| !matches!(v, Param::Hash(_) | Param::List(_)))
    };
    if scalar("bio").is_some() {
        return Err(super::unknown_user_attribute("bio"));
    }
    let show_user_services = scalar("show_user_services").map_or(existing.is_none().then_some(true), Param::ar_bool);
    let subscribe_to_emails = scalar("subscribe_to_emails").and_then(Param::ar_bool);
    let clear_avatar = scalar("avatar_image").is_some();
    let time_zone = match text(user_p, "time_zone").filter(|z| !z.is_empty()) {
        None => None,
        Some(z) => {
            crate::time_parse::tzinfo_name(z)?;
            Some(z.to_string())
        }
    };
    let locale = text(user_p, "locale").filter(|l| !l.is_empty()).map(str::to_string);
    let mut name = text(user_p, "name").map(str::to_string).or_else(|| previous.as_ref()?.name.clone());
    let short_name = text(user_p, "short_name").filter(|s| !s.is_empty()).map(str::to_string);
    let sortable_param = text(user_p, "sortable_name").filter(|s| !s.is_empty()).map(str::to_string);
    let self_enrollment_code = if self_enrollment { text(user_p, "self_enrollment_code").map(|c| c.trim().to_string()) } else { None };
    let terms_param = user_p.and_then(|m| m.get("terms_of_use")).map(|p| p.text().unwrap_or(""));
    let accepted_terms = truthy(terms_param);
    if terms_param.is_some() {
        includes.push("terms_of_use");
    }
    if name.is_none() {
        name = unique_id.clone();
    }
    let skip_registration = manage_user_logins && truthy(text(user_p, "skip_registration"));
    let mut workflow_state = if reactivate.is_some() || require_password || skip_registration { "registered" } else { "pre_registered" };
    let validate_user = force_validations || !manage_user_logins;

    // validations, in `ActiveModel::Errors` order
    let mut user_errors: Map<String, Value> = Map::new();
    let mut ps_errors: Map<String, Value> = Map::new();
    let mut pairing_errors: Map<String, Value> = Map::new();
    let mut self_enroll_course: Option<i64> = None;
    if validate_user {
        if name.as_deref().is_none_or(str::is_empty) {
            user_errors.insert("name".into(), json!([err("name", "blank", "can't be blank")]));
        }
        let terms_required = {
            let global_req = canvas_db::settings::get(pool, "terms_required").await?.is_none_or(|v| v == "true");
            let acct_req = root_settings.get("account_terms_required").is_none() || root_settings.truthy("account_terms_required");
            let (ty, passive) = canvas_db::auth_rows::ensure_terms_of_service(pool, domain_id, !(global_req && acct_req), now).await?;
            !(ty == "no_terms" || passive)
        };
        if terms_required && !accepted_terms {
            user_errors.insert("terms_of_use".into(), json!([err("terms_of_use", "accepted", "must be accepted")]));
        }
        if self_enrollment {
            match self_enrollment_code.as_deref().filter(|c| !c.is_empty()) {
                None => {
                    user_errors.insert("self_enrollment_code".into(), json!([err("self_enrollment_code", "blank", "blank")]));
                }
                Some(code) => match cdb::self_enrollment_course(pool, domain_id, code, now).await? {
                    Some(c) if self_enrollment_enabled(&c) => {
                        let mut errors = Vec::new();
                        if let Some(limit) = c.self_enrollment_limit
                            && canvas_db::enrollments_store::count_self_enrolled_students(pool, c.id).await? >= i64::from(limit)
                        {
                            errors.push(err("self_enrollment_code", "full", "full"));
                        }
                        if c.concluded {
                            errors.push(err("self_enrollment_code", "concluded", "concluded"));
                        }
                        if !errors.is_empty() {
                            user_errors.insert("self_enrollment_code".into(), Value::Array(errors));
                        }
                        self_enroll_course = Some(c.id);
                    }
                    _ => {
                        user_errors.insert("self_enrollment_code".into(), json!([err("self_enrollment_code", "invalid", "invalid")]));
                    }
                },
            }
        }
    }
    let mut observee: Option<(i64, i64)> = None;
    if init_type == Some("observer") {
        let code = map(params.value("pairing_code")).and_then(|m| text(Some(m), "code"));
        match code {
            Some(c) => match cdb::active_pairing_code(pool, c, now).await? {
                Some(found) => observee = Some(found),
                None => {
                    pairing_errors.insert("code".into(), json!([err("code", "invalid", "invalid")]));
                }
            },
            None => {
                pairing_errors.insert("code".into(), json!([err("code", "invalid", "invalid")]));
            }
        }
    }
    // `validate_recaptcha` asks Google even when a valid pairing code then
    // clears its errors. Token-authenticated requests skip it.
    let token_auth = call.ctx.login.as_ref().is_some_and(|l| matches!(l.source, crate::Source::Token(_)));
    let mut recaptcha_errors = None;
    if validate_user && !token_auth {
        let captcha = super::recaptcha::load(&call.ctx, root_id).await?;
        if captcha.enabled {
            // `request.host`
            let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
            let host = host.parse::<axum::http::uri::Authority>().map(|a| a.host().to_string()).unwrap_or_default();
            match captcha.verify(&call.ctx, &host, params.get("g-recaptcha-response")).await? {
                Ok(errors) => recaptcha_errors = errors.filter(|_| observee.is_none()),
                Err(raised) => {
                    let Some(w) = reactivate else { return Err(Fallback::raised(raised.class, raised.message)) };
                    // `perform_sis_reactivation` saved first
                    let gained = cdb::reactivate_sis_login(pool, w, now).await.map_err(Fallback::after_write)?;
                    super::sync_new_roots(&call, w.user_id, gained).await?;
                    return Err(Fallback::after_write(raised));
                }
            }
        }
    }
    // `@recaptcha_errors.nil? && @user.valid? && ...` stops before validating
    if let Some(recaptcha) = recaptcha_errors {
        if let Some(w) = reactivate {
            let gained = cdb::reactivate_sis_login(pool, w, now).await?;
            super::sync_new_roots(&call, w.user_id, gained).await?;
        }
        return Ok(cache_buster(validation_failed(&call, json!({
            "user": {},
            "pseudonym": {},
            "observee": {},
            "pairing_code": pairing_errors,
            "recaptcha": recaptcha,
        }))));
    }

    // pseudonym: strong params drops non-scalar password
    let password: Option<String> = if allow_password {
        ps_p.and_then(|m| m.get("password")).and_then(Param::text).map(str::to_string)
    } else {
        None
    };
    let confirmation: Option<String> = if !allow_password {
        None
    } else if target.is_api {
        password.clone()
    } else {
        text(ps_p, "password_confirmation").map(str::to_string)
    };
    if existing.is_none() && password.is_some() && workflow_state == "pre_registered" {
        workflow_state = "registered";
    }
    let email_pseudonyms = !allow_non_email;
    let mut aborted = false;
    match unique_id.as_deref() {
        None => {}
        Some(u) => {
            if email_pseudonyms && (u.is_empty() || !super::email_address_valid(u)) {
                ps_errors.insert("unique_id".into(), json!([err("unique_id", "not_email", "not_email")]));
                aborted = true;
            } else if match (existing, provider_id) {
                (Some((_, login)), _) => canvas_db::auth_rows::exists_pseudonym_unique_id(
                    pool, root_id, &normalized, provider_id, true, Some(login),
                ).await?,
                (None, None) => cdb::unique_id_taken(pool, root_id, u).await?,
                (None, Some(p)) => cdb::unique_id_taken_for_provider(pool, root_id, u, p).await?,
            } {
                ps_errors.insert(
                    "unique_id".into(),
                    json!([err("unique_id", "taken", "ID already in use for this account and authentication provider")]),
                );
                aborted = true;
            } else if let Some(sis) = sis_user_id.as_deref() {
                if canvas_db::auth_rows::exists_pseudonym_sis_user_id(pool, root_id, sis, existing.map(|p| p.1)).await? {
                    ps_errors.insert("sis_user_id".into(), json!([err("sis_user_id", "taken", &format!("SIS ID \"{sis}\" is already in use"))]));
                    aborted = true;
                }
            }
            if !aborted && let Some(id) = integration_id.as_deref()
                && canvas_db::auth_rows::exists_pseudonym_integration_id(pool, root_id, id, existing.map(|p| p.1)).await?
            {
                ps_errors.insert("integration_id".into(), json!([err("integration_id", "taken", &format!("Integration ID \"{id}\" is already in use"))]));
                aborted = true;
            }
        }
    }
    if !aborted {
        let uid = unique_id.as_deref().unwrap_or("");
        let printable = !uid.is_empty() && uid.chars().all(|c| !c.is_control());
        let mut uid_errs = Vec::new();
        if !printable {
            uid_errs.push(err("unique_id", "invalid", "is invalid"));
        }
        if uid.is_empty() {
            uid_errs.push(err("unique_id", "too_short", "is too short (minimum is 1 character)"));
        } else if uid.chars().count() > 100 {
            uid_errs.push(err("unique_id", "too_long", "is too long (maximum is 100 characters)"));
        }
        if !uid_errs.is_empty() {
            ps_errors.insert("unique_id".into(), Value::Array(uid_errs));
        }
        if integration_id.as_deref().is_some_and(|s| s.chars().count() > 255) {
            ps_errors.insert("integration_id".into(), json!([err("integration_id", "too_long", "is too long (maximum is 255 characters)")]));
        }
        if password.is_some() || require_password {
            let pw = password.as_deref().unwrap_or_default();
            let mut pc_errs = Vec::new();
            if let Some(conf) = confirmation.as_deref() {
                if conf != pw {
                    pc_errs.push(err("password_confirmation", "confirmation", "doesn't match Password"));
                }
                if conf.trim().is_empty() {
                    pc_errs.push(err("password_confirmation", "blank", "can't be blank"));
                }
            } else {
                pc_errs.push(err("password_confirmation", "blank", "can't be blank"));
            }
            if !pc_errs.is_empty() {
                ps_errors.insert("password_confirmation".into(), Value::Array(pc_errs));
            }
            let account = canvas_db::auth_rows::find_account(pool, root_id).await?.ok_or(Fallback::NOT_FOUND)?;
            if let Some(codes) = crate::routes::auth::validate_password_policy(&call.ctx, &account, pw).await? {
                let list: Vec<Value> = codes.iter().map(|c| err("password", c, c)).collect();
                ps_errors.insert("password".into(), Value::Array(list));
            }
        }
    }
    if existing.is_none() && !ps_errors.is_empty() {
        // the autosaved association's own error leads the user's errors
        let mut m = Map::new();
        m.insert("pseudonyms".into(), json!([err("pseudonyms", "invalid", "is invalid")]));
        m.extend(user_errors);
        user_errors = m;
    }
    if !user_errors.is_empty() || !ps_errors.is_empty() || !pairing_errors.is_empty() {
        if let Some(w) = reactivate {
            let gained = cdb::reactivate_sis_login(pool, w, now).await?;
            super::sync_new_roots(&call, w.user_id, gained).await?;
        }
        return Ok(cache_buster(validation_failed(&call, json!({
            "user": user_errors,
            "pseudonym": ps_errors,
            "observee": {},
            "pairing_code": pairing_errors,
            "recaptcha": null,
        }))));
    }

    // notifications Rails would send
    let has_cc = cc_addr.is_some();
    let dispatches = has_cc && !skip_confirmation;
    let notification = if !dispatches {
        None
    } else if is_self_registration {
        Some("Confirm Registration")
    } else if send_confirmation {
        Some(if workflow_state == "registered" { "Pseudonym Registration Done" } else { "Pseudonym Registration" })
    } else if cc_type == "email" {
        let fenv = canvas_flags::Env {
            pool,
            registry: &call.ctx.app.flags,
            site_admin_id: site_admin,
            domain_root_account_id: Some(domain_id),
            local: call.ctx.app.test_mode,
        };
        let account = canvas_flags::Target::account(&fenv, root_id).await?;
        let merge = fenv.feature_enabled(&account, "self_service_user_merge").await?
            && cdb::channel_has_merge_candidates(pool, cc_addr.as_deref().unwrap_or(""), &cc_type).await?;
        merge.then_some("Merge Email Communication Channel")
    } else {
        None
    };
    let message_sent: Value = if dispatches { json!(is_self_registration || send_confirmation) } else { Value::Null };
    let self_enroll_broadcast = match self_enroll_course {
        Some(cid) => {
            let course = canvas_db::enrollments_store::course_by_id(pool, cid).await?.ok_or(Fallback::NOT_FOUND)?;
            let me = previous.as_ref().map_or(0, |u| u.id);
            Some(crate::routes::enrollments::api::plan_self_enrollment(&call.ctx, &course, None, me).await?)
        }
        None => None,
    };
    // destination (`_routes.recognize_path` and the request's host and port)
    // URI::InvalidURIError and ActionController::RoutingError both leave
    // destination unset. Never send a login token to a different host or port.
    let destination = params.get("destination").filter(|_| password.is_some() && existing.is_none())
        .and_then(Dest::parse)
        .filter(|u| {
            let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
            let (host, port) = match host.rsplit_once(':') {
                Some((h, p)) => (h, p.parse::<u16>().unwrap_or(0)),
                None => (host, if call.origin.starts_with("https://") { 443 } else { 80 }),
            };
            u.host == host && u.port == port && crate::route_actions::find("GET", &u.path).is_some()
        });

    // save
    let name = name.unwrap_or_default();
    let old = previous.as_ref();
    let renamed = old.and_then(|u| u.name.as_ref()) != Some(&name);
    let sortable = sortable_param
        .or_else(|| old.filter(|_| !renamed)?.sortable_name.clone())
        .unwrap_or_else(|| super::profile_api::sortable_name_of(Some(&name)));
    let mut stuck: Vec<&str> = old.and_then(|u| u.stuck_sis_fields.as_deref())
        .unwrap_or_default().split(',').filter(|s| !s.is_empty()).collect();
    if renamed {
        stuck.push("name");
    }
    if old.and_then(|u| u.sortable_name.as_ref()) != Some(&sortable) {
        stuck.push("sortable_name");
    }
    if short_name.is_some() && old.and_then(|u| u.short_name.as_ref()) != short_name.as_ref() {
        stuck.push("short_name");
    }
    stuck.sort_unstable();
    stuck.dedup();
    let prefs = if accepted_terms {
        let mut pairs = match old.and_then(|u| u.preferences.as_deref()).filter(|raw| !raw.trim().is_empty()) {
            Some(raw) => crate::api::raised::yaml(raw)?.as_hash().unwrap_or_default().to_vec(),
            None => vec![],
        };
        let key = Yaml::Symbol("accepted_terms".into());
        let value = Yaml::Time(yaml_time(now));
        if let Some((_, v)) = pairs.iter_mut().find(|(k, _)| *k == key) {
            *v = value;
        } else {
            pairs.push((key, value));
        }
        Some(yaml::encode(&Yaml::Hash(pairs)))
    } else if old.is_some_and(|u| u.preferences.is_none()) {
        Some(yaml::encode(&Yaml::Hash(vec![])))
    } else {
        None
    };
    let salt = friendly_token(20);
    let auto_password = password.is_none();
    let crypted = scrypt_encrypt(password.as_deref().unwrap_or(&random_hex(64)), &salt);
    let login_now = me.is_none();
    let remote_ip = crate::remote_ip::remote_ip(&headers, target.peer).map(|ip| ip.to_string());
    let persistence = incomplete.map(|(_, _, token)| token).unwrap_or_else(|| random_hex(64));
    let unique_id = unique_id.unwrap_or_default();
    if let Some(w) = reactivate {
        let gained = cdb::reactivate_sis_login(pool, w, now).await?;
        super::sync_new_roots(&call, w.user_id, gained).await?;
    }
    let created = cdb::create_registered_user(
        pool,
        &cdb::NewUser {
            existing,
            reactivated: reactivate.is_some(),
            root_id,
            domain_id,
            name: &name,
            short_name: short_name.as_deref(),
            show_user_services,
            subscribe_to_emails,
            clear_avatar,
            sortable_name: &sortable,
            workflow_state,
            initial_enrollment_type: init_type.filter(|t| matches!(*t, "student" | "teacher" | "ta" | "observer")),
            preferences: prefs.as_deref(),
            stuck_sis_fields: &stuck.join(","),
            uuid: &canvas_slug(None, 40),
            lti_id: &canvas_db::submissions_grading::generate_uuid_v4(),
            unique_id: &unique_id,
            unique_id_normalized: &normalized,
            sis_user_id: sis_user_id.as_deref(),
            integration_id: integration_id.as_deref(),
            crypted_password: &crypted,
            password_salt: &salt,
            password_auto_generated: auto_password,
            persistence_token: &persistence,
            single_access_token: &friendly_token(20),
            perishable_token: &friendly_token(20),
            login: login_now.then_some(remote_ip.as_deref()),
            cc_path: cc_addr.as_deref(),
            cc_type: &cc_type,
            cc_active: skip_confirmation,
            // `CanvasSlug.generate`: 25 characters for email, 4 otherwise
            confirmation_code: &canvas_slug(None, if matches!(cc_type.as_str(), "email" | "personal_email") { 25 } else { 4 }),
            self_enrollment_code: self_enrollment_code.as_deref().filter(|_| self_enroll_course.is_some()),
            now,
        },
    )
    .await.map_err(Fallback::after_write)?;
    super::sync_new_roots(&call, created.user_id, created.gained).await?;
    let provider_id = provider_id.filter(|_| existing.is_none());
    if time_zone.is_some() || locale.is_some() || provider_id.is_some() {
        cdb::set_user_time_zone_locale(pool, created.user_id, time_zone.as_deref(), locale.as_deref(), provider_id).await?;
    }
    if let Some(cid) = self_enroll_course {
        let course = canvas_db::enrollments_store::course_by_id(pool, cid).await?.ok_or(crate::api::Fallback::AFTER_WRITE)?;
        let enrollment_id = crate::routes::enrollments::api::self_enroll_student(pool, &course, None, created.user_id, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        if let Some(b) = self_enroll_broadcast {
            b.send(&call.ctx, enrollment_id).await?;
        }
    }
    if let Some((student, code_id)) = observee {
        cdb::link_observer(pool, student, created.user_id, root_id, code_id, now).await?;
        super::observers::create_linked_enrollments(&call, created.user_id, student, &[root_id], now)
            .await.map_err(Fallback::after_write)?;
    }
    if let (Some(name), Some(channel)) = (notification, created.cc_id) {
        super::confirmations::notify_created(&call, created.user_id, channel, created.pseudonym_id, root_id, name)
            .await.map_err(Fallback::after_write)?;
    }

    // response
    let mut body = if let (true, Some(uid)) = (target.is_api, me) {
        let inc: Vec<String> = includes.iter().map(|s| s.to_string()).collect();
        let v = super::profile_api::user_json_value_by_id(&call, uid, created.user_id, root_id, &inc)
            .await.map_err(Fallback::after_write)?
            .ok_or(crate::api::Fallback::AFTER_WRITE)?;
        v
    } else if target.is_api {
        let mut j = Map::new();
        let user = cdb::user_basics(pool, created.user_id).await?.ok_or(crate::api::Fallback::AFTER_WRITE)?;
        j.insert("id".into(), json!(created.user_id));
        j.insert("name".into(), json!(user.name));
        j.insert("created_at".into(), json!(model_json::ts(user.created_at)));
        j.insert("sortable_name".into(), json!(user.sortable_name));
        j.insert("short_name".into(), json!(user.short_name.clone().or(user.name.clone())));
        j.insert("locale".into(), Value::Null);
        if includes.contains(&"terms_of_use") {
            j.insert("terms_of_use".into(), json!(accepted_terms));
        }
        j.insert("uuid".into(), json!(user.uuid));
        j.insert("account_uuid".into(), json!(root.uuid));
        Value::Object(j)
    } else {
        json!({
            "user": model_json::user(pool, &zone, created.user_id, &stuck, self_enroll_course.is_some()).await?,
            "pseudonym": model_json::pseudonym(pool, &zone, created.pseudonym_id).await.map_err(crate::api::Fallback::after_write)?,
            "channel": match created.cc_id {
                Some(id) => model_json::communication_channel(pool, &zone, id).await.map_err(Fallback::after_write)?,
                None => Value::Null,
            },
            "message_sent": message_sent,
            "course": match self_enroll_course {
                Some(cid) => model_json::course(pool, &zone, cid, &root).await.map_err(Fallback::after_write)?,
                None => Value::Null,
            },
        })
    };
    if let Some(mut u) = destination {
        let token = session_token(&call, created.pseudonym_id)
            .map_err(crate::api::Fallback::after_write)?;
        let mut q = form_urlencoded::Serializer::new(String::new());
        for (k, v) in form_urlencoded::parse(u.query.as_deref().unwrap_or("").as_bytes()) {
            if k != "session_token" {
                q.append_pair(&k, &v);
            }
        }
        q.append_pair("session_token", &token);
        u.query = Some(q.finish());
        body["destination"] = json!(u.to_string());
    }
    let key = &call.ctx.app.cookie_key;
    let now_ts = call.ctx.clock.now().timestamp();
    let load = || SessionHash::from_headers_with_expiry(key, &headers, now_ts, call.ctx.session_expire_after);
    let mut sess = None;
    // the cookie store writes a changed session only
    let mut changed = false;
    // `PseudonymSession` session maintenance for nobody logged in
    if login_now {
        let s = sess.get_or_insert_with(load);
        s.set_str("pseudonym_credentials", &persistence);
        s.set_i64("pseudonym_credentials_id", created.pseudonym_id);
        changed = true;
    }
    // `session[:oauth2]`: the OAuth flow goes on to its confirmation (or
    // straight back to the client when the key is already authorized)
    if body.get("destination").is_none() && call.ctx.session.as_ref().is_some_and(|s| s.has_oauth2) {
        let s = sess.get_or_insert_with(load);
        if let Some(oauth2) = s.get("oauth2").cloned() {
            let dest = crate::routes::auth::oauth2::confirmation_redirect_after_login(
                &call.ctx, s, &oauth2, created.user_id, &call.origin,
            )
            .await
            .map_err(Fallback::after_write)?;
            body["destination"] = json!(dest);
            // `final_redirect` deleted `session[:oauth2]`
            changed |= s.get("oauth2").is_none();
        }
    }
    let mut res = call.json(body);
    if let Some(mut s) = sess.filter(|_| changed) {
        // an anonymous API request had no session id until this write
        if let Some(rc) = call.ctx.request_context.as_ref().filter(|rc| rc.session_id().is_none()) {
            rc.load_session_id(&s.ensure_session_id());
        }
        res.headers_mut().append(header::SET_COOKIE, s.to_set_cookie(key, now_ts));
    }
    Ok(cache_buster(res))
}

/// `render json: errors, status: :bad_request`: a render, so the
/// after_actions (the XHR flash discard) run.
fn validation_failed(call: &Call, errors: Value) -> Response {
    let mut res = call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "errors": errors })));
    res.extensions_mut().insert(crate::session_sync::Filters::Ran);
    res
}

/// A `destination` as `URI.parse` splits an http(s) URL.
struct Dest {
    scheme: String,
    host: String,
    port: u16,
    explicit_port: bool,
    path: String,
    query: Option<String>,
    fragment: Option<String>,
}

impl Dest {
    fn parse(s: &str) -> Option<Dest> {
        let (scheme, rest) = s.split_once("://")?;
        let default = match scheme {
            "http" => 80,
            "https" => 443,
            _ => return None,
        };
        let (rest, fragment) = match rest.split_once('#') {
            Some((r, f)) => (r, Some(f.to_string())),
            None => (rest, None),
        };
        let (rest, query) = match rest.split_once('?') {
            Some((r, q)) => (r, Some(q.to_string())),
            None => (rest, None),
        };
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], rest[i..].to_string()),
            None => (rest, String::new()),
        };
        if authority.is_empty() || authority.contains('@') || !crate::routes::auth::ruby_uri_ok(s) {
            return None;
        }
        let (host, port, explicit_port) = match authority.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), p.parse().ok()?, true),
            None => (authority.to_string(), default, false),
        };
        Some(Dest { scheme: scheme.into(), host, port, explicit_port, path, query, fragment })
    }
}

impl std::fmt::Display for Dest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}://{}", self.scheme, self.host)?;
        if self.explicit_port {
            write!(f, ":{}", self.port)?;
        }
        f.write_str(&self.path)?;
        if let Some(q) = &self.query {
            write!(f, "?{q}")?;
        }
        if let Some(fr) = &self.fragment {
            write!(f, "#{fr}")?;
        }
        Ok(())
    }
}

/// `SessionToken.new(pseudonym_id).to_s` (`JSONToken`, HMAC-SHA1 signed with
/// the first encryption key; the hex digest is a binary string).
fn session_token(call: &Call, pseudonym_id: i64) -> Result<String, Fallback> {
    use base64::Engine;
    let key = &call.ctx.app.encryption_keys[0];
    let created_at = call.ctx.clock.now().timestamp();
    let sig = canvas_core::token::hashed(&format!("{created_at}::{pseudonym_id}::::"), key);
    let mut b64 = base64::engine::general_purpose::STANDARD.encode(sig.as_bytes());
    b64.push('\n');
    let token = json!({
        "created_at": created_at,
        "pseudonym_id": pseudonym_id,
        "current_user_id": null,
        "used_remember_me_token": null,
        "consent_from_mobile": null,
        "signature": { "_binary": b64 },
    });
    let enc = base64::engine::general_purpose::STANDARD.encode(token.to_string());
    Ok(enc.replace('+', "-").replace('/', "_").replace('=', ""))
}

/// `Course#self_enrollment_enabled?`: `self_enrollment` on, and the nearest
/// account with a `self_enrollment` setting allowing it.
fn self_enrollment_enabled(c: &cdb::SelfEnrollmentCourse) -> bool {
    if c.self_enrollment != Some(true) {
        return false;
    }
    for raw in &c.account_settings {
        let s = Settings::parse(raw.as_deref());
        if let Some(v) = s.str("self_enrollment").filter(|v| !v.is_empty()) {
            return v == "any" || (c.sis_source_id.is_none() && v == "manually_created");
        }
    }
    false
}

