//! `AssignmentsApiController#{show,create,update}`, `AssignmentsController#destroy`,
//! and `AssignmentExtensionsController#create`.

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::assignments_store as store;
use canvas_db::serializer_assignment_rows as adb;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::Unported;
use canvas_serializers::assignment::{
    AssignmentArgs, AssignmentNeed, AssignmentRows, AssignmentSubmission, AssignmentView,
};
use serde_json::{Value, json};

use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, ruby_array, unauthorized, view,
};
use super::{
    CwPerm, all_day_interpretation, encryption_key, fancy_midnight, has_str, jwt_encryption_key,
    param_to_bool, param_to_f64, param_to_i32, parse_id, parse_iso8601_utc, strip_json,
};
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::{AppState, Source};

pub async fn show(
    State(app): State<AppState>,
    Path((course, assignment)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| show_action(call, course, assignment, lang)).await
}

pub async fn create(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| create_action(call, course, lang)).await
}

pub async fn update(
    State(app): State<AppState>,
    Path((course, assignment)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| update_action(call, course, assignment, lang)).await
}

pub async fn destroy(
    State(app): State<AppState>,
    Path((course, assignment)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| destroy_action(call, course, assignment, lang)).await
}

pub async fn create_extensions(
    State(app): State<AppState>,
    Path((course, assignment)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| create_extensions_action(call, course, assignment, lang)).await
}

async fn show_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    let params = &call.params;
    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    // `log_api_asset_access` writes `asset_user_accesses` on token requests.
    let token = call
        .ctx
        .login
        .as_ref()
        .is_some_and(|l| matches!(l.source, Source::Token(_)));

    let pool = call.ctx.app.db.default_pool();
    if store::find_active_assignment_id(pool, course.id, asg_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();

    let mut includes = ruby_array(params, "include").unwrap_or_default();
    if has_str(&includes, "peer_review") {
        return Err(Fallback("assignments_api show include peer_review"));
    }
    let include_can_submit = has_str(&includes, "can_submit");
    if include_can_submit && !has_str(&includes, "submission") {
        includes.push("submission".into());
    }
    let include_submission = has_str(&includes, "submission");
    let observed_users = include_submission && has_str(&includes, "observed_users");
    let override_dates = if params.has("override_assignment_dates") {
        params.boolean("override_assignment_dates")
    } else {
        true
    };
    let needs_grading_by_section = params.boolean("needs_grading_count_by_section");
    let include_all_dates = params.boolean("all_dates");

    let mut sub_ids: Vec<i64> = Vec::new();
    if include_submission {
        if let Some(uid) = me {
            let mut sub_users = vec![uid];
            if observed_users {
                sub_users.extend(adb::observed_student_ids(pool, course.id, uid).await?);
                sub_users.sort();
                sub_users.dedup();
            }
            let subs = adb::submissions_for_assignments_and_users(pool, course.id, &[asg_id], &sub_users).await?;
            for s in subs {
                sub_ids.push(s.id);
            }
        }
    }

    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        submissions: sub_ids.clone(),
        viewer: me,
        include_needs_grading: true,
        include_needs_grading_by_section: needs_grading_by_section,
        include_visibility: has_str(&includes, "assignment_visibility"),
        include_score_statistics: has_str(&includes, "score_statistics"),
        include_peer_review: has_str(&includes, "peer_review"),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let enc_key = encryption_key(&call)?.to_string();
    let jwt_key = jwt_encryption_key()?;

    // Check `use_quiz_json?` and `context_module_action(:read)` before serializing.
    let result_type_quiz = params.get("result_type") == Some("Quiz");
    let in_module = store::assignment_in_any_context_module(pool, asg_id).await?;

    let outcome = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let a_fact = p
                .facts
                .coursework
                .assignments
                .get(&asg_id)
                .ok_or(Unported("assignment policy fact missing"))?;
            if !p.grants(a_fact, me.map(UserId), "read") {
                return Ok(Err(()));
            }
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            let a_row = &rows.assignments[&asg_id];
            let is_active_observer = me.is_some_and(|uid| {
                p.facts.coursework.cw_enrollments.iter().any(|e| {
                    e.course_id == CourseId(course.id)
                        && e.user_id == UserId(uid)
                        && e.kind == canvas_policy::facts::EnrollmentType::Observer
                        && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive" | "completed")
                })
            });
            if is_active_observer && a_row.only_visible_to_overrides {
                return Err(Unported("observer differentiated assignment visibility"));
            }
            if !av.assignment_visible_to_user(a_row, me) {
                return Ok(Err(()));
            }

            if result_type_quiz
                && p.feature_enabled(AccountId(course.root_account_id), "newquizzes_on_quiz_page")
            {
                return Err(Unported("assignments_api show quiz_json"));
            }

            // `context_module_action(:read)` updates `context_module_progressions` for non-admin
            // users when the assignment is unlocked and belongs to a module.
            let is_admin = p.grants(c, me.map(UserId), "read_as_admin");
            if in_module && !is_admin {
                let lock = av.assignment_lock_info(a_row)?;
                let blocked = lock.as_ref().is_some_and(|l| l.can_view == Some(false));
                if !blocked {
                    return Err(Unported("assignments_api show context_module_action"));
                }
            }

            let can = |r: &str| p.grants(c, me.map(UserId), r);
            let gran = can("manage_assignments_add")
                || can("manage_assignments_edit")
                || can("manage_assignments_delete");
            let include_visibility =
                has_str(&includes, "assignment_visibility") && (can("read_as_admin") || can("manage_grades") || gran);
            let include_overrides = has_str(&includes, "overrides") && gran;

            let sub = if include_submission {
                if observed_users {
                    Some(AssignmentSubmission::Many(&sub_ids))
                } else {
                    sub_ids.first().copied().map(AssignmentSubmission::One)
                }
            } else {
                None
            };

            let aj = av.assignment_json(&AssignmentArgs {
                assignment: asg_id,
                include_discussion_topic: true,
                include_all_dates,
                override_dates,
                needs_grading_count_by_section: needs_grading_by_section,
                include_can_edit: has_str(&includes, "can_edit"),
                include_visibility,
                include_score_statistics: has_str(&includes, "score_statistics"),
                include_overrides,
                include_can_submit,
                include_webhook_info: has_str(&includes, "webhook_info"),
                include_ab_guid: has_str(&includes, "ab_guid"),
                include_checkpoints: has_str(&includes, "checkpoints"),
                include_peer_review: has_str(&includes, "peer_review"),
                submission: sub,
                submission_includes: &includes,
                ..AssignmentArgs::default()
            })?;
            Ok(Ok(Value::Object(aj)))
        })
        .await??;

    match outcome {
        Ok(body) => {
            if token {
                if let Some(uid) = me {
                    let a_row = rows.assignments.get(&asg_id);
                    let ag_code = a_row
                        .and_then(|a| a.assignment_group_id)
                        .map(|gid| format!("assignment_group_{gid}"))
                        .unwrap_or_else(|| "unknown".into());
                    let title = a_row.and_then(|a| a.title.as_deref());
                    let _ = canvas_db::courses_rows::log_course_asset_access(
                        pool,
                        uid,
                        course.id,
                        course.root_account_id,
                        &format!("assignment_{asg_id}"),
                        "assignments",
                        &ag_code,
                        None,
                        title,
                        now,
                    )
                    .await;
                }
            }
            Ok(call.json(body))
        }
        Err(()) => Ok(unauthorized(&call)),
    }
}

