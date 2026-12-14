//! Remaining `courses` API actions:
//! - `courses#user`, `#students`, `#recent_students`, `#student_view_student`, `#content_share_users`
//! - `courses#ping`, `#permissions`, `#link_validation`, `#start_link_validation`
//! - `courses#activity_stream`, `#todo_items`, `#effective_due_dates`
//! - `courses#user_progress`, `#bulk_user_progress`
//! - `courses#preview_html`, `#restore_version`
//! - `course_tag_conversion#{conversion_job_status,convert_tag_overrides_to_adhoc_overrides}`
//! - `syllabus_api#{accessibility_scan,accessibility_queue_scan}`

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use super::a11y_rules;
use canvas_core::yaml::{self, RubyValue, Value as YamlVal};
use canvas_db::courses_rows::{self as cdb, ProgressRow, SyllabusA11yIssueRow, SyllabusA11yScanRow};
use canvas_db::feature_flags::ContextRef;
use canvas_db::serializer_rows::{self as sdb, Roster, RosterQuery, Visibility};
use canvas_jobs::progress;
use canvas_jobs::queue::{Strand, priority};
use canvas_jobs::ruby::{
    self as ruby_jobs, PerformableMethod, RubyJob, RubyOptions, Target, progress_job_options,
    progress_process_job, shard_id_from_default,
};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::user::UserArgs;
use canvas_serializers::{Need, Rows, Unported};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
use crate::routes::courses::settings::{
    english_context_full, flag_enabled, resolve_inherited_bool, yaml_to_json,
};
use crate::routes::courses::{
    Outcome, Perm, accept_language, english, find_course_full, require_user, ruby_array,
    strip_json, unauthorized, view,
};

const GRANULAR_MANAGE_COURSE_CONTENT: &[&str] = &[
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
];

const GRANULAR_MANAGE_TAGS: &[&str] = &[
    "manage_tags_add",
    "manage_tags_delete",
    "manage_tags_manage",
];

const MAX_A11Y_HTML_SIZE: usize = 128_000;

// ============================================================================
// Route handlers
// ============================================================================

pub async fn ping(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| ping_action(call, course_id, lang)).await
}

pub async fn permissions(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| permissions_action(call, course_id, lang)).await
}

pub async fn link_validation(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| link_validation_action(call, course_id, lang)).await
}

pub async fn start_link_validation(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        start_link_validation_action(call, course_id, lang)
    })
    .await
}

pub async fn single_user(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| single_user_action(call, course_id, id, lang)).await
}

pub async fn students(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let is_api = req.uri().path().starts_with("/api/");
    api::serve(app, req, move |call| students_action(call, course_id, is_api, lang)).await
}

pub async fn recent_students(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| recent_students_action(call, course_id, lang)).await
}

pub async fn student_view_student(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        student_view_student_action(call, course_id, lang)
    })
    .await
}

pub async fn content_share_users(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        content_share_users_action(call, course_id, lang)
    })
    .await
}

pub async fn activity_stream(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| activity_stream_action(call, course_id, lang)).await
}

pub async fn todo_items(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    // `accepts_jsonapi?`, which `quiz_json` reads
    let jsonapi = req
        .headers()
        .get(axum::http::header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("application/vnd.api+json"));
    api::serve(app, req, move |call| todo_items_action(call, course_id, lang, jsonapi)).await
}

pub async fn effective_due_dates(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        effective_due_dates_action(call, course_id, lang)
    })
    .await
}

pub async fn user_progress(
    State(app): State<AppState>,
    Path((course_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        user_progress_action(call, course_id, user_id, lang)
    })
    .await
}

pub async fn bulk_user_progress(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        bulk_user_progress_action(call, course_id, lang)
    })
    .await
}

pub async fn preview_html(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| preview_html_action(call, course_id, lang)).await
}

pub async fn restore_version(
    State(app): State<AppState>,
    Path((course_id, version_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        restore_version_action(call, course_id, version_id, lang)
    })
    .await
}

pub async fn conversion_job_status(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        conversion_job_status_action(call, course_id, lang)
    })
    .await
}

pub async fn convert_tag_overrides(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        convert_tag_overrides_action(call, course_id, lang)
    })
    .await
}

pub async fn syllabus_accessibility_scan(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        syllabus_a11y_scan_action(call, course_id, false, lang)
    })
    .await
}

pub async fn syllabus_accessibility_queue_scan(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        syllabus_a11y_scan_action(call, course_id, true, lang)
    })
    .await
}

// ============================================================================
// Implementations
// ============================================================================

