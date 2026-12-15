//! `GET /courses/:course_id/files/:id` as HTML (`files#show` -> `render_attachment`,
//! `files/show.html.erb`) for course files the viewer can read and download.
//!
//! Media, Canvadocs, files locked by module prerequisites and `study_assist`
//! go to Rails.

use axum::extract::{Path, Request, State};
use axum::http::HeaderValue;
use axum::response::Response;
use canvas_db::files_store as fdb;
use canvas_policy::files_facts::{AttachmentLock, FilesScope};
use canvas_policy::ids::AccountId;

use super::{FilePerm, check_attachment_access, google_docs_previewable, parse_numeric_id, viewer_id};
use crate::AppState;
use crate::api::{Call, Encoding, Fallback};
use crate::page::{self, CourseShell, Crumb, Page, Req, Shell};
use crate::redirect::html_escape as h;

pub(super) async fn course_file_show_html(
    State(app): State<AppState>,
    Path((cid, fid)): Path<(String, String)>,
    req: Request,
) -> Response {
    if super::inline_view::handles(&req) {
        return super::inline_view::dispatch(app, req, Some(("Course", cid)), fid).await;
    }
    let origin = req.headers().get(axum::http::header::ORIGIN).cloned();
    let headers = req.headers().clone();
    let mut res = page::serve(app, req, move |r| show_page(r, cid, fid, headers)).await;
    // `open_limited_cors` runs before the action
    if res.extensions().get::<crate::proxy::Proxied>().is_none() {
        super::apply_limited_cors(res.headers_mut(), origin.as_ref());
    }
    res
}

/// `GET /groups/:group_id/files/:id`: the inline ping, JSON preview and
/// download forms; the HTML page isn't ported.
pub(super) async fn group_file_show(
    State(app): State<AppState>,
    Path((gid, fid)): Path<(String, String)>,
    req: Request,
) -> Response {
    if super::inline_view::handles(&req) {
        return super::inline_view::dispatch(app, req, Some(("Group", gid)), fid).await;
    }
    let (parts, body) = req.into_parts();
    crate::proxy::forward_parts(&app, parts, body, "files#show HTML in a group").await
}

/// `GET /users/:user_id/files/:id` as HTML, for the owner.
pub(super) async fn user_file_show_html(
    State(app): State<AppState>,
    Path((uid, fid)): Path<(String, String)>,
    req: Request,
) -> Response {
    if super::inline_view::handles(&req) {
        return super::inline_view::dispatch(app, req, Some(("User", uid)), fid).await;
    }
    let origin = req.headers().get(axum::http::header::ORIGIN).cloned();
    let headers = req.headers().clone();
    let mut res = page::serve(app, req, move |r| show_page_in(r, Owner::User, uid, fid, headers)).await;
    // `open_limited_cors` runs before the action
    if res.extensions().get::<crate::proxy::Proxied>().is_none() {
        super::apply_limited_cors(res.headers_mut(), origin.as_ref());
    }
    res
}

#[derive(Clone, Copy, PartialEq)]
enum Owner {
    Course,
    User,
}

/// What the view needs, read while the request is borrowed as a [`Call`].
struct View {
    att: fdb::AttachmentRow,
    cid: i64,
    owner: Owner,
    verifier: Option<String>,
    /// Inline content: the files domain URL its iframe loads.
    iframe: Option<String>,
    /// Canvadocs signed session URL when `attachment.canvadocable?` is true.
    canvadoc_url: Option<String>,
    /// A Google Docs previewable file in a module: viewing it is a module read.
    module_read: bool,
    /// `locked_for?`: the view explains the lock, with a 403.
    lock: Option<Locked>,
    /// `@show_study_assist`: the course's enabled study tools.
    study: Option<Vec<&'static str>>,
}

/// Deferred module-prerequisite / sequential-progress evaluation, run only
/// after `Shell::load` and `CourseShell::load` succeed so no fallback can
/// follow a `context_module_progressions` write.
struct ModuleEval {
    att: fdb::AttachmentRow,
    cid: i64,
    owner: Owner,
    verifier: Option<String>,
    iframe: Option<String>,
    inline_redirect: Option<String>,
    canvadoc_url: Option<String>,
    module_read: bool,
    /// The module item tags, per course.
    tags: Vec<(i64, Vec<crate::routes::modules::progression::ItemTag>)>,
    initial_lock: AttachmentLock,
    study: Option<Vec<&'static str>>,
}

enum Locked {
    /// `@attachment.folder.locked?`: the folder's name.
    Folder(String),
    Item(AttachmentLock),
}

pub(super) async fn locked_download(
    req: Req,
    context: Option<(&'static str, i64)>,
    id: i64,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    match context {
        Some(("Course", cid)) => show_page_in(req, Owner::Course, cid.to_string(), id.to_string(), headers).await,
        Some(("User", uid)) => show_page_in(req, Owner::User, uid.to_string(), id.to_string(), headers).await,
        _ => bare_file_show_html(req, id.to_string(), headers).await,
    }
}

async fn show_page(req: Req, raw_cid: String, raw_id: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    show_page_in(req, Owner::Course, raw_cid, raw_id, headers).await
}

async fn show_page_in(
    req: Req,
    owner: Owner,
    raw_cid: String,
    raw_id: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    show_page_in_opts(req, owner, raw_cid, raw_id, false, &headers).await
}

async fn show_page_in_opts(
    req: Req,
    owner: Owner,
    raw_cid: String,
    raw_id: String,
    lookup_by_id: bool,
    headers: &axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format } = req;
    let call = Call { origin: format!("{scheme}://{host}"), ctx, params, enc: Encoding::default() };
    let view = load(&call, owner, &raw_cid, &raw_id, &fullpath, lookup_by_id).await;
    let module_item = call.params.has("module_item_id");
    if let Ok(Loaded::Redirect { url, att, module_read }) = &view {
        let mut res = crate::redirect::found(url);
        let h = res.headers_mut();
        h.insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
        h.insert("cache-control", HeaderValue::from_static("no-store"));
        h.insert("pragma", HeaderValue::from_static("no-cache"));
        return finish_page(&call.ctx, att, *module_read, module_item, res).await;
    }
    let Call { ctx, params, .. } = call;
    let mut req = Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format };
    match view? {
        Loaded::Page(v) => {
            req.ctx.localized = true;
            let (att, module_read) = (v.att.clone(), v.module_read);
            let shell = page_shell(&req, owner).await?;
            let ctx = match v.owner {
                Owner::Course => Some(CourseShell::load(&req, &shell, v.cid, &[]).await?),
                Owner::User => None,
            };
            let zone = if v.lock.is_some() { Some(shell.zone()?) } else { None };
            let res = render(&req, &shell, ctx, zone, v).await?;
            return finish_page(&req.ctx, &att, module_read, module_item, res).await;
        }
        Loaded::NeedsModuleEval(ev) => {
            req.ctx.localized = true;
            let pool = req.ctx.app.db.default_pool();
            let shell = page_shell(&req, owner).await?;
            let ctx = match ev.owner {
                Owner::Course => Some(CourseShell::load(&req, &shell, ev.cid, &[]).await?),
                Owner::User => None,
            };
            let zone = shell.zone()?;
            let viewer = req.ctx.login.as_ref().map(|l| l.user.id);
            let locked_by_module = match viewer {
                Some(uid) => {
                    let mut all = true;
                    for (course_id, tags) in &ev.tags {
                        let locks = crate::routes::modules::progression::gated_tag_locks_including_pending(
                            &req.ctx,
                            *course_id,
                            uid,
                            tags,
                            true,
                        )
                        .await
                        .map_err(Fallback::after_write)?;
                        all &= tags.iter().all(|t| locks.get(&t.tag_id).copied().unwrap_or(true));
                    }
                    all
                }
                None => true,
            };
            if !locked_by_module && let Some(url) = ev.inline_redirect {
                let mut res = crate::redirect::found(&url);
                let h = res.headers_mut();
                h.insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
                h.insert("cache-control", HeaderValue::from_static("no-store"));
                h.insert("pragma", HeaderValue::from_static("no-cache"));
                return finish_page(&req.ctx, &ev.att, ev.module_read, module_item, res).await;
            }
            let lock = if locked_by_module {
                let folder_locked = match ev.att.folder_id {
                    Some(fid) => fdb::folder_by_id(pool, fid)
                        .await
                        .map_err(Fallback::after_write)?
                        .filter(|f| f.locked.unwrap_or(false))
                        .map(|f| f.name.unwrap_or_default()),
                    None => None,
                };
                match folder_locked {
                    Some(name) => Some(Locked::Folder(name)),
                    None => Some(Locked::Item(ev.initial_lock)),
                }
            } else {
                None
            };
            let is_locked = lock.is_some();
            let (att, module_read) = (ev.att.clone(), ev.module_read);
            let view = View {
                att: ev.att,
                cid: ev.cid,
                owner: ev.owner,
                verifier: ev.verifier,
                iframe: if is_locked { None } else { ev.iframe },
                canvadoc_url: ev.canvadoc_url,
                module_read,
                lock,
                study: ev.study,
            };
            let res = render(&req, &shell, ctx, Some(zone), view)
                .await
                .map_err(Fallback::after_write)?;
            return finish_page(&req.ctx, &att, !is_locked && module_read, module_item, res).await;
        }
        Loaded::NotFound(context) => not_found(&req, context).await,
        Loaded::Redirect { .. } => unreachable!(),
        Loaded::DeletedNoContext { att, owner } => deleted_file(&mut req, headers, DeletedIn::NothingUnderUser(owner), &att).await,
        Loaded::NoContext { att, redirect } => no_context_response(&req.ctx, &att, redirect, module_item).await,
        Loaded::Deleted { att, cid } => {
            let ctx = match owner {
                Owner::Course => DeletedIn::Course(cid),
                Owner::User => DeletedIn::User(cid),
            };
            deleted_file(&mut req, headers, ctx, &att).await
        }
    }
}

