//! The part of `routes::files` other areas use; the rest is in
//! rust/crates/web-files/src/routes/files.rs.

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use base64::Engine as _;
use canvas_db::files_store as fdb;
use canvas_db::files_store::AttachmentRow;
use canvas_flags::Env;
use canvas_policy::Policy;
use canvas_policy::facts::Facts;
use canvas_policy::files_facts::{FileContext, FilesScope, load_files};
use canvas_policy::ids::{AccountId, UserId};
use canvas_serializers::attachment::{AttachmentNeed, AttachmentOpts, AttachmentRows, AttachmentUrlOpts, attachment_json};
use chrono::NaiveDateTime;
use serde_json::{Value, json};

pub mod canvadoc_session;
pub use canvadoc_session::render_annotation;
pub mod thumbnail;
pub mod verifier;
pub mod quiz_access;
pub mod media_objects;
pub mod kaltura;
pub use media_objects::{kaltura_config, media_object_grants_captions};
pub mod safe_domain;
pub mod purge;
pub use purge::purge_generated_attachment;
pub use safe_domain::{hs512, instfs_thumbnail_url, instfs_url, InstFsRequest};
pub mod services_api;
pub mod show_html;
pub use show_html::ensure_media_object;
pub mod w16_routes;
pub mod w16_b2;
use crate::api;
use crate::api::{ApiError, Call, Fallback};
use crate::file_store;
use crate::page::error_pages::ErrorAt;
use crate::policy_flags::PolicyFlags;
use crate::AppState;

// ===========================================================================
// Shared helpers: Context resolution, Policy runner, Serializers
// ===========================================================================

pub type Outcome = Result<Response, Fallback>;

pub struct FilePerm<'a> {
    pub call: &'a Call,
    pub facts: Facts,
    pub flags: PolicyFlags<'a>,
    pub env: Env<'a>,
    pub now: NaiveDateTime,
}

impl<'a> FilePerm<'a> {
    pub async fn load(call: &'a Call, mut scope: FilesScope) -> Result<FilePerm<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        if let Some(l) = &call.ctx.login {
            scope.users.push(UserId(l.user.id));
        }
        scope
            .accounts
            .extend([AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)]);
        let facts = load_files(pool, &scope).await?;
        Ok(FilePerm {
            call,
            facts,
            flags: PolicyFlags::new(&app.flags),
            env: Env {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(call.ctx.domain_root_account.id),
                local: app.test_mode,
            },
            now: call.ctx.clock.now_naive(),
        })
    }

    pub async fn ask<T>(&mut self, mut f: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        self.flags
            .settle(&self.env, |features| f(&Policy::new(facts, features, now)))
            .await
            .map_err(crate::api::raised::db_err)
    }


}

/// `render_unauthorized_action` (or `require_user`) for a non-API JSON
/// request: 401 with nobody logged in, 403 otherwise. HTML goes to Rails.
/// `render_unauthorized_action` on a non-API route: JSON's 401, else the
/// login redirect or the 401 page in `at`'s context (Rails' `@context`).
pub fn web_refuse(call: &Call, wants_json: bool, at: ErrorAt) -> Outcome {
    if !wants_json {
        return Err(Fallback::unauthorized_at(at));
    }
    if call.ctx.login.is_none() {
        let mut res = call.error(ApiError::Unauthenticated);
        let h = res.headers_mut();
        h.remove(header::WWW_AUTHENTICATE);
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        return Ok(res);
    }
    crate::routes::modules::web_unauthorized(call, true)
}

