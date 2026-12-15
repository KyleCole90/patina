//! `CoursePacing::SectionPacesApiController` and
//! `CoursePacing::StudentEnrollmentPacesApiController` (both through
//! `CoursePacing::PacesApiController`), under
//! `/api/v1/courses/:course_id/sections/:course_section_id` and
//! `/api/v1/courses/:course_id/student_enrollments/:student_enrollment_id`:
//! `GET pace` (`show`), `POST paces` (`create`), `PATCH pace` (`update`),
//! `DELETE pace` (`delete`). The services are `CoursePacing::SectionPaceService`
//! and `CoursePacing::StudentEnrollmentPaceService`; the JSON is
//! `CoursePacing::PacePresenter#default_json` plus the section or student.

use std::collections::HashMap;

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::pacing_rows::{self as db, CoursePaceRow, CourseRow, EnrollmentRow, PaceModuleItemWriteInput, PaceWriteInput, SectionRow};
use serde_json::{Map, Value, json};

use super::presenter::{PaceItemModel, PaceModel, PaceZones, TagBundle, fmt_opt_time, pace_start_and_end_dates, progress_json, round_if_whole};
use crate::time_parse::oj_time;
use super::{Outcome, authorize_course, course_flags, enqueue_course_pace_publish, find_course};
use crate::api::{ApiError, Call, Fallback, Param};

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Section,
    StudentEnrollment,
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Show,
    Create,
    Update,
    Delete,
}

/// The paceable context `load_contexts` found.
enum Context {
    Section(SectionRow),
    Enrollment(EnrollmentRow),
}

impl Context {
    /// `create_params(context)`: the pace's section or user.
    fn ids(&self) -> (Option<i64>, Option<i64>) {
        match self {
            Context::Section(s) => (Some(s.id), None),
            Context::Enrollment(e) => (None, Some(e.user_id)),
        }
    }
}

pub(super) async fn run(call: Call, kind: Kind, raw_course: String, raw_context: String, action: Action) -> Outcome {
    // `PacesApiController` loads its contexts without `get_context`
    crate::after_write::note_no_context();
    let (course, ctx) = match load(&call, kind, &raw_course, &raw_context).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    match action {
        Action::Show => show(&call, &course, &ctx).await,
        Action::Create => create(&call, &course, &ctx).await,
        Action::Update => update(&call, &course, &ctx).await,
        Action::Delete => delete(&call, &course, &ctx).await,
    }
}

/// `load_contexts` (`api_find(Course.active, ...)`, then the section in
/// `active_course_sections` or the enrollment in `course.student_enrollments`)
/// and `authorize_action` (`manage_course_content_edit`).
async fn load(call: &Call, kind: Kind, raw_course: &str, raw_context: &str) -> Result<Result<(CourseRow, Context), Response>, Fallback> {
    let course = match find_course(call, raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(Err(res)),
    };
    let pool = call.ctx.app.db.default_pool();
    let ctx = match kind {
        Kind::Section => {
            let section = match crate::api::find::section_id(&call.ctx, raw_context).await? {
                Some(id) => db::find_section(pool, id).await?,
                None => None,
            };
            match section {
                Some(s) if s.course_id == course.id && s.workflow_state != "deleted" => Context::Section(s),
                _ => return Ok(Err(call.error(ApiError::NotFound))),
            }
        }
        Kind::StudentEnrollment => {
            let enrollment = match crate::api::find::find_id(raw_context)? {
                Some(id) => db::find_enrollment(pool, id).await?,
                None => None,
            };
            match enrollment {
                Some(e)
                    if e.course_id == course.id
                        && matches!(e.kind.as_str(), "StudentEnrollment" | "StudentViewEnrollment")
                        && !matches!(e.workflow_state.as_str(), "rejected" | "completed" | "deleted" | "inactive") =>
                {
                    Context::Enrollment(e)
                }
                _ => return Ok(Err(call.error(ApiError::NotFound))),
            }
        }
    };
    if let Some(res) = authorize_course(call, &course, &["manage_course_content_edit"]).await? {
        return Ok(Err(res));
    }
    Ok(Ok((course, ctx)))
}

