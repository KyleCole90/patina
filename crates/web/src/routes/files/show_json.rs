//! `GET /users/:user_id/files/:id` for the owner: HTML goes to `show_html`;
//! a JSON request is `render_attachment`'s `format.json`, which the RCE's
//! inline preview fetches.

use axum::extract::{Path, Request, State};
use axum::http::HeaderValue;
use axum::response::Response;
use canvas_db::files_store as fdb;
use canvas_policy::Policy;
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::AccountId;
use canvas_serializers::attachment::{AttachmentNeed, AttachmentOpts, AttachmentRows, AttachmentUrlOpts, attachment_json};
use serde_json::{Map, Value};

use super::{FilePerm, check_attachment_access, google_docs_previewable, parse_numeric_id, public_download_url, viewer_id};
use crate::AppState;
use crate::api::{self, Call, Fallback};

pub(super) async fn user_file_show(
    State(app): State<AppState>,
    Path((uid, fid)): Path<(String, String)>,
    req: Request,
) -> Response {
    // Rails picks the format from Accept; the HTML page handles everything else
    let accept = req.headers().get(axum::http::header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("");
    if !accept.starts_with("application/json") {
        return super::show_html::user_file_show_html(State(app), Path((uid, fid)), req).await;
    }
    api::serve(app, req, move |call| show_json(call, uid, fid)).await
}

async fn show_json(call: Call, raw_uid: String, raw_id: String) -> Result<Response, Fallback> {
    for p in ["sf_verifier", "module_item_id", "download", "preview", "inline", "access_token", "location", "instfs_id", "replacement_chain_context_type", "replacement_chain_context_id"] {
        if call.params.has(p) {
            return Err(Fallback("files#show JSON special param"));
        }
    }
    let uid = parse_numeric_id(&raw_uid)?;
    let id = parse_numeric_id(&raw_id)?;
    let viewer = viewer_id(&call);
    if viewer != Some(uid) {
        return Err(Fallback("files#show JSON another user's files"));
    }
    let pool = call.ctx.app.db.default_pool();
    let Some(att) = fdb::attachment_or_replacement(pool, "User", uid, id).await? else {
        // RecordNotFound outside the API renders the HTML 404 page
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt {
            ctx: Some(("User", uid)),
            tab: Some("files"),
            robots_noindex: true,
            ..Default::default()
        }));
    };
    if att.file_state.as_deref() == Some("deleted") {
        if att.user_id != viewer {
            // `404_message` in `formats: [:html]`
            return Err(Fallback("files#show JSON deleted file"));
        }
        // the uploader: no flash for JSON
        let mut res = call.json(serde_json::json!({ "deleted": true }));
        let h = res.headers_mut();
        h.insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
        h.insert(axum::http::header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        h.insert(axum::http::header::PRAGMA, HeaderValue::from_static("no-cache"));
        return Ok(res);
    }
    let ct = att.content_type.as_deref().unwrap_or("").to_string();
    if super::show_html::needs_media_object(&att) {
        return Err(Fallback("files#show JSON build_media_object"));
    }
    let verifier = call.params.get("verifier").filter(|v| !v.is_empty()).map(str::to_string);
    let domain_root = AccountId(call.ctx.domain_root_account.id);
    let now = call.ctx.clock.now_naive();
    let mut perm = FilePerm::load(&call, FilesScope { attachments: vec![att.id], ..FilesScope::default() }).await?;
    if !check_attachment_access(pool, &mut perm, &att, viewer, verifier.as_deref(), None, "read", domain_root, now).await? {
        return Ok(super::unauthorized(&call));
    }
    if !check_attachment_access(pool, &mut perm, &att, viewer, verifier.as_deref(), None, "download", domain_root, now).await? {
        // `access_allowed(..., no_error_on_failure: true)`: the bare attachment
        let mut out = Map::new();
        out.insert("workflow_state".into(), att.workflow_state.clone().map_or(Value::Null, Value::String));
        out.insert("content_type".into(), Value::String(ct));
        if let Some(m) = &att.media_entry_id {
            out.insert("media_entry_id".into(), Value::String(m.clone()));
        }
        let mut res = call.json(serde_json::json!({ "attachment": out }));
        let h = res.headers_mut();
        h.insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
        h.insert(axum::http::header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        h.insert(axum::http::header::PRAGMA, HeaderValue::from_static("no-cache"));
        return Ok(res);
    }
    let services = canvas_db::accounts::layout(pool, domain_root.0).await?.and_then(|a| a.allowed_services);
    let previewable = google_docs_previewable(services.as_deref(), &ct);
    let public_url = if previewable { Some(public_download_url(&call, &mut perm, &att).await?) } else { None };

    let includes = vec!["enhanced_preview_url".to_string()];
    let in_app = call.ctx.login.as_ref().is_some_and(|l| matches!(l.source, crate::Source::Session));
    let need = AttachmentNeed {
        attachments: vec![att.id],
        folders: vec![],
        include_users: false,
        include_canvadoc_id: false,
        can_view_hidden: None,
        now: Some(now),
    };
    let arows = AttachmentRows::load(pool, &need, domain_root.0).await?;
    let facts = &perm.facts;
    let enc_key = call.ctx.app.encryption_keys.first().map(String::as_str);
    let body = perm
        .flags
        .settle(&perm.env, |features| {
            let p = Policy::new(facts, features, now);
            attachment_json(
                &p,
                &arows,
                viewer,
                domain_root.0,
                &call.origin,
                att.id,
                &AttachmentUrlOpts { verifier: verifier.as_deref(), location: None },
                &AttachmentOpts {
                    includes: &includes,
                    in_app,
                    encryption_key: enc_key,
                    ..AttachmentOpts::default()
                },
            )
        })
        .await
        .map_err(crate::api::raised::db_err)?
        .map_err(|u| Fallback(u.0))?;

    let mut out = Map::new();
    out.insert("workflow_state".into(), att.workflow_state.clone().map_or(Value::Null, Value::String));
    out.insert("content_type".into(), Value::String(ct));
    if let Some(m) = &att.media_entry_id {
        out.insert("media_entry_id".into(), Value::String(m.clone()));
    }
    if let Some(u) = public_url {
        out.insert("public_url".into(), Value::String(u));
    }
    out.extend(body);
    // `doc_preview_json`: `canvadoc_session_url` unless locked
    if out.get("locked_for_user") != Some(&Value::Bool(true)) {
        let iwork = perm
            .ask(|p| p.feature_enabled(domain_root, "docviewer_enable_iwork_files"))
            .await?;
        let cd_url = crate::file_store::doc_preview_canvadoc_url(
            &arows,
            &att,
            viewer,
            iwork,
            enc_key,
            call.params.get("access_token"),
        );
        out.insert("canvadoc_session_url".into(), cd_url.map_or(Value::Null, Value::String));
    }
    let mut wrapper = Map::new();
    wrapper.insert("attachment".into(), Value::Object(out));

    // `log_asset_access(attachment, "files", "files")`, logged by the
    // after_action in the owner's own context
    if canvas_db::settings::plugin_setting(pool, "asset_user_access_logs").await?.is_some() {
        return Err(Fallback("asset_user_access_logs plugin"));
    }
    let mut res = call.json(Value::Object(wrapper));
    canvas_db::users_file_access::log_user_file_access(
        pool,
        uid,
        att.id,
        att.display_name.as_deref(),
        att.root_account_id,
        now,
    )
    .await?;
    let h = res.headers_mut();
    h.insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
    h.insert(axum::http::header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(axum::http::header::PRAGMA, HeaderValue::from_static("no-cache"));
    Ok(res)
}
