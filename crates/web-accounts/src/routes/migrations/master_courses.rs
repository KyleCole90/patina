//! `MasterCourses::MasterTemplatesController` (all 13 Blueprint API endpoints):
//! - `GET /api/v1/courses/:course_id/blueprint_templates/:template_id` (`show`)
//! - `GET /api/v1/courses/:course_id/blueprint_templates/:template_id/associated_courses` (`associated_courses`)
//! - `PUT /api/v1/courses/:course_id/blueprint_templates/:template_id/update_associations` (`update_associations`)
//! - `GET /api/v1/courses/:course_id/blueprint_templates/:template_id/unsynced_changes` (`unsynced_changes`)
//! - `POST /api/v1/courses/:course_id/blueprint_templates/:template_id/migrations` (`queue_migration`)
//! - `GET /api/v1/courses/:course_id/blueprint_templates/:template_id/migrations` (`migrations_index`)
//! - `GET /api/v1/courses/:course_id/blueprint_templates/:template_id/migrations/:id` (`migrations_show`)
//! - `GET /api/v1/courses/:course_id/blueprint_templates/:template_id/migrations/:id/details` (`migration_details`)
//! - `PUT /api/v1/courses/:course_id/blueprint_templates/:template_id/restrict_item` (`restrict_item`)
//! - `GET /api/v1/courses/:course_id/blueprint_subscriptions` (`subscriptions_index`)
//! - `GET /api/v1/courses/:course_id/blueprint_subscriptions/:subscription_id/migrations` (`imports_index`)
//! - `GET /api/v1/courses/:course_id/blueprint_subscriptions/:subscription_id/migrations/:id` (`imports_show`)
//! - `GET /api/v1/courses/:course_id/blueprint_subscriptions/:subscription_id/migrations/:id/details` (`import_details`)

use std::collections::{HashMap, HashSet};

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, put};
use canvas_core::yaml::{RubyValue, Value as YVal};
use canvas_db::feature_flags::ContextRef;
use canvas_db::migrations_rows::{
    self as db, ChangedAssetInfo, ChildSubscriptionRow, ContentMigrationRow, MasterMigrationRow,
    MasterTemplateRow, MigrationCourseRow,
};
use canvas_jobs::queue::{Strand, priority};
use canvas_jobs::ruby::{
    self as ruby_jobs, PerformableMethod, RubyJob, RubyOptions, shard_id_from_default,
};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::{Need, Rows, View};
use chrono::{NaiveDateTime, TimeDelta};
use serde_json::{Map, Value, json};

