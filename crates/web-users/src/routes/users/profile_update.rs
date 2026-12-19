//! `PUT /profile` (`profile#update`) from the profile settings form: the
//! user's names, time zone, locale, pronouns and email subscription, the
//! default email (`default_email_id`) and a password change (`pseudonym`).
//! jQuery's formSubmit sends it as an XHR POST with `_method=PUT`.

use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::users_profile_form as form_db;
use canvas_db::users_rows as db;
use canvas_policy::facts::Settings;
use indexmap::IndexMap;
use serde_json::{Map, Value, json};

use super::{Outcome, Perm, decode_prefs_hash, model_json, pref_hash_set};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use crate::AppState;
use crate::api::{self, Call, Fallback, Param};
use crate::routes::auth::crypto::{authlogic_hex_token, friendly_token, scrypt_encrypt, verify_pseudonym_password};
use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_hash};

/// Pseudonym#infer_auth_provider after successful local verification.
pub(super) async fn inferred_canvas_provider(call: &Call, account_id: i64, ids: &[i64]) -> Result<Option<i64>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let env = canvas_flags::Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let account = canvas_flags::Target::account(&env, account_id).await?;
    Ok(if env.feature_enabled(&account, "persist_inferred_authentication_providers").await? {
        ids.first().copied()
    } else {
        None
    })
}

/// Authlogic also runs `password=` to upgrade a verified legacy digest.
pub(super) async fn save_password(
    call: &Call,
    id: i64,
    plain: &str,
    inferred_provider: Option<i64>,
    login: Option<(&str, &str)>,
) -> Result<String, canvas_db::Error> {
    let salt = friendly_token(20);
    let crypted = scrypt_encrypt(plain, &salt);
    let persistence = authlogic_hex_token();
    form_db::set_pseudonym_password(
        call.ctx.app.db.default_pool(), id, &crypted, &salt, &persistence,
        inferred_provider, login, call.ctx.clock.now_naive(),
    ).await?;
    Ok(persistence)
}

/// `params[:user].permit(...)` in profile#update.
const PERMITTED: &[&str] = &[
    "name",
    "short_name",
    "sortable_name",
    "time_zone",
    "show_user_services",
    "gender",
    "avatar_image",
    "subscribe_to_emails",
    "locale",
    "bio",
    "birthdate",
    "pronouns",
    "pronunciation",
];

pub async fn profile_update(State(app): State<AppState>, req: Request) -> Response {
    profile_update_with(app, req, false).await
}

/// `POST /profile`: Rack's `_method` override of the PUT.
pub async fn profile_method_override(State(app): State<AppState>, req: Request) -> Response {
    profile_update_with(app, req, true).await
}

async fn profile_update_with(app: AppState, req: Request, overridden: bool) -> Response {
    let json_format = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let (parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    api::serve_json(app, req, move |call| async move {
        if overridden
            && !call.params.get("_method").is_some_and(|m| m.eq_ignore_ascii_case("put") || m.eq_ignore_ascii_case("patch"))
        {
            return Err(Fallback::method_override_or_no_route(call.params.get("_method")));
        }
        update(call, parts, json_format, xhr).await
    })
    .await
}

fn text<'a>(h: &'a IndexMap<String, Param>, k: &str) -> Option<&'a str> {
    h.get(k).and_then(Param::text)
}

