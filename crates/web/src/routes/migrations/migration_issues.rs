//! `MigrationIssuesController`:
//! - `GET /api/v1/{courses,accounts,groups,users}/:context_id/content_migrations/:content_migration_id/migration_issues`
//! - `GET /api/v1/{courses,accounts,groups,users}/:context_id/content_migrations/:content_migration_id/migration_issues/:id`
//! - `PUT /api/v1/{courses,accounts,groups,users}/:context_id/content_migrations/:content_migration_id/migration_issues/:id`
//! - `POST .../migration_issues`: the route names a `create` the controller
//!   lacks, so Rails raises `ActionNotFound` and renders the 404 page

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use canvas_db::migrations_rows::{self as db, ContentMigrationRow, MigrationIssueRow};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Map, Value, json};

use super::{
    GRANULAR_MANAGE_COURSE_CONTENT, Outcome, Perm, iso8601, load_context, not_found, find_param,
    require_user, unauthorized, with_links,
};
use crate::AppState;
use crate::api::{self, ApiError, Call};
use crate::routes::chrome::action_not_found_route as nf;
use crate::routes::ported;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/courses/{course_id}/content_migrations/{content_migration_id}/migration_issues",
            ported(get(course_index).post(nf)),
        )
        .route(
            "/api/v1/courses/{course_id}/content_migrations/{content_migration_id}/migration_issues/{id}",
            ported(get(course_show).put(course_update)),
        )
        .route(
            "/api/v1/accounts/{account_id}/content_migrations/{content_migration_id}/migration_issues",
            ported(get(account_index).post(nf)),
        )
        .route(
            "/api/v1/accounts/{account_id}/content_migrations/{content_migration_id}/migration_issues/{id}",
            ported(get(account_show).put(account_update)),
        )
        .route(
            "/api/v1/groups/{group_id}/content_migrations/{content_migration_id}/migration_issues",
            ported(get(group_index).post(nf)),
        )
        .route(
            "/api/v1/groups/{group_id}/content_migrations/{content_migration_id}/migration_issues/{id}",
            ported(get(group_show).put(group_update)),
        )
        .route(
            "/api/v1/users/{user_id}/content_migrations/{content_migration_id}/migration_issues",
            ported(get(user_index).post(nf)),
        )
        .route(
            "/api/v1/users/{user_id}/content_migrations/{content_migration_id}/migration_issues/{id}",
            ported(get(user_show).put(user_update)),
        )
}

async fn course_index(State(app): State<AppState>, Path((cid, cmid)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| index_action(call, "Course", cid, cmid)).await
}
async fn account_index(State(app): State<AppState>, Path((cid, cmid)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| index_action(call, "Account", cid, cmid)).await
}
async fn group_index(State(app): State<AppState>, Path((cid, cmid)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| index_action(call, "Group", cid, cmid)).await
}
async fn user_index(State(app): State<AppState>, Path((cid, cmid)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| index_action(call, "User", cid, cmid)).await
}

async fn course_show(State(app): State<AppState>, Path((cid, cmid, id)): Path<(String, String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| show_action(call, "Course", cid, cmid, id)).await
}
async fn account_show(State(app): State<AppState>, Path((cid, cmid, id)): Path<(String, String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| show_action(call, "Account", cid, cmid, id)).await
}
async fn group_show(State(app): State<AppState>, Path((cid, cmid, id)): Path<(String, String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| show_action(call, "Group", cid, cmid, id)).await
}
async fn user_show(State(app): State<AppState>, Path((cid, cmid, id)): Path<(String, String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| show_action(call, "User", cid, cmid, id)).await
}

async fn course_update(State(app): State<AppState>, Path((cid, cmid, id)): Path<(String, String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| update_action(call, "Course", cid, cmid, id)).await
}
async fn account_update(State(app): State<AppState>, Path((cid, cmid, id)): Path<(String, String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| update_action(call, "Account", cid, cmid, id)).await
}
async fn group_update(State(app): State<AppState>, Path((cid, cmid, id)): Path<(String, String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| update_action(call, "Group", cid, cmid, id)).await
}
async fn user_update(State(app): State<AppState>, Path((cid, cmid, id)): Path<(String, String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| update_action(call, "User", cid, cmid, id)).await
}

