//! `collaborations#update` from the web form (`POST` with `_method=put`) on a
//! Google Docs collaboration. `update_members` runs `generate_document`: with
//! no document, `create_doc` first refreshes the author's Google token
//! (Signet's form POST to Google); with one, `save!` writes the form's fields
//! and `remove_users_from_document`'s `acl_remove` refreshes the token. When
//! Google refuses it (400, 401, 403), googleauth raises
//! `Google::Auth::AuthorizationError` with Google's answer and Rails renders
//! its 500. The token request doesn't depend on the save, so it's made first:
//! any other answer goes to Rails before anything is written.

use crate::page::error_pages::ErrorAt;
use axum::extract::Request;
use axum::response::{IntoResponse, Response};
use canvas_db::groups_collab_store as gdb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::UserId;

use super::collab_conf::check_collaborations_configured;
use super::collab_conf_html::yaml_get_str_pub as yaml_str;
use super::{ContextObj, find_course, find_group, local_id};
use crate::AppState;
use crate::api::{Call, Encoding, Fallback};
use crate::canvas_http;
use crate::page::{self, CourseShell, GroupShell, Page, Req, Shell};
use crate::rescue::{Action, Raised, RequestFacts};
use crate::routes::courses::Perm;

/// `UserRefreshCredentials::TOKEN_CRED_URI`.
const TOKEN_URI: &str = "https://oauth2.googleapis.com/token";

pub(super) async fn update_html(app: AppState, req: Request, group: bool, raw_ctx: String, raw_id: String) -> Response {
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 1 << 20).await else {
        return axum::http::StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    // Rack's `MethodOverride` turns a form's `_method` into the request method the report records
    let mut seen = parts.clone();
    match crate::api::Params::from_query(&String::from_utf8_lossy(&bytes)).get("_method").map(str::to_ascii_uppercase).as_deref() {
        Some("PUT") => seen.method = axum::http::Method::PUT,
        Some("PATCH") => seen.method = axum::http::Method::PATCH,
        _ => {}
    }
    let facts = RequestFacts::with_body(&seen, &bytes);
    let is_put_or_patch = matches!(parts.method, axum::http::Method::PUT | axum::http::Method::PATCH);
    let xhr = parts.headers.get("x-requested-with").and_then(|v| v.to_str().ok()).is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let csrf_header = parts.headers.get("x-csrf-token").and_then(|v| v.to_str().ok()).map(str::to_string);
    let req = Request::from_parts(parts, axum::body::Body::from(bytes));
    page::serve_csrf_exempt(app, req, move |r| async move {
        update(r, facts, csrf_header, is_put_or_patch, xhr, group, raw_ctx, raw_id).await
    })
    .await
}