async fn ping_action(call: Call, raw: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let _course = match find_course_full(&call, &raw, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    // `update_enrollment_last_activity_at` runs in the shared `activity` layer
    Ok(call.json(json!({ "success": true })))
}

const ALL_COURSE_RIGHTS: &[&str] = &[
    "read", "read_outcomes", "read_syllabus", "read_files", "site_admin_self_token_create",
    "become_user", "import_sis", "create_access_tokens", "delete_access_tokens",
    "view_user_generated_access_tokens", "manage_account_memberships", "manage_account_settings",
    "manage_alerts", "manage_catalog", "manage_courses_admin", "manage_courses_add",
    "manage_courses_publish", "manage_courses_conclude", "manage_courses_reset",
    "manage_courses_delete", "undelete_courses", "view_archived_courses", "manage_data_services",
    "manage_course_visibility", "manage_developer_keys", "modify_site_admin_developer_keys",
    "moderate_user_content", "view_feature_flags", "manage_feature_flags",
    "manage_frozen_assignments", "manage_global_outcomes", "manage_jobs",
    "manage_lti_registrations", "manage_release_notes", "manage_master_courses",
    "manage_nav_menu_links", "manage_role_overrides", "manage_storage_quotas", "manage_sis",
    "manage_site_settings", "manage_rate_limiting", "manage_internal_settings",
    "manage_user_logins", "manage_dsr_requests", "manage_user_observers", "read_course_content",
    "read_course_list", "read_messages", "reset_any_mfa", "view_course_changes",
    "view_error_reports", "view_grade_changes", "view_jobs", "view_notifications",
    "view_statistics", "create_collaborations", "create_conferences", "create_forum",
    "generate_observer_pairing_code", "import_outcomes", "manage_lti_add", "manage_lti_edit",
    "manage_lti_delete", "allow_course_admin_actions", "add_teacher_to_course",
    "remove_teacher_from_course", "add_ta_to_course", "remove_ta_from_course",
    "add_observer_to_course", "remove_observer_from_course", "add_designer_to_course",
    "remove_designer_from_course", "manage_assignments_add", "manage_assignments_edit",
    "manage_assignments_delete", "manage_account_calendar_visibility",
    "manage_account_calendar_events", "manage_calendar", "manage_course_content_add",
    "manage_course_content_edit", "manage_course_content_delete", "add_course_template",
    "edit_course_template", "delete_course_template", "manage_account_banks",
    "share_banks_with_subaccounts", "manage_files_add", "manage_files_edit",
    "manage_files_delete", "manage_grades", "manage_groups_add", "manage_groups_manage",
    "manage_groups_delete", "manage_tags_add", "manage_tags_manage", "manage_tags_delete",
    "manage_interaction_alerts", "manage_outcomes", "manage_proficiency_calculations",
    "manage_proficiency_scales", "manage_sections_add", "manage_sections_edit",
    "manage_sections_delete", "manage_students", "add_student_to_course",
    "remove_student_from_course", "temporary_enrollments_add", "temporary_enrollments_edit",
    "temporary_enrollments_delete", "manage_rubrics", "manage_wiki_create", "manage_wiki_update",
    "manage_wiki_delete", "moderate_forum", "new_quizzes_view_ip_address", "post_to_forum",
    "proxy_assignment_submission", "read_announcements", "read_email_addresses", "read_forum",
    "read_question_banks", "read_reports", "read_roster", "read_sis", "select_final_grade",
    "send_messages", "send_messages_all", "view_audit_trail", "view_all_grades",
    "view_group_pages", "view_quiz_answer_audits", "view_user_logins", "view_admin_analytics",
    "view_analytics_hub", "view_ask_questions_pinboards", "view_ask_questions_analytics",
    "manage_ask_questions_analytics_context", "view_students_in_need",
    "view_students_in_need_in_course", "view_course_readiness",
    "view_title_iv_financial_aid_report", "view_rsi_report", "view_accessibility_insights",
    "manage_impact", "manage_institutional_tags_view", "manage_institutional_tags_create",
    "manage_institutional_tags_edit", "access_oak", "access_oak_teacher",
    "block_editor_template_editor", "block_editor_global_template_editor",
    "new_quizzes_multiple_session_detection", "manage_users_in_bulk", "manage_rules_view",
    "manage_rules_add", "manage_rules_edit", "manage_rules_delete", "manage_course_details",
    "manage_course_navigation", "manage_course_feature_options", "edit_discussion_anonymity",
    "edit_discussion_options", "edit_discussion_views", "apply_default_discussion_options",
    "read_as_member", "participate_as_student", "read_grades", "reset_what_if_grades",
    "read_as_admin", "manage", "update", "view_unpublished_items", "read_rubrics",
    "use_student_view", "set_grading_scheme", "manage_grading_schemes", "reset_content",
    "delete", "read_prior_roster", "direct_share", "edit_course_availability", "update_nav",
    "update_course_details",
];

async fn permissions_action(call: Call, raw: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let course = match find_course_full(&call, &raw, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_read = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "read"))
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }
    let requested = ruby_array(&call.params, "permissions").unwrap_or_default();
    let out: Map<String, Value> = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let mut m = Map::new();
            if requested.is_empty() {
                for &r in ALL_COURSE_RIGHTS {
                    m.insert(r.to_string(), json!(p.grants(c, me.map(UserId), r)));
                }
            } else {
                for r in &requested {
                    let granted = if ALL_COURSE_RIGHTS.contains(&r.as_str())
                        || canvas_policy::registry::get(r).is_some()
                    {
                        p.grants(c, me.map(UserId), r)
                    } else {
                        false
                    };
                    m.insert(r.clone(), json!(granted));
                }
            }
            m
        })
        .await?;
    Ok(call.json(Value::Object(out)))
}

async fn link_validation_action(call: Call, raw: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            GRANULAR_MANAGE_COURSE_CONTENT
                .iter()
                .any(|r| p.grants(c, me.map(UserId), r))
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    match cdb::latest_course_progress(pool, course.id, "link_validation").await? {
        Some(prog) => Ok(call.json(progress_to_json(&prog, &call.origin)?)),
        None => Ok(call.json(json!({}))),
    }
}

async fn start_link_validation_action(call: Call, raw: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            GRANULAR_MANAGE_COURSE_CONTENT
                .iter()
                .any(|r| p.grants(c, me.map(UserId), r))
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = shard_id_from_default(default_shard);

    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    let mut prog = match progress::last(&mut conn, "link_validation", "Course", course.id)
        .await
        .map_err(Fallback::after_write)?
    {
        Some(p) if p.pending() => return Ok(call.json(json!({ "success": true }))),
        Some(mut p) => {
            cdb::reset_progress_queued(&mut conn, p.id, now)
                .await
                .map_err(Fallback::after_write)?;
            p.results = None;
            p.workflow_state = "queued".into();
            p.completion = Some(0.0);
            p
        }
        None => {
            let mut p = progress::create(&mut conn, "link_validation", "Course", course.id, None, now)
                .await
                .map_err(Fallback::after_write)?;
            cdb::set_progress_completion(&mut conn, p.id, 0.0)
                .await
                .map_err(Fallback::after_write)?;
            p.completion = Some(0.0);
            p
        }
    };

    progress_process_job(
        &mut conn,
        &prog,
        Target::Class("CourseLinkValidator".into()),
        "process",
        vec![],
        vec![],
        progress_job_options(shard_id),
        false,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    let _ = &mut prog;
    Ok(call.json(json!({ "success": true })))
}

async fn single_user_action(
    call: Call,
    raw_course: String,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let (read_roster, admin) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let can = |r: &str| p.grants(c, me.map(UserId), r);
            let rr = can("read_roster");
            let adm = [
                "read_as_admin",
                "view_all_grades",
                "manage_grades",
                "manage_students",
                "allow_course_admin_actions",
            ]
            .iter()
            .any(|r| can(r));
            (rr, adm)
        })
        .await?;
    if !read_roster {
        return Ok(unauthorized(&call));
    }
    // `authorized_action(:read_roster)` runs before the user lookup
    let clean_uid = strip_json(&raw_id);
    // `api_find_all`: `self`, a `sis_user_id:` in the domain root account, or an id
    let target_uid = if clean_uid == "self" {
        match call.ctx.login.as_ref() {
            Some(l) => l.user.id,
            None => return Ok(unauthorized(&call)),
        }
    } else if let Some(sis) = clean_uid.strip_prefix("sis_user_id:") {
        let pool = call.ctx.app.db.default_pool();
        match cdb::user_ids_by_sis_user_id(pool, call.ctx.domain_root_account.id, sis).await?.as_slice() {
            // the unique `(sis_user_id, account_id)` index allows one user
            [id, ..] => *id,
            [] => return Ok(call.error(ApiError::NotFound)),
        }
    } else {
        let pool = call.ctx.app.db.default_pool();
        let me = call.ctx.login.as_ref().map(|l| l.user.id);
        match crate::api::find::user_id(pool, call.ctx.domain_root_account.id, me, clean_uid).await? {
            Some(id) => id,
            None => return Ok(call.error(ApiError::NotFound)),
        }
    };


    let includes = ruby_array(&call.params, "include").unwrap_or_default();
    let include_inactive = includes.iter().any(|i| i == "inactive_enrollments");
    let pool = call.ctx.app.db.default_pool();

    let mut vis = match me {
        Some(m) => sdb::visibilities(pool, course.id, m).await?,
        None => vec![],
    };
    vis.retain(|(_, _, _, _, temporary, state)| !temporary || state.as_deref() == Some("active"));
    let limited_to_sections = !vis.is_empty() && vis.iter().all(|v| v.1);
    let sections: Vec<i64> = vis.iter().map(|v| v.0).collect();
    let visibility = if limited_to_sections {
        if admin {
            Visibility::Sections(sections)
        } else {
            Visibility::SectionsLimited(sections)
        }
    } else if admin {
        Visibility::Full
    } else {
        Visibility::Limited
    };
    let roster = if include_inactive && matches!(visibility, Visibility::Full | Visibility::Sections(_))
    {
        Roster::AllCurrent
    } else {
        Roster::Current
    };

    let matched = sdb::roster_page(
        pool,
        &RosterQuery {
            course_id: course.id,
            roster,
            visibility: &visibility,
            states: None,
            types: None,
            user_ids: Some(&[target_uid]),
            limit: 1,
            offset: 0,
        },
    )
    .await?;
    if matched.is_empty() {
        return Ok(call.error(ApiError::NotFound));
    }

    let include_enrollments = includes.iter().any(|i| i == "enrollments");
    let enroll_ids = if include_enrollments {
        Some(cdb::user_not_ended_course_enrollments(pool, course.id, target_uid).await?)
    } else {
        None
    };

    let need = Need {
        course: Some(course.id),
        users: vec![target_uid],
        enrollments: enroll_ids.clone().unwrap_or_default(),
        observed: includes.iter().any(|i| i == "observed_users"),
        current_period_scores: includes.iter().any(|i| i == "current_grading_period_scores"),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    let mut perm = Perm::load(
        &call,
        &rows.policy_scope(me, call.ctx.domain_root_account.id),
    )
    .await?;
    let obj = perm
        .ask(|p| {
            let v = view(&call, p, &rows);
            v.user_json(&UserArgs {
                user: target_uid,
                includes: &includes,
                course: Some(course.id),
                enrollments: enroll_ids.as_deref(),
                excludes: &[],
            })
        })
        .await??;
    Ok(call.json(Value::Object(obj)))
}

