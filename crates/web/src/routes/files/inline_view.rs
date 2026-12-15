//! FilesController#show with the route default `inline: "1"`.
//! SpeedGrader's assignment URL has the current user as its context.
//! The assignment id neither scopes the file lookup nor grants access.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, header, request::Parts};
use axum::response::Response;
use canvas_db::files_store as fdb;
use canvas_policy::ids::AccountId;
use serde_json::json;

use super::{check_attachment_access, show_html, show_json, viewer_id};
use crate::AppState;
use crate::api::{self, Call, Fallback};
use crate::page::{Req, error_pages::ErrorAt};

pub(super) async fn show(
    State(app): State<AppState>,
    Path((cid, fid)): Path<(String, String)>,
    req: Request,
    kind: Option<&'static str>,
) -> Response {
    dispatch(app, req, kind.map(|k| (k, cid)), fid).await
}

/// GETs asking for an inline ping, the JSON preview, or a download run
/// through the same lookup and authorization as the dedicated POST.
pub(super) fn handles(req: &Request) -> bool {
    crate::routes::inbox::wants_json(req)
        || form_urlencoded::parse(req.uri().query().unwrap_or_default().as_bytes())
            .any(|(k, _)| matches!(k.as_ref(), "inline" | "download" | "preview"))
}