/// `web_refuse`, but a logged-out refusal keeps `no-store` and `pragma`,
/// as Rails answers on `folders#index`, `files#inline_view` and
/// `files#public_url` (unlike its `no-cache` on most other routes).
pub fn web_refuse_no_store(call: &Call, wants_json: bool, at: ErrorAt) -> Outcome {
    let mut res = web_refuse(call, wants_json, at)?;
    if call.ctx.login.is_none() {
        let h = res.headers_mut();
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
    Ok(res)
}

pub fn viewer_id(call: &Call) -> Option<i64> {
    call.ctx.login.as_ref().map(|l| l.user.id)
}

pub fn parse_numeric_id(raw: &str) -> Result<i64, Fallback> {
    api::find::find_id(raw)?.ok_or(Fallback::NOT_FOUND)
}

/// Load a batch of attachments, preserving the caller's order and
/// evaluating attachment_json as the supplied viewer (the owner for avatars).
pub async fn render_attachment_ids(
    call: &Call,
    ids: Vec<i64>,
    viewer: Option<i64>,
    opts: &AttachmentOpts<'_>,
) -> Result<Vec<Value>, Fallback> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();
    let need = AttachmentNeed {
        attachments: ids.clone(),
        include_users: opts.includes.iter().any(|s| s == "user"),
        include_canvadoc_id: opts.includes.iter().any(|s| s == "canvadoc_document_id"),
        now: Some(now),
        ..AttachmentNeed::default()
    };
    let arows = AttachmentRows::load(pool, &need, domain_root).await?;
    let mut perm = FilePerm::load(call, arows.policy_scope(viewer, domain_root)).await?;
    let mut out = Vec::with_capacity(ids.len());
    for aid in ids {
        attachment_json_raises(&arows, aid, viewer, opts.includes)?;
        let mut retried = false;
        let obj = loop {
            let r = perm
                .ask(|p| {
                    attachment_json(
                        p,
                        &arows,
                        viewer,
                        domain_root,
                        &call.origin,
                        aid,
                        &AttachmentUrlOpts::default(),
                        opts,
                    )
                })
                .await?;
            match r {
                Err(u) if u.0 == MODULE_GATED_ATTACHMENT && !retried => {
                    retried = true;
                    let locks = module_gate_locks(&call.ctx, &perm.facts, aid, viewer).await?;
                    perm.facts.files.gated_tag_locks.extend(locks);
                }
                r => break r.map_err(attachment_json_unported)?,
            }
        };
        out.push(Value::Object(obj));
    }
    Ok(out)
}

/// The serializer reason [`attachment_gated_tag_locks`] resolves.
pub const MODULE_GATED_ATTACHMENT: &str = "attachment locked by module prerequisites";

/// What `attachment_json` raises in a FilesController action before the
/// serializer runs: `include[]=avatar` with no user (`construct_token`'s
/// `user.id`), and `include[]=enhanced_preview_url` on a file whose context
/// has no `*_file_file_preview_url` route.
pub fn attachment_json_raises(
    arows: &AttachmentRows,
    att_id: i64,
    viewer: Option<i64>,
    includes: &[String],
) -> Result<(), Fallback> {
    let Some(a) = arows.attachments.get(&att_id) else { return Ok(()) };
    if includes.iter().any(|i| i == "enhanced_preview_url") {
        match (a.context_type.as_deref(), a.context_id) {
            (Some("Course" | "Group" | "User" | "Account" | "AssessmentQuestion"), Some(_)) => {}
            // `context_url(nil, ...)`: `context.id`
            (None, _) | (_, None) => {
                return Err(Fallback::raised("NoMethodError", "undefined method 'id' for nil".into()));
            }
            (Some(kind), Some(_)) => {
                let name = format!("{}_file_file_preview_url", ruby_underscore(kind));
                return Err(Fallback::raised(
                    "NoMethodError",
                    format!("undefined method '{name}' for an instance of FilesController"),
                ));
            }
        }
    }
    if viewer.is_none() && includes.iter().any(|i| i == "avatar") {
        return Err(Fallback::raised("NoMethodError", "undefined method 'id' for nil".into()));
    }
    Ok(())
}