/// `not_found`: `ActionController::RoutingError`, rendered as the API's
/// generic error.
fn not_found(call: &Call) -> Outcome {
    Ok(call.error(ApiError::Json(
        StatusCode::NOT_FOUND,
        json!({ "errors": [{ "message": "An error occurred.", "error_code": "not_found" }] }),
    )))
}

/// `valid_context?`: always for a section; for an enrollment, the user's
/// latest `course.student_enrollments` row (by `created_at`) is this one.
async fn valid_context(pool: &canvas_db::PgPool, course: &CourseRow, ctx: &Context) -> Result<bool, Fallback> {
    let Context::Enrollment(e) = ctx else {
        return Ok(true);
    };
    let latest = db::latest_student_enrollments(pool, course.id, &[e.user_id]).await?;
    Ok(latest.first().is_some_and(|l| l.id == e.id))
}

/// `pace_in_context(context)`: `paces_in_course(course).find_by(...)`.
async fn pace_in_context(pool: &canvas_db::PgPool, course: &CourseRow, ctx: &Context) -> Result<Option<CoursePaceRow>, Fallback> {
    if !valid_context(pool, course, ctx).await? {
        return Ok(None);
    }
    let (sid, uid) = ctx.ids();
    Ok(db::find_pace_in_context(pool, course.id, sid, uid).await?)
}

/// `course.course_paces.primary` (`.published` too when asked) `.take`.
async fn primary_pace(pool: &canvas_db::PgPool, course: &CourseRow, published: bool) -> Result<Option<CoursePaceRow>, Fallback> {
    Ok(db::find_primary_pace(pool, course.id, published).await?)
}

/// `template_pace_for(context)`: an enrollment's section pace, else the
/// primary pace.
async fn template_pace(pool: &canvas_db::PgPool, course: &CourseRow, ctx: &Context) -> Result<Option<CoursePaceRow>, Fallback> {
    if let Context::Enrollment(e) = ctx {
        let Some(section) = db::find_section(pool, e.course_section_id).await? else {
            // `SectionPaceService.pace_in_context(nil)` -> `nil.course`
            return Err(Fallback::nil_method("course"));
        };
        if let Some(p) = pace_in_context(pool, course, &Context::Section(section)).await? {
            return Ok(Some(p));
        }
    }
    primary_pace(pool, course, false).await
}