async fn students_action(call: Call, raw_course: String, is_api: bool, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let (read_roster, admin) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let can = |r: &str| p.grants(c, me.map(UserId), r);
            let adm = [
                "read_as_admin",
                "view_all_grades",
                "manage_grades",
                "manage_students",
                "allow_course_admin_actions",
            ]
            .iter()
            .any(|r| can(r));
            (can("read_roster"), adm)
        })
        .await?;
    if !read_roster {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let mut vis = match me {
        Some(m) => sdb::visibilities(pool, course.id, m).await?,
        None => vec![],
    };
    vis.retain(|(_, _, _, _, temporary, state)| !temporary || state.as_deref() == Some("active"));
    let limited_to_sections = !vis.is_empty() && vis.iter().all(|v| v.1);
    let sections: Vec<i64> = vis.iter().map(|v| v.0).collect();
    let visibility = if limited_to_sections {
        if admin {
            Visibility::Sections(sections)
        } else {
            Visibility::SectionsLimited(sections)
        }
    } else if admin {
        Visibility::Full
    } else {
        Visibility::Limited
    };

    let types = vec![
        "StudentEnrollment".to_string(),
        "StudentViewEnrollment".to_string(),
    ];
    let states = vec!["active".to_string()];
    let ids = sdb::roster_page(
        pool,
        &RosterQuery {
            course_id: course.id,
            roster: Roster::All,
            visibility: &visibility,
            states: Some(&states),
            types: Some(&types),
            user_ids: None,
            limit: 10_000,
            offset: 0,
        },
    )
    .await?;

    let need = Need {
        course: Some(course.id),
        users: ids.clone(),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    let mut perm = Perm::load(
        &call,
        &rows.policy_scope(me, call.ctx.domain_root_account.id),
    )
    .await?;
    let body = perm
        .ask(|p| {
            let v = view(&call, p, &rows);
            ids.iter()
                .map(|&uid| {
                    v.user_json(&UserArgs {
                        user: uid,
                        includes: &[],
                        course: Some(course.id),
                        enrollments: None,
                        excludes: &[],
                    })
                    .map(Value::Object)
                })
                .collect::<Result<Vec<_>, Unported>>()
        })
        .await??;
    let mut res = call.json(Value::Array(body));
    if !is_api {
        res.headers_mut().insert(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        );
        res.headers_mut().insert(
            axum::http::header::PRAGMA,
            axum::http::HeaderValue::from_static("no-cache"),
        );
    }
    Ok(res)
}

async fn recent_students_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                me.map(UserId),
                "read_reports",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    // `Folio::InvalidPage` for a page below 1 is the API's 404
    let Some(probe_page) = Page::from_params(&call.params, 0) else {
        return Ok(call.error(ApiError::Status(axum::http::StatusCode::NOT_FOUND)));
    };
    // a page past any row reads none (Ruby's offset is a Bignum)
    let offset = i64::try_from((probe_page.current - 1) * i128::from(probe_page.per_page)).unwrap_or(i64::MAX);
    let (items, total) = cdb::recent_students_page(
        pool,
        course.id,
        course.root_account_id,
        probe_page.per_page,
        offset,
    )
    .await?;
    let page = Page { total: total as i64, ..probe_page };
    let link = page.link_header(
        &format!("{}/api/v1/courses/{}/recent_students", call.origin, course.id),
        &call.params,
    );

    let uids: Vec<i64> = items.iter().map(|(id, _)| *id).collect();
    let need = Need {
        course: Some(course.id),
        users: uids.clone(),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    let mut perm = Perm::load(
        &call,
        &rows.policy_scope(me, call.ctx.domain_root_account.id),
    )
    .await?;
    let body = perm
        .ask(|p| {
            let v = view(&call, p, &rows);
            items
                .iter()
                .map(|&(uid, last_login)| {
                    let mut obj = v.user_json(&UserArgs {
                        user: uid,
                        includes: &[],
                        course: Some(course.id),
                        enrollments: None,
                        excludes: &[],
                    })?;
                    obj.insert(
                        "last_login".into(),
                        match last_login {
                            Some(dt) => json!(iso8601(dt)),
                            None => Value::Null,
                        },
                    );
                    Ok(Value::Object(obj))
                })
                .collect::<Result<Vec<_>, Unported>>()
        })
        .await??;
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

async fn student_view_student_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                me.map(UserId),
                "use_student_view",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let test_uid = super::extra_actions::ensure_test_student(&call, &course).await?;
    let need = Need {
        course: Some(course.id),
        users: vec![test_uid],
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    let mut perm = Perm::load(
        &call,
        &rows.policy_scope(me, call.ctx.domain_root_account.id),
    )
    .await?;
    let obj = perm
        .ask(|p| {
            let v = view(&call, p, &rows);
            v.user_json(&UserArgs {
                user: test_uid,
                includes: &[],
                course: Some(course.id),
                enrollments: None,
                excludes: &[],
            })
        })
        .await??;
    Ok(call.json(Value::Object(obj)))
}

async fn content_share_users_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    let Some(term) = call.params.get("search_term") else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "status": "bad_request", "message": "Search term required" }),
        )));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                me.map(UserId),
                "read_as_admin",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let escaped = term.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    let pattern = format!("%{escaped}%");
    let pool = call.ctx.app.db.default_pool();
    // `Folio::InvalidPage` for a page below 1 is the API's 404
    let Some(probe) = Page::from_params(&call.params, 0) else {
        return Ok(call.error(ApiError::Status(axum::http::StatusCode::NOT_FOUND)));
    };
    // a page past any row reads none (Ruby's offset is a Bignum)
    let offset = i64::try_from((probe.current - 1) * i128::from(probe.per_page)).unwrap_or(i64::MAX);
    let (ids, total) = cdb::content_share_users_page(
        pool,
        course.root_account_id,
        &pattern,
        probe.per_page,
        offset,
    )
    .await?;

    let page = Page { total: total as i64, ..probe };
    let link = page.link_header(
        &format!("{}/api/v1/courses/{}/content_share_users", call.origin, course.id),
        &call.params,
    );

    let need = Need {
        course: Some(course.id),
        users: ids.clone(),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    let mut perm = Perm::load(
        &call,
        &rows.policy_scope(me, call.ctx.domain_root_account.id),
    )
    .await?;
    let includes = vec!["avatar_url".to_string(), "email".to_string()];
    let excludes = vec!["pseudonym".to_string()];
    let body = perm
        .ask(|p| {
            let v = view(&call, p, &rows);
            ids.iter()
                .map(|&uid| {
                    v.user_json(&UserArgs {
                        user: uid,
                        includes: &includes,
                        course: Some(course.id),
                        enrollments: None,
                        excludes: &excludes,
                    })
                    .map(Value::Object)
                })
                .collect::<Result<Vec<_>, Unported>>()
        })
        .await??;
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

async fn activity_stream_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), "read"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let base = format!("{}/api/v1/courses/{}/activity_stream", call.origin, course.id);
    crate::routes::dashboard::activity::render_activity_stream(
        &call,
        me,
        Some(("Course", course.id)),
        &base,
    )
    .await
}

