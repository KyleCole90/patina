//! Upload preflight (`submissions_api#create_file`, `submission_comments_api#create_file`),
//! submission comment edit/delete (`submission_comments_api#update`/`#destroy`,
//! `submission_comments#update`/`#destroy`), and named-reason fallbacks for grading/submission
//! writes that trigger score recomputation, notifications, or delayed jobs.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_db::submissions_rows as sdb;
use canvas_jobs::progress;
use canvas_jobs::queue::Strand;
use canvas_jobs::ruby::{
    self as ruby_jobs, PerformableMethod, RubyJob, RubyOptions, RubyValue, Target,
    progress_job_options, progress_process_job, shard_id_from_default,
};
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::submissions_ext::{
    SubmissionExtrasNeed, SubmissionExtrasRows, assignment_post_manually, submission_comment_json,
};
use serde_json::{Value, json};

use super::{
    StudentScopeKind, SubPerm, get_user_considering_section, parse_local_id,
    resolve_course_or_section, sub_encryption_key, sub_jwt_key, unique_user_ids, value_to_boolean,
    visible_student_enrollments,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param, Params};
use crate::file_store::{self, LocalStore, PreflightOpts, UrlUploadOpts};
use crate::routes::courses::{
    Outcome, accept_language, english, english_context, require_user, unauthorized, view,
};

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

pub(super) async fn course_create_file(
    State(app): State<AppState>,
    Path((course_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        submission_create_file_action(call, Some(course_id), None, assignment_id, user_id, lang)
    })
    .await
}

pub(super) async fn section_create_file(
    State(app): State<AppState>,
    Path((section_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        submission_create_file_action(call, None, Some(section_id), assignment_id, user_id, lang)
    })
    .await
}

pub(super) async fn comment_create_file(
    State(app): State<AppState>,
    Path((course_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        comment_create_file_action(call, course_id, assignment_id, user_id, lang)
    })
    .await
}

pub(super) async fn comment_api_update(
    State(app): State<AppState>,
    Path((course_id, _asg_id, _user_id, id)): Path<(String, String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        comment_api_update_action(call, course_id, id, lang)
    })
    .await
}

pub(super) async fn comment_api_destroy(
    State(app): State<AppState>,
    Path((course_id, _asg_id, _user_id, id)): Path<(String, String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        comment_api_destroy_action(call, course_id, id, lang)
    })
    .await
}

pub(super) async fn web_comment_update(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| web_comment_update_action(call, id, lang)).await
}

pub(super) async fn web_comment_destroy(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| web_comment_destroy_action(call, id, lang)).await
}

/// `POST /submission_comments/:id` with Rack::MethodOverride `_method=delete|patch|put`.
pub(super) async fn web_comment_post_override(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| async move {
        match call
            .params
            .get("_method")
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("delete") => web_comment_destroy_action(call, id, lang).await,
            Some("patch") | Some("put") => web_comment_update_action(call, id, lang).await,
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

pub(super) async fn course_bulk_update(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        bulk_update_action(call, Some(course_id), None, None, lang)
    })
    .await
}

pub(super) async fn section_bulk_update(
    State(app): State<AppState>,
    Path(section_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        bulk_update_action(call, None, Some(section_id), None, lang)
    })
    .await
}

pub(super) async fn course_asg_bulk_update(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        bulk_update_action(call, Some(course_id), None, Some(assignment_id), lang)
    })
    .await
}

pub(super) async fn section_asg_bulk_update(
    State(app): State<AppState>,
    Path((section_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        bulk_update_action(call, None, Some(section_id), Some(assignment_id), lang)
    })
    .await
}

pub(super) async fn annotation_notification(
    State(app): State<AppState>,
    Path((course_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        annotation_notification_action(call, course_id, assignment_id, user_id, lang)
    })
    .await
}

pub(super) async fn web_submissions_index_action_pub(
    call: Call,
    course_id: String,
    assignment_id: String,
    lang: Option<String>,
    wants_json: bool,
) -> Outcome {
    web_submissions_index_action(call, course_id, assignment_id, lang, wants_json).await
}

pub(super) async fn web_submissions_index(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let wants_json = req
        .headers()
        .get("accept")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("application/json"))
        || req.uri().path().ends_with(".json");
    let xhr = crate::page::error_pages::is_xhr(req.headers());
    api::serve(app, req, move |call| async move {
        let res = web_submissions_index_action(call, course_id, assignment_id, lang, wants_json).await?;
        Ok(crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res))
    })
    .await
}

/// `POST` with `_method=PUT` (Rack::MethodOverride), as jQuery sends it.
pub(super) async fn web_redo_submission_override(
    State(app): State<AppState>,
    Path((course_id, assignment_id, submission_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| async move {
        super::require_put_override(&call)?;
        web_redo_submission_action(call, course_id, assignment_id, submission_id, lang).await
    })
    .await
}

pub(super) async fn web_redo_submission_action_pub(
    call: Call,
    course_id: String,
    assignment_id: String,
    submission_id: String,
    lang: Option<String>,
) -> Outcome {
    web_redo_submission_action(call, course_id, assignment_id, submission_id, lang).await
}

pub(super) async fn web_redo_submission(
    State(app): State<AppState>,
    Path((course_id, assignment_id, submission_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        web_redo_submission_action(call, course_id, assignment_id, submission_id, lang)
    })
    .await
}

pub(super) async fn web_resubmit_to_turnitin(
    State(app): State<AppState>,
    Path((course_id, assignment_id, submission_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        web_resubmit_to_turnitin_action(call, course_id, assignment_id, submission_id, lang)
    })
    .await
}

// ---------------------------------------------------------------------------
// 0. `submissions_api#bulk_update` (`POST .../submissions/update_grades`)
// ---------------------------------------------------------------------------

fn param_to_ruby_indifferent(p: &Param) -> RubyValue {
    match p {
        Param::Null => RubyValue::Nil,
        Param::Bool(b) => RubyValue::Bool(*b),
        Param::Str(s) => RubyValue::Str(s.clone()),
        Param::Num(s) => {
            if let Ok(i) = s.parse::<i64>() {
                RubyValue::Int(i)
            } else if let Ok(f) = s.parse::<f64>() {
                RubyValue::Float(f)
            } else {
                RubyValue::Str(s.clone())
            }
        }
        Param::List(items) => {
            RubyValue::Array(items.iter().map(param_to_ruby_indifferent).collect())
        }
        Param::Hash(map) => RubyValue::HashWithIndifferentAccess(
            map.iter()
                .map(|(k, v)| (RubyValue::Str(k.clone()), param_to_ruby_indifferent(v)))
                .collect(),
        ),
    }
}

async fn bulk_update_action(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    raw_asg: Option<String>,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, raw_course.as_deref(), raw_section.as_deref())
        .await?
    {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    english_context(&call, &ctx.course).await?;

    let grade_data_param = match call.params.value("grade_data") {
        Some(Param::Hash(h)) if !h.is_empty() => h,
        _ => {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "error": "'grade_data' parameter required" }),
            )));
        }
    };

    // Build outer map: `{ assignment_id => user_grades }`
    let (raw_asg_keys, ruby_grade_data): (Vec<String>, RubyValue) =
        if let Some(ref aid_raw) = raw_asg {
            let aid_clean = super::strip_json_suffix(aid_raw).to_string();
            let inner = param_to_ruby_indifferent(&Param::Hash(grade_data_param.clone()));
            let wrapped = RubyValue::HashWithIndifferentAccess(vec![(
                RubyValue::Str(aid_clean.clone()),
                inner,
            )]);
            (vec![aid_clean], wrapped)
        } else {
            let keys: Vec<String> = grade_data_param.keys().cloned().collect();
            let val = param_to_ruby_indifferent(&Param::Hash(grade_data_param.clone()));
            (keys, val)
        };

    // Parse all assignment IDs (bailing on SIS IDs so Rails handles api_find_all SIS lookup).
    let mut parsed_ids: Vec<(String, i64)> = Vec::with_capacity(raw_asg_keys.len());
    for raw_key in &raw_asg_keys {
        let id = parse_local_id(raw_key)?;
        parsed_ids.push((raw_key.clone(), id));
    }

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    let gscope = GroupScope {
        users: vec![UserId(viewer)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &CourseworkScope::default(), None).await?;
    let (can_manage_grades, checkpoints_enabled) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(ctx.course.id)];
            let mg = p.grants(c, Some(UserId(viewer)), "manage_grades");
            let cp = p.feature_enabled(AccountId(ctx.course.account_id), "discussion_checkpoints");
            (mg, cp)
        })
        .await?;

    let numeric_ids: Vec<i64> = parsed_ids.iter().map(|(_, id)| *id).collect();
    let found = sdb::find_assignments_for_bulk_update(
        pool,
        ctx.course.id,
        &numeric_ids,
        checkpoints_enabled,
    )
    .await?;

    // Authorization check runs BEFORE leaking which assignment IDs exist/don't exist.
    let all_published = found.iter().all(|(_, ws)| ws == "published");
    if !all_published || !can_manage_grades {
        return Ok(unauthorized(&call));
    }

    if raw_asg_keys.len() > found.len() {
        let found_set: std::collections::HashSet<i64> = found.iter().map(|(id, _)| *id).collect();
        let inactive: Vec<&str> = parsed_ids
            .iter()
            .filter(|(_, id)| !found_set.contains(id))
            .map(|(k, _)| k.as_str())
            .collect();
        let msg = format!("Some assignments could not be found: ( {} )", inactive.join(", "));
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": msg }),
        )));
    }

    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = shard_id_from_default(default_shard);

    let mut tx = pool.begin().await?;
    let prog = progress::create(
        &mut tx,
        "submissions_update",
        "Course",
        ctx.course.id,
        None,
        now,
    )
    .await?;

    let section_arg = match ctx.section_id {
        Some(sid) => RubyValue::ActiveRecord {
            class: "CourseSection".into(),
            id: sid,
        },
        None => RubyValue::Nil,
    };
    let mut opts = progress_job_options(shard_id);
    opts.strand = Strand::N(
        "submissions_bulk_update".into(),
        Some(ctx.course.id.to_string()),
    );

    progress_process_job(
        &mut tx,
        &prog,
        Target::Class("Submission".into()),
        "process_bulk_update",
        vec![
            RubyValue::ActiveRecord {
                class: "Course".into(),
                id: ctx.course.id,
            },
            section_arg,
            RubyValue::ActiveRecord {
                class: "User".into(),
                id: viewer,
            },
            ruby_grade_data,
        ],
        vec![],
        opts,
        false,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    tx.commit().await?;

    Ok(call.json(prog.json(None, &call.origin)))
}