/// `files#show` as HTML with `@context` nil for any viewer (a route whose
/// `get_context` finds nothing): `Attachment.find`, the deleted-file
/// answers, `access_allowed`, then [`no_context_view`].
pub(super) async fn no_context_show(call: Call, parts: &axum::http::request::Parts, raw_id: &str, fullpath: &str) -> Result<Response, Fallback> {
    contextless_page(call, parts, raw_id, fullpath, None).await
}

pub(super) async fn contextless_page(
    call: Call,
    parts: &axum::http::request::Parts,
    raw_id: &str,
    fullpath: &str,
    question: Option<i64>,
) -> Result<Response, Fallback> {
    let at = crate::page::error_pages::ErrorAt {
        ctx: question.map(|id| ("AssessmentQuestion", id)),
        no_context: question.is_none(), tab: Some("files"), robots_noindex: true, ..Default::default()
    };
    let id = crate::api::find::find_id(raw_id)?.ok_or_else(|| Fallback::not_found_at(at))?;
    let pool = call.ctx.app.db.default_pool();
    let att = match question.filter(|_| call.ctx.login.is_some()) {
        Some(aq) => fdb::attachment_or_replacement(pool, "AssessmentQuestion", aq, id).await?,
        None => fdb::attachment_by_id(pool, id).await?,
    }.ok_or_else(|| Fallback::not_found_at(at))?;
    if att.file_state.as_deref() == Some("deleted") {
        let image_preview = call.params.get("preview").is_some_and(|v| !v.is_empty())
            && canvas_serializers::attachment::mime_class(att.content_type.as_deref()) == "image";
        let mut req = Req::from_parts(call.ctx, parts);
        return deleted_file_as(&mut req, &parts.headers, question.map_or(DeletedIn::Nothing, DeletedIn::Question), &att, false, image_preview).await;
    }
    let viewer = viewer_id(&call);
    let domain_root = AccountId(call.ctx.domain_root_account.id);
    let now = call.ctx.clock.now_naive();
    let grant = super::safe_domain::grant(&call, att.id).await?;
    let mut perm = grant.permissions(&call, att.id).await?;
    if !grant.read && !check_attachment_access(pool, &mut perm, &att, viewer.or(grant.user), call.params.get("verifier"), call.params.get("location"), "read", domain_root, now).await? {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt { js_env_from_view: true, login_no_store: true, ..at }));
    }
    let canvadocs_on = fdb::canvadocs_plugin_enabled(pool).await?;
    let inline = is_inline_content(&att);
    let module_item = call.params.has("module_item_id");
    let Loaded::NoContext { att, redirect } = no_context_view(&call, &mut perm, att, fullpath, inline, canvadocs_on).await? else {
        unreachable!()
    };
    no_context_response(&call.ctx, &att, redirect, module_item).await
}

/// [`Loaded::NoContext`]'s answer.
async fn no_context_response(ctx: &crate::ctx::Ctx, att: &fdb::AttachmentRow, redirect: Option<String>, module_item: bool) -> Result<Response, Fallback> {
    let res = match redirect {
        Some(url) => {
            let mut res = crate::redirect::found(&url);
            let h = res.headers_mut();
            h.insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
            h.insert("cache-control", HeaderValue::from_static("no-store"));
            h.insert("pragma", HeaderValue::from_static("no-cache"));
            res
        }
        None => {
            // the view raises after `ensure_media_object`, with `@context` nil
            ensure_media_object(ctx, att).await?;
            crate::after_write::note_no_context();
            let at = crate::page::error_pages::ErrorAt {
                no_context: true,
                tab: Some("files"),
                robots_noindex: true,
                js_env_from_view: true,
                ..Default::default()
            };
            return Err(crate::after_write::page_exception(
                crate::after_write::RubyError {
                    class: "ActionView::Template::Error",
                    message: "undefined method 'id' for nil caused by undefined method 'id' for nil".into(),
                },
                at,
            ));
        }
    };
    finish_page(ctx, att, false, module_item, res).await
}

/// The layout: a user's files page also renders for nobody logged in (a
/// verifier or public file grants read).
async fn page_shell(req: &Req, owner: Owner) -> Result<Shell, Fallback> {
    if owner == Owner::User && req.ctx.login.is_none() {
        return Shell::load_anonymous(req).await;
    }
    Shell::load(req).await
}

/// Commit the view effects only once the page or redirect is ready.
async fn finish_page(
    ctx: &crate::ctx::Ctx,
    att: &fdb::AttachmentRow,
    module_read: bool,
    module_item: bool,
    res: Response,
) -> Result<Response, Fallback> {
    ensure_media_object(ctx, att).await.map_err(Fallback::after_write)?;
    if module_read {
        super::preview_module_read(ctx, att, ctx.login.as_ref().map(|l| l.user.id))
            .await
            .map_err(Fallback::after_write)?;
    }
    if module_item {
        log_course_attachment_access(ctx, att).await.map_err(Fallback::after_write)?;
    }
    Ok(res)
}

pub(super) async fn log_course_attachment_access(ctx: &crate::ctx::Ctx, att: &fdb::AttachmentRow) -> Result<(), Fallback> {
    let Some(login) = &ctx.login else { return Ok(()) };
    if att.context_type.as_deref() != Some("Course") {
        return Ok(());
    }
    let Some(cid) = att.context_id else { return Ok(()) };
    let pool = ctx.app.db.default_pool();
    let me = login.user.id;
    // `@context_membership`: the viewer's enrollment in the page's course
    let membership = canvas_db::courses_rows::first_course_enrollment_type(pool, cid, me).await?;
    canvas_db::users_file_access::log_file_access(pool, me, att, membership.as_deref(), ctx.clock.now_naive()).await?;
    Ok(())
}

