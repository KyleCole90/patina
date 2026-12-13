//! The `before_action`s the groups, collaborations and conferences pages
//! share: `require_user`, then `get_context`'s `api_find` (a missing,
//! deleted or uncastable id is the `RecordNotFound` 404 page), and
//! `require_config`'s flash redirect.

use axum::http::{HeaderMap, header};
use axum::response::Response;

use crate::api::Fallback;
use crate::page::Req;
use crate::routes::auth::login_redirect;
use crate::routes::auth::session_cookie::SessionHash;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Course,
    Group,
    Account,
}

/// Contexts resolved by `get_context` after courses and accounts.
/// None of these models grants the group or tag management rights.
pub(super) async fn other_context(
    ctx: &crate::ctx::Ctx,
    params: &crate::api::Params,
) -> Result<Option<crate::page::error_pages::ErrorAt>, Fallback> {
    use crate::api::find;
    use crate::page::error_pages::ErrorAt;
    let pool = ctx.app.db.default_pool();
    let (kind, id) = if let Some(raw) = params.get("group_id") {
        let id = match find::group_id(ctx, raw).await? {
            Some(id) => canvas_db::groups_collab_store::find_active_group(pool, id).await?.map(|g| g.id),
            None => None,
        };
        ("Group", id)
    } else if let Some(raw) = params.get("user_id") {
        let me = ctx.login.as_ref().map(|l| l.user.id);
        let id = match find::user_id(pool, ctx.domain_root_account.id, me, raw).await? {
            Some(id) => canvas_db::users_rows::find_active_user(pool, id).await?.map(|_| id),
            None => None,
        };
        ("User", id)
    } else if let Some(raw) = params.get("course_section_id") {
        let id = match find::find_id(raw)? {
            Some(id) => canvas_db::pacing_rows::find_section(pool, id).await?.map(|_| id),
            None => None,
        };
        ("CourseSection", id)
    } else if let Some(raw) = params.get("assessment_question_id") {
        let id = match find::find_id(raw)? {
            Some(id) => canvas_db::quizzes_store::find_assessment_question(pool, id).await?.map(|_| id),
            None => None,
        };
        ("AssessmentQuestion", id)
    } else {
        return Ok(None);
    };
    let id = id.ok_or_else(|| Fallback::not_found_at(ErrorAt::default()))?;
    Ok(Some(ErrorAt { js_env_from_view: true, ..ErrorAt::new(kind, id, None) }))
}

/// `require_user` (nobody logged in goes to the login page), then
/// `get_context`: the context's id, or the response to send instead.
pub(crate) async fn page_context(
    req: &Req,
    kind: Kind,
    raw: &str,
    headers: &HeaderMap,
) -> Result<Result<i64, Response>, Fallback> {
    if req.ctx.login.is_none() {
        if crate::page::error_pages::is_xhr(headers) {
            use axum::response::IntoResponse;
            let res = (axum::http::StatusCode::UNAUTHORIZED, "Unauthenticated").into_response();
            return Ok(Err(login_redirect::halted_before_cache_buster(res)));
        }
        let cookie = headers.get(header::COOKIE).and_then(|v| v.to_str().ok());
        return login_redirect::redirect_to_login(req, cookie).map(Err);
    }
    if kind == Kind::Course {
        return crate::routes::courses::page_course_id(req, raw, headers, None).await;
    }
    let pool = req.ctx.app.db.default_pool();
    let found = match kind {
        Kind::Group => crate::api::find::group_id(&req.ctx, raw).await?,
        _ => crate::api::find::account_id(&req.ctx, raw).await?,
    };
    if let Some(id) = found {
        let active = match kind {
            Kind::Group => canvas_db::nav_tabs::group(pool, id).await?.is_some_and(|g| g.workflow_state != "deleted"),
            _ => canvas_db::accounts::find(pool, id).await?.is_some_and(|a| a.workflow_state != "deleted"),
        };
        if active {
            return Ok(Ok(id));
        }
    }
    crate::page::error_pages::not_found_page(req, headers, None).await.map(Err)
}

