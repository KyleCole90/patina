//! Batch 2 Wave 16 route-coverage ports for `files` and `folders`:
//! - `GET /images/thumbnails/:id`, `GET /images/thumbnails/:id/:uuid` (`files#image_thumbnail`)
//! - `GET /images/thumbnails/show/:id`, `GET /images/thumbnails/show/:id/:uuid` (`files#show_thumbnail`)
//! - `POST /{courses,groups,users,accounts}/:id/files/:file_id/inline_view` (`files#show` inline=1)
//! - `GET /{courses,groups,users,accounts}/:id/images` (`files#images`)
//! - `GET /{courses,groups,users,accounts}/:id/folders` (`folders#index`)
//! - `GET /{courses,groups,users,accounts}/:id/folders/:id` (`folders#show`)
//! - `DELETE /{courses,groups,users,accounts}/:id/folders/:id` (`folders#destroy`)

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::files_store as fdb;
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::json;

use super::{
    FilePerm, check_attachment_access, default_canvas_host, parse_numeric_id, viewer_id,
};
use crate::AppState;
use crate::api::{self, Call, Fallback};
use crate::file_store::LocalStore;

fn apply_open_cors(headers: &mut HeaderMap, origin: Option<&HeaderValue>) {
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin.cloned().unwrap_or_else(|| HeaderValue::from_static("*")));
    headers.insert(header::ACCESS_CONTROL_ALLOW_CREDENTIALS, HeaderValue::from_static("true"));
    headers.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, OPTIONS"));
}

fn apply_cache_buster(res: &mut Response, xhr: bool) {
    if !xhr {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut()
            .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
}

/// `GET /images/thumbnails/:id` (`files#image_thumbnail`).
pub(super) async fn image_thumbnail(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| image_thumbnail_action(call, id, None)).await
}

/// `GET /images/thumbnails/:id/:uuid` (`files#image_thumbnail`).
pub(super) async fn image_thumbnail_uuid(
    State(app): State<AppState>,
    Path((id, uuid)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| image_thumbnail_action(call, id, Some(uuid))).await
}

async fn image_thumbnail_action(
    call: Call,
    raw_id: String,
    uuid: Option<String>,
) -> Result<Response, Fallback> {
    let verifier = call.params.get("verifier").filter(|s| !s.is_empty());
    let pool = call.ctx.app.db.default_pool();
    let domain_root = AccountId(call.ctx.domain_root_account.id);
    let now = call.ctx.clock.now_naive();
    let viewer = viewer_id(&call);

    let mut authed = false;
    let att = if let Ok(id) = raw_id.parse::<i64>() {
        if let Some(u) = uuid.as_deref().filter(|s| !s.is_empty()) {
            let a = fdb::attachment_by_id_and_uuid(pool, id, u)
                .await?
                .filter(|a| a.file_state.as_deref() != Some("deleted"));
            authed = a.is_some();
            a
        } else {
            let a = fdb::attachment_by_id(pool, id)
                .await?
                .filter(|a| a.file_state.as_deref() != Some("deleted"));
            if let Some(ref att) = a {
                let mut perm = FilePerm::load(
                    &call,
                    FilesScope {
                        attachments: vec![att.id],
                        ..FilesScope::default()
                    },
                )
                .await?;
                authed = check_attachment_access(
                    pool,
                    &mut perm,
                    att,
                    viewer,
                    verifier,
                    None,
                    "download",
                    domain_root,
                    now,
                )
                .await?;
            }
            a
        }
    } else {
        None
    };

    let size_param = call.params.get("size").filter(|s| !s.is_empty()).unwrap_or("thumb");
    let target = if let (true, Some(att)) = (authed, att) {
        if att.instfs_uuid.is_some() {
            return Err(Fallback("files#image_thumbnail instfs hosted"));
        }
        if let Some(thumb) = fdb::find_thumbnail_by_parent_and_size(pool, att.id, size_param).await? {
            let root_acc = AccountId(att.root_account_id.unwrap_or(domain_root.0));
            let mut perm = FilePerm::load(&call, FilesScope::default()).await?;
            let faa = perm.ask(|p| p.feature_enabled(root_acc, "file_association_access")).await?;
            let scheme = if call.origin.starts_with("https://") { "https" } else { "http" };
            let host = default_canvas_host();
            if faa {
                format!("{scheme}://{host}/images/thumbnails/show/{}", thumb.id)
            } else {
                let tuuid = thumb.uuid.as_deref().unwrap_or("");
                format!("{scheme}://{host}/images/thumbnails/show/{}/{tuuid}", thumb.id)
            }
        } else {
            format!("{}/images/no_pic.gif", call.origin)
        }
    } else {
        format!("{}/images/no_pic.gif", call.origin)
    };

    // `cancel_cache_buster` -> `Cache-Control: no-cache` (no `no-store` / `pragma`)
    let mut res = crate::redirect::found(&target);
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Ok(res)
}