/// `rescue_action_in_public` for RecordNotFound: `shared/errors/404_message`
/// in the layout (404s write no ErrorReport).
async fn not_found(req: &Req, context: Option<(Owner, i64)>) -> Result<Response, Fallback> {
    let shell = match req.ctx.login {
        Some(_) => Shell::load(req).await?,
        None => Shell::load_anonymous(req).await?,
    };
    let mut p = Page {
        title: Some("Page Not Found".into()),
        js_bundles: vec!["not_found_index"],
        css_bundles: vec!["not_found_index"],
        // FilesController's `before_action { |c| c.active_tab = "files" }`
        active_tab: Some("files".into()),
        content: "<div>\n  <div id=\"not_found_root\"></div>\n\n<div class=\"ic-Error-page\">\n  <h1>Page Not Found</h1>\n</div>\n</div>".into(),
        ..Default::default()
    };
    // `js_env(SENTRY_BOOT_MESSAGE: ...) if ActionController::InvalidAuthenticityToken` (always true)
    p.env.insert("SENTRY_BOOT_MESSAGE".into(), serde_json::json!("Invalid authenticity token on post"));
    // `get_context` found the course (`Course.active`) before the file lookup raised
    let pool = req.ctx.app.db.default_pool();
    let active = match context {
        Some((Owner::Course, cid)) => canvas_db::page_env_store::course_env(pool, cid).await?.filter(|c| c.workflow_state != "deleted").map(|_| cid),
        _ => None,
    };
    if let Some((Owner::User, uid)) = context {
        // `get_context` found the user: `@context` with no `ContextEnv`
        if let Some(user) = fdb::find_user(pool, uid).await? {
            p.context_asset = Some(format!("user_{uid}"));
            p.context_in_env = true;
            p.context_features = Some([false, false]);
            // `js_env`'s `current_context` needs a `@current_user` who can read the user
            if let Some(login) = &req.ctx.login {
                let me = login.user.id;
                let url = if me == uid {
                    Some(format!("{}/about/{uid}", shell.base_url))
                } else {
                    viewer_reads_user(&req.ctx, me, uid).await?.then(|| format!("{}/users/{uid}", shell.base_url))
                };
                if let Some(url) = url {
                    p.user_current_context = Some(serde_json::json!({
                        "id": uid.to_string(),
                        "name": user.name,
                        "type": "User",
                        "url": url,
                    }));
                }
            }
        }
    }
    if let Some(cid) = active {
        let ctx = CourseShell::load(req, &shell, cid, &[]).await?;
        p.context_in_env = true;
        // `STUDENT_VIEW_PAGES["files#show"]` is nil: no tab to check
        p.student_view_button = ctx.can("use_student_view").then(|| format!("/courses/{cid}/student_view/1"));
        p = ctx.page(p);
        // `render_rescue_action` clears the crumbs; the course menu stays
        p.crumbs.clear();
        p.crumb_ids.clear();
    }
    let mut res = page::render(req, &shell, p).await?;
    *res.status_mut() = axum::http::StatusCode::NOT_FOUND;
    // the rescue skips `cache_buster`
    let h = res.headers_mut();
    h.insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
    h.insert("cache-control", HeaderValue::from_static("no-cache"));
    h.remove("pragma");
    Ok(res)
}

enum Loaded {
    Page(View),
    NeedsModuleEval(Box<ModuleEval>),
    /// No such file in the context, the `@context` it rendered in.
    NotFound(Option<(Owner, i64)>),
    /// Inline content off to the safe files domain, which sends the browser back with `fd_cookie_set`.
    Redirect { url: String, att: Box<fdb::AttachmentRow>, module_read: bool },
    /// A deleted file, the viewer logged in (`cid`: the context's id).
    Deleted { att: Box<fdb::AttachmentRow>, cid: i64 },
    /// A deleted file with `@context` nil.
    /// `owner`: the route's user, whose crumb `get_context` already added.
    DeletedNoContext { att: Box<fdb::AttachmentRow>, owner: i64 },
    /// `render_attachment` with `@context` nil: `files/show` raises on
    /// `context_url(nil, ...)` unless inline content goes to the files domain.
    NoContext { att: Box<fdb::AttachmentRow>, redirect: Option<String> },
}

/// `Attachment#inline_content?`.
fn is_inline_content(att: &fdb::AttachmentRow) -> bool {
    let ct = att.content_type.as_deref().unwrap_or("");
    let fname = att.filename.as_deref().unwrap_or("");
    ct.starts_with("text") || fname.ends_with(".html") || fname.ends_with(".htm") || fname.ends_with(".swf")
}

/// `render_attachment` for a readable file with `@context` nil (nobody logged
/// in): a locked file or any file the view renders raises in `files/show`'s
/// first `context_url(@context, ...)`; inline content (not Canvadocs) first
/// goes to the safer files domain, with no relative context.
async fn no_context_view(
    call: &Call,
    perm: &mut FilePerm<'_>,
    att: fdb::AttachmentRow,
    fullpath: &str,
    inline_content: bool,
    canvadocs_on: bool,
) -> Result<Loaded, Fallback> {
    let domain_root = AccountId(call.ctx.domain_root_account.id);
    let canvadocable = canvadocs_on && {
        let pool = call.ctx.app.db.default_pool();
        let for_sub = match att.folder_id {
            Some(fid) => !fdb::canvadoc_submission_folder_ids(pool, &[fid]).await?.is_empty(),
            None => false,
        };
        let iwork = perm.ask(|p| p.feature_enabled(domain_root, "docviewer_enable_iwork_files")).await?;
        canvas_serializers::attachment::is_canvadocable(att.content_type.as_deref(), for_sub, iwork)
    };
    let lock: Option<AttachmentLock> =
        perm.ask(|p| p.facts.files.attachments.get(&att.id).and_then(|pa| p.attachment_locked_for(pa, None, true))).await?;
    let locked = lock.is_some();
    let mut redirect = None;
    if !locked && inline_content && !canvadocable && !call.params.has("fd_cookie_set") {
        let files_domain = perm.facts.accounts.get(&domain_root).and_then(|a| a.settings.str("files_domain"));
        if let Some(h) = super::safe_domain::safer_domain(call, files_domain)? {
            let query = fullpath.split_once('?').map(|(_, q)| q).unwrap_or("");
            let return_url = format!("{}{fullpath}{}fd_cookie_set=1", call.origin, if query.is_empty() { "?" } else { "&" });
            redirect = Some(
                super::safe_domain::safe_domain_file_url(
                    call,
                    super::safe_domain::SafeUrl {
                        att: &att,
                        permission: Some(&["read"]),
                        fallback: None,
                        download: false,
                        return_url: Some(return_url),
                        relative: None,
                        fullpath,
                        host: &h,
                        include_verifier: false,
                    },
                )
                .await?,
            );
        }
    }
    Ok(Loaded::NoContext { att: Box::new(att), redirect })
}

