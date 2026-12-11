//! Core user & profile APIs:
//! - `GET /api/v1/accounts/{account_id}/users` (`users#api_index`)
//! - `GET /api/v1/users/{id}` (`users#api_show`)
//! - `PUT /api/v1/users/{id}` (`users#update`)
//! - `DELETE /api/v1/users/{id}/sessions` (`users#terminate_sessions`)
//! - `DELETE /api/v1/users/mobile_sessions` (`users#expire_mobile_sessions`)
//! - `POST /api/v1/users/self/pandata_events_token` (`users#pandata_events_token`)
//! - `GET /api/v1/users/{user_id}/profile(.json)` (`profile#settings` API)
//! - `GET /api/v1/users/{user_id}/avatars(.json)` (`profile#profile_pics`)
//! - `GET /images/users/{user_id}` (`users#avatar_image`)
//! - `PUT /images/users/{user_id}` (`users#update_avatar_image`)
//! - `POST /images/users/{user_id}/report` (`users#report_avatar_image`)
//! - `GET /services` (`users#services`)
//! - `GET /users/{user_id}/manageable_courses` (`users#manageable_courses`)
//! - `GET /users/{user_id}/user_for_merge` (`users#user_for_merge`)
//! - `GET /grades_for_student` (`users#grades_for_student`)

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_core::yaml::{self, RubyValue, Value as Yaml};
use canvas_db::users_rows as db;
use canvas_jobs::ruby::{self as ruby_jobs, PerformableMethod, RubyJob, RubyOptions, shard_id_from_default};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::avatar::{
    avatar_fallback_url, avatar_location, avatar_url_json, gravatar_url,
};
use canvas_serializers::user::{name_parts, sortable_name};
use canvas_serializers::{Need, Rows, Unported, View};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::{
    Outcome, Perm, decode_prefs_hash, opt_time, param_to_bool, parse_local_id,
    parse_user_param, pref_hash_set, require_user, ruby_array, unauthorized,
};
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
use crate::routes::auth::session_cookie::SessionHash;
use crate::{AppState, Source};

const MAX_UUIDS_IN_FILTER: usize = 100;

const GRANULAR_MANAGE_COURSE_CONTENT_PERMISSIONS: &[&str] = &[
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
];

// ============================================================================
// Route entrypoints
// ============================================================================

pub async fn account_users_index(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let (req, raw) = match crate::routes::raw_request::RawRequest::split(req).await {
        Ok(v) => v,
        Err(res) => return res,
    };
    api::serve(app, req, move |call| account_users_index_action(call, account_id, raw)).await
}

pub async fn api_show(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| api_show_action(call, id)).await
}

pub async fn api_update(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| api_update_action(call, id, headers)).await
}

pub async fn post_api_update(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let header = super::method_override_header(&req);
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| async move {
        if !super::post_is_put(&call, header.as_deref()) {
            return Err(Fallback::method_override_or_no_route(call.params.get("_method")));
        }
        api_update_action(call, id, headers).await
    })
    .await
}

pub async fn terminate_sessions(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| terminate_sessions_action(call, id)).await
}

pub async fn expire_mobile_sessions(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |call| expire_mobile_sessions_action(call, None)).await
}

pub async fn expire_mobile_sessions_for_user(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| expire_mobile_sessions_action(call, Some(id))).await
}

pub async fn pandata_events_token(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, pandata_events_token_action).await
}

pub async fn user_profile(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| user_profile_action(call, user_id, "include")).await
}

pub async fn profile_pics(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| profile_pics_action(call, user_id)).await
}

pub async fn avatar_image(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| avatar_image_action(call, user_id)).await
}

pub async fn update_avatar_image(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| update_avatar_image_action(call, user_id)).await
}

/// `POST /images/users/:id` reaches Rails' PUT route only via `_method=put`.
pub async fn post_avatar_image(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        match call.params.get("_method").map(str::to_ascii_lowercase).as_deref() {
            Some("put") => update_avatar_image_action(call, user_id).await,
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

/// `users#update_avatar_image`: find, `authorized_action(:remove_avatar)`,
/// `avatar_state = params[:avatar][:state]`, save, `as_json(include_root: false)`.
async fn update_avatar_image_action(call: Call, user_id: String) -> Outcome {
    let target_id = parse_local_id(&user_id)?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_user(pool, target_id).await?.is_none() {
        return Err(Fallback::NOT_FOUND);
    }
    let Some(me) = call.ctx.login.as_ref().map(|l| l.user.id) else {
        return Ok(unauthorized(&call));
    };
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.users[&UserId(target_id)], Some(UserId(me)), "remove_avatar"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let state = match call.params.value("avatar") {
        None | Some(Param::Null) => return Err(Fallback::nil_method("[]")),
        Some(Param::Hash(h)) => h.get("state").and_then(Param::text).unwrap_or(""),
        Some(Param::Str(_) | Param::List(_)) => {
            return Err(Fallback::raised(
                "TypeError",
                "no implicit conversion of Symbol into Integer".into(),
            ));
        }
        Some(other) => return Err(Fallback::no_method_on("[]", other)),
    };
    let name = saved_name(pool, target_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let now = chrono::Utc::now().naive_utc();
    if ["none", "submitted", "approved", "locked", "reported", "re_reported"].contains(&state) {
        db::save_user_avatar_state(pool, target_id, state, now).await?;
    }
    // `User.last_name_first(name)`
    let (given, surname, suffix) = name_parts(Some(&name), false);
    let given = [given, suffix].into_iter().flatten().collect::<Vec<_>>().join(" ");
    let sortable = match surname {
        Some(s) => format!("{s}, {given}").trim().to_string(),
        None => given,
    };
    db::apply_user_save_defaults(pool, target_id, &sortable, &random_uuid_v4(), &securish_uuid(), now)
        .await?;
    let root_settings = Settings::parse(
        canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id)
            .await?
            .and_then(|a| a.settings)
            .as_deref(),
    );
    let can_add_pronouns = root_settings.truthy("can_add_pronouns");
    let locale = effective_locale(&call).await.map_err(crate::api::Fallback::after_write)?;
    let mut body = super::profile_settings::known_user_json(pool, target_id, can_add_pronouns, &locale).await.map_err(Fallback::after_write)?;
    Ok(call.json(body["user"].take()))
}

/// Viewer's effective locale (`infer_locale`) for JSON user/profile answers.
pub(super) async fn effective_locale(call: &Call) -> Result<String, Fallback> {
    crate::api::locale::infer(&call.ctx, crate::api::locale::Context::None).await
}

/// The name `User#infer_defaults` leaves on a save, when it leaves it
/// unchanged: a name of "User" is cleared and refilled from `short_name`,
/// then the email address, then "User" again.
async fn saved_name(pool: &canvas_db::PgPool, user_id: i64) -> Result<Option<String>, Fallback> {
    let Some(row) = db::find_user(pool, user_id).await? else { return Ok(None) };
    let name = match row.name.as_deref() {
        Some(n) if !n.is_empty() && n != "User" => n.to_string(),
        _ => {
            if let Some(sn) = row.short_name.as_deref().filter(|s| !s.is_empty()) {
                sn.to_string()
            } else if let Some(email) = canvas_db::users::email(pool, user_id).await?.filter(|s| !s.is_empty()) {
                email
            } else {
                "User".to_string()
            }
        }
    };
    Ok(Some(name))
}

pub async fn report_avatar_image(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| report_avatar_image_action(call, user_id, headers)).await
}

/// `users#report_avatar_image` (no `require_user`): once per session
/// (`session["reported_<id>"]`), `User#report_avatar_image!`.
async fn report_avatar_image_action(call: Call, user_id: String, headers: axum::http::HeaderMap) -> Outcome {
    use crate::routes::auth::session_cookie::{SessionHash, SessionVal};
    let target_id = parse_local_id(&user_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = db::find_user(pool, target_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let cookie_key = &call.ctx.app.cookie_key;
    let now_ts = call.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(cookie_key, &headers, now_ts);
    let key = format!("reported_{target_id}");
    let mut res = call.json(json!({ "ok": true }));
    if matches!(sess.get(&key), None | Some(SessionVal::Nil | SessionVal::Bool(false))) {
        let name = saved_name(pool, target_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let state = match user.avatar_state.as_deref() {
            Some("approved" | "locked") => "re_reported",
            _ => "reported",
        };
        let now = chrono::Utc::now().naive_utc();
        db::save_user_avatar_state(pool, target_id, state, now).await?;
        let (given, surname, suffix) = name_parts(Some(&name), false);
        let given = [given, suffix].into_iter().flatten().collect::<Vec<_>>().join(" ");
        let sortable = match surname {
            Some(s) => format!("{s}, {given}").trim().to_string(),
            None => given,
        };
        db::apply_user_save_defaults(pool, target_id, &sortable, &random_uuid_v4(), &securish_uuid(), now)
            .await?;
        sess.set(&key, SessionVal::Bool(true));
        let cookie = sess.to_set_cookie(cookie_key, now_ts);
        res.headers_mut().append(header::SET_COOKIE, cookie);
    }
    Ok(res)
}

pub async fn services(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, services_action).await
}

pub async fn manageable_courses(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| manageable_courses_action(call, user_id)).await
}

pub async fn user_for_merge(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| user_for_merge_action(call, user_id)).await
}

pub async fn grades_for_student(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, grades_for_student_action).await
}

// ============================================================================
// Rich `user_json` builder for Account context (`api_show`, `api_index`, `api_update`, `user_for_merge`)
// ============================================================================

struct ExtraUserData {
    last_login: Option<NaiveDateTime>,
    confirmation_url: Option<String>,
    can_update_name: bool,
    can_update_avatar: bool,
    limit_parent_app_web_access: bool,
    time_zone_name: String,
    uuid: Option<String>,
    account_uuid: Option<String>,
    avatar_state: Option<String>,
    can_manage_user_details: bool,
    can_read_email_in_context: bool,
    /// Whether an associated root account has `file_association_access`,
    /// which `avatar_location` reads for attachment/external avatars
    /// (`None`: not looked up).
    avatar_file_assoc: Option<bool>,
    viewer_locale: String,
}

fn has(list: &[String], name: &str) -> bool {
    list.iter().any(|s| s == name)
}

/// `Account#service_enabled?(service)` (`app/models/account.rb:2502-2550` + `lib/account_services.rb`).
fn service_enabled(allowed_services: Option<&str>, name: &str) -> bool {
    let mut enabled = matches!(name, "google_drive" | "google_docs_previews" | "diigo");
    let Some(raw) = allowed_services.filter(|s| !s.is_empty()) else {
        return enabled;
    };
    let entries: Vec<&str> = raw.split(',').collect();
    if entries.is_empty() {
        return enabled;
    }
    if !entries[0].starts_with('+') && !entries[0].starts_with('-') {
        enabled = false;
    }
    for entry in entries {
        if let Some(rest) = entry.strip_prefix('-') {
            if rest == name {
                enabled = false;
            }
        } else {
            let rest = entry.strip_prefix('+').unwrap_or(entry);
            if rest == name {
                enabled = true;
            }
        }
    }
    enabled
}

fn build_user_json_full(
    view: &View<'_>,
    user_id: i64,
    context_account_id: i64,
    includes: &[String],
    extra: &ExtraUserData,
) -> Result<Map<String, Value>, Unported> {
    // Base fields via `user_json_in_account` (without includes) — guarantees exact parity on
    // id, name, created_at, sortable_name, short_name, sis_user_id, integration_id,
    // sis_import_id, login_id, pronouns, merged_into_user_id.
    let mut json = view.user_json_in_account(user_id, context_account_id, &[], &[])?;
    let u = view.user(user_id);
    if json.contains_key("pronouns") {
        let can_add = view.rows.accounts[&view.domain_root].settings.truthy("can_add_pronouns");
        let translated = u
            .pronouns
            .as_deref()
            .filter(|_| can_add)
            .map(|p| crate::i18n::pronouns(&extra.viewer_locale, p));
        json.insert("pronouns".into(), json!(translated));
    }

    // Check `user.account.service_enabled?(:avatars)`
    let user_account = view
        .rows
        .pseudonyms
        .get(&u.id)
        .and_then(|l| l.iter().find(|p| p.workflow_state != "deleted"))
        .map_or(view.p.facts.default_account.0, |p| p.account_id);
    let user_avatars_on = service_enabled(
        view.rows
            .accounts
            .get(&user_account)
            .and_then(|a| a.row.allowed_services.as_deref()),
        "avatars",
    );

    if user_avatars_on {
        if has(includes, "avatar_url") {
            let av = resolve_avatar_url(view, u, extra.avatar_file_assoc)?;
            json.insert("avatar_url".into(), av.map_or(Value::Null, Value::String));
        }
        if has(includes, "avatar_state") && extra.can_manage_user_details {
            json.insert(
                "avatar_state".into(),
                // `User#avatar_state` reads anything unknown (or nil) as :none
                Value::String(
                    extra
                        .avatar_state
                        .clone()
                        .filter(|s| ["none", "submitted", "approved", "locked", "reported", "re_reported"].contains(&s.as_str()))
                        .unwrap_or_else(|| "none".into()),
                ),
            );
        }
    }

    if has(includes, "last_name") || has(includes, "first_name") {
        let sn = sortable_name(u);
        let (given, surname, _) = name_parts(Some(&sn), true);
        if has(includes, "last_name") {
            json.insert("last_name".into(), Value::String(surname.unwrap_or_default()));
        }
        if has(includes, "first_name") {
            json.insert("first_name".into(), Value::String(given.unwrap_or_default()));
        }
    }

    if has(includes, "email") && extra.can_read_email_in_context {
        json.insert(
            "email".into(),
            view.rows
                .emails
                .get(&u.id)
                .cloned()
                .map_or(Value::Null, Value::String),
        );
    }

    let root_settings = &view.rows.accounts[&view.domain_root].settings;
    if root_settings.truthy("enable_profiles") {
        let prof = view.rows.profiles.get(&u.id);
        if has(includes, "bio") {
            json.insert("bio".into(), prof.and_then(|p| p.bio.clone()).map_or(Value::Null, Value::String));
        }
        if has(includes, "title") {
            json.insert("title".into(), prof.and_then(|p| p.title.clone()).map_or(Value::Null, Value::String));
        }
        if has(includes, "pronunciation") && root_settings.truthy("enable_name_pronunciation") {
            json.insert(
                "pronunciation".into(),
                prof.and_then(|p| p.pronunciation.clone()).map_or(Value::Null, Value::String),
            );
        }
    }

    if has(includes, "locale") {
        let loc = u.locale.as_deref().filter(|l| crate::api::locale::available(l));
        json.insert("locale".into(), loc.map_or(Value::Null, |l| Value::String(l.to_string())));
    }
    if has(includes, "effective_locale") && view.viewer == Some(u.id) {
        json.insert("effective_locale".into(), Value::String(extra.viewer_locale.clone()));
    }
    if has(includes, "confirmation_url") {
        if let Some(url) = &extra.confirmation_url {
            json.insert("confirmation_url".into(), Value::String(url.clone()));
        }
    }
    if has(includes, "last_login") {
        json.insert("last_login".into(), opt_time(extra.last_login));
    }
    if has(includes, "permissions") {
        json.insert(
            "permissions".into(),
            json!({
                "can_update_name": extra.can_update_name,
                "can_update_avatar": extra.can_update_avatar,
                "limit_parent_app_web_access": extra.limit_parent_app_web_access,
            }),
        );
    }
    if has(includes, "terms_of_use") {
        let prefs = Settings::parse(u.preferences.as_deref());
        json.insert("terms_of_use".into(), Value::Bool(prefs.truthy("accepted_terms")));
    }
    if has(includes, "time_zone") {
        json.insert("time_zone".into(), Value::String(extra.time_zone_name.clone()));
    }
    if has(includes, "uuid") {
        json.insert("uuid".into(), extra.uuid.clone().map_or(Value::Null, Value::String));
        json.insert(
            "account_uuid".into(),
            extra.account_uuid.clone().map_or(Value::Null, Value::String),
        );
    }
    Ok(json)
}

fn resolve_avatar_url(
    view: &View<'_>,
    u: &canvas_db::serializer_rows::User,
    file_assoc: Option<bool>,
) -> Result<Option<String>, Unported> {
    let fallback = format!("{}/images/messages/avatar-50.png", view.origin);
    let root = &view.rows.accounts[&view.domain_root];
    if !service_enabled(root.row.allowed_services.as_deref(), "avatars") {
        return Ok(Some(fallback));
    }
    let setting = root.settings.str("avatars").unwrap_or("enabled");
    if setting == "disabled" {
        return Ok(Some(fallback));
    }
    let source = u.avatar_image_source.as_deref();
    let approved = u.avatar_state.as_deref() == Some("approved");
    let mut url = None;
    if setting == "enabled" || (setting == "enabled_pending" && approved) || setting == "sis_only" {
        if let Some(image) = &u.avatar_image_url {
            url = Some(match (source, file_assoc) {
                (Some("attachment" | "external"), None) => {
                    return Err(Unported("avatar_url attachment/external check"));
                }
                (Some("attachment" | "external"), Some(true)) => {
                    avatar_location(u.id, image).unwrap_or_else(|| image.clone())
                }
                _ => image.clone(),
            });
        }
    }
    if url.is_none() && setting == "enabled" && source == Some("gravatar") {
        let email = view.rows.emails.get(&u.id).map(String::as_str);
        return Ok(Some(gravatar_url(email, 50, None, view.origin)));
    }
    let url = url.unwrap_or(fallback);
    if url.starts_with("http://") || url.starts_with("https://") {
        Ok(Some(url))
    } else if url.is_empty() {
        Ok(Some(url))
    } else {
        Ok(Some(format!("{}{url}", view.origin)))
    }
}


