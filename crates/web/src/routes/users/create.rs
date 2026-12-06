//! `users#create` (`UsersController#create_user`) for the web form
//! (`POST /users`, `POST /accounts/:id/users`) and the API
//! (`POST /api/v1/accounts/:id/users`).
//!
//! Ported: self-registration (teacher, student with a join code, parent with
//! a pairing code), admin creation, Rails-style validation errors, the login
//! a self-registration starts, and `destination` session tokens. Rails keeps
//! SIS reactivation, incomplete registrations, recaptcha, auth providers,
//! confirmation redirects, OAuth sessions, notifications the database
//! defines, and anything that would enroll into a course with side effects.

use axum::http::{HeaderMap, StatusCode, header};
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

/// `EmailAddressValidator.valid?` for plain addresses; anything unusual
/// stays in Rails.
fn email_valid(s: &str) -> Result<bool, Fallback> {
    let Some((local, domain)) = s.split_once('@') else {
        return Ok(false);
    };
    let local_ok = !local.is_empty() && local.chars().all(|c| c.is_ascii_alphanumeric() || "._%+-".contains(c));
    let domain_ok = domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && domain.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c));
    if local_ok && domain_ok {
        Ok(true)
    } else if s.chars().any(char::is_whitespace) || s.matches('@').count() > 1 || local.is_empty() || domain.is_empty() {
        Ok(false)
    } else {
        Err(Fallback("users#create unusual email address"))
    }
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
}