/// Serialize one newly created / updated / destroyed assignment with `assignment_json`.
async fn serialize_assignment(
    call: &Call,
    course_id: i64,
    asg_id: i64,
    override_dates: bool,
    include_peer_review: bool,
) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let need = AssignmentNeed {
        course: Some(course_id),
        assignments: vec![asg_id],
        viewer: me,
        include_needs_grading: true,
        include_peer_review,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(call, &gscope, &cw_scope).await?;
    let enc_key = encryption_key(call)?.to_string();
    let jwt_key = jwt_encryption_key()?;
    let val = perm
        .ask(|p| {
            let v = view(call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            let aj = av.assignment_json(&AssignmentArgs {
                assignment: asg_id,
                include_discussion_topic: true,
                override_dates,
                include_peer_review,
                ..AssignmentArgs::default()
            })?;
            Ok::<Value, Unported>(Value::Object(aj))
        })
        .await??;
    Ok(val)
}

const ALLOWED_SUBMISSION_TYPES: &[&str] = &[
    "online_quiz",
    "none",
    "on_paper",
    "discussion_topic",
    "external_tool",
    "online_upload",
    "online_text_entry",
    "online_url",
    "media_recording",
    "not_graded",
    "wiki_page",
    "student_annotation",
    "ams",
    "",
];

const SIMPLE_SUBMISSION_TYPES: &[&str] = &[
    "none",
    "on_paper",
    "online_upload",
    "online_text_entry",
    "online_url",
    "media_recording",
    "not_graded",
];

const ALLOWED_GRADING_TYPES: &[&str] = &[
    "pass_fail",
    "percent",
    "letter_grade",
    "gpa_scale",
    "points",
    "not_graded",
];

fn parse_submission_types_param(param: Option<&Param>) -> Result<Option<Vec<String>>, Fallback> {
    let Some(p) = param else {
        return Ok(None);
    };
    let items: Vec<String> = match p {
        Param::List(list) => list
            .iter()
            .filter_map(Param::text)
            .map(|s| if s == "online_media_recording" { "media_recording".to_string() } else { s.to_string() })
            .collect(),
        Param::Str(s) => vec![if s == "online_media_recording" {
            "media_recording".to_string()
        } else {
            s.clone()
        }],
        Param::Null => return Ok(None),
        _ => return Err(Fallback("assignment non-array submission_types")),
    };
    Ok(Some(items))
}

fn check_complex_assignment_params(ap: &indexmap::IndexMap<String, Param>) -> Result<(), Fallback> {
    const COMPLEX_KEYS: &[&str] = &[
        "assignment_overrides",
        "external_tool_tag_attributes",
        "quiz_lti",
        "new_quizzes_quiz_type",
        "new_quizzes_anonymous_submission",
        "moderated_grading",
        "grader_count",
        "final_grader_id",
        "grader_comments_visible_to_graders",
        "graders_anonymous_to_graders",
        "grader_names_visible_to_final_grader",
        "anonymous_grading",
        "secure_params",
        "asset_processors",
        "turnitin_enabled",
        "turnitin_settings",
        "vericite_enabled",
        "vericite_settings",
        "report_visibility",
        "ab_guid",
        "annotatable_attachment_id",
        "require_lockdown_browser",
        "notify_of_update",
        "peer_review",
        "migrated_urls_report_url",
        "duplicated_successfully",
        "alignment_cloned_successfully",
        "migrated_successfully",
        "cc_imported_successfully",
        "sis_assignment_id",
        "integration_id",
        "integration_data",
    ];
    for key in COMPLEX_KEYS {
        if let Some(v) = ap.get(*key) {
            if !matches!(v, Param::Null) {
                return Err(Fallback("assignment complex param"));
            }
        }
    }
    if let Some(desc) = ap.get("description").and_then(Param::text) {
        if desc.contains('<') || desc.contains("http://") || desc.contains("https://") {
            return Err(Fallback("assignment description HTML sanitization"));
        }
    }
    Ok(())
}

async fn create_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let pool = call.ctx.app.db.default_pool();
    let cmeta = store::course_write_meta(pool, course.id).await?;
    // Non-UTC time zone changes `fancy_midnight` / `all_day` interpretation.
    if cmeta.time_zone.as_deref().is_some_and(|tz| tz != "UTC") {
        return Err(Fallback("assignment create non-UTC course time zone"));
    }

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();

    if let Some(uid) = me {
        if let Some(u) = canvas_db::users::profile(pool, uid).await? {
            if u.time_zone.as_deref().is_some_and(|tz| tz != "UTC") {
                return Err(Fallback("assignment create non-UTC user time zone"));
            }
        }
    }

    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let (can_create, peer_review_flag, horizon_flag) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let can = p.grants(c, me.map(UserId), "manage_assignments_add");
            let pr = p.feature_enabled(AccountId(course.account_id), "peer_review_allocation_and_grading");
            let hz = p.feature_enabled(AccountId(course.account_id), "horizon_course");
            (can, pr, hz)
        })
        .await?;
    if !can_create {
        return Ok(unauthorized(&call));
    }
    if horizon_flag {
        return Err(Fallback("assignment create horizon course"));
    }

    let Some(Param::Hash(ap)) = call.params.value("assignment") else {
        return Err(Fallback("assignment create missing assignment param"));
    };
    check_complex_assignment_params(ap)?;

    if store::course_has_grading_periods(pool, course.id, cmeta.enrollment_term_id).await? {
        return Err(Fallback("assignment create grading periods"));
    }
    let has_students = store::course_has_student_enrollments(pool, course.id).await?;
    if store::any_notifications_exist(pool).await? {
        return Err(Fallback("assignment create broadcast notifications"));
    }

    // Account settings that enforce due_date / name_length / sis_default_grade_export.
    let acct_chain = canvas_db::serializer_rows::accounts_with_chain(pool, &[course.account_id]).await?;
    for a in &acct_chain {
        if let Some(s) = a.settings.as_deref() {
            if s.contains("require_due_date")
                || s.contains("max_assignment_name_length")
                || s.contains("sis_default_grade_export")
                || s.contains("post_grades_to_sis")
            {
                return Err(Fallback("assignment create account SIS/name/due_date setting"));
            }
        }
    }

    // Validate submission_types.
    let sub_types = parse_submission_types_param(ap.get("submission_types"))?;
    if let Some(ref st) = sub_types {
        if !st.iter().all(|s| ALLOWED_SUBMISSION_TYPES.contains(&s.as_str())) {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "errors": { "assignment[submission_types]": [{ "attribute": "assignment[submission_types]", "type": "Invalid submission types", "message": "Invalid submission types" }] } }),
            ));
        }
        if !st.iter().all(|s| SIMPLE_SUBMISSION_TYPES.contains(&s.as_str())) {
            return Err(Fallback("assignment create non-simple submission_types"));
        }
    }

    let grading_type = ap
        .get("grading_type")
        .and_then(Param::text)
        .filter(|s| !s.is_empty())
        .unwrap_or("points");
    if !ALLOWED_GRADING_TYPES.contains(&grading_type) {
        return Err(Fallback("assignment create invalid grading_type validation"));
    }
    if matches!(grading_type, "letter_grade" | "gpa_scale") || ap.contains_key("grading_standard_id") {
        return Err(Fallback("assignment create grading_standard"));
    }

    let peer_reviews = ap.get("peer_reviews").is_some_and(param_to_bool);
    let automatic_peer_reviews = ap.get("automatic_peer_reviews").is_some_and(param_to_bool);
    if peer_reviews && (peer_review_flag || automatic_peer_reviews) {
        return Err(Fallback("assignment create peer review sub-assignment or auto job"));
    }
    if ap.get("group_category_id").and_then(Param::text).is_some_and(|s| !s.is_empty()) {
        return Err(Fallback("assignment create group_category"));
    }

    // Validate dates (ISO 8601).
    let parse_opt_date = |key: &str| -> Result<Option<chrono::NaiveDateTime>, Fallback> {
        match ap.get(key) {
            None | Some(Param::Null) => Ok(None),
            Some(p) => match p.text() {
                None | Some("") => Ok(None),
                Some(s) => parse_iso8601_utc(s).map(Some).ok_or(Fallback("assignment create invalid date")),
            },
        }
    };
    let raw_due = parse_opt_date("due_at")?;
    let unlock_at = parse_opt_date("unlock_at")?;
    let raw_lock = parse_opt_date("lock_at")?;
    let due_at = raw_due.map(fancy_midnight);
    let lock_at = raw_lock.map(fancy_midnight);

    // Date ordering validations (hand errors to Rails for exact i18n error body).
    if let (Some(u), Some(d)) = (unlock_at, due_at) {
        if u > d {
            return Err(Fallback("assignment create date ordering validation"));
        }
    }
    if let (Some(d), Some(l)) = (due_at, lock_at) {
        if d > l {
            return Err(Fallback("assignment create date ordering validation"));
        }
    }
    if let (Some(u), Some(l)) = (unlock_at, lock_at) {
        if u > l {
            return Err(Fallback("assignment create date ordering validation"));
        }
    }

    // Points possible: defaults to 0 on create when blank.
    let points_possible: Option<f64> = match ap.get("points_possible") {
        None | Some(Param::Null) => Some(0.0),
        Some(p) => {
            if p.text().is_none_or(|s| s.trim().is_empty()) {
                Some(0.0)
            } else {
                let v = param_to_f64(p).ok_or(Fallback("assignment create non-numeric points_possible"))?;
                if v < 0.0 || v > 1_000_000_000.0 || v.is_nan() {
                    return Err(Fallback("assignment create points_possible validation"));
                }
                Some(v)
            }
        }
    };

    let hide_in_gradebook = ap.get("hide_in_gradebook").is_some_and(param_to_bool);
    let omit_from_final_grade = ap.get("omit_from_final_grade").is_some_and(param_to_bool);
    if hide_in_gradebook && (!omit_from_final_grade || points_possible.is_some_and(|p| p > 0.0)) {
        return Err(Fallback("assignment create hide_in_gradebook validation"));
    }

    let allowed_attempts = match ap.get("allowed_attempts") {
        None | Some(Param::Null) => None,
        Some(p) => {
            let v = param_to_i32(p).ok_or(Fallback("assignment create non-int allowed_attempts"))?;
            if v == -1 {
                None
            } else if v <= 0 {
                return Err(Fallback("assignment create allowed_attempts validation"));
            } else {
                Some(v)
            }
        }
    };

    // Assignment group resolution.
    let group_id = if let Some(ag_p) = ap.get("assignment_group_id") {
        let s = ag_p.text().unwrap_or("");
        if s.is_empty() {
            store::ensure_default_assignment_group(pool, course.id, Some(course.root_account_id), now)
                .await?
                .id
        } else {
            let gid = s.parse::<i64>().unwrap_or(0);
            if gid <= 0 {
                return Err(Fallback("assignment create invalid assignment_group_id"));
            }
            match store::find_active_assignment_group(pool, course.id, gid).await? {
                Some(g) => g.id,
                None => {
                    store::ensure_default_assignment_group(pool, course.id, Some(course.root_account_id), now)
                        .await?
                        .id
                }
            }
        }
    } else {
        store::ensure_default_assignment_group(pool, course.id, Some(course.root_account_id), now)
            .await?
            .id
    };

    let title = ap
        .get("name")
        .and_then(Param::text)
        .filter(|s| !s.is_empty())
        .ok_or(Fallback("assignment create blank name"))?;
    if title.chars().count() > 255 {
        return Err(Fallback("assignment create name length validation"));
    }

    let submission_types_str = match sub_types {
        Some(list) if !list.is_empty() => list.join(","),
        _ if grading_type == "not_graded" => "not_graded".to_string(),
        _ => "none".to_string(),
    };
    let effective_allowed_attempts = if matches!(submission_types_str.as_str(), "none" | "on_paper") {
        None
    } else {
        allowed_attempts
    };

    let allowed_extensions = match ap.get("allowed_extensions") {
        None | Some(Param::Null) => None,
        Some(Param::List(items)) => {
            let mut exts = Vec::with_capacity(items.len());
            for item in items {
                let s = item.text().ok_or(Fallback("assignment create non-string extension"))?;
                exts.push(s.trim_start_matches('.').to_string());
            }
            let joined = exts.join(",");
            if joined.len() > 255 {
                return Err(Fallback("assignment create allowed_extensions length validation"));
            }
            Some(joined)
        }
        _ => return Err(Fallback("assignment create non-list allowed_extensions")),
    };

    let published = ap.get("published").is_some_and(param_to_bool);
    let workflow_state = if published { "published" } else { "unpublished" };
    let position = match ap.get("position").and_then(param_to_i32) {
        Some(p) => p,
        None => store::next_assignment_position(pool, group_id).await?,
    };
    let (all_day, all_day_date) = all_day_interpretation(due_at, None, false, None);
    let post_to_sis = ap.get("post_to_sis").is_some_and(param_to_bool) && grading_type != "not_graded";
    let muted = true;
    let lti_context_id = super::random_uuid_v4()?;
    let time_zone_edited = due_at.map(|_| "UTC");
    let description = ap.get("description").and_then(Param::text);

    let new_id = store::create_assignment(
        pool,
        &store::NewAssignmentRow {
            course_id: course.id,
            root_account_id: Some(course.root_account_id),
            assignment_group_id: group_id,
            title,
            description,
            position,
            points_possible,
            grading_type,
            grading_standard_id: None,
            submission_types: &submission_types_str,
            workflow_state,
            due_at,
            unlock_at,
            lock_at,
            all_day,
            all_day_date,
            only_visible_to_overrides: ap.get("only_visible_to_overrides").is_some_and(param_to_bool),
            omit_from_final_grade,
            hide_in_gradebook,
            post_to_sis,
            peer_reviews,
            automatic_peer_reviews,
            peer_review_count: ap.get("peer_review_count").and_then(param_to_i32).unwrap_or(0),
            peer_reviews_due_at: parse_opt_date("peer_reviews_assign_at")?,
            intra_group_peer_reviews: ap.get("intra_group_peer_reviews").is_some_and(param_to_bool),
            anonymous_peer_reviews: ap.get("anonymous_peer_reviews").is_some_and(param_to_bool),
            group_category_id: None,
            grade_group_students_individually: ap
                .get("grade_group_students_individually")
                .is_some_and(param_to_bool),
            allowed_attempts: effective_allowed_attempts,
            allowed_extensions: allowed_extensions.as_deref(),
            important_dates: ap.get("important_dates").is_some_and(param_to_bool),
            sis_source_id: None,
            integration_id: None,
            integration_data: None,
            lti_context_id: &lti_context_id,
            time_zone_edited,
            muted,
            now,
        },
    )
    .await?;

    if has_students {
        super::enqueue_slm_recompute(
            pool,
            course.id,
            vec![new_id],
            false,
            me,
            "rust:assignments_api#create",
            now,
        )
        .await?;
    }

    let body = serialize_assignment(&call, course.id, new_id, true, peer_review_flag).await?;
    Ok(call.enc.render(StatusCode::CREATED, body))
}