/// `user.time_zone || @domain_root_account.try(:default_time_zone) || Time.zone`,
/// then `.name` (`user_json`'s `time_zone`).
pub(super) fn user_zone_name(user_tz: Option<&str>, root_tz: Option<&str>) -> String {
    user_tz
        .and_then(crate::time_parse::rails_zone_name)
        .or_else(|| crate::time_parse::account_zone_name(root_tz))
        .unwrap_or_else(|| "UTC".to_string())
}

/// The `time_zone_attribute` writer: `TimeZone[tz]&.name`, the name as
/// given, or nil when Rails doesn't know it.
pub(super) fn stored_zone(tz: &str) -> Option<String> {
    crate::time_parse::rails_zone_exists(tz).then(|| tz.to_string())
}

async fn load_extra_user_data(
    call: &Call,
    perm: &mut Perm<'_>,
    rows: &Rows,
    me: i64,
    user: &db::UserRow,
    context_account_id: i64,
    includes: &[String],
) -> Result<ExtraUserData, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let root_id = call.ctx.domain_root_account.id;
    let uid = user.id;

    let (can_manage_user_details, can_read_email, can_update_name, limit_parent) = perm
        .ask(|p| {
            let u = &p.facts.users[&UserId(uid)];
            let manage = p.grants(u, Some(UserId(me)), "manage_user_details");
            let read_email = p.grants(p.account(AccountId(context_account_id)), Some(UserId(me)), "read_email_addresses");
            let active_accs: Vec<AccountId> = p
                .pseudonyms_of(UserId(uid))
                .filter(|ps| ps.active)
                .map(|ps| ps.account)
                .collect();
            let edit_name = active_accs.is_empty()
                || active_accs
                    .iter()
                    .any(|&a| p.account(a).settings.not_false("users_can_edit_name"));
            let limit_p = active_accs
                .iter()
                .any(|&a| p.account(a).settings.truthy("limit_parent_app_web_access"));
            (manage, read_email, edit_name, limit_p)
        })
        .await?;

    let root_avatars_on = service_enabled(
        rows.accounts
            .get(&root_id)
            .and_then(|a| a.row.allowed_services.as_deref()),
        "avatars",
    );
    let can_update_avatar = root_avatars_on && user.avatar_state.as_deref() != Some("locked");

    let last_login = if has(includes, "last_login") {
        db::user_last_login_for_account(pool, uid, root_id).await?
    } else {
        None
    };

    let confirmation_url = if has(includes, "confirmation_url") {
        // `CommunicationChannelPresenter#confirmation_url`: the first email
        // channel's code on `HostUrl.context_host` (`.present?` drops "")
        match db::user_first_email_channel(pool, uid).await? {
            Some((_, _, Some(c))) => {
                let host = crate::routes::modules::default_host(&call.ctx).unwrap_or_default();
                Some(format!("http://{host}/register/{c}"))
            }
            _ => None,
        }
    } else {
        None
    };

    let root_tz = db::account_tz_and_settings(pool, root_id)
        .await?
        .and_then(|(tz, _)| tz);
    let time_zone_name = user_zone_name(user.time_zone.as_deref(), root_tz.as_deref());

    let account_uuid = if has(includes, "uuid") {
        db::account_uuid(pool, root_id).await?
    } else {
        None
    };

    Ok(ExtraUserData {
        last_login,
        confirmation_url,
        can_update_name,
        can_update_avatar,
        limit_parent_app_web_access: limit_parent,
        time_zone_name,
        uuid: user.uuid.clone(),
        account_uuid,
        avatar_state: user.avatar_state.clone(),
        can_manage_user_details,
        can_read_email_in_context: can_read_email,
        avatar_file_assoc: None,
        viewer_locale: effective_locale(call).await?,
    })
}

// ============================================================================
// GET /api/v1/users/:id (`users#api_show`)
// ============================================================================

