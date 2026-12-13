//! `ProgressController#show` (`GET /api/v1/progress/:id`).

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::{get, post};
use canvas_core::yaml::{self, Value as YVal};
use canvas_db::sis_jobs_rows as db;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};

use super::{Outcome, Perm, parse_id, unauthorized};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::routes::ported;

const GRANULAR_FILE_PERMS: &[&str] = &["manage_files_add", "manage_files_edit", "manage_files_delete"];
const GRANULAR_TAG_PERMS: &[&str] = &["manage_tags_add", "manage_tags_manage", "manage_tags_delete"];

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/progress/{id}", ported(get(show)))
        .route("/api/v1/progress/{id}/cancel", ported(post(cancel)))
}

async fn cancel(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| cancel_action(call, id)).await
}

/// `ProgressController#cancel`: only the progress's own user may cancel it
/// (`can :cancel`); it becomes `failed` with `params[:message]`.
async fn cancel_action(call: Call, raw_id: String) -> Outcome {
    let id = parse_id(&raw_id)?;
    let message = match call.params.value("message") {
        None | Some(api::Param::Null) => None,
        // `ActiveModel::Type::String#cast`: `true`/`false` store "t"/"f"
        Some(api::Param::Bool(b)) => Some(if *b { "t" } else { "f" }.to_string()),
        Some(p) => Some(p.ruby_to_s()),
    };
    let pool = call.ctx.app.db.default_pool();
    let mut conn = pool.acquire().await?;
    let Some(progress) = canvas_jobs::progress::find(&mut conn, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    if progress.user_id.is_none() || progress.user_id != me {
        return Ok(unauthorized(&call));
    }
    canvas_jobs::progress::cancel(&mut conn, id, message.as_deref(), call.ctx.clock.now_naive()).await?;
    let progress = canvas_jobs::progress::find(&mut conn, id)
        .await
        .map_err(Fallback::after_write)?
        .ok_or(Fallback::AFTER_WRITE)?;
    let results = match progress.results.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(raw) => match yaml::decode(raw) {
            Ok(YVal::Nil) => None,
            Ok(v) => Some(crate::api::raised::yaml_json_utc(&v).map_err(|_| Fallback::AFTER_WRITE)?),
            Err(e) => return Err(Fallback::after_write(e)),
        },
        None => None,
    };
    Ok(call.json(progress.json(results, &call.origin)))
}

async fn show(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| show_action(call, id)).await
}