async fn todo_items_action(call: Call, raw_course: String, lang: Option<String>, jsonapi: bool) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), "read"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let base = format!("{}/api/v1/courses/{}/todo", call.origin, course.id);
    crate::routes::dashboard::activity::render_todo_items_jsonapi(&call, me, Some(course.id), &base, false, jsonapi)
        .await
}

async fn effective_due_dates_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                Some(UserId(me)),
                "read_as_admin",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    // Validate `assignment_ids[]`: Rails `params.permit(assignment_ids: [])`
    // silently drops non-array scalar `assignment_ids` (returning all assignments).
    let mut saw_assignment_ids = false;
    let assignment_ids: Option<Vec<i64>> = match call.params.value("assignment_ids") {
        Some(Param::List(items)) => {
            let mut parsed = Vec::with_capacity(items.len());
            for item in items {
                let s = match item {
                    Param::Str(s) => s.as_str(),
                    _ => "",
                };
                if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
                    return Ok(call.error(ApiError::Json(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        json!({ "errors": "assignment_ids param is invalid" }),
                    )));
                }
                saw_assignment_ids = true;
                if let Ok(id) = s.parse::<i64>() {
                    parsed.push(id);
                }
            }
            if parsed.is_empty() {
                None
            } else {
                Some(parsed)
            }
        }
        _ => None,
    };
    if saw_assignment_ids && assignment_ids.is_none() {
        return Ok(call.json(json!({})));
    }

    let pool = call.ctx.app.db.default_pool();
    if cdb::course_has_grading_periods(pool, course.id, course.enrollment_term_id).await? {
        return Err(Fallback("effective_due_dates with grading periods"));
    }
    let has_overrides = cdb::course_has_assignment_overrides(pool, course.id).await?;
    let assignments =
        cdb::course_published_assignments_due(pool, course.id, assignment_ids.as_deref()).await?;
    if assignments.iter().any(|a| a.submission_types.as_deref() == Some("not_graded")) {
        return Err(Fallback("effective_due_dates special assignment"));
    }
    if has_overrides || assignments.iter().any(|a| a.only_visible_to_overrides) {
        // `EffectiveDueDates.for_course(@context, ...).to_hash`, through the
        // SubmissionLifecycleManager port's query; no grading periods here
        let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
        let deprioritize = match site_admin {
            Some(id) => crate::routes::courses::settings::flag_enabled(
                &call,
                canvas_db::feature_flags::ContextRef::Account(id),
                "deprioritize_section_overrides_for_nonactive_enrollments",
            )
            .await?,
            None => false,
        };
        let aids: Vec<i64> = assignments.iter().map(|a| a.id).collect();
        let students = cdb::course_any_student_ids(pool, course.id).await?;
        let rows = if aids.is_empty() || students.is_empty() {
            vec![]
        } else {
            canvas_db::modules_rows::effective_due_date_rows(pool, course.id, &aids, &students, deprioritize).await?
        };
        let mut out = Map::new();
        for r in rows {
            let entry = out.entry(r.assignment_id.to_string()).or_insert_with(|| Value::Object(Map::new()));
            if let Value::Object(m) = entry {
                m.insert(
                    r.student_id.to_string(),
                    json!({"due_at": r.due_at.map(iso8601), "grading_period_id": null, "in_closed_grading_period": false}),
                );
            }
        }
        return Ok(call.json(Value::Object(out)));
    }
    let students = cdb::course_active_student_ids(pool, course.id).await?;
    if students.is_empty() || assignments.is_empty() {
        return Ok(call.json(json!({})));
    }
    let mut out = Map::new();
    for a in &assignments {
        let mut stu_map = Map::new();
        let due = a.due_at.map(iso8601);
        for &sid in &students {
            let mut attrs = Map::new();
            attrs.insert("due_at".into(), json!(due));
            attrs.insert("grading_period_id".into(), Value::Null);
            attrs.insert("in_closed_grading_period".into(), json!(false));
            stu_map.insert(sid.to_string(), Value::Object(attrs));
        }
        out.insert(a.id.to_string(), Value::Object(stu_map));
    }
    Ok(call.json(Value::Object(out)))
}

async fn user_progress_action(
    call: Call,
    raw_course: String,
    raw_user: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let target_uid = if raw_user == "self" {
        me
    } else {
        let pool = call.ctx.app.db.default_pool();
        match crate::api::find::user_id(pool, call.ctx.domain_root_account.id, Some(me), &raw_user).await? {
            Some(id) => id,
            None => return Ok(call.error(ApiError::NotFound)),
        }
    };

    let pool = call.ctx.app.db.default_pool();
    // `target_user = api_find(@context.users, params[:user_id])`
    let in_course = cdb::user_in_course(pool, course.id, target_uid).await?;
    if !in_course {
        return Ok(call.error(ApiError::NotFound));
    }

    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_uid)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let u = &p.facts.users[&UserId(target_uid)];
            p.grants(c, Some(UserId(me)), "view_all_grades")
                || p.grants(u, Some(UserId(me)), "read")
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let modules = cdb::course_active_modules(pool, course.id).await?;
    let module_based = modules
        .iter()
        .any(|m| has_completion_requirements(m.completion_requirements.as_deref()));
    let is_student = cdb::user_is_student_in_course(pool, course.id, target_uid).await?;

    if !module_based || !is_student {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({
                "error": {
                    "message": "no progress available because this course is not module based (has modules and module completion requirements) or the user is not enrolled as a student in this course"
                }
            }),
        )));
    }
    if cdb::course_has_module_overrides(pool, course.id).await? {
        return Err(Fallback("CourseProgress with module overrides"));
    }
    let mod_ids: Vec<i64> = modules.iter().map(|m| m.id).collect();
    // `CourseProgress.new(@context, target_user, read_only: true)`: a missing
    // progression counts as incomplete and nothing is evaluated
    let progs = cdb::course_module_progressions_for_users(pool, &mod_ids, &[target_uid]).await?;
    let tags = cdb::course_active_module_tags_positions(pool, course.id, &mod_ids).await?;
    let req_counts = cdb::course_module_requirement_counts(pool, &mod_ids).await?;
    // `course_context_modules_item_redirect_url(host: HostUrl.context_host(course))`
    let context_origin = format!("http://{}", crate::routes::modules::default_host(&call.ctx).unwrap_or_default());
    let prog_json = compute_course_progress_json(
        course.id,
        &context_origin,
        &modules,
        &tags,
        &req_counts,
        &progs,
    )?;
    Ok(call.json(prog_json))
}

