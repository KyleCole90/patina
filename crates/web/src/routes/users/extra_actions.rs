//! Additional `users` and `profile` actions:
//! - `POST /api/v1/accounts/{account_id}/users` (`users#create` — 19 reqs)
//! - `POST /users` (`users#create` — 9 reqs)
//! - `POST /accounts/{account_id}/users` (`users#create` — 2 reqs)
//! - `POST /api/v1/accounts/{account_id}/self_registration` (`users#create_self_registered_user` — 6 reqs)
//! - `GET`/`POST /users/{user_id}/masquerade` (`users#masquerade` — 16 reqs)
//! - `GET /profile` & `GET /about/{id}` (`profile#show` — 13 reqs)
//! - `PUT /api/v1/users/{id}/merge_into/{destination_user_id}` (`users#merge_into` — 4 reqs)
//! - `PUT /api/v1/users/{id}/merge_into/accounts/{destination_account_id}/users/{destination_user_id}` (`users#merge_into` — 1 req)
//! - `POST /api/v1/users/{id}/split` (`users#split` — 3 reqs)
//! - `GET /users/{user_id}/teacher_activity/course/{course_id}` (`users#teacher_activity` — 4 reqs)
//! - `POST /courses/{course_id}/invite_users` (`users#invite_users` — 1 req)
//! - `GET /users/{user_id}/media_download` (`users#media_download` — 1 req)

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_core::yaml::{self, Value as YamlVal};
use canvas_db::users_rows as db;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::json;

use super::{Outcome, Perm, require_user, unauthorized};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::routes::auth::session_cookie::{SessionHash, SessionVal, clean_return_to};

// ============================================================================
// Route entrypoints
// ============================================================================

pub async fn api_account_users_create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    let peer = crate::remote_ip::peer(&req);
    api::serve_json(app, req, move |call| {
        super::create::create(call, headers, super::create::Target { peer, account_raw: Some(account_id), is_api: true })
    })
    .await
}

pub async fn api_self_registration_create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    mut req: Request,
) -> Response {
    let headers = req.headers().clone();
    let peer = crate::remote_ip::peer(&req);
    // `create_self_registered_user` is `create_user` with `load_user`
    // skipped, so the caller always registers as nobody, and neither the
    // `_csrf_token` cookie nor the user headers are set
    req.extensions_mut().remove::<crate::session_sync::UserIdSlot>();
    api::serve_json(app, req, move |mut call| {
        call.ctx.login = None;
        super::create::create(call, headers, super::create::Target { peer, account_raw: Some(account_id), is_api: true })
    })
    .await
}

pub async fn web_users_create(State(app): State<AppState>, req: Request) -> Response {
    let headers = req.headers().clone();
    let peer = crate::remote_ip::peer(&req);
    api::serve_json(app, req, move |call| {
        super::create::create(call, headers, super::create::Target { peer, account_raw: None, is_api: false })
    })
    .await
}

pub async fn web_account_users_create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    let peer = crate::remote_ip::peer(&req);
    api::serve_json(app, req, move |call| {
        super::create::create(call, headers, super::create::Target { peer, account_raw: Some(account_id), is_api: false })
    })
    .await
}

const ACT_AS_MODAL_HTML: &str = r#"<div id="application"></div><div id="act_as_modal"></div>"#;

pub async fn masquerade_get(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    if !prefers_json(&headers) {
        return crate::page::serve(app, req, move |r| masquerade_page(r, user_id, headers)).await;
    }
    let fullpath = req.uri().path_and_query().map(|p| p.as_str().to_string()).unwrap_or_default();
    api::serve(app, req, move |call| async move {
        match masquerade_action(&call, user_id, false, &fullpath, &headers).await? {
            MasqueradeOutcome::Response(res) => Ok(res),
            MasqueradeOutcome::RenderPage(_) => {
                let mut res = Response::new(axum::body::Body::from(ACT_AS_MODAL_HTML));
                res.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("text/html; charset=utf-8"),
                );
                Ok(res)
            }
            MasqueradeOutcome::HtmlNotFound => Ok(call.error(ApiError::NotFound)),
            MasqueradeOutcome::HtmlUnauthorized | MasqueradeOutcome::HtmlStudentView => Ok(unauthorized(&call)),
        }
    })
    .await
}