use super::{
    Outcome, Perm, bad_request_msg, encode_sym_hash, hash_get, hash_remove, hash_set_sym, iso8601,
    iso8601_opt, md5_hex, not_found, page_bounds, param_to_boolean, find_param, where_param, parse_yaml_doc,
    require_user, resolve_course, strip_json, unauthorized, uniq_i64, with_links,
    yaml_hash_entries, yval_truthy,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::routes::ported;

const LOCK_TYPES: &[&str] = &[
    "content",
    "settings",
    "points",
    "due_dates",
    "availability_dates",
    "state",
];

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/courses/{course_id}/blueprint_templates/{template_id}",
            ported(get(show)),
        )
        .route(
            "/api/v1/courses/{course_id}/blueprint_templates/{template_id}/associated_courses",
            ported(get(associated_courses)),
        )
        .route(
            "/api/v1/courses/{course_id}/blueprint_templates/{template_id}/update_associations",
            ported(put(update_associations)),
        )
        .route(
            "/api/v1/courses/{course_id}/blueprint_templates/{template_id}/unsynced_changes",
            ported(get(unsynced_changes)),
        )
        .route(
            "/api/v1/courses/{course_id}/blueprint_templates/{template_id}/migrations",
            ported(get(migrations_index).post(queue_migration)),
        )
        .route(
            "/api/v1/courses/{course_id}/blueprint_templates/{template_id}/migrations/{id}",
            ported(get(migrations_show)),
        )
        .route(
            "/api/v1/courses/{course_id}/blueprint_templates/{template_id}/migrations/{id}/details",
            ported(get(migration_details)),
        )
        .route(
            "/api/v1/courses/{course_id}/blueprint_templates/{template_id}/restrict_item",
            ported(put(restrict_item).post(restrict_item_method_override)),
        )
        .route(
            "/api/v1/courses/{course_id}/blueprint_subscriptions",
            ported(get(subscriptions_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/blueprint_subscriptions/{subscription_id}/migrations",
            ported(get(imports_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/blueprint_subscriptions/{subscription_id}/migrations/{id}",
            ported(get(imports_show)),
        )
        .route(
            "/api/v1/courses/{course_id}/blueprint_subscriptions/{subscription_id}/migrations/{id}/details",
            ported(get(import_details)),
        )
}

async fn show(State(app): State<AppState>, Path((cid, tid)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| show_action(call, cid, tid)).await
}
async fn associated_courses(State(app): State<AppState>, Path((cid, tid)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| associated_courses_action(call, cid, tid)).await
}
async fn update_associations(State(app): State<AppState>, Path((cid, tid)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| update_associations_action(call, cid, tid)).await
}
async fn unsynced_changes(State(app): State<AppState>, Path((cid, tid)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| unsynced_changes_action(call, cid, tid)).await
}
async fn queue_migration(State(app): State<AppState>, Path((cid, tid)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| queue_migration_action(call, cid, tid)).await
}
async fn migrations_index(State(app): State<AppState>, Path((cid, tid)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| migrations_index_action(call, cid, tid)).await
}
async fn migrations_show(State(app): State<AppState>, Path((cid, tid, id)): Path<(String, String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| migrations_show_action(call, cid, tid, id)).await
}
async fn migration_details(State(app): State<AppState>, Path((cid, tid, id)): Path<(String, String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| migration_details_action(call, cid, tid, id)).await
}
async fn restrict_item(State(app): State<AppState>, Path((cid, tid)): Path<(String, String)>, req: Request) -> Response {
    api::serve_json(app, req, move |call| restrict_item_action(call, cid, tid)).await
}
async fn restrict_item_method_override(State(app): State<AppState>, Path((cid, tid)): Path<(String, String)>, req: Request) -> Response {
    let hdr_method = req
        .headers()
        .get("x-http-method-override")
        .and_then(|v| v.to_str().ok())
        .map(str::to_ascii_lowercase);
    api::serve_json(app, req, move |call| async move {
        let method = call
            .params
            .get("_method")
            .map(str::to_ascii_lowercase)
            .or(hdr_method);
        match method.as_deref() {
            Some("put") | Some("patch") => restrict_item_action(call, cid, tid).await,
            _ => Err(Fallback::method_override_or_no_route(method.as_deref())),
        }
    })
    .await
}
async fn subscriptions_index(State(app): State<AppState>, Path(cid): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| subscriptions_index_action(call, cid)).await
}
async fn imports_index(State(app): State<AppState>, Path((cid, sid)): Path<(String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| imports_index_action(call, cid, sid)).await
}
async fn imports_show(State(app): State<AppState>, Path((cid, sid, id)): Path<(String, String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| imports_show_action(call, cid, sid, id)).await
}
async fn import_details(State(app): State<AppState>, Path((cid, sid, id)): Path<(String, String, String)>, req: Request) -> Response {
    api::serve(app, req, move |call| import_details_action(call, cid, sid, id)).await
}

// ---------------------------------------------------------------------------
// Before-action helpers & JSON serializers
// ---------------------------------------------------------------------------

async fn load_course_and_template<'a>(
    call: &'a Call,
    course_id_raw: &str,
    template_id_raw: &str,
    extra_accounts: &[AccountId],
) -> Result<Result<(MigrationCourseRow, MasterTemplateRow, Perm<'a>), Response>, Fallback> {
    if let Some(res) = require_user(call)? {
        return Ok(Err(res));
    }
    let Some(course) = resolve_course(call, course_id_raw).await? else {
        return Ok(Err(not_found(call)));
    };
    if course.workflow_state == "deleted" {
        return Ok(Err(not_found(call)));
    }
    let pool = call.ctx.app.db.default_pool();
    let tid_opt = if strip_json(template_id_raw) == "default" {
        None
    } else {
        Some(find_param(template_id_raw)?)
    };
    let Some(template) = db::find_master_template(pool, course.id, tid_opt).await? else {
        return Ok(Err(not_found(call)));
    };

    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut accounts = vec![AccountId(course.account_id), AccountId(course.root_account_id)];
    accounts.extend_from_slice(extra_accounts);
    let scope = GroupScope {
        users: me.into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts,
        ..Default::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    let can_manage = perm
        .ask(|p| {
            p.facts
                .courses
                .get(&CourseId(course.id))
                .is_some_and(|c| p.grants(c, me, "manage"))
        })
        .await?;
    if !can_manage {
        return Ok(Err(unauthorized(call)));
    }

    Ok(Ok((course, template, perm)))
}

async fn load_course_and_subscription<'a>(
    call: &'a Call,
    course_id_raw: &str,
    sub_id_raw: Option<&str>,
) -> Result<Result<(MigrationCourseRow, Option<ChildSubscriptionRow>, Perm<'a>), Response>, Fallback> {
    if let Some(res) = require_user(call)? {
        return Ok(Err(res));
    }
    let Some(course) = resolve_course(call, course_id_raw).await? else {
        return Ok(Err(not_found(call)));
    };
    if course.workflow_state == "deleted" {
        return Ok(Err(not_found(call)));
    }
    let pool = call.ctx.app.db.default_pool();
    let sub = if let Some(raw) = sub_id_raw {
        let sid_opt = if strip_json(raw) == "default" {
            None
        } else {
            Some(find_param(raw)?)
        };
        let Some(s) = db::find_child_subscription(pool, course.id, sid_opt).await? else {
            return Ok(Err(not_found(call)));
        };
        Some(s)
    } else {
        None
    };

    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let scope = GroupScope {
        users: me.into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    let can_manage = perm
        .ask(|p| {
            p.facts
                .courses
                .get(&CourseId(course.id))
                .is_some_and(|c| p.grants(c, me, "manage"))
        })
        .await?;
    if !can_manage {
        return Ok(Err(unauthorized(call)));
    }

    Ok(Ok((course, sub, perm)))
}

async fn hours_until_expire(pool: &canvas_db::PgPool) -> Result<i64, canvas_db::Error> {
    Ok(db::setting_value(pool, "master_course_export_job_expiration_hours")
        .await?
        .and_then(|s| s.parse().ok())
        .unwrap_or(24))
}

fn in_running_state(wf: &str) -> bool {
    matches!(wf, "created" | "queued" | "exporting" | "imports_queued")
}

async fn active_migration_running(
    pool: &canvas_db::PgPool,
    template: &MasterTemplateRow,
    now: NaiveDateTime,
) -> Result<bool, canvas_db::Error> {
    let Some(mid) = template.active_migration_id else {
        return Ok(false);
    };
    let Some(mm) = db::find_master_migration_by_id(pool, mid).await? else {
        return Ok(false);
    };
    let hours = hours_until_expire(pool).await?;
    Ok(in_running_state(&mm.workflow_state) && mm.created_at > now - TimeDelta::hours(hours))
}

async fn expire_if_necessary(
    pool: &canvas_db::PgPool,
    mm: &mut MasterMigrationRow,
    now: NaiveDateTime,
) -> Result<(), canvas_db::Error> {
    let hours = hours_until_expire(pool).await?;
    if in_running_state(&mm.workflow_state) && mm.created_at < now - TimeDelta::hours(hours) {
        let new_state = if mm.workflow_state == "imports_queued" {
            "imports_failed"
        } else {
            "exports_failed"
        };
        db::expire_master_migration(pool, mm.id, new_state, now).await?;
        mm.workflow_state = new_state.into();
    }
    Ok(())
}

async fn user_display_map(
    call: &Call,
    perm: &mut Perm<'_>,
    user_ids: Vec<i64>,
) -> Result<HashMap<i64, Value>, Fallback> {
    let uids = uniq_i64(user_ids);
    if uids.is_empty() {
        return Ok(HashMap::new());
    }
    let pool = call.ctx.app.db.default_pool();
    let need = Need {
        users: uids.clone(),
        ..Need::default()
    };
    let mut rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    rows.default_host = crate::routes::modules::default_host(&call.ctx);
    let viewer = call.ctx.login.as_ref().map(|l| l.user.id);
    let domain_root = call.ctx.domain_root_account.id;
    let origin = call.origin.clone();

    let mut out = HashMap::new();
    for uid in uids {
        if !rows.users.contains_key(&uid) {
            continue;
        }
        let val = perm
            .ask(|p| {
                let view = View {
                    p,
                    rows: &rows,
                    viewer,
                    domain_root,
                    origin: &origin,
                };
                view.user_display_json(uid, None, &[])
            })
            .await?
            // `Rows::load` resolved `fake_student?` and the default host is set,
            // so `user_display_json` has nothing left to bail on.
            .expect("user_display_json with loaded rows and a default host");
        out.insert(uid, Value::Object(val));
    }
    Ok(out)
}

async fn serialize_master_migration(
    pool: &canvas_db::PgPool,
    mm: &mut MasterMigrationRow,
    now: NaiveDateTime,
    users_map: &HashMap<i64, Value>,
    subscription_id: Option<i64>,
    child_migration_id: Option<i64>,
) -> Result<Value, canvas_db::Error> {
    expire_if_necessary(pool, mm, now).await?;
    let mut obj = Map::new();
    obj.insert("id".into(), json!(child_migration_id.unwrap_or(mm.id)));
    obj.insert("user_id".into(), json!(mm.user_id));
    obj.insert("workflow_state".into(), json!(mm.workflow_state));
    obj.insert("created_at".into(), json!(iso8601(mm.created_at)));
    obj.insert("exports_started_at".into(), iso8601_opt(mm.exports_started_at));
    obj.insert("imports_queued_at".into(), iso8601_opt(mm.imports_queued_at));
    obj.insert("imports_completed_at".into(), iso8601_opt(mm.imports_completed_at));
    obj.insert("comment".into(), json!(mm.comment));
    if let Some(sid) = subscription_id {
        obj.insert("subscription_id".into(), json!(sid));
    } else {
        obj.insert("template_id".into(), json!(mm.master_template_id));
    }
    let user_val = mm
        .user_id
        .and_then(|uid| users_map.get(&uid).cloned())
        .unwrap_or_else(|| {
            // `user_display_json(nil)` returns `{}` or nil; in Canvas `user_display_json(nil)` returns `{}`
            json!({})
        });
    obj.insert("user".into(), user_val);
    Ok(Value::Object(obj))
}

async fn serialize_course_summary(
    call: &Call,
    perm: &mut Perm<'_>,
    course: &MigrationCourseRow,
    term_name: &str,
    can_read_sis: bool,
    include_concluded: bool,
    include_teachers: bool,
    teacher_count: Option<i64>,
    teacher_ids: Option<&[i64]>,
    users_map: &HashMap<i64, Value>,
) -> Result<Value, Fallback> {
    let mut obj = Map::new();
    obj.insert("id".into(), json!(course.id));
    obj.insert("name".into(), json!(course.name));
    obj.insert("course_code".into(), json!(course.course_code));
    if can_read_sis {
        obj.insert("sis_course_id".into(), json!(course.sis_source_id));
    }
    obj.insert("term_name".into(), json!(term_name));
    if include_concluded {
        let now = call.ctx.clock.now_naive();
        let concluded = course.workflow_state == "completed"
            || (course.conclude_at.is_some_and(|c| c < now)
                && parse_yaml_doc(course.settings.as_deref())
                    .is_some_and(|v| yval_truthy(v.get("restrict_enrollments_to_course_dates"))));
        obj.insert("concluded".into(), json!(concluded));
    }
    if include_teachers {
        if let Some(cnt) = teacher_count {
            obj.insert("teacher_count".into(), json!(cnt));
        } else {
            let tlist: Vec<Value> = teacher_ids
                .unwrap_or(&[])
                .iter()
                .filter_map(|uid| users_map.get(uid).cloned())
                .collect();
            obj.insert("teachers".into(), Value::Array(tlist));
        }
    }
    let _ = perm;
    Ok(Value::Object(obj))
}

fn changed_asset_json(
    call: &Call,
    course_id: i64,
    asset: &ChangedAssetInfo,
    action: &str,
    locked: bool,
    migration_id: Option<&str>,
    exceptions: &HashMap<String, Vec<Value>>,
) -> Value {
    let asset_type = match asset.class_name.as_str() {
        "Quizzes::Quiz" => "quiz".to_string(),
        "Announcement" => "announcement".to_string(),
        "AssessmentQuestionBank" => "assessment_question_bank".to_string(),
        "Assignment" => "assignment".to_string(),
        "SubAssignment" => "sub_assignment".to_string(),
        "AssignmentGroup" => "assignment_group".to_string(),
        "Attachment" => "attachment".to_string(),
        "CalendarEvent" => "calendar_event".to_string(),
        "CoursePace" => "course_pace".to_string(),
        "ContextExternalTool" => "context_external_tool".to_string(),
        "ContextModule" => "context_module".to_string(),
        "DiscussionTopic" => "discussion_topic".to_string(),
        "LearningOutcome" => "learning_outcome".to_string(),
        "LearningOutcomeGroup" => "learning_outcome_group".to_string(),
        "MediaTrack" => "media_track".to_string(),
        "Rubric" => "rubric".to_string(),
        "WikiPage" => "wiki_page".to_string(),
        "Folder" => "folder".to_string(),
        other => other.to_ascii_lowercase(),
    };
    let cid = asset.context_id.unwrap_or(course_id);
    let url = match asset.class_name.as_str() {
        "AssessmentQuestionBank" => {
            format!("{}/courses/{cid}/question_banks/{}", call.origin, asset.id)
        }
        "Attachment" => format!("{}/courses/{cid}/files/{}", call.origin, asset.id),
        "ContextExternalTool" => {
            format!("{}/courses/{cid}/external_tools/{}", call.origin, asset.id)
        }
        "CoursePace" => format!("{}/courses/{course_id}/course_pacing", call.origin),
        "LearningOutcome" => format!("{}/courses/{cid}/outcomes/{}", call.origin, asset.id),
        "LearningOutcomeGroup" => {
            format!("{}/courses/{cid}/outcome_groups/{}", call.origin, asset.id)
        }
        "MediaTrack" => {
            let aid = asset.media_attachment_id.unwrap_or(0);
            format!("{}/media_attachments/{aid}/media_tracks/{}", call.origin, asset.id)
        }
        "Quizzes::Quiz" => format!("{}/courses/{cid}/quizzes/{}", call.origin, asset.id),
        "SubAssignment" => {
            let pid = asset.parent_assignment_id.unwrap_or(asset.id);
            format!("{}/courses/{cid}/assignments/{pid}", call.origin)
        }
        "Assignment" => format!("{}/courses/{cid}/assignments/{}", call.origin, asset.id),
        "AssignmentGroup" => {
            format!("{}/courses/{cid}/assignment_groups/{}", call.origin, asset.id)
        }
        "Announcement" => format!("{}/courses/{cid}/announcements/{}", call.origin, asset.id),
        "DiscussionTopic" => {
            format!("{}/courses/{cid}/discussion_topics/{}", call.origin, asset.id)
        }
        "WikiPage" => {
            let slug = asset
                .wiki_url
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| asset.id.to_string());
            format!("{}/courses/{cid}/pages/{slug}", call.origin)
        }
        "ContextModule" => format!("{}/courses/{cid}/modules/{}", call.origin, asset.id),
        "CalendarEvent" => format!("{}/courses/{cid}/calendar_events/{}", call.origin, asset.id),
        "Rubric" => format!("{}/courses/{cid}/rubrics/{}", call.origin, asset.id),
        "Folder" => format!("{}/courses/{cid}/folders/{}", call.origin, asset.id),
        _ => format!("{}/courses/{cid}", call.origin),
    };

    let mut obj = Map::new();
    obj.insert("asset_id".into(), json!(asset.id));
    obj.insert("asset_type".into(), json!(asset_type));
    obj.insert("asset_name".into(), json!(asset.name));
    obj.insert("change_type".into(), json!(action));
    obj.insert("html_url".into(), json!(url));
    obj.insert("locked".into(), json!(locked));
    if asset.class_name == "MediaTrack" {
        obj.insert("locale".into(), json!(asset.locale));
    }
    if let Some(mid) = migration_id {
        let excs = exceptions.get(mid).cloned().unwrap_or_default();
        obj.insert("exceptions".into(), Value::Array(excs));
    }
    Value::Object(obj)
}

fn changed_syllabus_json(
    call: &Call,
    course_id: i64,
    exceptions: Option<&HashMap<String, Vec<Value>>>,
) -> Value {
    let mut obj = Map::new();
    obj.insert("asset_id".into(), json!(course_id));
    obj.insert("asset_type".into(), json!("syllabus"));
    obj.insert("asset_name".into(), json!("Syllabus"));
    obj.insert("change_type".into(), json!("updated"));
    obj.insert(
        "html_url".into(),
        json!(format!("{}/courses/{course_id}/assignments/syllabus", call.origin)),
    );
    obj.insert("locked".into(), json!(false));
    if let Some(excs) = exceptions {
        obj.insert(
            "exceptions".into(),
            Value::Array(excs.get("syllabus").cloned().unwrap_or_default()),
        );
    }
    Value::Object(obj)
}

fn changed_settings_json(call: &Call, course_id: i64) -> Value {
    json!({
        "asset_id": course_id,
        "asset_type": "settings",
        "asset_name": "Course Settings",
        "change_type": "updated",
        "html_url": format!("{}/courses/{course_id}/settings", call.origin),
        "locked": false,
        "exceptions": [],
    })
}

fn has_any_truthy_restriction(raw_yaml: Option<&str>) -> bool {
    let (Some(YVal::Hash(entries)) | Some(YVal::HashWithIndifferentAccess(entries))) =
        parse_yaml_doc(raw_yaml)
    else {
        return false;
    };
    entries.iter().any(|(_, v)| yval_truthy(Some(v)))
}

fn change_classes_for(content_type: &str, columns: &[String]) -> Vec<String> {
    if columns.iter().any(|c| c == "manually_deleted") {
        return vec!["deleted".into()];
    }
    let assignment_rules: &[(&str, &[&str])] = &[
        (
            "settings",
            &[
                "assignment_group_id",
                "grading_type",
                "omit_from_final_grade",
                "submission_types",
                "group_category",
                "group_category_id",
                "grade_group_students_individually",
                "peer_reviews",
                "moderated_grading",
                "peer_reviews_due_at",
                "allowed_attempts",
            ],
        ),
        ("due_dates", &["due_at"]),
        ("availability_dates", &["lock_at", "unlock_at"]),
        ("points", &["points_possible"]),
    ];

    let mut rules: Vec<(&str, &[&str])> = match content_type {
        "Assignment" | "AbstractAssignment" | "SubAssignment" => {
            let mut r = vec![
                ("content", &["title", "description"][..]),
                ("state", &["workflow_state"][..]),
            ];
            r.extend_from_slice(assignment_rules);
            r
        }
        "Attachment" => vec![
            ("content", &["display_name", "uploaded_data", "media_track_content"][..]),
            ("settings", &["folder_id", "locked", "lock_at", "unlock_at", "usage_rights_id"][..]),
            ("state", &["locked", "file_state"][..]),
        ],
        "DiscussionTopic" | "Announcement" => {
            let mut r = vec![
                ("content", &["title", "message"][..]),
                ("state", &["workflow_state"][..]),
                ("availability_dates", &["unlock_at", "delayed_post_at", "lock_at"][..]),
                (
                    "settings",
                    &[
                        "require_initial_post",
                        "podcast_enabled",
                        "podcast_has_student_posts",
                        "allow_rating",
                        "only_graders_can_rate",
                        "sort_by_rating",
                        "discussion_type",
                        "pinned",
                        "locked",
                        "is_section_specific",
                        "anonymous_state",
                    ][..],
                ),
            ];
            r.extend_from_slice(assignment_rules);
            r
        }
        "WikiPage" => {
            let mut r = vec![
                ("content", &["body", "title"][..]),
                ("settings", &["editing_roles", "url"][..]),
                ("state", &["workflow_state"][..]),
                ("availability_dates", &["publish_at"][..]),
            ];
            r.extend_from_slice(assignment_rules);
            r
        }
        "Quizzes::Quiz" => {
            let mut r = vec![
                ("content", &["title", "description", "quiz_questions_content", "quiz_groups_content"][..]),
                ("state", &["workflow_state"][..]),
                ("points", &["quiz_groups_points"][..]),
                (
                    "settings",
                    &[
                        "quiz_type",
                        "time_limit",
                        "shuffle_answers",
                        "show_correct_answers",
                        "scoring_policy",
                        "allowed_attempts",
                        "one_question_at_a_time",
                        "cant_go_back",
                        "access_code",
                        "ip_filter",
                        "hide_results",
                        "show_correct_answers_at",
                        "hide_correct_answers_at",
                        "show_correct_answers_last_attempt",
                        "anonymous_submissions",
                    ][..],
                ),
            ];
            r.extend_from_slice(assignment_rules);
            r
        }
        "ContextExternalTool" => vec![
            ("content", &["name", "description"][..]),
            ("settings", &["consumer_key", "shared_secret", "url", "domain", "settings"][..]),
        ],
        "ContextModule" => vec![
            ("state", &["workflow_state"][..]),
            (
                "settings",
                &[
                    "prerequisites",
                    "completion_requirements",
                    "requirement_count",
                    "require_sequential_progress",
                ][..],
            ),
        ],
        "CalendarEvent" => vec![
            ("content", &["title", "description"][..]),
            (
                "settings",
                &[
                    "location_name",
                    "location_address",
                    "start_at",
                    "end_at",
                    "all_day",
                    "all_day_date",
                    "series_uuid",
                    "rrule",
                ][..],
            ),
        ],
        "CoursePace" => vec![
            ("content", &["duration"][..]),
            ("state", &["workflow_state"][..]),
            ("settings", &["exclude_weekends", "selected_days_to_skip", "hard_end_dates"][..]),
        ],
        "AssessmentQuestionBank" => vec![("content", &["title"][..])],
        "AssignmentGroup" => vec![("content", &["group_weight", "rules"][..])],
        "LearningOutcome" | "LearningOutcomeGroup" => vec![("state", &["workflow_state"][..])],
        "MediaTrack" => vec![(
            "content",
            &[
                "attachment_id",
                "content",
                "locale",
                "media_object_id",
                "webvtt_content",
                "external_id",
            ][..],
        )],
        _ => Vec::new(),
    };
    let _ = &mut rules;

    let mut out = Vec::new();
    for col in columns {
        for (cls, cols) in &rules {
            if cols.iter().any(|c| *c == col.as_str()) && !out.iter().any(|x: &String| x == cls) {
                out.push((*cls).to_string());
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Actions 1-5: show, associated_courses, update_associations, queue_migration, restrict_item
// ---------------------------------------------------------------------------

async fn show_action(call: Call, cid: String, tid: String) -> Outcome {
    let (_course, template, mut perm) = match load_course_and_template(&call, &cid, &tid, &[]).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    let assoc_count = db::count_active_subscriptions(pool, template.id).await?;
    let (_, last_completed) = db::last_completed_master_migration_times(pool, template.id).await?;

    let mut obj = Map::new();
    obj.insert("id".into(), json!(template.id));
    obj.insert("course_id".into(), json!(template.course_id));
    obj.insert("last_export_completed_at".into(), iso8601_opt(last_completed));
    obj.insert("associated_course_count".into(), json!(assoc_count));

    if let Some(active_id) = template.active_migration_id {
        if let Some(mut mm) = db::find_master_migration_by_id(pool, active_id).await? {
            let users = user_display_map(&call, &mut perm, mm.user_id.into_iter().collect()).await?;
            let mj = serialize_master_migration(pool, &mut mm, now, &users, None, None).await?;
            obj.insert("latest_migration".into(), mj);
        }
    }

    Ok(call.json(Value::Object(obj)))
}

async fn associated_courses_action(call: Call, cid: String, tid: String) -> Outcome {
    let (course, template, mut perm) = match load_course_and_template(&call, &cid, &tid, &[]).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let (limit, offset) = match page_bounds(&call) {
        Ok(b) => b,
        Err(res) => return Ok(res),
    };
    let (courses, total) = db::list_associated_courses(pool, template.id, limit, offset).await?;

    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let can_read_sis = perm
        .ask(|p| {
            let a = p.account(AccountId(course.account_id));
            p.grants(a, me, "read_sis") || p.grants(a, me, "manage_sis")
        })
        .await?;
    let include_concluded = perm
        .feature_enabled(
            ContextRef::Account(perm.site_admin),
            "ux_list_concluded_courses_in_bp",
        )
        .await?;

    let cids: Vec<i64> = courses.iter().map(|c| c.id).collect();
    let tids: Vec<i64> = uniq_i64(courses.iter().map(|c| c.enrollment_term_id));
    let terms = db::enrollment_term_names(pool, &tids).await?;

    let teacher_limit: Option<i64> = call
        .params
        .get("teacher_limit")
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse().ok());

    let mut teacher_counts: HashMap<i64, i64> = HashMap::new();
    let mut courses_for_teachers = cids.clone();
    if let Some(thresh) = teacher_limit {
        let counts = db::course_distinct_teacher_counts(pool, &cids).await?;
        courses_for_teachers.clear();
        for &id in &cids {
            if let Some(&cnt) = counts.get(&id) {
                if cnt > thresh {
                    teacher_counts.insert(id, cnt);
                } else {
                    courses_for_teachers.push(id);
                }
            }
        }
    }

    let teachers_by_course = db::course_teachers_by_course(pool, &courses_for_teachers).await?;
    let all_teacher_ids: Vec<i64> = teachers_by_course
        .values()
        .flat_map(|v| v.iter().copied())
        .collect();
    let users_map = user_display_map(&call, &mut perm, all_teacher_ids).await?;

    let mut out = Vec::with_capacity(courses.len());
    for c in &courses {
        let term_name = terms.get(&c.enrollment_term_id).map(String::as_str).unwrap_or("");
        let t_cnt = teacher_counts.get(&c.id).copied();
        let t_ids = teachers_by_course.get(&c.id).map(Vec::as_slice);
        out.push(
            serialize_course_summary(
                &call,
                &mut perm,
                c,
                term_name,
                can_read_sis,
                include_concluded,
                true,
                t_cnt,
                t_ids,
                &users_map,
            )
            .await?,
        );
    }

    let url = format!(
        "{}/api/v1/courses/{}/blueprint_templates/{}/associated_courses",
        call.origin,
        course.id,
        strip_json(&tid)
    );
    Ok(with_links(&call, call.json(Value::Array(out)), &url, total))
}

async fn update_associations_action(call: Call, cid: String, tid: String) -> Outcome {
    let (course, template, mut perm) = match load_course_and_template(&call, &cid, &tid, &[]).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));

    // `require_account_level_manage_rights` + `authorized_action(@course.account, @current_user, :manage_courses_admin)`
    let (can_mc, can_courses) = perm
        .ask(|p| {
            let a = p.account(AccountId(course.account_id));
            (
                p.grants(a, me, "manage_master_courses"),
                p.grants(a, me, "manage_courses_admin"),
            )
        })
        .await?;
    if !can_mc || !can_courses {
        return Ok(unauthorized(&call));
    }

    let raw_add = call.params.array("course_ids_to_add");
    let raw_remove = call.params.array("course_ids_to_remove");

    let mut ids_to_add = Vec::new();
    for raw in raw_add {
        if raw.is_empty() {
            continue;
        }
        let Some(c) = resolve_course(&call, &raw).await? else {
            return Ok(not_found(&call));
        };
        ids_to_add.push(c.id);
    }
    let mut ids_to_remove = Vec::new();
    for raw in raw_remove {
        if raw.is_empty() {
            continue;
        }
        let Some(c) = resolve_course(&call, &raw).await? else {
            return Ok(not_found(&call));
        };
        ids_to_remove.push(c.id);
    }

    let add_set: HashSet<i64> = ids_to_add.iter().copied().collect();
    if ids_to_remove.iter().any(|id| add_set.contains(id)) {
        return Ok(bad_request_msg(
            &call,
            "cannot add and remove a course at the same time",
        ));
    }

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    if !ids_to_remove.is_empty() && active_migration_running(pool, &template, now).await? {
        return Ok(bad_request_msg(
            &call,
            "cannot remove courses while a sync is ongoing",
        ));
    }

    let default_shard = canvas_db::default_shard_id(pool).await?;

    if !ids_to_add.is_empty() {
        let is_root = course.account_id == course.root_account_id;
        let valid_ids =
            db::valid_courses_to_associate(pool, course.account_id, is_root, &ids_to_add).await?;
        let valid_set: HashSet<i64> = valid_ids.iter().copied().collect();
        let invalid_ids: Vec<i64> = ids_to_add
            .iter()
            .copied()
            .filter(|id| !valid_set.contains(id))
            .collect();
        if !invalid_ids.is_empty() {
            let joined = invalid_ids
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            return Ok(bad_request_msg(
                &call,
                format!("invalid courses to add ({joined})"),
            ));
        }

        let subs = db::active_subscriptions_for_child_courses(pool, &valid_ids).await?;
        let mut own_existing: HashSet<i64> = HashSet::new();
        let mut other_courses: Vec<i64> = Vec::new();
        for (mt_id, cid) in subs {
            if mt_id == template.id {
                own_existing.insert(cid);
            } else {
                other_courses.push(cid);
            }
        }
        if !other_courses.is_empty() {
            let joined = other_courses
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            return Ok(bad_request_msg(
                &call,
                format!("cannot add courses already associated with other templates ({joined})"),
            ));
        }

        for cid in valid_ids {
            if own_existing.contains(&cid) {
                continue;
            }
            let Some(child_course) = db::course_by_id(pool, cid).await? else {
                continue;
            };
            if child_course.root_account_id != course.root_account_id {
                // `require_same_root_account` on the subscription's save!
                const MSG: &str = "Child course must belong to the same root account as master course";
                return Ok(crate::api::error::record_invalid(&call, &[("child_course_id", MSG, MSG)]));
            }
            if let Some(existing) = db::find_child_subscription_for_pair(pool, template.id, cid).await? {
                if existing.workflow_state == "deleted" {
                    db::reactivate_child_subscription(pool, existing.id, now).await?;
                    link_syllabus_template(pool, &child_course, Some(template.id), now).await?;
                    db::remove_deactivation_prefix(pool, existing.id, cid).await?;
                }
            } else {
                db::insert_child_subscription(pool, template.id, cid, child_course.root_account_id, now)
                    .await?;
                link_syllabus_template(pool, &child_course, Some(template.id), now).await?;
            }
        }
    }

    if !ids_to_remove.is_empty() {
        let to_remove = db::list_active_child_subscriptions_for_template_and_courses(
            pool,
            template.id,
            &ids_to_remove,
        )
        .await?;
        let mig_prefix = format!("mastercourse_{default_shard}_{}_", template.id);
        for sub in to_remove {
            db::soft_delete_child_subscription(pool, sub.id, now).await?;
            if let Some(child_course) = db::course_by_id(pool, sub.child_course_id).await? {
                link_syllabus_template(pool, &child_course, None, now).await?;
            }
            db::add_deactivation_prefix(pool, sub.id, sub.child_course_id, &mig_prefix).await?;
        }
    }

    Ok(call.json(json!({ "success": true })))
}

async fn link_syllabus_template(
    pool: &canvas_db::PgPool,
    child_course: &MigrationCourseRow,
    template_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), canvas_db::Error> {
    let mut entries = yaml_hash_entries(child_course.settings.as_deref());
    match template_id {
        // `add_setting` casts with `val.to_s`; the id as the child's shard stores it
        Some(tid) => {
            let login = canvas_db::default_shard_id(pool).await?;
            let stored = canvas_db::shards::stored_key(tid, login, child_course.id);
            hash_set_sym(&mut entries, "syllabus_master_template_id", RubyValue::Str(stored.to_string()))
        }
        None => hash_remove(&mut entries, "syllabus_master_template_id"),
    }
    let yaml = encode_sym_hash(entries);
    db::update_course_settings(pool, child_course.id, &yaml, now).await?;
    Ok(())
}

async fn queue_migration_action(call: Call, cid: String, tid: String) -> Outcome {
    let (course, template, mut perm) = match load_course_and_template(&call, &cid, &tid, &[]).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    if active_migration_running(pool, &template, now).await? {
        return Ok(bad_request_msg(
            &call,
            "Cannot queue a migration while one is currently running",
        ));
    }
    if db::count_active_subscriptions(pool, template.id).await? == 0 {
        return Ok(bad_request_msg(&call, "No associated courses to migrate to"));
    }

    let comment = call.params.get("comment").map(str::to_string);
    let send_notification = param_to_boolean(call.params.value("send_notification"));

    let mut ms_entries: Vec<(RubyValue, RubyValue)> = Vec::new();
    for key in ["copy_settings", "publish_after_initial_sync"] {
        if call.params.has(key) {
            hash_set_sym(
                &mut ms_entries,
                key,
                RubyValue::Bool(param_to_boolean(call.params.value(key))),
            );
        }
    }
    if call.params.has("send_item_notifications") {
        let enabled = perm
            .feature_enabled(
                ContextRef::Account(course.account_id),
                "blueprint_item_notifications",
            )
            .await?;
        if enabled {
            hash_set_sym(
                &mut ms_entries,
                "send_item_notifications",
                RubyValue::Bool(param_to_boolean(call.params.value("send_item_notifications"))),
            );
        }
    }

    let ms_yaml = encode_sym_hash(ms_entries);
    let me_id = call.ctx.login.as_ref().unwrap().user.id;
    let root_account_id = template.root_account_id.unwrap_or(course.root_account_id);

    let mut mm = db::insert_master_migration_and_set_active(
        pool,
        template.id,
        me_id,
        root_account_id,
        comment.as_deref(),
        send_notification,
        Some(&ms_yaml),
        now,
    )
    .await?;

    // Enqueue `MasterCourses::MasterMigration#perform_exports(priority: Delayed::LOW_PRIORITY)`
    let hours = hours_until_expire(pool).await?;
    let expires_at = now + TimeDelta::hours(hours);
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = shard_id_from_default(default_shard);
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("MasterCourses::MasterMigration", mm.id, "perform_exports")
            .kwarg("priority", RubyValue::Int(i64::from(priority::LOW)))
            .sender(if call.ctx.app.test_mode { canvas_jobs::ruby::Sender::SelfObject } else { canvas_jobs::ruby::Sender::Bypass })
            .permanent_fail_cb("fail_export_with_error!"),
    );
    let opts = RubyOptions {
        priority: priority::LOW,
        max_attempts: 1,
        expires_at: Some(expires_at),
        strand: Strand::N(
            "master_course_exports".into(),
            Some(course.root_account_id.to_string()),
        ),
        shard_id,
        ..RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    ruby_jobs::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;

    let users = user_display_map(&call, &mut perm, vec![me_id]).await.map_err(Fallback::after_write)?;
    let val = serialize_master_migration(pool, &mut mm, now, &users, None, None).await?;
    Ok(call.json(val))
}

async fn restrict_item_action(call: Call, cid: String, tid: String) -> Outcome {
    let (course, template, _perm) = match load_course_and_template(&call, &cid, &tid, &[]).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };

    let content_type = call.params.get("content_type").unwrap_or("");
    let valid_types = [
        "assignment",
        "attachment",
        "course_pace",
        "discussion_topic",
        "external_tool",
        "lti-quiz",
        "quiz",
        "wiki_page",
    ];
    if !valid_types.contains(&content_type) {
        return Ok(bad_request_msg(
            &call,
            format!(
                "Must be a valid content type (assignment,attachment,course_pace,discussion_topic,external_tool,lti-quiz,quiz,wiki_page). Got {content_type}"
            ),
        ));
    }
    if !call.params.has("restricted") {
        return Ok(bad_request_msg(&call, "Must set 'restricted'"));
    }

    let content_id_raw = call.params.get("content_id").unwrap_or("");
    let content_id = match content_id_raw.parse::<i64>() {
        Ok(n) => n,
        Err(_) => {
            return Ok(call.error(ApiError::Json(
                StatusCode::NOT_FOUND,
                json!({ "message": format!("Could not find content: {content_type} {content_id_raw}") }),
            )));
        }
    };

    let pool = call.ctx.app.db.default_pool();
    let Some((target, sub_targets)) =
        db::find_restrict_item(pool, course.id, content_type, content_id).await?
    else {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": format!("Could not find content: {content_type} {content_id_raw}") }),
        )));
    };

    let restricted = param_to_boolean(call.params.value("restricted"));
    let custom_restrictions: Option<Vec<(String, bool)>> = match call.params.value("restrictions") {
        Some(Param::Hash(h)) => {
            let mut pairs = Vec::new();
            for (k, v) in h {
                pairs.push((k.clone(), param_to_boolean(Some(v))));
            }
            Some(pairs)
        }
        _ => None,
    };

    // Validate custom restrictions against `MasterCourses::LOCK_TYPES`
    if restricted {
        if let Some(ref custom) = custom_restrictions {
            let keys: Vec<&str> = custom.iter().map(|(k, _)| k.as_str()).collect();
            let is_all_only = keys.len() == 1 && keys[0] == "all";
            if !is_all_only && keys.iter().any(|k| !LOCK_TYPES.contains(k)) {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!(["Restrictions Invalid settings"]),
                )));
            }
        }
    }

    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let root_account_id = template.root_account_id.unwrap_or(course.root_account_id);

    let all_targets: Vec<db::RestrictTarget> = std::iter::once(target)
        .chain(sub_targets.into_iter())
        .collect();

    for t in all_targets {
        let asset_str = format!("{}_{}", t.asset_prefix, t.content_id);
        let mig_id = format!(
            "mastercourse_{default_shard}_{}_{}",
            template.id,
            md5_hex(asset_str.as_bytes())
        );
        let (tag, was_new) = db::find_or_create_master_content_tag(
            pool,
            template.id,
            &t.content_type,
            t.content_id,
            &mig_id,
            root_account_id,
            now,
        )
        .await?;

        let (new_restrictions, use_default) = if restricted {
            if let Some(ref custom) = custom_restrictions {
                let entries: Vec<(RubyValue, RubyValue)> = custom
                    .iter()
                    .map(|(k, v)| (RubyValue::Symbol(k.clone()), RubyValue::Bool(*v)))
                    .collect();
                (entries, false)
            } else {
                (default_restrictions_for(&template, &t), true)
            }
        } else {
            (Vec::new(), false)
        };

        let old_entries = yaml_hash_entries(tag.restrictions.as_deref());
        let tightened = !was_new
            && new_restrictions.iter().any(|(k, v)| {
                let key_s = match k {
                    RubyValue::Symbol(s) | RubyValue::Str(s) => s.as_str(),
                    _ => return false,
                };
                super::ruby_truthy(Some(v)) && !super::ruby_truthy(hash_get(&old_entries, key_s))
            });

        let new_yaml = if new_restrictions.is_empty() {
            None
        } else {
            Some(encode_sym_hash(new_restrictions))
        };
        db::update_master_content_tag(pool, tag.id, new_yaml.as_deref(), use_default, now).await?;
        if tightened {
            db::touch_content_row(pool, &t.content_type, t.content_id, now).await?;
        }
    }

    Ok(call.json(json!({ "success": true })))
}