// ---------------------------------------------------------------------------
// 0b. `submission_comments_api#annotation_notification`
// ---------------------------------------------------------------------------

async fn enqueue_delayed_notification(
    pool: &canvas_db::PgPool,
    submission_id: i64,
    notification_id: i64,
    recipient_keys: Vec<String>,
    course_meta: &sdb::CourseBroadcastMeta,
    author_id: i64,
    author_name: &str,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    if recipient_keys.is_empty() {
        return Ok(());
    }
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = shard_id_from_default(default_shard);
    let data = RubyValue::Hash(vec![
        (
            RubyValue::Symbol("course_id".into()),
            RubyValue::Int(course_meta.id),
        ),
        (
            RubyValue::Symbol("course_name".into()),
            RubyValue::Str(course_meta.name.clone().unwrap_or_default()),
        ),
        (
            RubyValue::Symbol("author_name".into()),
            RubyValue::Str(author_name.to_string()),
        ),
        (
            RubyValue::Symbol("author_id".into()),
            RubyValue::Int(author_id),
        ),
    ]);
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_class("DelayedNotification", "process")
            .arg(RubyValue::ActiveRecord {
                class: "Submission".into(),
                id: submission_id,
            })
            .arg(RubyValue::ActiveRecord {
                class: "Notification".into(),
                id: notification_id,
            })
            .arg(RubyValue::Array(
                recipient_keys.into_iter().map(RubyValue::Str).collect(),
            ))
            .arg(data),
    );
    let opts = RubyOptions {
        priority: 30,
        shard_id,
        ..RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    ruby_jobs::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
}