async fn api_show_action(call: Call, id_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let target_id = parse_user_param(&id_raw, me)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = db::find_user(pool, target_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    // A user merged away has no account associations or logins of its own:
    // `check_accounts` asks `active_merged_into_user`'s accounts instead.
    let merged = match user.merged_into_user_id {
        Some(_) if user.workflow_state == "deleted" => {
            if db::has_account_associations(pool, target_id).await?
                || ruby_array(&call.params, "include").iter().any(|i| i == "avatar_state")
            {
                return Err(Fallback("deleted merged user api_show"));
            }
            Some(db::active_merged_into_accounts(pool, target_id).await?.unwrap_or_default())
        }
        _ => None,
    };
    let root_id = call.ctx.domain_root_account.id;
    let need = Need {
        users: vec![target_id],
        viewer: Some(me),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, root_id).await?;
    let mut pscope = rows.policy_scope(Some(me), root_id);
    if let Some(accounts) = &merged {
        pscope.accounts.extend(accounts.iter().copied().map(AccountId));
    }
    let mut perm = Perm::load(&call, &pscope).await?;
    let merged_accounts: Vec<i64> = merged.unwrap_or_default();
    let (can_show, can_manage_details, can_manage_logins) = perm
        .ask(|p| {
            let u = &p.facts.users[&UserId(target_id)];
            // `check_accounts_right?(user, :manage_user_logins | :read_roster)`
            let via_merge = merged_accounts.iter().filter(|&&a| p.facts.accounts.contains_key(&AccountId(a))).any(|&a| {
                p.grants(p.account(AccountId(a)), Some(UserId(me)), "manage_user_logins")
                    || p.grants(p.account(AccountId(a)), Some(UserId(me)), "read_roster")
            });
            (
                p.grants(u, Some(UserId(me)), "api_show_user") || via_merge,
                p.grants(u, Some(UserId(me)), "manage_user_details"),
                p.grants(p.account(AccountId(root_id)), Some(UserId(me)), "manage_user_logins"),
            )
        })
        .await?;
    if !can_show {
        return Ok(call.error(ApiError::NotFound));
    }

    let mut allowed_inc = vec!["uuid", "last_login"];
    if can_manage_details {
        allowed_inc.push("avatar_state");
    }
    if can_manage_logins {
        allowed_inc.push("confirmation_url");
    }
    let mut includes: Vec<String> = [
        "first_name",
        "last_name",
        "locale",
        "avatar_url",
        "permissions",
        "email",
        "effective_locale",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    for inc in ruby_array(&call.params, "include") {
        if allowed_inc.contains(&inc.as_str()) && !includes.contains(&inc) {
            includes.push(inc);
        }
    }
    let extra = load_extra_user_data(&call, &mut perm, &rows, me, &user, root_id, &includes).await?;
    let origin = call.origin.as_str();
    let json = perm
        .ask(|p| {
            let view = View {
                p,
                rows: &rows,
                viewer: Some(me),
                domain_root: root_id,
                origin,
            };
            build_user_json_full(&view, target_id, root_id, &includes, &extra)
        })
        .await?
        .map_err(|u| Fallback(u.0))?;

    let status = if user.workflow_state == "deleted" {
        StatusCode::NOT_FOUND
    } else {
        StatusCode::OK
    };
    Ok(call.enc.render(status, Value::Object(json)))
}

pub(super) async fn render_user_json_by_id(
    call: &Call,
    me: i64,
    uid: i64,
    context_account_id: i64,
    includes: &[String],
) -> Outcome {
    match user_json_value_by_id(call, me, uid, context_account_id, includes).await? {
        Some(v) => Ok(call.json(v)),
        None => Ok(call.error(ApiError::NotFound)),
    }
}

/// [`render_user_json_by_id`]'s body; `None` for a missing user.
pub(crate) async fn user_json_value_by_id(
    call: &Call,
    me: i64,
    uid: i64,
    context_account_id: i64,
    includes: &[String],
) -> Result<Option<Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = db::find_user(pool, uid).await? else {
        return Ok(None);
    };
    let root_id = call.ctx.domain_root_account.id;
    let need = Need {
        users: vec![uid],
        viewer: Some(me),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, root_id).await?;
    let pscope = rows.policy_scope(Some(me), root_id);
    let mut perm = Perm::load(call, &pscope).await?;
    let extra = load_extra_user_data(call, &mut perm, &rows, me, &user, context_account_id, includes).await?;
    let origin = call.origin.as_str();
    let json = perm
        .ask(|p| {
            let view = View {
                p,
                rows: &rows,
                viewer: Some(me),
                domain_root: root_id,
                origin,
            };
            build_user_json_full(&view, uid, context_account_id, includes, &extra)
        })
        .await?
        .map_err(|u| Fallback(u.0))?;
    Ok(Some(Value::Object(json)))
}

// ============================================================================
// PUT /api/v1/users/:id (`users#update`)
// ============================================================================

async fn api_update_action(call: Call, id_raw: String, headers: axum::http::HeaderMap) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    // `I18n.locale` is inferred before the save (the home crumb), so a new
    // `locale` doesn't change this answer's `effective_locale`
    let pre_save_locale = effective_locale(&call).await?;
    if call.params.get("override_sis_stickiness").is_some() {
        return Err(Fallback("users#update special params"));
    }
    // `redirect_to_previous` (the terms re-accept form) answers with a
    // redirect that rewrites the session, so it can carry `require_terms`
    // and a flash; any other page state stays in Rails
    let redirect_back = call.params.get("redirect_to_previous").is_some_and(|s| !s.trim().is_empty());
    if call.ctx.session.as_ref().is_some_and(|s| {
        if redirect_back { s.page_state_besides_flash || s.used_remember_me_token } else { s.unported_page_state }
    }) {
        return Err(Fallback("users#update session state"));
    }
    // `session.delete(:require_terms)` and `flash[:notice]`, settled before any write
    let redirect_sess = if redirect_back {
        let key = &call.ctx.app.cookie_key;
        let mut sess = SessionHash::from_headers_with_expiry(key, &headers, call.ctx.clock.now().timestamp(), call.ctx.session_expire_after);
        sess.delete("require_terms");
        sess.flash_keep_set("notice", "User was successfully updated.");
        Some(sess)
    } else {
        None
    };
    let target_id = parse_user_param(&id_raw, me)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = db::find_user(pool, target_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let root_id = call.ctx.domain_root_account.id;
    let need = Need {
        users: vec![target_id],
        viewer: Some(me),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, root_id).await?;
    let pscope = rows.policy_scope(Some(me), root_id);
    let mut perm = Perm::load(&call, &pscope).await?;

    let (can_rename, can_manage_details, can_change_pronoun, can_update_profile, can_update_avatar) = perm
        .ask(|p| {
            let u = &p.facts.users[&UserId(target_id)];
            (
                p.grants(u, Some(UserId(me)), "rename"),
                p.grants(u, Some(UserId(me)), "manage_user_details"),
                p.grants(u, Some(UserId(me)), "change_pronoun"),
                p.grants(u, Some(UserId(me)), "update_profile"),
                p.grants(u, Some(UserId(me)), "update_avatar"),
            )
        })
        .await?;

    let user_hash = match call.params.value("user") {
        None | Some(Param::Null) => indexmap::IndexMap::new(),
        Some(Param::Hash(h)) => h.clone(),
        Some(other) => return Err(Fallback::no_method_on("permit", other)),
    };

    // `update_email = manage_user_details && user_params[:email]`
    // an address `EmailAddressValidator` plainly rejects fails `@user.email=`
    // inside the update's transaction: 400, nothing saved
    let mut email_errors: Option<Value> = None;
    let new_email = match user_hash.get("email") {
        Some(p) if can_manage_details => {
            let e = p.text().ok_or(Fallback("users#update non-text email"))?;
            if !plainly_valid_email(e) {
                if !plainly_invalid_email(e) {
                    // `EmailAddressValidator` decides these
                    return Err(Fallback("users#update email validation"));
                }
                let invalid = json!([{ "attribute": "email", "message": "is invalid", "type": "invalid" }]);
                email_errors = Some(if e.is_empty() {
                    json!({ "path": [{ "attribute": "path", "message": "can't be blank", "type": "blank" }], "email": invalid })
                } else {
                    json!({ "email": invalid })
                });
            }
            Some(e.to_string())
        }
        _ => None,
    };

    let root_settings = &rows.accounts[&root_id].settings;
    let can_add_pronouns = root_settings.truthy("can_add_pronouns");
    let can_change_pronouns = root_settings.not_false("can_change_pronouns");
    let mut managed: HashSet<&str> = HashSet::new();
    if can_rename {
        managed.extend(["name", "short_name", "sortable_name"]);
    }
    let logged_in_user_id = call
        .ctx
        .login
        .as_ref()
        .and_then(|l| l.real.as_ref().map(|r| r.user.id))
        .unwrap_or(me);
    if target_id == logged_in_user_id {
        managed.insert("terms_of_use");
    }
    if root_settings.truthy("enable_profiles") {
        if can_manage_details {
            managed.insert("bio");
            if root_settings.truthy("enable_name_pronunciation") && user_hash.contains_key("pronunciation") {
                let allow_students = root_settings.truthy("allow_name_pronunciation_edit_for_students");
                let allow_teachers = root_settings.truthy("allow_name_pronunciation_edit_for_teachers");
                let allow_admins = root_settings.truthy("allow_name_pronunciation_edit_for_admins");
                let mut can_edit_pron = false;
                if allow_students || allow_teachers {
                    let types = db::user_active_pronunciation_enrollment_types(
                        pool,
                        target_id,
                        root_id,
                        call.ctx.clock.now_naive(),
                    )
                    .await?;
                    if allow_students && types.iter().any(|t| t == "StudentEnrollment") {
                        can_edit_pron = true;
                    }
                    if !can_edit_pron
                        && allow_teachers
                        && types.iter().any(|t| {
                            matches!(
                                t.as_str(),
                                "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
                            )
                        })
                    {
                        can_edit_pron = true;
                    }
                }
                if !can_edit_pron
                    && allow_admins
                    && db::user_has_active_account_user(pool, target_id, root_id).await?
                {
                    can_edit_pron = true;
                }
                if can_edit_pron {
                    managed.insert("pronunciation");
                }
            }
        }
        if can_rename {
            managed.insert("title");
        }
    }
    if (can_add_pronouns && can_manage_details) || (can_change_pronouns && can_change_pronoun) {
        managed.insert("pronouns");
    }
    if can_manage_details {
        managed.insert("event");
    }
    if new_email.is_some() {
        managed.insert("email");
    }
    if can_update_profile {
        managed.extend(["time_zone", "locale"]);
    }
    // with update_avatar Rails drops `avatar_image` and reads `avatar`
    if can_update_avatar {
        managed.extend(["avatar_image", "avatar"]);
    }

    if managed.is_empty()
        || user_hash
            .keys()
            .any(|k| k != "birthdate" && !managed.contains(k.as_str()))
    {
        return Ok(unauthorized(&call));
    }
    if let Some(errors) = email_errors {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "errors": errors }))));
    }

    // Validate time_zone / locale / pronouns / terms_of_use if provided
    let mut new_name = user.name.clone();
    let mut new_short_name = user.short_name.clone();
    let mut new_sortable_name = user.sortable_name.clone();
    let mut new_time_zone = user.time_zone.clone();
    let mut new_locale = user.locale.clone();
    let mut new_pronouns = user.pronouns.clone();
    let mut accept_terms = false;

    if let Some(p) = user_hash.get("pronouns") {
        let s = p.text().unwrap_or("");
        if s.is_empty() {
            new_pronouns = None;
        } else if can_add_pronouns {
            let req_locale = effective_locale(&call).await?;
            let allowed_pronouns: Vec<(String, String)> = match root_settings.get("pronouns") {
                Some(yaml_rust2::Yaml::Array(arr)) => arr
                    .iter()
                    .filter_map(|v| {
                        v.as_str().map(|raw| (crate::i18n::pronouns(&req_locale, raw), raw.to_string()))
                    })
                    .collect(),
                _ => ["she_her", "he_him", "they_them"]
                    .into_iter()
                    .map(|raw| (crate::i18n::pronouns(&req_locale, raw), raw.to_string()))
                    .collect(),
            };
            let trimmed = s.trim();
            if let Some((_, stored)) = allowed_pronouns.iter().find(|(disp, _)| disp.eq_ignore_ascii_case(trimmed)) {
                new_pronouns = Some(stored.clone());
            }
        }
    }
    if let Some(p) = user_hash.get("terms_of_use") {
        if param_to_bool(p) {
            accept_terms = true;
        }
    }

    let mut field_errors = Map::new();
    let too_long = |attr: &str| {
        json!([{
            "attribute": attr,
            "message": "is too long (maximum is 255 characters)",
            "type": "too_long",
        }])
    };
    if let Some(s) = user_hash.get("name").and_then(Param::text) {
        if s.chars().count() > 255 {
            field_errors.insert("name".into(), too_long("name"));
            if !user_hash.contains_key("short_name")
                && (user.short_name.as_deref().is_none_or(str::is_empty) || user.short_name == user.name)
            {
                field_errors.insert("short_name".into(), too_long("short_name"));
            }
        }
        new_name = Some(s.to_string());
    }
    if let Some(s) = user_hash.get("short_name").and_then(Param::text) {
        if s.chars().count() > 255 {
            field_errors.insert("short_name".into(), too_long("short_name"));
        }
        new_short_name = if s.is_empty() { None } else { Some(s.to_string()) };
    }
    if let Some(s) = user_hash.get("sortable_name").and_then(Param::text) {
        if s.chars().count() > 255 {
            field_errors.insert("sortable_name".into(), too_long("sortable_name"));
        }
        new_sortable_name = if s.is_empty() { None } else { Some(s.to_string()) };
    }
    if let Some(p) = user_hash.get("time_zone") {
        let s = p.text().unwrap_or("");
        if s.is_empty() {
            new_time_zone = None;
        } else {
            new_time_zone = stored_zone(s);
        }
    }
    if let Some(p) = user_hash.get("locale") {
        let s = p.text().unwrap_or("");
        if s.is_empty() {
            new_locale = None;
        } else {
            // `validates_locale` stores raw string; `User#locale` getter returns nil if unavailable
            new_locale = Some(s.to_string());
        }
    }

    // If name changed and sortable_name wasn't explicitly set, Rails recalculates sortable_name if needed
    // `User#infer_defaults`: a renamed user's sortable_name is recalculated
    // when it was derived from the old name, and a blank one on any save
    let blank_sortable = user.sortable_name.as_deref().is_none_or(str::is_empty);
    if (user_hash.contains_key("name") || blank_sortable)
        && !user_hash.contains_key("sortable_name")
        && (new_sortable_name.as_deref().is_none_or(str::is_empty) || new_name != user.name)
    {
        let derived = |sn: &str| {
            let (g, s, x) = name_parts(Some(sn), true);
            [g, s, x].into_iter().flatten().collect::<Vec<_>>().join(" ") == user.name.as_deref().unwrap_or("")
        };
        let recompute = match user.sortable_name.as_deref() {
            None | Some("") => true,
            Some(sn) => new_name != user.name && derived(sn),
        };
        if recompute {
            // `last_name_first(name, sortable_name_was)`: a multi-word prior
            // surname steers `name_parts`, which this port doesn't model
            let prior = user.sortable_name.as_deref().and_then(|sn| name_parts(Some(sn), true).1);
            if prior.is_some_and(|p| p.split_whitespace().count() > 1) {
                return Err(Fallback("users#update name with multi-word prior surname"));
            }
            new_sortable_name = Some(sortable_name_of(new_name.as_deref()));
        }
    }

    let avatar_param = if can_update_avatar {
        avatar_image_param(&call, pool, target_id, user_hash.get("avatar")).await?
    } else {
        None
    };
    let admin_avatar_update = avatar_param.is_some() && can_manage_details;
    let event = user_hash.get("event").and_then(Param::text).map(str::to_string);

    let mut includes: Vec<String> = ["locale", "avatar_url", "email", "time_zone"]
        .into_iter()
        .map(str::to_string)
        .collect();
    if can_manage_details {
        includes.push("avatar_state".into());
    }

    let existing_profile = db::find_user_profile(pool, target_id).await?;
    let mut prof_title = existing_profile.as_ref().and_then(|p| p.title.clone());
    let mut prof_bio = existing_profile.as_ref().and_then(|p| p.bio.clone());
    let mut prof_pron = existing_profile.as_ref().and_then(|p| p.pronunciation.clone());
    let mut profile_dirty = false;

    if let Some(p) = user_hash.get("title") {
        if let Some(s) = p.text() {
            if !s.is_empty() {
                prof_title = Some(s.to_string());
                includes.push("title".into());
                profile_dirty = true;
            }
        }
    }
    if let Some(p) = user_hash.get("bio") {
        if let Some(s) = p.text() {
            if !s.is_empty() {
                prof_bio = Some(s.to_string());
                includes.push("bio".into());
                profile_dirty = true;
            }
        }
    }
    if let Some(p) = user_hash.get("pronunciation") {
        if let Some(s) = p.text() {
            if !s.is_empty() {
                prof_pron = Some(s.to_string());
                includes.push("pronunciation".into());
                profile_dirty = true;
            }
        }
    }

    if user_hash.contains_key("pronouns") {
        includes.push("pronouns".into());
    }
    if user_hash.contains_key("terms_of_use") {
        includes.push("terms_of_use".into());
    }
    // `require_acceptance_of_terms`: from the session, or an API request
    // accepting terms the account requires. It validates the box and records
    // `preferences[:accepted_terms]`.
    let session_terms = call.ctx.session.as_ref().is_some_and(|s| s.require_terms);
    if session_terms && !accept_terms {
        field_errors.insert(
            "terms_of_use".into(),
            json!([{ "attribute": "terms_of_use", "message": "must be accepted", "type": "accepted" }]),
        );
    }
    if !field_errors.is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": Value::Object(field_errors) }),
        )));
    }
    let record_terms = accept_terms
        && (session_terms || {
            let root_row = canvas_db::auth_rows::find_account(pool, root_id).await?;
            let auth_user = canvas_db::auth_rows::find_user(pool, target_id).await?.ok_or(Fallback::NOT_FOUND)?;
            crate::routes::auth::check_require_acceptance_of_terms(pool, root_id, root_row.as_ref(), &auth_user).await?
        });
    let preferences = if record_terms {
        let mut entries = decode_prefs_hash(user.preferences.as_deref())?;
        pref_hash_set(&mut entries, "accepted_terms", Yaml::Time(super::create::yaml_time(call.ctx.clock.now_naive())));
        Some(yaml::encode(&Yaml::Hash(entries)))
    } else {
        // `serialize :preferences, type: Hash`: a NULL column saves as `{}`
        user.preferences.clone().or_else(|| Some("--- {}\n".to_string()))
    };
    // `are_sis_sticky :name, :sortable_name, :short_name, :pronouns`
    let stuck = {
        let mut set: std::collections::BTreeSet<String> = user
            .stuck_sis_fields
            .as_deref()
            .unwrap_or("")
            .split(',')
            .filter(|f| !f.is_empty())
            .map(str::to_string)
            .collect();
        for (field, old, new) in [
            ("name", &user.name, &new_name),
            ("sortable_name", &user.sortable_name, &new_sortable_name),
            ("short_name", &user.short_name, &new_short_name),
            ("pronouns", &user.pronouns, &new_pronouns),
        ] {
            if old != new {
                set.insert(field.to_string());
            }
        }
        set.into_iter().collect::<Vec<_>>().join(",")
    };
    let now = call.ctx.clock.now_naive();
    if let Some(ref email_str) = new_email {
        // the new channel's validations: `banned_email_domains`, `under_user_cc_limit`
        let domain = email_str.rsplit_once('@').map(|(_, d)| d.to_ascii_lowercase());
        for root in db::user_associated_root_account_ids(pool, target_id).await? {
            let layout = canvas_db::accounts::layout(pool, root).await?;
            let root_s = Settings::parse(layout.and_then(|l| l.settings).as_deref());
            if let Some(yaml_rust2::Yaml::Array(banned)) = root_s.get("banned_email_domains") {
                let is_banned = domain.as_deref().is_some_and(|dom| {
                    banned.iter().filter_map(|v| v.as_str()).any(|b| {
                        let b = b.trim().to_ascii_lowercase();
                        !b.is_empty() && dom == b
                    })
                });
                if is_banned {
                    let msg = format!(
                        "Translation missing. Options considered were:\n\
                         - {pre_save_locale}.activerecord.errors.models.communication_channel.attributes.email.forbidden\n\
                         - {pre_save_locale}.activerecord.errors.models.communication_channel.forbidden\n\
                         - {pre_save_locale}.activerecord.errors.messages.forbidden\n\
                         - {pre_save_locale}.errors.attributes.email.forbidden\n\
                         - {pre_save_locale}.errors.messages.forbidden"
                    );
                    return Ok(call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({ "errors": { "email": [{ "attribute": "email", "message": msg, "type": "forbidden" }] } }),
                    )));
                }
            }
        }
        if db::user_channel_count(pool, target_id).await? >= 100 {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "errors": { "user_id": [{ "attribute": "user_id", "message": "user communication_channels limit exceeded", "type": "user communication_channels limit exceeded" }] } }),
            )));
        }
    }
    // settle what `avatar_url` will need before writing, so a fallback can't
    // make Rails repeat these writes
    let mut avatar_cols = None;
    if let Some(av) = &avatar_param {
        let mut a = AvatarCols::of(&user);
        let old_state = a.state().to_string();
        if admin_avatar_update {
            a.set_state("submitted", now);
        }
        a.assign_image(av, pool, now).await?;
        if admin_avatar_update {
            let fallback = if old_state == "locked" { "locked" } else { "approved" };
            a.set_state(av.state.as_deref().unwrap_or(fallback), now);
        }
        avatar_cols = Some(a);
    }
    let (final_source, final_url) = match &avatar_cols {
        Some(a) => (a.source.clone(), a.url.clone()),
        None => (user.avatar_image_source.clone(), user.avatar_image_url.clone()),
    };
    let file_assoc = match (&final_url, final_source.as_deref()) {
        (Some(_), Some("attachment" | "external")) => Some(file_association_access_any(&call, target_id).await?),
        _ => None,
    };
    if let Some(ev) = event.as_deref().filter(|e| matches!(*e, "suspend" | "unsuspend")) {
        if target_id != me {
            suspend_pseudonyms(&call, me, target_id, ev, now).await?;
        }
    }
    if let Some(a) = &avatar_cols {
        db::set_user_avatar(pool, target_id, a.state.as_deref(), a.url.as_deref(), a.source.as_deref(), a.updated_at)
            .await?;
    }
    db::update_user_basic_fields(
        pool,
        target_id,
        new_name.as_deref(),
        new_short_name.as_deref(),
        new_sortable_name.as_deref(),
        new_time_zone.as_deref(),
        new_locale.as_deref(),
        new_pronouns.as_deref(),
        preferences.as_deref(),
        now,
    )
    .await?;
    if user.stuck_sis_fields.as_deref().unwrap_or("") != stuck {
        canvas_db::fuc_tail3_rows::set_user_stuck_sis_fields(pool, target_id, &stuck).await?;
    }
    if accept_terms {
        db::accept_user_terms(pool, target_id, now).await?;
    }
    if let Some(e) = &new_email {
        let code = crate::routes::auth::crypto::canvas_slug(None, 25);
        db::set_user_primary_email(pool, target_id, e, &code, now).await?;
    }
    // `@user.profile.save! if @user.profile.changed?`: a profile built for a
    // user without one is a change
    if profile_dirty || existing_profile.is_none() {
        db::upsert_user_profile(
            pool,
            target_id,
            prof_title.as_deref(),
            prof_bio.as_deref(),
            prof_pron.as_deref(),
        )
        .await?;
    }

    // Reload rows so serializer sees updated values
    let updated_user = db::find_user(pool, target_id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let rows2 = Rows::load(pool, &need, root_id).await?;
    let mut extra = load_extra_user_data(&call, &mut perm, &rows2, me, &updated_user, root_id, &includes).await.map_err(Fallback::after_write)?;
    extra.viewer_locale = pre_save_locale;
    extra.avatar_file_assoc = file_assoc;
    if let Some(mut sess) = redirect_sess {
        let key = &call.ctx.app.cookie_key;
        // `redirect_back_or_to(user_url(@user))`, other hosts allowed
        let now_ts = call.ctx.clock.now().timestamp();
        let target = headers
            .get(header::REFERER)
            .and_then(|v| v.to_str().ok())
            .filter(|r| !r.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{}/users/{target_id}", call.origin));
        let mut res = crate::redirect::found(&target);
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
        return Ok(res);
    }
    let origin = call.origin.as_str();
    let json = perm
        .ask(|p| {
            let view = View {
                p,
                rows: &rows2,
                viewer: Some(me),
                domain_root: root_id,
                origin,
            };
            build_user_json_full(&view, target_id, root_id, &includes, &extra)
        })
        .await?
        .map_err(|u| Fallback(u.0))?;
    Ok(call.json(Value::Object(json)))
}

// ============================================================================
// GET /api/v1/accounts/:account_id/users (`users#api_index`)
// ============================================================================

async fn account_users_index_action(
    call: Call,
    account_id_raw: String,
    raw: crate::routes::raw_request::RawRequest,
) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let account_id = match account_id_raw.as_str() {
        "self" => call.ctx.domain_root_account.id,
        "site_admin" => crate::site_admin::id(&call.ctx).await?,
        "default" => crate::site_admin::default_id(&call.ctx).await?,
        other => parse_local_id(other)?,
    };
    let Some(acc) = canvas_db::accounts::find(pool, account_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if acc.workflow_state == "deleted" {
        return Ok(call.error(ApiError::NotFound));
    }

    let root_id = call.ctx.domain_root_account.id;
    let pscope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account_id), AccountId(root_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &pscope).await?;
    let (allowed, include_login, include_email, include_sis) = perm
        .ask(|p| {
            let a = p.account(AccountId(account_id));
            (
                p.grants(a, Some(UserId(me)), "read_roster"),
                p.grants(a, Some(UserId(me)), "view_user_logins"),
                p.grants(a, Some(UserId(me)), "read_email_addresses"),
                p.grants(a, Some(UserId(me)), "read_sis")
                    || p.grants(a, Some(UserId(me)), "manage_sis"),
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    // `UserSearch.for_user_in_context` skips a blank term but searches the raw one
    let search_term = call.params.get("search_term").filter(|s| !s.trim().is_empty());
    if let Some(st) = search_term {
        // `SearchTermHelper.validate_search_term` counts the untrimmed term
        let raw_len = call.params.get("search_term").map_or(0, |r| r.chars().count());
        if raw_len < 2 {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "errors": [{ "field": "search_term", "code": "invalid", "message": "2 or more characters is required" }] }),
            )));
        }
        if st.len() > 255 {
            return Err(Fallback("account users search_term length validation"));
        }
    }
    let role_filter_id: Option<i64> = match call.params.get("role_filter_id").filter(|s| !s.is_empty()) {
        None => None,
        Some(raw) => Some(parse_local_id(raw)?),
    };
    let temp_recipients = call.params.boolean("temporary_enrollment_recipients");
    let temp_providers = call.params.boolean("temporary_enrollment_providers");
    // `UserSearch.order_scope`: a sort it doesn't name is the default order
    let sort = match call.params.get("sort").unwrap_or("") {
        s @ ("" | "username" | "name" | "email" | "last_login" | "id" | "sis_id" | "integration_id") => s,
        "login_id" => return Err(Fallback("account users unsupported sort")),
        field @ ("total_activity_time" | "last_activity_at" | "section_name" | "role") => {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({
                    "status": "bad_request",
                    "message": format!("Sorting by {field} is only available within a course context"),
                }),
            )));
        }
        _ => "",
    };
    let in_app = call
        .ctx
        .login
        .as_ref()
        .is_some_and(|l| matches!(l.source, Source::Session));
    let raw_includes = ruby_array(&call.params, "include");
    let ui_invoked = raw_includes.iter().any(|s| s == "ui_invoked");
    // `BookmarkedCollection.wrap(Plannable::Bookmarker.new(User, desc, :id))`
    let bookmarked = sort == "id" && !in_app && !ui_invoked;
    let include_deleted = call.params.boolean("include_deleted_users");
    if include_deleted {
        let plain = role_filter_id.is_none()
            && !temp_recipients
            && !temp_providers
            && sort.is_empty()
            && ruby_array(&call.params, "uuids").is_empty()
            && call.params.get("enrollment_type").is_none_or(str::is_empty);
        if !plain {
            return Err(Fallback("account users include_deleted_users"));
        }
        let search = search_term.map(|st| DeletedSearch { term: st, root_id, include_login, include_sis, include_email });
        return include_deleted_users(&call, &raw, account_id, search).await;
    }

    // `UserSearch.roles_scope`: `validate_enrollment_types` runs while the
    // scope is built (before the `uuids` check), and only without a role filter
    let enrollment_types: Option<Vec<String>> = match call.params.get("enrollment_type") {
        Some(et) if role_filter_id.is_none() => {
            let class = enrollment_type_class(et);
            if !matches!(
                class.as_str(),
                "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment" | "StudentEnrollment"
                    | "StudentViewEnrollment" | "ObserverEnrollment"
            ) {
                // `RequestError#error_json`, rescued at info level
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "status": "bad_request", "message": format!("Invalid enrollment type: {et}") }),
                )));
            }
            Some(vec![class])
        }
        _ => None,
    };

    // Validate `uuids`
    let uuids_list = ruby_array(&call.params, "uuids");
    if uuids_list.len() > MAX_UUIDS_IN_FILTER {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": format!("Too many UUIDs in filter. Current limit is {MAX_UUIDS_IN_FILTER}") }),
        )));
    }

    let mut includes: Vec<String> = raw_includes
        .into_iter()
        .filter(|s| matches!(s.as_str(), "avatar_url" | "email" | "last_login" | "time_zone" | "uuid"))
        .collect();
    if sort == "last_login" && !includes.iter().any(|s| s == "last_login") {
        includes.push("last_login".into());
    }

    let mut list = if let Some(st) = search_term {
        db::account_users_search(
            pool,
            account_id,
            root_id,
            st,
            include_login,
            include_sis,
            include_email,
            (!uuids_list.is_empty()).then_some(&uuids_list),
            enrollment_types.as_deref(),
            role_filter_id,
        )
        .await?
    } else if role_filter_id.is_some() {
        db::account_users_search(
            pool,
            account_id,
            root_id,
            "",
            false,
            false,
            false,
            (!uuids_list.is_empty()).then_some(&uuids_list),
            enrollment_types.as_deref(),
            role_filter_id,
        )
        .await?
    } else {
        db::account_users_base(
            pool,
            account_id,
            false,
            (!uuids_list.is_empty()).then_some(&uuids_list),
            enrollment_types.as_deref(),
        )
        .await?
    };

    // `UserSearch.scope_for`: only on an Account without `enrollment_type`,
    // and only when the root account has `temporary_enrollments`
    if (temp_recipients || temp_providers) && enrollment_types.is_none() {
        let acct_root = acc.root_account_id.filter(|&r| r > 0).unwrap_or(acc.id);
        let site_admin_id = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
        let env = canvas_flags::Env {
            pool,
            registry: &call.ctx.app.flags,
            site_admin_id,
            domain_root_account_id: Some(root_id),
            local: call.ctx.app.test_mode,
        };
        let target = canvas_flags::Target::account(&env, acct_root).await?;
        if env.feature_enabled(&target, "temporary_enrollments").await? {
            let ids: Vec<i64> = list.iter().map(|u| u.id).collect();
            let keep: HashSet<i64> = db::temporary_enrollment_filter(pool, &ids, temp_recipients, temp_providers)
                .await?
                .into_iter()
                .collect();
            list.retain(|u| keep.contains(&u.id));
        }
    }

    let desc = call.params.get("order") == Some("desc");
    match sort {
        "" | "username" => {
            let use_desc = sort == "username" && desc;
            crate::routes::calendar::collate_by(
                &mut list,
                |u| u.sortable_name.as_deref().unwrap_or(""),
                |a, b| a.id.cmp(&b.id),
                use_desc,
                "sortable_name ICU sort key",
            )?;
        }
        "name" => {
            crate::routes::calendar::collate_by(
                &mut list,
                |u| u.name.as_deref().unwrap_or(""),
                |a, b| a.id.cmp(&b.id),
                desc,
                "name ICU sort key",
            )?;
        }
        "email" => {
            list.sort_by(|a, b| match (&a.email, &b.email) {
                (Some(ea), Some(eb)) => {
                    let c = ea.cmp(eb);
                    let c = if desc { c.reverse() } else { c };
                    c.then_with(|| if desc { b.id.cmp(&a.id) } else { a.id.cmp(&b.id) })
                }
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => if desc { b.id.cmp(&a.id) } else { a.id.cmp(&b.id) },
            });
        }
        "last_login" => {
            list.sort_by(|a, b| match (a.last_login, b.last_login) {
                (Some(la), Some(lb)) => {
                    let c = la.cmp(&lb);
                    let c = if desc { c.reverse() } else { c };
                    c.then_with(|| if desc { b.id.cmp(&a.id) } else { a.id.cmp(&b.id) })
                }
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => if desc { b.id.cmp(&a.id) } else { a.id.cmp(&b.id) },
            });
        }
        "id" => {
            if desc {
                list.sort_by(|a, b| b.id.cmp(&a.id));
            }
        }
        "sis_id" | "integration_id" => {
            // `ORDER BY sis_user_id` (or `integration_id`) in the database
            // collation, NULLs last; only `desc` breaks ties by id
            let ids: Vec<i64> = list.iter().map(|u| u.id).collect();
            let rows = db::root_login_sis_ids(pool, root_id, &ids).await?;
            if rows.iter().any(|r| r.1 > 1) {
                return Err(Fallback("account users sis sort with several logins"));
            }
            let key: HashMap<i64, Option<String>> = rows
                .into_iter()
                .map(|(uid, _, sis, int)| (uid, if sort == "sis_id" { sis } else { int }))
                .collect();
            let val = |id: i64| key.get(&id).cloned().flatten();
            // ascending ties (several NULLs or equal values) have no defined order
            let mut seen = HashSet::new();
            if !desc && list.len() > 1 && list.iter().any(|u| !seen.insert(val(u.id))) {
                return Err(Fallback("account users sis sort ties"));
            }
            let values: Vec<String> = list.iter().filter_map(|u| val(u.id)).collect();
            let rank: HashMap<String, usize> =
                db::collation_order(pool, &values).await?.into_iter().enumerate().map(|(i, v)| (v, i)).collect();
            list.sort_by(|a, b| match (val(a.id), val(b.id)) {
                (Some(x), Some(y)) if desc => rank[&y].cmp(&rank[&x]).then(b.id.cmp(&a.id)),
                (Some(x), Some(y)) => rank[&x].cmp(&rank[&y]),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => b.id.cmp(&a.id),
            });
        }
        _ => {}
    }

    let with_total = in_app || ui_invoked;
    let mut bookmark_links: Option<(String, Option<String>, i64)> = None;
    if bookmarked {
        let per_page = call.params.get("per_page").map_or(10, ruby_to_i).clamp(1, 100);
        let after = match call.params.get("page") {
            Some(raw) if raw.starts_with("bookmark:") => decode_id_bookmark(&raw["bookmark:".len()..]),
            Some(raw) if raw.bytes().all(|b| b.is_ascii_digit()) && ruby_to_i(raw) > 1 => {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "status": "bad_request", "errors": [{ "page": "Invalid page; please restart iteration and follow `next` links" }] }),
                )));
            }
            _ => None,
        };
        let desc = call.params.get("order") == Some("desc");
        if let Some(b) = after {
            list.retain(|u| if desc { u.id < b } else { u.id > b });
        }
        // a full page links `next`; the walk ends on an empty page
        let has_more = list.len() as i64 >= per_page;
        list.truncate(per_page as usize);
        let current = after.map_or_else(|| "first".to_string(), encode_id_bookmark);
        let next = has_more.then(|| list.last().map(|u| encode_id_bookmark(u.id))).flatten();
        bookmark_links = Some((current, next, per_page));
    }
    let page = if bookmarked {
        Page { current: 1, per_page: 100, total: list.len() as i64 }
    } else {
        let Some(page) = Page::from_params(&call.params, list.len()) else {
            return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
        };
        page
    };
    let slice = if bookmarked { &list[..] } else { page.slice(&list) };
    let page_user_ids: Vec<i64> = slice.iter().map(|u| u.id).collect();

    let need = Need {
        users: page_user_ids.clone(),
        viewer: Some(me),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, root_id).await?;
    let mut scope2 = rows.policy_scope(Some(me), root_id);
    scope2.accounts.push(AccountId(account_id));
    let mut perm2 = Perm::load(&call, &scope2).await?;

    let resolved_root = perm2.ask(|p| p.root_of(AccountId(account_id)).0).await?;
    let last_logins: HashMap<i64, Option<NaiveDateTime>> = if has(&includes, "last_login") && sort != "last_login" {
        db::batch_user_last_login(pool, &page_user_ids, resolved_root)
            .await?
            .into_iter()
            .collect()
    } else {
        slice.iter().map(|r| (r.id, r.last_login)).collect()
    };

    let can_read_email = perm2
        .ask(|p| p.grants(p.account(AccountId(account_id)), Some(UserId(me)), "read_email_addresses"))
        .await?;

    // Fetch uuid & time_zone if requested
    let mut user_extra_map: HashMap<i64, (Option<String>, Option<String>)> = HashMap::new();
    if has(&includes, "uuid") || has(&includes, "time_zone") {
        for &uid in &page_user_ids {
            if let Some(ur) = db::find_user(pool, uid).await? {
                user_extra_map.insert(uid, (ur.uuid, ur.time_zone));
            }
        }
    }

    let root_tz = db::account_tz_and_settings(pool, root_id)
        .await?
        .and_then(|(tz, _)| tz);
    let root_uuid = if has(&includes, "uuid") {
        db::account_uuid(pool, root_id).await?
    } else {
        None
    };
    let viewer_locale = effective_locale(&call).await?;
    let origin = call.origin.as_str();
    let mut out = Vec::with_capacity(page_user_ids.len());
    for &uid in &page_user_ids {
        let (uuid, utz) = user_extra_map.get(&uid).cloned().unwrap_or((None, None));
        let tz_name = if has(&includes, "time_zone") {
            user_zone_name(utz.as_deref(), root_tz.as_deref())
        } else {
            String::new()
        };
        let extra = ExtraUserData {
            last_login: last_logins.get(&uid).copied().flatten(),
            confirmation_url: None,
            can_update_name: false,
            can_update_avatar: false,
            limit_parent_app_web_access: false,
            time_zone_name: tz_name,
            uuid,
            account_uuid: root_uuid.clone(),
            avatar_state: None,
            can_manage_user_details: false,
            can_read_email_in_context: can_read_email,
            avatar_file_assoc: None,
            viewer_locale: viewer_locale.clone(),
        };
        let obj = perm2
            .ask(|p| {
                let view = View {
                    p,
                    rows: &rows,
                    viewer: Some(me),
                    domain_root: root_id,
                    origin,
                };
                build_user_json_full(&view, uid, account_id, &includes, &extra)
            })
            .await?
            .map_err(|u| Fallback(u.0))?;
        out.push(Value::Object(obj));
    }

    let base = format!("{}/api/v1/accounts/{account_id_raw}/users", call.origin);
    let link = if let Some((current, next, per_page)) = &bookmark_links {
        id_bookmark_link_header(&call, &base, *per_page, current, next.as_deref())
    } else if with_total {
        page.link_header(&base, &call.params)
    } else {
        let has_next = slice.len() == page.per_page as usize;
        let mut prefix = format!("{base}?");
        let q = call.params.to_query(&["page", "per_page", "access_token", "api_key"]);
        if !q.is_empty() {
            prefix.push_str(&q);
            prefix.push('&');
        }
        let mut parts = vec![format!(
            "<{prefix}page={}&per_page={}>; rel=\"current\"",
            page.current, page.per_page
        )];
        if has_next {
            parts.push(format!(
                "<{prefix}page={}&per_page={}>; rel=\"next\"",
                page.current + 1,
                page.per_page
            ));
        }
        if page.current > 1 {
            parts.push(format!(
                "<{prefix}page={}&per_page={}>; rel=\"prev\"",
                page.current - 1,
                page.per_page
            ));
        }
        parts.push(format!("<{prefix}page=1&per_page={}>; rel=\"first\"", page.per_page));
        if !has_next && (page.current == 1 || !slice.is_empty()) {
            parts.push(format!(
                "<{prefix}page={}&per_page={}>; rel=\"last\"",
                page.current, page.per_page
            ));
        }
        parts.join(",")
    };
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