async fn render_masquerade_not_found(req: &crate::page::Req, shell: &crate::page::Shell) -> Outcome {
    let mut p = crate::page::Page {
        title: Some("Page Not Found".into()),
        js_bundles: vec!["not_found_index"],
        css_bundles: vec!["not_found_index"],
        content: "<div>\n  <div id=\"not_found_root\"></div>\n\n<div class=\"ic-Error-page\">\n  <h1>Page Not Found</h1>\n</div>\n</div>".into(),
        ..Default::default()
    };
    p.env.insert("SENTRY_BOOT_MESSAGE".into(), json!("Invalid authenticity token on post"));
    let mut res = crate::page::render(req, shell, p).await?;
    *res.status_mut() = StatusCode::NOT_FOUND;
    let h = res.headers_mut();
    h.insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.remove(header::PRAGMA);
    Ok(res)
}

/// `users#masquerade` GET: `render html: ..., layout: "layouts/bare"` with
/// `act_as_user_data` for the act-as modal.
async fn masquerade_page(r: crate::page::Req, user_id: String, headers: HeaderMap) -> Outcome {
    let crate::page::Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format } = r;
    let call = Call { ctx, params, enc: api::Encoding::from_headers(&headers), origin: format!("{scheme}://{host}") };
    let outcome = masquerade_action(&call, user_id, false, &fullpath, &headers).await?;
    let Call { mut ctx, params, .. } = call;
    ctx.localized = true;
    let req = crate::page::Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format };
    let target_id = match outcome {
        MasqueradeOutcome::Response(res) => return Ok(res),
        MasqueradeOutcome::HtmlNotFound => {
            let shell = crate::page::Shell::load(&req).await?;
            return render_masquerade_not_found(&req, &shell).await;
        }
        MasqueradeOutcome::HtmlUnauthorized => {
            let shell = crate::page::Shell::load(&req).await?;
            return crate::routes::groups_collab::pages::render_unauthorized_no_context(&req, &shell, &headers).await;
        }
        MasqueradeOutcome::HtmlStudentView => {
            let shell = crate::page::Shell::load(&req).await?;
            return super::reject_student_view_page(&req, &shell, &headers).await;
        }
        MasqueradeOutcome::RenderPage(id) => id,
    };
    let shell = crate::page::Shell::load(&req).await?;
    let l = shell.locale.as_str();
    let pool = req.ctx.app.db.default_pool();
    let Some(user) = canvas_db::users::profile(pool, target_id).await? else {
        return render_masquerade_not_found(&req, &shell).await;
    };
    let sortable_name = canvas_db::auth_rows::user_sortable_name(pool, target_id)
        .await?
        .flatten()
        .unwrap_or_else(|| super::profile_api::sortable_name_of(user.name.as_deref()));
    let email = canvas_db::users::email(pool, target_id).await?;
    let rows = canvas_db::auth_rows::active_pseudonyms_by_position(pool, target_id).await?;
    let pseudonyms: Vec<serde_json::Value> = rows
        .into_iter()
        .map(|(_, login_id, sis_id, integration_id)| json!({ "login_id": login_id, "sis_id": sis_id, "integration_id": integration_id }))
        .collect();
    let pronouns = user
        .pronouns
        .as_deref()
        .filter(|_| shell.root_settings.truthy("can_add_pronouns"))
        .map(|p| crate::i18n::pronouns(l, p));
    let mut env = serde_json::Map::new();
    env.insert(
        "act_as_user_data".into(),
        json!({ "user": {
            "name": user.name,
            "pronouns": pronouns,
            "short_name": user.short_name(),
            "id": user.id,
            "avatar_image_url": user.avatar_image_url,
            "sortable_name": sortable_name,
            "email": email,
            "pseudonyms": pseudonyms,
        } }),
    );
    let page = crate::page::Page {
        title: Some(crate::i18n::t_inferred(l, "Act as %{user_name}", &[("user_name", user.short_name())])),
        css_bundles: vec!["act_as_modal"],
        env,
        content: ACT_AS_MODAL_HTML.into(),
        bare: true,
        ..Default::default()
    };
    crate::page::render(&req, &shell, page).await
}

