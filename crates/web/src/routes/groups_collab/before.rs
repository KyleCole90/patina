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

/// Loading a `web_conferences` row instantiates its `type`: a class that
/// isn't a WebConference raises `ActiveRecord::SubclassNotFound`.
pub(super) fn web_conference_class(kind: Option<&str>) -> Result<(), Fallback> {
    match kind {
        None | Some("WebConference" | "BigBlueButtonConference" | "WimbaConference" | "LtiConference") => Ok(()),
        Some(other) => Err(Fallback::raised(
            "ActiveRecord::SubclassNotFound",
            format!(
                "The single-table inheritance mechanism failed to locate the subclass: '{other}'. \
                 This error is raised because the column 'type' is reserved for storing the class in case of inheritance. \
                 Please rename this column if you didn't intend it to be used for storing the inheritance class \
                 or overwrite WebConference.inheritance_column to use another column for that information. \
                 If you wish to disable single-table inheritance for WebConference set \
                 WebConference.inheritance_column to nil"
            ),
        )),
    }
}

/// `feature_enabled?(flag)` on an account.
async fn account_flag(ctx: &crate::ctx::Ctx, account_id: i64, flag: &str) -> Result<bool, Fallback> {
    let site_admin = crate::site_admin::id(ctx).await?;
    let env = canvas_flags::Env {
        pool: ctx.app.db.default_pool(),
        registry: &ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let target = canvas_flags::Target::load(&env, canvas_db::feature_flags::ContextRef::Account(account_id))
        .await
        .map_err(crate::routes::courses::flag_error)?;
    let Some(t) = target else { return Ok(false) };
    env.feature_enabled(&t, flag).await.map_err(crate::routes::courses::flag_error)
}

/// `WebConference#lti_tool_valid` on a Course or Group conference whose
/// `settings[:lti_settings]` is `lti`: the message it adds to `settings`.
/// `settings.dig(:lti_settings, :tool_id)`, `Lti::ToolFinder.from_id` in
/// the context's `contexts_to_search` (and its available context
/// controls), then `has_placement?(:conference_selection)`.
pub(super) async fn lti_tool_error(
    ctx: &crate::ctx::Ctx,
    kind: &str,
    id: i64,
    lti: Option<&canvas_core::yaml::RubyValue>,
) -> Result<Option<&'static str>, Fallback> {
    use canvas_core::yaml::RubyValue;
    use canvas_db::groups_collab_store as db;
    let tool_id = match lti {
        None | Some(RubyValue::Nil) => None,
        Some(RubyValue::HashWithIndifferentAccess(e)) => {
            e.iter().find(|(k, _)| matches!(k, RubyValue::Str(s) | RubyValue::Symbol(s) if s == "tool_id")).map(|(_, v)| v)
        }
        Some(RubyValue::Hash(e)) => e.iter().find(|(k, _)| *k == RubyValue::Symbol("tool_id".into())).map(|(_, v)| v),
        Some(other) => {
            let class = match other {
                RubyValue::Str(_) | RubyValue::Binary(_) => "String",
                RubyValue::Int(_) | RubyValue::UInt(_) => "Integer",
                RubyValue::Float(_) => "Float",
                RubyValue::Bool(true) => "TrueClass",
                RubyValue::Bool(false) => "FalseClass",
                RubyValue::Symbol(_) => "Symbol",
                // `Array#dig` exists: `[...].dig(:tool_id)` raises on the Symbol index
                RubyValue::Array(_) => {
                    return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()));
                }
                _ => "Object",
            };
            return Err(Fallback::raised("TypeError", format!("{class} does not have #dig method")));
        }
    };
    // `blank?`
    let blank = match tool_id {
        None | Some(RubyValue::Nil | RubyValue::Bool(false)) => true,
        Some(RubyValue::Str(s)) => s.trim().is_empty(),
        Some(RubyValue::Array(a)) => a.is_empty(),
        Some(RubyValue::Hash(h) | RubyValue::HashWithIndifferentAccess(h)) => h.is_empty(),
        Some(_) => false,
    };
    if blank {
        return Ok(Some("settings[lti_settings][tool_id] must exist for LtiConference"));
    }
    let not_visible = Ok(Some("settings[lti_settings][tool_id] must be a ContextExternalTool instance visible in context"));
    // `id[Api::ID_REGEX]` for a String
    let tool_id = match tool_id {
        Some(RubyValue::Int(i)) => *i,
        Some(RubyValue::Str(s)) if (1..=19).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()) => match s.parse() {
            Ok(i) => i,
            Err(_) => return not_visible,
        },
        _ => return not_visible,
    };
    let pool = ctx.app.db.default_pool();
    // `contexts_to_search`: the group, then its course and that course's account chain
    let (group, course, account, root) = if kind == "Group" {
        let Some(g) = db::find_active_group(pool, id).await? else { return not_visible };
        (Some(id), (g.context_type == "Course").then_some(g.context_id), g.account_id, g.root_account_id)
    } else {
        let Some(c) = db::find_course(pool, id).await? else { return not_visible };
        (None, Some(id), c.account_id, c.root_account_id)
    };
    let chain = canvas_db::enrollments_store::account_chain_ids(pool, account).await?;
    let tools = canvas_db::lti_rows::list_active_tools_for_contexts(
        pool,
        course.as_slice(),
        &chain,
        group.as_slice(),
    )
    .await?;
    let Some(tool) = tools.into_iter().find(|t| t.id == tool_id) else { return not_visible };
    // `filter_by_unavailable_context_controls`: 1.1 tools always pass
    if tool.lti_version != "1.1" && account_flag(ctx, root, "lti_registrations_next").await? {
        let paths = crate::routes::lti::lti_apps::context_control_paths(&chain, course);
        if !canvas_db::lti_rows::context_control_available_deployment_ids(pool, &paths).await?.contains(&tool.id) {
            return not_visible;
        }
    }
    let placements: Vec<String> =
        canvas_db::lti_rows::placements_for_tools(pool, &[tool.id]).await?.into_iter().map(|(_, p)| p).collect();
    if !crate::routes::lti::settings::has_placement(&tool, &placements, "conference_selection") {
        return Ok(Some("settings[lti_settings][tool_id] must be a ContextExternalTool instance with conference_selection placement"));
    }
    Ok(None)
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
    if !canvas_db::groups_collab_store::enabled_conference_plugins(pool, &req.ctx.app.encryption_keys).await?.is_empty() {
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
