//! Wave 16 route-coverage ports for `users` and `profile` controllers:
//! - `GET /profile/observees` (`profile#observees`)
//! - `GET /profile/qr_mobile_login` (`profile#qr_mobile_login`)
//! - `POST /profile/toggle_disable_inbox` (`profile#toggle_disable_inbox`)
//! - `POST /users/toggle_hide_dashcard_color_overlays` (`users#toggle_hide_dashcard_color_overlays`)
//! - `GET /search/bookmarks` (`users#bookmark_search`)
//! - `GET /{courses,groups,accounts}/:id/media_download` (`users#media_download`)
//! - `GET /users/new`, `GET /accounts/:account_id/users/new` (`users#new`)

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_core::yaml::Value as Yaml;
use canvas_db::users_rows as db;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Value, json};

use super::{
    Perm, decode_prefs_hash, extra_actions, param_to_bool, pref_hash_get, pref_hash_set, yaml_truthy,
};
use crate::AppState;
use crate::api::{self, Fallback};
use crate::page::error_pages::ErrorAt;
use crate::page::{self, Crumb, Page, Req, Shell, nav};

fn apply_cache_buster(res: &mut Response, xhr: bool) {
    if !xhr {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut()
            .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
}

/// `GET /profile/observees` (`profile#observees`).
pub async fn profile_observees(State(app): State<AppState>, req: Request) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| profile_observees_page(r, headers)).await
}