pub async fn masquerade_post(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    let h = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
    let host = h("host").unwrap_or_else(|| "localhost".into());
    let scheme = h("x-forwarded-proto").unwrap_or_else(|| "http".into());
    let path = req.uri().path().to_string();
    let fullpath = req.uri().path_and_query().map(|p| p.as_str().to_string()).unwrap_or_default();
    let accept_language = h("accept-language");
    let user_agent = h("user-agent");
    let test_host = h("x-canvas-test-host").filter(|_| app.test_mode);
    let cdn_host = h("x-canvas-test-cdn-host").filter(|_| app.test_mode);
    api::serve_json(app, req, move |call| async move {
        let outcome = masquerade_action(&call, user_id, true, "", &headers).await?;
        let Call { ctx, params, .. } = call;
        let page_req = crate::page::Req {
            ctx,
            params,
            host,
            scheme,
            path,
            fullpath,
            accept_language,
            user_agent,
            test_host,
            cdn_host,
            html_format: !prefers_json(&headers),
        };
        match outcome {
            MasqueradeOutcome::Response(res) => Ok(res),
            MasqueradeOutcome::HtmlNotFound => {
                let shell = crate::page::Shell::load(&page_req).await?;
                render_masquerade_not_found(&page_req, &shell).await
            }
            MasqueradeOutcome::HtmlUnauthorized => {
                let shell = crate::page::Shell::load(&page_req).await?;
                crate::routes::groups_collab::pages::render_unauthorized_no_context(&page_req, &shell, &headers).await
            }
            MasqueradeOutcome::HtmlStudentView => {
                let shell = crate::page::Shell::load(&page_req).await?;
                super::reject_student_view_page(&page_req, &shell, &headers).await
            }
            MasqueradeOutcome::RenderPage(_) => unreachable!("POST always redirects"),
        }
    })
    .await
}