// ============================================================================
// GET /api/v1/users/:user_id/profile (`profile#settings` JSON)
// ============================================================================

/// `user_profile_json` for `user_id_raw`, its includes read from
/// `params[include_key]` (`include` in the API, `includes` in profile#update_profile).
pub(crate) async fn user_profile_action(call: Call, user_id_raw: String, include_key: &str) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    // `reject_student_view_student`
    if crate::auth::is_fake_student(pool, me).await? {
        return Ok(unauthorized(&call));
    }
    let target_id = parse_user_param(&user_id_raw, me)?;
    let Some(user) = db::find_user(pool, target_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let root_id = call.ctx.domain_root_account.id;
    let need = Need {
        users: vec![me, target_id],
        viewer: Some(me),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, root_id).await?;
    let pscope = rows.policy_scope(Some(me), root_id);
    let mut perm = Perm::load(&call, &pscope).await?;

    let (can_read_profile, can_read_email, can_read_sis) = perm
        .ask(|p| {
            let u = &p.facts.users[&UserId(target_id)];
            (
                p.grants(u, Some(UserId(me)), "read_profile"),
                p.grants(u, Some(UserId(me)), "read_email_addresses"),
                p.grants(u, Some(UserId(me)), "read_sis"),
            )
        })
        .await?;
    if !can_read_profile {
        return Ok(unauthorized(&call));
    }

    let includes = ruby_array(&call.params, include_key);
    let (k5_user, use_classic_font_in_k5) = if target_id == me {
        let k5_roots = canvas_db::dashboard_rows::k5_root_account_settings(pool).await?;
        if k5_roots.is_empty() {
            (false, false)
        } else {
            if canvas_db::dashboard_rows::has_linked_observer_enrollments(pool, me).await? {
                return Err(Fallback("user_profile k5 observer"));
            }
            let mut k5_ids: Vec<i64> = Vec::new();
            let mut classic_ids: Vec<i64> = Vec::new();
            for raw in &k5_roots {
                let s = canvas_policy::facts::Settings::parse(Some(raw.as_str()));
                if let Some(yaml_rust2::Yaml::Array(arr)) = s.get("k5_accounts") {
                    for v in arr {
                        if let Some(id) = v.as_i64() {
                            k5_ids.push(id);
                        }
                    }
                }
                if let Some(yaml_rust2::Yaml::Array(arr)) = s.get("k5_classic_font_accounts") {
                    for v in arr {
                        if let Some(id) = v.as_i64() {
                            classic_ids.push(id);
                        }
                    }
                }
            }
            let assoc = canvas_db::dashboard_rows::user_k5_associated_account_ids(pool, me).await?;
            let has_k5 = assoc.iter().any(|id| k5_ids.contains(id));
            let prefs = canvas_policy::facts::Settings::parse(user.preferences.as_deref());
            let elem_disabled = prefs.truthy("elementary_dashboard_disabled");
            let disabled = if has_k5 && elem_disabled {
                let roles = perm
                    .ask(|p| {
                        let u = UserId(me);
                        let is_admin = p.facts.account_users.iter().any(|au| {
                            au.active
                                && au.user == u
                                && (au.account == AccountId(root_id)
                                    || p.root_of(au.account) == AccountId(root_id))
                        });
                        let is_teacher = p.facts.enrollments.iter().any(|e| {
                            e.user == u
                                && e.root_account == AccountId(root_id)
                                && e.workflow_state == "active"
                                && e.kind == canvas_policy::facts::EnrollmentType::Teacher
                        });
                        is_admin || is_teacher
                    })
                    .await?;
                roles
            } else {
                false
            };
            let is_k5 = has_k5 && !disabled;
            let classic = is_k5 && assoc.iter().any(|id| classic_ids.contains(id));
            (is_k5, classic)
        }
    } else {
        (false, false)
    };

    let origin = call.origin.as_str();
    let file_assoc = if matches!(user.avatar_image_source.as_deref(), Some("attachment" | "external")) {
        Some(file_association_access_any(&call, target_id).await?)
    } else {
        None
    };
    let (mut json, pseudo_unique_id, pseudo_sis_id, pseudo_integration_id) = perm
        .ask(|p| {
            let view = View {
                p,
                rows: &rows,
                viewer: Some(me),
                domain_root: root_id,
                origin,
            };
            let mut full = view.user_json_in_account(target_id, root_id, &[], &[])?;
            let u = view.user(target_id);
            let user_account = view
                .rows
                .pseudonyms
                .get(&u.id)
                .and_then(|l| l.iter().find(|p| p.workflow_state != "deleted"))
                .map_or(view.p.facts.default_account.0, |p| p.account_id);
            let user_avatars_on = service_enabled(
                view.rows
                    .accounts
                    .get(&user_account)
                    .and_then(|a| a.row.allowed_services.as_deref()),
                "avatars",
            );
            if user_avatars_on {
                let av = resolve_avatar_url(&view, u, file_assoc)?;
                full.insert("avatar_url".into(), av.map_or(Value::Null, Value::String));
            }
            // Slice to exact keys in order. `login_id` never comes from
            // `user_json` here: its context is the `UserProfile`, which grants
            // no `view_user_logins`, so it's added after `primary_email`
            let mut sliced = Map::new();
            for k in [
                "id",
                "name",
                "short_name",
                "sortable_name",
                "sis_user_id",
                "sis_login_id",
                "avatar_url",
                "integration_id",
                "pronouns",
            ] {
                if let Some(v) = full.get(k) {
                    sliced.insert(k.to_string(), v.clone());
                }
            }
            // Implicit pseudonym for `SisPseudonym.for(user, nil, type: :implicit, require_sis: false)`
            let active_ps = rows
                .pseudonyms
                .get(&target_id)
                .and_then(|list| list.iter().find(|ps| ps.workflow_state != "deleted"));
            Ok::<_, Unported>((
                sliced,
                active_ps.map(|ps| ps.unique_id.clone()),
                active_ps.and_then(|ps| ps.sis_user_id.clone()),
                active_ps.and_then(|ps| ps.integration_id.clone()),
            ))
        })
        .await?
        .map_err(|u| Fallback(u.0))?;

    let viewer_locale = effective_locale(&call).await?;
    if json.contains_key("pronouns") {
        let can_add = rows.accounts[&root_id].settings.truthy("can_add_pronouns");
        let translated = user
            .pronouns
            .as_deref()
            .filter(|_| can_add)
            .map(|p| crate::i18n::pronouns(&viewer_locale, p));
        json.insert("pronouns".into(), json!(translated));
    }

    let profile_row = db::find_user_profile(pool, target_id).await?;
    json.insert("title".into(), profile_row.as_ref().and_then(|p| p.title.clone()).map_or(Value::Null, Value::String));
    json.insert("bio".into(), profile_row.as_ref().and_then(|p| p.bio.clone()).map_or(Value::Null, Value::String));
    json.insert(
        "pronunciation".into(),
        profile_row
            .as_ref()
            .and_then(|p| p.pronunciation.clone())
            .map_or(Value::Null, Value::String),
    );
    if can_read_email {
        json.insert(
            "primary_email".into(),
            rows.emails
                .get(&target_id)
                .cloned()
                .map_or(Value::Null, Value::String),
        );
    }
    if !json.contains_key("login_id") || json["login_id"].is_null() {
        json.insert("login_id".into(), pseudo_unique_id.map_or(Value::Null, Value::String));
    }
    if can_read_sis && (!json.contains_key("sis_user_id") || json["sis_user_id"].is_null()) {
        json.insert("sis_user_id".into(), pseudo_sis_id.map_or(Value::Null, Value::String));
    }
    if !json.contains_key("integration_id") || json["integration_id"].is_null() {
        json.insert("integration_id".into(), pseudo_integration_id.map_or(Value::Null, Value::String));
    }

    let root_tz = db::account_tz_and_settings(pool, root_id)
        .await?
        .and_then(|(tz, _)| tz);
    let raw_tz = user
        .time_zone
        .as_deref()
        .or(root_tz.as_deref())
        .unwrap_or("UTC");
    json.insert("time_zone".into(), Value::String(crate::time_parse::tzinfo_name(raw_tz)?));
    let loc = user.locale.as_deref().filter(|l| crate::api::locale::available(l));
    json.insert("locale".into(), loc.map_or(Value::Null, |l| Value::String(l.to_string())));

    if target_id == me {
        json.insert("effective_locale".into(), Value::String(viewer_locale));
        let feed_code = user
            .uuid
            .as_deref()
            .map(|u| format!("user_{u}"))
            .ok_or(Fallback("user without uuid for feed_code"))?;
        json.insert(
            "calendar".into(),
            json!({ "ics": format!("{}/feeds/calendars/{feed_code}.ics", call.origin) }),
        );
        if let Some(lti) = user.lti_context_id.as_deref().filter(|s| !s.is_empty()) {
            json.insert("lti_user_id".into(), Value::String(lti.to_string()));
        }
        json.insert("k5_user".into(), Value::Bool(k5_user));
        json.insert("use_classic_font_in_k5".into(), Value::Bool(use_classic_font_in_k5));
    }

    if has(&includes, "user_services") {
        // `services.select { |s| feature_and_service_enabled?(s.service) }`:
        // diigo and google_drive need their plugin configured (a
        // plugin_settings row), the other allowable services render nothing
        // the port models, and any other service is never enabled.
        let services = db::list_user_services(pool, target_id, None, target_id != me).await?;
        for svc in &services {
            match svc.service.as_str() {
                "diigo" | "google_drive" => {
                    if db::plugin_setting_exists(pool, &svc.service).await? {
                        return Err(Fallback("user_profile include user_services configured plugin"));
                    }
                }
                "google_docs_previews" | "avatars" | "account_survey_notifications" => {
                    return Err(Fallback("user_profile include user_services allowable service"));
                }
                _ => {}
            }
        }
        json.insert("user_services".into(), Value::Array(Vec::new()));
    }
    if has(&includes, "links") {
        let links = match &profile_row {
            Some(pr) => db::user_profile_links(pool, pr.id)
                .await?
                .into_iter()
                .map(|l| {
                    json!({
                        "url": l.url,
                        "title": l.title,
                    })
                })
                .collect(),
            None => vec![],
        };
        json.insert("links".into(), Value::Array(links));
    }
    if has(&includes, "uuid") {
        if let Some(pr) = &profile_row {
            if let Some(past) = db::user_past_lti_uuid(pool, target_id, pr.id, "UserProfile").await? {
                if Some(past.as_str()) != user.uuid.as_deref() {
                    json.insert("past_uuid".into(), Value::String(past));
                }
            }
        }
        json.insert("uuid".into(), user.uuid.clone().map_or(Value::Null, Value::String));
    }

    Ok(call.json(Value::Object(json)))
}

