//! `BlockEditorTemplatesApiController` (`/api/v1/courses/:course_id/block_editor_templates`).
//!
//! Every action is gated by the `block_editor` and `block_template_editor`
//! account flags (both `state: disabled`). With them off, `template_editor?`
//! is false for everyone, so the writes answer their 403 before touching a
//! row and `index` reaches its bare `render status: :forbidden`. With the definitions
//! enabled, editing depends on the user account and the course rights.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::{get, post, put};
use axum::Router;
use canvas_db::feature_flags::ContextRef;
use canvas_db::pages_store as db;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Value, json};
use crate::api::raised::db_err;
use crate::routes::courses::{Perm, ruby_array, unauthorized};

use super::ported;
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::routes::courses::{Outcome, accept_language, english, english_context, find_course, require_user};

pub fn routes() -> Router<AppState> {
    let base = "/api/v1/courses/{course_id}/block_editor_templates";
    Router::new()
        .route("/api/v1/courses/{course_id}/block_editor_templates", ported(get(index).post(create)))
        .route(&format!("{base}/can_edit"), ported(get(can_edit)))
        .route(&format!("{base}/{{id}}"), ported(put(update).delete(destroy)))
        .route(&format!("{base}/{{id}}/publish"), ported(post(publish)))
}

enum Act {
    Index,
    Create,
    Update(String),
    Publish(String),
    Destroy(String),
    CanEdit,
}

async fn index(State(app): State<AppState>, Path(c): Path<String>, req: Request) -> Response {
    serve(app, c, Act::Index, req).await
}
async fn create(State(app): State<AppState>, Path(c): Path<String>, req: Request) -> Response {
    serve(app, c, Act::Create, req).await
}
async fn can_edit(State(app): State<AppState>, Path(c): Path<String>, req: Request) -> Response {
    serve(app, c, Act::CanEdit, req).await
}
async fn update(State(app): State<AppState>, Path((c, id)): Path<(String, String)>, req: Request) -> Response {
    serve(app, c, Act::Update(id), req).await
}
async fn destroy(State(app): State<AppState>, Path((c, id)): Path<(String, String)>, req: Request) -> Response {
    serve(app, c, Act::Destroy(id), req).await
}
async fn publish(State(app): State<AppState>, Path((c, id)): Path<(String, String)>, req: Request) -> Response {
    serve(app, c, Act::Publish(id), req).await
}

async fn serve(app: AppState, course: String, act: Act, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| action(call, course, act, lang)).await
}

