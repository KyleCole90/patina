//! `CollaborationsController` web actions: `destroy` (`DELETE`, or `POST` with
//! `_method=delete`, from `ui/features/collaborations/jquery/index.js`) and `show`.

use crate::page::error_pages::ErrorAt;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::groups_collab_store::{self as gdb, CollaborationFullRow};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::UserId;
use serde_json::{Map, Value, json};
use yaml_rust2::{Yaml, YamlLoader};

use super::collab_conf::check_collaborations_configured;
use super::{ContextObj, Outcome, api_prologue, find_course, find_group, local_id, proxy_with_reason, viewer_id};
use crate::AppState;
use crate::api::{self, Call, Fallback};
use crate::routes::courses::{Perm, accept_language, unauthorized};

#[derive(Clone, Copy)]
enum Kind {
    Course,
    Group,
}

fn wants_json(req: &Request) -> bool {
    let p = req.uri().path();
    p.ends_with(".json")
        || p.starts_with("/api/")
        || req
            .headers()
            .get(axum::http::header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|a| a.contains("application/json"))
}

/// `collaborations#create`: `verify_authenticity_token` runs before anything
/// else, so a request whose CSRF token doesn't match gets Rails' `AUT`
/// answer from the shared filter. A create itself (Google Docs, Etherpad,
/// LTI content items) goes to Rails.
pub async fn create(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |_call| async move { Err(Fallback("collaborations create")) }).await
}

pub async fn course_destroy(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve(app, req, Kind::Course, ctx, id, false).await
}

pub async fn course_method_override(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    if !wants_json(&req) {
        return super::collab_update::update_html(app, req, false, ctx, id).await;
    }
    serve(app, req, Kind::Course, ctx, id, true).await
}

pub async fn group_destroy(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve(app, req, Kind::Group, ctx, id, false).await
}

pub async fn course_update(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    super::collab_update::update_html(app, req, false, ctx, id).await
}

pub async fn group_update(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    super::collab_update::update_html(app, req, true, ctx, id).await
}

pub async fn group_method_override(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    if !wants_json(&req) {
        return super::collab_update::update_html(app, req, true, ctx, id).await;
    }
    serve(app, req, Kind::Group, ctx, id, true).await
}

async fn serve(app: AppState, req: Request, kind: Kind, ctx: String, id: String, overridden: bool) -> Response {
    if !wants_json(&req) {
        return proxy_with_reason(app, req, "collaborations web write HTML redirect").await;
    }
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    let path = req.uri().path().to_string();
    let xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    api::serve_json(app, req, move |call| async move {
        if overridden {
            let method = call.params.get("_method").map(str::to_ascii_lowercase);
            match method.as_deref() {
                Some("delete") => {}
                Some("put") | Some("patch") => return Err(Fallback("collaborations web update")),
                _ => return Err(Fallback("POST without _method override")),
            }
        }
        let me = viewer_id(&call);
        let pool = call.ctx.app.db.default_pool().clone();
        let res = destroy_action(call, kind, ctx, id, lang, xhr, headers, path).await?;
        with_user_id(res, &pool, me).await
    })
    .await
}