async fn load(
    call: &Call,
    owner: Owner,
    raw_cid: &str,
    raw_id: &str,
    fullpath: &str,
    lookup_by_id: bool,
) -> Result<Loaded, Fallback> {
    let mut cid = parse_numeric_id(raw_cid)?;
    let viewer = viewer_id(call);
    let pool = call.ctx.app.db.default_pool();
    // `get_context(user_scope: merged_user_scope)` for another user's files
    let other_user = owner == Owner::User && viewer != Some(cid);
    let merged = if other_user {
        match fdb::user_active_or_merged(pool, cid).await? {
            None => return Ok(Loaded::NotFound(None)),
            Some(deleted) => deleted,
        }
    } else {
        false
    };
    let id = match parse_numeric_id(raw_id) {
        // `find` casts the id with `String#to_i`: no leading digits is 0,
        // which no row has
        Err(_) if crate::api::paginate::ruby_to_i(raw_id) <= 0 => {
            return Ok(Loaded::NotFound(Some((owner, cid))));
        }
        id => id?,
    };
    if merged {
        // `context_for_file_after_user_merge`: the merged-into user holding the file
        if let Some(uid) = fdb::user_after_merge_for_file(pool, cid, id).await? {
            cid = uid;
        }
    }
    let verifier = call.params.get("verifier").filter(|v| !v.is_empty()).map(str::to_string);
    let kind = if owner == Owner::User { "User" } else { "Course" };
    let att_opt = if lookup_by_id || (owner == Owner::User && (viewer.is_none() || viewer == Some(cid))) {
        fdb::attachment_by_id(pool, id).await?
    } else {
        match fdb::attachment_or_replacement(pool, kind, cid, id).await? {
            Some(a) if a.file_state.as_deref() == Some("deleted") => Some(replaced_by_path(pool, kind, cid, &a).await?.unwrap_or(a)),
            other => other,
        }
    };
    let Some(att) = att_opt else {
        // `attachment_or_replacement` raises RecordNotFound: the 404 page
        return Ok(Loaded::NotFound(Some((owner, cid))));
    };
    // nobody logged in: `@context = nil` unless the file is the user's
    let no_context = owner == Owner::User
        && viewer.is_none()
        && (att.context_type.as_deref() != Some("User") || att.context_id != Some(cid));
    if att.file_state.as_deref() == Some("deleted") {
        if no_context {
            return Ok(Loaded::DeletedNoContext { att: Box::new(att), owner: cid });
        }
        return Ok(Loaded::Deleted { att: Box::new(att), cid });
    }
    let ct = att.content_type.as_deref().unwrap_or("");
    let inline_content = is_inline_content(&att);
    // the view embeds a Flash file from the files domain, inline or not
    let flash = ct == "application/x-shockwave-flash";
    // `%r{\Avideo/|audio/}`
    let media = ct.starts_with("video/") || ct.contains("audio/");
    let domain_root = AccountId(call.ctx.domain_root_account.id);
    let canvadocs_on = fdb::canvadocs_plugin_enabled(pool).await?;
    let services = canvas_db::accounts::layout(pool, domain_root.0).await?.and_then(|a| a.allowed_services);
    let now = call.ctx.clock.now_naive();
    let grant = super::safe_domain::grant(call, att.id).await?;
    let mut perm = grant.permissions(call, att.id).await?;
    if !grant.read && !check_attachment_access(pool, &mut perm, &att, viewer.or(grant.user), verifier.as_deref(), call.params.get("location"), "read", domain_root, now).await? {
        // `authorized_action`'s `render_unauthorized_action`
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
            ctx: (!no_context).then_some((kind, cid)),
            no_context,
            tab: Some("files"),
            robots_noindex: true,
            js_env_from_view: true,
            login_no_store: true,
            ..Default::default()
        }));
    }
    if no_context {
        return no_context_view(call, &mut perm, att, fullpath, inline_content, canvadocs_on).await;
    }
    let canvadoc_url = if canvadocs_on {
        let for_sub = match att.folder_id {
            Some(fid) => !fdb::canvadoc_submission_folder_ids(pool, &[fid]).await?.is_empty(),
            None => false,
        };
        let iwork = perm
            .ask(|p| p.feature_enabled(domain_root, "docviewer_enable_iwork_files"))
            .await?;
        if canvas_serializers::attachment::is_canvadocable(att.content_type.as_deref(), for_sub, iwork) {
            let key = call.ctx.app.encryption_keys.current().as_str();
            let shard = canvas_db::default_shard_id(pool).await?;
            let user_gid = viewer.map(|v| shard * 10_000_000_000_000 + v);
            let mut entries = serde_json::Map::new();
            entries.insert("anonymous_instructor_annotations".into(), serde_json::Value::Null);
            entries.insert("enable_annotations".into(), serde_json::Value::Null);
            entries.insert("submission_id".into(), serde_json::Value::Null);
            Some(canvas_serializers::attachment::canvadoc_session_url(
                entries,
                user_gid,
                att.id,
                key,
                call.params.get("access_token"),
            ))
        } else {
            None
        }
    } else {
        None
    };
    // `context_module_action(@current_user, :read)` only matters for a file in a module
    let module_read = (media || canvadoc_url.is_some() || google_docs_previewable(services.as_deref(), ct))
        && fdb::attachment_has_module_tags(pool, att.id).await?;
    let inline_content = inline_content && canvadoc_url.is_none();
    // `locked_for?(@current_user, check_policies: true)`
    let me = viewer.map(canvas_policy::ids::UserId);
    let lock = perm
        .ask(|p| p.facts.files.attachments.get(&att.id).and_then(|pa| p.attachment_locked_for(pa, me, true)))
        .await?;
    let complex_lock = if matches!(lock, Some(AttachmentLock::ContextModule { complex: true, .. })) {
        lock.clone()
    } else {
        None
    };
    // `@attachment.folder.locked?` picks the view's message
    let folder_locked = match att.folder_id {
        Some(fid) if lock.is_some() && complex_lock.is_none() => perm
            .ask(|p| p.facts.files.folders.get(&fid).is_some_and(|f| p.folder_locked(f)))
            .await?
            .then_some(fid),
        _ => None,
    };
    let lock = match (lock, folder_locked) {
        (None, _) => None,
        (Some(_), Some(fid)) => {
            let name = fdb::folder_by_id(pool, fid).await?.and_then(|f| f.name).unwrap_or_default();
            Some(Locked::Folder(name))
        }
        (Some(l), None) => Some(Locked::Item(l)),
    };
    if complex_lock.is_none() && owner == Owner::User && (!(inline_content || flash) || lock.is_some()) {
        return Ok(Loaded::Page(View { att, cid, owner, verifier, iframe: None, canvadoc_url, module_read, lock, study: None }));
    }
    let course = if owner == Owner::User {
        None
    } else {
        match canvas_flags::Target::load(&perm.env, canvas_db::feature_flags::ContextRef::Course(cid))
            .await
            .map_err(crate::api::raised::db_err)?
        {
            Some(c) => Some(c),
            None => return Ok(Loaded::NotFound(None)),
        }
    };
    // `@context.feature_enabled?(:study_assist) && @context.user_is_student?(@current_user)`
    let mut study = None;
    if let (Some(course), Some(me)) = (&course, viewer) {
        if perm.env.feature_enabled(course, "study_assist").await.map_err(crate::api::raised::db_err)?
            && canvas_db::page_env_store::course_env(pool, cid).await?.is_some_and(|c| c.workflow_state == "available")
            && canvas_db::courses_self_enroll::user_is_student(pool, cid, me, false).await?
        {
            // `study_assist_enabled_tools`
            let mut tools = Vec::new();
            for (flag, label) in [
                ("study_assist_summarize", "Summarize"),
                ("study_assist_quiz_me", "Quiz me"),
                ("study_assist_flashcards", "Flashcards"),
            ] {
                if perm.env.feature_enabled(course, flag).await.map_err(crate::api::raised::db_err)? {
                    tools.push(label);
                }
            }
            study = Some(tools);
        }
    }
    if complex_lock.is_none() && lock.is_some() {
        // `render :show, status: :forbidden`, before the files domain redirect
        return Ok(Loaded::Page(View { att, cid, owner, verifier, iframe: None, canvadoc_url, module_read, lock, study }));
    }
    let (iframe, inline_redirect) = if inline_content || flash {
        let files_domain = perm.facts.accounts.get(&domain_root).and_then(|a| a.settings.str("files_domain"));
        let safer = super::safe_domain::safer_domain(call, files_domain)?;
        let prefix = if owner == Owner::User { "users" } else { "courses" };
        let ctx_matches = att.context_type.as_deref() == Some(kind) && att.context_id == Some(cid);
        let relative = ctx_matches.then_some((prefix, cid));
        match safer {
            Some(h) if inline_content && !call.params.has("fd_cookie_set") => {
                let query = fullpath.split_once('?').map(|(_, q)| q).unwrap_or("");
                let return_url = format!("{}{fullpath}{}fd_cookie_set=1", call.origin, if query.is_empty() { "?" } else { "&" });
                let url = super::safe_domain::safe_domain_file_url(
                    call,
                    super::safe_domain::SafeUrl {
                        att: &att,
                        permission: Some(&["read"]),
                        fallback: None,
                        download: false,
                        return_url: Some(return_url),
                        relative,
                        fullpath,
                        host: &h,
                        include_verifier: false,
                    },
                )
                .await?;
                (None, Some(url))
            }
            // the files domain set its cookie: render the iframe onto it
            _ => {
                let mut download = format!("/{prefix}/{cid}/files/{}/download?download_frd=1", att.id);
                if let Some(v) = &verifier {
                    download.push_str(&format!("&verifier={}", urlencode(v)));
                }
                let src = super::safe_domain::safe_domain_file_url(
                    call,
                    super::safe_domain::SafeUrl {
                        att: &att,
                        permission: None,
                        fallback: Some(download),
                        download: false,
                        return_url: None,
                        relative,
                        fullpath,
                        host: &super::safe_domain::file_host(call),
                        include_verifier: true,
                    },
                )
                .await?;
                (Some(src), None)
            }
        }
    } else {
        (None, None)
    };
    if let Some(initial_lock) = complex_lock {
        let tags = perm.facts.files.attachment_module_tags.get(&att.id).map(Vec::as_slice).unwrap_or(&[]);
        let mut items: Vec<(i64, Vec<crate::routes::modules::progression::ItemTag>)> = Vec::new();
        for t in tags {
            let item = crate::routes::modules::progression::ItemTag {
                tag_id: t.tag_id,
                context_module_id: t.module_id,
                position: t.position,
            };
            match items.iter_mut().find(|(c, _)| *c == t.course_id.0) {
                Some((_, list)) => list.push(item),
                None => items.push((t.course_id.0, vec![item])),
            }
        }
        return Ok(Loaded::NeedsModuleEval(Box::new(ModuleEval {
            att,
            cid,
            owner,
            verifier,
            iframe,
            inline_redirect,
            canvadoc_url,
            module_read,
            tags: items,
            initial_lock,
            study,
        })));
    }
    if let Some(url) = inline_redirect {
        return Ok(Loaded::Redirect { url, att: Box::new(att), module_read });
    }
    Ok(Loaded::Page(View { att, cid, owner, verifier, iframe, canvadoc_url, module_read, lock: None, study }))
}