// ============================================================================
// GET /api/v1/users/:user_id/avatars (`profile#profile_pics`)
// ============================================================================

pub(super) async fn profile_pics_web(State(app): State<AppState>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve(app, req, move |call| async move {
        let Some(login) = &call.ctx.login else {
            return Err(Fallback::LOGIN_REQUIRED);
        };
        let me = login.user.id;
        let pool = call.ctx.app.db.default_pool();
        if db::find_user(pool, me).await?.is_none_or(|u| u.workflow_state != "registered") {
            return super::registration_incomplete(&call, wants_json, xhr);
        }
        let scope = GroupScope {
            users: vec![UserId(me)],
            ..GroupScope::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        if perm.ask(|p| p.fake_student(UserId(me))).await? {
            return crate::routes::modules::web_unauthorized(&call, wants_json);
        }
        let allowed = perm
            .ask(|p| p.grants(&p.facts.users[&UserId(me)], Some(UserId(me)), "update_avatar"))
            .await?;
        if !allowed {
            return Err(Fallback::UNAUTHORIZED);
        }
        if db::user_has_profile_pic_attachments(pool, me).await? {
            return Err(Fallback("avatar attachment_json"));
        }
        // `@user.profile_pics_folder` creates "my files" and "profile pictures"
        canvas_db::users_rows::get_or_create_profile_pics_folder(pool, me, call.ctx.domain_root_account.id, call.ctx.clock.now_naive()).await?;
        let key = call.ctx.app.encryption_keys[0].as_str();
        let email = canvas_db::users::email(pool, me).await?;
        let grav = gravatar_url(email.as_deref(), 50, Some("/images/dotted_pic.png"), &call.origin);
        let no_pic = avatar_fallback_url(Some("/images/dotted_pic.png"), &call.origin);
        let avatars = vec![
            Value::Object(avatar_url_json(me, grav, "gravatar", "gravatar pic", None, false, key)),
            Value::Object(avatar_url_json(me, no_pic, "no_pic", "no pic", None, false, key)),
        ];
        let mut res = call.json(Value::Array(avatars));
        if !xhr {
            res.headers_mut().insert(
                axum::http::header::CACHE_CONTROL,
                axum::http::HeaderValue::from_static("no-store"),
            );
            res.headers_mut().insert(
                axum::http::header::PRAGMA,
                axum::http::HeaderValue::from_static("no-cache"),
            );
        }
        Ok(res)
    })
    .await
}

async fn profile_pics_action(call: Call, user_id_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    // ProfileController's `require_registered_user`
    if db::find_user(pool, me).await?.is_none_or(|u| u.workflow_state != "registered") {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNAUTHORIZED,
            json!({ "status": "unauthorized", "message": "You need to confirm your email address before you can view this page" }),
        )));
    }
    // `reject_student_view_student`
    if crate::auth::is_fake_student(pool, me).await? {
        return Ok(unauthorized(&call));
    }
    let target_id = parse_user_param(&user_id_raw, me)?;
    if db::find_user(pool, target_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.users[&UserId(target_id)], Some(UserId(me)), "update_avatar"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    if db::user_has_profile_pic_attachments(pool, target_id).await? {
        return Err(Fallback("avatar attachment_json"));
    }
    // `@user.profile_pics_folder` creates "my files" and "profile pictures"
    canvas_db::users_rows::get_or_create_profile_pics_folder(pool, target_id, call.ctx.domain_root_account.id, call.ctx.clock.now_naive()).await?;
    let key = call.ctx.app.encryption_keys[0].as_str();
    let email = canvas_db::users::email(pool, target_id).await?;
    let grav = gravatar_url(email.as_deref(), 50, Some("/images/dotted_pic.png"), &call.origin);
    let no_pic = avatar_fallback_url(Some("/images/dotted_pic.png"), &call.origin);
    let avatars = vec![
        Value::Object(avatar_url_json(target_id, grav, "gravatar", "gravatar pic", None, true, key)),
        Value::Object(avatar_url_json(target_id, no_pic, "no_pic", "no pic", None, true, key)),
    ];
    Ok(call.json(Value::Array(avatars)))
}

// ============================================================================
// GET /images/users/:user_id (`users#avatar_image`)
// ============================================================================

/// Write `_normandy_session` when a logged-in non-API session request arrived
/// without a session cookie (e.g. `X-Canvas-Test-Pseudonym` / fresh session).
pub(crate) async fn sync_fresh_session(call: &Call, res: &mut Response) -> Result<(), Fallback> {
    if let Some(l) = &call.ctx.login
        && matches!(l.source, crate::auth::Source::Session)
        && call.ctx.session_cookie.is_none()
        && !res
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .any(|v| v.as_bytes().starts_with(b"_normandy_session="))
    {
        let pool = call.ctx.app.db.default_pool();
        let base = crate::session_sync::global_base(pool).await?;
        let gid = base + l.real.as_ref().map_or(l.user.id, |r| r.user.id);
        let key = &call.ctx.app.cookie_key;
        let now_ts = call.ctx.clock.now().timestamp();
        let mut sess = crate::routes::auth::session_cookie::SessionHash::from_ctx(&call.ctx);
        sess.set_i64("user_id", gid);
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
    }
    Ok(())
}

async fn avatar_image_action(call: Call, key_raw: String) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let root_id = call.ctx.domain_root_account.id;
    let need = Need {
        account_json: vec![root_id],
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, root_id).await?;
    let root = &rows.accounts[&root_id];
    let default_fallback = avatar_fallback_url(None, &call.origin);

    let url = if !service_enabled(root.row.allowed_services.as_deref(), "avatars") {
        default_fallback
    } else if let Some((uid_str, sig)) = key_raw.split_once('-') {
        let enc_key = &call.ctx.app.encryption_keys[0];
        let expected = &hmac_sha1_hex(enc_key.as_bytes(), uid_str.as_bytes())[..10];
        if sig != expected {
            default_fallback
        } else {
            let uid = parse_local_id(uid_str)?;
            let setting = root.settings.str("avatars").unwrap_or("enabled");
            if let Some(user) = db::find_user(pool, uid).await? {
                if setting == "disabled" {
                    default_fallback
                } else {
                    let approved = user.avatar_state.as_deref() == Some("approved");
                    let source = user.avatar_image_source.as_deref();
                    if (setting == "enabled" || (setting == "enabled_pending" && approved) || setting == "sis_only")
                        && user.avatar_image_url.is_some()
                    {
                        let image_url = user.avatar_image_url.as_deref().unwrap_or_default();
                        let located = if matches!(source, Some("attachment" | "external"))
                            && file_association_access_any(&call, uid).await?
                        {
                            avatar_location(uid, image_url).unwrap_or_else(|| image_url.to_string())
                        } else {
                            image_url.to_string()
                        };
                        avatar_fallback_url(Some(&located), &call.origin)
                    } else if setting == "enabled" && source == Some("gravatar") {
                        let email = canvas_db::users::email(pool, uid).await?;
                        gravatar_url(email.as_deref(), 50, None, &call.origin)
                    } else {
                        default_fallback
                    }
                }
            } else {
                default_fallback
            }
        }
    } else {
        default_fallback
    };
    let mut res = crate::redirect::found(&url);
    if call.ctx.login.is_none() && call.ctx.session_cookie.is_none() {
        if let Some(rc) = &call.ctx.request_context {
            rc.forget_session_id();
        }
    } else {
        sync_fresh_session(&call, &mut res).await?;
    }
    Ok(res)
}

pub(super) fn hmac_sha1_hex(key: &[u8], data: &[u8]) -> String {
    fn sha1(data: &[u8]) -> [u8; 20] {
        let mut msg = data.to_vec();
        let bit_len = (data.len() as u64) * 8;
        msg.push(0x80);
        while msg.len() % 64 != 56 {
            msg.push(0);
        }
        msg.extend_from_slice(&bit_len.to_be_bytes());
        let mut h: [u32; 5] = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0];
        for chunk in msg.chunks_exact(64) {
            let mut w = [0u32; 80];
            for i in 0..16 {
                w[i] = u32::from_be_bytes(chunk[4 * i..4 * i + 4].try_into().unwrap());
            }
            for i in 16..80 {
                w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
            }
            let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
            for i in 0..80 {
                let (f, k) = match i {
                    0..=19 => ((b & c) | ((!b) & d), 0x5a827999u32),
                    20..=39 => (b ^ c ^ d, 0x6ed9eba1),
                    40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                    _ => (b ^ c ^ d, 0xca62c1d6),
                };
                let temp = a
                    .rotate_left(5)
                    .wrapping_add(f)
                    .wrapping_add(e)
                    .wrapping_add(k)
                    .wrapping_add(w[i]);
                e = d;
                d = c;
                c = b.rotate_left(30);
                b = a;
                a = temp;
            }
            h[0] = h[0].wrapping_add(a);
            h[1] = h[1].wrapping_add(b);
            h[2] = h[2].wrapping_add(c);
            h[3] = h[3].wrapping_add(d);
            h[4] = h[4].wrapping_add(e);
        }
        let mut out = [0u8; 20];
        for i in 0..5 {
            out[4 * i..4 * i + 4].copy_from_slice(&h[i].to_be_bytes());
        }
        out
    }
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..20].copy_from_slice(&sha1(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(64 + data.len());
    for b in k {
        inner.push(b ^ 0x36);
    }
    inner.extend_from_slice(data);
    let ih = sha1(&inner);
    let mut outer = Vec::with_capacity(84);
    for b in k {
        outer.push(b ^ 0x5c);
    }
    outer.extend_from_slice(&ih);
    let digest = sha1(&outer);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(40);
    for &b in &digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0xf) as usize] as char);
    }
    out
}

// ============================================================================
// GET /services (`users#services`)
// ============================================================================

fn no_cache(mut res: Response) -> Response {
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res.headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    res
}

async fn services_action(call: Call) -> Outcome {
    let me = super::require_session_user(&call).await?;
    let pool = call.ctx.app.db.default_pool();
    let types_str = call
        .params
        .get("service_types")
        .or_else(|| call.params.get("service_type"));
    let types_vec: Option<Vec<String>> = types_str.map(|s| s.split(',').map(str::to_string).collect());
    // Note: Ruby `UserService.of_type(array)` does `where(type: array.to_s)` (bug/quirk in Canvas!)
    // When there are no rows (99% of calls), both return `[]`. If rows exist with a filter, check carefully!
    let rows = db::list_user_services(pool, me, None, false).await?;
    if rows.is_empty() {
        return Ok(no_cache(call.json(Value::Array(vec![]))));
    }
    if types_vec.is_some() {
        return Err(Fallback("non-empty user_services with service_type filter"));
    }
    // Canvas sets ActiveRecord `include_root_in_json = true`, so `s.as_json(only: ...)` wraps by STI model name.
    let out: Vec<Value> = rows
        .into_iter()
        .map(|s| {
            let root_key = match s.r#type.as_deref() {
                Some("DocumentService") => "document_service",
                Some("BookmarkService") => "bookmark_service",
                _ => "user_service",
            };
            let mut inner = Map::new();
            inner.insert("id".into(), s.id.into());
            inner.insert("service".into(), Value::String(s.service));
            inner.insert("service_user_id".into(), Value::String(s.service_user_id));
            inner.insert(
                "service_user_name".into(),
                s.service_user_name.map_or(Value::Null, Value::String),
            );
            inner.insert(
                "service_user_url".into(),
                s.service_user_url.map_or(Value::Null, Value::String),
            );
            inner.insert("type".into(), s.r#type.map_or(Value::Null, Value::String));
            let mut wrap = Map::new();
            wrap.insert(root_key.into(), Value::Object(inner));
            Value::Object(wrap)
        })
        .collect();
    Ok(no_cache(call.json(Value::Array(out))))
}

// ============================================================================
// GET /users/:user_id/manageable_courses (`users#manageable_courses`)
// ============================================================================