async fn update_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let pool = call.ctx.app.db.default_pool();
    let cmeta = store::course_write_meta(pool, course.id).await?;
    if cmeta.time_zone.as_deref().is_some_and(|tz| tz != "UTC") {
        return Err(Fallback("assignment update non-UTC course time zone"));
    }

    let Some(existing) = store::find_active_assignment_meta(pool, course.id, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();

    if let Some(uid) = me {
        if let Some(u) = canvas_db::users::profile(pool, uid).await? {
            if u.time_zone.as_deref().is_some_and(|tz| tz != "UTC") {
                return Err(Fallback("assignment update non-UTC user time zone"));
            }
        }
    }

    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: me,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let (can_update, can_grade, peer_review_flag) = perm
        .ask(|p| {
            let a_fact = &p.facts.coursework.assignments[&asg_id];
            let upd = p.grants(a_fact, me.map(UserId), "update");
            let grd = p.grants(a_fact, me.map(UserId), "grade");
            let pr = p.feature_enabled(AccountId(course.account_id), "peer_review_allocation_and_grading");
            (upd, grd, pr)
        })
        .await?;

    let Some(Param::Hash(ap)) = call.params.value("assignment") else {
        return Err(Fallback("assignment update missing assignment param"));
    };

    // `needs_grading_permission?` check runs before `authorized_action(..., :update)`.
    let changing_grade_attr = (ap.contains_key("points_possible")
        && ap.get("points_possible").and_then(param_to_f64) != existing.points_possible)
        || (ap.contains_key("grading_type")
            && ap.get("grading_type").and_then(Param::text) != existing.grading_type.as_deref())
        || (ap.contains_key("grading_standard_id")
            && ap.get("grading_standard_id").and_then(Param::text).and_then(|s| s.parse::<i64>().ok())
                != existing.grading_standard_id);
    if changing_grade_attr && store::assignment_has_graded_submissions(pool, asg_id).await? && !can_grade {
        return Ok(unauthorized(&call));
    }
    if !can_update {
        return Ok(unauthorized(&call));
    }

    // Complex existing state or complex incoming params -> fallback to Rails.
    check_complex_assignment_params(ap)?;
    if existing.moderated_grading
        || existing.anonymous_grading
        || existing.has_sub_assignments
        || existing.annotatable_attachment_id.is_some()
        || existing.group_category_id.is_some()
        || existing.peer_reviews
    {
        return Err(Fallback("assignment update complex existing assignment"));
    }
    if store::is_master_course_child_content(pool, "Assignment", asg_id).await? {
        return Err(Fallback("assignment update master course child"));
    }
    if store::assignment_has_submittables_or_tags(pool, asg_id).await? {
        return Err(Fallback("assignment update linked submittable or module tag"));
    }
    if store::course_has_grading_periods(pool, course.id, cmeta.enrollment_term_id).await? {
        return Err(Fallback("assignment update grading periods"));
    }
    if store::any_notifications_exist(pool).await? {
        return Err(Fallback("assignment update broadcast notifications"));
    }
    if !adb::active_plugin_names(pool, &["assignment_freezer"]).await?.is_empty() {
        return Err(Fallback("assignment update assignment_freezer"));
    }

    let has_students = store::course_has_student_enrollments(pool, course.id).await?;
    let has_subs = store::assignment_has_any_submissions(pool, asg_id).await?;

    let new_title: String = if let Some(p) = ap.get("name") {
        let s = p.text().unwrap_or("");
        if s.is_empty() || s.chars().count() > 255 {
            return Err(Fallback("assignment update name validation"));
        }
        s.to_string()
    } else {
        existing.title.clone().unwrap_or_else(|| "Assignment".into())
    };

    let new_description: Option<String> = if ap.contains_key("description") {
        ap.get("description").and_then(Param::text).map(str::to_string)
    } else {
        existing.description.clone()
    };

    let new_points: Option<f64> = if let Some(p) = ap.get("points_possible") {
        if p.text().is_none_or(|s| s.trim().is_empty()) {
            Some(0.0)
        } else {
            let v = param_to_f64(p).ok_or(Fallback("assignment update non-numeric points_possible"))?;
            if v < 0.0 || v > 1_000_000_000.0 || v.is_nan() {
                return Err(Fallback("assignment update points_possible validation"));
            }
            Some(v)
        }
    } else {
        existing.points_possible
    };

    let new_grading_type: String = if let Some(p) = ap.get("grading_type") {
        let gt = p.text().unwrap_or("points");
        if !ALLOWED_GRADING_TYPES.contains(&gt) || matches!(gt, "letter_grade" | "gpa_scale") {
            return Err(Fallback("assignment update grading_type"));
        }
        gt.to_string()
    } else {
        existing.grading_type.clone().unwrap_or_else(|| "points".into())
    };
    if ap.contains_key("grading_standard_id") || ap.contains_key("group_category_id") {
        return Err(Fallback("assignment update grading_standard or group_category"));
    }

    let new_sub_types: String = if let Some(st) = parse_submission_types_param(ap.get("submission_types"))? {
        if !st.iter().all(|s| SIMPLE_SUBMISSION_TYPES.contains(&s.as_str())) {
            return Err(Fallback("assignment update non-simple submission_types"));
        }
        st.join(",")
    } else {
        existing.submission_types.clone().unwrap_or_else(|| "none".into())
    };

    let new_workflow_state: String = if let Some(p) = ap.get("published") {
        if param_to_bool(p) {
            "published".into()
        } else {
            // Unpublishing fails if student submissions exist.
            if has_subs {
                return Err(Fallback("assignment update unpublish with submissions"));
            }
            "unpublished".into()
        }
    } else {
        existing.workflow_state.clone()
    };

    let parse_opt_date_update = |key: &str, cur: Option<chrono::NaiveDateTime>| -> Result<Option<chrono::NaiveDateTime>, Fallback> {
        if !ap.contains_key(key) {
            return Ok(cur);
        }
        match ap.get(key) {
            None | Some(Param::Null) => Ok(None),
            Some(p) => match p.text() {
                None | Some("") => Ok(None),
                Some(s) => parse_iso8601_utc(s).map(Some).ok_or(Fallback("assignment update invalid date")),
            },
        }
    };
    let raw_due = parse_opt_date_update("due_at", existing.due_at)?;
    let new_due = if raw_due != existing.due_at { raw_due.map(fancy_midnight) } else { existing.due_at };
    let new_unlock = parse_opt_date_update("unlock_at", existing.unlock_at)?;
    let raw_lock = parse_opt_date_update("lock_at", existing.lock_at)?;
    let new_lock = if raw_lock != existing.lock_at { raw_lock.map(fancy_midnight) } else { existing.lock_at };

    if let (Some(u), Some(d)) = (new_unlock, new_due) {
        if u > d {
            return Err(Fallback("assignment update date ordering validation"));
        }
    }
    if let (Some(d), Some(l)) = (new_due, new_lock) {
        if d > l {
            return Err(Fallback("assignment update date ordering validation"));
        }
    }
    if let (Some(u), Some(l)) = (new_unlock, new_lock) {
        if u > l {
            return Err(Fallback("assignment update date ordering validation"));
        }
    }

    // Check if assignment has active overrides when dates change.
    let existing_ovs = store::all_active_overrides_for_assignment(pool, asg_id).await?;
    if !existing_ovs.is_empty() && (new_due != existing.due_at || new_unlock != existing.unlock_at || new_lock != existing.lock_at) {
        return Err(Fallback("assignment update dates with overrides"));
    }

    let mut new_only_visible = if let Some(p) = ap.get("only_visible_to_overrides") {
        param_to_bool(p)
    } else {
        existing.only_visible_to_overrides
    };
    if ap.get("due_at").and_then(Param::text).is_some_and(|s| !s.is_empty()) && existing.only_visible_to_overrides {
        let dates_unchanged = new_due == existing.due_at;
        let param_ov = ap.get("only_visible_to_overrides").is_some_and(param_to_bool);
        let vis_unchanged = param_ov == existing.only_visible_to_overrides;
        if !vis_unchanged || (!dates_unchanged && !param_ov) {
            new_only_visible = false;
        }
    }

    let new_group_id = if let Some(ag_p) = ap.get("assignment_group_id") {
        let s = ag_p.text().unwrap_or("");
        if s.is_empty() {
            existing.assignment_group_id
        } else {
            let gid = s.parse::<i64>().unwrap_or(0);
            if gid <= 0 {
                return Err(Fallback("assignment update invalid assignment_group_id"));
            }
            store::find_active_assignment_group(pool, course.id, gid)
                .await?
                .map(|g| g.id)
                .or(existing.assignment_group_id)
        }
    } else {
        existing.assignment_group_id
    };

    // Lifecycle check: if graded submissions exist in the course and a lifecycle-relevant
    // field changed, fall back for synchronous score/grade recalculation; otherwise update
    // and enqueue SubmissionLifecycleManager + Course#recompute_student_scores Ruby jobs.
    let lifecycle_changed = new_due != existing.due_at
        || new_unlock != existing.unlock_at
        || new_lock != existing.lock_at
        || new_only_visible != existing.only_visible_to_overrides
        || new_workflow_state != existing.workflow_state
        || new_points != existing.points_possible
        || new_grading_type != existing.grading_type.as_deref().unwrap_or("points")
        || new_sub_types != existing.submission_types.as_deref().unwrap_or("none")
        || new_group_id != existing.assignment_group_id
        || ap.contains_key("omit_from_final_grade")
        || ap.contains_key("hide_in_gradebook");
    let needs_slm = lifecycle_changed && (has_students || has_subs);
    if needs_slm && store::course_has_graded_submissions(pool, course.id).await? {
        return Err(Fallback("assignment update graded submissions score recomputation"));
    }

    let new_peer_reviews = ap.get("peer_reviews").map(param_to_bool).unwrap_or(existing.peer_reviews);
    if new_peer_reviews {
        return Err(Fallback("assignment update enabling peer_reviews"));
    }

    let new_omit = ap.get("omit_from_final_grade").map(param_to_bool).unwrap_or(existing.omit_from_final_grade);
    let new_hide = ap.get("hide_in_gradebook").map(param_to_bool).unwrap_or(existing.hide_in_gradebook);
    if new_hide && (!new_omit || new_points.is_some_and(|p| p > 0.0)) {
        return Err(Fallback("assignment update hide_in_gradebook validation"));
    }

    let new_position = ap.get("position").and_then(param_to_i32).or(existing.position);
    let new_post_to_sis = ap.get("post_to_sis").map(param_to_bool).unwrap_or(existing.post_to_sis)
        && new_grading_type != "not_graded";
    let new_important_dates = ap.get("important_dates").map(param_to_bool).unwrap_or(existing.important_dates);

    let new_allowed_attempts = if let Some(p) = ap.get("allowed_attempts") {
        match p {
            Param::Null => None,
            _ => {
                let v = param_to_i32(p).ok_or(Fallback("assignment update non-int allowed_attempts"))?;
                if v == -1 && existing.allowed_attempts.is_none() {
                    None
                } else if v == -1 {
                    Some(-1)
                } else if v <= 0 {
                    return Err(Fallback("assignment update allowed_attempts validation"));
                } else {
                    Some(v)
                }
            }
        }
    } else {
        existing.allowed_attempts
    };
    let effective_allowed_attempts = if matches!(new_sub_types.as_str(), "none" | "on_paper") {
        None
    } else {
        new_allowed_attempts
    };

    let new_allowed_extensions: Option<String> = if ap.contains_key("allowed_extensions") {
        match ap.get("allowed_extensions") {
            None | Some(Param::Null) => None,
            Some(Param::List(items)) => {
                let mut exts = Vec::with_capacity(items.len());
                for item in items {
                    let s = item.text().ok_or(Fallback("assignment update non-string extension"))?;
                    exts.push(s.trim_start_matches('.').to_string());
                }
                let joined = exts.join(",");
                if joined.len() > 255 {
                    return Err(Fallback("assignment update allowed_extensions length"));
                }
                Some(joined)
            }
            _ => return Err(Fallback("assignment update non-list allowed_extensions")),
        }
    } else {
        existing.allowed_extensions.clone()
    };

    let (all_day, all_day_date) = all_day_interpretation(
        new_due,
        existing.due_at,
        existing.all_day,
        existing.all_day_date,
    );
    let time_zone_edited = if ap.get("due_at").and_then(Param::text).is_some_and(|s| !s.is_empty()) {
        Some("UTC")
    } else {
        None
    };

    store::update_assignment(
        pool,
        &store::UpdateAssignmentRow {
            id: asg_id,
            old_assignment_group_id: existing.assignment_group_id,
            assignment_group_id: new_group_id,
            title: &new_title,
            description: new_description.as_deref(),
            position: new_position,
            points_possible: new_points,
            grading_type: &new_grading_type,
            grading_standard_id: existing.grading_standard_id,
            submission_types: &new_sub_types,
            workflow_state: &new_workflow_state,
            due_at: new_due,
            unlock_at: new_unlock,
            lock_at: new_lock,
            all_day,
            all_day_date,
            only_visible_to_overrides: new_only_visible,
            omit_from_final_grade: new_omit,
            hide_in_gradebook: new_hide,
            post_to_sis: new_post_to_sis,
            peer_reviews: false,
            automatic_peer_reviews: existing.automatic_peer_reviews,
            peer_review_count: existing.peer_review_count,
            peer_reviews_due_at: existing.peer_reviews_due_at,
            intra_group_peer_reviews: existing.intra_group_peer_reviews,
            anonymous_peer_reviews: existing.anonymous_peer_reviews,
            group_category_id: existing.group_category_id,
            grade_group_students_individually: existing.grade_group_students_individually,
            allowed_attempts: effective_allowed_attempts,
            allowed_extensions: new_allowed_extensions.as_deref(),
            important_dates: new_important_dates,
            sis_source_id: existing.sis_source_id.as_deref(),
            integration_id: existing.integration_id.as_deref(),
            integration_data: existing.integration_data.as_deref(),
            time_zone_edited,
            now,
        },
    )
    .await?;

    if needs_slm {
        let grade_affecting = new_points != existing.points_possible
            || new_grading_type != existing.grading_type.as_deref().unwrap_or("points")
            || new_group_id != existing.assignment_group_id
            || new_workflow_state != existing.workflow_state
            || new_omit != existing.omit_from_final_grade;
        super::enqueue_slm_recompute(
            pool,
            course.id,
            vec![asg_id],
            grade_affecting,
            me,
            "rust:assignments_api#update",
            now,
        )
        .await?;
        if grade_affecting && has_students {
            super::enqueue_course_score_recompute(pool, course.id, now).await?;
        }
    }

    let override_dates = ap.get("override_dates").map(param_to_bool).unwrap_or(true);
    let body = serialize_assignment(&call, course.id, asg_id, override_dates, peer_review_flag).await?;
    Ok(call.json(body))
}