/// WebConference.config checks plugin types first. Only search the
/// context and its parents for conference placements if no plugin won.
pub(super) async fn conference_tool_configured(
    ctx: &crate::ctx::Ctx,
    kind: &str,
    id: i64,
) -> Result<bool, Fallback> {
    use canvas_db::groups_collab_store as db;
    let pool = ctx.app.db.default_pool();
    let site_admin = crate::site_admin::id(ctx).await?;
    let env = canvas_flags::Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let target = canvas_flags::Target::load(&env, canvas_db::feature_flags::ContextRef::Account(site_admin))
        .await
        .map_err(crate::routes::courses::flag_error)?;
    let Some(t) = target else { return Ok(false) };
    if !env.feature_enabled(&t, "conference_selection_lti_placement").await.map_err(crate::routes::courses::flag_error)? {
        return Ok(false);
    }
    let (account, course) = if kind == "Group" {
        let Some(g) = db::find_active_group(pool, id).await? else { return Ok(false) };
        (g.account_id, (g.context_type == "Course").then_some(g.context_id))
    } else {
        let Some(c) = db::find_course(pool, id).await? else { return Ok(false) };
        (c.account_id, Some(id))
    };
    let chain = canvas_db::enrollments_store::account_chain_ids(pool, account).await?;
    Ok(canvas_db::nav_tabs::active_tools(pool).await?.iter().any(|tool| {
        tool.placements.iter().any(|p| p == "conference_selection")
            && ((tool.context_type == kind && tool.context_id == id)
                || (tool.context_type == "Course" && Some(tool.context_id) == course)
                || (tool.context_type == "Account" && chain.contains(&tool.context_id)))
    }))
}

/// `require_config`: `WebConference.config(context:)` is nil when no
/// conferencing plugin is enabled (and the LTI conference placement is
/// off), and then `flash[:error]` and a redirect to the context
/// (`ctx_path`, as `/courses/1`). `None`: configured, go on.
pub(crate) async fn conferences_require_config(
    req: &Req,
    headers: &HeaderMap,
    locale: &str,
    kind: &str,
    id: i64,
) -> Result<Option<Response>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    if !canvas_db::groups_collab_store::enabled_conference_plugins(pool).await?.is_empty() {
        return Ok(None);
    }
    if conference_tool_configured(&req.ctx, kind, id).await? {
        return Ok(None);
    }
    let ctx_path = if kind == "Group" { format!("/groups/{id}") } else { format!("/courses/{id}") };
    let location = format!("{}{ctx_path}", req.base_url());
    let default = "Web conferencing has not been enabled for this Canvas site";
    let msg = crate::i18n::t(locale, "conferences.disabled_error", default, &[]);
    let key = &req.ctx.app.cookie_key;
    flash_redirect_with(key, req.ctx.clock.now().timestamp(), headers, &location, "error", &msg, false).map(Some)
}

/// `flash[kind] = message; redirect_to location`.
pub(crate) fn flash_redirect(
    req: &Req,
    headers: &HeaderMap,
    location: &str,
    kind: &str,
    message: &str,
) -> Result<Response, Fallback> {
    let key = &req.ctx.app.cookie_key;
    flash_redirect_with(key, req.ctx.clock.now().timestamp(), headers, location, kind, message, true)
}

/// [`flash_redirect`] for a handler without a page [`Req`]. `no_store`:
/// the action's `cache_buster` headers (a `before_action` redirecting
/// earlier gets Rails' default `no-cache`).
pub(crate) fn flash_redirect_with(
    key: &canvas_core::cookie::CookieKey,
    now: i64,
    headers: &HeaderMap,
    location: &str,
    kind: &str,
    message: &str,
    no_store: bool,
) -> Result<Response, Fallback> {
    let mut sess = SessionHash::from_headers(key, headers, now);
    // `redirect_to` runs `flash.keep`
    sess.flash_keep_set(kind, message);
    let cookie = sess.to_set_cookie(key, now);
    let mut res = crate::routes::modules::redirect_302(location, no_store)?;
    res.headers_mut().append(header::SET_COOKIE, cookie);
    res.extensions_mut().insert(crate::page::FlashSwept);
    if !no_store {
        res.extensions_mut().insert(crate::session_sync::Filters::Halted);
    }
    Ok(res)
}