async fn profile_observees_page(mut req: Req, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let l = shell.locale.as_str();
    let pool = req.ctx.app.db.default_pool();
    if db::find_user(pool, shell.user.id).await?.is_none_or(|u| u.workflow_state != "registered") {
        return Err(Fallback::REGISTRATION_INCOMPLETE);
    }
    if shell.fake_student() {
        return super::reject_student_view_page(&req, &shell, &headers).await;
    }
    let short_name = shell.user.short_name().to_string();
    let page = Page {
        title: None,
        js_bundles: vec!["user_observees"],
        js_env_from_view: true,
        crumbs: vec![
            Crumb::link(short_name, "/profile"),
            Crumb::text(crate::i18n::t(l, "profile.crumbs.observees", "Observing", &[])),
        ],
        tabs: Some(nav::profile_tabs(&shell)),
        active_tab: Some("observees".into()),
        context_asset: Some(format!("user_{}", shell.user.id)),
        context_in_env: true,
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

/// `GET /profile/qr_mobile_login` (`profile#qr_mobile_login`).
pub async fn profile_qr_mobile_login(State(app): State<AppState>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve(app, req, move |call| async move {
        let Some(me) = call.ctx.user_id() else {
            return crate::routes::files::web_refuse(&call, wants_json, "non-api route unauthenticated");
        };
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
            // `reject_student_view_student`
            return crate::routes::modules::web_unauthorized(&call, wants_json);
        }
        // `instructure_misc_plugin_available? && @domain_root_account&.mobile_qr_login_is_enabled?`
        // Canvas OSS does not ship instructure_misc_plugin, so this returns `head :not_found`.
        let mut res = StatusCode::NOT_FOUND.into_response();
        res.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html"));
        apply_cache_buster(&mut res, xhr);
        Ok(res)
    })
    .await
}

/// `POST /profile/toggle_disable_inbox` (`profile#toggle_disable_inbox`).
pub async fn profile_toggle_disable_inbox(State(app): State<AppState>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve_json(app, req, move |call| async move {
        let Some(me) = call.ctx.user_id() else {
            return crate::routes::files::web_refuse(&call, wants_json, "non-api route unauthenticated");
        };
        let pool = call.ctx.app.db.default_pool();
        let Some(user) = db::find_user(pool, me).await? else {
            return Err(Fallback::NOT_FOUND);
        };
        if user.workflow_state != "registered" {
            return super::registration_incomplete(&call, wants_json, xhr);
        }
        let scope = GroupScope {
            users: vec![UserId(me)],
            ..GroupScope::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        if perm.ask(|p| p.fake_student(UserId(me))).await? {
            // `reject_student_view_student`
            return crate::routes::modules::web_unauthorized(&call, wants_json);
        }
        let disable_inbox = match call.params.value("user") {
            Some(crate::api::Param::Hash(user_hash)) => {
                user_hash.get("disable_inbox").is_some_and(param_to_bool)
            }
            None | Some(crate::api::Param::Null) => return Err(Fallback::nil_method("[]")),
            Some(crate::api::Param::Str(_) | crate::api::Param::List(_)) => {
                return Err(Fallback::raised(
                    "TypeError",
                    "no implicit conversion of Symbol into Integer".into(),
                ));
            }
            Some(other) => return Err(Fallback::no_method_on("[]", other)),
        };
        let email_cc_id = if disable_inbox {
            db::user_active_email_channel_id(pool, me).await?
        } else {
            None
        };
        let notif_ids: Vec<i64> = if email_cc_id.is_some() {
            db::list_all_notifications(pool)
                .await?
                .into_iter()
                .filter(|n| {
                    n.category.as_deref().is_some_and(|c| {
                        matches!(
                            c.to_ascii_lowercase().replace(' ', "_").as_str(),
                            "added_to_conversation" | "conversation_message"
                        )
                    })
                })
                .map(|n| n.id)
                .collect()
        } else {
            Vec::new()
        };
        let now = call.ctx.clock.now_naive();
        let mut prefs = decode_prefs_hash(user.preferences.as_deref())?;
        pref_hash_set(&mut prefs, "disable_inbox", Yaml::Bool(disable_inbox));
        let encoded = canvas_core::yaml::encode(&Yaml::Hash(prefs));
        db::update_user_preferences(pool, me, &encoded, now).await?;
        if let Some(cc_id) = email_cc_id {
            for nid in notif_ids {
                db::upsert_notification_policy(pool, cc_id, nid, "immediately", now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
        }
        let mut res = call.json(json!({}));
        apply_cache_buster(&mut res, xhr);
        super::profile_api::sync_fresh_session(&call, &mut res)
            .await
            .map_err(Fallback::after_write)?;
        Ok(res)
    })
    .await
}

/// `POST /users/toggle_hide_dashcard_color_overlays` (`users#toggle_hide_dashcard_color_overlays`).
pub async fn toggle_hide_dashcard_color_overlays(
    State(app): State<AppState>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve_json(app, req, move |call| async move {
        let Some(me) = call.ctx.user_id() else {
            return crate::routes::files::web_refuse(&call, wants_json, "non-api route unauthenticated");
        };
        let pool = call.ctx.app.db.default_pool();
        let Some(user) = db::find_user(pool, me).await? else {
            return Err(Fallback::NOT_FOUND);
        };
        let mut prefs = decode_prefs_hash(user.preferences.as_deref())?;
        let cur = yaml_truthy(pref_hash_get(&prefs, "hide_dashcard_color_overlays"));
        pref_hash_set(&mut prefs, "hide_dashcard_color_overlays", Yaml::Bool(!cur));
        let encoded = canvas_core::yaml::encode(&Yaml::Hash(prefs));
        db::update_user_preferences(pool, me, &encoded, call.ctx.clock.now_naive()).await?;
        let mut res = call.json(json!({}));
        apply_cache_buster(&mut res, xhr);
        super::profile_api::sync_fresh_session(&call, &mut res)
            .await
            .map_err(Fallback::after_write)?;
        Ok(res)
    })
    .await
}

/// `GET /search/bookmarks` (`users#bookmark_search`).
pub async fn bookmark_search(State(app): State<AppState>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve(app, req, move |call| async move {
        let Some(me) = call.ctx.user_id() else {
            return crate::routes::files::web_refuse(&call, wants_json, "non-api route unauthenticated");
        };
        let pool = call.ctx.app.db.default_pool();
        let service_type = call.params.get("service_type").unwrap_or("");
        if db::user_has_bookmark_service(pool, me, service_type).await? {
            return Err(Fallback("users#bookmark_search external service"));
        }
        let mut res = call.json(Value::Null);
        apply_cache_buster(&mut res, xhr);
        Ok(res)
    })
    .await
}

/// `GET /courses/:course_id/media_download` (`users#media_download`).
pub async fn course_media_download(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    extra_actions::media_download_for(app, "course_id", course_id, req).await
}

/// `GET /groups/:group_id/media_download` (`users#media_download`).
pub async fn group_media_download(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    extra_actions::media_download_for(app, "group_id", group_id, req).await
}

/// `GET /accounts/:account_id/media_download` (`users#media_download`).
pub async fn account_media_download(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    extra_actions::media_download_for(app, "account_id", account_id, req).await
}

/// `GET /users/new`, `/register` and `/register_from_website` (`users#new`).
pub async fn users_new(State(app): State<AppState>, req: Request) -> Response {
    users_new_inner(app, None, req).await
}

/// `GET /accounts/:account_id/users/new` (`users#new`).
pub async fn account_users_new(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    users_new_inner(app, Some(account_id), req).await
}

async fn users_new_inner(app: AppState, account_raw: Option<String>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    // `BROWSER_LIKE_ACCEPTS` without XHR reads as HTML
    let accept = req.headers().get(header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("");
    let wants_json = crate::routes::inbox::wants_json(&req)
        && (xhr || req.uri().path().ends_with(".json") || !crate::routes::files::browser_like_accept(accept));
    let (parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    api::serve(app, req, move |call| async move {
        let root_id = match &account_raw {
            Some(raw) => {
                // `require_self_registration`: `get_context`'s `api_find(Account.active, ...)`
                let Some(aid) = crate::api::find::account_id(&call.ctx, raw).await? else {
                    return Err(Fallback::not_found_at(ErrorAt::default()));
                };
                let pool = call.ctx.app.db.default_pool();
                let Some(acct) = canvas_db::accounts::find(pool, aid).await? else {
                    return Err(Fallback::NOT_FOUND);
                };
                match acct.root_account_id {
                    Some(r) if r % 10_000_000_000_000 != 0 => r,
                    _ => acct.id,
                }
            }
            None => call.ctx.domain_root_account.id,
        };
        let viewer = call.ctx.login.as_ref().and_then(|l| match l.source {
            crate::Source::Session => Some(l.user.id),
            _ => None,
        });
        let scope = GroupScope {
            users: viewer.into_iter().map(UserId).collect(),
            accounts: vec![AccountId(root_id)],
            ..GroupScope::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        let can_manage = perm
            .ask(|p| p.grants(p.account(AccountId(root_id)), viewer.map(UserId), "manage_user_logins"))
            .await?;
        let provider = db::canvas_auth_provider_self_registration(call.ctx.app.db.default_pool(), root_id).await?;
        let self_reg = if can_manage {
            true
        } else {
            let kind = match call.params.value("user") {
                None | Some(api::Param::Null | api::Param::Bool(false)) => None,
                Some(api::Param::Hash(h)) => h.get("initial_enrollment_type").and_then(api::Param::text),
                Some(api::Param::List(_) | api::Param::Str(_)) => {
                    return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()));
                }
                Some(other) => return Err(Fallback::no_method_on("[]", other)),
            };
            super::create::self_registration_allowed(&provider, kind)
        };
        if !self_reg {
            // `flash[:error]` first, in the root account's locale
            let locale = crate::api::locale::infer(&call.ctx, crate::api::locale::Context::Account(root_id)).await?;
            let msg = crate::i18n::t(&locale, "users.no_self_registration", "Self registration has not been enabled for this account", &[]);
            use crate::routes::auth::session_cookie::{flash_redirect, with_flash};
            if wants_json {
                let mut res = call.enc.render(StatusCode::FORBIDDEN, json!({}));
                res.headers_mut()
                    .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
                // `require_self_registration` halts the chain
                let mut res = with_flash(&call.ctx, res, "error", &msg);
                res.extensions_mut().insert(crate::session_sync::Filters::Halted);
                return Ok(res);
            }
            return flash_redirect(&call.ctx, &format!("{}/", call.origin), "error", &msg, false);
        }
        if viewer.is_some() {
            let mut res = crate::redirect::found(&format!("{}/", call.origin));
            apply_cache_buster(&mut res, xhr);
            super::profile_api::sync_fresh_session(&call, &mut res).await?;
            return Ok(res);
        }
        let domain_root = call.ctx.domain_root_account.id;
        let target = canvas_flags::Target::load(
            &perm.env,
            canvas_db::feature_flags::ContextRef::Account(domain_root),
        )
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
        if perm
            .env
            .feature_enabled(&target, "login_registration_ui_identity")
            .await?
        {
            let mut res = crate::redirect::found(&format!("{}/login/canvas/register", call.origin));
            apply_cache_buster(&mut res, xhr);
            return Ok(res);
        }
        if wants_json {
            return Err(Fallback::UNKNOWN_FORMAT);
        }
        let page = Req::from_parts(call.ctx, &parts);
        super::pages::registration_form(page, domain_root).await
    })
    .await
}