async fn render(
    req: &Req,
    shell: &Shell,
    ctx: Option<CourseShell>,
    zone: Option<crate::routes::calendar::tz::CalTz>,
    v: View,
) -> Result<Response, Fallback> {
    let att = &v.att;
    let name = att.display_name.clone().unwrap_or_default();
    let prefix = if v.owner == Owner::User { "users" } else { "courses" };
    let base = format!("/{prefix}/{}/files/{}", v.cid, att.id);
    let vq = v.verifier.as_deref().map(|x| format!("verifier={}", urlencode(x)));
    let download = match &vq {
        Some(q) => format!("{base}/download?download_frd=1&amp;{q}"),
        None => format!("{base}/download?download_frd=1"),
    };
    let ping_q = vq.as_ref().map(|q| format!("?{q}")).unwrap_or_default();
    let ct = att.content_type.as_deref().unwrap_or("");
    let l = shell.locale.as_str();
    let size = crate::i18n::number_to_human_size(l, att.size.unwrap_or(0));
    let (body, bundle) = if let Some(src) = v.iframe.as_ref().filter(|_| ct == "application/x-shockwave-flash") {
        let src = h(src);
        (
            format!(
                "<object classid=\"clsid:D27CDB6E-AE6D-11cf-96B8-444553540000\" class=\"embedded_swf\">
      <param name=\"movie\" value=\"{src}\" />
      <param name=\"wmode\" value=\"transparent\" />
      <param name=\"salign\" value=\"t\" />
      <param name=\"allowscriptaccess\" value=\"never\" />
      <!--[if !IE]>-->
      <object type=\"application/x-shockwave-flash\" data=\"{src}\" class=\"embedded_swf\">
        <param name=\"wmode\" value=\"transparent\" />
        <param name=\"salign\" value=\"t\" />
        <param name=\"allowscriptaccess\" value=\"never\" />
        <!--<![endif]-->
        <!--[if !IE]>-->
      </object>
      <!--<![endif]-->
    </object>"
            ),
            None,
        )
    } else if let Some(src) = &v.iframe {
        // `js_env.dig(:FEATURES, :disable_iframe_sandbox_file_show)` drops the attribute
        let sandbox = if shell.flag(crate::page::Owner::Root, "disable_iframe_sandbox_file_show") {
            ""
        } else if ct == "text/html" {
            " sandbox=\"allow-same-origin\""
        } else {
            " sandbox=\"allow-scripts allow-same-origin\""
        };
        let file_content = crate::i18n::t_inferred(l, "File Content", &[]);
        (
            format!(
                "<iframe id=\"file_content\"{sandbox} src=\"{}\" style=\"width: 100%; height: 400px;\" title=\"{}\">\n    </iframe>",
                h(src),
                h(&file_content)
            ),
            Some("file"),
        )
    } else if ct.starts_with("image/") {
        (
            format!(
                "<a href=\"{download}\"><img alt=\"{}\" src=\"{download}\" /></a>",
                h(&name)
            ),
            None,
        )
    } else if ct.starts_with("video/") || ct.contains("audio/") {
        // `media_preview_attributes`: `data-#{attr}=#{val} `, unquoted
        let pool = req.ctx.app.db.default_pool();
        let bp_locked = canvas_db::master_courses::attachment_locked_for_preview(pool, att.id).await?;
        let mut attrs = format!(
            "data-attachment_id={} data-bp_locked_attachment={bp_locked} data-type={} data-download_url={base}/download ",
            att.id,
            if ct.contains("video") { "video" } else { "audio" },
        );
        if let Some(m) = att.media_entry_id.as_deref() {
            attrs.push_str(&format!("data-media_entry_id={m} "));
        }
        (format!("<div id=\"media_preview\" {attrs}></div>"), Some("file_preview"))
    } else {
        let cd_attr = match &v.canvadoc_url {
            Some(u) => format!("data-canvadoc_session_url=\"{}\" ", h(u)),
            None => String::new(),
        };
        // `pending_upload? || processing?`
        let processing = if matches!(att.workflow_state.as_deref(), Some("pending_upload" | "processing")) {
            " data-attachment_preview_processing=\"true\""
        } else {
            ""
        };
        (
            format!(
                "<div id=\"doc_preview\" {cd_attr}data-attachment_name=\"{}\" data-attachment_id=\"{}\" data-mimetype=\"{}\" data-attachment_view_inline_ping_url=\"{}://{}{base}/inline_view{ping_q}\"{processing}></div>",
                h(&name),
                att.id,
                h(ct),
                req.scheme,
                req.host
            ),
            Some("file_show"),
        )
    };
    let footer = match v.owner {
        Owner::Course => format!(
            "<div id=\"sequence_footer\" data-course-id=\"{}\" data-asset-id=\"{}\" data-asset-type=\"File\"></div>\n",
            v.cid, att.id
        ),
        Owner::User => String::new(),
    };
    // `render_attachment` sets up study assist before the view's bundles
    let mut js_bundles = Vec::new();
    let mut study_env = serde_json::Map::new();
    let mut action_features = Vec::new();
    if let Some(tools) = &v.study {
        action_features.push(("study_assist", serde_json::json!(true)));
        study_env.insert("COURSE_ID".into(), serde_json::json!(v.cid.to_string()));
        study_env.insert("FILE_ID".into(), serde_json::json!(att.id.to_string()));
        study_env.insert("STUDY_ASSIST_TOOLS".into(), serde_json::json!(tools));
        js_bundles.push("study_assist");
    }
    js_bundles.push("module_sequence_footer");
    let content = if let Some(lock) = &v.lock {
        let msg = match lock {
            Locked::Folder(folder) => h(&format!("The folder \"{folder},\" which includes this file, has been locked.")),
            Locked::Item(l) => {
                let now = req.ctx.clock.now_naive();
                let (info, module) = lock_info(att.id, l, now);
                let course = (v.owner == Owner::Course).then_some(v.cid);
                let module = module.filter(|_| info.unlock_at.is_none());
                if module.as_ref().is_some_and(|m| m != "unpublished") && course.is_some() {
                    // `lock_explanation` adds `js_bundle :prerequisites_lookup`
                    js_bundles.push("prerequisites_lookup");
                }
                let zone = match zone {
                    Some(z) => z,
                    None => shell.zone()?,
                };
                let text = canvas_serializers::locked_for::in_zone(crate::time_parse::to_local(&zone), || {
                    canvas_serializers::locked_for::lock_explanation(&info, "file", course, &shell.base_url, now)
                })
                .map_err(|e| crate::page::error_pages::rust_bug(e.0.into()))?;
                // only the module explanation is html_safe
                if module.is_some() { text } else { h(&text) }
            }
        };
        format!("<div style=\"margin: 10px 50px;\">\n{msg}\n</div>\n{footer}")
    } else {
        let content = format!(
        "<h2>{n}</h2>
<div>
  <span style=\"font-size: 1.2em;\">
    <a download=\"true\" href=\"{download}\">Download {n}</a>
  </span> ({size})
</div>
{body}
{footer}",
        n = h(&name),
    );
        js_bundles.extend(bundle);
        content
    };
    let mut crumbs = vec![
        Crumb::link(crate::i18n::t(l, "crumbs.files", "Files", &[]), format!("/{prefix}/{}/files", v.cid)),
        Crumb::link(name.clone(), base.clone()),
    ];
    let page = match ctx {
        Some(ctx) => {
            // `provide :page_title do ... end` keeps the block's indent and newline
            let title = format!("  {}\n", crate::i18n::join_title(l, &[&name, ctx.course.name.as_deref().unwrap_or("")]));
            // `STUDENT_VIEW_PAGES["files#show"]` is nil: no tab check
            let student_view_button = ctx.can("use_student_view").then(|| format!("/courses/{}/student_view/1", v.cid));
            ctx.page(Page {
                title: Some(title),
                js_bundles,
                crumbs,
                active_tab: Some("files".into()),
                content,
                // the action's `js_env` call for study assist runs before the layout
                js_env_from_view: study_env.is_empty(),
                env: study_env,
                action_features,
                student_view_button,
                ..Page::default()
            })
        }
        None => {
            let me = v.cid;
            let uc = user_context(req, shell, me).await?;
            // the user context's crumb (`add_crumb(@context.short_name, user_url)`),
            // linked when the viewer can read the user
            crumbs.insert(0, match &uc.crumb_url {
                Some(url) => Crumb::link(uc.short_name.clone(), url.clone()),
                None => Crumb::text(uc.short_name.clone()),
            });
            let mut env = serde_json::Map::new();
            // `get_context` makes the owner the context
            if let Some(cc) = uc.current_context.clone() {
                env.insert("current_context".into(), cc);
            }
            if let Some(z) = &uc.zone {
                env.insert("CONTEXT_TIMEZONE".into(), serde_json::json!(z));
            }
            Page {
                title: Some(format!("  {}\n", crate::i18n::join_title(l, &[&name, uc.name.as_deref().unwrap_or("")]))),
                js_bundles,
                crumbs,
                active_tab: Some("files".into()),
                content,
                env,
                context_asset: Some(format!("user_{me}")),
                context_in_env: true,
                js_env_from_view: true,
                extra_features: vec![("canvas_k6_theme", serde_json::json!(false)), ("lti_asset_processor_course", serde_json::json!(false))],
                ..Page::default()
            }
        }
    };
    let mut res = page::render(req, shell, page).await?;
    if v.lock.is_some() {
        *res.status_mut() = axum::http::StatusCode::FORBIDDEN;
    }
    res.headers_mut().insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
    Ok(res)
}