async fn context_grants_any(
    call: &Call,
    context_type: &str,
    context_id: i64,
    rights: &[&'static str],
) -> Result<bool, Fallback> {
    context_grants(call, context_type, context_id, rights, "grants_any_right?").await
}

/// Whether the context grants any of `rights`; a missing context raises
/// `nil_method` on nil, as the policy calling it does.
async fn context_grants(
    call: &Call,
    context_type: &str,
    context_id: i64,
    rights: &[&'static str],
    nil_method: &str,
) -> Result<bool, Fallback> {
    let me = call.ctx.login.as_ref().map(|l| l.user.id).map(UserId);
    let mut scope = GroupScope {
        users: me.into_iter().collect(),
        ..Default::default()
    };
    match context_type {
        "Account" => scope.accounts.push(AccountId(context_id)),
        "Course" => scope.courses.push(CourseId(context_id)),
        "User" => scope.users.push(UserId(context_id)),
        "Group" => scope.groups.push(context_id),
        _ => return Err(missing_class(context_type)),
    }
    let mut perm = Perm::load(call, &scope).await?;
    match context_type {
        "Account" => {
            if !perm.facts.accounts.contains_key(&AccountId(context_id)) {
                return Err(Fallback::nil_method(nil_method));
            }
            perm.ask(|p| {
                let a = p.account(AccountId(context_id));
                rights.iter().any(|r| p.grants(a, me, r))
            })
            .await
        }
        "Course" => {
            if !perm.facts.courses.contains_key(&CourseId(context_id)) {
                return Err(Fallback::nil_method(nil_method));
            }
            perm.ask(|p| {
                let c = &p.facts.courses[&CourseId(context_id)];
                rights.iter().any(|r| p.grants(c, me, r))
            })
            .await
        }
        "User" => {
            if !perm.facts.users.contains_key(&UserId(context_id)) {
                return Err(Fallback::nil_method(nil_method));
            }
            perm.ask(|p| {
                let u = &p.facts.users[&UserId(context_id)];
                rights.iter().any(|r| p.grants(u, me, r))
            })
            .await
        }
        "Group" => {
            if !perm.facts.group_facts.groups.contains_key(&context_id) {
                return Err(Fallback::nil_method(nil_method));
            }
            perm.ask(|p| {
                let g = &p.facts.group_facts.groups[&context_id];
                rights.iter().any(|r| p.grants(g, me, r))
            })
            .await
        }
        _ => unreachable!("the scope match returned for any other context_type"),
    }
}

/// `progress.context` is nil when its row is gone; Rails' authorized_action then
/// calls `grants_any_right?` on nil.
fn nil_context() -> Fallback {
    Fallback::nil_method("grants_any_right?")
}

/// ActiveRecord resolves the polymorphic class before loading its row.
fn missing_class(name: &str) -> Fallback {
    if name.is_empty() {
        return nil_context();
    }
    Fallback::raised("NameError", format!("uninitialized constant {name}"))
}

async fn can_read_progress_context(call: &Call, context_type: &str, context_id: i64) -> Result<bool, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me_id = call.ctx.login.as_ref().map(|l| l.user.id);
    let me = me_id.map(UserId);

    match context_type {
        "Account" | "Course" | "User" => context_grants_any(call, context_type, context_id, &["read"]).await,
        "SisBatch" => {
            let Some(account_id) = db::sis_batch_account_id(pool, context_id).await? else {
                return Err(nil_context());
            };
            context_grants_any(call, "Account", account_id, &["manage_sis", "import_sis"]).await
        }
        "Group" => {
            let scope = GroupScope {
                users: me.into_iter().collect(),
                groups: vec![context_id],
                ..Default::default()
            };
            let mut perm = Perm::load(call, &scope).await?;
            if !perm.facts.group_facts.groups.contains_key(&context_id) {
                return Err(nil_context());
            }
            perm.ask(|p| p.grants(&p.facts.group_facts.groups[&context_id], me, "read"))
                .await
        }
        "Assignment" => {
            let Some(course_id) = db::assignment_course_id(pool, context_id).await? else {
                return Err(nil_context());
            };
            let scope = GroupScope {
                users: me.into_iter().collect(),
                courses: vec![CourseId(course_id)],
                ..Default::default()
            };
            let mut perm = Perm::load(call, &scope).await?;
            coursework_facts::load(
                pool,
                &mut perm.facts,
                &CourseworkScope {
                    assignments: vec![context_id],
                    ..Default::default()
                },
            )
            .await?;
            if !perm.facts.coursework.assignments.contains_key(&context_id) {
                return Err(nil_context());
            }
            perm.ask(|p| p.grants(&p.facts.coursework.assignments[&context_id], me, "read"))
                .await
        }
        "Submission" => {
            let Some((course_id, assignment_id)) = db::submission_course_and_assignment(pool, context_id).await? else {
                return Err(nil_context());
            };
            let scope = GroupScope {
                users: me.into_iter().collect(),
                courses: vec![CourseId(course_id)],
                ..Default::default()
            };
            let mut perm = Perm::load(call, &scope).await?;
            coursework_facts::load(
                pool,
                &mut perm.facts,
                &CourseworkScope {
                    assignments: vec![assignment_id],
                    submissions: vec![context_id],
                    ..Default::default()
                },
            )
            .await?;
            if !perm.facts.coursework.submissions.contains_key(&context_id) {
                return Err(nil_context());
            }
            perm.ask(|p| p.grants(&p.facts.coursework.submissions[&context_id], me, "read"))
                .await
        }
        "ContentMigration" => {
            let Some(ctx) = db::content_migration_context(pool, context_id).await? else {
                return Err(nil_context());
            };
            let (Some(ct), Some(cid)) = (ctx.context_type.as_deref(), ctx.context_id) else {
                return Err(nil_context());
            };
            context_grants_any(call, ct, cid, GRANULAR_FILE_PERMS).await
        }
        "ContentExport" => {
            let Some(row) = db::content_export_row(pool, context_id).await? else {
                return Err(nil_context());
            };
            let (Some(ct), Some(cid)) = (row.context_type.as_deref(), row.context_id) else {
                return Err(nil_context());
            };
            let is_zip_or_user = matches!(row.export_type.as_deref(), Some("zip" | "user_data"));
            // the first `given` asks the context before the export type
            if context_grants_any(call, ct, cid, GRANULAR_FILE_PERMS).await? && !is_zip_or_user {
                return Ok(true);
            }
            let same_user = me_id.is_some() && me_id == row.user_id;
            if same_user && context_grants_any(call, ct, cid, &["read_as_admin"]).await? {
                return Ok(true);
            }
            if same_user && is_zip_or_user && context_grants_any(call, ct, cid, &["read"]).await? {
                return Ok(true);
            }
            if let Some(uid) = me_id {
                if db::user_has_content_share(pool, uid, context_id).await? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        "CoursePace" => {
            let Some(course_id) = db::course_pace_course_id(pool, context_id).await? else {
                return Err(nil_context());
            };
            context_grants_any(call, "Course", course_id, &["manage"]).await
        }
        "GroupCategory" => {
            let Some(row) = db::group_category_row(pool, context_id).await? else {
                return Err(nil_context());
            };
            let (Some(ct), Some(cid)) = (row.context_type.as_deref(), row.context_id) else {
                return Err(Fallback::nil_method(if row.non_collaborative { "grants_any_right?" } else { "grants_right?" }));
            };
            if row.non_collaborative && !context_grants_any(call, ct, cid, GRANULAR_TAG_PERMS).await? {
                return Ok(false);
            }
            context_grants(call, ct, cid, &["read"], "grants_right?").await
        }
        "CourseReport" => {
            let Some(uid) = db::course_report_user_id(pool, context_id).await? else {
                return Err(nil_context());
            };
            Ok(me_id == Some(uid))
        }
        "EpubExport" => {
            let Some(row) = db::epub_export_row(pool, context_id).await? else {
                return Err(nil_context());
            };
            if me_id.is_some() && me_id == row.user_id {
                return Ok(true);
            }
            let Some(course_id) = row.course_id else {
                return Ok(false);
            };
            context_grants_any(call, "Course", course_id, &["read_as_admin"]).await
        }
        "ContextExternalTool" => {
            let Some(ctx) = db::external_tool_context(pool, context_id).await? else {
                return Err(nil_context());
            };
            let (Some(ct), Some(cid)) = (ctx.context_type.as_deref(), ctx.context_id) else {
                return Err(Fallback::nil_method("grants_right?"));
            };
            context_grants(call, ct, cid, &["manage_lti_edit", "manage_lti_delete"], "grants_right?").await
        }
        "Attachment" => crate::routes::files::attachment_read(call, context_id).await?.ok_or_else(nil_context),
        _ => Err(missing_class(context_type)),
    }
}

async fn show_action(call: Call, raw_id: String) -> Outcome {
    let id = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let mut conn = pool.acquire().await?;
    let Some(progress) = canvas_jobs::progress::find(&mut conn, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    drop(conn);

    if !can_read_progress_context(&call, &progress.context_type, progress.context_id).await? {
        return Ok(unauthorized(&call));
    }

    let results = if !progress.pending() {
        match progress.results.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(raw) => match crate::api::raised::yaml(raw)? {
                YVal::Nil => None,
                v => Some(crate::api::raised::yaml_json_utc(&v)?),
            },
            None => None,
        }
    } else {
        None
    };

    Ok(call.json(progress.json(results, &call.origin)))
}