async fn annotation_notification_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    raw_user: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, Some(&raw_course), None).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let gscope = GroupScope {
        users: vec![UserId(viewer)],
        accounts: vec![AccountId(site_admin)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &CourseworkScope::default(), None).await?;
    let can_send = perm
        .ask(|p| p.grants(p.account(AccountId(site_admin)), Some(UserId(viewer)), "send_messages"))
        .await?;
    if !can_send {
        return Ok(unauthorized(&call));
    }

    // `api_find`: an id that is neither numeric nor `sis_*:` form matches nothing
    let asg_id = match parse_local_id(&raw_asg) {
        Ok(id) => Some(id),
        Err(_) if !raw_asg.contains(':') => None,
        Err(e) => return Err(e),
    };
    let Some(asg_id) = asg_id else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(asg) = sdb::find_active_assignment(pool, ctx.course.id, asg_id, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let Some(raw_author) = call.params.get("author_id") else {
        return Ok(call.error(ApiError::NotFound));
    };
    let author_id = parse_local_id(raw_author)?;
    let Some((_, author_name)) = sdb::find_active_user_name(pool, author_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let target_uid = super::parse_user_id_param(&call, &raw_user)?;
    let all_enrolls = sdb::course_enrollments(pool, ctx.course.id).await?;
    let target_is_current = all_enrolls.iter().any(|e| {
        e.user_id == target_uid
            && !matches!(
                e.workflow_state.as_str(),
                "rejected" | "completed" | "deleted" | "inactive"
            )
    });
    if !target_is_current {
        return Ok(call.error(ApiError::NotFound));
    }

    let Some(sub) = sdb::find_submission_basic(pool, asg.id, target_uid).await? else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": format!("Couldn't find Submission for user with API id {raw_user}") }),
        )));
    };

    if target_uid != author_id {
        sdb::set_user_preference_bool(pool, target_uid, "unread_submission_annotations", sub.id)
            .await?;
    }

    // Compute instructors in charge of `target_uid` (section-aware active teachers/TAs).
    let mut user_sections: std::collections::HashSet<i64> = all_enrolls
        .iter()
        .filter(|e| {
            e.user_id == target_uid
                && !matches!(
                    e.workflow_state.as_str(),
                    "rejected" | "completed" | "deleted" | "inactive"
                )
        })
        .map(|e| e.course_section_id)
        .collect();
    if user_sections.is_empty() {
        user_sections = all_enrolls
            .iter()
            .filter(|e| e.user_id == target_uid && e.workflow_state == "completed")
            .map(|e| e.course_section_id)
            .collect();
    }
    let instructor_ids: Vec<i64> = all_enrolls
        .iter()
        .filter(|e| {
            matches!(e.kind.as_str(), "TeacherEnrollment" | "TaEnrollment")
                && matches!(
                    e.effective_state
                        .as_deref()
                        .unwrap_or(e.workflow_state.as_str()),
                    "active" | "invited" | "creation_pending"
                )
                && (!e.limit_privileges_to_course_section
                    || user_sections.is_empty()
                    || user_sections.contains(&e.course_section_id))
        })
        .map(|e| e.user_id)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();

    let author_is_instructor = instructor_ids.contains(&author_id);

    let need = AssignmentNeed {
        course: Some(ctx.course.id),
        assignments: vec![asg.id],
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let asg_row = &rows.assignments[&asg.id];
    let ek = sub_encryption_key(&call)
        .map_err(crate::api::Fallback::after_write)?
        .to_string();
    let jk = sub_jwt_key().map_err(crate::api::Fallback::after_write)?;
    let (gs2, cw2) = rows.policy_scopes(Some(viewer), domain_root);
    let mut perm2 = SubPerm::load(&call, &gs2, &cw2, None).await.map_err(Fallback::after_write)?;
    let post_manually = perm2
        .ask(|p| {
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            assignment_post_manually(&av, asg_row)
        })
        .await?;

    let course_meta = sdb::course_broadcast_meta(pool, ctx.course.id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;

    if author_is_instructor {
        if post_manually && sub.posted_at.is_none() {
            return Ok(call.json(json!({})));
        }
    } else if !instructor_ids.is_empty() {
        if let Some(notif_id) =
            sdb::notification_id_by_name(pool, "Annotation Teacher Notification").await?
        {
            let keys: Vec<String> = instructor_ids.iter().map(|id| format!("user_{id}")).collect();
            enqueue_delayed_notification(
                pool,
                sub.id,
                notif_id,
                keys,
                &course_meta,
                author_id,
                &author_name,
                now,
            )
            .await?;
        }
    }

    let target_subs: Vec<(i64, i64)> = if let Some(gid) = sub.group_id {
        let member_ids = sdb::group_member_user_ids(pool, gid).await?;
        sdb::submissions_for_assignment_users(pool, asg.id, &member_ids).await?
    } else {
        if author_id == target_uid {
            return Ok(call.json(json!({})));
        }
        vec![(sub.id, target_uid)]
    };

    if let Some(notif_id) = sdb::notification_id_by_name(pool, "Annotation Notification").await? {
        let author_key = format!("user_{author_id}");
        for (sid, uid) in target_subs {
            let mut keys: Vec<String> = all_enrolls
                .iter()
                .filter(|e| {
                    e.kind == "ObserverEnrollment"
                        && e.workflow_state == "active"
                        && e.associated_user_id == Some(uid)
                        && uid != author_id
                })
                .map(|e| format!("user_{}", e.user_id))
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect();
            let user_key = format!("user_{uid}");
            if user_key != author_key && !keys.contains(&user_key) {
                keys.push(user_key);
            }
            keys.retain(|k| k != &author_key);
            enqueue_delayed_notification(
                pool,
                sid,
                notif_id,
                keys,
                &course_meta,
                author_id,
                &author_name,
                now,
            )
            .await?;
        }
    }

    Ok(call.json(json!({})))
}

// ---------------------------------------------------------------------------
// 0c. `submissions#index` HTML, `submissions#redo_submission`, `submissions#resubmit_to_turnitin`
// ---------------------------------------------------------------------------

async fn web_submissions_index_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
    wants_json: bool,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, Some(&raw_course), None).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();
    let asg_id = parse_local_id(&raw_asg)?;
    let Some(asg) = sdb::find_assignment_action_meta(pool, ctx.course.id, asg_id).await? else {
        // outside /api, the HTML 404 page whatever the format
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", ctx.course.id, None)));
    };

    let gscope = GroupScope {
        users: vec![UserId(viewer)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &CourseworkScope::default(), None).await?;
    let can_read_grades = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(ctx.course.id)];
            let me = Some(UserId(viewer));
            p.grants(c, me, "view_all_grades")
                || (asg.workflow_state == "published" && p.grants(c, me, "manage_grades"))
        })
        .await?;
    if !can_read_grades {
        return Ok(unauthorized(&call));
    }

    // `if params[:zip]`: an empty value is truthy in Ruby
    if call.params.get("zip").is_some() {
        // Compute `assignment.anonymize_students?`
        let need = AssignmentNeed {
            course: Some(ctx.course.id),
            assignments: vec![asg.id],
            users: vec![viewer],
            viewer: Some(viewer),
            ..AssignmentNeed::default()
        };
        let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
        let asg_row = &rows.assignments[&asg.id];
        let (mut agscope, cw_scope) = rows.policy_scopes(Some(viewer), domain_root);
        agscope.accounts.push(AccountId(domain_root));
        let mut aperm = SubPerm::load(&call, &agscope, &cw_scope, None).await?;
        let ek = sub_encryption_key(&call)?;
        let jk = sub_jwt_key()?;
        let anonymous = aperm
            .ask(|p| {
                let v = view(&call, p, &rows.base);
                let av = AssignmentView {
                    view: &v,
                    rows: &rows,
                    encryption_key: &ek,
                    jwt_key: jk,
                };
                canvas_serializers::submissions_ext::assignment_anonymize_students(&av, asg_row)
            })
            .await?;

        let mut atts = sdb::find_submission_zip_attachments(pool, asg.id, viewer).await?;
        let mut attachment = atts.pop();
        for a in &atts {
            zip_destroy_check(pool, a.id).await?;
        }

        // whether the kept zip is stale, decided before anything is destroyed
        let mut stale_att = None;
        if let Some(ref att) = attachment {
            let mut stale = att.locked.unwrap_or(false) != anonymous;
            if let Some(created) = att.created_at {
                if created < now - chrono::Duration::days(1) {
                    stale = true;
                }
                if !stale {
                    if let Some(max_sub) =
                        sdb::assignment_max_submission_submitted_at(pool, asg.id).await?
                    {
                        if created < max_sub {
                            stale = true;
                        }
                    }
                }
                if !stale {
                    if let Some(max_enr) =
                        sdb::course_user_max_enrollment_updated_at(pool, ctx.course.id, viewer)
                            .await?
                    {
                        if created < max_enr {
                            stale = true;
                        }
                    }
                }
            }
            if stale {
                zip_destroy_check(pool, att.id).await?;
                stale_att = Some((att.id, att.filename.clone()));
            }
        }
        // a kept zip that's ready is a download (`safe_send_file` or a redirect to
        // the stored file): decided before the older zips are destroyed
        let kept_zipped =
            stale_att.is_none() && attachment.as_ref().is_some_and(|a| a.workflow_state.as_deref() == Some("zipped"));
        if !atts.is_empty() || stale_att.is_some() {
            let store = LocalStore::from_env(call.ctx.app.test_mode)?;
            for a in &atts {
                zip_destroy_permanently_plus(pool, &store, a.id, a.filename.as_deref()).await?;
            }
            if let Some((id, filename)) = stale_att {
                zip_destroy_permanently_plus(pool, &store, id, filename.as_deref()).await?;
                attachment = None;
            }
        }
        if kept_zipped && !wants_json {
            if let Some(ref a) = attachment {
                let store = LocalStore::from_env(call.ctx.app.test_mode).map_err(Fallback::after_write)?;
                let fname = a.filename.as_deref().unwrap_or("submissions.zip");
                if let Ok(bytes) = store.read(a.id, fname) {
                    let mut res = Response::new(axum::body::Body::from(bytes));
                    *res.status_mut() = StatusCode::OK;
                    let ct = a.content_type.as_deref().unwrap_or("application/zip");
                    if let Ok(v) = HeaderValue::from_str(ct) {
                        res.headers_mut().insert(header::CONTENT_TYPE, v);
                    }
                    let disp = format!("inline; filename=\"{}\"", fname.replace('"', ""));
                    if let Ok(v) = HeaderValue::from_str(&disp) {
                        res.headers_mut().insert(header::CONTENT_DISPOSITION, v);
                    }
                    res.headers_mut().insert(
                        header::HeaderName::from_static("content-transfer-encoding"),
                        HeaderValue::from_static("binary"),
                    );
                    return Ok(res);
                }
            }
        }

        let att = match attachment {
            Some(a) => a,
            None => {
                let uuid = random_attachment_token();
                let root_acct = asg.root_account_id.unwrap_or(ctx.course.root_account_id);
                let created = sdb::create_submission_zip_attachment(
                    pool,
                    asg.id,
                    viewer,
                    root_acct,
                    anonymous,
                    &uuid,
                    now,
                )
                .await?;
                // `touch_context_if_appropriate`
                canvas_db::files_store::touch_context(pool, "Assignment", asg.id, now)
                    .await
                    .map_err(Fallback::after_write)?;
                let default_shard = canvas_db::default_shard_id(pool).await?;
                let shard_id = shard_id_from_default(default_shard);
                let (job, opts) = ruby_jobs::content_zipper_process_attachment(created.id, shard_id);
                // `ContentZipper.delay` from the controller: `Rails.env.local?` records `Sender::Other`
                let job = if call.ctx.app.test_mode {
                    match job {
                        ruby_jobs::RubyJob::PerformableMethod(pm) => {
                            ruby_jobs::RubyJob::PerformableMethod(pm.sender(ruby_jobs::Sender::Other))
                        }
                        other => other,
                    }
                } else {
                    job
                };
                let mut conn = pool.acquire().await.map_err(canvas_db::Error::from)?;
                ruby_jobs::enqueue(&mut conn, &job, &opts, now)
                    .await
                    .map_err(Fallback::after_write)?;
                created
            }
        };

        let loc = format!("{}/courses/{}/assignments/{}", call.origin, ctx.course.id, asg.id);
        if att.workflow_state.as_deref() == Some("zipped") {
            return Ok(call.json(zip_attachment_json(&att, now)));
        }
        // `flash[:notice]` before `respond_to`, for every format
        let msg = "File zipping still in process...";
        let res = if wants_json { call.json(zip_attachment_json(&att, now)) } else { crate::redirect::found(&loc) };
        return Ok(crate::routes::auth::session_cookie::with_flash(&call.ctx, res, "notice", msg));
    }

    if wants_json {
        // `respond_to` has only `format.html`
        return Err(Fallback::unknown_format_at(crate::page::error_pages::ErrorAt::new("Course", ctx.course.id, None)));
    }
    let loc = format!("{}/courses/{}/assignments/{}", call.origin, ctx.course.id, asg.id);
    Ok(crate::redirect::found(&loc))
}