/// `@context.save` after `restore_version` set `syllabus_body`: the
/// `syllabus_updated_at` stamp, a new simply_versioned version, and the
/// syllabus attachment associations.
async fn save_restored_syllabus(call: &Call, course: &cdb::CourseFull, body: Option<&str>, me: i64) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    let row = cdb::course_version_row(&mut conn, course.id).await?;
    drop(conn);
    if row.has_attachment_associations || row.tab_configuration.is_some() || row.start_at.is_some() || row.conclude_at.is_some() {
        return Err(Fallback("restore_version version yaml"));
    }
    let owner = crate::user_content::Owner {
        class: "Course",
        id: Some(course.id),
        context: Some(("Course", course.id)),
        root_account_id: Some(course.root_account_id),
        concern: Some("syllabus_body"),
    };
    let assoc = crate::user_content::plan_associations(&crate::user_content::Req::from(call), body, &owner, Some(me)).await?;
    let now = call.ctx.clock.now_naive();
    // `update_syllabus_timestamp`: a `Time#to_s` string setting
    let mut entries = super::settings::decode_settings_yaml(course.settings.as_deref())?;
    let stamp = YamlVal::Str(now.format("%Y-%m-%d %H:%M:%S UTC").to_string());
    match entries.iter_mut().find(|(k, _)| matches!(k, YamlVal::Symbol(s) | YamlVal::Str(s) if s == "syllabus_updated_at")) {
        Some(e) => e.1 = stamp,
        None => entries.push((YamlVal::Symbol("syllabus_updated_at".into()), stamp)),
    }
    let settings = yaml::encode(&YamlVal::Hash(entries));
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    cdb::update_course_syllabus_and_settings(&mut tx, course.id, body, &settings, now).await?;
    super::writes::save_syllabus_versions(
        &mut tx,
        course.id,
        course.syllabus_body.as_deref(),
        me,
        super::writes::RESTORE_VERSION_LEADING,
        now,
    )
    .await?;
    tx.commit().await.map_err(crate::api::Fallback::after_write)?;
    assoc.apply(&crate::user_content::Req::from(call), course.id).await?;
    Ok(())
}

async fn bulk_user_progress_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let (allowed, admin) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let can = |r: &str| p.grants(c, Some(UserId(me)), r);
            let adm = [
                "read_as_admin",
                "view_all_grades",
                "manage_grades",
                "manage_students",
                "allow_course_admin_actions",
            ]
            .iter()
            .any(|r| can(r));
            (can("view_all_grades"), adm)
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let modules = cdb::course_active_modules(pool, course.id).await?;
    let module_based = modules
        .iter()
        .any(|m| has_completion_requirements(m.completion_requirements.as_deref()));
    if !module_based {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({
                "error": {
                    "message": "No progress available because this course is not module based (meaning, it does not have modules and module completion requirements)."
                }
            }),
        )));
    }
    if cdb::course_has_module_overrides(pool, course.id).await? {
        return Err(Fallback("bulk_user_progress with module overrides"));
    }

    // `UserSearch.scope_for(@context, @current_user, enrollment_type: %w[Student])`
    let mut vis = sdb::visibilities(pool, course.id, me).await?;
    vis.retain(|(_, _, _, _, temporary, state)| !temporary || state.as_deref() == Some("active"));
    let limited_to_sections = !vis.is_empty() && vis.iter().all(|v| v.1);
    let sections: Vec<i64> = vis.iter().map(|v| v.0).collect();
    let visibility = if limited_to_sections {
        if admin {
            Visibility::Sections(sections)
        } else {
            Visibility::SectionsLimited(sections)
        }
    } else if admin {
        Visibility::Full
    } else {
        Visibility::Limited
    };
    let types = vec!["StudentEnrollment".to_string()];
    // `Folio::InvalidPage` for a page below 1 is the API's 404
    let Some(probe) = Page::from_params(&call.params, 0) else {
        return Ok(call.error(ApiError::Status(axum::http::StatusCode::NOT_FOUND)));
    };
    // a page past any row reads none (Ruby's offset is a Bignum)
    let offset = i64::try_from((probe.current - 1) * i128::from(probe.per_page)).unwrap_or(i64::MAX);
    let q = cdb::RosterSearchQuery {
        course_id: course.id,
        root_account_id: course.root_account_id,
        roster: Roster::Current,
        visibility: &visibility,
        states: None,
        types: Some(&types),
        role_ids: None,
        section_ids: None,
        diff_tag_ids: None,
        user_ids: None,
        user_uuids: None,
        search_pattern: None,
        search_id: None,
        search_login: false,
        search_sis: false,
        search_email: false,
        sort: "username",
        desc: false,
        limit: probe.per_page,
        offset,
        collation: "und-u-kn-true",
    };
    let total = cdb::roster_search_count(pool, &q).await?;
    let uids = cdb::roster_search_page(pool, &q).await?;
    // `CourseProgress#to_json`'s URL host: `HostUrl.context_host(course)`
    let context_origin = format!("http://{}", crate::routes::modules::default_host(&call.ctx).unwrap_or_default());
    let page = Page { total: total as i64, ..probe };
    let link = page.link_header(
        &format!("{}/api/v1/courses/{}/bulk_user_progress", call.origin, course.id),
        &call.params,
    );

    if uids.is_empty() {
        return Ok(api::with_link(call.json(Value::Array(vec![])), &link));
    }

    let mod_ids: Vec<i64> = modules.iter().map(|m| m.id).collect();
    let all_progs = cdb::course_module_progressions_for_users(pool, &mod_ids, &uids).await?;
    let tags = cdb::course_active_module_tags_positions(pool, course.id, &mod_ids).await?;
    let req_counts = cdb::course_module_requirement_counts(pool, &mod_ids).await?;

    let need = Need {
        course: Some(course.id),
        users: uids.clone(),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    let mut perm = Perm::load(
        &call,
        &rows.policy_scope(Some(me), call.ctx.domain_root_account.id),
    )
    .await?;

    let body = perm
        .ask(|p| {
            let v = view(&call, p, &rows);
            uids.iter()
                .map(|&uid| {
                    let mut obj = v
                        .user_display_json(uid, Some(course.id), &[])
                        .map_err(Fallback::from)?;
                    let user_progs: Vec<cdb::ModuleProgressRow> = all_progs
                        .iter()
                        .filter(|pr| pr.user_id == uid)
                        .cloned()
                        .collect();
                    let prog = compute_course_progress_json(
                        course.id,
                        &context_origin,
                        &modules,
                        &tags,
                        &req_counts,
                        &user_progs,
                    )?;
                    obj.insert("progress".into(), prog);
                    Ok(Value::Object(obj))
                })
                .collect::<Result<Vec<Value>, Fallback>>()
        })
        .await??;

    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ReqItem {
    id: i64,
    rtype: String,
    min_score: Option<String>,
}

fn parse_req_items(raw: Option<&str>) -> Result<Vec<ReqItem>, Fallback> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    let doc = crate::api::raised::yaml(s)?;
    let Some(arr) = doc.as_array() else {
        return Ok(vec![]);
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(id) = item.get("id").and_then(|v| match v {
            YamlVal::Int(n) => Some(*n),
            YamlVal::Str(st) => st.parse::<i64>().ok(),
            _ => None,
        }) else {
            return Err(Fallback("completion_requirements item without id"));
        };
        let Some(rtype) = item
            .get("type")
            .and_then(|v| match v {
                YamlVal::Str(st) | YamlVal::Symbol(st) => Some(st.clone()),
                _ => None,
            })
        else {
            return Err(Fallback("completion_requirements item without type"));
        };
        let min_score = item.get("min_score").and_then(|v| match v {
            YamlVal::Nil => None,
            YamlVal::Int(n) => Some(n.to_string()),
            YamlVal::Float(f) => Some(f.to_string()),
            YamlVal::Str(st) if !st.is_empty() => Some(st.clone()),
            _ => None,
        });
        out.push(ReqItem { id, rtype, min_score });
    }
    Ok(out)
}

