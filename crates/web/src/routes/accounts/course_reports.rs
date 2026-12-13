//! `CourseReportsController` (`show`, `create`, `last`), course contexts.
//! `get_context` runs after the global `require_user`.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::yaml::Value as Yaml;
use canvas_db::course_reports_rows::{self as db, CourseReport};
use canvas_jobs::queue::{Strand, priority};
use canvas_jobs::ruby::{RubyOptions, Target, progress_process_job, shard_id_from_default};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use serde_json::{Map, Value, json};

use super::misc_api::active_course;
use super::{Perm, require_user, status_json, unauthorized};
use crate::AppState;
use crate::api::{self, Call, Fallback, Param, find};

type Outcome = Result<Response, Fallback>;

/// `available_reports`.
const AVAILABLE: &[&str] = &["course_pace_docx"];

pub async fn show(State(app): State<AppState>, Path((course, _kind, id)): Path<(String, String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(res) = require_user(&call)? {
            return Ok(res);
        }
        let course = match active_course(&call, &course).await? {
            Ok(c) => c,
            Err(res) => return Ok(res),
        };
        let pool = call.ctx.app.db.default_pool();
        let id = find::find_id(&id)?.ok_or(Fallback::NOT_FOUND)?;
        let report = db::active_in_course(pool, course.id, id).await?.ok_or(Fallback::NOT_FOUND)?;
        // `can :read` when `self.user == user`
        let me = call.ctx.login.as_ref().map(|l| l.user.id);
        if Some(report.user_id) != me {
            return Ok(unauthorized(&call));
        }
        Ok(call.json(report_json(&call, &report).await?))
    })
    .await
}

pub async fn last(State(app): State<AppState>, Path((course, kind)): Path<(String, String)>, req: Request) -> Response {
    let activity = req.extensions().get::<crate::activity::ActivitySlot>().cloned();
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    let req = Request::from_parts(parts, body);
    api::serve(app, req, move |call| async move {
        if let Some(res) = require_user(&call)? {
            return Ok(res);
        }
        let course_row = match active_course(&call, &course).await? {
            Ok(c) => c,
            Err(res) => return Ok(res),
        };
        let pool = call.ctx.app.db.default_pool();
        let me = call.ctx.login.as_ref().expect("require_user").user.id;
        let Some(report) = db::last_for(pool, course_row.id, me, &kind).await? else {
            // `render json: {} unless report` falls through to
            // `course_report_json(nil, ...)`, which raises after the render:
            // the report is written and `{}` stays the answer
            let act = crate::rescue::Action {
                controller: "course_reports",
                action: "last",
                path_params: &[("course_id", course.as_str()), ("report_type", kind.as_str())],
                format_json: true,
                context: Some(("Course", course_row.id)),
            };
            let raised = crate::rescue::Raised {
                class: "NoMethodError",
                message: "undefined method 'workflow_state' for nil",
            };
            crate::rescue::log_only(&call.ctx, &facts, &act, &raised).await?;
            // the raise skips `update_enrollment_last_activity_at`
            if let Some(slot) = &activity {
                slot.clear();
            }
            return Ok(call.json(json!({})));
        };
        Ok(call.json(report_json(&call, &report).await?))
    })
    .await
}

pub async fn create(State(app): State<AppState>, Path((course, kind)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| create_action(call, course, kind)).await
}