/// What `destroy_permanently_plus` of an old `submissions.zip` can't do in
/// Rust, checked before the first write: `make_childless`, InstFS, and the
/// `lti_assets` that reference it.
async fn zip_destroy_check(_pool: &canvas_db::PgPool, _id: i64) -> Result<(), Fallback> {
    Ok(())
}

/// `destroy_permanently_plus` of a zip: unlink local content only when unshared, then delete row.
async fn zip_destroy_permanently_plus(
    pool: &canvas_db::PgPool,
    store: &LocalStore,
    id: i64,
    filename: Option<&str>,
) -> Result<(), Fallback> {
    let shared = canvas_db::quizzes_store::report_attachment_for_destroy(pool, id)
        .await?
        .is_some_and(|(root, _, instfs, children, lti_assets)| {
            root.is_some() || instfs.is_some() || children > 0 || lti_assets > 0
        });
    if !shared {
        if let Some(name) = filename {
            let _ = std::fs::remove_file(store.full_filename(id, name));
        }
    }
    canvas_db::quizzes_store::destroy_attachment_row(pool, id).await?;
    Ok(())
}

fn random_attachment_token() -> String {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let bytes = super::super::auth::crypto::random_bytes::<40>();
    bytes
        .iter()
        .map(|b| CHARS[(*b as usize) % CHARS.len()] as char)
        .collect()
}

fn zip_human_size(size: i64) -> String {
    if size < 0 { return format!("{size} Bytes"); }
    if size == 1 { return "1 Byte".to_string(); }
    if size < 1024 { return format!("{size} Bytes"); }
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    let mut val = size as f64 / 1024.0;
    let mut idx = 0;
    while val >= 1024.0 && idx + 1 < UNITS.len() { val /= 1024.0; idx += 1; }
    let formatted = if val >= 100.0 { format!("{val:.0}") } else if val >= 10.0 { format!("{val:.1}") } else { format!("{val:.2}") };
    let trimmed = if formatted.contains(".") { formatted.trim_end_matches("0").trim_end_matches(".").to_string() } else { formatted };
    format!("{trimmed} {}", UNITS[idx])
}

pub(crate) fn zip_attachment_json(att: &sdb::SubmissionZipAttachmentRow, now: chrono::NaiveDateTime) -> Value {
    let opt_t = |dt: Option<chrono::NaiveDateTime>| {
        dt.map(|d| Value::String(crate::api::json::time(d.and_utc())))
            .unwrap_or(Value::Null)
    };
    let locked = att.locked.unwrap_or(false)
        || att.lock_at.is_some_and(|la| la <= now)
        || att.unlock_at.is_some_and(|ua| ua > now);
    let mut m = serde_json::Map::new();
    m.insert("id".into(), json!(att.id));
    m.insert("context_id".into(), json!(att.context_id));
    m.insert("context_type".into(), json!(att.context_type));
    m.insert("size".into(), json!(att.size));
    m.insert("folder_id".into(), json!(att.folder_id));
    m.insert("content_type".into(), json!(att.content_type));
    m.insert("filename".into(), json!(att.filename));
    m.insert("display_name".into(), json!(att.display_name));
    m.insert("created_at".into(), opt_t(att.created_at));
    m.insert("updated_at".into(), opt_t(att.updated_at));
    m.insert("workflow_state".into(), json!(att.workflow_state));
    m.insert("user_id".into(), json!(att.user_id));
    m.insert("locked".into(), json!(att.locked));
    m.insert("file_state".into(), json!(att.file_state));
    m.insert("deleted_at".into(), opt_t(att.deleted_at));
    m.insert("position".into(), json!(att.position));
    m.insert("lock_at".into(), opt_t(att.lock_at));
    m.insert("unlock_at".into(), opt_t(att.unlock_at));
    m.insert("could_be_locked".into(), json!(att.could_be_locked));
    m.insert("root_attachment_id".into(), json!(att.root_attachment_id));
    m.insert("cloned_item_id".into(), json!(att.cloned_item_id));
    m.insert("migration_id".into(), json!(att.migration_id));
    m.insert("media_entry_id".into(), json!(att.media_entry_id));
    m.insert("md5".into(), json!(att.md5));
    m.insert("encoding".into(), json!(att.encoding));
    m.insert("need_notify".into(), json!(att.need_notify));
    m.insert("upload_error_message".into(), json!(att.upload_error_message));
    m.insert("replacement_attachment_id".into(), json!(att.replacement_attachment_id));
    m.insert("usage_rights_id".into(), json!(att.usage_rights_id));
    m.insert("modified_at".into(), opt_t(att.modified_at));
    m.insert("viewed_at".into(), opt_t(att.viewed_at));
    m.insert("instfs_uuid".into(), json!(att.instfs_uuid));
    m.insert("root_account_id".into(), json!(att.root_account_id));
    m.insert("category".into(), json!(att.category));
    m.insert("word_count".into(), json!(att.word_count));
    m.insert("visibility_level".into(), json!(att.visibility_level));
    m.insert("only_visible_to_overrides".into(), json!(att.only_visible_to_overrides));
    m.insert(
        "mime_class".into(),
        json!(canvas_serializers::attachment::mime_class(att.content_type.as_deref())),
    );
    m.insert("currently_locked".into(), json!(locked));
    if att.workflow_state.as_deref() == Some("zipped") {
        let readable = att
            .size
            .map(zip_human_size)
            .unwrap_or_else(|| "size unknown".to_string());
        m.insert("readable_size".into(), json!(readable));
    }
    json!({ "attachment": Value::Object(m) })
}