fn compute_course_progress_json(
    course_id: i64,
    origin: &str,
    modules: &[cdb::CourseModuleRow],
    tags: &[(i64, i64, Option<i32>)],
    req_counts: &[(i64, Option<i32>)],
    progs: &[cdb::ModuleProgressRow],
) -> Result<Value, Fallback> {
    use std::collections::{HashMap, HashSet};

    let mut active_tag_ids_by_mod: HashMap<i64, HashSet<i64>> = HashMap::new();
    let mut tags_by_mod: HashMap<i64, Vec<(i64, Option<i32>)>> = HashMap::new();
    for &(tid, mid, pos) in tags {
        active_tag_ids_by_mod.entry(mid).or_default().insert(tid);
        tags_by_mod.entry(mid).or_default().push((tid, pos));
    }
    let req_count_map: HashMap<i64, Option<i32>> = req_counts.iter().copied().collect();
    let prog_by_mod: HashMap<i64, &cdb::ModuleProgressRow> =
        progs.iter().map(|p| (p.context_module_id, p)).collect();

    let mut mod_reqs_map: HashMap<i64, Vec<ReqItem>> = HashMap::new();
    let mut all_reqs_seen: HashSet<ReqItem> = HashSet::new();
    let mut requirement_count: usize = 0;

    for m in modules {
        let parsed = parse_req_items(m.completion_requirements.as_deref())?;
        let active_set = active_tag_ids_by_mod.get(&m.id);
        let visible: Vec<ReqItem> = parsed
            .into_iter()
            .filter(|r| active_set.is_some_and(|s| s.contains(&r.id)))
            .collect();
        for r in &visible {
            if all_reqs_seen.insert(r.clone()) {
                requirement_count += 1;
            }
        }
        mod_reqs_map.insert(m.id, visible);
    }

    let mut completed_seen: HashSet<ReqItem> = HashSet::new();
    let mut all_progs_completed = true;
    let mut max_completed_at: Option<NaiveDateTime> = None;

    for p in progs {
        let mod_reqs = mod_reqs_map.get(&p.context_module_id);
        let met = parse_req_items(p.requirements_met.as_deref())?;
        let mut met_for_mod: HashSet<ReqItem> = HashSet::new();
        if let Some(reqs) = mod_reqs {
            for r in met {
                if reqs.contains(&r) {
                    met_for_mod.insert(r.clone());
                    completed_seen.insert(r);
                }
            }
        }
        let visible_count = mod_reqs.map_or(0, Vec::len);
        let needed = if visible_count > 0 {
            req_count_map
                .get(&p.context_module_id)
                .copied()
                .flatten()
                .map_or(visible_count, |n| n.max(0) as usize)
        } else {
            0
        };
        if met_for_mod.len() < needed {
            all_progs_completed = false;
        }
        if let Some(ca) = p.completed_at {
            if max_completed_at.is_none_or(|prev| ca > prev) {
                max_completed_at = Some(ca);
            }
        }
    }

    let current_module = modules.iter().find(|m| {
        prog_by_mod
            .get(&m.id)
            .is_none_or(|p| p.workflow_state.as_deref() != Some("completed"))
    });
    let next_requirement_url: Option<String> = current_module
        .filter(|m| m.require_sequential_progress == Some(true))
        .and_then(|m| {
            let cur_pos = prog_by_mod.get(&m.id).and_then(|p| p.current_position)?;
            let mod_tags = tags_by_mod.get(&m.id)?;
            let (tag_id, _) = mod_tags.iter().find(|(_, pos)| *pos == Some(cur_pos))?;
            Some(format!("{origin}/courses/{course_id}/modules/items/{tag_id}"))
        });

    let completed_at = if requirement_count > 0 && all_progs_completed {
        max_completed_at.map(iso8601)
    } else {
        None
    };

    Ok(json!({
        "requirement_count": requirement_count,
        "requirement_completed_count": completed_seen.len(),
        "next_requirement_url": next_requirement_url,
        "completed_at": completed_at,
    }))
}

async fn preview_html_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    // `skip_before_action :require_user, only: %i[... preview_html ...]`
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "read"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let html = call.params.get("html").unwrap_or("");
    if html.is_empty() {
        return Ok(call.json(json!({ "html": "" })));
    }
    let out = crate::user_content::preview_html(&call, "Course", course.id, html).await?;
    Ok(call.json(json!({ "html": out })))
}

async fn restore_version_action(
    call: Call,
    raw_course: String,
    raw_version: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    if !flag_enabled(&call, ContextRef::Account(course.account_id), "syllabus_versioning").await? {
        return Ok(call.error(ApiError::NotFound));
    }

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                Some(UserId(me)),
                "manage_course_content_edit",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let ver_num: i32 = strip_json(&raw_version).parse().unwrap_or(0);
    let pool = call.ctx.app.db.default_pool();
    let Some(ver) = cdb::course_version_by_number(pool, course.id, ver_num).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    // `@version.model.syllabus_body`, then `sanitize_field` on save
    let body = match yaml::decode(ver.yaml.as_deref().unwrap_or("")) {
        Ok(YamlVal::Hash(entries)) => entries.into_iter().find_map(|(k, v)| match (k, v) {
            (YamlVal::Str(k), YamlVal::Str(b)) if k == "syllabus_body" => Some(Some(b)),
            (YamlVal::Str(k), YamlVal::Nil) if k == "syllabus_body" => Some(None),
            _ => None,
        }),
        _ => None,
    }
    .ok_or(Fallback("restore_version version yaml"))?;
    let body = match body {
        Some(b) => Some(crate::user_content::sanitize(&b)?),
        None => None,
    };
    if body != course.syllabus_body {
        save_restored_syllabus(&call, &course, body.as_deref(), me).await?;
    }
    super::writes::render_course_json(&call, course.id, me, &[]).await
}