async fn update(call: Call, parts: axum::http::request::Parts, json_format: bool, xhr: bool) -> Outcome {
    let headers = &parts.headers;
    let me = super::require_session_user(&call).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = db::find_user(pool, me).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    // `require_registered_user`
    if user.workflow_state != "registered" {
        if !json_format {
            return Err(Fallback::REGISTRATION_INCOMPLETE);
        }
        return Ok(call.error(api::ApiError::Json(
            StatusCode::UNAUTHORIZED,
            json!({ "status": "unauthorized", "message": "You need to confirm your email address before you can view this page" }),
        )));
    }
    // `reject_student_view_student`, `require_password_session`
    if crate::auth::is_fake_student(pool, me).await? {
        let mut res = crate::routes::modules::web_unauthorized(&call, json_format)?;
        super::profile_api::sync_fresh_session(&call, &mut res).await?;
        return Ok(res);
    }
    if call.ctx.session.as_ref().is_some_and(|s| s.used_remember_me_token) {
        let locale = super::profile_api::effective_locale(&call).await?;
        // `store_location` on a PUT reads the `Referer`
        let referer = headers.get(axum::http::header::REFERER).and_then(|v| v.to_str().ok());
        return super::password_session_redirect_call(&call, headers, referer, &locale);
    }
    let now = call.ctx.clock.now_naive();

    if call.params.get("privacy_notice").is_some_and(|s| !s.is_empty()) {
        let mut entries = decode_prefs_hash(user.preferences.as_deref())?;
        let ts = now.format("%Y-%m-%d %H:%M:%S UTC").to_string();
        pref_hash_set(&mut entries, "read_notification_privacy_info", Yaml::Str(ts));
        let encoded = yaml::encode(&Yaml::Hash(entries));
        db::update_user_preferences(pool, me, &encoded, now).await?;
        return Ok(StatusCode::ALREADY_REPORTED.into_response());
    }
    // write-safety-reset: the privacy branch above returns
    // user_params: Rails `permit(*PERMITTED)` drops non-scalar values; non-hash raises NoMethodError on `permit`
    let mut up: IndexMap<String, Param> = match call.params.value("user") {
        None | Some(Param::Null) => IndexMap::new(),
        Some(Param::Hash(h)) => h
            .iter()
            .filter(|(k, v)| PERMITTED.contains(&k.as_str()) && v.text().is_some())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        Some(other) => return Err(Fallback::no_method_on("permit", other)),
    };
    if !user_can_edit_name(pool, me).await? {
        for k in ["name", "short_name", "sortable_name"] {
            up.shift_remove(k);
        }
    }
    let root_settings = Settings::parse(
        canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id).await?.and_then(|a| a.settings).as_deref(),
    );
    let req_locale = super::profile_api::effective_locale(&call).await?;
    if let Some(s) = up.get("pronouns").and_then(Param::text) {
        let allowed = if root_settings.not_false("can_change_pronouns") {
            true
        } else if root_settings.truthy("can_add_pronouns") {
            // `admin?`: manage_courses_admin on the domain root account
            let root = AccountId(call.ctx.domain_root_account.id);
            let scope = GroupScope { users: vec![UserId(me)], accounts: vec![root], ..GroupScope::default() };
            let mut perm = Perm::load(&call, &scope).await?;
            perm.ask(|p| p.grants(p.account(root), Some(UserId(me)), "manage_courses_admin")).await?
        } else {
            false
        };
        let valid = s.trim().is_empty() || account_pronouns(&root_settings, &req_locale).iter().any(|a| a == s.trim());
        if !allowed || !valid {
            up.shift_remove("pronouns");
        }
    }
    // Strong parameters still permit these former attributes. User has no
    // writers for them, so assign_attributes raises before the save.
    if let Some(k) = PERMITTED.iter().find(|&&k| matches!(k, "gender" | "bio" | "birthdate" | "pronunciation") && up.contains_key(k)) {
        return Err(super::unknown_user_attribute(k));
    }

    // `@user.update(user_params)`, attribute by attribute
    let mut name = user.name.clone();
    let mut short_name = user.short_name.clone();
    let mut sortable = user.sortable_name.clone();
    let mut time_zone = user.time_zone.clone();
    let mut locale = user.locale.clone();
    let mut pronouns = user.pronouns.clone();
    let (old_subscribe, old_show) = form_db::form_preferences(pool, me).await?;
    let show_services = up.get("show_user_services").map_or(old_show, Param::ar_bool);
    // `permit(:avatar_image)` keeps only scalars. A scalar resets the image
    // unless it has been locked by an administrator.
    let clear_avatar = up.contains_key("avatar_image") && user.avatar_state.as_deref() != Some("locked")
        && (user.avatar_image_source.as_deref() != Some("no_pic") || user.avatar_image_url.is_some()
            || user.avatar_state.as_deref() != Some("approved"));
    let mut subscribe = old_subscribe;
    if let Some(s) = text(&up, "name") {
        if s == "User" {
            let fallback_short = text(&up, "short_name").filter(|v| !v.is_empty()).or(short_name.as_deref().filter(|v| !v.is_empty()));
            let fallback_email = if fallback_short.is_none() {
                form_db::primary_channel(pool, me).await?.map(|(_, p)| p)
            } else {
                None
            };
            name = Some(
                fallback_short
                    .map(str::to_string)
                    .or(fallback_email)
                    .unwrap_or_else(|| "User".to_string()),
            );
        } else {
            name = Some(s.to_string());
        }
    }
    if let Some(s) = text(&up, "short_name") {
        short_name = Some(s.to_string());
    }
    if let Some(s) = text(&up, "sortable_name") {
        sortable = Some(s.to_string());
    }
    if let Some(s) = text(&up, "time_zone") {
        time_zone = super::profile_api::stored_zone(s);
    }
    if let Some(s) = text(&up, "locale") {
        locale = if s.is_empty() { None } else { Some(s.to_string()) };
    }
    if let Some(s) = text(&up, "pronouns") {
        // `clean_pronouns`: blank is nil
        pronouns = (!s.trim().is_empty()).then(|| untranslate_pronoun(s.trim(), &req_locale));
    }
    if let Some(s) = text(&up, "subscribe_to_emails") {
        // ActiveModel boolean cast
        subscribe = match s {
            "" => None,
            "0" | "f" | "F" | "false" | "FALSE" | "off" | "OFF" => Some(false),
            _ => Some(true),
        };
    }
    // `validates :name, :short_name, :sortable_name, length: { maximum: 255 }`
    // runs before `before_save :infer_defaults`; `User#short_name` reads `super || name`.
    let mut val_errors = Map::new();
    let val_short = short_name.as_deref().or(name.as_deref());
    for (field, val) in [("name", name.as_deref()), ("short_name", val_short), ("sortable_name", sortable.as_deref())] {
        if val.is_some_and(|s| s.chars().count() > 255) {
            val_errors.insert(
                field.into(),
                json!([err(field, "too_long", "is too long (maximum is 255 characters)")]),
            );
        }
    }
    if !val_errors.is_empty() {
        let mut res = if json_format {
            call.json(json!({ "errors": val_errors }))
        } else {
            StatusCode::NO_CONTENT.into_response()
        };
        res = crate::routes::auth::login_redirect::cache_buster(xhr, res);
        attach_session_cookie(&call, headers, &mut res, None, None).await?;
        return Ok(res);
    }
    // `infer_defaults`: `User#short_name` returns `super || name`, so
    // `self.short_name ||= self.name` leaves a NULL column untouched.
    if short_name.as_deref() == Some("") {
        short_name = None;
    }
    if sortable.as_deref() == Some("") {
        sortable = None;
    }
    let name_changed = name != user.name;
    if sortable == user.sortable_name && name_changed {
        let (g, s, x) = canvas_serializers::user::name_parts(sortable.as_deref(), true);
        if [g, s, x].into_iter().flatten().collect::<Vec<_>>().join(" ") == user.name.clone().unwrap_or_default() {
            sortable = None;
        }
    }
    if sortable.is_none() {
        sortable = Some(canvas_serializers::user::last_name_first(name.as_deref(), user.sortable_name.as_deref(), true));
    }
    let now_vals: [(&str, bool); 9] = [
        ("name", name != user.name),
        ("short_name", short_name != user.short_name),
        ("sortable_name", sortable != user.sortable_name),
        ("time_zone", time_zone != user.time_zone),
        ("locale", locale != user.locale),
        ("pronouns", pronouns != user.pronouns),
        ("subscribe_to_emails", subscribe != old_subscribe),
        ("show_user_services", show_services != old_show),
        ("avatar_image", clear_avatar),
    ];
    // `changed` order: the params as assigned, then `infer_defaults`' writes
    let mut changed: Vec<&str> = Vec::new();
    for f in up.keys().map(String::as_str).chain(["short_name", "sortable_name"]) {
        if let Some((k, _)) = now_vals.iter().find(|(k, c)| *k == f && *c) {
            if !changed.contains(k) {
                changed.push(k);
            }
        }
    }
    // StickySisFields: the in-memory set is the stuck fields then the newly
    // changed sticky ones; the column is written sorted
    let mut stuck: Vec<String> =
        user.stuck_sis_fields.as_deref().unwrap_or("").split(',').filter(|f| !f.is_empty()).map(str::to_string).collect();
    for f in &changed {
        if ["name", "short_name", "sortable_name", "pronouns"].contains(f) && !stuck.iter().any(|s| s == f) {
            stuck.push(f.to_string());
        }
    }
    let stuck_json = stuck.clone();
    stuck.sort();

    let pw = password_change(&call, me).await?;
    let default_email = match call.params.get("default_email_id").filter(|s| !s.is_empty()) {
        None => None,
        // `.where(id: params[:default_email_id]).first`
        Some(raw) => match crate::api::find::where_id(raw) {
            Some(id) => form_db::active_email_channel(pool, me, id).await?,
            None => None,
        },
    };

    // the action reads `user.preferences` (`||= {}`), so a user without
    // them saves even with nothing else changed
    if !changed.is_empty() || user.preferences.is_none() {
        let stuck_col = stuck.join(",");
        form_db::update_user(
            pool,
            me,
            name.as_deref(),
            short_name.as_deref(),
            sortable.as_deref(),
            time_zone.as_deref(),
            locale.as_deref(),
            pronouns.as_deref(),
            subscribe,
            show_services,
            clear_avatar,
            user.preferences.as_deref().unwrap_or("--- {}\n"),
            (!stuck_col.is_empty()).then_some(stuck_col.as_str()).or(user.stuck_sis_fields.as_deref()),
            now,
        )
        .await?;
    }
    if let Some((cc_id, position)) = default_email {
        form_db::move_channel_to_top(pool, me, cc_id, position, now).await?;
    }

    let profile_url = format!("{}/about/{me}", call.origin);
    let mut new_persistence = None;
    if let Some(change) = &pw {
        if let Some(provider) = change.inferred_provider
            && !matches!(&change.outcome, PwOutcome::Change(..))
        {
            form_db::set_inferred_provider(pool, change.pseudonym_id, provider, now).await.map_err(Fallback::after_write)?;
        }
        match &change.outcome {
            PwOutcome::OldPasswordInvalid(unique_id) => {
                let msg = format!("Invalid old password for the login {unique_id}");
                if !json_format {
                    let mut res = crate::routes::auth::login_redirect::cache_buster(xhr, crate::redirect::found(&profile_url));
                    attach_session_cookie(&call, headers, &mut res, Some(("error", &msg)), None)
                        .await
                        .map_err(crate::api::Fallback::after_write)?;
                    return Ok(res);
                }
                let mut res = call.error(api::ApiError::Json(StatusCode::BAD_REQUEST, json!({ "errors": { "old_password": msg } })));
                res = crate::routes::auth::login_redirect::cache_buster(xhr, res);
                attach_session_cookie(&call, headers, &mut res, None, None)
                    .await
                    .map_err(crate::api::Fallback::after_write)?;
                return Ok(res);
            }
            PwOutcome::Invalid(errors) => {
                let err_msg = crate::i18n::t(&req_locale, "profile.errors.profile_update_failed", "Login failed to update", &[]);
                if !json_format {
                    let mut res = crate::routes::auth::login_redirect::cache_buster(xhr, crate::redirect::found(&profile_url));
                    attach_session_cookie(&call, headers, &mut res, Some(("error", &err_msg)), None)
                        .await
                        .map_err(crate::api::Fallback::after_write)?;
                    return Ok(res);
                }
                let mut res = call.error(api::ApiError::Json(StatusCode::BAD_REQUEST, json!({ "errors": errors })));
                res = crate::routes::auth::login_redirect::cache_buster(xhr, res);
                attach_session_cookie(&call, headers, &mut res, (!xhr).then_some(("error", err_msg.as_str())), None)
                    .await
                    .map_err(crate::api::Fallback::after_write)?;
                return Ok(res);
            }
            PwOutcome::Unchanged => {}
            PwOutcome::NotFound => {
                // The user and email updates may already have committed.
                let req = crate::page::Req::from_parts(call.ctx.clone(), &parts);
                return crate::page::error_pages::render_not_found(&req, None, headers, Default::default())
                    .await
                    .map_err(Fallback::after_write);
            }
            PwOutcome::Raised(e) => {
                return Err(Fallback::after_write(crate::after_write::RubyError {
                    class: "Net::IMAP::StringPrep::ProhibitedCodepoint",
                    message: format!("String contains a prohibited codepoint: {}", e.0),
                }));
            }
            PwOutcome::Change(plain, login) => {
                let persistence = save_password(
                    &call, change.pseudonym_id, plain, change.inferred_provider,
                    login.as_ref().map(|(id, norm)| (id.as_str(), norm.as_str())),
                ).await.map_err(Fallback::after_write)?;
                new_persistence = Some((change.pseudonym_id, persistence));
            }
        }
    }

    let notice = crate::i18n::t(&req_locale, "profile.notices.updated_profile", "Settings successfully updated", &[]);
    let mut res = if json_format {
        let body = profile_json(&call, me, &stuck_json, &req_locale)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        call.json(body)
    } else {
        crate::redirect::found(&profile_url)
    };
    res = crate::routes::auth::login_redirect::cache_buster(xhr, res);
    let flash = (!xhr).then_some(("notice", notice.as_str()));
    attach_session_cookie(&call, headers, &mut res, flash, new_persistence)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    Ok(res)
}