pub async fn merge_into(
    State(app): State<AppState>,
    Path((id, dest_user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    api::serve_json(app, req, move |call| {
        merge_into_action(call, parts, id, None, dest_user_id)
    })
    .await
}

pub async fn merge_into_account(
    State(app): State<AppState>,
    Path((id, dest_account_id, dest_user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    api::serve_json(app, req, move |call| {
        merge_into_action(call, parts, id, Some(dest_account_id), dest_user_id)
    })
    .await
}

pub async fn split_user(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| split_user_action(call, id)).await
}

pub async fn invite_users(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| invite_users_action(call, course_id, xhr)).await
}

/// `MediaSourceFetcher.new(CanvasKaltura::ClientV3.new)` runs first: with no
/// Kaltura plugin settings, `ClientV3#initialize` raises `NoMethodError` on
/// the nil config, so Rails writes an `ErrorReport` and renders its 500.
pub async fn media_download(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    media_download_for(app, "user_id", user_id, req).await
}

pub(super) async fn media_download_for(
    app: AppState,
    param_name: &'static str,
    param_val: String,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let xhr = crate::page::error_pages::is_xhr(&parts.headers);
    let facts = crate::rescue::RequestFacts::new(&parts);
    crate::page::serve(app, Request::from_parts(parts, body), move |r| async move {
        use crate::routes::files::{kaltura, kaltura_config};
        use axum::response::IntoResponse;

        // The action never calls get_context, even on the course route.
        r.ctx.skip_context_enrollment();
        let finish = |res| {
            if r.ctx.login.is_none() && r.ctx.session_cookie.is_none()
                && let Some(rc) = &r.ctx.request_context
            {
                rc.forget_session_id();
            }
            crate::routes::auth::login_redirect::cache_buster(xhr, res)
        };
        // ClientV3.new runs before MediaSourceFetcher validates its options.
        let mut raised = crate::rescue::Raised {
            class: "NoMethodError",
            message: "undefined method '[]' for nil",
        };
        if let Some(cfg) = kaltura_config(r.ctx.app.db.default_pool()).await? {
            let mut client = kaltura::Client::new(&r.ctx, &cfg)?;
            let media_type = r.params.get("media_type");
            let extension = r.params.get("type").or_else(|| {
                if media_type.is_some() {
                    None
                } else if r.path.ends_with(".mp4") {
                    Some("mp4")
                } else {
                    r.params.get("format")
                }
            });
            if extension.is_some() && media_type.is_some() {
                raised = crate::rescue::Raised {
                    class: "ArgumentError",
                    message: "file_extension and media_type should not both be present. file_extension is only here to support legacy behavior.",
                };
            } else {
                let sources = client.media_sources(r.params.get("entryId")).await?;
                if sources.is_empty() {
                    let locale = api::locale::infer(&r.ctx, api::locale::Context::None).await?;
                    let text = crate::i18n::t(&locale, "users.could_not_find_url", "Could not find download URL", &[]);
                    return Ok(finish((StatusCode::NOT_FOUND, text).into_response()));
                }
                let find = |ext| sources.iter().find(|s| kaltura::get(s, "fileExt") == ext);
                let source = match media_type {
                    Some("video") => find(Some("mp4")),
                    Some("audio") => find(Some("mp3")).or_else(|| find(Some("mp4"))),
                    _ => find(extension),
                };
                // An unmatched extension raises on source[:url], just like
                // constructing the client with a nil configuration.
                if let Some(url) = source.and_then(|s| kaltura::get(s, "url")) {
                    if r.params.get("redirect") == Some("1") {
                        return Ok(finish(crate::redirect::found(url)));
                    }
                    return Ok(finish(api::json::Encoding::default().render(StatusCode::OK, json!({"url": url}))));
                }
            }
        }
        let shell = match r.ctx.login {
            Some(_) => crate::page::Shell::load(&r).await?,
            None => crate::page::Shell::load_anonymous(&r).await?,
        };
        let act = crate::rescue::Action {
            controller: "users",
            action: "media_download",
            path_params: &[(param_name, &param_val)],
            format_json: false,
            context: None,
        };
        crate::rescue::server_error(&r, &shell, &facts, &act, &raised, crate::page::Page::default()).await
    })
    .await
}

// ============================================================================
// GET / POST /users/:user_id/masquerade (`users#masquerade`)
// ============================================================================

fn prefers_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("application/json") && !a.contains("text/html"))
}

enum MasqueradeOutcome {
    Response(Response),
    RenderPage(i64),
    HtmlNotFound,
    HtmlUnauthorized,
    /// `reject_student_view_student`'s 401 page
    HtmlStudentView,
}

