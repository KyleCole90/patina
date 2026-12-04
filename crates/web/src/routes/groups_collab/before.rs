//! The `before_action`s the groups, collaborations and conferences pages
//! share: `require_user`, then `get_context`'s `api_find` (a missing,
//! deleted or uncastable id is the `RecordNotFound` 404 page), and
//! `require_config`'s flash redirect.

use axum::http::{HeaderMap, header};
use axum::response::Response;

use crate::api::Fallback;
use crate::page::Req;
use crate::routes::auth::login_redirect;
use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_hash};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Course,
    Group,
    Account,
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
        let cookie = headers.get(header::COOKIE).and_then(|v| v.to_str().ok());
        return login_redirect::redirect_to_login(req, cookie).map(Err);
    }
    if kind == Kind::Course {
        return crate::routes::courses::page_course_id(req, raw, headers, None).await;
    }
    // `api_find_all` maps these account ids to special accounts
    if kind == Kind::Account && matches!(raw.trim(), "self" | "default" | "site_admin") {
        return Err(Fallback("account context by special id"));
    }
    let pool = req.ctx.app.db.default_pool();
    if let Some(id) = crate::api::find::plain_id(raw)? {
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

/// `require_config`: `WebConference.config(context:)` is nil when no
/// conferencing plugin is enabled (and the LTI conference placement is
/// off), and then `flash[:error]` and a redirect to the context
/// (`ctx_path`, as `/courses/1`). `None`: configured, go on.
pub(crate) async fn conferences_require_config(
    req: &Req,
    headers: &HeaderMap,
    locale: &str,
    ctx_path: &str,
) -> Result<Option<Response>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    if !canvas_db::groups_collab_store::enabled_conference_plugins(pool).await?.is_empty() {
        return Ok(None);
    }
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.ok_or(Fallback("no site admin"))?.id;
    let env = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(req.ctx.domain_root_account.id),
        local: req.ctx.app.test_mode,
    };
    let target = canvas_flags::Target::load(&env, canvas_db::feature_flags::ContextRef::Account(site_admin))
        .await
        .map_err(crate::routes::courses::flag_error)?;
    if let Some(t) = target
        && env.feature_enabled(&t, "conference_selection_lti_placement").await.map_err(crate::routes::courses::flag_error)?
    {
        return Err(Fallback("conference_selection_lti_placement enabled"));
    }
    let location = format!("{}{ctx_path}", req.base_url());
    let default = "Web conferencing has not been enabled for this Canvas site";
    let msg = crate::i18n::t(locale, "conferences.disabled_error", default, &[]);
    let key = req.ctx.app.cookie_key.as_ref().ok_or(Fallback("flash redirect without cookie key"))?;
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
    let key = req.ctx.app.cookie_key.as_ref().ok_or(Fallback("flash redirect without cookie key"))?;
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
    let msg = SessionVal::Str(message.as_bytes().to_vec(), canvas_core::marshal::Encoding::Utf8);
    sess.set(
        "flash",
        marshal_hash(vec![("discard", SessionVal::Array(Vec::new())), ("flashes", marshal_hash(vec![(kind, msg)]))]),
    );
    let cookie = sess.to_set_cookie(key, now);
    let mut res = crate::routes::modules::redirect_302(location, no_store)?;
    res.headers_mut().append(header::SET_COOKIE, cookie);
    Ok(res)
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
/// is `Ok(None)`). An id on another shard goes to Rails.
pub(crate) fn find_id(raw: &str) -> Result<Option<i64>, Fallback> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(None);
    }
    let Ok(id) = raw.parse::<i64>() else { return Ok(None) };
    if id >= 10_000_000_000_000 {
        return Err(Fallback("cross-shard id"));
    }
    Ok(Some(id))
}