pub(super) async fn destroy_action_inner(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    destroy_action(call, raw_course, raw_asg, lang).await
}

async fn destroy_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = store::find_active_assignment_meta(pool, course.id, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();

    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: me,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let can_delete = perm
        .ask(|p| p.grants(&p.facts.coursework.assignments[&asg_id], me.map(UserId), "delete"))
        .await?;
    if !can_delete {
        return Ok(unauthorized(&call));
    }

    if store::is_master_course_child_content(pool, "Assignment", asg_id).await? {
        return Err(Fallback("assignment destroy master course child"));
    }
    if store::assignment_has_any_submissions(pool, asg_id).await?
        || store::assignment_has_submittables_or_tags(pool, asg_id).await?
    {
        return Err(Fallback("assignment destroy cascading submissions or linked items"));
    }
    let has_students = store::course_has_student_enrollments(pool, course.id).await?;

    store::soft_delete_assignment(pool, asg_id, existing.assignment_group_id, now).await?;
    if has_students {
        super::enqueue_course_score_recompute(pool, course.id, now).await?;
    }
    let body = serialize_assignment(&call, course.id, asg_id, true, false).await?;
    Ok(call.json(body))
}

const ALLOWED_ATTEMPT_SUB_TYPES: &[&str] = &["online_upload", "online_url", "online_text_entry"];