/// `CoursePacing::PacePresenter#pace_module_items`, then `modules_json`.
async fn modules_json(pool: &canvas_db::PgPool, course: &CourseRow, pace: &PaceModel, persisted: bool) -> Result<Value, Fallback> {
    let mut tag_ids: Vec<i64> = pace.items.iter().map(|i| i.module_item_id).collect();
    tag_ids.sort_unstable();
    tag_ids.dedup();
    let tags = db::content_tags_by_ids(pool, &tag_ids).await?;
    let bundle = TagBundle::load(pool, tags).await?;
    // persisted: `joins(:module_item).order("content_tags.position ASC")` (already ordered by Postgres);
    // unsaved: Ruby `Array#sort { |a, b| a.module_item.position <=> b.module_item.position }` (stable glibc qsort_r)
    let mut items: Vec<&PaceItemModel> = Vec::new();
    for item in &pace.items {
        match bundle.tags.get(&item.module_item_id) {
            Some(_) => items.push(item),
            None if persisted => {}
            None => {
                let method = if pace.items.len() >= 2 { "position" } else { "context_module" };
                return Err(Fallback::nil_method(method));
            }
        }
    }
    if !persisted && items.len() >= 2 {
        if items.iter().any(|i| bundle.tags[&i.module_item_id].position.is_none()) {
            return Err(Fallback::raised(
                "ArgumentError",
                "comparison of CoursePaceModuleItem with CoursePaceModuleItem failed".to_string(),
            ));
        }
        items.sort_by_key(|i| bundle.tags[&i.module_item_id].position);
    }

    // `try_rescue(:assignment).try_rescue(:points_possible)`
    let assignment_ids: Vec<i64> = bundle.assignment_ids.values().copied().collect();
    let points: HashMap<i64, Option<f64>> =
        db::assignments_by_ids(pool, &assignment_ids).await?.into_iter().map(|a| (a.id, a.points_possible)).collect();

    // `group_by { module_item.context_module }.sort_by { position }`
    let mut grouped: Vec<(i64, Vec<&PaceItemModel>)> = Vec::new();
    for item in items {
        let Some(cm) = bundle.tags[&item.module_item_id].context_module_id.filter(|m| bundle.modules.contains_key(m)) else {
            return Err(Fallback::nil_method("position"));
        };
        match grouped.iter_mut().find(|(m, _)| *m == cm) {
            Some((_, v)) => v.push(item),
            None => grouped.push((cm, vec![item])),
        }
    }
    if grouped.len() >= 2 {
        if grouped.iter().any(|(m, _)| bundle.modules[m].position.is_none()) {
            return Err(Fallback::raised(
                "ArgumentError",
                "comparison of NilClass with Integer failed".to_string(),
            ));
        }
        canvas_core::ruby_sort::sort_by_int(&mut grouped, |(m, _)| i64::from(bundle.modules[m].position.unwrap()));
    }

    let mut modules = Vec::new();
    for (cm_id, items) in grouped {
        let cm = &bundle.modules[&cm_id];
        let items: Vec<Value> = items
            .into_iter()
            .map(|ppmi| {
                let tag = &bundle.tags[&ppmi.module_item_id];
                let pts = bundle.assignment_ids.get(&tag.id).and_then(|a| points.get(a)).copied().flatten();
                let mut o = Map::new();
                o.insert("id".into(), json!(ppmi.id));
                o.insert("duration".into(), json!(ppmi.duration));
                o.insert("course_pace_id".into(), json!(ppmi.course_pace_id));
                o.insert("root_account_id".into(), json!(ppmi.root_account_id));
                o.insert("module_item_id".into(), json!(tag.id));
                o.insert("assignment_title".into(), json!(tag.title));
                o.insert("points_possible".into(), round_if_whole(pts));
                o.insert("assignment_link".into(), json!(format!("/courses/{}/modules/items/{}", course.id, tag.id)));
                o.insert("position".into(), json!(tag.position));
                o.insert("module_item_type".into(), json!(tag.content_type));
                o.insert("published".into(), json!(tag.workflow_state == "active"));
                Value::Object(o)
            })
            .collect();
        modules.push(json!({ "id": cm.id, "name": cm.name, "position": cm.position, "items": items }));
    }
    Ok(Value::Array(modules))
}