async fn conversion_job_status_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            GRANULAR_MANAGE_TAGS
                .iter()
                .any(|r| p.grants(c, Some(UserId(me)), r))
        })
        .await?;
    if !allowed {
        return Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({ "error": "Unauthorized" }),
        )));
    }

    let pool = call.ctx.app.db.default_pool();
    match cdb::latest_course_progress_by_created_at(
        pool,
        course.id,
        "convert_tag_overrides_to_adhoc_overrides",
    )
    .await?
    {
        Some(job) => Ok(call.json(json!({
            "workflow_state": job.workflow_state,
            "progress": job.completion
        }))),
        None => Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "error": "No active override conversion job found for this course." }),
        ))),
    }
}

async fn convert_tag_overrides_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            GRANULAR_MANAGE_TAGS
                .iter()
                .any(|r| p.grants(c, Some(UserId(me)), r))
        })
        .await?;
    if !allowed {
        return Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({ "error": "Unauthorized" }),
        )));
    }

    let pool = call.ctx.app.db.default_pool();
    if cdb::has_active_course_progress(
        pool,
        course.id,
        "convert_tag_overrides_to_adhoc_overrides",
    )
    .await?
    {
        return Ok(call.error(ApiError::Json(
            StatusCode::CONFLICT,
            json!({ "error": "A tag override conversion job is already in progress for this course." }),
        )));
    }

    let chain = cdb::account_chain(pool, course.account_id).await?;
    if resolve_inherited_bool(&chain, "allow_assign_to_differentiation_tags", false)?.0 {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": "Cannot perform conversion for courses belonging to accounts that allow assignment via differentiation tags" }),
        )));
    }

    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = shard_id_from_default(default_shard);

    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    let prog = progress::create(
        &mut conn,
        "convert_tag_overrides_to_adhoc_overrides",
        "Course",
        course.id,
        None,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;

    let mut opts = progress_job_options(shard_id);
    opts.max_attempts = 3;
    progress_process_job(
        &mut conn,
        &prog,
        Target::Class("DifferentiationTag::Jobs::Workers::TagOverrideConverterWorker".into()),
        "perform",
        vec![RubyValue::ActiveRecord { class: "Course".into(), id: course.id }],
        vec![],
        opts,
        true,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;

    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn syllabus_a11y_scan_action(
    call: Call,
    raw_course: String,
    queue_only: bool,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_manage = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            GRANULAR_MANAGE_COURSE_CONTENT
                .iter()
                .any(|r| p.grants(c, Some(UserId(me)), r))
        })
        .await?;
    if !can_manage {
        return Ok(unauthorized(&call));
    }

    let acct_a11y = flag_enabled(&call, ContextRef::Account(course.account_id), "a11y_checker").await?;
    let eap = flag_enabled(&call, ContextRef::Course(course.id), "a11y_checker_eap").await?;
    let ga1 = flag_enabled(&call, ContextRef::Account(course.account_id), "a11y_checker_ga1").await?;
    if !((acct_a11y && eap) || ga1) {
        return Ok(unauthorized(&call));
    }

    if queue_only {
        let pool = call.ctx.app.db.default_pool();
        let now = call.ctx.clock.now_naive();
        let published = matches!(course.workflow_state.as_str(), "available" | "completed");
        let default_shard = canvas_db::default_shard_id(pool).await?;
        let shard_id = shard_id_from_default(default_shard);

        let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
        if let Some(existing) = cdb::find_queued_or_in_progress_syllabus_a11y_scan(&mut tx, course.id).await? {
            tx.commit().await.map_err(Fallback::after_write)?;
            return Ok(call.json(syllabus_a11y_scan_json(&existing, &[])?));
        }

        let scan = cdb::upsert_queued_syllabus_a11y_scan(
            &mut tx,
            course.id,
            course.root_account_id,
            published,
            course.updated_at,
            now,
        )
        .await?;

        let global = |local: i64| {
            if default_shard == 0 { local } else { default_shard * 10_000_000_000_000 + local }
        };
        let account_gid = global(course.account_id);
        let course_gid = global(course.id);

        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_object(
                "Accessibility::ResourceScannerService",
                vec![(
                    RubyValue::Str("resource".into()),
                    RubyValue::ActiveRecord { class: "Course".into(), id: course.id },
                )],
                "scan_resource",
            )
            .kwarg(
                "scan",
                RubyValue::ActiveRecord {
                    class: "AccessibilityResourceScan".into(),
                    id: scan.id,
                },
            ),
        );
        let opts = RubyOptions {
            priority: priority::LOW,
            strand: Strand::N("resource_accessibility_scan".into(), Some(account_gid.to_string())),
            singleton: Some(format!(
                "resource_accessibility_scan_{course_gid}_accessibility/syllabus_resource"
            )),
            shard_id,
            ..RubyOptions::default()
        };
        ruby_jobs::enqueue(&mut tx, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;

        tx.commit().await.map_err(Fallback::after_write)?;
        return Ok(call.json(
            syllabus_a11y_scan_json(&scan, &[]).map_err(crate::api::Fallback::after_write)?,
        ));
    }

    let pool = call.ctx.app.db.default_pool();
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?
        .id;
    let ga2 = flag_enabled(&call, ContextRef::Account(site_admin), "a11y_checker_ga2_features").await?;

    let body_html = course.syllabus_body.as_deref().unwrap_or("");
    let now = call.ctx.clock.now_naive();
    let published = matches!(course.workflow_state.as_str(), "available" | "completed");
    let checked = if body_html.len() > MAX_A11Y_HTML_SIZE {
        Ok(Vec::new())
    } else {
        crate::routes::accessibility::check_scan_content(body_html)?
    };

    let mut tx = pool.begin().await.map_err(crate::api::Fallback::after_write)?;
    let scan = cdb::upsert_syllabus_a11y_scan(
        &mut tx,
        course.id,
        course.root_account_id,
        published,
        course.updated_at,
        now,
    )
    .await?;

    let (final_scan, issues) = if body_html.len() > MAX_A11Y_HTML_SIZE {
        let msg = "This content is too large to check. HTML body must not be greater than 125 KB.";
        let s = cdb::finish_syllabus_a11y_scan(&mut tx, scan.id, "failed", 0, Some(msg), now).await?;
        (s, vec![])
    } else {
        let checked = match checked {
            Ok(c) => c,
            Err(u) => {
                tx.commit().await.map_err(crate::api::Fallback::after_write)?;
                return Err(crate::routes::accessibility::check_raised(u));
            }
        };
        cdb::delete_syllabus_rescannable_issues(&mut tx, scan.id).await?;
        if ga2 && !checked.is_empty() {
            let limit: i64 = canvas_db::settings::get(pool, "a11y_checker_course_issue_limit")
                .await?
                .and_then(|v| v.parse().ok())
                .unwrap_or(2500);
            let active = cdb::count_active_course_a11y_issues(&mut tx, course.id).await?;
            if active + (checked.len() as i64) > limit {
                let s = cdb::finish_syllabus_a11y_scan(
                    &mut tx,
                    scan.id,
                    "failed",
                    0,
                    Some("issue_limit_reached"),
                    now,
                )
                .await?;
                tx.commit().await?;
                return Ok(call.json(
                    syllabus_a11y_scan_json(&s, &[]).map_err(crate::api::Fallback::after_write)?,
                ));
            }
        }
        for iss in &checked {
            let meta = json!({ "element": iss.element, "form": iss.form }).to_string();
            cdb::insert_syllabus_a11y_issue(
                &mut tx,
                scan.id,
                course.id,
                course.root_account_id,
                iss.rule_id,
                &iss.path,
                &meta,
                now,
            )
            .await?;
        }
        let s = cdb::finish_syllabus_a11y_scan(
            &mut tx,
            scan.id,
            "completed",
            checked.len() as i32,
            None,
            now,
        )
        .await?;
        let active_issues = cdb::list_active_syllabus_issues(&mut tx, scan.id).await?;
        (s, active_issues)
    };

    tx.commit().await?;
    Ok(call.json(
        syllabus_a11y_scan_json(&final_scan, &issues).map_err(crate::api::Fallback::after_write)?,
    ))
}

