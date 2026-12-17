//! `GET /courses/:course_id/files/:id` as HTML (`files#show` -> `render_attachment`,
//! `files/show.html.erb`) for course files the viewer can read and download.
//!
//! Media, Canvadocs, files locked by module prerequisites and `study_assist`
//! go to Rails.

pub use canvas_web_core::routes::files::show_html::*;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::files_store as fdb;
use canvas_policy::ids::AccountId;

use super::{check_attachment_access, viewer_id};
use crate::AppState;
use crate::api::{Call, Fallback};
use crate::page;
use crate::page::Req;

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

/// `GET /groups/:group_id/files/:id` including the group files page.
pub(super) async fn group_file_show(
    State(app): State<AppState>,
    Path((gid, fid)): Path<(String, String)>,
    req: Request,
) -> Response {
    if super::inline_view::handles(&req) {
        return super::inline_view::dispatch(app, req, Some(("Group", gid)), fid).await;
    }
    let headers = req.headers().clone();
    let origin = headers.get(axum::http::header::ORIGIN).cloned();
    let mut res = page::serve(app, req, move |r| show_page_in(r, Owner::Group, gid, fid, headers)).await;
    super::apply_limited_cors(res.headers_mut(), origin.as_ref());
    res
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

async fn show_page(req: Req, raw_cid: String, raw_id: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    show_page_in(req, Owner::Course, raw_cid, raw_id, headers).await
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