pub(super) async fn dispatch(
    app: AppState,
    req: Request,
    route: Option<(&'static str, String)>,
    fid: String,
) -> Response {
    dispatch_in(app, req, route, fid, false).await
}

/// [`dispatch`] on a route whose `get_context` finds nothing
/// (`/quizzes/quiz_submissions/:id/files/:id`): `@context` stays nil even
/// for a logged-in viewer.
pub(super) async fn dispatch_nil(app: AppState, req: Request, fid: String) -> Response {
    dispatch_in(app, req, None, fid, true).await
}

async fn dispatch_in(
    app: AppState,
    req: Request,
    route: Option<(&'static str, String)>,
    fid: String,
    nil_context: bool,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    let (parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    let mut res = api::serve_json(app.clone(), req, |call| async {
        let mut res = action(call, route, fid, &parts, xhr, wants_json, nil_context).await?;
        res.headers_mut().insert(
            "x-robots-tag",
            HeaderValue::from_static("noindex, nofollow"),
        );
        Ok(res)
    })
    .await;
    // `open_limited_cors` runs after CSRF verification, before Attachment.find.
    if res.headers().contains_key("x-robots-tag")
        && res.extensions().get::<crate::proxy::Proxied>().is_none()
    {
        super::apply_limited_cors(res.headers_mut(), parts.headers.get(header::ORIGIN));
    }
    super::render_unauthorized_marker(app, parts, res).await
}

async fn action(
    call: Call,
    route: Option<(&'static str, String)>,
    fid: String,
    parts: &Parts,
    xhr: bool,
    wants_json: bool,
    nil_context: bool,
) -> Result<Response, Fallback> {
    if !nil_context && (call.params.has("download") || call.params.has("preview")) {
        let path = parts
            .uri
            .path_and_query()
            .map_or("", |p| p.as_str())
            .to_owned();
        return super::file_download_action(call, route, Some(fid), path, None).await;
    }
    let viewer = viewer_id(&call);
    let pool = call.ctx.app.db.default_pool();
    let context = match route {
        Some(("AssessmentQuestion", raw)) => {
            let id = super::ctx_files::question(&call, &raw).await?.ok_or_else(|| {
                Fallback::not_found_at(ErrorAt { tab: Some("files"), robots_noindex: true, ..Default::default() })
            })?;
            Some(("AssessmentQuestion", id))
        }
        Some((kind, raw)) => {
            let Ok(c) = super::resolve_context(&call, kind, &raw).await? else {
                return Err(Fallback::not_found_at(ErrorAt {
                    tab: Some("files"),
                    robots_noindex: true,
                    ..Default::default()
                }));
            };
            Some((kind, c.context_id))
        }
        None if nil_context => None,
        None => viewer.map(|id| ("User", id)),
    };
    let at = ErrorAt {
        ctx: context,
        tab: Some("files"),
        robots_noindex: true,
        student_view: true,
        ..Default::default()
    };
    let not_found = || Fallback::not_found_at(at);
    let id = api::find::find_id(&fid)?.ok_or_else(not_found)?;
    let att = match context {
        Some((kind, cid)) if viewer.is_some() && context != viewer.map(|id| ("User", id)) => {
            fdb::attachment_or_replacement(pool, kind, cid, id).await?
        }
        _ => fdb::attachment_by_id(pool, id).await?,
    }
    .ok_or_else(not_found)?;
    if att.file_state.as_deref() == Some("deleted") {
        if wants_json && viewer.is_some() && att.user_id == viewer {
            let mut res = call.json(json!({"deleted": true}));
            super::w16_b2::apply_cache_buster(&mut res, xhr);
            return Ok(res);
        }
        let deleted_in = match context {
            Some(("Course", id)) => show_html::DeletedIn::Course(id),
            Some(("Group", id)) => show_html::DeletedIn::Group(id),
            Some(("User", id)) => show_html::DeletedIn::User(id),
            Some(("AssessmentQuestion", id)) => show_html::DeletedIn::Question(id),
            None => show_html::DeletedIn::Nothing,
            // the route's contexts are course, group, user and account
            Some((_, id)) => show_html::DeletedIn::Account(id),
        };
        let mut req = Req::from_parts(call.ctx, parts);
        return show_html::deleted_file(&mut req, &parts.headers, deleted_in, &att).await;
    }
    let now = call.ctx.clock.now_naive();
    let root = AccountId(call.ctx.domain_root_account.id);
    let grant = super::safe_domain::grant(&call, att.id).await?;
    let mut perm = grant.permissions(&call, att.id).await?;
    if !grant.read && !check_attachment_access(
        pool,
        &mut perm,
        &att,
        viewer.or(grant.user),
        call.params.get("verifier"),
        call.params.get("location"),
        "read",
        root,
        now,
    )
    .await?
    {
        if wants_json {
            return super::web_refuse_no_store(&call, true, Default::default());
        }
        return Err(Fallback::unauthorized_at(ErrorAt {
            ctx: context.filter(|c| Some(*c) != viewer.map(|id| ("User", id))),
            no_context: nil_context,
            login_no_store: true,
            js_env_from_view: true,
            ..at
        }));
    }
    let show_json::Preview {
        mut response,
        module_read,
        log_access,
    } = if parts.method == axum::http::Method::POST || call.params.has("inline") {
        show_json::Preview {
            response: call.json(json!({"ok": true})),
            module_read: true,
            log_access: true,
        }
    } else {
        show_json::render(&call, &mut perm, &att).await?
    };
    show_html::ensure_media_object(&call.ctx, &att)
        .await
        .map_err(Fallback::after_write)?;
    if module_read {
        super::preview_module_read(&call.ctx, &att, viewer)
            .await
            .map_err(Fallback::after_write)?;
    }
    // `log_asset_access` returns early with `@context` nil
    if log_access && !nil_context && let Some(uid) = viewer {
        // Membership comes from get_context, but AssetUserAccess.get_correct_context
        // stores the attachment's own context, even for another user's submission.
        let membership = match context {
            Some(("Course", cid)) => {
                canvas_db::courses_rows::first_course_enrollment_type(pool, cid, uid)
                    .await
                    .map_err(Fallback::after_write)?
            }
            Some(("User", id)) if id == uid => Some("User".to_owned()),
            _ => None,
        };
        canvas_db::users_file_access::log_file_access(pool, uid, &att, membership.as_deref(), now)
            .await
            .map_err(Fallback::after_write)?;
    }
    super::w16_b2::apply_cache_buster(&mut response, xhr);
    Ok(response)
}