/// `GET /images/thumbnails/show/:id` (`files#show_thumbnail`).
pub(super) async fn show_thumbnail(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let origin = req.headers().get(header::ORIGIN).cloned();
    api::serve(app, req, move |call| show_thumbnail_action(call, id, None, origin)).await
}

/// `GET /images/thumbnails/show/:id/:uuid` (`files#show_thumbnail`).
pub(super) async fn show_thumbnail_uuid(
    State(app): State<AppState>,
    Path((id, uuid)): Path<(String, String)>,
    req: Request,
) -> Response {
    let origin = req.headers().get(header::ORIGIN).cloned();
    api::serve(app, req, move |call| {
        show_thumbnail_action(call, id, Some(uuid), origin)
    })
    .await
}

async fn show_thumbnail_action(
    call: Call,
    raw_id: String,
    uuid: Option<String>,
    origin: Option<HeaderValue>,
) -> Result<Response, Fallback> {
    // `Thumbnail.find_by(id: params[:id])`; a missing one is the 404 page, in Rails
    let not_found = || Fallback::not_found_at(crate::page::error_pages::ErrorAt { tab: Some("files"), ..Default::default() });
    let Some(tid) = crate::api::find::find_id(&raw_id)? else {
        return Err(not_found());
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(thumb) = fdb::find_thumbnail_by_id(pool, tid).await? else {
        return Err(not_found());
    };
    let Some(parent_id) = thumb.parent_id else {
        return Err(not_found());
    };
    let Some(att) = fdb::attachment_by_id(pool, parent_id).await? else {
        return Err(not_found());
    };
    let domain_root = AccountId(call.ctx.domain_root_account.id);
    let root_acc = AccountId(att.root_account_id.unwrap_or(domain_root.0));
    let mut perm = FilePerm::load(
        &call,
        FilesScope {
            attachments: vec![att.id],
            ..FilesScope::default()
        },
    )
    .await?;
    let disable_verifier = perm
        .ask(|p| p.feature_enabled(root_acc, "disable_file_verifier_access"))
        .await?;
    let old_auth = uuid
        .as_deref()
        .is_some_and(|u| !u.is_empty() && thumb.uuid.as_deref() == Some(u))
        && !disable_verifier;
    let viewer = viewer_id(&call);
    let now = call.ctx.clock.now_naive();
    let allowed = old_auth
        || check_attachment_access(pool, &mut perm, &att, viewer, None, None, "download", domain_root, now).await?;
    if !allowed {
        return Err(Fallback("files#show_thumbnail unauthorized HTML"));
    }
    let store = LocalStore::from_env(call.ctx.app.test_mode)?;
    let bytes = store
        .read(thumb.id, &thumb.filename)
        .map_err(|_| Fallback("files#show_thumbnail missing file on disk"))?;
    let mut res = (StatusCode::OK, bytes).into_response();
    apply_open_cors(res.headers_mut(), origin.as_ref());
    if let Ok(ct) = HeaderValue::from_str(&thumb.content_type) {
        res.headers_mut().insert(header::CONTENT_TYPE, ct);
    }
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Ok(res)
}

/// `POST /{courses,groups,users,accounts}/:id/files/:file_id/inline_view` (`files#show` with `inline=1`).
pub(super) async fn context_inline_view(
    call: Call,
    ctx_type: &'static str,
    raw_cid: String,
    raw_fid: String,
    xhr: bool,
    origin: Option<HeaderValue>,
    wants_json: bool,
) -> Result<Response, Fallback> {
    let cid = parse_numeric_id(&raw_cid)?;
    let fid = parse_numeric_id(&raw_fid)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(att) = fdb::attachment_or_replacement(pool, ctx_type, cid, fid).await? else {
        // `attachment_or_replacement` raises RecordNotFound in the context
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt {
            ctx: Some((ctx_type, cid)),
            tab: Some("files"),
            robots_noindex: true,
            student_view: true,
            ..Default::default()
        }));
    };
    if att.file_state.as_deref() == Some("deleted") {
        return Err(Fallback("files#inline_view deleted"));
    }
    let ct = att.content_type.as_deref().unwrap_or("");
    if ct.starts_with("video/") || ct.starts_with("audio/") || att.media_entry_id.is_some() {
        return Err(Fallback("files#inline_view media"));
    }
    let viewer = viewer_id(&call);
    let domain_root = AccountId(call.ctx.domain_root_account.id);
    let now = call.ctx.clock.now_naive();
    let mut perm = FilePerm::load(
        &call,
        FilesScope {
            attachments: vec![att.id],
            ..FilesScope::default()
        },
    )
    .await?;
    let verifier = call.params.get("verifier").filter(|v| !v.is_empty());
    if !check_attachment_access(pool, &mut perm, &att, viewer, verifier, None, "read", domain_root, now).await? {
        let mut res = super::web_refuse_no_store(&call, wants_json, "files#inline_view unauthorized")?;
        super::apply_limited_cors(res.headers_mut(), origin.as_ref());
        return Ok(res);
    }
    let has_module_tags = fdb::attachment_has_module_tags(pool, att.id).await?;
    if canvas_db::settings::plugin_setting(pool, "asset_user_access_logs").await?.is_some() {
        return Err(Fallback("asset_user_access_logs plugin"));
    }
    if let Some(uid) = viewer {
        if has_module_tags && ctx_type == "Course" {
            crate::routes::discussions::module_action::context_module_action(
                &call.ctx,
                cid,
                uid,
                &[("Attachment", att.id)],
                crate::routes::discussions::module_action::ModuleAction::Read,
            )
            .await?;
        }
        match ctx_type {
            "Course" => {
                if let Some(c) = canvas_db::page_env_store::course_env(pool, cid).await? {
                    let membership = canvas_db::courses_rows::first_course_enrollment_type(pool, cid, uid).await?;
                    canvas_db::courses_rows::log_course_asset_access(
                        pool, uid, cid, c.root_account_id, &format!("attachment_{}", att.id),
                        "files", "files", membership.as_deref(), att.display_name.as_deref(), now,
                    ).await?;
                }
            }
            "User" if uid == cid => {
                canvas_db::users_file_access::log_user_file_access(
                    pool, uid, att.id, att.display_name.as_deref(), att.root_account_id, now,
                ).await?;
            }
            _ => {
                let root_acc = att.root_account_id.unwrap_or(domain_root.0);
                canvas_db::groups_collab_store::log_asset_access(
                    pool,
                    uid,
                    ctx_type,
                    cid,
                    root_acc,
                    &format!("attachment_{}", att.id),
                    "files",
                    "files",
                    att.display_name.as_deref(),
                    None,
                    now,
                )
                .await?;
            }
        }
    }
    let mut res = call.json(json!({ "ok": true }));
    super::apply_limited_cors(res.headers_mut(), origin.as_ref());
    res.headers_mut()
        .insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}