async fn attach_session_cookie(
    call: &Call,
    headers: &HeaderMap,
    res: &mut Response,
    flash: Option<(&str, &str)>,
    new_persistence: Option<(i64, String)>,
) -> Result<(), Fallback> {
    let key = &call.ctx.app.cookie_key;
    let now_ts = call.ctx.clock.now().timestamp();
    let fresh_session = call.ctx.session_cookie.is_none()
        && call.ctx.login.as_ref().is_some_and(|l| matches!(l.source, crate::auth::Source::Session));
    let mut sess = if call.ctx.session_cookie.is_some() {
        SessionHash::from_headers_with_expiry(key, headers, now_ts, call.ctx.session_expire_after)
    } else {
        SessionHash::from_ctx(&call.ctx)
    };
    let mut write = false;
    if fresh_session && let Some(l) = &call.ctx.login {
        let base = crate::session_sync::global_base(call.ctx.app.db.default_pool()).await?;
        let gid = base + l.real.as_ref().map_or(l.user.id, |r| r.user.id);
        sess.set_i64("user_id", gid);
        write = true;
    }
    if let Some((ps_id, persistence)) = new_persistence
        && (sess.get_i64("pseudonym_credentials_id") == Some(ps_id)
            || (sess.get_i64("pseudonym_credentials_id").is_none()
                && call.ctx.login.as_ref().is_some_and(|l| {
                    l.real.is_none() && matches!(l.source, crate::auth::Source::Session)
                        && l.pseudonym.as_ref().is_some_and(|p| p.id == ps_id)
                })))
    {
        sess.set_i64("pseudonym_credentials_id", ps_id);
        sess.set_str("pseudonym_credentials", &persistence);
        write = true;
    }
    if let Some((kind, msg)) = flash {
        sess.set(
            "flash",
            marshal_hash(vec![
                ("discard", SessionVal::Array(Vec::new())),
                ("flashes", marshal_hash(vec![(kind, SessionVal::str_utf8(msg))])),
            ]),
        );
        write = true;
    }
    if write {
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
    }
    Ok(())
}