/// The caller has authorized the global import. Reuse both serializers
/// with the requesting user's site permissions, including error details.
pub(crate) async fn migration_with_issues(
    call: &Call,
    migration: &ContentMigrationRow,
) -> Result<Value, crate::api::Fallback> {
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let scope = GroupScope {
        users: me.into_iter().collect(),
        ..Default::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    let site = AccountId(perm.site_admin);
    let read_errors = perm
        .ask(|p| p.grants(p.account(site), me, "view_error_reports"))
        .await?;
    let mut items = super::content_migrations::serialize_content_migrations(
        call,
        &mut perm,
        std::slice::from_ref(migration),
        None,
        &[],
    )
    .await?;
    let mut item = items.pop().ok_or(crate::api::Fallback::NOT_FOUND)?;
    let pool = call.ctx.app.db.default_pool();
    let (issues, _) = db::list_migration_issues(pool, migration.id, i64::MAX, 0).await?;
    item["migration_issues"] = Value::Array(
        issues
            .iter()
            .map(|issue| migration_issue_json(call, issue, migration, read_errors))
            .collect(),
    );
    Ok(item)
}

fn migration_issue_json(
    call: &Call,
    issue: &MigrationIssueRow,
    migration: &ContentMigrationRow,
    can_read_errors: bool,
) -> Value {
    let mut obj = Map::new();
    obj.insert("id".into(), json!(issue.id));
    obj.insert("description".into(), json!(issue.description));
    obj.insert("workflow_state".into(), json!(issue.workflow_state));
    obj.insert("fix_issue_html_url".into(), json!(issue.fix_issue_html_url));
    obj.insert("issue_type".into(), json!(issue.issue_type));
    obj.insert("created_at".into(), json!(iso8601(issue.created_at)));
    obj.insert("updated_at".into(), json!(iso8601(issue.updated_at)));
    obj.insert(
        "content_migration_url".into(),
        json!(format!(
            "{}/api/v1/courses/{}/content_migrations/{}",
            call.origin, migration.context_id, issue.content_migration_id
        )),
    );
    if can_read_errors {
        obj.insert("error_message".into(), json!(issue.error_message));
        if let Some(er_id) = issue.error_report_id {
            obj.insert(
                "error_report_html_url".into(),
                json!(format!("{}/error_reports/{er_id}", call.origin)),
            );
        }
    }
    Value::Object(obj)
}

async fn index_action(call: Call, kind: &str, ctx_raw: String, cm_raw: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let Some(ctx) = load_context(&call, kind, &ctx_raw).await? else {
        return Ok(not_found(&call));
    };
    let cm_id = find_param(&cm_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(migration) = db::find_content_migration(pool, ctx.context_type(), ctx.id(), cm_id).await? else {
        return Ok(not_found(&call));
    };

    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut scope = GroupScope {
        users: me.into_iter().collect(),
        ..Default::default()
    };
    ctx.add_to_scope(&mut scope);
    let mut perm = Perm::load(&call, &scope).await?;
    let sa = perm.site_admin;
    let (allowed, can_read_errors) = perm
        .ask(|p| {
            let ok = ctx.grants_any(p, me, GRANULAR_MANAGE_COURSE_CONTENT);
            let err_ok = p.grants(p.account(AccountId(sa)), me, "view_error_reports");
            (ok, err_ok)
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let (limit, offset) = match super::page_bounds(&call) {
        Ok(b) => b,
        Err(res) => return Ok(res),
    };
    let (issues, total) = db::list_migration_issues(pool, migration.id, limit, offset).await?;
    let items: Vec<Value> = issues
        .iter()
        .map(|i| migration_issue_json(&call, i, &migration, can_read_errors))
        .collect();
    let url = format!(
        "{}/api/v1/courses/{}/content_migrations/{}/migration_issues",
        call.origin, ctx.id(), migration.id
    );
    Ok(with_links(&call, call.json(Value::Array(items)), &url, total))
}

async fn show_action(call: Call, kind: &str, ctx_raw: String, cm_raw: String, id_raw: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let Some(ctx) = load_context(&call, kind, &ctx_raw).await? else {
        return Ok(not_found(&call));
    };
    let cm_id = find_param(&cm_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(migration) = db::find_content_migration(pool, ctx.context_type(), ctx.id(), cm_id).await? else {
        return Ok(not_found(&call));
    };

    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut scope = GroupScope {
        users: me.into_iter().collect(),
        ..Default::default()
    };
    ctx.add_to_scope(&mut scope);
    let mut perm = Perm::load(&call, &scope).await?;
    let sa = perm.site_admin;
    let (allowed, can_read_errors) = perm
        .ask(|p| {
            let ok = ctx.grants_any(p, me, GRANULAR_MANAGE_COURSE_CONTENT);
            let err_ok = p.grants(p.account(AccountId(sa)), me, "view_error_reports");
            (ok, err_ok)
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let issue_id = find_param(&id_raw)?;
    let Some(issue) = db::find_migration_issue(pool, migration.id, issue_id).await? else {
        return Ok(not_found(&call));
    };
    Ok(call.json(migration_issue_json(&call, &issue, &migration, can_read_errors)))
}

async fn update_action(call: Call, kind: &str, ctx_raw: String, cm_raw: String, id_raw: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let Some(ctx) = load_context(&call, kind, &ctx_raw).await? else {
        return Ok(not_found(&call));
    };
    let cm_id = find_param(&cm_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(migration) = db::find_content_migration(pool, ctx.context_type(), ctx.id(), cm_id).await? else {
        return Ok(not_found(&call));
    };

    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut scope = GroupScope {
        users: me.into_iter().collect(),
        ..Default::default()
    };
    ctx.add_to_scope(&mut scope);
    let mut perm = Perm::load(&call, &scope).await?;
    let sa = perm.site_admin;
    let (allowed, can_read_errors) = perm
        .ask(|p| {
            let ok = ctx.grants(p, me, "manage_course_content_edit");
            let err_ok = p.grants(p.account(AccountId(sa)), me, "view_error_reports");
            (ok, err_ok)
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let issue_id = find_param(&id_raw)?;
    let Some(issue) = db::find_migration_issue(pool, migration.id, issue_id).await? else {
        return Ok(not_found(&call));
    };

    let wf = call.params.get("workflow_state");
    if !matches!(wf, Some("active") | Some("resolved")) {
        return Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({ "message": "Must send a valid workflow state" }),
        )));
    }
    let updated =
        db::update_migration_issue_state(pool, issue.id, wf.unwrap(), call.ctx.clock.now_naive())
            .await?;
    Ok(call.json(migration_issue_json(&call, &updated, &migration, can_read_errors)))
}