pub(super) async fn create(call: Call, headers: HeaderMap, target: Target) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    // `render json:` prints the models in the request's `Time.zone`
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let now = call.ctx.clock.now_naive();
    // `require_self_registration`: the context's root account
    let root_id = match target.account_raw.as_deref() {
        None => call.ctx.domain_root_account.id,
        Some(raw) => {
            let raw = raw.trim_end_matches(".json");
            let aid = if raw == "self" { call.ctx.domain_root_account.id } else { super::parse_local_id(raw)? };
            match canvas_db::users_rows::account_root_and_settings(pool, aid).await? {
                Some((r, _)) => r,
                None => return Ok(call.error(ApiError::NotFound)),
            }
        }
    };
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    if root_id != call.ctx.domain_root_account.id && Some(root_id) != site_admin_id {
        return Err(Fallback("users#create on another root account"));
    }
    let root = canvas_db::accounts_rows::find_account(pool, root_id).await?.ok_or(Fallback("users#create root"))?;
    let root_settings = Settings::parse(root.settings.as_deref());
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
    let self_registration_on = matches!(self_reg, Some((true, _)));
    let self_reg_allowed = match &self_reg {
        Some((true, filter)) => match filter.as_deref() {
            Some("all") => true,
            Some("observer") => init_type == Some("observer"),
            _ => false,
        },
        _ => false,
    };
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
    if call.ctx.session.as_ref().is_some_and(|s| s.has_oauth2 || s.unported_page_state) {
        return Err(Fallback("users#create session state"));
    }

    // `create_user`
    let unique_id: Option<String> = match ps_p.and_then(|m| m.get("unique_id")) {
        None | Some(Param::Null) => None,
        Some(Param::Str(s)) => Some(s.trim().to_string()),
        Some(_) => return Err(Fallback("users#create non-string unique_id")),
    };
    let (sis_user_id, integration_id) = if manage_sis {
        (
            text(ps_p, "sis_user_id").filter(|s| !s.trim().is_empty()).map(str::to_string),
            text(ps_p, "integration_id").filter(|s| !s.trim().is_empty()).map(str::to_string),
        )
    } else {
        (None, None)
    };
    // `perform_sis_reactivation` finding nothing carries on as a new user
    if let Some(sis) = sis_user_id.as_deref().filter(|_| truthy(params.get("enable_sis_reactivation"))) {
        if let Some(found) = cdb::deleted_sis_login(pool, root_id, sis).await? {
            return sis_reactivation(&call, root_id, me, sis, found, unique_id.as_deref(), manage_user_logins, can_manage_students, target.is_api).await;
        }
    }
    if let Some(u) = unique_id.as_deref() {
        if cdb::incomplete_registration_exists(pool, root_id, u).await? {
            return Err(Fallback("users#create incomplete registration"));
        }
    }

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
            [one] => Some(*one),
            _ => return Err(Fallback("users#create ambiguous authentication provider")),
        },
    };

    let mut includes: Vec<&str> = vec!["locale", "uuid"];
    let mut skip_confirmation = false;
    let (cc_type, cc_addr) = if let Some(cm) = cc_p {
        let ty = text(Some(cm), "type").unwrap_or("email").to_lowercase();
        if ty != "email" && ty != "sms" {
            return Err(Fallback("users#create channel type"));
        }
        let addr = text(Some(cm), "address").map(str::to_string).or(unique_id.clone());
        let addr = match addr {
            Some(a) if ty == "sms" => Some(a),
            Some(a) if email_valid(&a)? => Some(a),
            _ => None,
        };
        if can_manage_students || use_pairing_code {
            skip_confirmation = truthy(text(Some(cm), "skip_confirmation"));
        }
        if can_manage_students && truthy(text(Some(cm), "confirmation_url")) {
            includes.push("confirmation_url");
        }
        if cm.get("confirmation_redirect").is_some() {
            return Err(Fallback("users#create confirmation_redirect"));
        }
        (ty, addr)
    } else {
        let addr = text(ps_p, "path").map(str::to_string).or(unique_id.clone());
        let addr = match addr {
            Some(a) if email_valid(&a)? => Some(a),
            _ => None,
        };
        ("email".to_string(), addr)
    };

    // user params
    const PERMITTED: &[&str] = &[
        "name", "short_name", "sortable_name", "time_zone", "show_user_services", "avatar_image",
        "subscribe_to_emails", "locale", "bio", "terms_of_use", "self_enrollment_code", "initial_enrollment_type",
    ];
    const PORTED: &[&str] =
        &["name", "short_name", "sortable_name", "terms_of_use", "self_enrollment_code", "initial_enrollment_type", "time_zone", "locale"];
    if let Some(m) = user_p {
        if m.keys().any(|k| PERMITTED.contains(&k.as_str()) && !PORTED.contains(&k.as_str())) {
            return Err(Fallback("users#create user attributes"));
        }
        if m.values().any(|v| !matches!(v, Param::Str(_) | Param::Num(_) | Param::Bool(_) | Param::Null)) {
            return Err(Fallback("users#create non-text user param"));
        }
    }
    // a known zone, stored as given; only English locales
    let time_zone = match text(user_p, "time_zone").filter(|z| !z.is_empty()) {
        None => None,
        Some(z) => {
            crate::time_parse::tzinfo_name(z)?;
            Some(z.to_string())
        }
    };
    let locale = match text(user_p, "locale").filter(|l| !l.is_empty()) {
        None => None,
        // `validates_locale`: an available locale; the answer uses the
        // locale inferred before the save
        Some(l) if crate::api::locale::available(l) => Some(l.to_string()),
        Some(_) => return Err(Fallback("users#create unavailable locale")),
    };
    let mut name = text(user_p, "name").map(str::to_string);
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
    let mut workflow_state = if require_password || skip_registration { "registered" } else { "pre_registered" };
    let validate_user = force_validations || !manage_user_logins;
    if validate_user && root_settings.truthy("self_registration_captcha") {
        return Err(Fallback("users#create recaptcha"));
    }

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
            let (ty, passive) = canvas_db::auth_rows::ensure_terms_of_service(pool, root_id, !(global_req && acct_req), now).await?;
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
                Some(code) => match cdb::self_enrollment_course(pool, root_id, code).await? {
                    Some(c) if self_enrollment_enabled(&c) => {
                        if c.self_enrollment_limit.is_some() || c.maybe_concluded {
                            return Err(Fallback("users#create self enrollment limit or concluded course"));
                        }
                        self_enroll_course = Some(c.id);
                    }
                    _ => {
                        user_errors.insert("self_enrollment_code".into(), json!([err("self_enrollment_code", "invalid", "invalid")]));
                    }
                },
            }
        }
    } else if self_enrollment {
        return Err(Fallback("users#create admin self enrollment"));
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
        if params.value("observee").is_some() {
            return Err(Fallback("users#create observee credentials"));
        }
    }

    // pseudonym
    let password: Option<String> = if allow_password {
        match ps_p.and_then(|m| m.get("password")) {
            None => None,
            Some(Param::Str(s)) => Some(s.clone()),
            Some(Param::Null) => return Err(Fallback("users#create null password")),
            Some(_) => return Err(Fallback("users#create non-string password")),
        }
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
    if password.is_some() && workflow_state == "pre_registered" {
        workflow_state = "registered";
    }
    if require_password && password.is_none() {
        return Err(Fallback("users#create required password missing"));
    }
    let email_pseudonyms = !allow_non_email;
    let mut aborted = false;
    match unique_id.as_deref() {
        None => {}
        Some(u) => {
            if email_pseudonyms && (u.is_empty() || !email_valid(u)?) {
                ps_errors.insert("unique_id".into(), json!([err("unique_id", "not_email", "not_email")]));
                aborted = true;
            } else if match provider_id {
                None => cdb::unique_id_taken(pool, root_id, u).await?,
                Some(p) => cdb::unique_id_taken_for_provider(pool, root_id, u, p).await?,
            } {
                ps_errors.insert(
                    "unique_id".into(),
                    json!([err("unique_id", "taken", "ID already in use for this account and authentication provider")]),
                );
                aborted = true;
            } else if let Some(sis) = sis_user_id.as_deref() {
                if cdb::sis_user_id_taken(pool, root_id, sis).await? {
                    ps_errors.insert("sis_user_id".into(), json!([err("sis_user_id", "taken", &format!("SIS ID \"{sis}\" is already in use"))]));
                    aborted = true;
                }
            }
            if !aborted && integration_id.is_some() {
                return Err(Fallback("users#create integration_id"));
            }
        }
    }
    if !aborted {
        let uid = unique_id.as_deref().unwrap_or("");
        let printable = !uid.is_empty() && uid.chars().all(|c| !c.is_control());
        if !uid.is_ascii() {
            return Err(Fallback("users#create non-ASCII unique_id"));
        }
        let mut uid_errs = Vec::new();
        if !printable {
            uid_errs.push(err("unique_id", "invalid", "is invalid"));
        }
        if uid.is_empty() {
            uid_errs.push(err("unique_id", "too_short", "is too short (minimum is 1 character)"));
        } else if uid.chars().count() > 100 {
            return Err(Fallback("users#create long unique_id"));
        }
        if !uid_errs.is_empty() {
            ps_errors.insert("unique_id".into(), Value::Array(uid_errs));
        }
        if let Some(pw) = password.as_deref() {
            if confirmation.as_deref() != Some(pw) {
                if confirmation.is_none() {
                    return Err(Fallback("users#create missing password confirmation"));
                }
                ps_errors.insert(
                    "password_confirmation".into(),
                    json!([err("password_confirmation", "confirmation", "doesn't match Password")]),
                );
            }
            let account = canvas_db::auth_rows::find_account(pool, root_id).await?.ok_or(Fallback("users#create root"))?;
            if let Some(codes) = crate::routes::auth::validate_password_policy(&call.ctx, &account, pw).await? {
                let list: Vec<Value> = codes.iter().map(|c| err("password", c, c)).collect();
                ps_errors.insert("password".into(), Value::Array(list));
            }
        }
    }
    if !ps_errors.is_empty() {
        // the autosaved association's own error leads the user's errors
        let mut m = Map::new();
        m.insert("pseudonyms".into(), json!([err("pseudonyms", "invalid", "is invalid")]));
        m.extend(user_errors);
        user_errors = m;
    }
    if !user_errors.is_empty() || !ps_errors.is_empty() || !pairing_errors.is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": {
                "user": user_errors,
                "pseudonym": ps_errors,
                "observee": {},
                "pairing_code": pairing_errors,
                "recaptcha": null,
            } }),
        )));
    }

    // notifications Rails would send
    let has_cc = cc_addr.is_some();
    let dispatches = has_cc && !skip_confirmation;
    if dispatches {
        if is_self_registration || send_confirmation {
            if cdb::notifications_exist(pool, &["Confirm Registration", "Pseudonym Registration", "Pseudonym Registration Done"]).await? {
                return Err(Fallback("users#create registration notification"));
            }
        } else {
            let fenv = canvas_flags::Env {
                pool,
                registry: &call.ctx.app.flags,
                site_admin_id: site_admin,
                domain_root_account_id: Some(root_id),
                local: call.ctx.app.test_mode,
            };
            let t = canvas_flags::Target::account(&fenv, root_id).await?;
            // `channel.has_merge_candidates?` (the new user has no other channels)
            if fenv.feature_enabled(&t, "self_service_user_merge").await?
                && cdb::channel_has_merge_candidates(pool, cc_addr.as_deref().unwrap_or(""), &cc_type).await?
            {
                return Err(Fallback("users#create merge notification"));
            }
        }
    }
    let message_sent: Value = if dispatches { json!(is_self_registration || send_confirmation) } else { Value::Null };
    if let Some(cid) = self_enroll_course {
        if cdb::course_has_enrollment_side_effects(pool, cid).await? {
            return Err(Fallback("users#create self enrollment with side effects"));
        }
    }
    if let Some((student, _)) = observee {
        if cdb::student_has_enrollments(pool, student).await? {
            return Err(Fallback("users#create observer link with student enrollments"));
        }
    }

    // destination (`_routes.recognize_path` and the request's host and port)
    let destination_param = params.get("destination").map(str::to_string);
    let mut destination: Option<Dest> = None;
    if let Some(d) = destination_param.as_deref().filter(|_| password.is_some()) {
        let Some(u) = Dest::parse(d) else {
            return Err(Fallback("users#create unparseable destination"));
        };
        // `request.host` / `request.port` from the Host header
        let host_hdr = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
        let (req_host, req_port) = match host_hdr.rsplit_once(':') {
            Some((h, p)) => (h, p.parse::<u16>().unwrap_or(0)),
            None => (host_hdr, 80),
        };
        // an unrecognized path or another host is ignored alike
        if u.host == req_host && u.port == req_port {
            match recognize_path(&u.path) {
                Some(true) => destination = Some(u),
                Some(false) => {}
                None => return Err(Fallback("users#create destination route recognition")),
            }
        }
    }

    // save
    let name = name.unwrap_or_default();
    let sortable = match &sortable_param {
        Some(s) => s.clone(),
        None => super::profile_api::sortable_name_of(Some(&name)),
    };
    let mut stuck = vec!["name", "sortable_name"];
    if short_name.is_some() {
        stuck.push("short_name");
    }
    let prefs = accepted_terms.then(|| {
        yaml::encode(&Yaml::Hash(vec![(Yaml::Symbol("accepted_terms".into()), Yaml::Time(yaml_time(now)))]))
    });
    let salt = friendly_token(20);
    let auto_password = password.is_none();
    let crypted = scrypt_encrypt(password.as_deref().unwrap_or(&random_hex(64)), &salt);
    let login_now = me.is_none();
    let remote_ip = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(|s| s.trim().to_string());
    let persistence = random_hex(64);
    let unique_id = unique_id.unwrap_or_default();
    let created = cdb::create_registered_user(
        pool,
        &cdb::NewUser {
            root_id,
            name: &name,
            short_name: short_name.as_deref(),
            sortable_name: &sortable,
            workflow_state,
            initial_enrollment_type: init_type.filter(|t| matches!(*t, "student" | "teacher" | "ta" | "observer")),
            preferences: prefs.as_deref(),
            stuck_sis_fields: &{
                let mut s = stuck.clone();
                s.sort_unstable();
                s.join(",")
            },
            uuid: &canvas_slug(None, 40),
            lti_id: &canvas_db::submissions_grading::generate_uuid_v4(),
            unique_id: &unique_id,
            unique_id_normalized: &unique_id.to_lowercase(),
            sis_user_id: sis_user_id.as_deref(),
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
            confirmation_code: &canvas_slug(None, if cc_type == "email" { 25 } else { 4 }),
            self_enrollment_code: self_enrollment_code.as_deref().filter(|_| self_enroll_course.is_some()),
            now,
        },
    )
    .await?;
    // the root account association's `user.update_root_account_ids_later`
    if canvas_db::settings::get(pool, "sync_root_account_ids_on_user_records").await?.is_none_or(|v| v == "true") {
        let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
            canvas_jobs::ruby::PerformableMethod::on_record("User", created.user_id, "update_root_account_ids")
                .sender(canvas_jobs::ruby::Sender::SelfObject),
        );
        let default_shard_id = canvas_db::default_shard_id(pool).await?;
        let opts = canvas_jobs::ruby::RubyOptions {
            max_attempts: 5,
            shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard_id),
            ..canvas_jobs::ruby::RubyOptions::default()
        };
        let mut conn = pool.acquire().await?;
        canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    if time_zone.is_some() || locale.is_some() || provider_id.is_some() {
        cdb::set_user_time_zone_locale(pool, created.user_id, time_zone.as_deref(), locale.as_deref(), provider_id).await?;
    }
    if let Some(cid) = self_enroll_course {
        let course = canvas_db::enrollments_store::course_by_id(pool, cid).await?.ok_or(crate::api::Fallback::AFTER_WRITE)?;
        crate::routes::enrollments::api::self_enroll_student(pool, &course, None, created.user_id, now).await?;
    }
    if let Some((student, code_id)) = observee {
        cdb::link_observer(pool, student, created.user_id, root_id, code_id, now).await?;
    }

    // response
    let mut body = if let (true, Some(uid)) = (target.is_api, me) {
        let inc: Vec<String> = includes.iter().map(|s| s.to_string()).collect();
        let mut v = super::profile_api::user_json_value_by_id(&call, uid, created.user_id, root_id, &inc)
            .await?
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
    let mut res = call.json(body);

    // `PseudonymSession` session maintenance for nobody logged in
    if login_now {
        let key = &call.ctx.app.cookie_key;
        let now_ts = call.ctx.clock.now().timestamp();
        let mut sess = SessionHash::from_headers_with_expiry(key, &headers, now_ts, call.ctx.session_expire_after);
        sess.set_str("pseudonym_credentials", &persistence);
        sess.set_i64("pseudonym_credentials_id", created.pseudonym_id);
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
    }
    Ok(res)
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
        if authority.is_empty() || authority.contains('@') || !s.is_ascii() || s.contains(' ') {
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

/// The first path segments of Rails' routes (`Rails.application.routes`).
const RAILS_ROUTE_ROOTS: &str = ",about,acceptable_use_policy,account_notifications,accounts,ada_chat_popup,api,appointment_groups,assessment_questions,asset_processors,assignments,block_editors,browserconfig.xml,calendar,calendar2,career,communication_channels,confirmations,conversations,course_sections,courses,dashboard,dashboard-sidebar,deep,deep_linking_cancel,enroll,eportfolios,epub_exports,equation_images,error_reports,external_auth_observers,external_content,feeds,file_session,files,files_api,forgot_password,grades,grades_for_student,graphiql,group_categories,groups,health_check,health_prognosis,help_links,images,inbox,internal,job_stats,jobs,jobs_v1,jobs_v2,live_events,login,logout,lti,media_attachments,media_attachments_iframe,media_objects,media_objects_iframe,mr,oauth,oauth_success,object_snippet,page_views,plugins,post_message_forwarding,privacy_policy,profile,pseudonyms,quiz_statistics,quizzes,readiness,register,register_from_website,rubrics,saml2,saml_consume,saml_logout,saml_observee,search,selection_test,services,shard_info,styleguide,submission_comments,submissions,terms_of_use,test,test_error,users,web-app-manifest,xsd";

/// `_routes.recognize_path(path)`: `Some(true)` for a route this port knows
/// Rails recognizes, `Some(false)` for a first segment no Rails route starts
/// with, `None` when unsure.
fn recognize_path(path: &str) -> Option<bool> {
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match segs.as_slice() {
        [""] => Some(true),
        ["courses", id] if !id.is_empty() => Some(true),
        [first, ..] if !RAILS_ROUTE_ROOTS.split(',').any(|r| r == *first) => Some(false),
        _ => None,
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

/// `perform_sis_reactivation` and the rest of `create_user` for the user it
/// brings back: an admin's API call with a name, login fields and a
/// confirmed channel. The login's own fields are validated but never saved
/// (`@user.save!` autosaves only new records), so the reactivated login
/// keeps its `unique_id` and password.
#[allow(clippy::too_many_arguments)]
async fn sis_reactivation(
    call: &Call,
    root_id: i64,
    me: Option<i64>,
    sis: &str,
    found: cdb::SisReactivation,
    unique_id: Option<&str>,
    manage_user_logins: bool,
    can_manage_students: bool,
    is_api: bool,
) -> Outcome {
    let fb = |why| Err(Fallback(why));
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let params = &call.params;
    let (user_p, ps_p, cc_p) = (map(params.value("user")), map(params.value("pseudonym")), map(params.value("communication_channel")));
    let Some(me) = me else { return fb("users#create sis reactivation without a user") };
    if !manage_user_logins {
        return fb("users#create sis reactivation self registration");
    }
    let only = |m: Option<&IndexMap<String, Param>>, keys: &[&str]| m.is_none_or(|m| m.keys().all(|k| keys.contains(&k.as_str())));
    const OTHER: &[&str] = &["force_validations", "self_enrollment", "pseudonym_type", "destination", "pairing_code", "observee"];
    if !only(user_p, &["name", "skip_registration"])
        || !only(ps_p, &["unique_id", "password", "sis_user_id"])
        || !only(cc_p, &["skip_confirmation"])
        || OTHER.iter().any(|k| params.has(k))
        || !is_api
    {
        return fb("users#create sis reactivation params");
    }
    let skip_confirmation = cc_p.is_some() && can_manage_students && truthy(text(cc_p, "skip_confirmation"));
    let skip_registration = truthy(text(user_p, "skip_registration"));
    let Some(uid) = unique_id.filter(|u| !u.is_empty() && u.is_ascii() && u.chars().count() <= 100 && !u.chars().any(char::is_control))
    else {
        return fb("users#create sis reactivation unique_id");
    };
    let cc_addr = if email_valid(uid)? { Some(uid) } else { None };
    // an unconfirmed channel would send a notification
    if cc_addr.is_some() && !skip_confirmation {
        return fb("users#create sis reactivation channel confirmation");
    }
    if found.user_has_more {
        return fb("users#create sis reactivation account associations");
    }
    let stuck_has = |s: &Option<String>, f: &str| s.as_deref().is_some_and(|s| s.split(',').any(|x| x == f));
    if !stuck_has(&found.pseudonym_stuck, "workflow_state") {
        return fb("users#create sis reactivation login stickiness");
    }
    // `@pseudonym.valid?` with the request's fields (never saved)
    if uid.eq_ignore_ascii_case(&found.pseudonym_unique_id)
        || cdb::unique_id_taken(pool, root_id, uid).await?
        || cdb::sis_user_id_taken_by_other(pool, root_id, sis, found.pseudonym_id).await?
    {
        return fb("users#create sis reactivation login validation");
    }
    if let Some(pw) = text(ps_p, "password") {
        let account = canvas_db::auth_rows::find_account(pool, root_id).await?.ok_or(Fallback("users#create root"))?;
        if crate::routes::auth::validate_password_policy(&call.ctx, &account, pw).await?.is_some() {
            return fb("users#create sis reactivation password policy");
        }
    } else if ps_p.is_some_and(|m| m.contains_key("password")) {
        return fb("users#create sis reactivation password");
    }
    // `@user.attributes = user_params` (`name ||= unique_id` keeps a name)
    let name = text(user_p, "name").map(str::to_string);
    let rename = match name {
        Some(n) if Some(n.as_str()) != found.user_name.as_deref() => {
            if n.is_empty() || !stuck_has(&found.user_stuck, "name") || !stuck_has(&found.user_stuck, "sortable_name") {
                return fb("users#create sis reactivation rename");
            }
            Some((n.clone(), super::profile_api::sortable_name_of(Some(&n))))
        }
        _ if found.user_name.is_none() => return fb("users#create sis reactivation unnamed user"),
        _ => None,
    };
    let channels = cdb::email_channels_by_update(pool, found.user_id).await?;
    let relink = if skip_registration && skip_confirmation {
        match channels.as_slice() {
            [] => None,
            [first, rest @ ..] => {
                if rest.first().is_some_and(|second| second.2 == first.2) {
                    return fb("users#create sis reactivation channel order");
                }
                Some(first.0)
            }
        }
    } else {
        None
    };
    if let Some(addr) = cc_addr {
        if channels.iter().any(|c| c.1.eq_ignore_ascii_case(addr)) {
            return fb("users#create sis reactivation existing channel");
        }
    }
    let roots = found.user_root_account_ids.clone().unwrap_or_default();
    let code = canvas_slug(None, 25);
    cdb::sis_reactivate(
        pool,
        &cdb::SisReactivationWrite {
            root_id,
            pseudonym_id: found.pseudonym_id,
            user_id: found.user_id,
            rename: rename.as_ref().map(|(n, s)| (n.as_str(), s.as_str())),
            relink_channel: relink,
            new_channel: cc_addr.map(|a| (a, code.as_str(), roots.as_slice())),
            now,
        },
    )
    .await?;
    // the new association's `update_root_account_ids_later`
    if canvas_db::settings::get(pool, "sync_root_account_ids_on_user_records").await?.is_none_or(|v| v == "true") {
        let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
            canvas_jobs::ruby::PerformableMethod::on_record("User", found.user_id, "update_root_account_ids")
                .sender(canvas_jobs::ruby::Sender::SelfObject),
        );
        let default_shard_id = canvas_db::default_shard_id(pool).await?;
        let opts = canvas_jobs::ruby::RubyOptions {
            max_attempts: 5,
            shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard_id),
            ..canvas_jobs::ruby::RubyOptions::default()
        };
        let mut conn = pool.acquire().await?;
        canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    let inc = vec!["locale".to_string(), "uuid".to_string()];
    let body = super::profile_api::user_json_value_by_id(call, me, found.user_id, root_id, &inc)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    Ok(call.json(body))
}