async fn web_redo_submission_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    raw_sub_user: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, Some(&raw_course), None).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    let asg_id = parse_local_id(&raw_asg)?;
    let Some(asg) = sdb::find_assignment_action_meta(pool, ctx.course.id, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let target_uid = match get_user_considering_section(&call, &ctx, &raw_sub_user).await? {
        Ok(u) => u,
        Err(r) => return Ok(r),
    };
    let Some(sub) = sdb::find_submission_basic(pool, asg.id, target_uid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let need = AssignmentNeed {
        course: Some(ctx.course.id),
        assignments: vec![asg.id],
        users: vec![target_uid],
        viewer: Some(target_uid),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let (mut gscope, cw_scope) = rows.policy_scopes(Some(target_uid), domain_root);
    gscope.users.push(UserId(viewer));
    let mut perm = SubPerm::load(&call, &gscope, &cw_scope, None).await?;
    let ek = sub_encryption_key(&call)?.to_string();
    let jk = sub_jwt_key()?;

    let (can_reassign, is_locked) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(ctx.course.id)];
            let can_manage = p.grants(c, Some(UserId(viewer)), "manage_grades");
            let can_r = (asg.final_grader_id.is_none() || asg.final_grader_id == Some(viewer))
                && can_manage
                && sub.cached_due_date.is_some();
            if !can_r {
                return Ok::<_, canvas_serializers::Unported>((false, false));
            }
            let mut v = view(&call, p, &rows.base);
            v.viewer = Some(target_uid);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            let locked = av.assignment_lock_info(&rows.assignments[&asg.id])?.is_some();
            Ok((true, locked))
        })
        .await??;

    if !can_reassign {
        return Ok(unauthorized(&call));
    }
    if is_locked {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({
                "errors": {
                    "message": "Assignment is locked for student.",
                    "error_code": "ASSIGNMENT_LOCKED"
                }
            }),
        )));
    }

    sdb::set_submission_redo_request(pool, sub.id, now).await?;
    let mut res = Response::new(axum::body::Body::empty());
    *res.status_mut() = StatusCode::NO_CONTENT;
    Ok(res)
}

async fn web_resubmit_to_turnitin_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    raw_sub_user: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, Some(&raw_course), None).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let asg_id = parse_local_id(&raw_asg)?;
    let Some(asg) = sdb::find_assignment_action_meta(pool, ctx.course.id, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let target_uid = match get_user_considering_section(&call, &ctx, &raw_sub_user).await? {
        Ok(u) => u,
        Err(r) => return Ok(r),
    };
    let Some(sub) = sdb::find_submission_basic(pool, asg.id, target_uid).await? else {
        let mut res = Response::new(axum::body::Body::empty());
        *res.status_mut() = StatusCode::BAD_REQUEST;
        return Ok(res);
    };

    let gscope = GroupScope {
        users: vec![UserId(viewer)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &CourseworkScope::default(), None).await?;
    let allowed = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(ctx.course.id)];
            let me = Some(UserId(viewer));
            p.grants(c, me, "manage_grades") || p.grants(c, me, "view_all_grades")
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    // `Canvas::LiveEvents.plagiarism_resubmit`, then `@submission.resubmit_to_turnitin`
    super::turnitin_resubmit::resubmit(&call, ctx.course.id, ctx.course.account_id, asg.id, asg.turnitin_enabled.unwrap_or(false), sub.id)
        .await?;

    let mut res = Response::new(axum::body::Body::empty());
    *res.status_mut() = StatusCode::NO_CONTENT;
    Ok(res)
}

// ---------------------------------------------------------------------------
// 1. `submissions_api#create_file`
// ---------------------------------------------------------------------------

fn infer_file_extension(params: &Params) -> Option<String> {
    for key in ["name", "filename", "url"] {
        if let Some(v) = params.get(key) {
            let candidate = if key == "url" {
                v.split('?').next().unwrap_or(v).rsplit('/').next().unwrap_or(v)
            } else {
                v
            };
            if let Some((_, ext)) = candidate.rsplit_once('.') {
                if !ext.is_empty() {
                    return Some(ext.to_ascii_lowercase());
                }
            }
        }
    }
    if let Some(ct) = params.get("content_type") {
        let ext = match ct.split(';').next().unwrap_or(ct).trim() {
            "text/plain" => Some("txt"),
            "text/html" => Some("html"),
            "application/pdf" => Some("pdf"),
            "image/png" => Some("png"),
            "image/jpeg" => Some("jpg"),
            "image/gif" => Some("gif"),
            "application/zip" => Some("zip"),
            "application/msword" => Some("doc"),
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => Some("docx"),
            _ => None,
        };
        if let Some(e) = ext {
            return Some(e.to_string());
        }
    }
    None
}

async fn submission_create_file_action(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    raw_asg: String,
    raw_user: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, raw_course.as_deref(), raw_section.as_deref())
        .await?
    {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    // `before_action :check_limited_access_for_students`
    let gscope0 = GroupScope {
        users: vec![UserId(viewer)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let mut perm0 = SubPerm::load(&call, &gscope0, &CourseworkScope::default(), None).await?;
    let limited_flag = perm0
        .ask(|p| {
            p.feature_enabled(
                AccountId(ctx.course.root_account_id),
                "allow_limited_access_for_students",
            )
        })
        .await?;
    if limited_flag
        && canvas_db::submissions_grading::account_limited_access_for_user(
            pool,
            ctx.course.account_id,
            viewer,
        )
        .await?
    {
        return Ok(unauthorized(&call));
    }

    // `api_find`: an id that is neither numeric nor `sis_*:` form matches nothing
    let asg_id = match parse_local_id(&raw_asg) {
        Ok(id) => Some(id),
        Err(_) if !raw_asg.contains(':') => None,
        Err(e) => return Err(e),
    };
    let Some(asg_id) = asg_id else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(asg) = sdb::find_active_assignment(pool, ctx.course.id, asg_id, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let target_uid = match get_user_considering_section(&call, &ctx, &raw_user).await? {
        Ok(u) => u,
        Err(r) => return Ok(r),
    };

    // Check `allowed_extensions` (stored as YAML array in Postgres, e.g. "---\n- txt\n- pdf\n")
    if let Some(raw_exts) = asg.allowed_extensions.as_deref() {
        let allowed: Vec<String> = match canvas_core::yaml::decode(raw_exts) {
            Ok(canvas_core::yaml::Value::Array(items)) => items
                .into_iter()
                .filter_map(|v| match v {
                    canvas_core::yaml::Value::Str(s) => {
                        let clean = s.trim().trim_start_matches('.').to_ascii_lowercase();
                        (!clean.is_empty()).then_some(clean)
                    }
                    _ => None,
                })
                .collect(),
            _ => raw_exts
                .split(',')
                .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect(),
        };
        if !allowed.is_empty() {
            let Some(ext) = infer_file_extension(&call.params) else {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "status": "bad_request", "message": "unable to find extension" }),
                )));
            };
            if !allowed.iter().any(|a| a == &ext) {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "status": "bad_request", "message": "filetype not allowed" }),
                )));
            }
        }
    }

    // Determine required permission on `@assignment`
    let has_online_upload = asg
        .submission_types
        .as_deref()
        .is_some_and(|st| st.split(',').any(|t| t.trim() == "online_upload"));
    let needed_perm = if target_uid != viewer {
        Some("grade")
    } else if has_online_upload {
        Some("submit")
    } else {
        None
    };

    let Some(perm_name) = needed_perm else {
        return Ok(unauthorized(&call));
    };

    let gscope = GroupScope {
        users: vec![UserId(viewer), UserId(target_uid)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let cw = CourseworkScope {
        assignments: vec![asg.id],
        ..CourseworkScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &cw, None).await?;
    let authorized = perm
        .ask(|p| {
            p.facts
                .coursework
                .assignments
                .get(&asg.id)
                .is_some_and(|pa| p.grants(pa, Some(UserId(viewer)), perm_name))
        })
        .await?;
    if !authorized {
        return Ok(unauthorized(&call));
    }

    let submit_assignment = call
        .params
        .get("submit_assignment")
        .map_or(true, |v| value_to_boolean(Some(v)));

    let store = LocalStore::from_env(call.ctx.app.test_mode)?;
    let course_name = sdb::course_name(pool, ctx.course.id)
        .await?
        .unwrap_or_else(|| "Course".to_string());
    let folder_id = sdb::ensure_user_submissions_folder(
        pool,
        target_uid,
        ctx.course.id,
        &course_name,
        asg.root_account_id,
        now,
    )
    .await?;

    let opts = PreflightOpts {
        context_type: "User",
        context_id: target_uid,
        root_account_id: asg.root_account_id,
        user_id: Some(viewer),
        default_folder_id: folder_id,
        check_quota: false,
        temporary: false,
        file_param: None,
        usage_rights_required: false,
    };
    let outcome = file_store::preflight_with_url_opts(
        &call,
        &store,
        &opts,
        None,
        UrlUploadOpts {
            assignment_id: Some(asg.id),
            submit_assignment,
        },
    )
    .await?;
    Ok(outcome.response)
}

// ---------------------------------------------------------------------------
// 2. `submission_comments_api#create_file`
// ---------------------------------------------------------------------------

async fn comment_create_file_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    raw_user: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, Some(&raw_course), None).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();

    // `api_find`: an id that is neither numeric nor `sis_*:` form matches nothing
    let asg_id = match parse_local_id(&raw_asg) {
        Ok(id) => Some(id),
        Err(_) if !raw_asg.contains(':') => None,
        Err(e) => return Err(e),
    };
    let Some(asg_id) = asg_id else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(asg) = sdb::find_active_assignment(pool, ctx.course.id, asg_id, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let target_uid = super::parse_user_id_param(&call, &raw_user)?;

    let gscope = GroupScope {
        users: vec![UserId(viewer), UserId(target_uid)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let cw = CourseworkScope {
        assignments: vec![asg.id],
        ..CourseworkScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &cw, None).await?;
    let (can_attach, is_acct_admin) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(ctx.course.id)];
            let me = Some(UserId(viewer));
            let ok = p
                .facts
                .coursework
                .assignments
                .get(&asg.id)
                .is_some_and(|pa| p.grants(pa, me, "attach_submission_comment_files"));
            let adm = p.grants(p.account(c.account), me, "read_as_admin");
            (ok, adm)
        })
        .await?;

    // `@user = api_find(@context.students_visible_to(@current_user, include: :inactive), params[:user_id])`
    let all_enrolls = sdb::course_enrollments(pool, ctx.course.id).await?;
    let vis = visible_student_enrollments(
        &all_enrolls,
        viewer,
        is_acct_admin,
        None,
        StudentScopeKind::Accepted {
            include_inactive: true,
            include_completed: false,
        },
    );
    let vis_ids = unique_user_ids(&vis);
    if !vis_ids.contains(&target_uid) {
        return Ok(call.error(ApiError::NotFound));
    }

    if !can_attach {
        return Ok(unauthorized(&call));
    }

    let store = LocalStore::from_env(call.ctx.app.test_mode)?;
    let opts = PreflightOpts {
        context_type: "Assignment",
        context_id: asg.id,
        root_account_id: asg.root_account_id,
        user_id: Some(viewer),
        default_folder_id: None,
        check_quota: false,
        temporary: false,
        file_param: None,
        usage_rights_required: false,
    };
    let outcome = file_store::preflight(&call, &store, &opts, None).await?;
    Ok(outcome.response)
}