async fn action(
    call: Call,
    raw: String,
    act: Act,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    // the API's `require_user` halts before `require_context`
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;
    let me = call.ctx.login.as_ref().map(|l| l.user.id).expect("require_user guarantees login");
    if matches!(act, Act::Index) && !flag(&call, course.account_id, "block_editor").await? {
        // `render status: :forbidden` with no body renders the action's
        // template, and there is none: `rescue_from ActionView::MissingTemplate`
        // rescues at level :info, which writes no ErrorReport (so no id)
        let body = json!({ "errors": [{ "message": "An error occurred.", "error_code": "internal_server_error" }] });
        return Ok(call.error(ApiError::Json(axum::http::StatusCode::INTERNAL_SERVER_ERROR, body)));
    }
    // `template_editor?` / `global_template_editor?` start with
    // `@current_user.account.feature_enabled?` of both flags
    let pool = call.ctx.app.db.default_pool();
    let account = match canvas_db::unreg_a_rows::user_pseudonym_account(pool, me).await.map_err(api::raised::db_err)? {
        Some(a) => a,
        None => crate::site_admin::default_id(&call.ctx).await?,
    };
    let enabled = flag(&call, account, "block_editor").await?
        && flag(&call, account, "block_template_editor").await?;
    let (read, editor, global) = if enabled || matches!(act, Act::Index) {
        let scope = GroupScope {
            users: vec![UserId(me)],
            courses: vec![CourseId(course.id)],
            accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
            ..Default::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        perm.ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let can = |right| p.grants(c, Some(UserId(me)), right);
            let global = enabled && can("block_editor_global_template_editor");
            (can("read"), global || (enabled && can("block_editor_template_editor")), global)
        }).await?
    } else {
        (false, false, false)
    };
    if matches!(act, Act::CanEdit) {
        return Ok(call.json(json!({ "can_edit": editor, "can_edit_global": global })));
    }
    if matches!(act, Act::Index) {
        if !read {
            return Ok(unauthorized(&call));
        }
        let params = &call.params;
        let types = ruby_array(params, "type");
        let includes = ruby_array(params, "include").unwrap_or_default();
        let rows = db::block_templates(
            pool, course.id, editor && params.boolean("drafts"), types.as_deref(), &includes,
            params.get("sort"), params.get("order") == Some("desc"), api::locale::collation("en"),
        ).await.map_err(db_err)?;
        let shard = canvas_db::default_shard_id(pool).await.map_err(db_err)?;
        let templates = rows.iter().map(|row| template_json(row, Some(shard))).collect::<Result<Vec<_>, _>>()
            .map_err(db_err)?;
        if matches!(call.ctx.login.as_ref().map(|l| &l.source), Some(crate::Source::Token(_)))
            && params.get("page").is_none_or(|v| api::paginate::ruby_to_i(v) <= 1)
        {
            canvas_db::courses_rows::log_course_context_access(
                pool, me, course.id, course.root_account_id, "block_editor_templates", "other", call.ctx.clock.now_naive(),
            ).await.map_err(db_err)?;
        }
        return Ok(call.json(Value::Array(templates)));
    }
    if !editor {
        let message = match act {
            Act::Create => "Cannot create block templates.",
            Act::Update(_) => "Cannot update block templates.",
            Act::Publish(_) => "Cannot publish block templates.",
            Act::Destroy(_) => "Cannot delete block templates.",
            _ => unreachable!(),
        };
        return Ok(call.error(ApiError::Json(axum::http::StatusCode::FORBIDDEN, json!({ "message": message }))));
    }
    let now = call.ctx.clock.now_naive();
    let shard = canvas_db::default_shard_id(pool).await.map_err(db_err)?;
    let row = match &act {
        Act::Create => {
            let attrs = attributes(&call.params, true);
            db::create_block_template(pool, course.id, course.root_account_id, &attrs.to_string(), now)
                .await.map_err(Fallback::after_write)?
        }
        Act::Update(raw) | Act::Publish(raw) | Act::Destroy(raw) => {
            let Some(id) = api::find::find_id(raw)? else { return Ok(call.error(ApiError::NotFound)) };
            let Some(row) = db::block_template(pool, course.id, id).await.map_err(db_err)? else {
                return Ok(call.error(ApiError::NotFound));
            };
            let old: Value = serde_json::from_str(&row).map_err(db_err)?;
            let attrs = match act {
                Act::Update(_) => attributes(&call.params, false),
                Act::Destroy(_) => json!({"workflow_state": "deleted"}),
                _ => {
                    let state = old["workflow_state"].as_str().unwrap_or_default();
                    if matches!(state, "active" | "deleted") {
                        return Err(Fallback::raised("Workflow::NoTransitionAllowed",
                            format!("There is no event publish defined for the {state} state")));
                    }
                    json!({"workflow_state": "active"})
                }
            };
            if attrs.as_object().unwrap().iter().any(|(k, v)| old[k] != *v) {
                db::update_block_template(pool, course.id, id, &attrs.to_string(), now)
                    .await.map_err(Fallback::after_write)?
            } else {
                row
            }
        }
        _ => unreachable!(),
    };
    if matches!(act, Act::Destroy(_)) {
        // destroy renders template.to_json directly, with its root wrapper.
        let template = template_json(&row, None).map_err(Fallback::after_write)?;
        return Ok(api::Encoding::default().render(axum::http::StatusCode::OK, json!({"block_editor_template": template})));
    }
    Ok(call.json(template_json(&row, Some(shard)).map_err(Fallback::after_write)?))
}

/// get_update_params plus ActiveRecord string casts and the workflow
/// before_validation callback. On update the id comes from the URL.
fn attributes(params: &api::Params, create: bool) -> Value {
    use api::Param;
    let mut attrs = json!({});
    for key in ["name", "description", "node_tree", "editor_version", "template_type", "thumbnail", "workflow_state"] {
        if let Some(value) = params.value(key) {
            attrs[key] = match value {
                Param::Null => Value::Null,
                _ if key == "node_tree" => value.to_json(),
                Param::Bool(b) => json!(if *b { "t" } else { "f" }),
                _ => Value::String(value.ruby_to_s()),
            };
        }
    }
    if create {
        for (key, default) in [("name", "Untitled Template"), ("node_tree", "{}"), ("editor_version", "0.2"), ("template_type", "page")] {
            if matches!(params.value(key), None | Some(Param::Null | Param::Bool(false))) {
                attrs[key] = json!(default);
            }
        }
        if let Some(id) = params.value("id").and_then(api::raised::ar_integer) {
            attrs["id"] = json!(id.to_string());
        }
    }
    if (create || params.has("workflow_state")) && !matches!(params.get("workflow_state"), Some("active" | "deleted")) {
        attrs["workflow_state"] = json!("unpublished");
    }
    attrs
}

fn template_json(row: &str, shard: Option<i64>) -> Result<Value, serde_json::Error> {
    let mut value: Value = serde_json::from_str(row)?;
    for key in ["created_at", "updated_at"] {
        if let Some(s) = value[key].as_str() {
            value[key] = json!(format!("{}Z", s.split('.').next().unwrap()));
        }
    }
    if let Some(shard) = shard {
        value["global_id"] = json!(shard * canvas_core::id::IDS_PER_SHARD + value["id"].as_i64().unwrap());
    }
    Ok(value)
}

async fn flag(call: &Call, account_id: i64, name: &str) -> Result<bool, Fallback> {
    crate::policy_flags::enabled(&call.ctx, ContextRef::Account(account_id), name).await
}
