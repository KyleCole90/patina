//! `AssignmentsApiController#{show,create,update}`, `AssignmentsController#destroy`,
//! and `AssignmentExtensionsController#create`.

pub use canvas_web_core::routes::assignments::api_crud::*;

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use base64::Engine as _;
use canvas_db::assignment_versions as av;
use canvas_db::assignments_store as store;
use canvas_db::serializer_assignment_rows as adb;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::ProjectionError;
use canvas_serializers::assignment::{
    AssignmentArgs, AssignmentNeed, AssignmentRows, AssignmentSubmission, AssignmentView,
};
use hmac::Mac;
use serde_json::{Value, json};

use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, ruby_array, unauthorized, view,
};
use super::{CwPerm, encryption_key, has_str, jwt_encryption_key, strip_json};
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
    api::serve_json(app, req, move |call| async move {
        // the assignment JSON has no translated text: a course locale that
        // wins `infer_locale` answers as English, but for errors
        let locale = crate::api::locale::course_locale_for(&call, &course).await?;
        crate::api::locale::localized(create_action(call, course, lang).await?, locale.as_deref()).await
    })
    .await
}

pub async fn destroy(
    State(app): State<AppState>,
    Path((course, assignment)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| destroy_action(call, course, assignment, lang)).await
}

pub async fn method_override(
    State(app): State<AppState>,
    Path((course, assignment)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let hdr_method = req
        .headers()
        .get("x-http-method-override")
        .and_then(|v| v.to_str().ok())
        .map(str::to_ascii_lowercase);
    let is_form = req
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| {
            ct.starts_with("application/x-www-form-urlencoded")
                || ct.starts_with("multipart/form-data")
        });
    api::serve_json(app, req, move |call| async move {
        // Match `Rack::MethodOverride`: `_method` is read from form-encoded POST bodies
        // (or `X-Http-Method-Override` header), not from query strings on JSON POSTs.
        let method = if is_form {
            call.params
                .get("_method")
                .map(str::to_ascii_lowercase)
                .or(hdr_method)
        } else {
            hdr_method
        };
        match method.as_deref() {
            Some("put" | "patch") => update_action(call, course, assignment, lang).await,
            Some("delete") => destroy_action(call, course, assignment, lang).await,
            _ => Err(Fallback::method_override_or_no_route(method.as_deref())),
        }
    })
    .await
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

    let Some(asg_id) = api::find::assignment_id(&call, strip_json(&raw_asg), Some(course.id), true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    if store::find_active_assignment_id(pool, course.id, asg_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();

    let mut includes = ruby_array(params, "include").unwrap_or_default();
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
    let mut rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let webhook_info = if has_str(&includes, "webhook_info") {
        let info = canvas_db::turnitin_rows::webhook_info(pool, asg_id, course.id, course.account_id).await?;
        Some(info.as_ref().map(crate::api::raised::yaml_json_utc).transpose()?.unwrap_or(Value::Null))
    } else {
        None
    };
    rows.defer_submissions = include_submission;
    crate::user_content::prerender_assignments(&call, &mut rows, me).await;
    if let Some(d) = rows.discussion_rows.as_deref_mut() {
        crate::user_content::prerender_discussions(&call, d, me).await;
    }
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let files = rows.discussion_files_scope(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load_with_files(&call, &gscope, &cw_scope, files).await?;
    let enc_key = encryption_key(&call)?.to_string();
    let jwt_key = jwt_encryption_key()?;

    // Check `use_quiz_json?` and `context_module_action(:read)` before serializing.
    let result_type_quiz = params.get("result_type") == Some("Quiz");
    let in_module = store::assignment_in_any_context_module(pool, asg_id).await?;

    let outcome = perm
        .project(&call, &mut rows, me, |p, rows| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let a_fact = p
                .facts
                .coursework
                .assignments
                .get(&asg_id)
                .ok_or(ProjectionError::Missing("assignment policy fact missing"))?;
            if !p.grants(a_fact, me.map(UserId), "read") {
                return Ok(Err(()));
            }
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            let a_row = &rows.assignments[&asg_id];
            if !av.assignment_visible_to_viewer_with_observed(a_row, me) {
                return Ok(Err(()));
            }

            // `context_module_action(:read)` updates `context_module_progressions` for non-admin
            // users when the assignment is unlocked and belongs to a module.
            let is_admin = p.grants(c, me.map(UserId), "read_as_admin");
            let should_read_action = if in_module && !is_admin {
                let lock = av.assignment_lock_info(a_row)?;
                let blocked = lock.as_ref().is_some_and(|l| l.can_view == Some(false));
                !blocked
            } else {
                false
            };

            if result_type_quiz
                && p.feature_enabled(AccountId(course.root_account_id), "newquizzes_on_quiz_page")
            {
                return Ok(Ok((None, should_read_action)));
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
                webhook_info: webhook_info.as_ref(),
                include_ab_guid: has_str(&includes, "ab_guid"),
                include_checkpoints: has_str(&includes, "checkpoints"),
                include_peer_review: has_str(&includes, "peer_review"),
                submission: sub,
                submission_includes: &includes,
                ..AssignmentArgs::default()
            })?;
            Ok(Ok((Some(Value::Object(aj)), should_read_action)))
        })
        .await?;

    match outcome {
        Ok((body, should_read_action)) => {
            if should_read_action {
                if let Some(uid) = me {
                    let tags = crate::routes::modules::progression::assignment_all_tags(&rows, asg_id);
                    crate::routes::modules::progression::read_action(&call.ctx, course.id, uid, &tags).await?;
                }
            }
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
            let Some(mut body) = body else {
                return match crate::routes::quizzes::new_quiz_json_by_id(&call, course.id, asg_id).await? {
                    Some(quiz) => Ok(call.json(quiz)),
                    None => Ok(call.error(ApiError::NotFound)),
                };
            };
            if include_submission {
                let subs_by_asg = HashMap::from([(asg_id, sub_ids)]);
                super::splice_full_submissions(&call, me, course.id, std::slice::from_mut(&mut body), &subs_by_asg, &includes, &[]).await?;
            }
            super::refresh_legacy_statistics(&call, course.id, course.root_account_id, &rows, std::slice::from_ref(&body)).await?;
            Ok(call.json(body))
        }
        Err(()) => Ok(unauthorized(&call)),
    }
}

async fn create_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    create_action_as(call, raw_course, lang, CreateCaller::Rest).await
}