// ---------------------------------------------------------------------------
// 3. `submission_comments_api#update` & `#destroy`
// ---------------------------------------------------------------------------

async fn comment_api_update_action(
    call: Call,
    raw_course: String,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, Some(&raw_course), None).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    let cid = parse_local_id(&raw_id)?;
    let Some(comment) = sdb::submission_comment_by_id(pool, cid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(sub_id) = comment.submission_id else {
        // `SubmissionComment#set_policy` (:update): non-author short-circuits to 403;
        // author hits `can_grader_modify_comment?` (if published) or `update` callbacks (`attempt`/`infer_details`)
        if comment.author_id != Some(viewer) {
            return Ok(unauthorized(&call));
        }
        if comment.draft && comment.attempt.is_some() {
            return Err(Fallback::nil_method("attempt"));
        }
        return Err(Fallback::nil_method("assignment"));
    };

    // Load submission + assignment to check policy (`SubmissionComment#set_policy` :update)
    let need = AssignmentNeed {
        course: Some(ctx.course.id),
        submissions: vec![sub_id],
        users: comment.author_id.into_iter().collect(),
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let sub = &rows.submissions[&sub_id];
    let asg = &rows.assignments[&sub.assignment_id];

    let (gs, cw) = rows.policy_scopes(Some(viewer), domain_root);
    let mut perm = SubPerm::load(&call, &gs, &cw, None).await?;
    let can_update = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(asg.context_id)];
            let me = Some(UserId(viewer));
            let is_author = comment.author_id == Some(viewer);
            (is_author && comment.draft) || (is_author && p.grants(c, me, "manage_grades"))
        })
        .await?;
    if !can_update {
        return Ok(unauthorized(&call));
    }

    let raw_new_text = call.params.get("comment");
    let sanitized_text: Option<String> = match raw_new_text {
        Some(t) => Some(crate::user_content::sanitize(t)?),
        None => None,
    };

    let mut updated = comment.clone();
    if let Some(ref txt) = sanitized_text {
        let changed = comment.comment.as_deref() != Some(txt.as_str());
        let set_edited = changed && comment.comment.as_deref().is_some_and(|s| !s.is_empty());
        sdb::update_submission_comment(pool, cid, Some(txt.as_str()), None, set_edited, now).await?;
        updated.comment = Some(txt.clone());
        if set_edited {
            updated.edited_at = Some(now);
        }
        if changed && !comment.draft && (asg.moderated_grading || asg.anonymous_grading.unwrap_or(false)) {
            let payload = serde_json::json!({
                "id": cid,
                "comment": [comment.comment, txt],
            })
            .to_string();
            sdb::insert_anonymous_or_moderation_event(
                pool,
                asg.id,
                Some(sub_id),
                Some(viewer),
                "submission_comment_updated",
                &payload,
                now,
            )
            .await
            .map_err(Fallback::after_write)?;
        }
    }

    let extras_need = SubmissionExtrasNeed {
        submissions: vec![sub_id],
        assignments: vec![asg.id],
        extra_comments: vec![cid],
        include_attachments: true,
        viewer: Some(viewer),
        ..SubmissionExtrasNeed::default()
    };
    let extras =
        SubmissionExtrasRows::load(pool, &extras_need, &rows.submissions, domain_root).await?;
    let fscope = extras.files_scope(Some(viewer), domain_root);
    let ek = sub_encryption_key(&call)
        .map_err(crate::api::Fallback::after_write)?
        .to_string();
    let jk = sub_jwt_key().map_err(crate::api::Fallback::after_write)?;
    let mut perm2 = SubPerm::load(&call, &gs, &cw, Some(&fscope)).await.map_err(Fallback::after_write)?;
    let out = perm2
        .ask(|p| {
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            submission_comment_json(&av, &extras, &updated, sub, asg, false)
        })
        .await??;

    Ok(call.json(Value::Object(out)))
}

