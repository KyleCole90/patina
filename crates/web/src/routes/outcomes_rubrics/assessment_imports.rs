//! `RubricAssessmentImportsController`: `POST` and `GET`
//! `/courses/:course_id/assignments/:assignment_id/rubric/assessments/imports(/:id)`
//! (`defaults: { format: :json }`).

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::files_store::{self as fdb, NewAttachment};
use canvas_db::rubrics_upload_tail::{self as rdb, RubricAssessmentImportRow};
use canvas_jobs::queue::Strand;
use canvas_jobs::ruby::{RubyOptions, enqueue as enqueue_ruby_job, shard_id_from_default};
use canvas_policy::ids::{CourseId, UserId};
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use serde_json::{Map, Value, json};

use super::common::{ContextObj, Outcome, Perm, ScopeKind, iso8601_utc, load_context, opt_i64, scope_for_context, serialize_user_json, unauthorized};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::file_store::{self, LocalStore, UploadedFile};

pub async fn show(
    State(app): State<AppState>,
    Path((course_id, _assignment_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| async move {
        if let Some(res) = halted_logged_out(&call)? {
            return Ok(res);
        }
        web_answer(xhr, show_action(call, course_id, id).await?)
    })
    .await
}

pub async fn create(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json_upload(app, req, "attachment", move |call, file| async move {
        if let Some(res) = halted_logged_out(&call)? {
            return Ok(res);
        }
        web_answer(xhr, create_action(call, course_id, assignment_id, file).await?)
    })
    .await
}

/// The global `require_user` halts first: outside `/api` its JSON 401
/// carries no `WWW-Authenticate`, and `cache_buster` hasn't run.
fn halted_logged_out(call: &Call) -> Result<Option<Response>, Fallback> {
    let mut res = crate::routes::sis_jobs::require_user(call)?;
    if let Some(r) = res.as_mut() {
        r.headers_mut().remove(axum::http::header::WWW_AUTHENTICATE);
    }
    Ok(res)
}

/// Outside `/api` a `RecordNotFound` renders the HTML 404 page, and what
/// the action renders gets `cache_buster`'s headers.
fn web_answer(xhr: bool, res: Response) -> Outcome {
    let res = crate::routes::auth::login_redirect::web_not_found(res)?;
    Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res))
}


/// `authorized_action(rubric_association, @current_user, :view_rubric_assessments)`.
async fn can_view_assessments(call: &Call, ctx: &ContextObj, assoc: (i64, &str, i64)) -> Result<bool, Fallback> {
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut scope = scope_for_context(ctx, me);
    match assoc.1 {
        "Course" => scope.courses.push(CourseId(assoc.2)),
        "Account" => scope.accounts.push(canvas_policy::ids::AccountId(assoc.2)),
        _ => return Ok(false),
    }
    let or_scope = OutcomesRubricsScope { rubric_associations: vec![assoc.0], ..OutcomesRubricsScope::default() };
    let mut perm = Perm::load(call, scope, &or_scope).await?;
    perm.ask(|p| {
        p.facts.outcomes_rubrics.rubric_associations.get(&assoc.0).is_some_and(|a| p.grants(a, me, "view_rubric_assessments"))
    })
    .await
}