async fn create_action(call: Call, raw_course: String, kind: String) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match active_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if !AVAILABLE.contains(&kind.as_str()) {
        return Ok(status_json(&call, StatusCode::BAD_REQUEST, json!({ "error": format!("invalid report type {kind}") })));
    }
    let me = call.ctx.login.as_ref().expect("require_user").user.id;
    let scope = GroupScope { users: vec![UserId(me)], courses: vec![CourseId(course.id)], ..GroupScope::default() };
    let mut perm = Perm::load(&call, &scope).await?;
    let can = perm
        .ask(|p| p.facts.courses.get(&CourseId(course.id)).is_some_and(|c| p.grants(c, Some(UserId(me)), "read_reports")))
        .await?;
    if !can {
        return Ok(unauthorized(&call));
    }
    let parameters = permitted_parameters(call.params.value("parameters"))?;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let shard_id = shard_id_from_default(canvas_db::default_shard_id(pool).await?);
    // `serialize type: Hash` stores an empty hash as NULL
    let yaml = (!parameters.is_empty()).then(|| canvas_core::yaml::encode(&Yaml::HashWithIndifferentAccess(parameters)));
    let mut tx = pool.begin().await?;
    let report = db::create(&mut tx, course.root_account_id, course.id, me, &kind, yaml.as_deref(), now).await?;
    // `Progress.create!(context: report, tag: "course_report", completion: 0)`
    let mut progress = canvas_jobs::progress::create(&mut tx, "course_report", "CourseReport", report.id, None, now)
        .await
        .map_err(Fallback::after_write)?;
    db::zero_progress(&mut tx, progress.id).await.map_err(Fallback::after_write)?;
    progress.completion = Some(0.0);
    tx.commit().await.map_err(Fallback::after_write)?;
    // `process_job` enqueues after the transaction commits
    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    let opts = RubyOptions {
        priority: priority::LOW,
        run_at: Some(now),
        strand: Strand::One(format!("course_report:{}", course.id)),
        shard_id,
        ..RubyOptions::default()
    };
    let target = Target::ActiveRecord { class: "CourseReport".into(), id: report.id };
    progress_process_job(&mut conn, &progress, target, "run_report", vec![], vec![], opts, false, now)
        .await
        .map_err(Fallback::after_write)?;
    report_json(&call, &report).await.map(|v| call.json(v)).map_err(|_| Fallback::AFTER_WRITE)
}

/// `params[:parameters].permit(enrollment_ids: [], section_ids: []).to_h`:
/// each key in the filter's order, kept only when its value is an array
/// of permitted scalars.
fn permitted_parameters(raw: Option<&Param>) -> Result<Vec<(Yaml, Yaml)>, Fallback> {
    let h = match raw {
        Some(Param::Hash(h)) => h,
        None | Some(Param::Null) => return Err(Fallback::nil_method("permit")),
        Some(other) => return Err(Fallback::no_method_on("permit", other)),
    };
    let mut out = vec![];
    for key in ["enrollment_ids", "section_ids"] {
        let Some(Param::List(items)) = h.get(key) else {
            continue;
        };
        if items.iter().all(|v| !matches!(v, Param::List(_) | Param::Hash(_))) {
            let values = items.iter().map(|v| crate::routes::gradebook::json_to_yaml(&v.to_json())).collect();
            out.push((Yaml::Str(key.into()), Yaml::Array(values)));
        }
    }
    Ok(out)
}

/// `course_report_json`.
async fn report_json(call: &Call, r: &CourseReport) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let iso = |t: Option<chrono::NaiveDateTime>| t.map(|t| crate::time_parse::oj_time(&zone, t));
    let parameters = match &r.parameters {
        // `serialize type: Hash` loads NULL as `{}`
        None => json!({}),
        Some(raw) => crate::api::raised::yaml_json_utc(&crate::api::raised::yaml(raw)?)?,
    };
    let progress = match db::progress_completion(pool, r.id).await? {
        Some(c) => json!(c.map_or(0, |c| c.trunc() as i64)),
        None if r.workflow_state == "complete" => json!(100),
        None => json!(0),
    };
    let mut m = Map::new();
    m.insert("id".into(), json!(r.id));
    m.insert("parameters".into(), parameters);
    m.insert("status".into(), json!(r.workflow_state));
    m.insert("report_type".into(), json!(r.report_type));
    m.insert("course_id".into(), json!(r.course_id));
    m.insert("created_at".into(), json!(iso(Some(r.created_at))));
    m.insert("started_at".into(), json!(iso(r.start_at)));
    m.insert("ended_at".into(), json!(iso(r.end_at)));
    let mut file_url = Value::Null;
    if let Some(id) = r.attachment_id
        && let Some(file) = super::reports_misc::report_attachments_by_id(call, vec![id]).await?.remove(&id)
    {
        let user = call.ctx.login.as_ref().ok_or(Fallback::LOGIN_REQUIRED)?;
        let payload = json!({"id": id, "ctx": format!("course_{}", r.course_id), "user_id": user.user.id});
        let key = crate::security_yml::jwt_encryption_key()?;
        let verifier = crate::page::services_jwt::sign_hs256_jws(&payload, key.as_bytes());
        file_url = json!(format!("{}/files/{id}/download?verifier={verifier}", call.origin));
        m.insert("attachment".into(), file);
    }
    m.insert("file_url".into(), file_url);
    m.insert("progress".into(), progress);
    Ok(Value::Object(m))
}
