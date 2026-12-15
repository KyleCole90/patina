//! CollaborationsController#update for the HTML form and Rack method overrides.
//! Share the document write and membership callbacks with the JSON action.

use crate::page::error_pages::ErrorAt;
use axum::extract::Request;
use axum::response::{IntoResponse, Response};
use canvas_db::groups_collab_store as gdb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::UserId;

use super::collab_conf::check_collaborations_configured;
use super::{ContextObj, find_course, find_group, local_id};
use crate::AppState;
use crate::api::{Call, Encoding, Fallback};
use crate::page::{self, Req};
use crate::routes::courses::Perm;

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
        Some("DELETE") if parts.method == axum::http::Method::POST => {
            use super::collab_writes::{Kind, serve};
            let kind = if group { Kind::Group } else { Kind::Course };
            let req = Request::from_parts(parts, axum::body::Body::from(bytes));
            return serve(app, req, kind, raw_ctx, raw_id, true).await;
        }
        _ => {}
    }
    let headers = seen.headers.clone();
    let is_put_or_patch = matches!(parts.method, axum::http::Method::PUT | axum::http::Method::PATCH);
    let xhr = parts.headers.get("x-requested-with").and_then(|v| v.to_str().ok()).is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let csrf_header = parts.headers.get("x-csrf-token").and_then(|v| v.to_str().ok()).map(str::to_string);
    let req = Request::from_parts(parts, axum::body::Body::from(bytes.clone()));
    page::serve_csrf_exempt(app.clone(), req, move |r| async move {
        let response = update(r, headers, csrf_header, is_put_or_patch, xhr, group, raw_ctx, raw_id).await?;
        Ok(crate::api::finish_committed(&app, seen, bytes, response).await)
    })
    .await
}

async fn update(
    r: Req,
    headers: axum::http::HeaderMap,
    csrf_header: Option<String>,
    is_put_or_patch: bool,
    xhr: bool,
    group: bool,
    raw_ctx: String,
    raw_id: String,
) -> Result<Response, Fallback> {
    if !is_put_or_patch && !matches!(r.params.get("_method").map(str::to_ascii_lowercase).as_deref(), Some("put" | "patch")) {
        return Err(Fallback::method_override_or_no_route(r.params.get("_method")));
    }
    // `verify_authenticity_token`
    crate::api::verify_authenticity_token(&r.ctx, &r.params, csrf_header.as_deref())?;
    let Some(me) = r.ctx.login.as_ref().map(|l| l.user.id) else {
        return Err(Fallback::LOGIN_REQUIRED);
    };
    if let Some(res) = crate::routes::users::become_user_redirect_at(&r.ctx, &r.params, &r.base_url(), &headers, &r.path).await? {
        return Ok(res);
    }
    let html_format = r.html_format;
    let call = Call { origin: r.base_url(), ctx: r.ctx, params: r.params, enc: Encoding::default() };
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
            return Err(Fallback::unauthorized_at(ErrorAt::new(ctx_type, ctx_id, Some("collaborations"))));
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

    use super::collab_writes::{Kind, save_document};
    let kind = if group { Kind::Group } else { Kind::Course };
    let res = save_document(&call, kind, ctx_id, collab.root_account_id, me, Some(&collab),
                            create, false, true, &headers).await?;
    Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res))
}