/// The versions an update's saves create. `UpdateAssignment` from a topic
/// first versions the topic's sync save (when it changes something) and then
/// versions its own changes and override batches. The
/// overrides the update saved record that version and are versioned too.
pub(super) async fn write_update_versions(
    pool: &canvas_db::PgPool,
    caller: UpdateCaller<'_>,
    asg_id: i64,
    pre: &av::AssignmentAttrs,
    pre_overrides: &[(i64, canvas_db::assignment_versions::OverrideStamp)],
    rest_lead: RestLead,
    virtuals: &[(&str, canvas_core::yaml::Value)],
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    write_update_versions_in(pool, caller, asg_id, pre, pre_overrides, &[], None, &[], rest_lead, virtuals, now).await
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
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let Some(asg_id) = api::find::assignment_id(&call, strip_json(&raw_asg), Some(course.id), true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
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
    let asg_mid = canvas_db::master_courses::content_migration_id(pool, "Assignment", asg_id).await?;
    if crate::master_courses::is_editing_restricted(
        pool,
        asg_mid.as_deref(),
        canvas_db::master_courses::RestrictedModel::Assignment,
        canvas_db::master_courses::EditType::Any,
    )
    .await?
    {
        return Ok(unauthorized(&call));
    }

    super::destroy::destroy_cascade(&call, &course, &existing, asg_id, now).await?;
    let body = serialize_assignment(&call, course.id, asg_id, true, false).await.map_err(Fallback::after_write)?;
    Ok(call.json(body))
}

const ALLOWED_ATTEMPT_SUB_TYPES: &[&str] = &["online_upload", "online_url", "online_text_entry"];

async fn create_extensions_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let Some(asg_id) = api::find::assignment_id(&call, strip_json(&raw_asg), Some(course.id), true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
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