async fn destroy_action(
    call: Call,
    kind: Kind,
    raw_ctx: String,
    raw_id: String,
    lang: Option<String>,
    xhr: bool,
    headers: axum::http::HeaderMap,
    path: String,
) -> Outcome {
    if let Some(res) = crate::routes::users::become_user_redirect(&call, &headers, &path).await? {
        return Ok(res);
    }
    if let Some(res) = api_prologue(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");
    let collab_id = local_id(&raw_id)?;

    // require_context, require_collaborations_configured, reject_student_view_student
    let (ctx_type, ctx_id, account_id) = match kind {
        Kind::Course => {
            let course = find_course(&call, &raw_ctx).await?.map_err(|_| Fallback::not_found_at(ErrorAt::default()))?;
            ("Course", course.id, course.account_id)
        }
        Kind::Group => {
            let group = find_group(&call, &raw_ctx).await?.map_err(|_| Fallback::not_found_at(ErrorAt::default()))?;
            ("Group", group.id, group.account_id)
        }
    };
    if !check_collaborations_configured(&call, ctx_type, ctx_id, account_id).await? {
        let path = format!("/{}s/{ctx_id}", ctx_type.to_ascii_lowercase());
        return super::before::collaborations_not_configured(&call, &path).await;
    }
    if gdb::user_has_student_view_enrollment(pool, me).await? {
        // `reject_student_view_student`; only JSON reaches here
        return crate::routes::modules::web_unauthorized(&call, true);
    }

    let Some(collab) = gdb::find_context_collaboration(pool, ctx_type, ctx_id, collab_id).await? else {
        if !xhr {
            return Err(Fallback::not_found_at(ErrorAt::new(ctx_type, ctx_id, Some("collaborations"))));
        }
        return Ok(web_not_found());
    };

    // `Collaboration` policy `:delete`
    let (ctx_delete, ctx_create) = match kind {
        Kind::Course => {
            let course = find_course(&call, &raw_ctx).await?.map_err(|_| Fallback::not_found_at(ErrorAt::default()))?;
            let ctx = ContextObj::Course(course);
            let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
            perm.ask(|p| {
                (
                    ctx.grants(p, Some(UserId(me)), "manage_course_content_delete"),
                    ctx.grants(p, Some(UserId(me)), "create_collaborations"),
                )
            })
            .await?
        }
        Kind::Group => {
            let scope = GroupScope {
                users: vec![UserId(me)],
                groups: vec![ctx_id],
                ..Default::default()
            };
            let mut perm = Perm::load(&call, &scope).await?;
            perm.ask(|p| {
                let pg = &p.facts.group_facts.groups[&ctx_id];
                (
                    p.grants(pg, Some(UserId(me)), "manage_course_content_delete"),
                    p.grants(pg, Some(UserId(me)), "create_collaborations"),
                )
            })
            .await?
        }
    };
    let is_author = collab.user_id == Some(me);
    if !(ctx_delete || (is_author && ctx_create)) {
        return Ok(unauthorized(&call));
    }

    if collab.kind.as_deref() == Some("GoogleDocsCollaboration")
        && crate::routes::submissions::value_to_boolean(call.params.get("delete_doc"))
    {
        return Err(Fallback("collaboration delete_doc Google Drive call"));
    }
    if collab.uuid.is_none() {
        return Err(Fallback("collaboration without uuid (assign_uuid)"));
    }
    if let Some(author) = collab.user_id {
        if !gdb::collaboration_has_author_row(pool, collab.id, author).await? {
            return Err(Fallback("collaboration author missing a collaborator row"));
        }
    }
    let data = data_json(collab.data.as_deref())?;

    let now = call.ctx.clock.now_naive();
    gdb::soft_delete_collaboration(pool, collab.id, ctx_type, ctx_id, now).await?;

    let mut after = collab;
    after.workflow_state = "deleted".into();
    after.deleted_at = Some(now);
    after.updated_at = now;
    Ok(call.json(json!({ "collaboration": collaboration_as_json(&after, data) })))
}

/// `serialize :data`: Rails stores a YAML scalar (Google Docs writes a JSON string).
fn data_json(raw: Option<&str>) -> Result<Value, Fallback> {
    let Some(raw) = raw else { return Ok(Value::Null) };
    let docs = YamlLoader::load_from_str(raw).map_err(|_| Fallback("collaboration data YAML"))?;
    match docs.first() {
        None | Some(Yaml::Null) => Ok(Value::Null),
        Some(Yaml::String(s)) => Ok(json!(s)),
        Some(_) => Err(Fallback("collaboration data YAML")),
    }
}

/// `Collaboration#as_json` (every column except `serialization_excludes` `uuid` and the STI `type`).
fn collaboration_as_json(c: &CollaborationFullRow, data: Value) -> Value {
    // Rails emits the attributes `destroy` and the before_save hooks wrote first
    // (context_id, workflow_state, deleted_at, context_code, root_account_id), then the rest.
    let t = |v: Option<chrono::NaiveDateTime>| canvas_serializers::time(v);
    let mut m = Map::new();
    m.insert("context_id".into(), json!(c.context_id));
    m.insert("workflow_state".into(), json!(c.workflow_state));
    m.insert("deleted_at".into(), t(c.deleted_at));
    m.insert("context_code".into(), json!(c.context_code));
    m.insert("root_account_id".into(), json!(c.root_account_id));
    m.insert("id".into(), json!(c.id));
    m.insert("collaboration_type".into(), json!(c.collaboration_type));
    m.insert("document_id".into(), json!(c.document_id));
    m.insert("user_id".into(), json!(c.user_id));
    m.insert("context_type".into(), json!(c.context_type));
    m.insert("url".into(), json!(c.url));
    m.insert("data".into(), data);
    m.insert("created_at".into(), t(Some(c.created_at)));
    m.insert("updated_at".into(), t(Some(c.updated_at)));
    m.insert("description".into(), json!(c.description));
    m.insert("title".into(), json!(c.title));
    m.insert("resource_link_lookup_uuid".into(), json!(c.resource_link_lookup_uuid));
    Value::Object(m)
}

/// Rails' web 404 for an XHR request (`ActiveRecord::RecordNotFound` in `rescue_action_in_public`).
fn web_not_found() -> Response {
    use axum::http::{HeaderValue, StatusCode, header};
    use axum::response::IntoResponse;
    let body = json!({ "errors": { "base": "Unexpected error, ID: unknown" }, "status": "404 Not Found" });
    let mut res = (StatusCode::NOT_FOUND, body.to_string()).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res
}

/// `CollaborationsController#show` for a course. Ported: a Google Docs collaboration the
/// viewer may read but has no `google_drive` user service for, which redirects to the
/// OAuth flow. Opening a document (`authorize_user`, LTI launches) stays with Rails.
pub async fn course_show(
    State(app): State<AppState>,
    Path((ctx, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let path_and_query = req.uri().path_and_query().map(|p| p.as_str().to_string()).unwrap_or_default();
    let headers = req.headers().clone();
    api::serve(app, req, move |call| async move {
        let me = viewer_id(&call);
        let pool = call.ctx.app.db.default_pool().clone();
        let mut res = show_action(call, ctx, id, lang, path_and_query, headers).await?;
        if res.status() == axum::http::StatusCode::FOUND {
            use axum::http::{HeaderValue, header};
            let h = res.headers_mut();
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        }
        with_user_id(res, &pool, me).await
    })
    .await
}

async fn show_action(
    call: Call,
    raw_ctx: String,
    raw_id: String,
    lang: Option<String>,
    path_and_query: String,
    headers: axum::http::HeaderMap,
) -> Outcome {
    let path = path_and_query.split('?').next().unwrap_or("");
    if let Some(res) = crate::routes::users::become_user_redirect(&call, &headers, path).await? {
        return Ok(res);
    }
    if call.ctx.login.is_none() {
        return Err(Fallback("collaborations#show without a login"));
    }
    // masquerading is answered below, after the read check
    crate::routes::courses::english(&call, lang.as_deref()).await?;
    let masquerading = call.ctx.login.as_ref().is_some_and(|l| l.real.is_some());
    let pool = call.ctx.app.db.default_pool();
    let me = viewer_id(&call).expect("require_user");
    let collab_id = local_id(&raw_id)?;
    let course = find_course(&call, &raw_ctx)
        .await?
        .map_err(|_| Fallback::not_found_at(ErrorAt::default()))?;
    if !check_collaborations_configured(&call, "Course", course.id, course.account_id).await? {
        return super::before::collaborations_not_configured(&call, &format!("/courses/{}", course.id)).await;
    }
    if gdb::user_has_student_view_enrollment(pool, me).await? {
        return Err(Fallback("collaborations student view"));
    }
    let Some(collab) = gdb::find_context_collaboration(pool, "Course", course.id, collab_id).await? else {
        return Err(Fallback::not_found_at(ErrorAt::new("Course", course.id, Some("collaborations"))));
    };
    if collab.kind.as_deref() != Some("GoogleDocsCollaboration") {
        return Err(Fallback("collaborations HTML page / LTI redirect"));
    }
    // `Collaboration` policy `:read`
    let ctx = ContextObj::Course(course.clone());
    let mut perm = Perm::load(&call, &ctx.scope(Some(me))).await?;
    let (edit, delete) = perm
        .ask(|p| {
            (
                ctx.grants(p, Some(UserId(me)), "manage_course_content_edit"),
                ctx.grants(p, Some(UserId(me)), "manage_course_content_delete"),
            )
        })
        .await?;
    let can_read = collab.user_id == Some(me)
        || edit
        || delete
        || gdb::user_is_collaborator(pool, collab.id, me).await?;
    if !can_read {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Course", course.id, Some("collaborations"))));
    }
    // `GoogleDrive::MasqueradingException` (captured at :warn, so no ErrorReport)
    if masquerading {
        // write-safety: this branch returns
        gdb::touch_collaboration(pool, collab.id, call.ctx.clock.now_naive()).await?;
        return masquerade_flash_redirect(&call, &headers, course.id);
    }
    // `valid_user?`: Google Docs needs the viewer's google_drive service
    if collab.user_id.is_some() && gdb::user_has_any_google_drive_service(pool, me).await? {
        return Err(Fallback("collaborations HTML page / LTI redirect"));
    }
    gdb::touch_collaboration(pool, collab.id, call.ctx.clock.now_naive()).await?;
    let return_to: String =
        form_urlencoded::byte_serialize(format!("{}{path_and_query}", call.origin).as_bytes()).collect();
    let location = format!("{}/oauth?return_to={return_to}&service=google_drive", call.origin);
    Ok(crate::redirect::found(&location))
}

/// `flash[:error]` and a redirect to the course's collaborations list.
fn masquerade_flash_redirect(call: &Call, headers: &axum::http::HeaderMap, course_id: i64) -> Outcome {
    use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_hash};
    let key = &call.ctx.app.cookie_key;
    let now = call.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, now);
    let msg = "Viewing a collaboration while acting as another user is not permitted.";
    let msg = SessionVal::Str(msg.as_bytes().to_vec(), canvas_core::marshal::Encoding::Utf8);
    sess.set(
        "flash",
        marshal_hash(vec![
            ("discard", SessionVal::Array(Vec::new())),
            ("flashes", marshal_hash(vec![("error", msg)])),
        ]),
    );
    let mut res = crate::redirect::found(&format!("{}/courses/{course_id}/collaborations", call.origin));
    res.headers_mut().append(axum::http::header::SET_COOKIE, sess.to_set_cookie(key, now));
    Ok(res)
}

/// `ApplicationController#set_response_headers`: `X-Canvas-User-Id` for a logged-in user.
async fn with_user_id(mut res: Response, pool: &canvas_db::PgPool, me: Option<i64>) -> Outcome {
    if let Some(uid) = me {
        let global = canvas_db::default_shard_id(pool).await? * 10_000_000_000_000 + uid;
        res.headers_mut().insert("x-canvas-user-id", axum::http::HeaderValue::from(global));
    }
    Ok(res)
}