async fn update(
    r: Req,
    facts: RequestFacts,
    csrf_header: Option<String>,
    is_put_or_patch: bool,
    xhr: bool,
    group: bool,
    raw_ctx: String,
    raw_id: String,
) -> Result<Response, Fallback> {
    if !is_put_or_patch && !matches!(r.params.get("_method").map(str::to_ascii_lowercase).as_deref(), Some("put" | "patch")) {
        return Err(Fallback("collaborations web write HTML redirect"));
    }
    // `verify_authenticity_token`
    if ![r.params.get("authenticity_token"), csrf_header.as_deref()].iter().any(|t| r.ctx.csrf.accepts(*t)) {
        return Err(Fallback("CSRF token"));
    }
    let Some(me) = r.ctx.login.as_ref().map(|l| l.user.id) else {
        return Err(Fallback("collaborations update without a login"));
    };
    if r.params.has("contentItems") || r.params.has("become_user_id") {
        return Err(Fallback("collaborations web update"));
    }
    let Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format } = r;
    let call = Call { origin: format!("{scheme}://{host}"), ctx, params, enc: Encoding::default() };
    let pool = call.ctx.app.db.default_pool();
    let collab_id = local_id(&raw_id)?;

    // require_context, require_collaborations_configured, reject_student_view_student
    let (ctx_type, ctx_id, account_id) = if group {
        let g = find_group(&call, &raw_ctx).await?.map_err(|_| Fallback::not_found_at(ErrorAt::default()))?;
        ("Group", g.id, g.account_id)
    } else {
        let c = find_course(&call, &raw_ctx).await?.map_err(|_| Fallback::not_found_at(ErrorAt::default()))?;
        ("Course", c.id, c.account_id)
    };
    if !check_collaborations_configured(&call, ctx_type, ctx_id, account_id).await? {
        let path = format!("/{}s/{ctx_id}", ctx_type.to_ascii_lowercase());
        return super::before::collaborations_not_configured(&call, &path).await;
    }
    if gdb::user_has_student_view_enrollment(pool, me).await? {
        if html_format {
            return Err(Fallback("collaborations student view html"));
        }
        return crate::routes::modules::web_unauthorized(&call, true);
    }
    let Some(collab) = gdb::find_context_collaboration(pool, ctx_type, ctx_id, collab_id).await? else {
        return Err(Fallback::not_found_at(ErrorAt::new(ctx_type, ctx_id, Some("collaborations"))));
    };

    // `authorized_action(@collaboration, @current_user, :update)`
    let (edit, create) = if group {
        let scope = GroupScope { users: vec![UserId(me)], groups: vec![ctx_id], ..Default::default() };
        let mut perm = Perm::load(&call, &scope).await?;
        perm.ask(|p| {
            let pg = &p.facts.group_facts.groups[&ctx_id];
            (p.grants(pg, Some(UserId(me)), "manage_course_content_edit"), p.grants(pg, Some(UserId(me)), "create_collaborations"))
        })
        .await?
    } else {
        let course = find_course(&call, &raw_ctx).await?.map_err(|_| Fallback::not_found_at(ErrorAt::default()))?;
        let c = ContextObj::Course(course);
        let mut perm = Perm::load(&call, &c.scope(Some(me))).await?;
        perm.ask(|p| (c.grants(p, Some(UserId(me)), "manage_course_content_edit"), c.grants(p, Some(UserId(me)), "create_collaborations")))
            .await?
    };
    if !(edit || (collab.user_id == Some(me) && create)) {
        return Err(Fallback::unauthorized_at(ErrorAt::new(ctx_type, ctx_id, Some("collaborations"))));
    }

    if collab.kind.as_deref() != Some("GoogleDocsCollaboration") || collab.workflow_state == "deleted" {
        return Err(Fallback("collaborations web update"));
    }
    let Some(author) = collab.user_id else {
        return Err(Fallback("collaborations web update"));
    };
    // `@collaboration.attributes = params.require(:collaboration).permit(:title, :description, :url)`
    let field = |name: &str| -> Result<Option<String>, Fallback> {
        match call.params.value(&format!("collaboration[{name}]")) {
            None => Ok(None),
            Some(crate::api::Param::Null) => Ok(Some(String::new())),
            Some(p) => p.text().map(|t| Some(t.to_string())).ok_or(Fallback("collaboration param shape")),
        }
    };
    let title = field("title")?.unwrap_or_else(|| collab.title.clone());
    let description = match field("description")? {
        Some(d) => Some(d),
        None => collab.description.clone(),
    };
    let url = match field("url")? {
        Some(u) => Some(u),
        None => collab.url.clone(),
    };
    let has_doc = collab.document_id.is_some();
    if has_doc {
        // `save!`'s validations, and `include_author_as_collaborator` finding the author's row
        if title.trim().is_empty() || title.chars().count() > 255 || collab.uuid.is_none() {
            return Err(Fallback("collaborations web update validation"));
        }
        if !gdb::collaboration_has_author_row(pool, collab.id, author).await? {
            return Err(Fallback("collaboration author missing a collaborator row"));
        }
    }
    // `google_drive_for_user`: the author's tokens, else `NoTokenError`
    let Some((Some(refresh_token), Some(_access_token))) = canvas_db::google_drive_rows::google_drive_tokens(pool, author).await? else {
        return Err(Fallback("GoogleDrive::NoTokenError"));
    };
    // `GoogleDrive::Connection.config`: the plugin's settings, `client_secret` decrypted
    let Some((settings, disabled)) = canvas_db::google_drive_rows::google_drive_plugin(pool).await? else {
        return Err(Fallback("GoogleDrive config file"));
    };
    if disabled == Some(true) {
        return Err(Fallback("GoogleDrive config file"));
    }
    let client_id = yaml_str(settings.as_deref(), "client_id");
    let client_secret = match (yaml_str(settings.as_deref(), "client_secret_enc"), yaml_str(settings.as_deref(), "client_secret_salt")) {
        (None, _) => None,
        (Some(enc), Some(salt)) => Some(
            canvas_core::security::decrypt_password(&enc, &salt, "instructure_plugin_setting", &call.ctx.app.encryption_keys)
                .ok_or(Fallback("GoogleDrive client secret"))?,
        ),
        _ => return Err(Fallback("GoogleDrive client secret")),
    };

    // `force_token_update`: no `expires_at`, so `refresh!`
    let mut form = vec![("grant_type", "refresh_token"), ("refresh_token", refresh_token.as_str())];
    if let Some(id) = client_id.as_deref() {
        form.push(("client_id", id));
    }
    if let Some(secret) = client_secret.as_deref() {
        form.push(("client_secret", secret));
    }
    let res = canvas_http::faraday_post_form(TOKEN_URI, &form)
        .await
        .map_err(|_| Fallback("Google token refresh transport error"))?;
    if !matches!(res.status, 400 | 401 | 403) {
        // a token (then Drive's own calls), or an error googleauth retries
        return Err(Fallback("Google token refresh answered"));
    }
    if has_doc {
        // `generate_document`'s `save!` (title, description, url), then `touch_context`
        let now = call.ctx.clock.now_naive();
        let changed = title != collab.title || description != collab.description || url != collab.url;
        canvas_db::google_drive_rows::save_collaboration(
            pool,
            collab.id,
            changed.then_some((title.as_str(), description.as_deref(), url.as_deref())),
            ctx_type,
            ctx_id,
            now,
        )
        .await?;
    }
    // after the save above, a fallback would redo it
    let aw = |f: Fallback| if has_doc { Fallback::after_write(f) } else { f };
    // Signet's `Signet::AuthorizationError`, wrapped by googleauth (its cause)
    let body = String::from_utf8_lossy(&res.body);
    let body = body.trim();
    let signet = if body.is_empty() {
        "Authorization failed.".to_string()
    } else {
        format!("Authorization failed.  Server message:\n{body}")
    };
    let message = format!("{signet} caused by {signet}");

    let Call { ctx, params, .. } = call;
    let req = Req { ctx, params, host, scheme, path, fullpath, accept_language, user_agent, test_host, cdn_host, html_format };
    // write-safety: `aw` answers AFTER_WRITE once the save above ran
    let shell = Shell::load(&req).await.map_err(aw)?;
    let (ctx_key, id_s) = (if group { "group_id" } else { "course_id" }, raw_id.clone());
    let act = Action {
        controller: "collaborations",
        action: "update",
        path_params: &[(ctx_key, raw_ctx.as_str()), ("id", id_s.as_str())],
        format_json: false,
        context: Some((ctx_type, ctx_id)),
    };
    let raised = Raised { class: "Google::Auth::AuthorizationError", message: &message };
    // the layout keeps `@context` (its navigation, `active_tab`, ENV); `render_rescue_action`
    // clears the crumbs. XHR renders JSON (`render_xhr_exception`) and skips the layout.
    let p = if xhr {
        Page::default()
    } else {
        let mut p = if group {
            // write-safety: `aw` answers AFTER_WRITE once the save above ran
            let g = GroupShell::load(&req, &shell, ctx_id, &[]).await.map_err(aw)?;
            g.page(Page { active_tab: Some("collaborations"), ..Page::default() })
        } else {
            // write-safety: `aw` answers AFTER_WRITE once the save above ran
            let course = CourseShell::load(&req, &shell, ctx_id, &[]).await.map_err(aw)?;
            course.page(Page { active_tab: Some("collaborations"), ..Page::default() })
        };
        p.crumbs.clear();
        p.crumb_ids.clear();
        p.context_crumbs = 0;
        p
    };
    // write-safety: aw maps it to AFTER_WRITE after the save
    crate::rescue::server_error(&req, &shell, &facts, &act, &raised, p)
        .await
        .map_err(aw)
}