/// A user `@context` as the layout shows it: the crumb, and the
/// `current_context` js_env the viewer's `read`/`read_as_admin` allows.
struct UserContext {
    name: Option<String>,
    short_name: String,
    crumb_url: Option<String>,
    current_context: Option<serde_json::Value>,
    /// `CONTEXT_TIMEZONE`: the user's `time_zone`, when set.
    zone: Option<String>,
}

async fn user_context(req: &Req, shell: &Shell, uid: i64) -> Result<UserContext, Fallback> {
    if uid == shell.user.id && !shell.anonymous {
        // `ApplicationController#user_url`: your own is your profile
        let url = format!("{}/about/{uid}", shell.base_url);
        return Ok(UserContext {
            name: shell.user.name.clone(),
            short_name: shell.user.short_name().to_string(),
            zone: context_zone(shell.user.time_zone.as_deref())?,
            crumb_url: Some(url.clone()),
            current_context: Some(serde_json::json!({
                "id": uid.to_string(),
                "name": shell.user.name.clone(),
                "type": "User",
                "url": url,
            })),
        });
    }
    let pool = req.ctx.app.db.default_pool();
    let user = canvas_db::users::profile(pool, uid).await?.ok_or(Fallback::NOT_FOUND)?;
    let can_read = match req.ctx.login.as_ref() {
        Some(l) => viewer_reads_user(&req.ctx, l.user.id, uid).await?,
        None => false,
    };
    Ok(UserContext {
        name: user.name.clone(),
        short_name: user.short_name().to_string(),
        zone: context_zone(user.time_zone.as_deref())?,
        // `named_context_url(@context, :context_url)` is `only_path`
        crumb_url: can_read.then(|| format!("/users/{uid}")),
        current_context: can_read.then(|| {
            serde_json::json!({
                "id": uid.to_string(),
                "name": user.name.clone(),
                "type": "User",
                "url": format!("{}/users/{uid}", shell.base_url),
            })
        }),
    })
}

pub(super) async fn user_error_page(req: &Req, shell: &Shell, uid: i64, mut p: Page) -> Result<Page, Fallback> {
    let user = user_context(req, shell, uid).await?;
    let crumb = match user.crumb_url {
        Some(url) => Crumb::link(user.short_name, url),
        None => Crumb::text(user.short_name),
    };
    p.crumbs.insert(0, crumb);
    p.user_current_context = user.current_context;
    p.context_asset = Some(format!("user_{uid}"));
    p.context_in_env = true;
    if let Some(zone) = user.zone {
        p.env.insert("CONTEXT_TIMEZONE".into(), serde_json::json!(zone));
    }
    Ok(p)
}

/// A user context's `CONTEXT_TIMEZONE`, when its time zone is one Rust renders.
fn context_zone(tz: Option<&str>) -> Result<Option<String>, Fallback> {
    let Some(z) = tz.and_then(crate::time_parse::known_zone) else { return Ok(None) };
    crate::page::layout::preflight_zone(&z.iana)?;
    Ok(Some(z.iana.to_string()))
}

/// `@context.grants_any_right?(@current_user, :read, :read_as_admin)` for a user context.
pub(super) async fn viewer_reads_user(ctx: &crate::ctx::Ctx, viewer: i64, uid: i64) -> Result<bool, Fallback> {
    use canvas_policy::ids::UserId;
    let pool = ctx.app.db.default_pool();
    let site_admin = crate::site_admin::id(ctx).await?;
    let scope = FilesScope {
        users: vec![UserId(viewer), UserId(uid)],
        accounts: vec![AccountId(site_admin), AccountId(ctx.domain_root_account.id)],
        ..FilesScope::default()
    };
    let facts = canvas_policy::files_facts::load_files(pool, &scope).await?;
    let env = canvas_flags::Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let now = ctx.clock.now_naive();
    Ok(crate::policy_flags::PolicyFlags::new(&ctx.app.flags)
        .settle(&env, |f| {
            let p = canvas_policy::Policy::new(&facts, f, now);
            let me = Some(UserId(viewer));
            p.facts.users.get(&UserId(uid)).is_some_and(|t| p.grants(t, me, "read") || p.grants(t, me, "read_as_admin"))
        })
        .await?)
}