/// `@user.as_json(methods: :avatar_url, include: {communication_channel:
/// {only: [:id, :path]}, pseudonym: {only: [:id, :unique_id]}})`.
async fn profile_json(call: &Call, me: i64, stuck_json: &[String], eff_locale: &str) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let user = db::find_user(pool, me).await?.ok_or(Fallback::NOT_FOUND)?;
    let stuck: Vec<&str> = stuck_json.iter().map(String::as_str).collect();
    let Value::Object(mut wrapped) = model_json::user(pool, &crate::routes::calendar::tz::CalTz::utc(), me, &stuck, false).await? else {
        unreachable!("model_json::user wraps an object");
    };
    let Some(Value::Object(mut m)) = wrapped.remove("user") else {
        unreachable!("model_json::user wraps an object");
    };
    // `User#locale` returns nil when not an available locale
    if let Some(l) = user.locale.as_deref()
        && !crate::api::locale::available(l)
    {
        m.insert("locale".into(), Value::Null);
    }
    // `avatar_url` with no request: a set image, else the fallback on HostUrl
    let host = crate::routes::modules::default_host(&call.ctx).unwrap_or_else(|| "localhost".into());
    let host_origin = format!("{}://{host}", crate::routes::context_pages::protocol(call.ctx.app.test_mode));
    let avatar = match (user.avatar_image_url.as_deref(), user.avatar_image_source.as_deref()) {
        (Some(url), Some("attachment" | "external")) => {
            if super::profile_api::file_association_access_any_ctx(&call.ctx, me).await? {
                canvas_serializers::avatar::avatar_location(me, url).unwrap_or_else(|| url.to_string())
            } else {
                url.to_string()
            }
        }
        (Some(url), _) => url.to_string(),
        (None, Some("gravatar")) => {
            let email = form_db::primary_channel(pool, me).await?.map(|(_, p)| p);
            canvas_serializers::avatar::gravatar_url(email.as_deref(), 50, None, &host_origin)
        }
        (None, _) => format!("{host_origin}/images/messages/avatar-50.png"),
    };
    m.insert("avatar_url".into(), json!(avatar));
    // `time_zone_attribute` serializes the zone as its tzinfo name
    if let Some(tz) = user.time_zone.as_deref() {
        m.insert("time_zone".into(), json!(crate::time_parse::tzinfo_name(tz)));
    }
    // `User#pronouns` reads nil unless the root account allows pronouns
    let root_settings = Settings::parse(
        canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id).await?.and_then(|a| a.settings).as_deref(),
    );
    // `I18n.locale` as the request inferred it, before the save
    let shown = user
        .pronouns
        .as_deref()
        .filter(|_| root_settings.truthy("can_add_pronouns"))
        .map(|p| crate::i18n::pronouns(&eff_locale, p));
    m.insert("pronouns".into(), json!(shown));
    // a nil has_one include is left out
    if let Some((id, path)) = form_db::primary_channel(pool, me).await? {
        m.insert("communication_channel".into(), json!({ "id": id, "path": path }));
    }
    if let Some((id, uid)) = form_db::primary_pseudonym(pool, me).await? {
        m.insert("pseudonym".into(), json!({ "id": id, "unique_id": uid }));
    }
    let mut out = Map::new();
    out.insert("user".into(), Value::Object(m));
    Ok(Value::Object(out))
}