async fn masquerade_action(
    call: &Call,
    user_id_raw: String,
    is_post: bool,
    get_fullpath: &str,
    headers: &HeaderMap,
) -> Result<MasqueradeOutcome, Fallback> {
    let Some(login) = &call.ctx.login else {
        return Err(Fallback::LOGIN_REQUIRED);
    };
    if login.pseudonym.is_none()
        && login
            .real
            .as_ref()
            .and_then(|r| r.pseudonym.as_ref())
            .is_none()
    {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let pool = call.ctx.app.db.default_pool();

    let me = login.user.id;
    let accept_json = prefers_json(headers);

    // `before_action :reject_student_view_student`
    let (me_prefs, me_has_sv) = canvas_db::chrome_counts::fake_student_facts(pool, me).await?;
    if me_has_sv && Settings::parse(me_prefs.as_deref()).truthy("fake_student") {
        return Ok(if accept_json {
            MasqueradeOutcome::Response(unauthorized(call))
        } else {
            MasqueradeOutcome::HtmlStudentView
        });
    }

    // `before_action :require_password_session`
    let now_ts = call.ctx.clock.now().timestamp();
    let mut sh = Some(SessionHash::from_headers(&call.ctx.app.cookie_key, headers, now_ts));
    if let Some(ref s) = sh
        && matches!(
            s.get("used_remember_me_token"),
            Some(v) if !matches!(v, SessionVal::Nil | SessionVal::Bool(false))
        )
    {
        let locale = super::profile_api::effective_locale(call).await?;
        // `store_location`: a GET's fullpath, else the `Referer`
        let uri = if is_post {
            headers.get(header::REFERER).and_then(|v| v.to_str().ok())
        } else {
            Some(get_fullpath)
        };
        let res = super::password_session_redirect_call(call, headers, uri, &locale)?;
        return Ok(MasqueradeOutcome::Response(res));
    }

    let target_id = super::api_find_user(&call.ctx, &user_id_raw).await?;
    if db::find_user(pool, target_id).await?.is_none() {
        return Ok(if accept_json {
            MasqueradeOutcome::Response(call.error(ApiError::NotFound))
        } else {
            MasqueradeOutcome::HtmlNotFound
        });
    }

    // `@user.can_masquerade?(@real_current_user || @current_user, @domain_root_account)`
    let masquerader_id = login.real.as_ref().map(|r| r.user.id).unwrap_or(me);
    let allowed = crate::auth::can_masquerade(&call.ctx, target_id, masquerader_id).await?;

    if !allowed {
        return Ok(if accept_json {
            MasqueradeOutcome::Response(unauthorized(call))
        } else {
            MasqueradeOutcome::HtmlUnauthorized
        });
    }

    let stop_acting = call.params.get("stop_acting_as_user") == Some("true");
    if is_post || stop_acting {
        let key = &call.ctx.app.cookie_key;
        let sh = sh.get_or_insert_with(|| SessionHash::from_headers(key, headers, now_ts));
        if login.real.as_ref().is_some_and(|r| r.user.id == target_id) {
            sh.delete("become_user_id");
            sh.delete("enrollment_uuid");
        } else {
            sh.set_str("become_user_id", &user_id_raw);
        }
        let return_url = sh.delete("masquerade_return_to").and_then(|v| v.as_str());
        let referer = headers.get(header::REFERER).and_then(|v| v.to_str().ok());
        let masquerade_needle = format!("/users/{target_id}/masquerade");
        let referer_is_masquerade = referer.is_some_and(|r| r.contains(&masquerade_needle));
        let dashboard_url = format!("{}/", call.origin);
        let fallback_url = if referer_is_masquerade {
            dashboard_url.as_str()
        } else {
            referer.unwrap_or(dashboard_url.as_str())
        };
        let dest = return_url
            .as_deref()
            .and_then(|u| clean_return_to(u, &call.origin))
            .or_else(|| clean_return_to(fallback_url, &call.origin))
            .unwrap_or(dashboard_url);
        let mut res = crate::redirect::found(&dest);
        let set_cookie = sh.to_set_cookie(key, now_ts);
        res.headers_mut().append(header::SET_COOKIE, set_cookie);
        Ok(MasqueradeOutcome::Response(res))
    } else {
        Ok(MasqueradeOutcome::RenderPage(target_id))
    }
}

// ============================================================================
// PUT /api/v1/users/:id/merge_into/... (`users#merge_into`)
// ============================================================================

async fn merge_into_action(
    call: Call,
    parts: axum::http::request::Parts,
    raw_id: String,
    dest_account_raw: Option<String>,
    dest_user_raw: String,
) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let Some(src_id) = merge_user_param(pool, &raw_id, me, domain_root).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if db::find_user(pool, src_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let scope = GroupScope {
        users: vec![UserId(me), UserId(src_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_merge_src = perm
        .ask(|p| p.grants(&p.facts.users[&UserId(src_id)], Some(UserId(me)), "merge"))
        .await?;
    if !can_merge_src {
        let locale = super::profile_api::effective_locale(&call).await?;
        return crate::api::locale::localized(unauthorized(&call), Some(&locale)).await;
    }
    // `Account.find_by_domain` matches only HostUrl.default_host in Canvas.
    let dest_account = match dest_account_raw.as_deref() {
        None => domain_root,
        Some(raw) if crate::routes::modules::default_host(&call.ctx).as_deref() == Some(raw) => {
            canvas_db::accounts::special(pool, "default").await?.ok_or(Fallback::NOT_FOUND)?.id
        }
        Some(raw) => {
            let Some(id) = crate::api::find::find_id(raw)? else {
                return Ok(call.error(ApiError::NotFound));
            };
            match canvas_db::accounts_rows::find_account(pool, id).await? {
                Some(a) => a.id,
                None => return Ok(call.error(ApiError::NotFound)),
            }
        }
    };
    let dest_root = canvas_db::accounts_rows::find_account(pool, dest_account)
        .await?
        .map(|a| a.resolved_root_account_id())
        .ok_or(Fallback::NOT_FOUND)?;
    let Some(dst_id) = merge_user_param(pool, &dest_user_raw, me, dest_root).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if db::find_user(pool, dst_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let scope2 = GroupScope {
        users: vec![UserId(me), UserId(dst_id)],
        ..GroupScope::default()
    };
    let mut perm2 = Perm::load(&call, &scope2).await?;
    let can_merge_dst = perm2
        .ask(|p| p.grants(&p.facts.users[&UserId(dst_id)], Some(UserId(me)), "merge"))
        .await?;
    if !can_merge_dst {
        let locale = super::profile_api::effective_locale(&call).await?;
        return crate::api::locale::localized(unauthorized(&call), Some(&locale)).await;
    }
    Ok(call.json(super::merge::merge(&call, &parts, me, src_id, dst_id, dest_account).await?))
}

/// `api_find(User, id, account:)` for an id, `self`, `sis_user_id:`, `sis_login_id:`, `uuid:`, `hex:`.
async fn merge_user_param(pool: &canvas_db::PgPool, raw: &str, me: i64, root_id: i64) -> Result<Option<i64>, Fallback> {
    Ok(crate::api::find::user_id(pool, root_id, Some(me), raw).await?)
}

// ============================================================================
// POST /api/v1/users/:id/split (`users#split`)
// ============================================================================

async fn split_user_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let uid = super::api_find_user(&call.ctx, &raw_id).await?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_user(pool, uid).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let now = call.ctx.clock.now_naive();
    if !db::user_has_splitable_merge_data(pool, uid, now).await? {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Nothing to split off of this user" }),
        )));
    }
    let scope = GroupScope {
        users: vec![UserId(me), UserId(uid)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_merge = perm
        .ask(|p| p.grants(&p.facts.users[&UserId(uid)], Some(UserId(me)), "merge"))
        .await?;
    if !can_merge {
        return Ok(unauthorized(&call));
    }
    Ok(call.json(super::merge::split(&call, uid).await?))
}

// ============================================================================
// GET /users/:user_id/teacher_activity/course/:course_id (`users#teacher_activity`)
// ============================================================================


// ============================================================================
// POST /courses/:course_id/invite_users (`users#invite_users`)
// ============================================================================

async fn invite_users_action(call: Call, raw_course: String, xhr: bool) -> Outcome {
    let me = super::require_web_json_user(&call).await?;
    let cid = super::api_find_course(&call.ctx, &raw_course).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some((acct_id, root_id)) = db::course_root_account_id(pool, cid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(cid)],
        accounts: vec![AccountId(acct_id), AccountId(root_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let (course_ok, can_manage_logins) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(cid)];
            let ok = p.grants(c, Some(UserId(me)), "manage_students")
                || p.grants(c, Some(UserId(me)), "allow_course_admin_actions");
            let logins = p.grants(p.account(AccountId(root_id)), Some(UserId(me)), "manage_user_logins");
            (ok, logins)
        })
        .await?;
    if !course_ok {
        let mut res = unauthorized(&call);
        super::profile_api::sync_fresh_session(&call, &mut res).await?;
        return Ok(res);
    }
    let (_, settings_raw) = db::account_root_and_settings(pool, root_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let open_reg = settings_raw
        .as_deref()
        .and_then(|s| yaml::decode(s).ok())
        .and_then(|v| match v {
            YamlVal::Hash(m) | YamlVal::HashWithIndifferentAccess(m) => m
                .into_iter()
                .find(|(k, _)| {
                    k.as_str() == Some("open_registration")
                        || matches!(k, YamlVal::Symbol(s) if s == "open_registration")
                })
                .and_then(|(_, v)| v.as_bool()),
            _ => None,
        })
        .unwrap_or(false);
    if !open_reg && !can_manage_logins {
        let mut res = unauthorized(&call);
        super::profile_api::sync_fresh_session(&call, &mut res).await?;
        return Ok(res);
    }
    // `User.token(id, uuid)`
    fn token(id: i64, uuid: &str) -> String {
        use sha2::{Digest, Sha256};
        format!("{id}_{:x}", Sha256::digest(uuid.as_bytes()))
    }
    let users: Vec<crate::api::Param> = match call.params.value("users") {
        None | Some(crate::api::Param::Null) => Vec::new(),
        Some(crate::api::Param::List(l)) => l.clone(),
        Some(crate::api::Param::Hash(h)) if h.is_empty() => Vec::new(),
        Some(crate::api::Param::Hash(_) | crate::api::Param::Str(_)) => {
            return Err(Fallback::raised(
                "TypeError",
                "no implicit conversion of Symbol into Integer".into(),
            ));
        }
        Some(other) => return Err(Fallback::no_method_on("[]", other)),
    };
    // every fallback runs before the first user is saved
    enum Plan {
        Missing,
        InvalidChannel,
        Existing(Vec<(String, i64, Option<String>, i64, Option<String>, Option<String>)>, bool),
        Create(String, String, String),
    }
    let mut plans = Vec::new();
    for u in &users {
        let crate::api::Param::Hash(h) = u else {
            return match u {
                crate::api::Param::Null => Err(Fallback::nil_method("[]")),
                crate::api::Param::Str(_) | crate::api::Param::List(_) => Err(Fallback::raised(
                    "TypeError",
                    "no implicit conversion of Symbol into Integer".into(),
                )),
                other => Err(Fallback::no_method_on("[]", other)),
            };
        };
        let email = match h.get("email") {
            None | Some(crate::api::Param::Null) => None,
            Some(crate::api::Param::Str(s)) => Some(s.as_str()),
            Some(crate::api::Param::List(l)) if l.is_empty() => None,
            Some(crate::api::Param::Hash(hm)) if hm.is_empty() => None,
            Some(crate::api::Param::Bool(false)) => None,
            Some(other) => return Err(Fallback::no_method_on("downcase", other)),
        };
        let Some(email) = email.filter(|e| !e.trim().is_empty()) else {
            plans.push(Plan::Missing);
            continue;
        };
        let lower = email.to_lowercase();
        let rows = db::invite_existing_rows(pool, root_id, &lower).await?;
        if !rows.is_empty() {
            let unconfirmed = db::invite_unconfirmed_exists(pool, root_id, &lower).await?;
            plans.push(Plan::Existing(rows, unconfirmed));
            continue;
        }
        // Validation runs on save, after checking for existing matches.
        if !super::email_address_valid(email) {
            plans.push(Plan::InvalidChannel);
            continue;
        }
        // `User.new(name: user_hash[:name] || email)` casts the value to a string.
        let name = match h.get("name") {
            None | Some(crate::api::Param::Null | crate::api::Param::Bool(false)) => email.to_string(),
            Some(crate::api::Param::Bool(true)) => "t".to_string(),
            Some(value) => value.ruby_to_s(),
        };
        let sortable = canvas_serializers::user::last_name_first(Some(&name), None, false);
        plans.push(Plan::Create(email.to_string(), name, sortable));
    }
    let mut invited = Vec::new();
    let mut errored = Vec::new();
    for (u, plan) in users.iter().zip(plans) {
        let serde_json::Value::Object(mut obj) = u.to_json() else { unreachable!("checked hash") };
        match plan {
            Plan::Missing => {
                obj.insert("error".into(), json!("email required"));
                errored.push(serde_json::Value::Object(obj));
            }
            Plan::InvalidChannel => {
                obj.insert("errors".into(), json!({ "communication_channels": [{
                    "attribute": "communication_channels", "message": "is invalid", "type": "invalid",
                }] }));
                errored.push(serde_json::Value::Object(obj));
            }
            Plan::Existing(rows, unconfirmed) => {
                let existing: Vec<serde_json::Value> = rows
                    .into_iter()
                    .map(|(address, user_id, uuid, account_id, user_name, account_name)| {
                        json!({
                            "address": address,
                            "user_id": user_id,
                            "user_token": token(user_id, uuid.as_deref().unwrap_or("")),
                            "user_name": user_name,
                            "account_id": account_id,
                            "account_name": account_name,
                        })
                    })
                    .collect();
                let message = if unconfirmed {
                    "The email address provided conflicts with an existing user's email that is awaiting verification. Please add the user by either SIS ID or Login ID."
                } else {
                    "Matching user(s) already exist"
                };
                obj.insert("errors".into(), json!([{ "message": message }]));
                obj.insert("existing_users".into(), serde_json::Value::Array(existing));
                errored.push(serde_json::Value::Object(obj));
            }
            Plan::Create(email, name, sortable) => {
                let uuid = super::profile_api::securish_uuid();
                let id = db::create_user_list_user(
                    pool,
                    root_id,
                    &name,
                    &sortable,
                    &uuid,
                    &canvas_db::submissions_grading::generate_uuid_v4(),
                    &email,
                    &crate::routes::auth::crypto::canvas_slug(None, 25),
                    call.ctx.clock.now_naive(),
                )
                .await?;
                obj.insert("id".into(), json!(id));
                obj.insert("user_token".into(), json!(token(id, &uuid)));
                invited.push(serde_json::Value::Object(obj));
            }
        }
    }
    let mut res = call.json(json!({ "invited_users": invited, "errored_users": errored }));
    super::profile_api::sync_fresh_session(&call, &mut res).await.map_err(Fallback::after_write)?;
    Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res))
}

/// `load_user`'s `become_user_id`: a user who may act as the target goes to
/// the act-as page, with `session[:masquerade_return_to]` set to this page.
/// `None` when Rails carries on with the action.
pub(crate) async fn become_user_redirect(
    call: &Call,
    headers: &HeaderMap,
    path: &str,
) -> Result<Option<Response>, Fallback> {
    become_user_redirect_at(&call.ctx, &call.params, &call.origin, headers, path).await
}

/// [`become_user_redirect`] from a request's parts.
pub(crate) async fn become_user_redirect_at(
    ctx: &crate::ctx::Ctx,
    params: &crate::api::Params,
    origin: &str,
    headers: &HeaderMap,
    path: &str,
) -> Result<Option<Response>, Fallback> {
    let Some(raw) = params.get("become_user_id") else {
        return Ok(None);
    };
    let Some(login) = ctx.login.as_ref() else {
        return Ok(None);
    };
    // `User.where(id: params[:become_user_id]).first`: empty string casts to nil,
    // non-empty strings cast via Ruby/AR integer conversion (`to_i`).
    if raw.is_empty() {
        return Ok(None);
    }
    let target_id = crate::api::paginate::ruby_to_i(raw);
    let pool = ctx.app.db.default_pool();
    if db::find_user(pool, target_id).await?.is_none() {
        return Ok(None);
    }
    let key = &ctx.app.cookie_key;
    let now_ts = ctx.clock.now().timestamp();
    let mut sh = SessionHash::from_headers(key, headers, now_ts);
    // `session[:become_user_id].to_i`
    let current = ctx
        .session
        .as_ref()
        .and_then(|s| s.become_user_id.as_deref())
        .map_or(0, crate::api::paginate::ruby_to_i);
    if target_id == current {
        return Ok(None);
    }
    let masquerader = login
        .real
        .as_ref()
        .map(|r| r.user.id)
        .unwrap_or(login.user.id);
    if !crate::auth::can_masquerade(ctx, target_id, masquerader).await? {
        return Ok(None);
    }
    let q = params.to_query(&["become_user_id", "become_teacher", "become_student", "me"]);
    let return_to = if q.is_empty() {
        path.to_string()
    } else {
        format!("{path}?{q}")
    };
    sh.set_str("masquerade_return_to", &return_to);
    let mut res = crate::redirect::found(&format!("{}/users/{target_id}/masquerade", origin));
    res.headers_mut()
        .append(header::SET_COOKIE, sh.to_set_cookie(key, now_ts));
    Ok(Some(res))
}