/// `SectionPacePresenter` / `StudentEnrollmentPacePresenter#as_json`.
async fn pace_json(call: &Call, course: &CourseRow, pace: &PaceModel, persisted: bool) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let modules = modules_json(pool, course, pace, persisted).await?;
    let term = match db::find_term(pool, course.enrollment_term_id).await? {
        Some(t) => t,
        None => {
            let restrict = course.restrict_enrollments_to_course_dates.unwrap_or(false);
            if restrict && course.start_at.is_some() && course.conclude_at.is_some() {
                db::TermRow { id: course.enrollment_term_id, start_at: None, end_at: None, grading_period_group_id: None }
            } else if restrict && course.start_at.is_some() {
                return Err(Fallback::nil_method("end_at"));
            } else {
                return Err(Fallback::nil_method("start_at"));
            }
        }
    };
    let all_paces = db::course_paces_not_deleted(pool, course.id).await?;
    let zones = PaceZones::load(&call.ctx, course).await?;
    let (start, start_ctx, end, end_ctx) = pace_start_and_end_dates(pool, pace, course, &term, &all_paces, &zones, now).await?;
    let (context_id, context_type, extra_key, extra) = if let Some(sid) = pace.course_section_id {
        let section = db::find_section(pool, sid).await?.ok_or_else(|| Fallback::nil_method("name"))?;
        let (students, student_view) = db::section_student_counts_by_type(pool, sid).await?;
        (section.id, "Section", "section", json!({ "name": section.name, "size": students + student_view }))
    } else if let Some(uid) = pace.user_id {
        // `@pace.user.enrollments.find_by(course_id: @pace.course)`
        let enrollment_id = db::find_user_enrollment_in_course(pool, uid, pace.course_id)
            .await?
            .ok_or_else(|| Fallback::nil_method("id"))?;
        let name = db::user_names(pool, &[uid]).await?.into_iter().next().and_then(|(_, n)| n);
        (enrollment_id, "StudentEnrollment", "student", json!({ "name": name }))
    } else {
        return Err(Fallback::nil_method("name"));
    };
    let mut o = Map::new();
    o.insert("id".into(), json!(pace.id));
    o.insert("workflow_state".into(), json!(pace.workflow_state));
    o.insert("exclude_weekends".into(), json!(pace.exclude_weekends));
    o.insert("hard_end_dates".into(), json!(pace.hard_end_dates));
    o.insert("created_at".into(), fmt_opt_time(pace.created_at));
    o.insert("updated_at".into(), fmt_opt_time(pace.updated_at));
    o.insert("published_at".into(), fmt_opt_time(pace.published_at));
    o.insert("root_account_id".into(), json!(pace.root_account_id));
    o.insert("modules".into(), modules);
    o.insert("context_id".into(), json!(context_id));
    o.insert("context_type".into(), json!(context_type));
    o.insert("start_date".into(), json!(oj_time(&zones.course, start)));
    o.insert("start_date_context".into(), json!(start_ctx));
    o.insert("end_date".into(), json!(end.map(|d| oj_time(&zones.course, zones.course_midnight(d)))));
    o.insert("end_date_context".into(), json!(end_ctx));
    o.insert(extra_key.into(), extra);
    Ok(Value::Object(o))
}

/// What `PaceService.progress(pace, publish:)` will do, decided before any
/// write.
enum ProgressPlan {
    Create,
    Touch(db::ProgressRow, i64),
    Existing(db::ProgressRow),
    /// No progress and no publish: `nil.queued?` raises.
    Nil,
}

async fn plan_progress(pool: &canvas_db::PgPool, pace_id: i64, publish: bool) -> Result<ProgressPlan, Fallback> {
    let Some(p) = db::latest_publish_progress(pool, pace_id).await? else {
        return Ok(if publish { ProgressPlan::Create } else { ProgressPlan::Nil });
    };
    if p.workflow_state != "queued" {
        return Ok(ProgressPlan::Existing(p));
    }
    match p.delayed_job_id.as_deref().and_then(|s| s.parse::<i64>().ok()) {
        Some(job) if db::delayed_job_exists(pool, job).await? => Ok(ProgressPlan::Touch(p, job)),
        _ => Ok(ProgressPlan::Create),
    }
}

/// Runs the plan and renders `progress_json`.
async fn run_progress(call: &Call, pace_id: i64, plan: ProgressPlan) -> Result<Value, Fallback> {
    if let ProgressPlan::Nil = plan {
        return Err(Fallback::nil_method("queued?"));
    }
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    match plan {
        ProgressPlan::Create => Ok(enqueue_course_pace_publish(pool, pace_id, None, now, now).await?.json(None, &call.origin)),
        ProgressPlan::Touch(p, job) => {
            db::touch_delayed_job_run_at(pool, job, now).await?;
            progress_json(&p, &call.origin).map_err(Fallback::after_write)
        }
        ProgressPlan::Existing(p) => progress_json(&p, &call.origin),
        ProgressPlan::Nil => unreachable!("raised above"),
    }
}

