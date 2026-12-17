//! Wave 16 fuc-tail ports for `users`:
//! - `POST /api/v1/users/:id/clear_cache` (`users#clear_cache`)
//! - `DELETE /api/v1/users/:id` (`users#destroy`)

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::users_destroy_rows as ddb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::json;

use super::{Outcome, Perm, require_user, unauthorized};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};

pub async fn clear_cache(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| clear_cache_action(call, id)).await
}

pub async fn destroy(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| destroy_action(call, id)).await
}

/// `api_find(User, params[:id])`, then
/// `authorized_action(@domain_root_account, @current_user, :manage_site_settings)`.
async fn find_and_authorize(call: &Call, raw: &str) -> Result<Result<i64, Response>, Fallback> {
    let me = match require_user(call).await? {
        Ok(u) => u,
        Err(res) => return Ok(Err(res)),
    };
    let target = super::api_find_user(&call.ctx, raw).await?;
    let pool = call.ctx.app.db.default_pool();
    if canvas_db::users_rows::find_user(pool, target).await?.is_none() {
        return Ok(Err(call.error(ApiError::NotFound)));
    }
    let root = call.ctx.domain_root_account.id;
    let scope = GroupScope { users: vec![UserId(me)], accounts: vec![AccountId(root)], ..Default::default() };
    let mut perm = Perm::load(call, &scope).await?;
    let ok = perm
        .ask(|p| p.grants(p.account(AccountId(root)), Some(UserId(me)), "manage_site_settings"))
        .await?;
    if !ok {
        return Ok(Err(unauthorized(call)));
    }
    Ok(Ok(target))
}

