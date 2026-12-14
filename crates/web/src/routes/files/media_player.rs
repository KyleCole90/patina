//! `media_objects#iframe_media_player` (`GET /media_attachments_iframe/:attachment_id`)
//! and `media_objects#show` (`GET /media_attachments/:attachment_id/info`) for
//! an attachment with a media entry.
//!
//! Both build `media_attachment_api_json`, whose `media_sources` builds a
//! `CanvasKaltura::ClientV3`. With no Kaltura plugin settings, its
//! `initialize` raises `NoMethodError` on the nil config, which
//! `rescue_action_in_public` turns into an `ErrorReport` and the 500 page.
//! With Kaltura configured the request goes to Rails.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::files_store as fdb;
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::AccountId;

use super::{FilePerm, check_attachment_access, parse_numeric_id, viewer_id};
use crate::AppState;
use crate::api::{Call, Encoding, Fallback};
use crate::page::{self, Page, Req, Shell};
use crate::rescue::{Action, Raised, RequestFacts};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Iframe,
    Info,
}

pub(super) async fn iframe(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    serve(app, id, req, Kind::Iframe).await
}

pub(super) async fn info(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    serve(app, id, req, Kind::Info).await
}

async fn serve(app: AppState, id: String, req: Request, kind: Kind) -> Response {
    let (parts, body) = req.into_parts();
    let facts = RequestFacts::new(&parts);
    let headers = parts.headers.clone();
    page::serve(app, Request::from_parts(parts, body), move |r| action(r, facts, headers, id, kind)).await
}

async fn action(
    req: Req,
    facts: RequestFacts,
    headers: axum::http::HeaderMap,
    raw_id: String,
    kind: Kind,
) -> Result<Response, Fallback> {
    if kind == Kind::Iframe {
        super::media_objects::check_media_token(&req.params)?;
    }
    let id = parse_numeric_id(&raw_id)?;
    let Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format } = req;
    let call = Call { origin: format!("{scheme}://{host}"), ctx, params, enc: Encoding::default() };
    let pool = call.ctx.app.db.default_pool();
    let att = fdb::attachment_by_id(pool, id).await?;
    let Some(att) = att else {
        // `render_unauthorized_action unless @attachment&.media_entry_id`
        return Err(super::media_objects::media_unauthorized());
    };
    if att.file_state.as_deref() == Some("deleted") || att.workflow_state.as_deref() == Some("deleted") {
        return Err(super::media_objects::media_unauthorized());
    }
    let Some(media_id) = att.media_entry_id.clone() else {
        return Err(super::media_objects::media_unauthorized());
    };
    let mo = canvas_db::media_objects_rows::find_media_object_by_media_id(pool, &media_id).await?;
    // `check_media_permissions`: `access_allowed(access_type: :download)`
    let viewer = viewer_id(&call);
    let now = call.ctx.clock.now_naive();
    let domain_root = AccountId(call.ctx.domain_root_account.id);
    let mut perm = FilePerm::load(&call, FilesScope { attachments: vec![att.id], ..FilesScope::default() }).await?;
    let allowed = check_attachment_access(pool, &mut perm, &att, viewer, call.params.get("verifier"), call.params.get("location"), "download", domain_root, now).await?;
    // `update` for `can_add_captions`, read before any write
    let can_update = check_attachment_access(pool, &mut perm, &att, viewer, None, None, "update", domain_root, now).await?;
    drop(perm);
    // the iframe without a media object builds no media JSON; `show` uses `MediaObject.new`
    let needs_sources = mo.is_some() || kind == Kind::Info;
    let kaltura = super::media_objects::kaltura_configured(pool).await?;
    // `load_media_object_from_service`'s `viewed!` runs before `check_media_permissions`
    let wrote = match &mo {
        Some(mo) => super::media_objects::viewed(pool, mo, Some(att.id), now).await?,
        None => false,
    };
    // an exception Rails raised too keeps its own report
    let after = |f: Fallback| if wrote && f.0 != Fallback::RAISED.0 { Fallback::after_write(f.0) } else { f };
    let Call { ctx, params, .. } = call;
    let asked_html = html_format;
    // `render_rescue_action` sets `request.format = :html` before rendering
    let req = Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format: html_format || !headers.contains_key("x-requested-with") };
    if !allowed && req.ctx.login.is_none() {
        // write-safety: the rescue renders the login redirect in Rust (the job is harmless to repeat anyway)
        return Err(super::media_objects::media_unauthorized());
    }
    let shell = if req.ctx.login.is_none() { Shell::load_anonymous(&req).await } else { Shell::load(&req).await };
    let shell = shell.map_err(after)?;
    if !allowed {
        if !asked_html {
            // write-safety: the rescue renders the JSON 401 in Rust (the job is harmless to repeat anyway)
            return Err(Fallback::UNAUTHORIZED);
        }
        let res = crate::routes::groups_collab::pages::render_unauthorized_no_context(&req, &shell, &headers).await;
        let mut res = res.map_err(after)?;
        // `check_media_permissions` halts before `set_response_headers` and `cache_buster`
        let hd = res.headers_mut();
        hd.remove("content-security-policy");
        hd.remove("pragma");
        hd.insert("cache-control", axum::http::HeaderValue::from_static("no-cache"));
        return Ok(res);
    }
    if kaltura || !needs_sources {
        return rendered(&req, &shell, &att, mo.as_ref(), kind, can_update, needs_sources, &headers).await.map_err(after);
    }
    let mut p = Page::default();
    // `set_layout_options`
    if req.params.has("embedded") {
        p.body_classes.push("embedded");
    }
    if kind == Kind::Iframe {
        p.title = Some(format!("Video Player - {}", att.display_name.as_deref().unwrap_or_default()));
    }
    let id_s = att.id.to_string();
    let act = Action {
        controller: "media_objects",
        action: if kind == Kind::Iframe { "iframe_media_player" } else { "show" },
        path_params: &[("attachment_id", &id_s)],
        format_json: false,
        context: None,
    };
    let raised = Raised { class: "NoMethodError", message: "undefined method '[]' for nil" };
    let mut res = crate::rescue::server_error(&req, &shell, &facts, &act, &raised, p).await.map_err(after)?;
    if kind == Kind::Iframe {
        embeddable(&mut res);
    }
    Ok(res)
}