fn default_restrictions_for(
    template: &MasterTemplateRow,
    target: &db::RestrictTarget,
) -> Vec<(RubyValue, RubyValue)> {
    if template.use_default_restrictions_by_type {
        if let Some(doc) = parse_yaml_doc(template.default_restrictions_by_type.as_deref()) {
            let sub = doc.get(&target.content_type).or_else(|| doc.get(&target.class_name));
            if let Some(YVal::Hash(entries)) | Some(YVal::HashWithIndifferentAccess(entries)) = sub {
                return entries
                    .iter()
                    .map(|(k, v)| {
                        let k_sym = match k {
                            YVal::Symbol(s) | YVal::Str(s) => RubyValue::Symbol(s.clone()),
                            other => super::yval_to_ruby(other),
                        };
                        (k_sym, super::yval_to_ruby(v))
                    })
                    .collect();
            }
        }
        return Vec::new();
    }
    yaml_hash_entries(template.default_restrictions.as_deref())
}

// ---------------------------------------------------------------------------
// Actions 6-13: unsynced_changes, migrations_{index,show}, migration_details,
//               subscriptions_index, imports_{index,show}, import_details
// ---------------------------------------------------------------------------

async fn unsynced_changes_action(call: Call, cid: String, tid: String) -> Outcome {
    let (course, template, _perm) = match load_course_and_template(&call, &cid, &tid, &[]).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let (last_started, _) = db::last_completed_master_migration_times(pool, template.id).await?;
    let Some(cutoff_time) = last_started else {
        return Ok(call.json(json!([{
            "asset_name": course.name,
            "change_type": "initial_sync",
        }])));
    };

    let max_records: usize = db::setting_value(pool, "master_courses_history_count")
        .await?
        .and_then(|s| s.parse().ok())
        .unwrap_or(150);

    let items = db::load_unsynced_changes(pool, course.id, cutoff_time, max_records).await?;
    let tags = db::all_master_content_tags_for_template(pool, template.id).await?;
    let mut locked_map: HashMap<(String, i64), bool> = HashMap::new();
    for tag in tags {
        let index_type = if tag.content_type == "Assignment" {
            "AbstractAssignment".to_string()
        } else {
            tag.content_type
        };
        if has_any_truthy_restriction(tag.restrictions.as_deref()) {
            locked_map.insert((index_type, tag.content_id), true);
        }
    }

    let empty_exc = HashMap::new();
    let mut changes: Vec<Value> = items
        .iter()
        .map(|asset| {
            let action = if asset.deleted {
                "deleted"
            } else if asset.created_at > cutoff_time {
                "created"
            } else {
                "updated"
            };
            let lookup_key = asset
                .submittable_key
                .clone()
                .unwrap_or_else(|| (asset.base_class_name.clone(), asset.id));
            let locked = locked_map.get(&lookup_key).copied().unwrap_or(false);
            changed_asset_json(&call, course.id, asset, action, locked, None, &empty_exc)
        })
        .collect();

    // Check `course.syllabus_updated_at > cutoff_time`
    if let Some(syl_ts) = course_syllabus_updated_at(course.settings.as_deref()) {
        if syl_ts > cutoff_time {
            changes.push(changed_syllabus_json(&call, course.id, None));
        }
    }

    Ok(call.json(Value::Array(changes)))
}