/// `require_collaborations_configured` or `require_config` refusing a
/// request that has no page [`Req`]: `flash[:error] = t(key)` in the
/// request's locale (the context's, then the user's, and so on), and a
/// redirect to the context (`named_context_url(@context, :context_url)`;
/// `ctx_path` as `/courses/1`). The `before_action` halts the chain, so the
/// `cache_buster` after action never runs.
pub(crate) async fn context_error_redirect(
    call: &crate::api::Call,
    ctx_path: &str,
    key: &str,
    default: &str,
) -> Result<Response, Fallback> {
    use crate::api::locale::{Context, infer};
    let locale = match crate::page::locale::context_rows(&call.ctx, ctx_path).await? {
        (Some((l, a)), _) => infer(&call.ctx, Context::Course(l.as_deref(), a)).await?,
        (None, Some(a)) => infer(&call.ctx, Context::Account(a)).await?,
        (None, None) => infer(&call.ctx, Context::None).await?,
    };
    let msg = crate::i18n::t(&locale, key, default, &[]);
    let mut sess = SessionHash::from_ctx(&call.ctx);
    sess.flash_keep_set("error", &msg);
    let now = call.ctx.clock.now().timestamp();
    let mut res = crate::routes::modules::redirect_302(&format!("{}{ctx_path}", call.origin), false)?;
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(&call.ctx.app.cookie_key, now));
    res.extensions_mut().insert(crate::page::FlashSwept);
    res.extensions_mut().insert(crate::session_sync::Filters::Halted);
    Ok(res)
}

/// [`context_error_redirect`] for `require_collaborations_configured`.
pub(crate) async fn collaborations_not_configured(call: &crate::api::Call, ctx_path: &str) -> Result<Response, Fallback> {
    let default = "Collaborations have not been enabled for this Canvas site";
    context_error_redirect(call, ctx_path, "collaborations.errors.not_enabled", default).await
}

/// [`context_error_redirect`] for `ConferencesController#require_config`.
pub(crate) async fn conferences_not_configured(call: &crate::api::Call, ctx_path: &str) -> Result<Response, Fallback> {
    let default = "Web conferencing has not been enabled for this Canvas site";
    context_error_redirect(call, ctx_path, "conferences.disabled_error", default).await
}

/// A `find` inside the context raising `RecordNotFound` (`get_conference`,
/// say): `rescue_action_in_public` renders `shared/errors/404_message` in the
/// context's layout (`wrap`), crumbs cleared, under `active_tab`.
pub(crate) async fn context_not_found(
    req: &Req,
    shell: &crate::page::Shell,
    headers: &HeaderMap,
    wrap: impl FnOnce(crate::page::Page) -> crate::page::Page + Send,
    active_tab: Option<&'static str>,
) -> Result<Response, Fallback> {
    use crate::page::error_pages::{NotFound, render_not_found};
    render_not_found(req, Some(shell), headers, NotFound { layout: Some(Box::new(wrap)), active_tab, ..NotFound::default() })
        .await
}

/// An id as `find` casts it under Switchman (`integral_id_for`): only a
/// run of digits is an id (`"1x"` and `"abc"` raise `RecordNotFound`, which
/// is `Ok(None)`). An id on another shard matches no row, as in Rails.
pub(crate) fn find_id(raw: &str) -> Result<Option<i64>, Fallback> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(None);
    }
    let Ok(id) = raw.parse::<i64>() else { return Ok(None) };
    Ok(Some(id))
}