/// `String#underscore` for a class name.
pub fn ruby_underscore(class: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = class.replace("::", "/").chars().collect();
    for (i, c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() {
            let prev = i.checked_sub(1).map(|j| chars[j]);
            let next = chars.get(i + 1);
            if prev.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit())
                || (prev.is_some_and(|p| p.is_ascii_uppercase()) && next.is_some_and(|n| n.is_ascii_lowercase()))
            {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(*c);
        }
    }
    out
}

/// File actions load the user, encryption key and Canvadocs status, check
/// preview URL contexts and retry module locks above. A non-Hash stored
/// in MasterContentTag#restrictions fails Rails' typed deserialization.
pub fn attachment_json_unported(u: canvas_serializers::Unported) -> Fallback {
    match u.0 {
        "attachment blueprint course restrictions" => Fallback::raised(
            "ActiveRecord::SerializationTypeMismatch",
            "can't load `restrictions`: was supposed to be a Hash".into(),
        ),
        reason => Fallback::raised("RuntimeError", format!("attachment serialization failed: {reason}")),
    }
}

/// [`attachment_gated_tag_locks`] for any viewer: with no user each gated
/// tag is locked (`find_or_create_progression(nil)` is nil).
pub async fn module_gate_locks(
    ctx: &crate::ctx::Ctx,
    facts: &Facts,
    att_id: i64,
    viewer: Option<i64>,
) -> Result<std::collections::HashMap<i64, bool>, Fallback> {
    match viewer {
        Some(uid) => attachment_gated_tag_locks(ctx, facts, att_id, uid).await,
        None => Ok(facts
            .files
            .attachment_module_tags
            .get(&att_id)
            .map(|tags| tags.iter().map(|t| (t.tag_id, true)).collect())
            .unwrap_or_default()),
    }
}

/// `Attachment#locked_by_module_item?`: each module tag's `locked_for?(user)` from the
/// user's progression (created as Rails does; no `deep_check_if_needed`).
pub async fn attachment_gated_tag_locks(
    ctx: &crate::ctx::Ctx,
    facts: &Facts,
    att_id: i64,
    user_id: i64,
) -> Result<std::collections::HashMap<i64, bool>, Fallback> {
    let tags = facts.files.attachment_module_tags.get(&att_id).map(Vec::as_slice).unwrap_or(&[]);
    // each tag reads its own course's progression
    let mut by_course: Vec<(i64, Vec<crate::routes::modules::progression::ItemTag>)> = Vec::new();
    for t in tags {
        let item = crate::routes::modules::progression::ItemTag {
            tag_id: t.tag_id,
            context_module_id: t.module_id,
            position: t.position,
        };
        match by_course.iter_mut().find(|(c, _)| *c == t.course_id.0) {
            Some((_, list)) => list.push(item),
            None => by_course.push((t.course_id.0, vec![item])),
        }
    }
    let mut locks = std::collections::HashMap::new();
    for (course_id, items) in &by_course {
        locks.extend(
            crate::routes::modules::progression::gated_tag_locks_including_pending(ctx, *course_id, user_id, items, false)
                .await?,
        );
    }
    Ok(locks)
}

/// `Attachment#public_url` for a serializer that has already authorized
/// its parent resource. No download request or delegated viewer is involved.
pub async fn attachment_public_url(call: &Call, att: &AttachmentRow) -> Result<String, Fallback> {
    let mut scope = FilesScope::default();
    if let Some(root) = att.root_account_id {
        scope.accounts.push(AccountId(root));
    }
    let mut perm = FilePerm::load(call, scope).await?;
    public_download_url(call, &mut perm, att, None).await
}