/// `show`: `pace_for(context, should_duplicate: true)`.
async fn show(call: &Call, course: &CourseRow, ctx: &Context) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    if !valid_context(pool, course, ctx).await? {
        return not_found(call);
    }
    let (model, persisted) = match pace_in_context(pool, course, ctx).await? {
        Some(p) => (PaceModel::from_row(&p, db::pace_module_items(pool, p.id).await?), true),
        None => {
            let Some(template) = template_pace(pool, course, ctx).await? else {
                return not_found(call);
            };
            let (sid, uid) = ctx.ids();
            let items = db::pace_module_items_stored_order(pool, template.id).await?;
            (PaceModel::duplicate_for(&template, items, sid, uid), false)
        }
    };
    let pace = pace_json(call, course, &model, persisted).await?;
    let progress = match model.id {
        Some(id) => {
            let plan = plan_progress(pool, id, false).await?;
            run_progress(call, id, plan).await?
        }
        None => Value::Null,
    };
    Ok(call.json(json!({ "pace": pace, "progress": progress })))
}

/// `create`: `create_in_context(context)`, then publish unless the draft
/// flag is on and `workflow_state=unpublished` was asked for.
async fn create(call: &Call, course: &CourseRow, ctx: &Context) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    if !valid_context(pool, course, ctx).await? {
        return not_found(call);
    }
    let draft = course_flags(call, course).await?.draft_state;
    let should_publish = call.params.get("workflow_state") != Some("unpublished") || !draft;
    // `context.course_paces.not_deleted.take`: a student's paces in every course
    let (sid, uid) = ctx.ids();
    if let Some(p) = db::find_context_pace_not_deleted(pool, sid, uid).await? {
        let pace_course = if p.course_id == course.id {
            course.clone()
        } else {
            db::find_course(pool, p.course_id).await?.ok_or_else(|| Fallback::nil_method("enrollment_term_id"))?
        };
        let plan = plan_progress(pool, p.id, should_publish).await?;
        let progress = run_progress(call, p.id, plan).await?;
        return created(call, &pace_course, p, progress).await.map_err(Fallback::after_write);
    }
    let (input, items) = match primary_pace(pool, course, true).await? {
        Some(t) => {
            let tpl_items = db::pace_module_items_stored_order(pool, t.id).await?;
            let mut items = Vec::with_capacity(tpl_items.len());
            for i in &tpl_items {
                let Some(module_item_id) = i.module_item_id else {
                    // `pace.save` fails validation (nothing written), then presenter sorts unsaved items
                    let method = if tpl_items.len() >= 2 { "position" } else { "context_module" };
                    return Err(Fallback::nil_method(method));
                };
                items.push(PaceModuleItemWriteInput { id: None, module_item_id, duration: i.duration, root_account_id: i.root_account_id });
            }
            // `template.duplicate(create_params)`: `dup` keeps all but the
            // context, `published_at` and `workflow_state`
            let input = PaceWriteInput {
                course_id: t.course_id,
                course_section_id: sid,
                user_id: uid,
                workflow_state: "unpublished".into(),
                end_date: t.end_date,
                exclude_weekends: Some(t.exclude_weekends),
                hard_end_dates: Some(t.hard_end_dates),
                root_account_id: t.root_account_id,
                selected_days_to_skip: t.selected_days_to_skip.clone(),
                assignments_weighting: t.assignments_weighting.clone(),
                time_to_complete_calendar_days: t.time_to_complete_calendar_days,
            };
            (input, items)
        }
        None => {
            // `course.course_paces.new(create_params)`: calling
            // `pace.course_pace_module_items.create` on the unsaved pace raises
            // `ActiveRecord::RecordNotSaved` as soon as the course has any `can_have_assignment` module item
            if !db::course_context_module_tags(pool, course.id).await?.is_empty() {
                return Err(Fallback::raised(
                    "ActiveRecord::RecordNotSaved",
                    "You cannot call create unless the parent is saved".to_string(),
                ));
            }
            let input = PaceWriteInput {
                course_id: course.id,
                course_section_id: sid,
                user_id: uid,
                workflow_state: "unpublished".into(),
                end_date: None,
                exclude_weekends: Some(true),
                hard_end_dates: Some(false),
                root_account_id: course.root_account_id,
                selected_days_to_skip: vec!["sat".into(), "sun".into()],
                assignments_weighting: None,
                time_to_complete_calendar_days: None,
            };
            (input, Vec::new())
        }
    };
    let pace = db::create_course_pace(pool, &input, &items, call.ctx.clock.now_naive()).await?;
    let plan = if should_publish { ProgressPlan::Create } else { ProgressPlan::Nil };
    let progress = run_progress(call, pace.id, plan).await.map_err(Fallback::after_write)?;
    created(call, course, pace, progress).await.map_err(Fallback::after_write)
}