/// `GET /{courses,groups,users,accounts}/:id/folders/:id` (`folders#show` HTML redirect).
pub(super) async fn web_folder_show_html_redirect(
    call: Call,
    ctx_type: &'static str,
    raw_cid: String,
    raw_fid: String,
    xhr: bool,
) -> Result<Response, Fallback> {
    let cid = parse_numeric_id(&raw_cid)?;
    let fid = parse_numeric_id(&raw_fid)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(folder) = fdb::active_folder_in_context(pool, ctx_type, cid, fid).await? else {
        // `@context.folders.find` raises RecordNotFound (no active tab)
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt {
            ctx: Some((ctx_type, cid)),
            ..Default::default()
        }));
    };
    let viewer = call.ctx.login.as_ref().and_then(|l| match l.source {
        crate::Source::Session => Some(l.user.id),
        _ => None,
    });
    let mut perm = FilePerm::load(
        &call,
        FilesScope {
            folders: vec![folder.id],
            ..FilesScope::default()
        },
    )
    .await?;
    if !perm
        .ask(|p| p.grants(&p.facts.files.folders[&folder.id], viewer.map(UserId), "read_contents"))
        .await?
    {
        return Ok(super::folder_unauthorized_page_marker(Some((ctx_type, cid))));
    }
    let prefix = match ctx_type {
        "Course" => format!("/courses/{cid}"),
        "Group" => format!("/groups/{cid}"),
        "User" => format!("/users/{cid}"),
        _ => format!("/accounts/{cid}"),
    };
    let mut res = crate::redirect::found(&format!("{}{prefix}/files?folder_id={}", call.origin, folder.id));
    apply_cache_buster(&mut res, xhr);
    Ok(res)
}