async fn show_action(call: Call, raw_course: String, raw_id: String) -> Outcome {
    // `require_context`
    let ctx = match load_context(&call, ScopeKind::Course, Some(&raw_course)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(id) = crate::api::find::find_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(import) = rdb::rubric_assessment_import(pool, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some((assoc_id, assoc_type, assoc_ctx)) = rdb::assignment_grading_rubric_association(pool, import.assignment_id).await? else {
        return Err(Fallback::nil_method("grants_right?"));
    };
    if !can_view_assessments(&call, &ctx, (assoc_id, &assoc_type, assoc_ctx)).await? {
        return Ok(unauthorized(&call));
    }
    let att = match import.attachment_id {
        Some(a) => rdb::attachment_slice(pool, a).await?,
        None => None,
    };
    // `import.attachment.slice(..)` on a missing attachment raises
    let att = att.ok_or_else(|| Fallback::nil_method("slice"))?;
    Ok(call.json(import_json(&call, &ctx, import, att).await?))
}

async fn create_action(call: Call, raw_course: String, raw_assignment: String, file: Option<UploadedFile>) -> Outcome {
    // `require_context`
    let ctx = match load_context(&call, ScopeKind::Course, Some(&raw_course)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if file.is_none() && matches!(call.params.value("attachment"), None | Some(api::Param::Null)) {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "message": "No file attached" }))));
    };
    let pool = call.ctx.app.db.default_pool();
    // `Assignment.find(params[:assignment_id])`, in any course and state
    let Some(aid) = crate::api::find::find_id(&raw_assignment)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(assignment) = canvas_db::speedgrader_rows::assignment_by_id(pool, aid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some((assoc_id, assoc_type, assoc_ctx)) = rdb::assignment_grading_rubric_association(pool, aid).await? else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Assignment not found or does not have a rubric association" }),
        )));
    };
    if !can_view_assessments(&call, &ctx, (assoc_id, &assoc_type, assoc_ctx)).await? {
        return Ok(unauthorized(&call));
    }
    if crate::routes::speedgrader::common::anonymize_students(pool, &assignment).await? {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Rubric import is not supported for assignments with anonymous grading" }),
        )));
    }
    // `ensure_adjudication_possible`: `@association_object` is never set in
    // this controller, so it yields without taking a grader slot
    let course_id = assignment.context_id;
    let root_account_id = canvas_db::courses_rows::course_by_id(pool, course_id)
        .await?
        .map(|c| c.root_account_id)
        .ok_or(Fallback::NOT_FOUND)?;
    let now = call.ctx.clock.now_naive();
    let user_id = call.ctx.login.as_ref().map(|l| l.user.id);
    let Some(file) = file else {
        let failure = super::common::invalid_upload(&call, call.params.value("attachment"), false);
        rdb::create_rubric_assessment_import(pool, root_account_id, user_id, aid, course_id, now)
            .await
            .map_err(Fallback::after_write)?;
        let mut at = crate::page::error_pages::ErrorAt::new("Course", course_id, None);
        at.before_format = true;
        at.no_badge = true;
        return failure.map_err(|e| crate::after_write::rescue(e, at));
    };
    let raw_name = file.filename.as_deref().filter(|s| !s.is_empty()).unwrap_or("rubric_assessment_upload.csv").to_string();
    let ctype = file
        .content_type
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| file_store::mimetype(&raw_name).to_string());
    let store = LocalStore::from_env(call.ctx.app.test_mode)?;
    let import = rdb::create_rubric_assessment_import(pool, root_account_id, user_id, aid, course_id, now).await?;

    let default_shard = canvas_db::default_shard_id(pool).await.map_err(Fallback::after_write)?;
    let gid = |id: i64| default_shard * canvas_core::id::IDS_PER_SHARD + id;
    let sanitized = file_store::sanitize_filename(&raw_name);
    let display_name = format!("rubric_assessment_upload_{}.csv", gid(import.id));
    let uuid = file_store::generate_uuid();
    let md5 = file_store::md5_hex(&file.bytes);
    let ns = format!("account_{root_account_id}");
    let att = fdb::insert_attachment(
        pool,
        &NewAttachment {
            context_type: "RubricAssessmentImport",
            context_id: import.id,
            root_account_id,
            folder_id: None,
            user_id: None,
            filename: &sanitized,
            display_name: &display_name,
            content_type: &ctype,
            uuid: &uuid,
            locked: false,
            file_state: "available",
            workflow_state: "processed",
            category: "uncategorized",
            namespace: Some(&ns),
            size: Some(file.bytes.len() as i64),
            md5: Some(&md5),
            now,
        },
    )
    .await
    .map_err(Fallback::after_write)?;
    store.write(att.id, &sanitized, &file.bytes).map_err(Fallback::after_write)?;
    let import = rdb::finalize_rubric_assessment_import(pool, import.id, att.id, now).await.map_err(Fallback::after_write)?;

    // `import.schedule`
    let job = super::common::import_job(&call, "RubricAssessmentImport", import.id);
    let opts = RubyOptions {
        strand: Strand::N(format!("RubricAssessmentImport::run::{}", gid(root_account_id)), None),
        // an Array singleton, cast to a String column
        singleton: Some(format!("[\"RubricAssessmentImport::run\", {}, {}]", gid(aid), gid(att.id))),
        shard_id: shard_id_from_default(default_shard),
        ..RubyOptions::default()
    };
    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    if ctype.contains("text") {
        file_store::enqueue_infer_encoding(&mut conn, att.id, default_shard, now).await?;
    }
    enqueue_ruby_job(&mut conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
    drop(conn);

    let slice = (att.id, Some(sanitized), Some(file.bytes.len() as i64));
    let body = import_json(&call, &ctx, import, slice).await.map_err(Fallback::after_write)?;
    Ok(call.json(body))
}

/// `api_json(import, ..)` plus `user` (`user_json`) and the attachment slice.
async fn import_json(
    call: &Call,
    ctx: &ContextObj,
    import: RubricAssessmentImportRow,
    att: (i64, Option<String>, Option<i64>),
) -> Result<Value, Fallback> {
    let error_data: Value = import
        .error_data_text
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(api::raised::db_err)?
        .unwrap_or(Value::Null);
    let mut m = Map::new();
    m.insert("id".into(), json!(import.id));
    m.insert("root_account_id".into(), json!(import.root_account_id));
    m.insert("workflow_state".into(), json!(import.workflow_state));
    m.insert("user_id".into(), opt_i64(import.user_id));
    m.insert("assignment_id".into(), json!(import.assignment_id));
    m.insert("attachment_id".into(), opt_i64(import.attachment_id));
    m.insert("course_id".into(), json!(import.course_id));
    m.insert("progress".into(), json!(import.progress));
    m.insert("error_count".into(), json!(import.error_count));
    m.insert("error_data".into(), error_data);
    m.insert("created_at".into(), json!(iso8601_utc(import.created_at)));
    m.insert("updated_at".into(), json!(iso8601_utc(import.updated_at)));
    if let Some(uid) = import.user_id {
        let viewer = call.ctx.login.as_ref().map(|l| l.user.id);
        let course = ctx.context_pair().map(|(_, id)| id);
        m.insert("user".into(), serialize_user_json(call, uid, viewer, course, &[], &[]).await?);
    }
    m.insert("attachment".into(), json!({ "id": att.0, "filename": att.1, "size": att.2 }));
    Ok(Value::Object(m))
}