/// The action's own answer: `show`'s JSON, or `iframe_media_player`'s
/// bare page with the media JSON in `js_env`.
#[allow(clippy::too_many_arguments)]
async fn rendered(
    req: &Req,
    shell: &Shell,
    att: &fdb::AttachmentRow,
    mo: Option<&canvas_db::media_objects_rows::MediaObjectRow>,
    kind: Kind,
    can_update: bool,
    needs_sources: bool,
    headers: &axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let call = Call { origin: format!("{}://{}", req.scheme, req.host), ctx: req.ctx.clone(), params: req.params.clone(), enc: Encoding::default() };
    let media = if needs_sources { Some(super::media_objects::media_attachment_api_json(&call, att, mo, can_update, kind != Kind::Info).await?) } else { None };
    if kind == Kind::Info {
        let mut res = call.json(media.unwrap_or(serde_json::Value::Null));
        let xhr = headers.get("x-requested-with").and_then(|v| v.to_str().ok()).is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
        super::w16_b2::apply_cache_buster(&mut res, xhr);
        return Ok(res);
    }
    let pool = req.ctx.app.db.default_pool();
    let mut env = serde_json::Map::new();
    if let Some(m) = media {
        env.insert("media_object".into(), m);
    }
    env.insert("attachment".into(), serde_json::json!(true));
    env.insert("attachment_id".into(), serde_json::json!(att.id));
    let mut action_features = Vec::new();
    if att.context_type.as_deref() == Some("Course")
        && let Some(cid) = att.context_id
    {
        let env_f = crate::routes::graphql::flag_env(&call).await?;
        let on = match canvas_flags::Target::load(&env_f, canvas_db::feature_flags::ContextRef::Course(cid))
            .await
            .map_err(crate::api::raised::db_err)?
        {
            Some(course) => env_f.feature_enabled(&course, "rce_studio_embed_improvements").await.map_err(crate::api::raised::db_err)?,
            None => false,
        };
        action_features.push(("rce_studio_embed_improvements", serde_json::json!(on)));
    }
    let _ = pool;
    iframe_page(req, shell, format!("Video Player - {}", att.display_name.as_deref().unwrap_or_default()), env, action_features).await
}

/// `iframe_media_player`'s page: `layouts/bare`, embeddable.
pub(super) async fn iframe_page(
    req: &Req,
    shell: &Shell,
    title: String,
    env: serde_json::Map<String, serde_json::Value>,
    action_features: Vec<(&'static str, serde_json::Value)>,
) -> Result<Response, Fallback> {
    let loading = crate::redirect::html_escape(&crate::i18n::t_inferred(&shell.locale, "Loading...", &[]));
    let mut p = Page {
        title: Some(title),
        bare: true,
        js_bundles: vec!["media_player_iframe_content"],
        css_bundles: vec!["media_player"],
        env,
        action_features,
        content: format!("<div id='player_container'>{loading}</div>"),
        ..Page::default()
    };
    if req.params.has("embedded") {
        p.body_classes.push("embedded");
    }
    let mut res = page::render(req, shell, p).await?;
    embeddable(&mut res);
    Ok(res)
}

/// `@embeddable`: `set_response_headers` adds no frame-ancestors.
fn embeddable(res: &mut Response) {
    res.headers_mut().remove("content-security-policy");
}