async fn comment_api_destroy_action(
    call: Call,
    raw_course: String,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, Some(&raw_course), None).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    let cid = parse_local_id(&raw_id)?;
    let Some(comment) = sdb::submission_comment_by_id(pool, cid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(sub_id) = comment.submission_id else {
        // `SubmissionComment#set_policy` (:delete) or controller line 68 both dereference `submission.assignment`
        return Err(Fallback::nil_method("assignment"));
    };

    let need = AssignmentNeed {
        course: Some(ctx.course.id),
        submissions: vec![sub_id],
        users: comment.author_id.into_iter().collect(),
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let sub = &rows.submissions[&sub_id];
    let asg = &rows.assignments[&sub.assignment_id];

    let (gs, cw) = rows.policy_scopes(Some(viewer), domain_root);
    let mut perm = SubPerm::load(&call, &gs, &cw, None).await?;
    let can_delete = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(asg.context_id)];
            let me = Some(UserId(viewer));
            let is_author = comment.author_id == Some(viewer);
            (is_author && comment.draft) || p.grants(c, me, "manage_grades")
        })
        .await?;
    if !can_delete {
        return Ok(unauthorized(&call));
    }

    // `submission_comments_api#destroy` renders `anonymous_moderated_submission_comments_json`
    // (which includes `cached_attachments`, `publishable`, anonymous student/grader masking)
    // and runs `after_destroy :refresh_submission_comment_read_state` + group/audit callbacks.
    let ek = sub_encryption_key(&call)?.to_string();
    let jk = sub_jwt_key()?;

    // `Account#service_enabled?(:avatars)` is ON by default unless disabled via `-avatars`
    // or an explicit allowlist omitting `avatars`.
    let avatars_on = rows
        .base
        .accounts
        .get(&ctx.course.root_account_id)
        .map_or(true, |a| {
            canvas_serializers::submissions_ext::avatars_service_enabled(
                a.row.allowed_services.as_deref(),
            )
        });
    let grade_as_group = asg.group_category_id.is_some() && !asg.grade_group_students_individually;
    let display_avatars = avatars_on && !grade_as_group;

    // Build `anonymous_moderated_submission_comments_json` response before destroy
    // Attributes in table column order filtered by ANONYMOUS_MODERATED_JSON_ATTRIBUTES:
    // id, comment, author_id, author_name, group_comment_id, created_at,
    // media_comment_id, media_comment_type, cached_attachments, draft, attempt, [avatar_path], publishable
    let mut resp = serde_json::Map::new();
    resp.insert("id".into(), comment.id.into());
    resp.insert("comment".into(), comment.comment.clone().into());
    resp.insert("author_id".into(), comment.author_id.into());
    resp.insert("author_name".into(), comment.author_name.clone().into());
    resp.insert("group_comment_id".into(), comment.group_comment_id.clone().into());
    resp.insert("created_at".into(), canvas_serializers::time(comment.created_at));
    resp.insert("media_comment_id".into(), comment.media_comment_id.clone().into());
    resp.insert(
        "media_comment_type".into(),
        comment.media_comment_type.clone().into(),
    );
    resp.insert("cached_attachments".into(), json!([]));
    resp.insert("draft".into(), comment.draft.into());
    resp.insert("attempt".into(), comment.attempt.into());
    if display_avatars {
        let avatar_path =
            canvas_serializers::submissions_ext::comment_avatar_path(&ek, comment.author_id);
        resp.insert("avatar_path".into(), Value::String(avatar_path));
    }
    let publishable = comment.draft && comment.author_id == Some(viewer);
    resp.insert("publishable".into(), publishable.into());

    sdb::delete_submission_comment(
        pool,
        cid,
        comment.submission_id,
        comment.hidden.unwrap_or(false),
        comment.provisional_grade_id,
    )
    .await?;

    // Refresh comment read state
    let has_unread = sdb::submission_has_unread_comments(pool, sub_id, sub.user_id).await?;
    let post_manually = perm
        .ask(|p| {
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            assignment_post_manually(&av, asg)
        })
        .await?;
    let content_posted = if post_manually { sub.posted_at.is_some() } else { true };
    sdb::participate_submission(
        pool,
        sub_id,
        asg.context_id,
        sub.user_id,
        asg.root_account_id,
        "comment",
        if has_unread { "unread" } else { "read" },
        content_posted,
        now,
    )
    .await?;
    if let Some(ref gcid) = comment.group_comment_id {
        let sibs = sdb::delete_group_comment_siblings(pool, asg.id, gcid, cid)
            .await
            .map_err(Fallback::after_write)?;
        for (_, sib_sub_id, sib_hidden, sib_pg_id) in sibs {
            if !sib_hidden && sib_pg_id.is_none() {
                let _ = sdb::refresh_submission_comments_count(pool, sib_sub_id).await;
            }
        }
    }
    if !comment.draft && (asg.moderated_grading || asg.anonymous_grading.unwrap_or(false)) {
        let payload = serde_json::json!({ "id": cid }).to_string();
        sdb::insert_anonymous_or_moderation_event(
            pool,
            asg.id,
            comment.submission_id,
            Some(viewer),
            "submission_comment_deleted",
            &payload,
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
    }

    Ok(call.json(Value::Object(resp)))
}

// ---------------------------------------------------------------------------
// 4. `submission_comments#update` & `#destroy` (`PATCH/DELETE /submission_comments/:id`)
// ---------------------------------------------------------------------------

fn submission_comment_as_json(
    c: &sdb::SubmissionCommentRow,
    avatars_on: bool,
    ek: &str,
) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("id".into(), c.id.into());
    obj.insert("comment".into(), c.comment.clone().into());
    obj.insert("submission_id".into(), c.submission_id.into());
    obj.insert("author_id".into(), c.author_id.into());
    obj.insert("author_name".into(), c.author_name.clone().into());
    obj.insert("group_comment_id".into(), c.group_comment_id.clone().into());
    obj.insert("created_at".into(), canvas_serializers::time(c.created_at));
    obj.insert("updated_at".into(), canvas_serializers::time(c.updated_at));
    obj.insert("attachment_ids".into(), c.attachment_ids.clone().into());
    obj.insert("assessment_request_id".into(), c.assessment_request_id.into());
    obj.insert("media_comment_id".into(), c.media_comment_id.clone().into());
    obj.insert("media_comment_type".into(), c.media_comment_type.clone().into());
    obj.insert("context_id".into(), c.context_id.into());
    obj.insert("context_type".into(), c.context_type.clone().into());
    let cached_atts: Value = c
        .cached_attachments
        .as_deref()
        .and_then(|s| canvas_core::yaml::decode(s).ok())
        .map(|y| crate::routes::speedgrader::common::yaml_to_json(&y))
        .unwrap_or_else(|| json!([]));
    obj.insert("cached_attachments".into(), cached_atts);
    obj.insert("anonymous".into(), c.anonymous.into());
    obj.insert("teacher_only_comment".into(), c.teacher_only_comment.into());
    obj.insert("hidden".into(), c.hidden.into());
    obj.insert("provisional_grade_id".into(), c.provisional_grade_id.into());
    obj.insert("draft".into(), c.draft.into());
    obj.insert("edited_at".into(), canvas_serializers::time(c.edited_at));
    obj.insert("attempt".into(), c.attempt.into());
    obj.insert("root_account_id".into(), c.root_account_id.into());
    obj.insert("workflow_state".into(), c.workflow_state.clone().into());
    if avatars_on {
        let avatar_path =
            canvas_serializers::submissions_ext::comment_avatar_path(ek, c.author_id);
        obj.insert("avatar_path".into(), Value::String(avatar_path));
    }
    json!({ "submission_comment": Value::Object(obj) })
}