async fn created(call: &Call, course: &CourseRow, pace: CoursePaceRow, progress: Value) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let model = PaceModel::from_row(&pace, db::pace_module_items(pool, pace.id).await?);
    let pace = pace_json(call, course, &model, true).await?;
    let mut res = call.json(json!({ "pace": pace, "progress": progress }));
    *res.status_mut() = StatusCode::CREATED;
    Ok(res)
}

/// `update`: `pace.update(update_params)` and `touch`, then publish when
/// asked, when the pace is active, or when the draft flag is off.
async fn update(call: &Call, course: &CourseRow, ctx: &Context) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = pace_in_context(pool, course, ctx).await? else {
        return not_found(call);
    };
    // `params.require(:pace)`: missing or blank is `ParameterMissing`
    match call.params.require("pace") {
        Ok(Param::Hash(_)) => {}
        // `update_params`' `permit`, before `update_pace` writes
        Ok(other) => {
            return Err(Fallback::raised(
                "NoMethodError",
                format!("undefined method 'permit' for {}", crate::api::raised::receiver(other)),
            ));
        }
        Err(e) => return Ok(call.error(e)),
    }
    let parsed = match super::writes::parse_pace_params(call, "pace", true, false)? {
        Ok(p) => p,
        Err(e) => return Ok(call.error(e)),
    };
    let has = |k: &str| call.params.value("pace").and_then(|v| v.get(k)).is_some();
    let workflow_state = match parsed.workflow_state.as_deref() {
        Some(ws @ ("unpublished" | "active" | "deleted")) => ws.to_string(),
        Some(_) => "active".to_string(),
        None => existing.workflow_state.clone(),
    };
    let draft = course_flags(call, course).await?.draft_state;
    let should_publish = workflow_state == "active" || !draft;

    let items = match &parsed.items {
        None => None,
        Some(items) => {
            // nested attributes: ids must be this pace's items, and each
            // module item must be assignable (the item validation)
            let own: HashMap<i64, Option<i64>> =
                db::pace_module_items_stored_order(pool, existing.id).await?.into_iter().map(|i| (i.id, i.module_item_id)).collect();
            if items.iter().any(|i| i.id.is_some_and(|id| !own.contains_key(&id))) {
                return Ok(call.error(ApiError::NotFound));
            }
            // an item given by `id` alone keeps its module item
            let mut resolved = Vec::with_capacity(items.len());
            for i in items {
                let module_item_id = match i.id {
                    Some(id) if i.keeps_module_item => own[&id],
                    _ => i.module_item_id,
                };
                resolved.push((i, module_item_id));
            }
            let tag_ids: Vec<i64> = resolved.iter().filter_map(|(_, m)| *m).collect();
            let bundle = TagBundle::load(pool, db::content_tags_by_ids(pool, &tag_ids).await?).await?;
            let assignable = |id: Option<i64>| {
                id.is_some_and(|id| {
                    bundle.tags.get(&id).is_some_and(|t| t.tag_type.as_deref() == Some("context_module"))
                        && bundle.assignment_ids.contains_key(&id)
                })
            };
            if resolved.iter().any(|(_, m)| !assignable(*m)) {
                return Ok(call.error(ApiError::Json(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    json!({ "success": false, "errors": ["Course pace module items module item is not assignable"] }),
                )));
            }
            let items: Vec<PaceModuleItemWriteInput> = resolved
                .into_iter()
                .map(|(i, module_item_id)| PaceModuleItemWriteInput {
                    id: i.id,
                    module_item_id: module_item_id.unwrap(),
                    duration: i.duration,
                    root_account_id: i.root_account_id.unwrap_or(existing.root_account_id),
                })
                .collect();
            Some(items)
        }
    };
    let end_date = if has("end_date") {
        match &parsed.end_date {
            Some(dv) => Some(super::blackout_dates::require_pg_date("end_date", dv)?),
            None => None,
        }
    } else {
        existing.end_date
    };
    let input = PaceWriteInput {
        course_id: existing.course_id,
        course_section_id: existing.course_section_id,
        user_id: existing.user_id,
        workflow_state,
        end_date,
        exclude_weekends: parsed.exclude_weekends.unwrap_or(Some(existing.exclude_weekends)),
        hard_end_dates: parsed.hard_end_dates.unwrap_or(Some(existing.hard_end_dates)),
        root_account_id: existing.root_account_id,
        selected_days_to_skip: parsed.selected_days_to_skip.clone().unwrap_or_else(|| existing.selected_days_to_skip.clone()),
        assignments_weighting: existing.assignments_weighting.clone(),
        time_to_complete_calendar_days: existing.time_to_complete_calendar_days,
    };
    let mut mc_changed: Vec<&'static str> = Vec::new();
    if input.workflow_state != existing.workflow_state {
        mc_changed.push("workflow_state");
    }
    if input.exclude_weekends != Some(existing.exclude_weekends) {
        mc_changed.push("exclude_weekends");
    }
    if input.selected_days_to_skip != existing.selected_days_to_skip {
        mc_changed.push("selected_days_to_skip");
    }
    if input.hard_end_dates != Some(existing.hard_end_dates) {
        mc_changed.push("hard_end_dates");
    }
    if let Some(msg) = crate::master_courses::check_child_write_restrictions(
        pool,
        existing.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::CoursePace,
        &mc_changed,
    )
    .await?
    {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNPROCESSABLE_ENTITY,
            crate::master_courses::locked_error_full_messages_json(&msg),
        )));
    }
    let existing_items_before = if items.is_some()
        && canvas_db::master_courses::is_child_content(existing.migration_id.as_deref())
    {
        db::pace_module_items(pool, existing.id).await?
    } else {
        Vec::new()
    };
    let duration_changed = items.as_ref().is_some_and(|ins| {
        ins.iter().any(|inp| {
            inp.id.is_some_and(|iid| {
                existing_items_before.iter().any(|old| old.id == iid && old.duration != inp.duration)
            })
        })
    });
    let plan = plan_progress(pool, existing.id, should_publish).await?;
    let now = call.ctx.clock.now_naive();
    let Some(updated) = db::update_course_pace(pool, existing.id, &input, items.as_deref(), now).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if duration_changed {
        mc_changed.push("duration");
    }
    crate::master_courses::mark_downstream_if_child(
        pool,
        "CoursePace",
        existing.id,
        existing.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::CoursePace,
        &mc_changed,
        false,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    let progress = run_progress(call, updated.id, plan).await.map_err(Fallback::after_write)?;
    let model = PaceModel::from_row(&updated, db::pace_module_items(pool, updated.id).await.map_err(Fallback::after_write)?);
    let pace = pace_json(call, course, &model, true).await.map_err(Fallback::after_write)?;
    Ok(call.json(json!({ "pace": pace, "progress": progress })))
}

/// `delete`: `pace_in_context!(context).destroy!` (a soft delete), `head :no_content`.
async fn delete(call: &Call, course: &CourseRow, ctx: &Context) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let Some(pace) = pace_in_context(pool, course, ctx).await? else {
        return not_found(call);
    };
    if pace.workflow_state != "deleted" {
        if let Some(msg) = crate::master_courses::check_child_write_restrictions(
            pool,
            pace.migration_id.as_deref(),
            canvas_db::master_courses::RestrictedModel::CoursePace,
            &["workflow_state"],
        )
        .await?
        {
            return Ok(crate::api::error::record_invalid(call, &[("base", &msg, &msg)]));
        }
    }
    let now = call.ctx.clock.now_naive();
    db::soft_delete_course_pace(pool, pace.id, now).await?;
    crate::master_courses::mark_downstream_if_child(
        pool,
        "CoursePace",
        pace.id,
        pace.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::CoursePace,
        &["workflow_state"],
        true,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    let mut res = StatusCode::NO_CONTENT.into_response();
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Ok(res)
}