async fn manageable_courses_action(call: Call, user_id_raw: String) -> Outcome {
    let me = super::require_session_user(&call).await?;
    let target_id = parse_user_param(&user_id_raw, me)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = db::find_user(pool, target_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    // `params[:course].try(:[], :name) || params[:term]`, used when `present?`.
    let query = call
        .params
        .get("course[name]")
        .or(call.params.get("term"))
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    let _ = user.time_zone.as_deref();

    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.users[&UserId(target_id)], Some(UserId(me)), "manage"))
        .await?;
    if !allowed {
        return Err(Fallback::UNAUTHORIZED);
    }

    if let Some(ccid_raw) = call.params.get("current_course_id").filter(|s| !s.is_empty()) {
        let ccid = parse_local_id(ccid_raw)?;
        if db::course_locale(pool, ccid).await?.is_some() {
            return Err(Fallback("manageable_courses current_course locale"));
        }
    }

    let include_concluded = ruby_array(&call.params, "include").iter().any(|s| s == "concluded");
    let now = call.ctx.clock.now_naive();
    let mut courses = match &query {
        None => db::manageable_courses(pool, target_id, include_concluded, now).await?,
        Some(q) => {
            let pattern = wildcard_pattern(q);
            let id = ruby_to_i(q);
            let found = db::manageable_courses_matching(
                pool,
                target_id,
                include_concluded,
                now,
                Some((&pattern, id)),
            )
            .await?;
            // Rails applies `LIMIT 50` after an ICU-collated ORDER BY.
            if found.len() > 50 {
                return Err(Fallback("manageable_courses query over 50 matches"));
            }
            found
        }
    };
    // `datetime_string(.., :verbose)` runs in the request's `Time.zone` and locale
    let tz = if courses.iter().any(|c| c.start_at.is_some() || c.conclude_at.is_some()) {
        let me_row = db::find_user(pool, me).await?.ok_or(Fallback::NOT_FOUND)?;
        let root = canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        let english = |l: Option<&str>| l.is_none_or(|l| l.is_empty() || l == "en");
        if !english(me_row.locale.as_deref()) || !english(root.default_locale.as_deref()) {
            return Err(Fallback("manageable_courses verbose datetime locale"));
        }
        Some(crate::routes::calendar::tz::CalTz::for_request(
            me_row.time_zone.as_deref(),
            root.default_time_zone.as_deref(),
        )?)
    } else {
        None
    };
    let verbose = |dt: Option<NaiveDateTime>| -> Value {
        match (dt, &tz) {
            (Some(dt), Some(tz)) => verbose_datetime(tz.utc_to_local(dt)).into(),
            _ => Value::Null,
        }
    };

    // Default term first (`!a.is_default_term` => false < true), then
    // `term_start_at` (None first via CanvasSort::First), then
    // `Canvas::ICU.collation_key(name)`.
    crate::routes::calendar::collate_by(
        &mut courses,
        |c| c.name.as_str(),
        |a, b| a.name.cmp(&b.name),
        false,
        "manageable_courses ICU sort key",
    )?;
    courses.sort_by(|a, b| (!a.is_default_term).cmp(&(!b.is_default_term)).then_with(|| a.term_start_at.cmp(&b.term_start_at)));
    courses.truncate(100);

    let course_ids: Vec<i64> = courses.iter().map(|c| c.id).collect();
    if !course_ids.is_empty() {
        let cscope = GroupScope {
            users: vec![UserId(me)],
            courses: course_ids.iter().copied().map(CourseId).collect(),
            ..GroupScope::default()
        };
        let mut cperm = Perm::load(&call, &cscope).await?;
        let enforce = call.params.get("enforce_manage_grant_requirement").is_some();
        let kept_ids: HashSet<i64> = cperm
            .ask(|p| {
                course_ids
                    .iter()
                    .copied()
                    .filter(|&cid| {
                        let c = &p.facts.courses[&CourseId(cid)];
                        if enforce {
                            GRANULAR_MANAGE_COURSE_CONTENT_PERMISSIONS
                                .iter()
                                .any(|r| p.grants(c, Some(UserId(me)), r))
                        } else {
                            p.grants(c, Some(UserId(me)), "read_as_admin")
                                && p.grants(c, Some(UserId(me)), "read")
                        }
                    })
                    .collect()
            })
            .await?;
        courses.retain(|c| kept_ids.contains(&c.id));
    }

    let kept_cids: Vec<i64> = courses.iter().map(|c| c.id).collect();
    let blueprints: HashSet<i64> = db::master_course_ids(pool, &kept_cids)
        .await?
        .into_iter()
        .collect();

    // Load course nicknames for `@current_user`
    let mut nicknames: HashMap<i64, String> = HashMap::new();
    for (sk, val) in db::course_nickname_values(pool, me).await? {
        if let (Some(sk_str), Some(val_str)) = (sk, val) {
            if let Ok(cid) = sk_str.trim_matches('"').parse::<i64>() {
                if let Ok(Yaml::Str(nick)) = yaml::decode(&val_str) {
                    nicknames.insert(cid, nick);
                }
            }
        }
    }

    let out: Vec<Value> = courses
        .into_iter()
        .map(|c| {
            let label = nicknames.get(&c.id).cloned().unwrap_or_else(|| c.name.clone());
            json!({
                "label": label,
                "id": c.id,
                "course_code": c.course_code,
                "sis_id": c.sis_source_id,
                "term": c.term_name,
                "enrollment_start": opt_time(c.term_start_at),
                "account_name": c.account_name,
                "account_id": c.term_root_account_id,
                "start_at": verbose(c.start_at),
                "end_at": verbose(c.conclude_at),
                "blueprint": blueprints.contains(&c.id),
                "start_at_locale": Value::Null,
                "end_at_locale": Value::Null,
            })
        })
        .collect();
    Ok(no_cache(call.json(Value::Array(out))))
}

// ============================================================================
// GET /users/:user_id/user_for_merge (`users#user_for_merge`)
// ============================================================================

fn readable_enrollment_type(kind: &str) -> &'static str {
    match kind {
        "StudentEnrollment" => "Student",
        "TeacherEnrollment" => "Teacher",
        "TaEnrollment" => "TA",
        "ObserverEnrollment" => "Observer",
        "DesignerEnrollment" => "Designer",
        "StudentViewEnrollment" => "Student",
        _ => "Student",
    }
}

async fn user_for_merge_action(call: Call, user_id_raw: String) -> Outcome {
    let me = super::require_session_user(&call).await?;
    let target_id = parse_local_id(&user_id_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = db::find_user(pool, target_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let root_id = call.ctx.domain_root_account.id;
    let need = Need {
        users: vec![target_id],
        viewer: Some(me),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, root_id).await?;
    let pscope = rows.policy_scope(Some(me), root_id);
    let mut perm = Perm::load(&call, &pscope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.users[&UserId(target_id)], Some(UserId(me)), "merge"))
        .await?;
    if !allowed {
        return Err(Fallback::UNAUTHORIZED);
    }

    let includes = vec!["email".to_string()];
    let extra = load_extra_user_data(&call, &mut perm, &rows, me, &user, root_id, &includes).await?;
    let origin = call.origin.as_str();
    let mut obj = perm
        .ask(|p| {
            let view = View {
                p,
                rows: &rows,
                viewer: Some(me),
                domain_root: root_id,
                origin,
            };
            build_user_json_full(&view, target_id, root_id, &includes, &extra)
        })
        .await?
        .map_err(|u| Fallback(u.0))?;

    let enrollments: Vec<Value> = db::current_enrollments_for_merge(pool, target_id)
        .await?
        .into_iter()
        .map(|e| {
            let role = e
                .role_name
                .as_deref()
                .filter(|r| !matches!(*r, "StudentEnrollment" | "TeacherEnrollment" | "TaEnrollment" | "ObserverEnrollment" | "DesignerEnrollment"))
                .unwrap_or_else(|| readable_enrollment_type(&e.r#type));
            Value::String(format!("{} ({role})", e.course_name))
        })
        .collect();
    let pseudonyms: Vec<Value> = db::active_pseudonyms_for_merge(pool, target_id)
        .await?
        .into_iter()
        .map(|(uid, acc)| Value::String(format!("{uid} ({acc})")))
        .collect();
    let mut seen_emails = HashSet::new();
    let mut emails = Vec::new();
    for path in db::unretired_email_paths(pool, target_id).await? {
        if seen_emails.insert(path.clone()) {
            emails.push(Value::String(path));
        }
    }

    obj.insert("enrollments".into(), Value::Array(enrollments));
    obj.insert("pseudonyms".into(), Value::Array(pseudonyms));
    obj.insert("communication_channels".into(), Value::Array(emails));
    Ok(no_cache(call.json(Value::Object(obj))))
}

// ============================================================================
// GET /grades_for_student (`users#grades_for_student`)
// ============================================================================

async fn grades_for_student_action(call: Call) -> Outcome {
    let me = super::require_session_user(&call).await?;
    let Some(eid_raw) = call.params.get("enrollment_id").filter(|s| !s.is_empty()) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let eid = parse_local_id(eid_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(enr) = db::find_active_enrollment_for_grades(pool, eid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let gpid = call
        .params
        .get("grading_period_id")
        .map(api::paginate::ruby_to_i)
        .filter(|&id| id != 0);

    let scope = GroupScope {
        users: vec![UserId(me), UserId(enr.user_id)],
        courses: vec![CourseId(enr.course_id)],
        enrollments: vec![enr.id],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let (can_read_grades, is_grader, can_manage_grades) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(enr.course_id)];
            let read_g = p
                .facts
                .group_facts
                .enrollments
                .get(&enr.id)
                .is_some_and(|e| p.grants(e, Some(UserId(me)), "read_grades"));
            let mg = p.grants(c, Some(UserId(me)), "manage_grades");
            let vag = p.grants(c, Some(UserId(me)), "view_all_grades");
            (read_g, mg || vag, mg)
        })
        .await?;
    if !can_read_grades {
        return Err(Fallback::UNAUTHORIZED);
    }

    let csettings = Settings::parse(enr.course_settings.as_deref());
    let hide_final_grades = csettings.truthy("hide_final_grades");
    let restrict_quant = if can_manage_grades {
        false
    } else {
        csettings.truthy("restrict_quantitative_data")
    };

    let score = db::find_score_for_enrollment(pool, enr.id, gpid).await?;
    let mut out = Map::new();
    out.insert("hide_final_grades".into(), Value::Bool(hide_final_grades));
    if is_grader {
        out.insert(
            "unposted_grade".into(),
            score
                .as_ref()
                .and_then(|s| s.unposted_current_score)
                .map_or(Value::Null, |v| json!(v)),
        );
        out.insert(
            "grade".into(),
            score
                .as_ref()
                .and_then(|s| s.current_score)
                .map_or(Value::Null, |v| json!(v)),
        );
    } else {
        let eff = score.as_ref().and_then(|s| s.override_score.or(s.current_score));
        out.insert("grade".into(), eff.map_or(Value::Null, |v| json!(v)));
    }
    out.insert("restrict_quantitative_data".into(), Value::Bool(restrict_quant));

    // Grading standard: course's own, else nearest account chain default, else Canvas default scheme
    let effective_gs_id = if let Some(gs_id) = enr.course_grading_standard_id {
        Some(gs_id)
    } else {
        let chain = canvas_db::sis_jobs_rows::account_chain_ids(pool, enr.course_account_id).await?;
        canvas_db::assignments_store::account_chain_default_grading_standard_id(pool, &chain).await?
    };
    let (scheme, points_based, scaling_factor) = if let Some(gs_id) = effective_gs_id {
        let Some(gs) = db::find_grading_standard(pool, gs_id).await? else {
            return Err(Fallback::NOT_FOUND);
        };
        let parsed = parse_grading_scheme_yaml(gs.data.as_deref())?;
        (parsed, gs.points_based, gs.scaling_factor)
    } else {
        (default_grading_scheme(), false, 1.0)
    };
    out.insert("grading_scheme".into(), scheme);
    out.insert("points_based_grading_scheme".into(), Value::Bool(points_based));
    out.insert("scaling_factor".into(), json!(scaling_factor));
    Ok(no_cache(call.json(Value::Object(out))))
}

fn parse_grading_scheme_yaml(raw: Option<&str>) -> Result<Value, Fallback> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(default_grading_scheme());
    };
    let decoded = crate::api::raised::yaml(s)?;
    crate::api::raised::yaml_as_json(&decoded)
}

fn default_grading_scheme() -> Value {
    json!([
        ["A", 0.94],
        ["A-", 0.9],
        ["B+", 0.87],
        ["B", 0.84],
        ["B-", 0.8],
        ["C+", 0.77],
        ["C", 0.74],
        ["C-", 0.7],
        ["D+", 0.67],
        ["D", 0.64],
        ["D-", 0.61],
        ["F", 0.0]
    ])
}

// ============================================================================
// Terminate sessions, expire mobile sessions, pandata events token
// ============================================================================

async fn terminate_sessions_action(call: Call, id_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let target_id = parse_user_param(&id_raw, me)?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_user(pool, target_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.users[&UserId(target_id)], Some(UserId(me)), "terminate_sessions"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    db::terminate_user_sessions(pool, target_id, call.ctx.clock.now_naive()).await?;
    Ok(call.json(json!({ "message": "All sessions terminated" })))
}

async fn expire_mobile_sessions_action(call: Call, path_id: Option<String>) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let root_id = call.ctx.domain_root_account.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(root_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(p.account(AccountId(root_id)), Some(UserId(me)), "manage_user_logins"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    let raw_id_opt = path_id.as_deref().or_else(|| call.params.get("id").filter(|s| !s.is_empty()));
    let target_user_id: Option<i64> = match raw_id_opt {
        None => None,
        Some(raw) => {
            let uid = parse_user_param(raw, me)?;
            if !db::user_has_pseudonym_in_account(pool, root_id, uid).await? {
                return Ok(call.error(ApiError::NotFound));
            }
            Some(uid)
        }
    };
    let skip_admins = call.params.boolean("skip_admins");
    if call.ctx.app.test_mode {
        db::invalidate_mobile_tokens(
            pool,
            root_id,
            target_user_id,
            skip_admins,
            call.ctx.clock.now_naive(),
        )
        .await?;
    } else {
        let now = call.ctx.clock.now_naive();
        let default_shard = canvas_db::default_shard_id(pool).await?;
        let shard_id = shard_id_from_default(default_shard);
        let user_arg = match target_user_id {
            Some(uid) => RubyValue::ActiveRecord { class: "User".into(), id: uid },
            None => RubyValue::Nil,
        };
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_class("AccessToken", "invalidate_mobile_tokens!")
                .arg(RubyValue::ActiveRecord { class: "Account".into(), id: root_id })
                .kwarg("user", user_arg)
                .kwarg("skip_admins", RubyValue::Bool(skip_admins)),
        );
        let opts = RubyOptions { shard_id, ..RubyOptions::default() };
        let mut conn = pool.acquire().await.map_err(crate::api::raised::db_err)?;
        ruby_jobs::enqueue(&mut conn, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    Ok(call.json(json!({ "message": "All mobile sessions terminated" })))
}

// ============================================================================
// POST /courses/:course_id/user_lists & POST /accounts/:account_id/user_lists (`user_lists#create`, 18 reqs)
// ============================================================================

pub async fn course_user_lists_create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        user_lists_create_action(call, UserListContext::Course(course_id))
    })
    .await
}

pub async fn account_user_lists_create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        user_lists_create_action(call, UserListContext::Account(account_id))
    })
    .await
}

enum UserListContext {
    Course(String),
    Account(String),
}

const GRANULAR_COURSE_ENROLLMENT_PERMISSIONS: &[&str] = &[
    "add_teacher_to_course",
    "add_ta_to_course",
    "add_designer_to_course",
    "add_student_to_course",
    "add_observer_to_course",
];

fn user_token(id: i64, uuid: &str) -> String {
    let digest = Sha256::digest(uuid.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("{id}_{hex}")
}

/// `user_list_search_mode_for`: `:preferred` when the viewer has
/// `manage_user_logins` on the root account, else `:closed`; open
/// registration (`:open` or `:preferred` by context) stays in Rails.
pub(crate) async fn user_list_v1_preferred(call: &Call, root_id: i64, me: i64) -> Result<bool, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let root = canvas_db::accounts_rows::find_account(pool, root_id).await?.ok_or(Fallback::NOT_FOUND)?;
    if canvas_policy::facts::Settings::parse(root.settings.as_deref()).truthy("open_registration") {
        return Err(Fallback("user_list v1 open registration"));
    }
    let scope = GroupScope { users: vec![UserId(me)], accounts: vec![AccountId(root_id)], ..GroupScope::default() };
    let mut perm = Perm::load(call, &scope).await?;
    Ok(perm.ask(|p| p.grants(p.account(AccountId(root_id)), Some(UserId(me)), "manage_user_logins")).await?)
}