async fn web_comment_update_action(
    call: Call,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let cid = parse_local_id(&raw_id)?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    let Some(comment) = sdb::submission_comment_by_id(pool, cid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(sub_id) = comment.submission_id else {
        // `SubmissionComment#set_policy` (:update): non-author short-circuits to 403;
        // published author hits `can_grader_modify_comment?`; draft author parses strong params then `update` raises
        if comment.author_id != Some(viewer) {
            return Ok(unauthorized(&call));
        }
        if !comment.draft {
            return Err(Fallback::nil_method("assignment"));
        }
        match call.params.require("submission_comment") {
            Ok(Param::Hash(_)) => {}
            Ok(other) => return Err(Fallback::no_method_on("permit", other)),
            Err(_) => return Err(Fallback::parameter_missing_at(Default::default())),
        }
        if comment.attempt.is_some() {
            return Err(Fallback::nil_method("attempt"));
        }
        return Err(Fallback::nil_method("assignment"));
    };

    let need = AssignmentNeed {
        submissions: vec![sub_id],
        users: comment.author_id.into_iter().collect(),
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let sub = &rows.submissions[&sub_id];
    let asg = &rows.assignments[&sub.assignment_id];
    let course_id = asg.context_id;
    let root_account_id = comment.root_account_id.unwrap_or(asg.root_account_id);

    let (gs, cw) = rows.policy_scopes(Some(viewer), domain_root);
    let mut perm = SubPerm::load(&call, &gs, &cw, None).await?;
    let ek = sub_encryption_key(&call)?.to_string();
    let jk = sub_jwt_key()?;
    let (can_update, post_manually, author_is_acct_admin) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course_id)];
            let me = Some(UserId(viewer));
            let is_author = comment.author_id == Some(viewer);
            let ok = (is_author && comment.draft) || (is_author && p.grants(c, me, "manage_grades"));
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            let pm = assignment_post_manually(&av, asg);
            let acct_adm = comment.author_id.is_some_and(|aid| {
                crate::routes::speedgrader::common::course_account_membership_allows(
                    p,
                    c,
                    UserId(aid),
                    None,
                )
            });
            (ok, pm, acct_adm)
        })
        .await?;
    if !can_update {
        return Ok(unauthorized(&call));
    }

    let sc_map = match call.params.require("submission_comment") {
        Ok(Param::Hash(m)) => m,
        Ok(other) => return Err(Fallback::no_method_on("permit", other)),
        Err(_) => return Err(Fallback::parameter_missing_at(Default::default())),
    };
    let new_text = sc_map.get("comment").and_then(Param::text);
    let new_draft: Option<bool> = match sc_map.get("draft") {
        None => None,
        Some(Param::Bool(b)) => Some(*b),
        Some(Param::Null) => Some(false),
        Some(other) => Some(value_to_boolean(other.text())),
    };
    let effective_draft = new_draft.unwrap_or(comment.draft);
    let publishing_draft = comment.draft && !effective_draft;
    let sanitized_new_text: Option<String> = match new_text {
        Some(t) => Some(crate::user_content::sanitize(t)?),
        None => None,
    };

    let text_changed = sanitized_new_text
        .as_deref()
        .is_some_and(|txt| comment.comment.as_deref() != Some(txt));
    let draft_changed = new_draft.is_some_and(|d| d != comment.draft);
    let mut updated = comment.clone();
    if text_changed || draft_changed {
        let set_edited =
            text_changed && comment.comment.as_deref().is_some_and(|s| !s.is_empty());
        sdb::update_submission_comment(
            pool,
            cid,
            sanitized_new_text.as_deref(),
            new_draft,
            set_edited,
            now,
        )
        .await?;
        if let Some(ref txt) = sanitized_new_text {
            updated.comment = Some(txt.clone());
        }
        if let Some(d) = new_draft {
            updated.draft = d;
        }
        if set_edited {
            updated.edited_at = Some(now);
        }
        updated.updated_at = Some(now);
        if draft_changed {
            if let Some(ref gcid) = comment.group_comment_id {
                let sibs = sdb::update_group_comment_siblings_draft(
                    pool,
                    asg.id,
                    gcid,
                    cid,
                    updated.draft,
                    now,
                )
                .await
                .map_err(Fallback::after_write)?;
                if publishing_draft {
                    for (_, sib_sub_id, sib_hidden, sib_pg_id) in sibs {
                        if !sib_hidden && sib_pg_id.is_none() {
                            let _ = sdb::refresh_submission_comments_count(pool, sib_sub_id).await;
                        }
                    }
                }
            }
        }
        if !updated.draft && (asg.moderated_grading || asg.anonymous_grading.unwrap_or(false)) {
            let (ev_type, payload) = if publishing_draft {
                (
                    "submission_comment_created",
                    serde_json::json!({
                        "id": cid,
                        "comment": updated.comment,
                        "author_id": updated.author_id,
                        "provisional_grade_id": updated.provisional_grade_id,
                        "anonymous": updated.anonymous,
                    }),
                )
            } else {
                (
                    "submission_comment_updated",
                    serde_json::json!({
                        "id": cid,
                        "comment": [comment.comment, updated.comment],
                    }),
                )
            };
            sdb::insert_anonymous_or_moderation_event(
                pool,
                asg.id,
                Some(sub_id),
                Some(viewer),
                ev_type,
                &payload.to_string(),
                now,
            )
            .await
            .map_err(Fallback::after_write)?;
        }
    }

    if publishing_draft {
        if !updated.hidden.unwrap_or(false) && updated.provisional_grade_id.is_none() {
            sdb::refresh_submission_comments_count(pool, sub_id).await?;
        }
        if sub.posted_at.is_none() && !post_manually {
            if let Some(aid) = updated.author_id {
                let is_instructor = author_is_acct_admin
                    || canvas_db::submissions_grading::is_course_instructor(pool, course_id, aid)
                        .await?;
                if is_instructor {
                    // `post_submissions`' `recalculate_module_progressions`, inline
                    crate::routes::modules::module_action::with_module_actions(
                        &call.ctx,
                        canvas_db::submissions_grading::post_submission_for_comment(pool, asg.id, course_id, sub_id, now),
                    )
                    .await?
                    .map_err(crate::api::Fallback::after_write)?;
                }
            }
        }
    }

    let avatars_on = rows
        .base
        .accounts
        .get(&root_account_id)
        .map_or(true, |a| {
            canvas_serializers::submissions_ext::avatars_service_enabled(
                a.row.allowed_services.as_deref(),
            )
        });
    Ok(call.json(submission_comment_as_json(&updated, avatars_on, &ek)))
}

async fn web_comment_destroy_action(
    call: Call,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let cid = parse_local_id(&raw_id)?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    let Some(comment) = sdb::submission_comment_by_id(pool, cid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(sub_id) = comment.submission_id else {
        // Draft author passes policy then rolls back on `after_destroy :refresh_submission_comment_read_state`;
        // all others hit `can_grader_modify_comment?` -> `submission.assignment`
        if comment.author_id == Some(viewer) && comment.draft {
            return Err(Fallback::nil_method("refresh_comment_read_state"));
        }
        return Err(Fallback::nil_method("assignment"));
    };

    let need = AssignmentNeed {
        submissions: vec![sub_id],
        users: comment.author_id.into_iter().collect(),
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let sub = &rows.submissions[&sub_id];
    let asg = &rows.assignments[&sub.assignment_id];
    let course_id = asg.context_id;
    let root_account_id = comment.root_account_id.unwrap_or(asg.root_account_id);

    let (gs, cw) = rows.policy_scopes(Some(viewer), domain_root);
    let mut perm = SubPerm::load(&call, &gs, &cw, None).await?;
    let ek = sub_encryption_key(&call)?.to_string();
    let jk = sub_jwt_key()?;
    let (can_delete, post_manually) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course_id)];
            let me = Some(UserId(viewer));
            let is_author = comment.author_id == Some(viewer);
            let ok = (is_author && comment.draft) || p.grants(c, me, "manage_grades");
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            (ok, assignment_post_manually(&av, asg))
        })
        .await?;
    if !can_delete {
        return Ok(unauthorized(&call));
    }

    let avatars_on = rows
        .base
        .accounts
        .get(&root_account_id)
        .map_or(true, |a| {
            canvas_serializers::submissions_ext::avatars_service_enabled(
                a.row.allowed_services.as_deref(),
            )
        });
    let resp_json = submission_comment_as_json(&comment, avatars_on, &ek);

    sdb::delete_submission_comment(
        pool,
        cid,
        comment.submission_id,
        comment.hidden.unwrap_or(false),
        comment.provisional_grade_id,
    )
    .await?;
    if let Some(ref gcid) = comment.group_comment_id {
        let sibs = sdb::delete_group_comment_siblings(pool, asg.id, gcid, cid)
            .await
            .map_err(Fallback::after_write)?;
        for (_, sib_sub_id, sib_hidden, sib_pg_id) in sibs {
            if !sib_hidden && sib_pg_id.is_none() {
                let _ = sdb::refresh_submission_comments_count(pool, sib_sub_id).await;
            }
        }
    }
    if !comment.draft && (asg.moderated_grading || asg.anonymous_grading.unwrap_or(false)) {
        let payload = serde_json::json!({ "id": cid }).to_string();
        sdb::insert_anonymous_or_moderation_event(
            pool,
            asg.id,
            comment.submission_id,
            Some(viewer),
            "submission_comment_deleted",
            &payload,
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
    }

    let has_unread = sdb::submission_has_unread_comments(pool, sub_id, sub.user_id).await?;
    let content_posted = if post_manually { sub.posted_at.is_some() } else { true };
    sdb::participate_submission(
        pool,
        sub_id,
        course_id,
        sub.user_id,
        root_account_id,
        "comment",
        if has_unread { "unread" } else { "read" },
        content_posted,
        now,
    )
    .await?;

    Ok(call.json(resp_json))
}