// ============================================================================
// Helpers
// ============================================================================

fn has_completion_requirements(raw: Option<&str>) -> bool {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return false;
    };
    match yaml::decode(s) {
        Ok(YamlVal::Array(arr)) => !arr.is_empty(),
        _ => true,
    }
}

pub(crate) fn iso8601(dt: NaiveDateTime) -> String {
    dt.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub(crate) fn progress_to_json(p: &ProgressRow, origin: &str) -> Result<Value, Fallback> {
    let mut m = Map::new();
    m.insert("id".into(), json!(p.id));
    m.insert("context_id".into(), json!(p.context_id));
    m.insert("context_type".into(), json!(p.context_type));
    m.insert("user_id".into(), json!(p.user_id));
    m.insert("tag".into(), json!(p.tag));
    m.insert("completion".into(), json!(p.completion));
    m.insert("workflow_state".into(), json!(p.workflow_state));
    m.insert("created_at".into(), json!(iso8601(p.created_at)));
    m.insert("updated_at".into(), json!(iso8601(p.updated_at)));
    m.insert("message".into(), json!(p.message));
    m.insert("url".into(), json!(format!("{origin}/api/v1/progress/{}", p.id)));
    let pending = matches!(p.workflow_state.as_str(), "queued" | "running");
    if !pending {
        if let Some(raw_res) = p.results.as_deref().filter(|s| !s.trim().is_empty()) {
            let doc = crate::api::raised::yaml(raw_res)?;
            if doc != YamlVal::Nil {
                m.insert("results".into(), yaml_to_json(Some(&doc)));
            }
        }
    }
    Ok(Value::Object(m))
}

fn syllabus_a11y_scan_json(
    scan: &SyllabusA11yScanRow,
    issues: &[SyllabusA11yIssueRow],
) -> Result<Value, Fallback> {
    let completed = scan.workflow_state == "completed";
    let mut issue_vals = Vec::new();
    if completed {
        for iss in issues {
            let meta: Value = serde_json::from_str(&iss.metadata).unwrap_or(Value::Null);
            let rule = a11y_rules::RULES.iter().find(|r| r.id == iss.rule_type);
            let why = match rule.and_then(|r| r.why.as_ref()) {
                None => Value::Null,
                Some(a11y_rules::Text::One(s)) => json!(s),
                Some(a11y_rules::Text::Many(v)) => json!(v),
            };
            issue_vals.push(json!({
                "id": iss.id,
                "rule_id": iss.rule_type,
                "element": meta.get("element").cloned().unwrap_or(Value::Null),
                "display_name": rule.and_then(|r| r.display_name),
                "message": rule.and_then(|r| r.message),
                "why": why,
                "path": iss.node_path,
                "issue_url": rule.and_then(|r| r.link),
                "form": meta.get("form").cloned().unwrap_or(Value::Null),
            }));
        }
    }
    let mut h = Map::new();
    h.insert("id".into(), json!(scan.id));
    h.insert("resource_id".into(), Value::Null);
    h.insert("resource_type".into(), Value::Null);
    h.insert("resource_name".into(), json!(scan.resource_name));
    h.insert(
        "resource_workflow_state".into(),
        json!(scan.resource_workflow_state),
    );
    h.insert(
        "resource_updated_at".into(),
        json!(scan.resource_updated_at.map(iso8601).unwrap_or_default()),
    );
    h.insert(
        "resource_url".into(),
        json!(format!("/courses/{}/assignments/syllabus", scan.course_id)),
    );
    h.insert(
        "resource_scan_path".into(),
        json!(format!("/courses/{}/syllabus", scan.course_id)),
    );
    h.insert("workflow_state".into(), json!(scan.workflow_state));
    h.insert(
        "error_message".into(),
        json!(scan.error_message.as_deref().unwrap_or("")),
    );
    h.insert(
        "issue_count".into(),
        json!(if completed { scan.issue_count } else { 0 }),
    );
    h.insert("issues".into(), Value::Array(issue_vals));
    Ok(Value::Object(h))
}

/// `CourseProgress.new(course, user, preloaded_progressions:).to_json` in
/// `courses_for_user` (not read-only): `next_requirement_url` walks the
/// modules after `evaluate_for` runs on each, while the completed count and
/// `completed_at` read the progressions preloaded before.
pub(crate) async fn course_progress_evaluated(call: &Call, course_id: i64, user_id: i64) -> Result<Value, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let modules = cdb::course_active_modules(pool, course_id).await?;
    let module_based = modules.iter().any(|m| has_completion_requirements(m.completion_requirements.as_deref()));
    if !module_based || !cdb::user_is_student_in_course(pool, course_id, user_id).await? {
        return Ok(json!({
            "error": {
                "message": "no progress available because this course is not module based (has modules and module completion requirements) or the user is not enrolled as a student in this course"
            }
        }));
    }
    if cdb::course_has_module_overrides(pool, course_id).await? {
        return Err(Fallback("CourseProgress with module overrides"));
    }
    let mod_ids: Vec<i64> = modules.iter().map(|m| m.id).collect();
    let preloaded = cdb::course_module_progressions_for_users(pool, &mod_ids, &[user_id]).await?;
    let tags = cdb::course_active_module_tags_positions(pool, course_id, &mod_ids).await?;
    let req_counts = cdb::course_module_requirement_counts(pool, &mod_ids).await?;

    // `incomplete_modules` evaluates every visible module for the user
    let course = match crate::routes::modules::find_course(call, &course_id.to_string()).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback::NOT_FOUND),
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().chain([user_id]).map(UserId).collect(),
        courses: vec![CourseId(course_id)],
        ..Default::default()
    };
    let mut perm = crate::routes::modules::ModPerm::load(call, scope, None, &[], &[]).await?;
    let visible = crate::routes::modules::modules_visible_to(pool, &mut perm, &course, Some(user_id)).await?;
    let now = call.ctx.clock.now_naive();
    crate::routes::modules::progression::evaluate_for_modules(pool, &mut perm, &course, &visible, user_id, now).await?;
    let evaluated = cdb::course_module_progressions_for_users(pool, &mod_ids, &[user_id]).await?;

    // `course_context_modules_item_redirect_url(host: HostUrl.context_host(course))`
    let origin = format!("http://{}", crate::routes::modules::default_host(&call.ctx).unwrap_or_default());
    let mut out = compute_course_progress_json(course_id, &origin, &modules, &tags, &req_counts, &preloaded)?;
    let current = compute_course_progress_json(course_id, &origin, &modules, &tags, &req_counts, &evaluated)?;
    if let (Some(o), Some(url)) = (out.as_object_mut(), current.get("next_requirement_url")) {
        o.insert("next_requirement_url".into(), url.clone());
    }
    Ok(out)
}