async fn create_extensions_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = store::find_active_assignment_meta(pool, course.id, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();

    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: me,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let can_create = perm
        .ask(|p| p.grants(&p.facts.coursework.assignments[&asg_id], me.map(UserId), "create"))
        .await?;
    if !can_create {
        return Ok(unauthorized(&call));
    }

    let Some(Param::List(items)) = call.params.value("assignment_extensions") else {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "status": "bad_request", "message": "missing required key :assignment_extensions" }),
        ));
    };

    let mut ext_map: HashMap<i64, &Param> = HashMap::new();
    let mut user_ids: Vec<i64> = Vec::new();
    for item in items {
        let Param::Hash(h) = item else {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "errors": [{ "message": ":assignment_extensions must be in this format: { user_id: 1, extra_attempts: 2 }" }] }),
            ));
        };
        if !h.contains_key("user_id") || !h.contains_key("extra_attempts") {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "errors": [{ "message": ":assignment_extensions must be in this format: { user_id: 1, extra_attempts: 2 }" }] }),
            ));
        }
        let Some(uid) = h.get("user_id").and_then(Param::text).and_then(|s| s.parse::<i64>().ok()) else {
            continue;
        };
        if !ext_map.contains_key(&uid) {
            user_ids.push(uid);
        }
        ext_map.insert(uid, &h["extra_attempts"]);
    }

    let subs = store::submissions_for_extensions(pool, course.id, asg_id, &user_ids).await?;
    let allows_extra = existing
        .submission_types
        .as_deref()
        .unwrap_or("")
        .split(',')
        .any(|t| ALLOWED_ATTEMPT_SUB_TYPES.contains(&t));

    let mut updates: Vec<(i64, Option<i32>)> = Vec::with_capacity(subs.len());
    let mut out_items: Vec<Value> = Vec::with_capacity(subs.len());
    let mut errors: Vec<Value> = Vec::new();

    for sub in &subs {
        let raw_val = ext_map[&sub.user_id];
        let mut sub_errs: Vec<String> = Vec::new();
        let parsed: Option<i32> = match raw_val {
            Param::Null => None,
            p => match p.text() {
                None | Some("") => None,
                Some(s) => match s.trim().parse::<i32>() {
                    Ok(n) => {
                        if n < 0 {
                            sub_errs.push("Extra attempts must be greater than or equal to 0".into());
                        }
                        Some(n)
                    }
                    Err(_) => {
                        sub_errs.push("Extra attempts is not a number".into());
                        None
                    }
                },
            },
        };
        if parsed != sub.extra_attempts && !allows_extra {
            sub_errs.push(
                "Extra attempts can only be set on submissions for an assignment with a type of online_upload, online_url, or online_text_entry".into(),
            );
        }
        if !sub_errs.is_empty() {
            errors.push(json!({ "user_id": sub.user_id, "errors": sub_errs }));
        } else {
            updates.push((sub.id, parsed));
            out_items.push(json!({ "user_id": sub.user_id, "extra_attempts": parsed }));
        }
    }

    if !errors.is_empty() {
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "errors": errors })));
    }

    store::update_submissions_extra_attempts(pool, &updates, now).await?;
    Ok(call.json(json!({ "assignment_extensions": out_items })))
}