fn course_syllabus_updated_at(settings_raw: Option<&str>) -> Option<NaiveDateTime> {
    let doc = parse_yaml_doc(settings_raw)?;
    let val = doc.get("syllabus_updated_at")?;
    match val {
        YVal::Time(t) | YVal::DateTime(t) => chrono::NaiveDate::from_ymd_opt(
            t.year,
            u32::from(t.month),
            u32::from(t.day),
        )
        .and_then(|d| {
            d.and_hms_nano_opt(u32::from(t.hour), u32::from(t.min), u32::from(t.sec), t.nsec)
        }),
        YVal::Object { class, ivars } if class == "ActiveSupport::TimeWithZone" => {
            for (k, v) in ivars {
                if matches!(k, YVal::Str(s) if s == "utc") {
                    if let YVal::Time(t) = v {
                        return chrono::NaiveDate::from_ymd_opt(
                            t.year,
                            u32::from(t.month),
                            u32::from(t.day),
                        )
                        .and_then(|d| {
                            d.and_hms_nano_opt(
                                u32::from(t.hour),
                                u32::from(t.min),
                                u32::from(t.sec),
                                t.nsec,
                            )
                        });
                    }
                }
            }
            None
        }
        YVal::Str(s) => {
            let trimmed = s.trim();
            chrono::DateTime::parse_from_rfc3339(trimmed)
                .map(|dt| dt.naive_utc())
                .ok()
                .or_else(|| NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S%.f UTC").ok())
                .or_else(|| NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S UTC").ok())
                .or_else(|| NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S%.f Z").ok())
                .or_else(|| NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S Z").ok())
                .or_else(|| NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S%.f").ok())
                .or_else(|| NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S").ok())
        }
        _ => None,
    }
}

async fn migrations_index_action(call: Call, cid: String, tid: String) -> Outcome {
    let (course, template, mut perm) = match load_course_and_template(&call, &cid, &tid, &[]).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let (limit, offset) = match page_bounds(&call) {
        Ok(b) => b,
        Err(res) => return Ok(res),
    };
    let (mut rows, total) = db::list_master_migrations(pool, template.id, limit, offset).await?;

    let uids: Vec<i64> = rows.iter().filter_map(|m| m.user_id).collect();
    let users = user_display_map(&call, &mut perm, uids).await?;
    let mut out = Vec::with_capacity(rows.len());
    for mm in &mut rows {
        out.push(serialize_master_migration(pool, mm, now, &users, None, None).await?);
    }

    let url = format!(
        "{}/api/v1/courses/{}/blueprint_templates/{}/migrations",
        call.origin,
        course.id,
        strip_json(&tid)
    );
    Ok(with_links(&call, call.json(Value::Array(out)), &url, total))
}

async fn migrations_show_action(call: Call, cid: String, tid: String, id_raw: String) -> Outcome {
    let (_course, template, mut perm) = match load_course_and_template(&call, &cid, &tid, &[]).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let id = find_param(&id_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(mut mm) = db::find_master_migration_in_template(pool, template.id, id).await? else {
        return Ok(not_found(&call));
    };
    let now = call.ctx.clock.now_naive();
    let users = user_display_map(&call, &mut perm, mm.user_id.into_iter().collect()).await?;
    let val = serialize_master_migration(pool, &mut mm, now, &users, None, None).await?;
    Ok(call.json(val))
}

async fn migration_details_action(call: Call, cid: String, tid: String, id_raw: String) -> Outcome {
    let (course, template, _perm) = match load_course_and_template(&call, &cid, &tid, &[]).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let id = where_param(&id_raw);
    let pool = call.ctx.app.db.default_pool();
    let Some(mm) = db::find_master_migration_in_template(pool, template.id, id).await? else {
        return Ok(not_found(&call));
    };

    let Some(er_doc) = parse_yaml_doc(mm.export_results.as_deref()) else {
        return Ok(call.json(json!([])));
    };
    let Some(selective) = er_doc.get("selective") else {
        return Ok(call.json(json!([])));
    };
    let sub_ids: Vec<i64> = selective
        .get("subscriptions")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_i64()).collect())
        .unwrap_or_default();
    let subs = db::list_subscriptions_by_ids(pool, template.id, &sub_ids).await?;

    render_blueprint_changes(&call, course.id, &mm, template.id, selective, &subs, None).await
}

async fn subscriptions_index_action(call: Call, cid: String) -> Outcome {
    let (course, _, perm) = match load_course_and_subscription(&call, &cid, None).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let (limit, offset) = match page_bounds(&call) {
        Ok(b) => b,
        Err(res) => return Ok(res),
    };
    let (subs, total) =
        db::list_active_child_subscriptions_for_course(pool, course.id, limit, offset).await?;

    let include_concluded = perm
        .feature_enabled(
            ContextRef::Account(perm.site_admin),
            "ux_list_concluded_courses_in_bp",
        )
        .await?;
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));

    let mut out = Vec::with_capacity(subs.len());
    for sub in &subs {
        let Some(template) = db::find_master_template_by_id(pool, sub.master_template_id).await? else {
            continue;
        };
        let Some(bp_course) = db::course_by_id(pool, template.course_id).await? else {
            continue;
        };
        let terms = db::enrollment_term_names(pool, &[bp_course.enrollment_term_id]).await?;
        let term_name = terms
            .get(&bp_course.enrollment_term_id)
            .map(String::as_str)
            .unwrap_or("");

        // `bp_course.account.grants_any_right?(@current_user, :read_sis, :manage_sis)`
        let bp_scope = GroupScope {
            users: me.into_iter().collect(),
            accounts: vec![AccountId(bp_course.account_id), AccountId(bp_course.root_account_id)],
            ..Default::default()
        };
        let mut bp_perm = Perm::load(&call, &bp_scope).await?;
        let can_read_sis = bp_perm
            .ask(|p| {
                let a = p.account(AccountId(bp_course.account_id));
                p.grants(a, me, "read_sis") || p.grants(a, me, "manage_sis")
            })
            .await?;

        let bp_json = serialize_course_summary(
            &call,
            &mut bp_perm,
            &bp_course,
            term_name,
            can_read_sis,
            include_concluded,
            false,
            None,
            None,
            &HashMap::new(),
        )
        .await?;
        out.push(json!({
            "id": sub.id,
            "template_id": sub.master_template_id,
            "blueprint_course": bp_json,
        }));
    }

    let url = format!("{}/api/v1/courses/{}/blueprint_subscriptions", call.origin, course.id);
    Ok(with_links(&call, call.json(Value::Array(out)), &url, total))
}

fn master_migration_id_from_cm(cm: &ContentMigrationRow) -> Option<i64> {
    parse_yaml_doc(cm.migration_settings.as_deref())?
        .get("master_migration_id")?
        .as_i64()
}

async fn imports_index_action(call: Call, cid: String, sid: String) -> Outcome {
    let (course, sub_opt, mut perm) =
        match load_course_and_subscription(&call, &cid, Some(&sid)).await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
    let sub = sub_opt.unwrap();
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let (limit, offset) = match page_bounds(&call) {
        Ok(b) => b,
        Err(res) => return Ok(res),
    };
    let (cms, total) = db::list_blueprint_imports(pool, course.id, sub.id, limit, offset).await?;

    let mut mms: Vec<(ContentMigrationRow, MasterMigrationRow)> = Vec::new();
    let mut uids = Vec::new();
    for cm in cms {
        let Some(mm_id) = master_migration_id_from_cm(&cm) else {
            return Ok(not_found(&call));
        };
        let Some(mm) = db::find_master_migration_by_id(pool, mm_id).await? else {
            return Ok(not_found(&call));
        };
        if let Some(u) = mm.user_id {
            uids.push(u);
        }
        mms.push((cm, mm));
    }
    let users = user_display_map(&call, &mut perm, uids).await?;
    let mut out = Vec::with_capacity(mms.len());
    for (cm, mut mm) in mms {
        out.push(
            serialize_master_migration(pool, &mut mm, now, &users, Some(sub.id), Some(cm.id))
                .await?,
        );
    }

    let url = format!(
        "{}/api/v1/courses/{}/blueprint_subscriptions/{}/migrations",
        call.origin,
        course.id,
        strip_json(&sid)
    );
    Ok(with_links(&call, call.json(Value::Array(out)), &url, total))
}

async fn imports_show_action(call: Call, cid: String, sid: String, id_raw: String) -> Outcome {
    let (course, sub_opt, mut perm) =
        match load_course_and_subscription(&call, &cid, Some(&sid)).await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
    let sub = sub_opt.unwrap();
    let id = find_param(&id_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(cm) = db::find_blueprint_import(pool, course.id, Some(sub.id), id).await? else {
        return Ok(not_found(&call));
    };
    let Some(mm_id) = master_migration_id_from_cm(&cm) else {
        return Ok(not_found(&call));
    };
    let Some(mut mm) = db::find_master_migration_by_id(pool, mm_id).await? else {
        return Ok(not_found(&call));
    };
    let now = call.ctx.clock.now_naive();
    let users = user_display_map(&call, &mut perm, mm.user_id.into_iter().collect()).await?;
    let val =
        serialize_master_migration(pool, &mut mm, now, &users, Some(sub.id), Some(cm.id)).await?;
    Ok(call.json(val))
}

async fn import_details_action(call: Call, cid: String, sid: String, id_raw: String) -> Outcome {
    let (course, sub_opt, _perm) =
        match load_course_and_subscription(&call, &cid, Some(&sid)).await? {
            Ok(v) => v,
            Err(res) => return Ok(res),
        };
    let sub = sub_opt.unwrap();
    let id = where_param(&id_raw);
    let pool = call.ctx.app.db.default_pool();
    let Some(cm) = db::find_blueprint_import(pool, course.id, None, id).await? else {
        return Ok(not_found(&call));
    };
    let Some(mm_id) = master_migration_id_from_cm(&cm) else {
        return Ok(not_found(&call));
    };
    let Some(mm) = db::find_master_migration_by_id(pool, mm_id).await? else {
        return Ok(not_found(&call));
    };
    let Some(er_doc) = parse_yaml_doc(mm.export_results.as_deref()) else {
        return Ok(call.json(json!([])));
    };
    let Some(selective) = er_doc.get("selective") else {
        return Ok(call.json(json!([])));
    };
    let sub_ids: Vec<i64> = selective
        .get("subscriptions")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_i64()).collect())
        .unwrap_or_default();
    if !sub_ids.contains(&sub.id) {
        return Ok(call.json(json!([])));
    }

    render_blueprint_changes(
        &call,
        course.id,
        &mm,
        mm.master_template_id,
        selective,
        std::slice::from_ref(&sub),
        Some(sub.id),
    )
    .await
}

async fn render_blueprint_changes(
    call: &Call,
    course_id: i64,
    mm: &MasterMigrationRow,
    template_id: i64,
    selective: &YVal,
    subs: &[ChildSubscriptionRow],
    child_sub_id: Option<i64>,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let sub_ids: Vec<i64> = subs.iter().map(|s| s.id).collect();
    let sub_by_id: HashMap<i64, &ChildSubscriptionRow> = subs.iter().map(|s| (s.id, s)).collect();

    // Build `exceptions` map: migration_id -> Vec<{ course_id, conflicting_changes }>
    let mut exceptions: HashMap<String, Vec<Value>> = HashMap::new();
    let res_rows = db::migration_results_for_subscriptions(pool, mm.id, &sub_ids).await?;
    for r in res_rows {
        let Some(sub) = sub_by_id.get(&r.child_subscription_id) else {
            continue;
        };
        let Some(doc) = parse_yaml_doc(r.results.as_deref()) else {
            continue;
        };
        let Some(skipped) = doc.get("skipped").and_then(|v| v.as_array()) else {
            continue;
        };
        if skipped.is_empty() {
            continue;
        }
        let mut skipped_mig_ids: Vec<String> = Vec::new();
        for item in skipped {
            match item {
                YVal::Symbol(s) if s == "syllabus" => {
                    exceptions.entry("syllabus".into()).or_default().push(json!({
                        "course_id": sub.child_course_id,
                        "conflicting_changes": ["content"],
                    }));
                }
                YVal::Str(s) => skipped_mig_ids.push(s.clone()),
                _ => {}
            }
        }
        if !skipped_mig_ids.is_empty() {
            let child_tags =
                db::child_content_tags_by_migration_ids(pool, sub.id, &skipped_mig_ids).await?;
            for ctag in child_tags {
                let Some(mid) = ctag.migration_id else {
                    continue;
                };
                let cols: Vec<String> = parse_yaml_doc(ctag.downstream_changes.as_deref())
                    .and_then(|v| v.as_array().map(|a| a.to_vec()))
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|v| match v {
                        YVal::Str(s) | YVal::Symbol(s) => Some(s),
                        _ => None,
                    })
                    .collect();
                let classes = change_classes_for(&ctag.content_type, &cols);
                exceptions.entry(mid).or_default().push(json!({
                    "course_id": sub.child_course_id,
                    "conflicting_changes": classes,
                }));
            }
        }
    }

    let updated_syllabus = selective
        .get("updated")
        .and_then(|u| u.get("syllabus"))
        .is_some_and(|v| yval_truthy(Some(v)));

    let mut changes: Vec<Value> = Vec::new();
    for action in ["created", "updated", "deleted"] {
        let mut mig_ids: Vec<String> = Vec::new();
        if let Some(YVal::Hash(entries)) | Some(YVal::HashWithIndifferentAccess(entries)) =
            selective.get(action)
        {
            for (k, v) in entries {
                if action == "updated" && matches!(k, YVal::Str(s) | YVal::Symbol(s) if s == "syllabus") {
                    continue;
                }
                if let YVal::Array(arr) = v {
                    for item in arr {
                        if let YVal::Str(s) = item {
                            mig_ids.push(s.clone());
                        }
                    }
                }
            }
        }
        if mig_ids.is_empty() {
            continue;
        }

        if let Some(sub_id) = child_sub_id {
            let child_tags = db::child_content_tags_by_migration_ids(pool, sub_id, &mig_ids).await?;
            let found_mids: Vec<String> = child_tags
                .iter()
                .filter_map(|t| t.migration_id.clone())
                .collect();
            let master_tags =
                db::master_content_tags_by_migration_ids(pool, template_id, &found_mids).await?;
            let restricted_set: HashSet<String> = master_tags
                .into_iter()
                .filter(|t| has_any_truthy_restriction(t.restrictions.as_deref()))
                .filter_map(|t| t.migration_id)
                .collect();

            for ctag in child_tags {
                if matches!(ctag.content_type.as_str(), "AssignmentGroup" | "ContentTag") {
                    continue;
                }
                let Some(asset) =
                    db::load_changed_asset(pool, &ctag.content_type, ctag.content_id).await?
                else {
                    continue;
                };
                let mid = ctag.migration_id.as_deref().unwrap_or("");
                let locked = restricted_set.contains(mid);
                changes.push(changed_asset_json(
                    call,
                    course_id,
                    &asset,
                    action,
                    locked,
                    Some(mid),
                    &exceptions,
                ));
            }
        } else {
            let master_tags =
                db::master_content_tags_by_migration_ids(pool, template_id, &mig_ids).await?;
            let restricted_set: HashSet<String> = master_tags
                .iter()
                .filter(|t| has_any_truthy_restriction(t.restrictions.as_deref()))
                .filter_map(|t| t.migration_id.clone())
                .collect();

            for mtag in master_tags {
                if matches!(mtag.content_type.as_str(), "AssignmentGroup" | "ContentTag") {
                    continue;
                }
                let Some(asset) =
                    db::load_changed_asset(pool, &mtag.content_type, mtag.content_id).await?
                else {
                    continue;
                };
                let mid = mtag.migration_id.as_deref().unwrap_or("");
                let locked = restricted_set.contains(mid);
                changes.push(changed_asset_json(
                    call,
                    course_id,
                    &asset,
                    action,
                    locked,
                    Some(mid),
                    &exceptions,
                ));
            }
        }
    }

    if updated_syllabus {
        changes.push(changed_syllabus_json(call, course_id, Some(&exceptions)));
    }
    let copy_settings = parse_yaml_doc(mm.migration_settings.as_deref())
        .is_some_and(|v| yval_truthy(v.get("copy_settings")));
    if copy_settings {
        changes.push(changed_settings_json(call, course_id));
    }

    Ok(call.json(Value::Array(changes)))
}