/// `Attachment#public_url` on local storage: the context's download URL
/// with the file's verifier, on the default host.
pub async fn public_download_url(call: &Call, perm: &mut FilePerm<'_>, att: &AttachmentRow, user: Option<i64>) -> Result<String, Fallback> {
    let root_acc = AccountId(att.root_account_id.unwrap_or(call.ctx.domain_root_account.id));
    let verifier = if perm.ask(|p| p.feature_enabled(root_acc, "file_association_access")).await? {
        verifier::issue(perm, att.id, user).await?
    } else {
        att.uuid.clone().unwrap_or_default()
    };
    let prefix = match (att.context_type.as_deref(), att.context_id) {
        (Some("Course"), Some(cid)) => format!("/courses/{cid}"),
        (Some("Group"), Some(gid)) => format!("/groups/{gid}"),
        (Some("User"), Some(uid)) => format!("/users/{uid}"),
        (Some("Account"), Some(aid)) => format!("/accounts/{aid}"),
        (Some("AssessmentQuestion"), Some(id)) => format!("/assessment_questions/{id}"),
        _ => String::new(),
    };
    let scheme = if call.origin.starts_with("https://") { "https" } else { "http" };
    let host = default_canvas_host();
    Ok(format!("{scheme}://{host}{prefix}/files/{}/download?verifier={verifier}", att.id))
}

/// Attachment#grants_right? for polymorphic resources such as Progress.
pub async fn attachment_read(call: &Call, id: i64) -> Result<Option<bool>, Fallback> {
    let mut perm = FilePerm::load(
        call,
        FilesScope { attachments: vec![id], ..FilesScope::default() },
    ).await?;
    let viewer = viewer_id(call).map(UserId);
    perm.ask(|p| p.facts.files.attachments.get(&id).map(|att| p.grants(att, viewer, "read"))).await
}

use crate::page::error_pages::ErrorAt as UnauthorizedPage;

