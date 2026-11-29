//! `GET /courses/:course_id/files/:id` as HTML (`files#show` -> `render_attachment`,
//! `files/show.html.erb`) for course files the viewer can read and download.
//!
//! Inline content (an iframe on the safe files domain), media, Canvadocs and
//! Google Docs previews, locked files, module item views and `study_assist`
//! go to Rails.

use axum::extract::{Path, Request, State};
use axum::http::HeaderValue;
use axum::response::Response;
use canvas_db::files_store as fdb;
use canvas_policy::files_facts::FilesScope;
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
    page::serve(app, req, move |r| show_page(r, cid, fid)).await
}

/// What the view needs, read while the request is borrowed as a [`Call`].
struct View {
    att: fdb::AttachmentRow,
    cid: i64,
}

async fn show_page(req: Req, raw_cid: String, raw_id: String) -> Result<Response, Fallback> {
    let Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format } = req;
    let call = Call { origin: format!("{scheme}://{host}"), ctx, params, enc: Encoding::default() };
    let view = load(&call, &raw_cid, &raw_id, &fullpath).await;
    if let Ok(Loaded::Redirect(url)) = &view {
        let mut res = crate::redirect::found(url);
        let h = res.headers_mut();
        h.insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
        h.insert("cache-control", HeaderValue::from_static("no-store"));
        h.insert("pragma", HeaderValue::from_static("no-cache"));
        return Ok(res);
    }
    let Call { ctx, params, .. } = call;
    let req = Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format };
    match view? {
        Loaded::Page(v) => render(&req, v).await,
        Loaded::Redirect(_) => unreachable!(),
    }
}

enum Loaded {
    Page(View),
    /// Inline content off to the safe files domain, which sends the browser back with `fd_cookie_set`.
    Redirect(String),
}