/// The hash `Attachment#locked_for?` returns, and the locking module's
/// `workflow_state` when a module locks it.
pub(super) fn lock_info(att_id: i64, l: &AttachmentLock, now: chrono::NaiveDateTime) -> (canvas_serializers::locked_for::LockInfo, Option<String>) {
    use canvas_serializers::locked_for::{ContextModuleLock, LockInfo};
    let mut info = LockInfo {
        asset_string: format!("attachment_{att_id}"),
        unlock_at: None,
        lock_at: None,
        can_view: None,
        context_module: None,
        manually_locked: None,
        missing_permission: None,
    };
    let mut module = None;
    match l {
        AttachmentLock::ManuallyLocked => info.manually_locked = Some(true),
        AttachmentLock::UnlockAt(t) => info.unlock_at = Some(*t),
        AttachmentLock::LockAt(t) => info.lock_at = Some(*t),
        AttachmentLock::ContextModule { id, name, context_type, context_id, workflow_state, unlock_at, .. } => {
            info.context_module = Some(ContextModuleLock {
                id: *id,
                name: name.clone(),
                context_type: (*context_type).to_string(),
                context_id: *context_id,
                workflow_state: workflow_state.clone(),
                unlock_at: *unlock_at,
            });
            // `locked[:unlock_at] = ...` when the module unlocks later
            info.unlock_at = unlock_at.filter(|t| *t > now);
            module = Some(workflow_state.clone());
        }
    }
    (info, module)
}

/// `CGI.escape` for a query value.
fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b' ' => "+".to_string(),
            b if b.is_ascii_alphanumeric() || b"-._~".contains(&b) => (b as char).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect()
}

/// `GET /files/:id` as HTML: `get_context` makes the viewer the context, and
/// a file the viewer owns renders as it does under `/users/:id/files/:id`.
/// A file nobody here may read gets `render_unauthorized_action` (the login
/// page, or the unauthorized page with no context); any other file renders
/// with no context, which goes to Rails.
pub(super) async fn bare_file_show_html(
    req: Req,
    raw_id: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let id = parse_numeric_id(&raw_id)?;
    let me = req.ctx.login.as_ref().map(|l| l.user.id);
    let Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format } = req;
    let call = Call { origin: format!("{scheme}://{host}"), ctx, params, enc: Encoding::default() };
    let pool = call.ctx.app.db.default_pool();
    // `Attachment.find` raises RecordNotFound, the viewer as `@context`
    let Some(att) = fdb::attachment_by_id(pool, id).await? else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt {
            ctx: me.map(|uid| ("User", uid)),
            tab: Some("files"),
            robots_noindex: true,
            ..Default::default()
        }));
    };
    let att = if call.params.get("replacement_chain_context_type") == Some("course")
        && let Some(raw) = call.params.get("replacement_chain_context_id").filter(|s| !s.trim().is_empty())
    {
        let cid = crate::api::find::course_id_in(&call.ctx, raw).await?.ok_or(Fallback::NOT_FOUND)?;
        if att.file_state.as_deref() == Some("deleted") {
            fdb::attachment_or_replacement(pool, "Course", cid, id).await?.ok_or(Fallback::NOT_FOUND)?
        } else {
            att
        }
    } else {
        att
    };
    let raw_id = att.id.to_string();
    if att.file_state.as_deref() == Some("deleted") {
        let Call { ctx, params, .. } = call;
        let mut req = Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format };
        // `get_context` on `/files/:id` makes the viewer the context
        let ctx = me.map_or(DeletedIn::Nothing, DeletedIn::User);
        return deleted_file(&mut req, &headers, ctx, &att).await;
    }
    let domain_root = AccountId(call.ctx.domain_root_account.id);
    let now = call.ctx.clock.now_naive();
    let grant = super::safe_domain::grant(&call, att.id).await?;
    let mut perm = grant.permissions(&call, att.id).await?;
    let can_read = grant.read || check_attachment_access(pool, &mut perm, &att, me.or(grant.user), call.params.get("verifier"), call.params.get("location"), "read", domain_root, now).await?;
    // nobody logged in: `@context` stays nil
    let no_context = if can_read && me.is_none() {
        let canvadocs_on = fdb::canvadocs_plugin_enabled(pool).await?;
        let inline = is_inline_content(&att);
        Some(no_context_view(&call, &mut perm, att.clone(), &fullpath, inline, canvadocs_on).await?)
    } else {
        None
    };
    let module_item = call.params.has("module_item_id");
    let Call { ctx, params, .. } = call;
    let req = Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format };
    if let Some(Loaded::NoContext { att, redirect }) = no_context {
        return no_context_response(&req.ctx, &att, redirect, module_item).await;
    }
    if can_read && let Some(me) = me {
        return show_page_in_opts(req, Owner::User, me.to_string(), raw_id, true, &headers).await;
    }
    if me.is_none() {
        let cookie = headers.get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok());
        let mut res = crate::routes::auth::login_redirect::unauthorized_to_login(&req, cookie)
            .map(crate::routes::auth::login_redirect::no_cache)?;
        res.headers_mut().insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
        return Ok(res);
    }
    let shell = Shell::load(&req).await?;
    // `get_context` makes the viewer the implicit context of `/files/:id`
    let mut res = crate::routes::groups_collab::pages::render_unauthorized_user_context(&req, &shell, &headers, me.unwrap_or_default()).await?;
    res.headers_mut().insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
    Ok(res)
}

/// The context of a deleted file's `files#show`.
#[derive(Clone, Copy)]
pub(super) enum DeletedIn {
    Question(i64),
    Course(i64),
    Group(i64),
    Account(i64),
    /// The viewer, as `get_context` loads it.
    User(i64),
    /// `/files/:id`, logged out.
    Nothing,
    /// `@context` set to nil after `get_context` loaded this user (another
    /// user's files, nobody logged in): no context, but the user's crumb.
    NothingUnderUser(i64),
}

/// `files#show` on a deleted file (no `jwt_resource_match`): someone other
/// than its uploader gets `404_message` with `@not_found_message`, under the
/// context's and the "Files" crumb; the uploader is sent back to the
/// context's files with a notice.
/// `json`: `request.format == :json`; `image_preview`: `params[:preview]`
/// on an image, which the uploader is sent to a blank image for.
pub(super) async fn deleted_file(
    req: &mut Req,
    headers: &axum::http::HeaderMap,
    ctx: DeletedIn,
    att: &fdb::AttachmentRow,
) -> Result<Response, Fallback> {
    deleted_file_as(req, headers, ctx, att, false, false).await
}