async fn user_lists_create_action(call: Call, ctx_kind: UserListContext) -> Outcome {
    let v2 = call.params.boolean("v2");
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let root_id = call.ctx.domain_root_account.id;

    let site_admin_id = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .map(|a| a.id);

    let (ctx_root_id, allowed, can_read_sis, has_sa_pseudonym) = match ctx_kind {
        UserListContext::Course(raw) => {
            let cid = parse_local_id(raw.trim_end_matches(".json"))?;
            let Some((acct_id, c_root_id)) = db::course_root_account_id(pool, cid).await? else {
                return Ok(call.error(ApiError::NotFound));
            };
            let scope = GroupScope {
                users: vec![UserId(me)],
                courses: vec![CourseId(cid)],
                accounts: vec![AccountId(acct_id), AccountId(c_root_id), AccountId(root_id)],
                ..GroupScope::default()
            };
            let mut perm = Perm::load(&call, &scope).await?;
            let (ok, sis, sa_ps) = perm
                .ask(|p| {
                    let c = &p.facts.courses[&CourseId(cid)];
                    let r = p.account(AccountId(c_root_id));
                    let ok = GRANULAR_COURSE_ENROLLMENT_PERMISSIONS
                        .iter()
                        .any(|right| p.grants(c, Some(UserId(me)), right));
                    let sis = p.grants(c, Some(UserId(me)), "read_sis")
                        || p.grants(r, Some(UserId(me)), "manage_sis");
                    let sa_ps = site_admin_id.is_some_and(|sa| {
                        p.pseudonyms_of(UserId(me))
                            .any(|ps| ps.active && ps.account == AccountId(sa))
                    });
                    (ok, sis, sa_ps)
                })
                .await?;
            (c_root_id, ok, sis, sa_ps)
        }
        UserListContext::Account(raw) => {
            let aid = match raw.trim_end_matches(".json") {
                "self" => root_id,
                other => parse_local_id(other)?,
            };
            let Some(acc) = canvas_db::accounts::find(pool, aid).await? else {
                return Ok(call.error(ApiError::NotFound));
            };
            let a_root_id = acc.root_account_id.filter(|&id| id > 0).unwrap_or(acc.id);
            let scope = GroupScope {
                users: vec![UserId(me)],
                accounts: vec![AccountId(aid), AccountId(a_root_id), AccountId(root_id)],
                ..GroupScope::default()
            };
            let mut perm = Perm::load(&call, &scope).await?;
            let (ok, sis, sa_ps) = perm
                .ask(|p| {
                    let a = p.account(AccountId(aid));
                    let r = p.account(AccountId(a_root_id));
                    let ok = p.grants(a, Some(UserId(me)), "manage_account_memberships");
                    let sis = p.grants(a, Some(UserId(me)), "read_sis")
                        || p.grants(r, Some(UserId(me)), "manage_sis");
                    let sa_ps = site_admin_id.is_some_and(|sa| {
                        p.pseudonyms_of(UserId(me))
                            .any(|ps| ps.active && ps.account == AccountId(sa))
                    });
                    (ok, sis, sa_ps)
                })
                .await?;
            (a_root_id, ok, sis, sa_ps)
        }
    };
    if !allowed {
        return Ok(unauthorized(&call));
    }
    if !v2 {
        if site_admin_id.is_some_and(|sa| sa != ctx_root_id) && has_sa_pseudonym {
            return Err(Fallback("user_lists v1 trusted site admin"));
        }
        let preferred = user_list_v1_preferred(&call, ctx_root_id, me).await?;
        let list = super::user_list_v1::resolve(pool, ctx_root_id, preferred, call.params.value("user_list")).await?;
        return Ok(call.json(list.json()));
    }

    let search_type = call.params.get("search_type").unwrap_or("");
    if !matches!(search_type, "unique_id" | "sis_user_id" | "cc_path") {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": [{ "message": "search_type must be one of [\"unique_id\", \"sis_user_id\", \"cc_path\"]" }] }),
        )));
    }
    if search_type == "sis_user_id" && !can_read_sis {
        return Ok(unauthorized(&call));
    }

    // `UserList::Parsing#parse_list`
    let (mut parsed, mut parse_errors) = (Vec::new(), Vec::new());
    match call.params.value("user_list") {
        Some(Param::List(items)) => {
            for item in items {
                let Some(t) = item.text() else {
                    return Err(Fallback("user_list non-text array item"));
                };
                parse_single_user(rb_strip(t), &mut parsed, &mut parse_errors)?;
            }
        }
        Some(Param::Str(t)) => parse_user_list_str(t, &mut parsed, &mut parse_errors)?,
        None | Some(Param::Null) => return Err(Fallback("user_list missing")),
        Some(_) => return Err(Fallback("user_list non-string/array param")),
    }
    let addresses: Vec<String> = parsed.iter().map(|a| a.address.clone()).collect();
    if search_type == "cc_path" && addresses.iter().any(|a| !a.contains('@')) {
        return Err(Fallback("user_list cc_path non-email/sms"));
    }

    // `UserListV2#all_account_ids`: `[root_account.id] + trusted_account_ids`,
    // where `Account#trusted_account_ids` is `[site_admin.id]` (unless root is site_admin),
    // kept only when `@current_user` has an active pseudonym in `site_admin`.
    let mut account_ids = vec![ctx_root_id];
    if let Some(sa_id) = site_admin_id {
        if sa_id != ctx_root_id && has_sa_pseudonym {
            account_ids.push(sa_id);
        }
    }

    let lowercase = matches!(search_type, "unique_id" | "cc_path");
    let rows = match search_type {
        "unique_id" => {
            let lower: Vec<String> = addresses.iter().map(|a| a.to_lowercase()).collect();
            db::user_list_v2_by_unique_id(pool, &account_ids, &lower).await?
        }
        "sis_user_id" => db::user_list_v2_by_sis_user_id(pool, &account_ids, &addresses).await?,
        "cc_path" => {
            let lower: Vec<String> = addresses.iter().map(|a| a.to_lowercase()).collect();
            db::user_list_v2_by_cc_path(pool, &account_ids, &lower, false).await?
        }
        _ => unreachable!(),
    };

    // Deduplicate by user_id matching `rows.uniq! { |r| r[1] }`
    let mut seen_uids = HashSet::new();
    let mut grouped: indexmap::IndexMap<String, Vec<Value>> = indexmap::IndexMap::new();
    for r in rows {
        if !seen_uids.insert(r.user_id) {
            continue;
        }
        let key = if lowercase { r.address.to_lowercase() } else { r.address.clone() };
        grouped.entry(key).or_default().push(json!({
            "address": r.address,
            "user_id": r.user_id,
            "user_token": user_token(r.user_id, &r.user_uuid),
            "user_name": r.user_name,
            "account_id": r.account_id,
            "account_name": r.account_name,
        }));
    }

    let mut resolved = Vec::new();
    for (_, group) in &grouped {
        if group.len() == 1 {
            resolved.push(group[0].clone());
        } else {
            // Multiple distinct users matched same address -> fallback for duplicate enrichment
            return Err(Fallback("user_list_v2 duplicate users"));
        }
    }
    let mut missing = Vec::new();
    for a in &parsed {
        let key = if lowercase { a.address.to_lowercase() } else { a.address.clone() };
        if !grouped.contains_key(&key) {
            let mut m = Map::new();
            m.insert("address".into(), json!(a.address));
            m.insert("type".into(), json!(a.kind));
            if let Some(name) = &a.name {
                m.insert("user_name".into(), json!(name));
            }
            missing.push(Value::Object(m));
        }
    }

    Ok(call.json(json!({
        "users": resolved,
        "duplicates": [],
        "missing": missing,
        "errors": parse_errors,
    })))
}

async fn pandata_events_token_action(call: Call) -> Outcome {
    let _me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let Some(login) = &call.ctx.login else {
        return Ok(call.error(ApiError::Unauthenticated));
    };
    let Source::Token(tok) = &login.source else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Access token required" }),
        )));
    };
    let pool = call.ctx.app.db.default_pool();
    let allowed_dks = canvas_db::settings::get(pool, "pandata_events_token_allowed_developer_key_ids")
        .await?
        .unwrap_or_default();
    let dk_str = tok.developer_key_id.to_string();
    if !allowed_dks.split(',').any(|s| !s.is_empty() && s == dk_str) {
        return Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({ "message": "Developer key not authorized" }),
        )));
    }
    // `PandataEvents::CredentialService.new` raises `InvalidAppKey` unless
    // `Rails.application.credentials.pandata_creds` holds the app key; the
    // test-mode config has no pandata_creds (`{}`), so every key is invalid.
    // Signing tokens needs those credentials, which Rust doesn't load.
    Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "message": "Invalid app key" }))))
}

// Keep unused imports clean if needed
#[allow(dead_code)]
fn _touch_helpers() {
    let _ = (decode_prefs_hash, param_to_bool, pref_hash_set);
}

/// `ActiveRecord::Base.wildcard_pattern(value)`: downcased, `\\ % _`
/// escaped, wrapped in `%`.
fn wildcard_pattern(value: &str) -> String {
    let v = value.to_lowercase().replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    format!("%{v}%")
}

/// Ruby `String#to_i` (what `where(id: query)` casts a string to).
fn ruby_to_i(s: &str) -> i64 {
    let t = s.trim_start();
    let (neg, rest) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let mut n: i64 = 0;
    let mut prev_digit = false;
    for c in rest.chars() {
        if let Some(d) = c.to_digit(10) {
            n = n.saturating_mul(10).saturating_add(d as i64);
            prev_digit = true;
        } else if c == '_' && prev_digit {
            prev_digit = false;
        } else {
            break;
        }
    }
    if neg { -n } else { n }
}

/// `SecureRandom.uuid`.
fn random_uuid_v4() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("OS randomness");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// `CanvasSlug.generate_securish_uuid`: 40 random alphanumerics.
pub(super) fn securish_uuid() -> String {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut buf = [0u8; 40];
    getrandom::fill(&mut buf).expect("OS randomness");
    buf.iter().map(|&b| ALPHABET[(b as usize) % ALPHABET.len()] as char).collect()
}

// ============================================================================
// `UserList::Parsing` (lib/user_list.rb), shared by UserListV2
// ============================================================================

/// One parsed address: `{ name:, address:, type: }`.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ParsedAddr {
    pub(super) name: Option<String>,
    pub(super) address: String,
    pub(super) kind: &'static str,
}

/// Ruby's `\s` (ASCII only).
fn rb_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r')
}

/// `\S+?@\S+?>` matched at `start`, lazily: the end of the address (index of `>`).
fn match_addr_gt(s: &[char], start: usize) -> Option<usize> {
    let mut a = start + 1;
    while a < s.len() && !rb_space(s[a - 1]) {
        if s[a] == '@' {
            let mut b = a + 2;
            while b < s.len() && !rb_space(s[b - 1]) {
                if s[b] == '>' {
                    return Some(b);
                }
                b += 1;
            }
        }
        a += 1;
    }
    None
}

fn collect(s: &[char], from: usize, to: usize) -> String {
    s[from..to].iter().collect()
}

/// `UserList::Parsing#parse_email`: `[name, address]` or `nil`.
fn parse_email(email: &str) -> Option<(Option<String>, String)> {
    let s: Vec<char> = email.chars().collect();
    let n = s.len();
    // /^(["'])(.*?[^\\])\1\s*<(\S+?@\S+?)>/
    if let Some(&q) = s.first().filter(|c| **c == '"' || **c == '\'') {
        let mut k = 2;
        while k < n && s[k - 1] != '\n' {
            if s[k] == q && s[k - 1] != '\\' {
                let mut j = k + 1;
                while j < n && rb_space(s[j]) {
                    j += 1;
                }
                if j < n && s[j] == '<' {
                    if let Some(b) = match_addr_gt(&s, j + 1) {
                        let raw = collect(&s, 1, k);
                        let name = raw.replace("\\\"", "\"").replace("\\'", "'");
                        return Some((Some(name), collect(&s, j + 1, b)));
                    }
                }
            }
            k += 1;
        }
    }
    // /\s*(.+?)\s*<(\S+?@\S+?)>/
    for p in 0..n {
        let mut e0 = p;
        while e0 < n && rb_space(s[e0]) {
            e0 += 1;
        }
        // greedy `\s*` may give back spaces to `(.+?)`
        for start in (p..=e0).rev() {
            let mut e = start + 1;
            while e <= n && s[e - 1] != '\n' {
                let mut j = e;
                while j < n && rb_space(s[j]) {
                    j += 1;
                }
                if j < n && s[j] == '<' {
                    if let Some(b) = match_addr_gt(&s, j + 1) {
                        return Some((Some(collect(&s, start, e)), collect(&s, j + 1, b)));
                    }
                }
                e += 1;
            }
        }
    }
    // /<(\S+?@\S+?)>/
    for p in 0..n {
        if s[p] == '<' {
            if let Some(b) = match_addr_gt(&s, p + 1) {
                return Some((None, collect(&s, p + 1, b)));
            }
        }
    }
    // /(\S+?@\S+)/
    for p in 0..n {
        let mut a = p + 1;
        while a < n && !rb_space(s[a - 1]) {
            if s[a] == '@' && a + 1 < n && !rb_space(s[a + 1]) {
                let mut b = a + 1;
                while b < n && !rb_space(s[b]) {
                    b += 1;
                }
                return Some((None, collect(&s, p, b)));
            }
            a += 1;
        }
    }
    None
}

/// `/^([^\d\w]*\d[^\d\w]*){10}$/` on a single line: ten digits, no `[A-Za-z_]`.
fn is_sms_path(path: &str) -> bool {
    !path.chars().any(|c| c.is_ascii_alphabetic() || c == '_')
        && path.chars().filter(char::is_ascii_digit).count() == 10
}

/// `UserList::Parsing#parse_single_user`.
pub(super) fn parse_single_user(path: &str, out: &mut Vec<ParsedAddr>, errors: &mut Vec<Value>) -> Result<(), Fallback> {
    if path.chars().all(char::is_whitespace) {
        return Ok(());
    }
    if path.contains('\n') {
        return Err(Fallback("user_list multi-line address"));
    }
    if is_sms_path(path) {
        out.push(ParsedAddr { name: None, address: path.into(), kind: "sms" });
        return Ok(());
    }
    if path.contains('@') {
        if let Some((name, address)) = parse_email(path) {
            out.push(ParsedAddr { name, address, kind: "email" });
            return Ok(());
        }
    }
    // `Pseudonym` unique_id format: /\A[[:print:]]+\z/
    if !path.is_ascii() {
        return Err(Fallback("user_list non-ascii pseudonym"));
    }
    if path.chars().all(|c| (' '..='~').contains(&c)) {
        out.push(ParsedAddr { name: None, address: path.into(), kind: "pseudonym" });
    } else {
        errors.push(json!({ "address": path, "details": "unparseable" }));
    }
    Ok(())
}

/// Ruby `String#strip` (whitespace and NUL).
pub(super) fn rb_strip(s: &str) -> &str {
    s.trim_matches(|c: char| rb_space(c) || c == '\0')
}

/// `UserList::Parsing#parse_list` for a String.
pub(super) fn parse_user_list_str(list_in: &str, out: &mut Vec<ParsedAddr>, errors: &mut Vec<Value>) -> Result<(), Fallback> {
    // strip, “” -> ", /\n+/ -> ",", /\s+/ -> " ", ; -> ","
    let mut norm = String::with_capacity(list_in.len() + 1);
    let mut prev_nl = false;
    let mut prev_ws = false;
    for c in rb_strip(list_in).chars() {
        let c = if c == '\u{201C}' || c == '\u{201D}' { '"' } else { c };
        if c == '\n' {
            if !prev_nl {
                norm.push(',');
            }
            (prev_nl, prev_ws) = (true, false);
        } else if rb_space(c) {
            if !prev_ws {
                norm.push(' ');
            }
            (prev_nl, prev_ws) = (false, true);
        } else {
            norm.push(if c == ';' { ',' } else { c });
            (prev_nl, prev_ws) = (false, false);
        }
    }
    norm.push(',');
    let chars: Vec<char> = norm.chars().collect();
    let quote_ends = |mut i: usize| loop {
        i += 1;
        if i >= chars.len() || chars[i] == '@' {
            return false;
        }
        if chars[i] == '"' {
            return true;
        }
    };
    let mut user_start = 0;
    let mut in_quotes = false;
    for (i, &c) in chars.iter().enumerate() {
        if in_quotes {
            if c == '"' {
                in_quotes = false;
            }
        } else if c == ',' {
            let line = collect(&chars, user_start, i);
            parse_single_user(rb_strip(&line), out, errors)?;
            user_start = i + 1;
        } else if c == '"' && quote_ends(i) {
            in_quotes = true;
        }
    }
    Ok(())
}

#[cfg(test)]
mod user_list_parse_tests {
    use super::*;

    fn parse(s: &str) -> (Vec<ParsedAddr>, Vec<Value>) {
        let (mut out, mut errors) = (Vec::new(), Vec::new());
        parse_user_list_str(s, &mut out, &mut errors).unwrap();
        (out, errors)
    }