async fn load(call: &Call, raw_cid: &str, raw_id: &str, fullpath: &str) -> Result<Loaded, Fallback> {
    for p in ["sf_verifier", "module_item_id", "download", "preview", "inline", "verifier", "access_token", "location", "instfs_id"] {
        if call.params.has(p) {
            return Err(Fallback("files#show HTML special param"));
        }
    }
    let cid = parse_numeric_id(raw_cid)?;
    let id = parse_numeric_id(raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let att = fdb::attachment_or_replacement(pool, "Course", cid, id)
        .await?
        .ok_or(Fallback("files#show HTML 404 page"))?;
    if att.file_state.as_deref() == Some("deleted") {
        return Err(Fallback("files#show HTML deleted file"));
    }
    let ct = att.content_type.as_deref().unwrap_or("");
    let fname = att.filename.as_deref().unwrap_or("");
    let inline_content =
        ct.starts_with("text") || fname.ends_with(".html") || fname.ends_with(".htm") || fname.ends_with(".swf");
    if ct == "application/x-shockwave-flash" {
        return Err(Fallback("files#show HTML inline content"));
    }
    if ct.starts_with("video/") || ct.starts_with("audio/") || att.media_entry_id.is_some() {
        return Err(Fallback("files#show HTML media"));
    }
    if canvas_db::gradebook_rows::plugin_setting_enabled(pool, "canvadocs").await? {
        return Err(Fallback("files#show HTML canvadocs"));
    }
    let domain_root = AccountId(call.ctx.domain_root_account.id);
    let services = canvas_db::accounts::layout(pool, domain_root.0).await?.and_then(|a| a.allowed_services);
    // `context_module_action(@current_user, :read)` only matters for a file in a module
    if google_docs_previewable(services.as_deref(), ct) && fdb::attachment_has_module_tags(pool, att.id).await? {
        return Err(Fallback("files#show HTML google docs preview in a module"));
    }
    if matches!(att.workflow_state.as_deref(), Some("pending_upload" | "processing")) {
        return Err(Fallback("files#show HTML preview processing"));
    }
    let viewer = viewer_id(call);
    let now = call.ctx.clock.now_naive();
    let mut perm = FilePerm::load(call, FilesScope { attachments: vec![att.id], ..FilesScope::default() }).await?;
    if !check_attachment_access(pool, &mut perm, &att, viewer, None, None, "read", domain_root, now).await? {
        return Err(Fallback("files#show HTML unauthorized"));
    }
    // `locked_for?` renders the lock explanation with a 403
    if !check_attachment_access(pool, &mut perm, &att, viewer, None, None, "download", domain_root, now).await? {
        return Err(Fallback("files#show HTML locked"));
    }
    let course = canvas_flags::Target::load(&perm.env, canvas_db::feature_flags::ContextRef::Course(cid))
        .await
        .map_err(|_| Fallback("files#show HTML flag target"))?
        .ok_or(Fallback("files#show HTML 404 page"))?;
    if perm.env.feature_enabled(&course, "study_assist").await.map_err(|_| Fallback("files#show HTML flag"))? {
        return Err(Fallback("files#show HTML study_assist"));
    }
    if inline_content {
        let files_domain = perm.facts.accounts.get(&domain_root).and_then(|a| a.settings.str("files_domain"));
        let host = match super::safe_domain::safer_domain(call, files_domain)? {
            Some(h) if !call.params.has("fd_cookie_set") => h,
            _ => return Err(Fallback("files#show HTML inline content")),
        };
        if att.context_type.as_deref() != Some("Course") || att.context_id != Some(cid) {
            return Err(Fallback("files#show HTML inline content"));
        }
        let query = fullpath.split_once('?').map(|(_, q)| q).unwrap_or("");
        let return_url = format!("{}{fullpath}{}fd_cookie_set=1", call.origin, if query.is_empty() { "?" } else { "&" });
        let url = super::safe_domain::safe_domain_file_url(
            call,
            super::safe_domain::SafeUrl {
                att: &att,
                permission: &["read"],
                download: false,
                return_url: Some(return_url),
                relative: Some(("courses", cid)),
                fullpath,
                host: &host,
            },
        )
        .await?;
        return Ok(Loaded::Redirect(url));
    }
    Ok(Loaded::Page(View { att, cid }))
}

async fn render(req: &Req, v: View) -> Result<Response, Fallback> {
    let shell = Shell::load(req).await?;
    let ctx = CourseShell::load(req, &shell, v.cid, &[]).await?;
    let att = &v.att;
    let name = att.display_name.clone().unwrap_or_default();
    let base = format!("/courses/{}/files/{}", v.cid, att.id);
    let download = format!("{base}/download?download_frd=1");
    let ct = att.content_type.as_deref().unwrap_or("");
    let size = crate::file_store::number_to_human_size(att.size.unwrap_or(0));
    let (body, bundle) = if ct.starts_with("image/") {
        (
            format!(
                "<a href=\"{download}\"><img alt=\"{}\" src=\"{download}\" /></a>",
                h(&name)
            ),
            None,
        )
    } else {
        (
            format!(
                "<div id=\"doc_preview\" data-attachment_name=\"{}\" data-attachment_id=\"{}\" data-mimetype=\"{}\" data-attachment_view_inline_ping_url=\"{}://{}{base}/inline_view\"></div>",
                h(&name),
                att.id,
                h(ct),
                req.scheme,
                req.host
            ),
            Some("file_show"),
        )
    };
    let content = format!(
        "<h2>{n}</h2>
<div>
  <span style=\"font-size: 1.2em;\">
    <a download=\"true\" href=\"{download}\">Download {n}</a>
  </span> ({size})
</div>
{body}
<div id=\"sequence_footer\" data-course-id=\"{}\" data-asset-id=\"{}\" data-asset-type=\"File\"></div>\n",
        v.cid,
        att.id,
        n = h(&name),
    );
    let mut js_bundles = vec!["module_sequence_footer"];
    js_bundles.extend(bundle);
    let title = format!("{name}: {}", ctx.course.name.clone().unwrap_or_default());
    let page = ctx.page(Page {
        title: Some(title),
        js_bundles,
        crumbs: vec![
            Crumb::link("Files", format!("/courses/{}/files", v.cid)),
            Crumb::link(name.clone(), base.clone()),
        ],
        active_tab: Some("files"),
        content,
        ..Page::default()
    });
    let mut res = page::render(req, &shell, page).await?;
    res.headers_mut().insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
    Ok(res)
}