async fn clear_cache_action(call: Call, raw: String) -> Outcome {
    let target = match find_and_authorize(&call, &raw).await? {
        Ok(t) => t,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let fake = crate::auth::is_fake_student(pool, target).await?;
    let mut tx = pool.begin().await?;
    canvas_db::enrollments_store::touch_user(&mut tx, target, now).await?;
    let gained = canvas_db::courses_rows::sync_user_account_associations(&mut tx, target, fake, now).await?;
    tx.commit().await?;
    super::sync_new_roots(&call, target, gained).await?;
    Ok(call.json(json!({ "status": "ok" })))
}

/// User#delete_enrollments suspends per-section due-date updates. Group
/// audits can remove a membership, so reload the remaining groups afterwards.
async fn destroy_dependents(call: &Call, user: i64) -> Result<(), Fallback> {
    use crate::routes::enrollments::callbacks::{self, Event};
    use canvas_db::enrollments_store as store;

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let mut courses = std::collections::BTreeMap::new();
    let mut syncs = Vec::new();
    for (id, course_id) in ddb::active_enrollments(pool, user).await? {
        let course = store::course_by_id(pool, course_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let e = store::enrollment_in_course(pool, course_id, id).await?.ok_or(Fallback::NOT_FOUND)?;
        callbacks::transition_with_due_dates(pool, &course, &e, Event::Destroy, &zone, now, false).await?;
        courses.insert(course_id, course.root_account_id);
        if e.kind != "StudentViewEnrollment" {
            syncs.push(e);
        }
    }
    for (course, root) in courses {
        let ids = canvas_db::courses_rows::course_active_assignment_ids(pool, course).await?;
        canvas_db::modules_rows::recompute_slm_for_users(pool, course, root, &ids, &[user], now).await?;
    }
    super::merge::remove_remaining_memberships(pool, user, now).await?;
    for e in syncs {
        sync_microsoft_group(call, &e).await?;
    }
    Ok(())
}

async fn sync_microsoft_group(call: &Call, e: &canvas_db::enrollments_store::EnrollmentRow) -> Result<(), Fallback> {
    use canvas_db::groups_collab_store as groups;
    use canvas_jobs::ruby::{self, RubyValue};
    let pool = call.ctx.app.db.default_pool();
    let Some(group) = groups::find_microsoft_sync_group(pool, e.course_id, false).await? else {
        return Ok(());
    };
    let settings = groups::account_settings_yaml(pool, e.root_account_id).await?;
    if !canvas_policy::facts::Settings::parse(settings.as_deref()).truthy("microsoft_sync_enabled")
        || !crate::routes::lti::launches::account_flag_enabled(&call.ctx, e.root_account_id, "microsoft_group_enrollments_syncing").await?
    {
        return Ok(());
    }
    let now = call.ctx.clock.now_naive();
    let shard = canvas_db::default_shard_id(pool).await?;
    let global = canvas_db::shards::global_id(shard, group.id);
    let minutes = canvas_db::settings::get(pool, "microsoft_group_enrollments_partial_syncing_debounce_minutes")
        .await?.as_deref().unwrap_or("10").parse::<f64>().unwrap_or_default();
    let opts = ruby::RubyOptions {
        singleton: Some(format!("MicrosoftSync::Group:{global}:enqueue_future_partial_sync")),
        on_conflict: Some(canvas_jobs::queue::OnConflict::Overwrite),
        run_at: Some(now + chrono::Duration::milliseconds((minutes * 60000.0) as i64)),
        shard_id: ruby::shard_id_from_default(shard),
        ..Default::default()
    };
    let job = ruby::PerformableMethod {
        object: crate::routes::groups_collab::microsoft_sync_job(group.id, None),
        method: "run_later".into(),
        args: vec![RubyValue::Symbol("partial".into())],
        kwargs: vec![],
        sender: ruby::Sender::Other,
        fail_cb: None,
        permanent_fail_cb: None,
    };
    let mut tx = pool.begin().await?;
    if ddb::schedule_partial_sync(&mut tx, group.id, e).await? {
        ruby::enqueue(&mut tx, &ruby::RubyJob::PerformableMethod(job), &opts, now).await.map_err(Fallback::after_write)?;
    }
    tx.commit().await?;
    Ok(())
}

async fn destroy_action(call: Call, raw: String) -> Outcome {
    let target = match find_and_authorize(&call, &raw).await? {
        Ok(t) => t,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let scope = ddb::destroy_scope(pool, target).await?;
    let now = call.ctx.clock.now_naive();
    if scope.cascades {
        destroy_dependents(&call, target).await.map_err(Fallback::after_write)?;
    }
    let mut tx = pool.begin().await?;
    if scope.cascades {
        canvas_db::accounts_ext_rows::remove_user_links(&mut tx, target, now).await?;
    }
    for p in &scope.pseudonyms {
        let raw = crate::routes::auth::crypto::random_bytes::<15>();
        let token = base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, raw);
        canvas_db::accounts_ext_rows::delete_pseudonym_for_removal(&mut tx, p.0, &token, now).await?;
    }
    canvas_db::accounts_ext_rows::retire_user_channels(&mut tx, target, now).await?;
    ddb::delete_all_user_associations(&mut tx, target).await?;
    ddb::mark_user_deleted(&mut tx, target, now).await?;
    ddb::delete_gradebook_filters(&mut tx, target).await?;
    tx.commit().await?;

    if canvas_db::settings::get(pool, "pseudonym_auditor_killswitch").await?.as_deref() != Some("true") {
        let hostname = std::env::var("HOSTNAME").unwrap_or_else(|_| "rust".to_string());
        let pid = std::process::id().to_string();
        for p in &scope.pseudonyms {
            canvas_db::auth_rows::insert_pseudonym_audit(
                pool, p.0, p.1, 0, "deleted", &hostname, &pid, &crate::page::uuid_v4(), None, now,
            )
            .await?;
        }
    }
    for (au, root) in &scope.account_users {
        ddb::soft_delete_account_user_unattributed(pool, *au, target, *root, &crate::page::uuid_v4(), now).await?;
    }
    Ok(call.json(json!({ "deleted": true, "status": "ok" })))
}

/// `UsersController#oauth` checks the plugin and the root's service
/// settings before starting authorization. Only Drive has an OAuth flow.
pub async fn oauth(State(app): State<AppState>, req: Request) -> Response {
    use axum::response::IntoResponse;
    use crate::routes::auth::login_redirect;
    let xhr = crate::page::error_pages::is_xhr(req.headers());
    login_redirect::serve_user(app, req, move |r| async move {
        let name = match r.params.value("service") {
            Some(api::Param::Str(name)) => name.as_str(),
            Some(p) => return Err(Fallback::no_method_on("to_sym", p)),
            None => return Err(Fallback::nil_method("to_sym")),
        };
        if super::profile_settings::service_available(&r.ctx, name).await? {
            if name == "google_drive" {
                return drive_start(&r, xhr).await;
            }
            // No template or explicit response for the other services.
            if !xhr && r.html_format {
                return Err(Fallback::UNKNOWN_FORMAT);
            }
            let mut res = axum::http::StatusCode::NO_CONTENT.into_response();
            super::profile_api::sync_fresh_session_ctx(&r.ctx, &mut res).await?;
            return Ok(login_redirect::cache_buster(xhr, res));
        }
        let me = r.ctx.login.as_ref().map(|l| l.user.id).expect("serve_user requires a login");
        let locale = crate::api::locale::infer(&r.ctx, crate::api::locale::Context::Account(r.ctx.domain_root_account.id)).await?;
        let msg = crate::i18n::t(&locale, "users.service_not_enabled", "That service has not been enabled", &[]);
        let res = crate::redirect::found(&format!("{}/about/{me}", r.base_url()));
        let res = crate::routes::auth::session_cookie::with_flash(&r.ctx, res, "error", &msg);
        Ok(login_redirect::cache_buster(xhr, res))
    }).await
}

/// `GET /oauth_success` (`users#oauth_success`, skips `require_user`).
pub async fn oauth_success(State(app): State<AppState>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let host_hdr = req
        .headers()
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let https = req
        .headers()
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        == Some("https");
    let raw_query = req.uri().query().map(str::to_string);
    let (parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    api::serve(app, req, move |call| async move {
        let pool = call.ctx.app.db.default_pool();
        let me = call.ctx.user_id();
        let default_port = if https { ":443" } else { ":80" };
        let req_host = host_hdr.strip_suffix(default_port).unwrap_or(&host_hdr);
        let fallback_url = match me {
            Some(uid) => format!("{}/about/{uid}", call.origin),
            None => format!("{}/", call.origin),
        };
        let oauth_request = if let Some(tok) = call.params.get("oauth_token") {
            canvas_db::users_rows::find_oauth_request(pool, tok, call.params.get("service")).await?
        } else if call.params.get("code").is_some()
            && call.params.get("state").is_some()
            && call.params.get("service") == Some("google_drive")
        {
            return drive_callback(&call, &parts, xhr, &fallback_url).await;
        } else {
            None
        };

        let locale = super::profile_api::effective_locale(&call).await?;
        let res = match oauth_request {
            Some(ref r)
                if r.original_host_with_port.as_deref() == Some(req_host) && r.user_id == me =>
            {
                let target = r
                    .return_url
                    .as_deref()
                    .and_then(|u| crate::routes::auth::session_cookie::clean_return_to(u, &call.origin))
                    .unwrap_or(fallback_url);
                let mut res = crate::redirect::found(&target);
                // logged-in fresh session (e.g. X-Canvas-Test-Pseudonym) writes user_id
                if call.ctx.session_cookie.is_none()
                    && let Some(l) = &call.ctx.login
                    && matches!(l.source, crate::auth::Source::Session)
                {
                    let base = crate::session_sync::global_base(pool).await?;
                    let gid = base + l.real.as_ref().map_or(l.user.id, |r| r.user.id);
                    let mut sess = crate::routes::auth::session_cookie::SessionHash::from_ctx(&call.ctx);
                    sess.set_i64("user_id", gid);
                    res.headers_mut().append(
                        axum::http::header::SET_COOKIE,
                        sess.to_set_cookie(&call.ctx.app.cookie_key, call.ctx.clock.now().timestamp()),
                    );
                }
                res
            }
            Some(ref r) if r.original_host_with_port.as_deref() != Some(req_host) => {
                let target_host = r.original_host_with_port.as_deref().unwrap_or(req_host);
                let scheme = if https { "https" } else { "http" };
                let loc = match raw_query.as_deref().filter(|q| !q.is_empty()) {
                    Some(q) => format!("{scheme}://{target_host}/oauth_success?{q}"),
                    None => format!("{scheme}://{target_host}/oauth_success"),
                };
                let res = crate::redirect::found(&loc);
                if call.ctx.session_cookie.is_none() && call.ctx.login.is_none() {
                    if let Some(rc) = &call.ctx.request_context {
                        rc.forget_session_id();
                    }
                }
                res
            }
            _ => {
                let msg = crate::i18n::t(
                    &locale,
                    "users.oauth_fail",
                    "OAuth Request failed. Couldn't find valid request",
                    &[],
                );
                let res = crate::redirect::found(&fallback_url);
                crate::routes::auth::session_cookie::with_flash(&call.ctx, res, "error", &msg)
            }
        };
        Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res))
    })
    .await
}

use crate::routes::auth::session_cookie::{SessionHash, clean_return_to};

struct DriveClient {
    id: String,
    secret: Option<String>,
    redirect: String,
}

impl DriveClient {
    async fn load(ctx: &crate::ctx::Ctx) -> Result<Self, Fallback> {
        let plugin = canvas_db::google_drive_rows::google_drive_plugin(ctx.app.db.default_pool()).await?;
        let settings = canvas_policy::facts::Settings::parse(plugin.as_ref().and_then(|(s, _)| s.as_deref()));
        let secret = settings.str("client_secret_enc").zip(settings.str("client_secret_salt")).and_then(|(enc, salt)| {
            canvas_core::security::decrypt_password(enc, salt, "instructure_plugin_setting", &ctx.app.encryption_keys)
        });
        Ok(Self {
            id: settings.str("client_id").unwrap_or_default().into(),
            secret,
            redirect: settings.str("redirect_uri").unwrap_or_default().into(),
        })
    }
}

fn drive_redirect(ctx: &crate::ctx::Ctx, mut session: SessionHash, url: &str, xhr: bool) -> Response {
    let mut res = crate::redirect::found(url);
    res.headers_mut().append(axum::http::header::SET_COOKIE,
        session.to_set_cookie(&ctx.app.cookie_key, ctx.clock.now().timestamp()));
    res.extensions_mut().insert(crate::page::FlashSwept);
    crate::routes::auth::login_redirect::cache_buster(xhr, res)
}

async fn drive_start(req: &crate::page::Req, xhr: bool) -> Outcome {
    let client = DriveClient::load(&req.ctx).await?;
    if client.id.is_empty() {
        return Err(Fallback::raised("ArgumentError", "Missing required client identifier.".into()));
    }
    let user = req.ctx.user_id().ok_or(Fallback::LOGIN_REQUIRED)?;
    let default = format!("{}/about/{user}", req.base_url());
    let nonce = crate::routes::auth::crypto::random_hex(16);
    let mut session = SessionHash::from_ctx(&req.ctx);
    session.set_str("oauth_gdrive_nonce", &nonce);
    session.flash_keep();
    let claims = json!({
        "redirect_uri": format!("{}/oauth_success?service=google_drive", req.base_url()),
        "return_to_url": req.params.get("return_to").unwrap_or(&default),
        "nonce": nonce,
    });
    let state = crate::routes::lti::crypto::sign_jwt_hs256(&claims, crate::security_yml::jwt_encryption_key()?);
    let escape = |s: &str| api::params::cgi_escape(s).replace('+', "%20").replace("%3A", ":").replace("%2F", "/");
    let url = format!(concat!(
        "https://accounts.google.com/o/oauth2/auth?access_type=offline&approval_prompt=force&client_id={}",
        "&redirect_uri={}&response_type=code&scope=https://www.googleapis.com/auth/drive.appdata",
        "%20https://www.googleapis.com/auth/drive.file&state={}"
    ), escape(&client.id), escape(&client.redirect), state);
    Ok(drive_redirect(&req.ctx, session, &url, xhr))
}

async fn drive_callback(
    call: &Call, parts: &axum::http::request::Parts, xhr: bool, fallback: &str,
) -> Outcome {
    let ctx = &call.ctx;
    let locale = super::profile_api::effective_locale(call).await?;
    let client = DriveClient::load(ctx).await?;
    let mut form = vec![
        ("grant_type", "authorization_code"), ("code", call.params.get("code").unwrap_or_default()),
        ("redirect_uri", client.redirect.as_str()), ("client_id", client.id.as_str()),
    ];
    if let Some(secret) = client.secret.as_deref() {
        form.push(("client_secret", secret));
    }
    let token_url = "https://oauth2.googleapis.com/token";
    let tokens = crate::canvas_http::faraday_post_form(token_url, &form).await.map_err(|error| {
        let (class, msg) = crate::canvas_http::ruby_error(&error, token_url);
        Fallback::raised(class, msg)
    })?;
    let failure = |msg: &str| crate::routes::auth::login_redirect::cache_buster(xhr,
        crate::routes::auth::session_cookie::with_flash(ctx, crate::redirect::found(fallback), "error", msg));
    if !(200..300).contains(&tokens.status) {
        return Ok(failure(&crate::i18n::t(&locale, "users.google_drive_authorization_failure",
            "Google Drive failed authorization for current user!", &[])));
    }
    let tokens = api::json::ruby_parse(&tokens.body).map_err(api::raised::before_write)?;
    let access = tokens["access_token"].as_str().unwrap_or_default();
    let refresh = tokens["refresh_token"].as_str();
    let about_url = "https://www.googleapis.com/drive/v3/about?fields=user";
    let auth = format!("Bearer {access}");
    let about = crate::canvas_http::service_request("GET", about_url, &[("Authorization", &auth)], &[]).await
        .map_err(|error| {
            let (class, msg) = crate::canvas_http::ruby_error(&error, about_url);
            Fallback::raised(class, msg)
        })?;
    let info = api::json::ruby_parse(&about.body).map_err(api::raised::before_write)?;
    if !(200..300).contains(&about.status) {
        return Ok(failure(info["error"]["message"].as_str().unwrap_or("Google Drive error")));
    }
    let mut session = SessionHash::from_ctx(ctx);
    let state = call.params.get("state").unwrap_or_default();
    let Ok(claims) = crate::routes::lti::crypto::decode_canvas_jwt(state, ctx.clock.now(), false) else {
        // CanvasSecurity::InvalidToken invokes rescue_action_in_public,
        // which renders shared/errors/500_message with status 401.
        let mut req = crate::page::Req::from_parts(ctx.clone(), parts);
        return crate::page::error_pages::render_unreported(
            &mut req, None, &parts.headers, Default::default(), axum::http::StatusCode::UNAUTHORIZED,
        ).await.map_err(Fallback::after_write);
    };
    let nonce = claims.get("nonce").and_then(|n| n.as_str());
    if nonce.is_none() || nonce != session.get_str("oauth_gdrive_nonce").as_deref() {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
            no_context: true, ..Default::default()
        }));
    }
    session.delete("oauth_gdrive_nonce");
    if let Some(login) = &ctx.login {
        use canvas_db::users_rows::{ServiceRegistration, register_service};
        let service = ServiceRegistration {
            service: "google_drive", domain: "drive.google.com", protocol: "oauth", kind: "DocumentService",
            external_id: info["user"]["permissionId"].as_str().unwrap_or_default(),
            name: info["user"]["emailAddress"].as_str().unwrap_or_default(),
            token: refresh, secret: Some(access), password: None,
        };
        let user = login.real.as_ref().map_or(login.user.id, |real| real.user.id);
        register_service(ctx.app.db.default_pool(), user, service, ctx.clock.now_naive())
            .await.map_err(Fallback::after_write)?;
    } else {
        session.set_str("oauth_gdrive_access_token", access);
        if let Some(refresh) = refresh { session.set_str("oauth_gdrive_refresh_token", refresh); }
    }
    session.flash_keep_set("notice", &crate::i18n::t(&locale, "users.google_drive_added",
        "Google Drive account successfully added!", &[]));
    let target = claims.get("return_to_url").and_then(|u| u.as_str()).and_then(|url| clean_return_to(url, &call.origin));
    Ok(drive_redirect(ctx, session, target.as_deref().unwrap_or(fallback), xhr))
}