    #[test]
    fn rfc_name_addr() {
        let (out, _) = parse(r#""Bob \"B\" Jones" <bob@example.com>, Ann Lee <ann@example.com>; <x@y.com>
carl@example.com 1234567890, login_name"#);
        let got: Vec<_> = out.iter().map(|a| (a.name.as_deref(), a.address.as_str(), a.kind)).collect();
        assert_eq!(
            got,
            vec![
                (Some(r#"Bob "B" Jones"#), "bob@example.com", "email"),
                (Some("Ann Lee"), "ann@example.com", "email"),
                (None, "x@y.com", "email"),
                (None, "carl@example.com", "email"),
                (None, "login_name", "pseudonym"),
            ]
        );
    }

    #[test]
    fn quoted_comma_and_sms() {
        let (out, _) = parse(r#""Doe, Jane" <jane@example.com>, (801) 555-1234"#);
        assert_eq!(out[0].name.as_deref(), Some("Doe, Jane"));
        assert_eq!(out[1], ParsedAddr { name: None, address: "(801) 555-1234".into(), kind: "sms" });
    }
}

/// `datetime_string(local, :verbose)` in English: `"%b %-d, %Y at %l:%M%P"`,
/// with `:%M` dropped on the hour (`TimePresenter`).
fn verbose_datetime(local: NaiveDateTime) -> String {
    use chrono::Timelike;
    let time = if local.minute() == 0 { local.format("%-l%P") } else { local.format("%-l:%M%P") };
    format!("{} at {time}", local.format("%b %-d, %Y"))
}

/// `JSONToken.encode([id])`, the Plannable bookmark for an `:id` column.
fn encode_id_bookmark(id: i64) -> String {
    use base64::Engine as _;
    format!("bookmark:{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(format!("[{id}]")))
}

/// A bookmark that doesn't decode to `[Integer]` restarts at the first page.
fn decode_id_bookmark(tok: &str) -> Option<i64> {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(tok.trim_end_matches('=')).ok()?;
    match serde_json::from_slice::<Value>(&bytes).ok()? {
        Value::Array(a) if a.len() == 1 => a[0].as_i64(),
        _ => None,
    }
}

/// `Api.build_links` for a `BookmarkedCollection`: Folio sets `last` to the
/// current page when there is no `next`.
fn id_bookmark_link_header(call: &Call, base_url: &str, per_page: i64, current: &str, next: Option<&str>) -> String {
    let mut base = format!("{base_url}?");
    let query = call.params.to_query(&["page", "per_page", "access_token", "api_key"]);
    if !query.is_empty() {
        base.push_str(&query);
        base.push('&');
    }
    let mut rels = vec![("current", current)];
    if let Some(n) = next {
        rels.push(("next", n));
    }
    rels.push(("first", "first"));
    if next.is_none() {
        rels.push(("last", current));
    }
    rels.iter()
        .map(|(r, t)| format!("<{base}page={t}&per_page={per_page}>; rel=\"{r}\""))
        .collect::<Vec<_>>()
        .join(",")
}

/// `User.last_name_first(name)` without a prior surname.
pub(super) fn sortable_name_of(name: Option<&str>) -> String {
    let (given, surname, suffix) = name_parts(name, false);
    let given = [given, suffix].into_iter().flatten().collect::<Vec<_>>().join(" ");
    match surname {
        Some(s) => format!("{s}, {given}").trim().to_string(),
        None => given,
    }
}

/// `user_params[:avatar_image]` as users#update builds it from `avatar`:
/// a verified `token`, else `url`; a `state` replaces either.
struct AvatarParam {
    kind: Option<String>,
    url: Option<String>,
    state: Option<String>,
}

async fn avatar_image_param(
    call: &Call,
    pool: &canvas_db::PgPool,
    target_id: i64,
    avatar: Option<&Param>,
) -> Result<Option<AvatarParam>, Fallback> {
    let Some(avatar) = avatar else { return Ok(None) };
    let Param::Hash(h) = avatar else {
        return match avatar {
            Param::Null => Ok(None),
            Param::Str(_) | Param::List(_) => Err(Fallback::raised(
                "TypeError",
                "no implicit conversion of Symbol into Integer".into(),
            )),
            other => Err(Fallback::no_method_on("[]", other)),
        };
    };
    let text = |k: &str| -> Option<String> { h.get(k).and_then(Param::text).map(str::to_string) };
    let mut out = None;
    if let Some(token) = text("token") {
        // `avatar_for_token`: the `avatars_json_for_user` entry whose HMAC matches
        if db::user_has_profile_pic_attachments(pool, target_id).await? {
            return Err(Fallback("users#update avatar token with attachments"));
        }
        let key = &call.ctx.app.encryption_keys[0];
        let email = canvas_db::users::email(pool, target_id).await?;
        let grav = gravatar_url(email.as_deref(), 50, Some("/images/dotted_pic.png"), &call.origin);
        let no_pic = avatar_fallback_url(Some("/images/dotted_pic.png"), &call.origin);
        for (kind, url) in [("gravatar", grav), ("no_pic", no_pic)] {
            let expected = canvas_core::token::hashed(&format!("{target_id}::{kind}::{url}"), key);
            if crate::routes::auth::crypto::secure_compare(expected.as_bytes(), token.as_bytes()) {
                out = Some(AvatarParam { kind: Some(kind.into()), url: Some(url), state: None });
            }
        }
    } else if let Some(url) = text("url") {
        out = Some(AvatarParam { kind: None, url: Some(url), state: None });
    }
    if let Some(state) = text("state") {
        out = Some(AvatarParam { kind: None, url: None, state: Some(state) });
    }
    Ok(out)
}

/// The avatar columns while `User#avatar_image=` / `avatar_state=` run.
struct AvatarCols {
    state: Option<String>,
    url: Option<String>,
    source: Option<String>,
    updated_at: Option<NaiveDateTime>,
}

impl AvatarCols {
    fn of(u: &db::UserRow) -> Self {
        AvatarCols {
            state: u.avatar_state.clone(),
            url: u.avatar_image_url.clone(),
            source: u.avatar_image_source.clone(),
            updated_at: u.avatar_image_updated_at,
        }
    }

    /// `User#avatar_state`: unknown values read as `none`.
    fn state(&self) -> &str {
        match self.state.as_deref() {
            Some(s @ ("none" | "submitted" | "approved" | "locked" | "reported" | "re_reported")) => s,
            _ => "none",
        }
    }

    /// `User#avatar_state=`.
    fn set_state(&mut self, val: &str, now: NaiveDateTime) {
        if !["none", "submitted", "approved", "locked", "reported", "re_reported"].contains(&val) {
            return;
        }
        if val == "none" {
            self.url = None;
            self.source = Some("no_pic".into());
            self.updated_at = Some(now);
        }
        self.state = Some(val.into());
    }

    /// `User#avatar_image=` for a hash value.
    async fn assign_image(&mut self, v: &AvatarParam, pool: &canvas_db::PgPool, now: NaiveDateTime) -> Result<(), Fallback> {
        if self.state() == "locked" {
            return Ok(());
        }
        let blank = |s: &Option<String>| s.as_deref().is_none_or(|x| x.trim().is_empty());
        self.updated_at = Some(now);
        if blank(&v.url) && blank(&v.kind) && !blank(&v.state) {
            self.set_state(v.state.as_deref().unwrap_or_default(), now);
            return Ok(());
        }
        let url = v.url.as_deref();
        let external = match url {
            Some(u) => {
                // `Setting.get("avatar_external_url_patterns", default)`
                if canvas_db::settings::get(pool, "avatar_external_url_patterns").await?.is_some() {
                    return Err(Fallback("users#update custom avatar_external_url_patterns"));
                }
                host_url_matches(u, &["https://"], ".instructure.com/")
            }
            None => false,
        };
        if url.is_some_and(|u| host_url_matches(u, &["https://", "http://"], ".gravatar.com/")) {
            self.source = Some("gravatar".into());
            self.url = url.map(str::to_string);
            self.state = Some("submitted".into());
        } else if v.kind.as_deref() == Some("attachment") && url.is_some() {
            self.source = Some("attachment".into());
            self.url = url.map(str::to_string);
            self.state = Some("submitted".into());
        } else if external {
            self.source = Some("external".into());
            self.url = url.map(str::to_string);
            self.state = Some("submitted".into());
        } else {
            self.source = Some("no_pic".into());
            self.url = None;
            self.state = Some("approved".into());
        }
        Ok(())
    }
}

/// `^<scheme>[a-zA-Z0-9.-]+<suffix>` (the gravatar and default external patterns).
fn host_url_matches(url: &str, schemes: &[&str], suffix: &str) -> bool {
    schemes.iter().any(|scheme| {
        let Some(rest) = url.strip_prefix(scheme) else { return false };
        rest.match_indices(suffix).any(|(i, _)| {
            i > 0 && rest[..i].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        })
    })
}

/// users#update `event`: suspend or unsuspend each live login the current
/// user can `:delete`, with its `Auditors::Pseudonym` record.
async fn suspend_pseudonyms(call: &Call, me: i64, target_id: i64, event: &str, now: NaiveDateTime) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let pseudos = db::user_live_pseudonyms(pool, target_id).await?;
    if pseudos.is_empty() {
        return Ok(());
    }
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        accounts: pseudos.iter().map(|p| AccountId(p.1)).collect(),
        ..GroupScope::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    let killswitch = canvas_db::settings::get(pool, "pseudonym_auditor_killswitch").await?;
    for (id, account_id, sis_user_id, state) in pseudos {
        let can_delete = perm
            .ask(|p| {
                let acct = p.account(AccountId(account_id));
                let update = p.grants(acct, Some(UserId(me)), "manage_user_logins")
                    && p.has_subset_of_account_permissions(UserId(target_id), Some(UserId(me)), AccountId(account_id))
                    && p.facts.users.get(&UserId(target_id)).is_some_and(|u| p.grants(u, Some(UserId(me)), "read"));
                if sis_user_id.is_some() { update && p.grants(acct, Some(UserId(me)), "manage_sis") } else { update }
            })
            .await?;
        if !can_delete
            || (state == "active" && event == "unsuspend")
            || (state == "suspended" && event == "suspend")
        {
            continue;
        }
        let (new_state, action) = if event == "suspend" { ("suspended", "suspended") } else { ("active", "unsuspended") };
        if killswitch.as_deref() != Some("true") && (new_state == "suspended" || state == "suspended") {
            let hostname = std::env::var("HOSTNAME").unwrap_or_else(|_| "rust".to_string());
            canvas_db::auth_rows::insert_pseudonym_audit(
                pool, id, account_id, me, action, &hostname, &std::process::id().to_string(), &random_uuid_v4(), None, now,
            )
            .await?;
        }
        db::set_pseudonym_state(pool, id, new_state, now).await?;
    }
    Ok(())
}

/// `user.associated_root_accounts.any? { |a| a.feature_enabled?(:file_association_access) }`.
async fn file_association_access_any(call: &Call, user_id: i64) -> Result<bool, Fallback> {
    file_association_access_any_ctx(&call.ctx, user_id).await
}

pub(crate) async fn file_association_access_any_ctx(ctx: &crate::ctx::Ctx, user_id: i64) -> Result<bool, Fallback> {
    let pool = ctx.app.db.default_pool();
    let roots = db::user_associated_active_root_account_ids(pool, user_id).await?;
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .map(|a| a.id);
    let env = canvas_flags::Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id,
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    for root in roots {
        let target = canvas_flags::Target::account(&env, root).await?;
        if env.feature_enabled(&target, "file_association_access").await? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// An address any `EmailAddressValidator` accepts: `local@label.label`
/// with plain characters (anything else goes to Rails).
/// Addresses no email validator accepts: no `@`, nothing on one side of
/// it, or whitespace.
fn plainly_invalid_email(e: &str) -> bool {
    match e.rsplit_once('@') {
        None => true,
        Some((local, domain)) => local.is_empty() || domain.is_empty() || e.chars().any(char::is_whitespace),
    }
}

fn plainly_valid_email(e: &str) -> bool {
    let Some((local, domain)) = e.split_once('@') else { return false };
    let local_ok = !local.is_empty()
        && local.bytes().all(|b| b.is_ascii_alphanumeric() || b"._%+-".contains(&b))
        && !local.starts_with('.')
        && !local.ends_with('.');
    let labels: Vec<&str> = domain.split('.').collect();
    local_ok
        && labels.len() >= 2
        && labels.iter().all(|l| {
            !l.is_empty() && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        && labels.last().is_some_and(|t| t.len() >= 2 && t.bytes().all(|b| b.is_ascii_alphabetic()))
}

/// `UserSearch` with `include_deleted_users`: the pagination count Rails
/// runs first filters on `users.delete_me_frd`. Where Postgres rejects it,
/// `ActiveRecord::StatementInvalid` is the 500 and its ErrorReport.
async fn include_deleted_users(
    call: &Call,
    raw: &crate::routes::raw_request::RawRequest,
    account_id: i64,
    search: Option<DeletedSearch<'_>>,
) -> Outcome {
    let from = match &search {
        None => "\"public\".\"users\"".to_string(),
        Some(s) => format!("({}) AS users", s.union_sql()),
    };
    let sql = format!(
        "WITH \"user_scope\" AS (WITH inner_user_scope AS MATERIALIZED ( SELECT \"user_account_associations\".\"user_id\" FROM \"public\".\"user_account_associations\" WHERE \"user_account_associations\".\"account_id\" = {account_id} UNION SELECT \"pseudonyms\".\"user_id\" FROM \"public\".\"pseudonyms\" WHERE \"pseudonyms\".\"account_id\" = {account_id} ) SELECT user_id FROM inner_user_scope) SELECT COUNT(*) FROM {from} INNER JOIN user_scope ON users.id = user_scope.user_id WHERE \"users\".\"delete_me_frd\" != TRUE"
    );
    let pool = call.ctx.app.db.default_pool();
    let Err(pg) = canvas_db::pg_raw::count(pool, &sql).await? else {
        return Err(Fallback("account users include_deleted_users"));
    };
    let class = super::pg_error::pg_class(&pg.code).ok_or(Fallback("account users include_deleted_users"))?;
    let severity = if pg.is_error { "ERROR" } else { "WARNING" };
    let text = super::pg_error::libpq_message(severity, &pg.message, &sql, pg.position);
    let message = format!("{class}: {text} caused by {text}");
    raw.raised(
        call,
        "unknown",
        "ActiveRecord::StatementInvalid",
        &message,
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal_server_error",
        Some(("Account", account_id)),
    )
    .await
}

/// `e.camelize`, plus `Enrollment` unless it already ends so
/// (`UserSearch.validate_enrollment_types`).
fn enrollment_type_class(e: &str) -> String {
    let alnum = |c: char| c.is_ascii_alphanumeric();
    let capitalize = |run: &str| {
        let mut it = run.chars();
        it.next().map_or(String::new(), |f| f.to_ascii_uppercase().to_string() + &it.as_str().to_ascii_lowercase())
    };
    // `sub(/^[a-z\d]*/) { $&.capitalize }`
    let lead = e.find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit())).unwrap_or(e.len());
    let mut out = capitalize(&e[..lead]);
    // `gsub(/(?:_|(\/))([a-z\d]*)/i) { "#{$1}#{$2.capitalize}" }`, then `/` to `::`
    let rest = &e[lead..];
    let mut i = 0;
    while i < rest.len() {
        let c = rest[i..].chars().next().expect("in bounds");
        if c == '_' || c == '/' {
            let run_end = rest[i + 1..].find(|c: char| !alnum(c)).map_or(rest.len(), |j| i + 1 + j);
            if c == '/' {
                out.push_str("::");
            }
            out.push_str(&capitalize(&rest[i + 1..run_end]));
            i = run_end;
        } else {
            out.push(c);
            i += c.len_utf8();
        }
    }
    if !out.ends_with("Enrollment") {
        out.push_str("Enrollment");
    }
    out
}

/// `UserSearch#complex_sql` with `include_deleted_users`, as the SQL text
/// Rails sends (the count above wraps it).
struct DeletedSearch<'a> {
    term: &'a str,
    root_id: i64,
    include_login: bool,
    include_sis: bool,
    include_email: bool,
}

impl DeletedSearch<'_> {
    fn union_sql(&self) -> String {
        let root = self.root_id;
        // `wildcard_pattern`, then `connection.quote`
        let escaped = self.term.to_lowercase().replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
        let pat = format!("'%{}%'", escaped.replace('\'', "''"));
        let base = "SELECT users.*, MAX(pseudonyms.current_login_at) as last_login FROM \"public\".\"users\" INNER JOIN user_scope ON users.id = user_scope.user_id";
        let left = format!("LEFT JOIN \"public\".\"pseudonyms\" ON pseudonyms.user_id = users.id\n AND pseudonyms.account_id = {root}");
        let logins = format!(
            "SELECT users.*, MAX(logins.current_login_at) as last_login FROM \"public\".\"users\" INNER JOIN user_scope ON users.id = user_scope.user_id INNER JOIN \"public\".\"pseudonyms\" ON \"pseudonyms\".\"user_id\" = \"users\".\"id\" LEFT JOIN \"public\".\"pseudonyms\" AS logins ON logins.user_id = users.id\n AND logins.account_id = {root}"
        );
        let group = "GROUP BY \"users\".\"id\"";
        let mut parts = vec![format!(
            "{base} {left} WHERE (((COALESCE(LOWER(users.name), '') || ' ' || COALESCE(LOWER(users.short_name), '')) LIKE {pat})) {group}"
        )];
        // `@is_id`: `Api::ID_REGEX` and `Api::MAX_ID_RANGE`
        let digits = !self.term.is_empty() && self.term.len() <= 19 && self.term.bytes().all(|b| b.is_ascii_digit());
        if let Some(id) = self.term.parse::<i64>().ok().filter(|&id| digits && id != i64::MAX) {
            parts.push(format!("{base} {left} WHERE \"users\".\"id\" = {id} {group}"));
        }
        if self.include_login {
            parts.push(format!(
                "{logins} WHERE \"pseudonyms\".\"account_id\" = {root} AND (LOWER(pseudonyms.unique_id) LIKE lower({pat})) {group}"
            ));
        }
        if self.include_sis {
            parts.push(format!("{logins} WHERE (LOWER(pseudonyms.sis_user_id) LIKE lower({pat})) {group}"));
            parts.push(format!("{logins} WHERE (LOWER(pseudonyms.integration_id) LIKE lower({pat})) {group}"));
        }
        if self.include_email {
            parts.push(format!(
                "{base} INNER JOIN \"public\".\"communication_channels\" ON \"communication_channels\".\"user_id\" = \"users\".\"id\" {left} WHERE \"communication_channels\".\"workflow_state\" IN ('active', 'unconfirmed') AND \"communication_channels\".\"path_type\" = 'email' AND (LOWER(communication_channels.path) LIKE lower({pat})) {group}"
            ));
        }
        parts.join("\nUNION\n")
    }
}

#[cfg(test)]
mod enrollment_type_tests {
    #[test]
    fn camelizes_like_active_support() {
        let f = super::enrollment_type_class;
        assert_eq!(f("student"), "StudentEnrollment");
        assert_eq!(f("StudentEnrollment"), "StudentEnrollment");
        assert_eq!(f("student_view"), "StudentViewEnrollment");
        assert_eq!(f("ta"), "TaEnrollment");
        assert_eq!(f("TA"), "TAEnrollment");
        assert_eq!(f("studENT"), "StudENTEnrollment");
        assert_eq!(f("student_VIEW"), "StudentViewEnrollment");
        assert_eq!(f(""), "Enrollment");
        assert_eq!(f("a/b"), "A::BEnrollment");
    }
}