/// [`unauthorized_page_marker`] for an action outside `files` that refuses
/// before any `js_env`: the page with active tab `tab`; the login redirect
/// keeps `no-store` when the controller set it.
/// The request must be a GET: rendering the page can still fall back, and
/// the body is gone by then.
pub fn unauthorized_page_marker_tab(
    ctx: Option<(&'static str, i64)>,
    tab: Option<&'static str>,
    login_no_store: bool,
) -> Response {
    marker(UnauthorizedPage { ctx, tab, js_env_from_view: true, login_no_store, ..Default::default() })
}

/// [`unauthorized_page_marker_tab`] whose page is cached as `no-cache`.
pub fn unauthorized_page_marker_no_cache(ctx: Option<(&'static str, i64)>) -> Response {
    marker(UnauthorizedPage { ctx, tab: None, js_env_from_view: true, login_no_store: false, page_no_cache: true, ..Default::default() })
}

pub fn marker(page: UnauthorizedPage) -> Response {
    let mut res = Response::new(axum::body::Body::empty());
    res.extensions_mut().insert(page);
    res
}

/// Serves [`unauthorized_page_marker_tab`]'s page in place of `res`, if
/// `res` carries one; `again` is the request's head.
pub async fn render_unauthorized_marker(
    app: AppState,
    again: axum::http::request::Parts,
    res: Response,
) -> Response {
    if let Some(LockedDownload(ctx, id)) = res.extensions().get::<LockedDownload>().copied() {
        let headers = again.headers.clone();
        return crate::page::serve_error_page(app, again, axum::body::Bytes::new(), move |req| async move {
            show_html::locked_download(req, ctx, id, headers).await
        }).await;
    }
    if let Some(missing) = res.extensions().get::<MissingDownload>().cloned() {
        return missing_download_html(app, again, missing).await;
    }
    if let Some(BrokenLinkPage(ctx)) = res.extensions().get::<BrokenLinkPage>().copied() {
        return broken_link_html(app, again, ctx).await;
    }
    if let Some(deleted) = res.extensions().get::<DeletedDownload>().copied() {
        return deleted_download_html(app, again, deleted).await;
    }
    let Some(marked) = res.extensions().get::<UnauthorizedPage>().copied() else {
        return res;
    };
    let mut page = unauthorized_html(app, again, marked).await;
    // headers a before_action set (`open_limited_cors`) stay
    for (k, v) in res.headers() {
        if k.as_str().starts_with("access-control-") {
            page.headers_mut().insert(k.clone(), v.clone());
        }
    }
    if marked.robots_noindex && page.extensions().get::<crate::proxy::Proxied>().is_none() {
        page.headers_mut().insert(
            axum::http::header::HeaderName::from_static("x-robots-tag"),
            HeaderValue::from_static("noindex, nofollow"),
        );
    }
    page
}

#[derive(Clone, Copy)]
pub struct LockedDownload(pub Option<(&'static str, i64)>, pub i64);

#[derive(Clone)]
pub struct MissingDownload {
    pub ctx: Option<(&'static str, i64)>,
    pub attachment: i64,
    pub log_course_access: bool,
    pub message: String,
}

/// `show` rescues an exception from `send_attachment` inside the action,
/// keeping the cache headers and rendering the 404 template with status 400.
pub async fn missing_download_html(app: AppState, parts: axum::http::request::Parts, error: MissingDownload) -> Response {
    crate::page::serve_error_page(app, parts.clone(), axum::body::Bytes::new(), move |req| {
        missing_download_page(req, parts, error)
    }).await
}

pub async fn missing_download_page(
    mut req: crate::page::Req,
    parts: axum::http::request::Parts,
    error: MissingDownload,
) -> Result<Response, Fallback> {
    use crate::page::{self, error_pages, nav::Crumb};
    use canvas_core::yaml::Value as Y;
    req.ctx.localized = true;
    let pool = req.ctx.app.db.default_pool();
    let att = fdb::attachment_by_id(pool, error.attachment).await?.ok_or(Fallback::NOT_FOUND)?;
    let shell = error_pages::load_shell(&req).await?;
    let at = ErrorAt { ctx: error.ctx, student_view: true, ..Default::default() };
    let layout = error_pages::context_layout(&req, &shell, &parts.headers, at).await?;
    let mut p = page::Page {
        active_tab: Some("files".into()),
        js_env_from_view: true,
        ..Default::default()
    };
    if let Some((kind, id)) = error.ctx {
        let path = format!("/{}s/{id}/files", kind.to_ascii_lowercase());
        p.crumbs.push(Crumb::link(crate::i18n::t(&shell.locale, "crumbs.files", "Files", &[]), path));
    }
    if let Some(layout) = layout {
        p = layout(p);
    }
    let message = crate::i18n::t(&shell.locale, "files.errors.not_found",
        "It looks like something went wrong when this file was uploaded, and we can't find the actual file.  You may want to notify the owner of the file and have them re-upload it.", &[]);
    let mut res = error_pages::render_404_message_with(&req, &shell, &parts.headers, p, Some(&message)).await?;
    *res.status_mut() = StatusCode::BAD_REQUEST;
    res.headers_mut().insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
    res.headers_mut().remove(header::PRAGMA);
    file_store::set_cache_header(res.headers_mut(), &att, att.filename.as_deref().unwrap_or(""), req.ctx.clock.now_naive());
    finish_download(&req.ctx, &att, error.log_course_access).await.map_err(Fallback::after_write)?;
    let context = vec![(Y::Str("type".into()), Y::Str("FilesController".into()))];
    api::error_report::capture_with_context(&req.ctx, &parts, "FilesController", &error.message, context, vec![], None)
        .await.map_err(Fallback::after_write)?;
    Ok(res)
}

/// `files#show` downloading a deleted file ([`show_html::deleted_file_as`]).
#[derive(Clone, Copy)]
pub struct DeletedDownload {
    pub ctx: show_html::DeletedIn,
    pub att_id: i64,
    pub image_preview: bool,
}

pub async fn deleted_download_html(app: AppState, parts: axum::http::request::Parts, d: DeletedDownload) -> Response {
    let headers = parts.headers.clone();
    let json = crate::routes::inbox::wants_json(&Request::from_parts(parts.clone(), Body::empty()));
    // the deleted-file answers ignore the action's format: `{deleted: true}`
    // for JSON, otherwise a redirect or `404_message` with `formats: [:html]`
    crate::page::serve_error_page(app, parts, axum::body::Bytes::new(), move |mut req| async move {
        let pool = req.ctx.app.db.default_pool();
        let att = fdb::attachment_by_id(pool, d.att_id).await?.ok_or(Fallback::NOT_FOUND)?;
        show_html::deleted_file_as(&mut req, &headers, d.ctx, &att, json, d.image_preview).await
    })
    .await
}

/// `show_relative`'s `shared/errors/file_not_found` (400) in `@context`.
#[derive(Clone, Copy)]
pub struct BrokenLinkPage(pub (&'static str, i64));

pub async fn broken_link_html(app: AppState, parts: axum::http::request::Parts, ctx: (&'static str, i64)) -> Response {
    let headers = parts.headers.clone();
    let req = Request::from_parts(parts, Body::empty());
    crate::page::serve(app, req, move |mut req| async move {
        req.ctx.localized = true;
        let shell = crate::page::error_pages::load_shell(&req).await?;
        let at = ErrorAt { ctx: Some(ctx), ..ErrorAt::default() };
        let layout = crate::page::error_pages::context_layout(&req, &shell, &headers, at).await?;
        let l = shell.locale.as_str();
        // `active_tab = "files"` runs first; the rescue's view sets js_env
        // after the head renders, so the head has no cookie-consent script.
        let mut p = crate::page::Page {
            active_tab: Some("files".into()),
            js_env_from_view: true,
            title: Some(crate::i18n::t(l, "shared.errors.file_not_found.title", "Broken Link Error", &[])),
            js_bundles: vec!["file_not_found"],
            css_bundles: vec!["unauthorized_message"],
            content: format!(
                "<div id=\"unauthorized_holder\">\n  <div id=\"unauthorized_message\">\n    <h2 class=\"ui-state-error\"> \n      {}\n    </h2>\n    <div id=\"sendMessageForm\"></div>\n  </div>\n</div>\n",
                crate::redirect::html_escape(&crate::i18n::t(
                    l,
                    "shared.errors.file_not_found.headings.unauthorized_action",
                    "Oops you’ve found a broken link!",
                    &[],
                )),
            ),
            ..Default::default()
        };
        if let Some(layout) = layout {
            p = layout(p);
        }
        let mut res = crate::page::render(&req, &shell, p).await?;
        *res.status_mut() = StatusCode::BAD_REQUEST;
        Ok(res)
    })
    .await
}

/// [`crate::page::error_pages::render_unauthorized`] for a GET, as a page.
pub async fn unauthorized_html(
    app: AppState,
    parts: axum::http::request::Parts,
    marked: UnauthorizedPage,
) -> Response {
    let headers = parts.headers.clone();
    let req = Request::from_parts(parts, axum::body::Body::empty());
    crate::page::serve(app, req, move |req| async move {
        crate::page::error_pages::render_unauthorized(req, &headers, marked).await
    })
    .await
}

pub async fn finish_download(ctx: &crate::ctx::Ctx, att: &fdb::AttachmentRow, log_access: bool) -> Result<(), Fallback> {
    show_html::ensure_media_object(ctx, att).await.map_err(Fallback::after_write)?;
    if log_access {
        show_html::log_course_attachment_access(ctx, att).await.map_err(Fallback::after_write)?;
    }
    Ok(())
}

/// `@file.context_module_action(@current_user, :read)`.
pub async fn preview_module_read(ctx: &crate::ctx::Ctx, att: &AttachmentRow, user_id: Option<i64>) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    if let (Some(uid), Some(cid)) = (user_id, att.context_id.filter(|_| att.context_type.as_deref() == Some("Course")))
        && fdb::attachment_has_module_tags(pool, att.id).await?
    {
        crate::routes::discussions::module_action::context_module_action(
            ctx,
            cid,
            uid,
            &[("Attachment", att.id)],
            crate::routes::discussions::module_action::ModuleAction::Read,
        )
        .await?;
    }
    Ok(())
}

pub fn h(s: &str) -> String {
    crate::redirect::html_escape(s)
}

/// `GoogleDocsPreview.previewable?` for a locally stored file.
pub fn google_docs_previewable(allowed_services: Option<&str>, content_type: &str) -> bool {
    const TYPES: &[&str] = &[
        "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
        "application/vnd.oasis.opendocument.spreadsheet",
        "application/vnd.sun.xml.writer",
        "application/excel",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "text/rtf",
        "text/plain",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.template",
        "application/vnd.sun.xml.impress",
        "application/vnd.sun.xml.calc",
        "application/vnd.ms-excel",
        "application/msword",
        "application/mspowerpoint",
        "application/rtf",
        "application/vnd.oasis.opendocument.presentation",
        "application/vnd.oasis.opendocument.text",
        "application/vnd.openxmlformats-officedocument.presentationml.template",
        "application/vnd.openxmlformats-officedocument.presentationml.slideshow",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "application/postscript",
        "application/pdf",
        "application/vnd.ms-powerpoint",
    ];
    google_docs_previews_enabled(allowed_services) && TYPES.contains(&content_type)
}

/// `Account#service_enabled?(:google_docs_previews)` (on by default).
pub fn google_docs_previews_enabled(allowed_services: Option<&str>) -> bool {
    let mut on = true;
    for (i, entry) in allowed_services.unwrap_or("").split(',').filter(|s| !s.is_empty()).enumerate() {
        let (flag, name) = match entry.as_bytes()[0] {
            b'+' | b'-' => (&entry[..1], &entry[1..]),
            _ => ("", entry),
        };
        if i == 0 && flag.is_empty() {
            on = false;
        }
        if name == "google_docs_previews" {
            on = flag != "-";
        }
    }
    on
}

// ===========================================================================
// Small utilities
// ===========================================================================

pub async fn quiz_attachment_access(
    perm: &mut FilePerm<'_>,
    att: &AttachmentRow,
    user: Option<UserId>,
    right: &str,
) -> Result<bool, Fallback> {
    let Some(id) = att.context_id else { return Ok(false) };
    if !matches!(right, "read" | "download") {
        return Ok(false);
    }
    let unlocked = perm.ask(|p| p.facts.files.attachments.get(&att.id)
        .is_some_and(|a| p.attachment_locked_for(a, user, true).is_none())).await?;
    if right == "download" && !unlocked {
        return Ok(false);
    }
    match att.context_type.as_deref() {
        Some("AssessmentQuestion") => quiz_access::question(perm, id, user, unlocked).await,
        Some("Quizzes::QuizSubmission") => quiz_access::attempt(perm, att, id, user, false).await,
        Some("Quizzes::Quiz") => Ok((user.is_some() && user.map(|u| u.0) == att.user_id)
            || quiz_access::grants(perm, id, user, None, "grade").await?),
        _ => Ok(false),
    }
}

/// Supply the submitter, observer and peer-review facts used by
/// Attachment#can_read_through_assignment? for this viewer. The policy
/// already knows about the uploader, graders and download locks.
pub async fn load_assignment_access(
    pool: &canvas_db::PgPool,
    facts: &mut Facts,
    id: i64,
    viewer: Option<UserId>,
) -> Result<(), Fallback> {
    let Some(uid) = viewer else { return Ok(()) };
    let Some(attachment) = facts.files.attachments.get(&id) else { return Ok(()) };
    let FileContext::Assignment(aid) = attachment.context else { return Ok(()) };
    let Some(assignment) = facts.coursework.assignments.get(&aid) else { return Ok(()) };
    if attachment.user_id == Some(uid) || facts.files.assignment_submission_attachments.contains_key(&(id, uid)) {
        return Ok(());
    }
    let visible = fdb::assignment_attachment_visible(
        pool, aid, assignment.course_id.0, id, uid.0, assignment.published() && assignment.peer_reviews,
    ).await?;
    facts.files.assignment_submission_attachments.insert((id, uid), visible);
    Ok(())
}

pub async fn check_attachment_access(
    pool: &canvas_db::PgPool,
    perm: &mut FilePerm<'_>,
    att: &AttachmentRow,
    viewer: Option<i64>,
    verifier: Option<&str>,
    location: Option<&str>,
    access_type: &str,
    domain_root: AccountId,
    now: NaiveDateTime,
) -> Result<bool, Fallback> {
    // `access_via_location?`: `AttachmentAssociation.verify_access(location, ...)`
    if let Some(loc) = location.filter(|_| matches!(access_type, "read" | "download")) {
        if verifier::via_location(perm, att, loc, viewer.map(UserId)).await? {
            return Ok(true);
        }
    }
    // `params[:verifier] && !params[:location]`
    if let Some(v) = verifier.filter(|s| !s.is_empty() && location.is_none()) {
        let disable_uuid = perm
            .ask(|p| p.feature_enabled(domain_root, "disable_file_verifier_access"))
            .await?;
        if !disable_uuid {
            if let Some(ref au) = att.uuid {
                if au == v {
                    return Ok(true);
                }
                if v.len() == au.len() && fdb::related_attachment_has_uuid(pool, att, v).await? {
                    return Ok(true);
                }
            }
        }
        if v.contains('.') && verifier::grants(perm, att, v, access_type).await? {
            return Ok(true);
        }
    }
    if perm.facts.files.submission_associated_attachments.contains(&att.id) {
        let sub_ids = fdb::submission_ids_for_attachment(pool, att.id).await?;
        // AttachmentHelper#access_allowed checks each associated submission
        // before falling through to the attachment's own policy. A user's
        // upload need not belong to the course where it was submitted.
        let mut probe = Facts::default();
        let cw = canvas_policy::coursework_facts::CourseworkScope { submissions: sub_ids, ..Default::default() };
        canvas_policy::coursework_facts::load(pool, &mut probe, &cw).await?;
        let subs = &probe.coursework.submissions;
        let mut facts = load_files(pool, &FilesScope {
            users: subs.values().map(|s| s.user_id).chain(viewer.map(UserId)).collect(),
            courses: subs.values().map(|s| s.course_id).chain(probe.coursework.assignments.values().map(|a| a.course_id)).collect(),
            accounts: perm.env.site_admin_id.map(AccountId).into_iter().chain(Some(domain_root)).collect(),
            ..Default::default()
        }).await?;
        facts.coursework = probe.coursework;
        let granted = perm.flags.settle(&perm.env, |features| {
            let p = Policy::new(&facts, features, now);
            facts.coursework.submissions.values().any(|s| p.grants(s, viewer.map(UserId), access_type))
        }).await.map_err(crate::api::raised::db_err)?;
        if granted {
            return Ok(true);
        }
    }
    if matches!(att.context_type.as_deref(), Some("AssessmentQuestion" | "Quizzes::Quiz" | "Quizzes::QuizSubmission")) {
        return quiz_attachment_access(perm, att, viewer.map(UserId), access_type).await;
    }
    if att.context_type.as_deref() == Some("Assignment") {
        load_assignment_access(pool, &mut perm.facts, att.id, viewer.map(UserId)).await?;
    }
    let ok = perm
        .ask(|p| {
            p.facts
                .files
                .attachments
                .get(&att.id)
                .is_some_and(|pa| p.grants(pa, viewer.map(UserId), access_type))
        })
        .await?;
    Ok(ok)
}

pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(b) = u8::from_str_radix(hex, 16) {
                    out.push(b);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn default_canvas_host() -> String {
    if let Ok(h) = std::env::var("RAILS_HOST_WITH_PORT") {
        if !h.is_empty() {
            return h;
        }
    }
    "localhost".to_string()
}

pub use crate::api::format::browser_like_accept;