/// `user_can_edit_name?`: any active login's account allows it (or none).
async fn user_can_edit_name(pool: &canvas_db::PgPool, me: i64) -> Result<bool, Fallback> {
    let settings = form_db::active_login_account_settings(pool, me).await?;
    Ok(settings.is_empty() || settings.iter().any(|s| Settings::parse(s.as_deref()).not_false("users_can_edit_name")))
}

/// `Account#pronouns`: empty unless the root allows pronouns.
pub(super) fn account_pronouns(s: &Settings, locale: &str) -> Vec<String> {
    if !s.truthy("can_add_pronouns") {
        return Vec::new();
    }
    match s.get("pronouns") {
        Some(yaml_rust2::Yaml::Array(arr)) => {
            arr.iter().filter_map(|v| v.as_str().map(|p| crate::i18n::pronouns(locale, p))).collect()
        }
        _ => ["she_her", "he_him", "they_them"]
            .into_iter()
            .map(|p| crate::i18n::pronouns(locale, p))
            .collect(),
    }
}

pub(super) fn untranslate_pronoun(s: &str, locale: &str) -> String {
    for key in ["she_her", "he_him", "they_them"] {
        if crate::i18n::pronouns(locale, key) == s {
            return key.to_string();
        }
    }
    s.to_string()
}