pub(super) async fn deleted_file_as(
    req: &mut Req,
    headers: &axum::http::HeaderMap,
    ctx: DeletedIn,
    att: &fdb::AttachmentRow,
    json: bool,
    image_preview: bool,
) -> Result<Response, Fallback> {
    use axum::http::HeaderValue;
    let me = req.ctx.login.as_ref().map(|l| l.user.id);
    let (ctx, crumb_user) = match ctx {
        DeletedIn::NothingUnderUser(uid) => (DeletedIn::Nothing, Some(uid)),
        c => (c, None),
    };
    // `named_context_url(@context, :context_files_url)`
    let files_path = match ctx {
        DeletedIn::Question(id) => Some(format!("/assessment_questions/{id}/files")),
        DeletedIn::Course(cid) => Some(format!("/courses/{cid}/files")),
        DeletedIn::Group(gid) => Some(format!("/groups/{gid}/files")),
        DeletedIn::Account(aid) => Some(format!("/accounts/{aid}/files")),
        DeletedIn::User(uid) => Some(format!("/users/{uid}/files")),
        DeletedIn::Nothing | DeletedIn::NothingUnderUser(_) => None,
    };
    req.ctx.localized = true;
    let req = &*req;
    let shell = match me {
        Some(_) => Shell::load(req).await?,
        None => Shell::load_anonymous(req).await?,
    };
    let l = shell.locale.as_str();
    // `@context` nil with the uploader logged in: `named_context_url(nil, ...)`
    // raises unless the answer is the blank image or JSON
    if let (Some(me), DeletedIn::Nothing) = (me, ctx)
        && att.user_id == Some(me)
        && !image_preview
        && !json
    {
        crate::after_write::note_error_at(crate::page::error_pages::ErrorAt {
            no_context: true,
            tab: Some("files"),
            robots_noindex: true,
            ..Default::default()
        });
        crate::after_write::note_no_context();
        // `flash[:notice]`, set before the raise, shows on the 500 page
        let msg = crate::i18n::t(
            l,
            "files.notices.deleted",
            "The file %{display_name} has been deleted",
            &[("display_name", att.display_name.as_deref().unwrap_or(""))],
        );
        crate::after_write::note_page(Page { flash_now: vec![("notice", msg)], ..Page::default() });
        return Err(Fallback::raised("NoMethodError", "undefined method 'url_context_class' for class NilClass".into()));
    }
    let files_path = match (ctx, me) {
        (DeletedIn::Nothing, Some(_)) if att.user_id == me => Some(String::new()),
        _ => files_path,
    };
    if let (Some(me), Some(path)) = (me, &files_path)
        && att.user_id == Some(me)
    {
        let msg = crate::i18n::t(
            l,
            "files.notices.deleted",
            "The file %{display_name} has been deleted",
            &[("display_name", att.display_name.as_deref().unwrap_or(""))],
        );
        // `flash[:notice] = ... unless request.format == :json`
        let mut res = if image_preview {
            let to = format!("{}/images/blank.png", req.base_url());
            if json {
                crate::redirect::found(&to)
            } else {
                crate::routes::auth::session_cookie::flash_redirect(&req.ctx, &to, "notice", &msg, true)?
            }
        } else if json {
            let mut res = crate::api::Encoding::default().render(axum::http::StatusCode::OK, serde_json::json!({ "deleted": true }));
            let xhr = headers.get("x-requested-with").and_then(|v| v.to_str().ok()).is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
            super::w16_b2::apply_cache_buster(&mut res, xhr);
            res
        } else {
            let to = format!("{}{path}", req.base_url());
            crate::routes::auth::session_cookie::flash_redirect(&req.ctx, &to, "notice", &msg, true)?
        };
        res.headers_mut().insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
        return Ok(res);
    }
    let files_crumb = |path: &str| Crumb::link(crate::i18n::t(l, "crumbs.files", "Files", &[]), path.to_string());
    let p = match ctx {
        DeletedIn::Course(cid) => {
            let course = CourseShell::load(req, &shell, cid, &[]).await?;
            course.page(Page {
                crumbs: vec![files_crumb(&format!("/courses/{cid}/files"))],
                active_tab: Some("files".into()),
                js_env_from_view: true,
                ..Page::default()
            })
        }
        DeletedIn::User(uid) if Some(uid) == me => {
            let current = serde_json::json!({
                "id": uid.to_string(),
                "name": shell.user.name.clone(),
                "type": "User",
                "url": format!("{}/about/{uid}", shell.base_url),
            });
            Page {
                crumbs: {
                    let mut crumbs = Vec::new();
                    // An assignment ping has an implicit viewer context but
                    // no user_id route parameter to add the profile crumb.
                    if !req.path.starts_with("/assignments/") {
                        crumbs.push(Crumb::link(shell.user.short_name().to_string(), format!("{}/about/{uid}", shell.base_url)));
                    }
                    crumbs.push(files_crumb(&format!("/users/{uid}/files")));
                    crumbs
                },
                active_tab: Some("files".into()),
                user_current_context: Some(current),
                context_asset: Some(format!("user_{uid}")),
                context_in_env: true,
                js_env_from_view: true,
                ..Page::default()
            }
        }
        DeletedIn::Question(id) => Page {
            context_in_env: true,
            context_asset: Some(format!("assessment_question_{id}")),
            active_tab: Some("files".into()),
            js_env_from_view: true,
            ..Default::default()
        },
        DeletedIn::Group(id) | DeletedIn::Account(id) => {
            let kind = if matches!(ctx, DeletedIn::Group(_)) { "Group" } else { "Account" };
            let p = Page {
                crumbs: vec![files_crumb(files_path.as_deref().unwrap_or_default())],
                active_tab: Some("files".into()),
                js_env_from_view: true,
                ..Page::default()
            };
            let at = crate::page::error_pages::ErrorAt::new(kind, id, Some("files"));
            match crate::page::error_pages::context_layout(req, &shell, headers, at).await? {
                Some(layout) => layout(p),
                None => p,
            }
        }
        DeletedIn::User(uid) => user_error_page(req, &shell, uid, Page {
            crumbs: vec![files_crumb(&format!("/users/{uid}/files"))],
            active_tab: Some("files".into()),
            js_env_from_view: true,
            ..Default::default()
        }).await?,
        // no `@context`: `@skip_crumb`
        DeletedIn::Nothing => {
            // `get_context`'s `add_crumb(@context.short_name, nil) if request.format.html?`
            let html = crate::api::format::request_formats(headers, crate::api::format::Format::None).first() == Some(&"html");
            let crumbs = match crumb_user.filter(|_| html) {
                Some(uid) => {
                    let pool = req.ctx.app.db.default_pool();
                    let name = canvas_db::users_rows::context_user_name(pool, uid).await?.map(|(n, _)| n).unwrap_or_default();
                    vec![Crumb::text(name)]
                }
                None => Vec::new(),
            };
            Page { crumbs, active_tab: Some("files".into()), js_env_from_view: true, ..Page::default() }
        }
        DeletedIn::NothingUnderUser(_) => unreachable!("mapped to Nothing above"),
    };
    let msg = crate::i18n::t(l, "files.could_not_find_file", "This file has been deleted", &[]);
    let mut res = crate::page::error_pages::render_404_message_with(req, &shell, headers, p, Some(&msg)).await?;
    res.headers_mut().insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
    Ok(res)
}

/// `Attachment#ensure_media_object`. Run after authorization and after any
/// fallible response preparation, so handing off to Rails cannot queue twice.
pub(crate) async fn ensure_media_object(ctx: &crate::ctx::Ctx, att: &fdb::AttachmentRow) -> Result<(), Fallback> {
    use canvas_jobs::{progress, queue::priority, ruby::{self, RubyValue, Target}};

    const TAG: &str = "add_media_files";
    let ct = att.content_type.as_deref().unwrap_or("");
    if att.file_state.as_deref() != Some("available")
        || att.workflow_state.as_deref().unwrap_or("").starts_with("unattached")
        || att.media_entry_id.as_deref() != Some("maybe")
        || !(ct.starts_with("video") || ct.starts_with("audio"))
    {
        return Ok(());
    }

    let pool = ctx.app.db.default_pool();
    let now = ctx.clock.now_naive();
    let shard = canvas_db::default_shard_id(pool).await?;
    let mut conn = pool.acquire().await?;
    let progress = match progress::last(&mut conn, TAG, "Attachment", att.id).await? {
        Some(p) if p.pending() => return Ok(()),
        Some(p) => p,
        None => progress::create(&mut conn, TAG, "Attachment", att.id, None, now).await?,
    };
    canvas_db::courses_rows::reset_progress_queued(&mut conn, progress.id, now)
        .await
        .map_err(Fallback::after_write)?;
    let mut opts = ruby::progress_job_options(ruby::shard_id_from_default(shard));
    opts.run_at = Some(now + chrono::Duration::minutes(1));
    opts.priority = priority::LOWER;
    opts.max_attempts = 5;
    ruby::progress_process_job(
        &mut conn,
        &progress,
        Target::Class("MediaObject".into()),
        "add_media_files",
        vec![RubyValue::ActiveRecord { class: "Attachment".into(), id: att.id }, RubyValue::Bool(false)],
        vec![],
        opts,
        true,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    Ok(())
}

/// `find_attachment_possibly_replaced`'s last step: the live file now at a
/// deleted one's `full_display_path` in the same context.
async fn replaced_by_path(
    pool: &canvas_db::PgPool,
    kind: &str,
    cid: i64,
    att: &fdb::AttachmentRow,
) -> Result<Option<fdb::AttachmentRow>, Fallback> {
    let Some(folder) = (match att.folder_id {
        Some(fid) => fdb::folder_by_id(pool, fid).await?,
        None => None,
    }) else {
        return Ok(None);
    };
    let path = format!("{}/{}", folder.full_name.as_deref().unwrap_or(""), att.display_name.as_deref().unwrap_or(""));
    match super::w16_routes::find_attachment_in_context_with_path(pool, kind, cid, &path).await? {
        Some(id) => Ok(fdb::attachment_by_id(pool, id).await?),
        None => Ok(None),
    }
}