struct PwChange {
    pseudonym_id: i64,
    /// `infer_auth_provider`'s immediate save after a good old password.
    inferred_provider: Option<i64>,
    outcome: PwOutcome,
}

enum PwOutcome {
    NotFound,
    OldPasswordInvalid(String),
    Invalid(Map<String, Value>),
    Unchanged,
    Change(String, Option<(String, String)>),
    /// `Pseudonym.normalize` raising on the new login.
    Raised(crate::routes::auth::crypto::ProhibitedCodepoint),
}

fn err(attr: &str, ty: &str, message: &str) -> Value {
    json!({ "attribute": attr, "message": message, "type": ty })
}

/// The login fields permitted by `handle_profile_update`.
async fn password_change(call: &Call, me: i64) -> Result<Option<PwChange>, Fallback> {
    use crate::routes::auth::pseudonyms::{LEGACY_AUTH_TYPES, TAKEN, unique_id_errors};
    let Some(p) = call.params.value("pseudonym") else {
        return Ok(None);
    };
    let Param::Hash(h) = p else {
        return if matches!(p, Param::Null | Param::Bool(false)) { Ok(None) } else { Err(Fallback::no_method_on("permit", p)) };
    };
    let change_password = text(h, "change_password");
    let old_password = text(h, "old_password").unwrap_or("");
    let Some(pid_raw) = text(h, "password_id").filter(|_| change_password.is_some()) else {
        // no pseudonym_to_update: password params are dropped, nothing saves
        return Ok(None);
    };
    let pool = call.ctx.app.db.default_pool();
    // `@user.pseudonyms.find(params[:pseudonym][:password_id])`
    let pid = crate::api::find::find_id(pid_raw)?.unwrap_or(0);
    let Some(ps) = form_db::user_pseudonym(pool, me, pid).await? else {
        // `@user.pseudonyms.find` raises after the user update saved
        return Ok(Some(PwChange { pseudonym_id: pid, inferred_provider: None, outcome: PwOutcome::NotFound }));
    };
    let login = text(h, "unique_id").filter(|id| *id != ps.unique_id);
    // `valid_arbitrary_credentials?(old_password)`
    let mut inferred_provider = None;
    let valid_old = if change_password != Some("1") || ps.workflow_state != "active" || old_password.trim().is_empty() {
        false
    } else {
        let ldap = if ps.auth_type.as_deref() == Some("ldap") || ps.authentication_provider_id.is_none() {
            let row = canvas_db::auth_rows::find_pseudonym_by_id(pool, ps.id).await?.ok_or(Fallback::NOT_FOUND)?;
            crate::routes::auth::ldap_provider_for_password(&call.ctx, &row, old_password).await?
        } else {
            None
        };
        let canvas_ids = form_db::active_provider_ids(pool, ps.account_id, "canvas").await?;
        let passwordable = match ps.auth_type.as_deref() {
            Some("canvas") => true,
            Some(_) => false,
            None => !canvas_ids.is_empty(),
        };
        if let Some(id) = ldap {
            inferred_provider = ps.authentication_provider_id.is_none().then_some(id);
            true
        } else if !passwordable {
            false
        } else {
            let (ok, _) = verify_pseudonym_password(
                ps.crypted_password.as_deref().unwrap_or_default(),
                ps.password_salt.as_deref().unwrap_or_default(),
                ps.sis_ssha.as_deref(),
                ps.password_auto_generated == Some(true),
                old_password,
            );
            if ok && ps.authentication_provider_id.is_none() {
                inferred_provider = inferred_canvas_provider(call, ps.account_id, &canvas_ids).await?;
            }
            ok
        }
    };
    let outcome = if change_password == Some("1") && !valid_old {
        PwOutcome::OldPasswordInvalid(ps.unique_id.clone())
    } else if login.is_none() && (!valid_old || (!h.contains_key("password") && !h.contains_key("password_confirmation"))) {
        PwOutcome::Unchanged
    } else {
        // `update(password:, password_confirmation:)` with require_password
        let pw = if valid_old { text(h, "password").unwrap_or("") } else { "" };
        let conf = if valid_old { text(h, "password_confirmation") } else { None };
        let mut errors = Map::new();
        let login = if let Some(id) = login {
            // the login's validation raises after the user update saved
            let norm = match crate::routes::auth::crypto::normalize_unique_id(id) {
                Ok(norm) => norm,
                Err(e) => return Ok(Some(PwChange { pseudonym_id: pid, inferred_provider, outcome: PwOutcome::Raised(e) })),
            };
            let provider = ps.authentication_provider_id.or(inferred_provider);
            let legacy = inferred_provider.is_some() || ps.auth_type.as_deref().is_some_and(|t| LEGACY_AUTH_TYPES.contains(&t));
            if canvas_db::auth_rows::exists_pseudonym_unique_id(pool, ps.account_id, &norm, provider, legacy, Some(pid)).await? {
                errors.insert("unique_id".into(), json!([err("unique_id", "taken", TAKEN)]));
                return Ok(Some(PwChange { pseudonym_id: pid, inferred_provider, outcome: PwOutcome::Invalid(errors) }));
            }
            let invalid: Vec<_> = unique_id_errors(id).into_iter().map(|(attr, message, kind)| {
                err(attr, kind.unwrap_or(&message), &message)
            }).collect();
            if !invalid.is_empty() {
                errors.insert("unique_id".into(), Value::Array(invalid));
            }
            Some((id.to_owned(), norm))
        } else {
            None
        };
        let mut conf_errs = Vec::new();
        if conf.is_some_and(|c| c != pw) {
            conf_errs.push(err("password_confirmation", "confirmation", "doesn't match Password"));
        }
        if conf.is_none_or(str::is_empty) {
            conf_errs.push(err("password_confirmation", "blank", "can't be blank"));
        }
        if !conf_errs.is_empty() {
            errors.insert("password_confirmation".into(), Value::Array(conf_errs));
        }
        let account = canvas_db::auth_rows::find_account(pool, ps.account_id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        if let Some(codes) = crate::routes::auth::validate_password_policy(&call.ctx, &account, pw).await? {
            errors.insert("password".into(), Value::Array(codes.iter().map(|c| err("password", c, c)).collect()));
        }
        if errors.is_empty() { PwOutcome::Change(pw.to_string(), login) } else { PwOutcome::Invalid(errors) }
    };
    Ok(Some(PwChange { pseudonym_id: ps.id, inferred_provider, outcome }))
}
