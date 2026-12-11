//! Quiz submissions, events, extensions, submission questions, and outstanding
//! submissions API routes:
//! - `POST/GET /api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions/{id}/events`
//! - `GET /api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions`
//! - `GET /api/v1/courses/{course_id}/quizzes/{quiz_id}/submission`
//! - `GET /api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions/{id}`
//! - `GET /api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions/{id}/time`
//! - `POST /api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions/{id}/complete`
//! - `POST /api/v1/courses/{course_id}/quizzes/{quiz_id}/extensions`
//! - `POST /api/v1/courses/{course_id}/quiz_extensions`
//! - `GET /api/v1/quiz_submissions/{quiz_submission_id}/questions`
//! - `GET /api/v1/quiz_submissions/{quiz_submission_id}/questions/{id}/formatted_answer`
//! - `PUT /api/v1/quiz_submissions/{quiz_submission_id}/questions/{id}/{flag,unflag}`
//! - `GET /api/v1/courses/{course_id}/quizzes/{quiz_id}/outstanding_quiz_submissions`
//!
//! Security: students can ONLY read/update/complete their own submissions and
//! never see another student's submission, questions, or quiz logs.

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_core::yaml;
use canvas_db::quizzes_store::{self as qdb, QuizOverrideRow, QuizRow, QuizSubmissionRow};
use canvas_db::feature_flags::ContextRef;
use serde_json::{Map, Value, json};

use super::super::assignments::{CwPerm, jwt_encryption_key};
use super::super::courses::{
    Outcome, Perm, accept_language, english, english_context, find_course, require_user,
    ruby_array, unauthorized, view,
};
use super::common::{
    QuizJsonOpts, decode_yaml_json, eval_course_perms, eval_quiz_rights, feature_enabled,
    fmt_time, json_to_yaml, load_course_perm, load_observer_context,
    load_quiz_submission_for_attempt, load_submitted_attempts, parse_id, parse_iso8601_utc,
    quiz_submission_grants_right, quiz_visible_to_user, rewrite_question_html, serialize_question_json,
    serialize_quiz_json, serialize_quiz_submission_json,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};

fn status_symbol(status: StatusCode) -> &'static str {
    match status {
        StatusCode::BAD_REQUEST => "bad_request",
        StatusCode::UNAUTHORIZED => "unauthorized",
        StatusCode::FORBIDDEN => "forbidden",
        StatusCode::NOT_FOUND => "not_found",
        StatusCode::CONFLICT => "conflict",
        // (Rack 3.1 names 422 `unprocessable_content`)
        StatusCode::UNPROCESSABLE_ENTITY => "unprocessable_content",
        _ => "error",
    }
}

/// `reject!` / a service error: a `RequestError`, rendered status first.
fn reject_json(call: &Call, status: StatusCode, msg: &str) -> Response {
    call.enc.render(
        status,
        json!({ "status": status_symbol(status), "message": msg }),
    )
}

fn param_to_json(p: &Param) -> Value {
    match p {
        Param::Null => Value::Null,
        Param::Bool(b) => Value::Bool(*b),
        Param::Str(s) => Value::String(s.clone()),
        Param::Num(n) => n
            .parse::<i64>()
            .map(|i| Value::Number(i.into()))
            .or_else(|_| {
                n.parse::<f64>()
                    .ok()
                    .and_then(serde_json::Number::from_f64)
                    .map(Value::Number)
                    .ok_or(())
            })
            .unwrap_or_else(|_| Value::String(n.clone())),
        Param::List(arr) => Value::Array(arr.iter().map(param_to_json).collect()),
        Param::Hash(h) => {
            let mut m = Map::new();
            for (k, v) in h {
                m.insert(k.clone(), param_to_json(v));
            }
            Value::Object(m)
        }
    }
}

fn value_to_bool(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64() == Some(1),
        Some(Value::String(s)) => matches!(s.as_str(), "true" | "1" | "t" | "yes" | "on"),
        _ => false,
    }
}

fn random_hex_token() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("OS randomness");
    let mut out = String::with_capacity(64);
    for byte in b {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

async fn resolve_quiz_submission(
    pool: &canvas_db::PgPool,
    quiz_id: Option<i64>,
    raw_id: &str,
    me: Option<i64>,
    exclude_settings_only: bool,
) -> Result<Option<QuizSubmissionRow>, Fallback> {
    let trimmed = raw_id.strip_suffix(".json").unwrap_or(raw_id);
    if trimmed == "self" {
        let (Some(qid), Some(uid)) = (quiz_id, me) else {
            return Ok(None);
        };
        Ok(qdb::find_quiz_submission_for_user(pool, qid, uid, exclude_settings_only).await?)
    } else {
        let Some(qsid) = parse_id(raw_id)? else {
            return Ok(None);
        };
        Ok(qdb::find_quiz_submission(pool, quiz_id, qsid, exclude_settings_only).await?)
    }
}

// ============================================================================
// Quiz Submission Events (`POST`/`GET .../submissions/{id}/events`)
// ============================================================================

pub async fn events_create(
    State(app): State<AppState>,
    Path((course_id, quiz_id, submission_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        events_create_action(call, course_id, quiz_id, submission_id, lang)
    })
    .await
}

pub async fn events_index(
    State(app): State<AppState>,
    Path((course_id, quiz_id, submission_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        events_index_action(call, course_id, quiz_id, submission_id, lang)
    })
    .await
}

async fn events_create_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    raw_sub_id: String,
    lang: Option<String>,
) -> Outcome {
    // Note: `skip_before_action :require_user, only: :create`
    english(&call, lang.as_deref()).await?;

    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let Some(qs) = resolve_quiz_submission(pool, Some(quiz.id), &raw_sub_id, me, true).await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };

    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;
    let now = call.ctx.clock.now_naive();
    let timer_autosubmit_disabled = quiz.disable_timer_autosubmission
        && feature_enabled(
            &call,
            ContextRef::Account(course.root_account_id),
            "timer_without_autosubmission",
        )
        .await?;

    let allowed = quiz_submission_grants_right(
        pool,
        &course,
        &quiz,
        &qs,
        &rights,
        &cp,
        me,
        now,
        timer_autosubmit_disabled,
        "record_events",
    )
    .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    if let Some(Param::List(events)) = call.params.value("quiz_submission_events") {
        let attempt = qs.attempt.unwrap_or(1);
        for ev in events {
            let Param::Hash(obj) = ev else { continue };
            let Some(ev_type) = obj.get("event_type").and_then(Param::text) else {
                continue;
            };
            let client_ts = obj
                .get("client_timestamp")
                .and_then(Param::text)
                .and_then(parse_iso8601_utc);
            let ev_data_json = match obj.get("event_data") {
                None | Some(Param::Null) => None,
                Some(p) => {
                    let jv = param_to_json(p);
                    serde_json::to_string(&jv).ok().map(|j| crate::api::json::escape_html_entities(&j))
                }
            };
            qdb::insert_quiz_submission_event(
                pool,
                qs.id,
                attempt,
                ev_type,
                ev_data_json.as_deref(),
                client_ts,
                qs.root_account_id.or(quiz.root_account_id),
                now,
            )
            .await?;
        }
    }

    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn events_index_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    raw_sub_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let Some(qs) = resolve_quiz_submission(pool, Some(quiz.id), &raw_sub_id, me, true).await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };

    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;
    let now = call.ctx.clock.now_naive();

    let can_view_log = quiz_submission_grants_right(
        pool, &course, &quiz, &qs, &rights, &cp, me, now, false, "view_log",
    )
    .await?;
    if !can_view_log {
        return Ok(unauthorized(&call));
    }

    if !feature_enabled(&call, ContextRef::Course(course.id), "quiz_log_auditing").await? {
        return Ok(reject_json(
            &call,
            StatusCode::BAD_REQUEST,
            "quiz log auditing must be enabled",
        ));
    }

    let qs = if let Some(raw_att) = call.params.get("attempt").filter(|s| !s.trim().is_empty()) {
        let req_att = raw_att.trim().parse::<i32>().unwrap_or(-1);
        if qs.attempt != Some(req_att) {
            match load_quiz_submission_for_attempt(pool, &qs, req_att).await? {
                Some((_, hist_qs)) => hist_qs,
                None => return Ok(call.error(ApiError::NotFound)),
            }
        } else {
            qs
        }
    } else {
        qs
    };

    let attempt = qs.attempt.unwrap_or(1);
    // `created_at > :started_at` matches nothing while `started_at` is nil
    // (an older attempt's comes from its version)
    let events = match qs.started_at {
        Some(started_at) => qdb::list_quiz_submission_events(pool, qs.id, attempt, started_at).await?,
        None => Vec::new(),
    };

    let Some(page) = Page::from_params(&call.params, events.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let mut out = Vec::new();
    for e in page.slice(&events) {
        let edata = match e.event_data.as_deref() {
            None => Value::Null,
            Some(raw) if raw.trim().is_empty() => Value::Null,
            Some(raw) => serde_json::from_str::<Value>(raw)
                .ok()
                .unwrap_or_else(|| decode_yaml_json(Some(raw)).ok().flatten().unwrap_or(Value::Null)),
        };
        out.push(json!({
            "id": e.id.to_string(),
            "event_type": e.event_type,
            "event_data": edata,
            "created_at": fmt_time(Some(e.created_at)),
        }));
    }

    let base_url = format!(
        "{}/api/v1/courses/{}/quizzes/{}/submissions/{}/events",
        call.origin, course.id, quiz.id, qs.id
    );
    let link = page.link_header(&base_url, &call.params);
    Ok(api::with_link(
        call.json(json!({ "quiz_submission_events": out })),
        &link,
    ))
}

// ============================================================================
// Quiz Submissions (`index`, `submission`, `show`, `time`, `complete`)
// ============================================================================

pub async fn submissions_index(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        submissions_index_action(call, course_id, quiz_id, lang)
    })
    .await
}

pub async fn submission_self(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        submission_self_action(call, course_id, quiz_id, lang)
    })
    .await
}

pub async fn submissions_show(
    State(app): State<AppState>,
    Path((course_id, quiz_id, submission_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        submissions_show_action(call, course_id, quiz_id, submission_id, lang)
    })
    .await
}

pub async fn submissions_time(
    State(app): State<AppState>,
    Path((course_id, quiz_id, submission_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        submissions_time_action(call, course_id, quiz_id, submission_id, lang)
    })
    .await
}

pub async fn submissions_complete(
    State(app): State<AppState>,
    Path((course_id, quiz_id, submission_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let remote_ip = crate::remote_ip::remote_ip(req.headers(), crate::remote_ip::peer(&req));
    api::serve_json(app, req, move |call| {
        submissions_complete_action(call, course_id, quiz_id, submission_id, lang, remote_ip)
    })
    .await
}

pub async fn submissions_create(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let remote_ip = crate::remote_ip::remote_ip(req.headers(), crate::remote_ip::peer(&req));
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| {
        submissions_create_action(call, headers, course_id, quiz_id, lang, remote_ip)
    })
    .await
}

pub(super) async fn render_quiz_submissions_payload(
    call: &Call,
    pool: &canvas_db::PgPool,
    course: &canvas_db::serializer_rows::Course,
    quiz: &QuizRow,
    subs: &[QuizSubmissionRow],
    version_overrides: Option<&[i64]>,
    cp: &super::common::CoursePerms,
    rights: &super::common::QuizRights,
) -> Result<Value, Fallback> {
    let includes = ruby_array(&call.params, "include").unwrap_or_default();

    let now = call.ctx.clock.now_naive();
    let timer_autosubmit_disabled = quiz.disable_timer_autosubmission
        && feature_enabled(
            call,
            ContextRef::Account(course.root_account_id),
            "timer_without_autosubmission",
        )
        .await?;

    let qs_ids: Vec<i64> = subs.iter().map(|s| s.id).collect();
    let ver_map = if version_overrides.is_none() {
        qdb::version_numbers_batch(pool, "Quizzes::QuizSubmission", &qs_ids).await?
    } else {
        HashMap::new()
    };

    let mut serialized_subs = Vec::with_capacity(subs.len());
    for (idx, qs) in subs.iter().enumerate() {
        let excused = match qs.submission_id {
            Some(sid) => qdb::submission_is_excused(pool, sid).await?,
            None => false,
        };
        let ver = version_overrides
            .and_then(|vo| vo.get(idx).copied())
            .unwrap_or_else(|| ver_map.get(&qs.id).copied().unwrap_or(0));
        serialized_subs.push(serialize_quiz_submission_json(
            &call.origin,
            course.id,
            quiz,
            qs,
            excused,
            ver,
            now,
            timer_autosubmit_disabled,
        ));
    }

    let mut root = Map::new();
    root.insert("quiz_submissions".into(), Value::Array(serialized_subs));

    if includes.iter().any(|i| i == "submission") {
        let with_subs: Vec<&QuizSubmissionRow> = subs
            .iter()
            .filter(|qs| qs.submission_id.is_some())
            .collect();
        let mut out_subs: Vec<Value> = Vec::new();
        if !with_subs.is_empty() {
            if let Some(aid) = quiz.assignment_id {
            let me = call.ctx.login.as_ref().map(|l| l.user.id);
            let sub_ids: Vec<i64> = with_subs.iter().filter_map(|qs| qs.submission_id).collect();
            let need = canvas_serializers::assignment::AssignmentNeed {
                course: Some(course.id),
                assignments: vec![aid],
                submissions: sub_ids.clone(),
                viewer: me,
                ..canvas_serializers::assignment::AssignmentNeed::default()
            };
            let arows = canvas_serializers::assignment::AssignmentRows::load(
                pool,
                &need,
                call.ctx.domain_root_account.id,
                now,
            )
            .await?;
            let (gscope, cw_scope) = arows.policy_scopes(me, call.ctx.domain_root_account.id);
            let mut cw_perm = CwPerm::load(call, &gscope, &cw_scope).await?;
            let enc_key = call
                .ctx
                .app
                .encryption_keys.current().as_str();
            let jwt_key = jwt_encryption_key()?;
            out_subs = cw_perm
                .ask(|p| {
                    let v = view(call, p, &arows.base);
                    let av = canvas_serializers::assignment::AssignmentView {
                        view: &v,
                        rows: &arows,
                        encryption_key: enc_key,
                        jwt_key,
                    };
                    let mut list = Vec::with_capacity(sub_ids.len());
                    for &sid in &sub_ids {
                        if !arows.submissions.contains_key(&sid) {
                            continue;
                        }
                        let obj = av.submission_json(
                            &canvas_serializers::submission::SubmissionArgs {
                                submission: sid,
                                assignment: aid,
                                includes: &includes,
                                ..canvas_serializers::submission::SubmissionArgs::default()
                            },
                        )?;
                        list.push(Value::Object(obj));
                    }
                    Ok::<_, canvas_serializers::Unported>(list)
                })
                .await?
                .map_err(Fallback::from)?;
            }
        }
        root.insert("submissions".into(), Value::Array(out_subs));
    }

    if includes.iter().any(|i| i == "quiz") {
        let me = call.ctx.login.as_ref().map(|l| l.user.id);
        let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
        let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
        let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
        let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
        let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
        let student_secs = if let Some(uid) = me {
            qdb::user_student_section_ids(pool, course.id, uid).await?
        } else {
            Vec::new()
        };
        let active_sections_count = qdb::course_active_section_count(pool, course.id).await?;
        let asg_meta_map = qdb::quiz_assignments_meta(pool, &aids).await?;
        let am = quiz.assignment_id.and_then(|aid| asg_meta_map.get(&aid));
        let has_subs = qdb::quiz_has_student_submissions(pool, quiz.id).await?;
        let asg_subs = qdb::assignment_ids_with_submissions(pool, &aids).await?;
        let can_unpub = !has_subs && quiz.assignment_id.is_none_or(|aid| !asg_subs.contains(&aid));
        let ver = qdb::version_number(pool, "Quizzes::Quiz", quiz.id).await?;
        let mod_ids = qdb::quiz_ids_in_modules(pool, course.id, &[quiz.id]).await?;
        let in_paced = qdb::course_enable_paces(pool, course.id).await?;
        let q_json = serialize_quiz_json(
            call,
            pool,
            course,
            quiz,
            am,
            cp,
            rights,
            &q_ovs,
            &ov_students,
            &student_secs,
            active_sections_count,
            ver,
            can_unpub,
            mod_ids.contains(&quiz.id),
            in_paced,
            &QuizJsonOpts::default(),
        )
        .await?;
        root.insert("quizzes".into(), Value::Array(vec![q_json]));
    }

    if includes.iter().any(|i| i == "user") {
        let me = call.ctx.login.as_ref().map(|l| l.user.id);
        let domain_root = call.ctx.domain_root_account.id;
        let mut uids: Vec<i64> = Vec::new();
        for qs in subs {
            let Some(uid) = qs.user_id else {
                continue;
            };
            if !uids.contains(&uid) {
                uids.push(uid);
            }
        }
        let users_out: Vec<Value> = if uids.is_empty() {
            Vec::new()
        } else {
            let need = canvas_serializers::Need {
                users: uids.clone(),
                course_json: vec![course.id],
                ..canvas_serializers::Need::default()
            };
            let rows = canvas_serializers::Rows::load(pool, &need, domain_root).await?;
            let mut uperm = Perm::load(call, &rows.policy_scope(me, domain_root)).await?;
            let avatar_inc = vec!["avatar_url".to_string()];
            uperm
                .ask(|p| {
                    let v = view(call, p, &rows);
                    let mut out = Vec::with_capacity(subs.len());
                    for qs in subs {
                        let uid = qs.user_id.unwrap();
                        let obj = v.user_json(&canvas_serializers::user::UserArgs {
                            user: uid,
                            includes: &avatar_inc,
                            course: Some(course.id),
                            enrollments: None,
                            excludes: &[],
                        })?;
                        out.push(Value::Object(obj));
                    }
                    Ok::<_, canvas_serializers::Unported>(out)
                })
                .await?
                .map_err(Fallback::from)?
        };
        root.insert("users".into(), Value::Array(users_out));
    }

    if !includes.is_empty() {
        root.insert(
            "meta".into(),
            json!({ "primaryCollection": "quiz_submissions" }),
        );
    }

    Ok(Value::Object(root))
}

async fn submissions_index_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let mut cp = eval_course_perms(&mut perm, &course, me).await?;
    load_observer_context(pool, course.id, me, &mut cp).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;

    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = if let Some(uid) = me {
        qdb::user_student_section_ids(pool, course.id, uid).await?
    } else {
        Vec::new()
    };
    let visible = quiz_visible_to_user(pool, &quiz, &cp, me, &q_ovs, &ov_students, &student_secs).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, visible, has_gp, call.ctx.clock.now_naive()).await?;

    let now = call.ctx.clock.now_naive();
    let (subs, ver_overrides, link_opt) = if cp.manage_grades || cp.view_all_grades {
        let limited_secs: Option<Vec<i64>> = if cp.user_has_been_admin {
            if let Some(uid) = me {
                let limits = qdb::user_admin_section_limits(pool, course.id, uid).await?;
                if !limits.is_empty() && limits.iter().all(|(lim, _)| *lim) {
                    Some(limits.into_iter().filter_map(|(_, sid)| sid).collect())
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        let stu_ids = qdb::course_student_user_ids(pool, course.id, limited_secs.as_deref()).await?;
        let all_subs = qdb::list_quiz_submissions_for_users(pool, quiz.id, &stu_ids).await?;
        let Some(page) = Page::from_params(&call.params, all_subs.len()) else {
            return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
        };
        let base_url = format!(
            "{}/api/v1/courses/{}/quizzes/{}/submissions",
            call.origin, course.id, quiz.id
        );
        let link = page.link_header(&base_url, &call.params);
        (page.slice(&all_subs).to_vec(), None, Some(link))
    } else if rights.submit {
        let Some(uid) = me else {
            return Ok(unauthorized(&call));
        };
        match qdb::find_quiz_submission_for_user(pool, quiz.id, uid, false).await? {
            Some(qs) if qs.is_untaken() => (vec![qs], None, None),
            Some(qs) => {
                let attempts = load_submitted_attempts(pool, &qs).await?;
                if attempts.is_empty() {
                    (vec![qs], None, None)
                } else {
                    let vers: Vec<i64> = attempts.iter().map(|(v, _)| *v).collect();
                    let rows: Vec<QuizSubmissionRow> =
                        attempts.into_iter().map(|(_, r)| r).collect();
                    (rows, Some(vers), None)
                }
            }
            None => (Vec::new(), None, None),
        }
    } else {
        return Ok(unauthorized(&call));
    };

    // `OutstandingQuizSubmissionManager.new(@quiz).delay_if_production.grade_by_ids(ids)`:
    // grades inline outside production, then renders the unreloaded `subs`.
    let mut uniq_ids: Vec<i64> = Vec::with_capacity(subs.len());
    for s in &subs {
        if !uniq_ids.contains(&s.id) {
            uniq_ids.push(s.id);
        }
    }
    let mut graded_any = false;
    if !uniq_ids.is_empty() {
        let timer_autosubmit_disabled = quiz.disable_timer_autosubmission
            && feature_enabled(
                &call,
                ContextRef::Account(course.root_account_id),
                "timer_without_autosubmission",
            )
            .await?;
        let mut pending = Vec::new();
        for qs in qdb::quiz_submissions_by_ids(pool, quiz.id, &uniq_ids).await? {
            let needs = super::common::submission_needs_grading_full(
                pool,
                course.id,
                &quiz,
                &qs,
                now,
                timer_autosubmit_disabled,
                false,
                false,
            )
            .await?;
            if needs {
                pending.push(qs);
            }
        }
        if !pending.is_empty() {
            graded_any = true;
            for qs in pending {
                super::submit::grade_outstanding(&call.ctx, &course, &quiz, qs, now).await?;
            }
        }
    }

    let body = render_quiz_submissions_payload(
        &call,
        pool,
        &course,
        &quiz,
        &subs,
        ver_overrides.as_deref(),
        &cp,
        &rights,
    )
    .await
    .map_err(|e| if graded_any { Fallback::after_write(e) } else { e })?;
    let mut res = call.json(body);
    if let Some(link) = link_opt {
        res = api::with_link(res, &link);
    }
    Ok(res)
}

async fn submission_self_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let mut cp = eval_course_perms(&mut perm, &course, me).await?;
    load_observer_context(pool, course.id, me, &mut cp).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = if let Some(uid) = me {
        qdb::user_student_section_ids(pool, course.id, uid).await?
    } else {
        Vec::new()
    };
    let visible = quiz_visible_to_user(pool, &quiz, &cp, me, &q_ovs, &ov_students, &student_secs).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, visible, has_gp, call.ctx.clock.now_naive()).await?;

    if !rights.submit {
        return Ok(unauthorized(&call));
    }

    let subs: Vec<QuizSubmissionRow> = match me {
        Some(uid) => qdb::find_quiz_submission_for_user(pool, quiz.id, uid, false)
            .await?
            .into_iter()
            .collect(),
        None => Vec::new(),
    };
    let body = render_quiz_submissions_payload(&call, pool, &course, &quiz, &subs, None, &cp, &rights)
        .await?;
    Ok(call.json(body))
}

async fn submissions_show_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    raw_sub_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let Some(qs) = resolve_quiz_submission(pool, Some(quiz.id), &raw_sub_id, me, false).await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };

    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;
    let now = call.ctx.clock.now_naive();

    let can_read = quiz_submission_grants_right(
        pool, &course, &quiz, &qs, &rights, &cp, me, now, false, "read",
    )
    .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let (qs, ver_override) = if let Some(raw_att) = call.params.get("attempt").filter(|s| !s.trim().is_empty()) {
        let req_att = raw_att.trim().parse::<i32>().unwrap_or(-1);
        if qs.attempt != Some(req_att) {
            match load_quiz_submission_for_attempt(pool, &qs, req_att).await? {
                Some((ver, hist_qs)) => (hist_qs, Some(vec![ver])),
                None => return Ok(call.error(ApiError::NotFound)),
            }
        } else {
            (qs, None)
        }
    } else {
        (qs, None)
    };

    let body = render_quiz_submissions_payload(
        &call,
        pool,
        &course,
        &quiz,
        &[qs],
        ver_override.as_deref(),
        &cp,
        &rights,
    )
    .await?;
    Ok(call.json(body))
}

async fn submissions_time_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    raw_sub_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let Some(qs) = resolve_quiz_submission(pool, Some(quiz.id), &raw_sub_id, me, false).await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };

    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;
    let now = call.ctx.clock.now_naive();
    let timer_autosubmit_disabled = quiz.disable_timer_autosubmission
        && feature_enabled(
            &call,
            ContextRef::Account(course.root_account_id),
            "timer_without_autosubmission",
        )
        .await?;

    let allowed = quiz_submission_grants_right(
        pool,
        &course,
        &quiz,
        &qs,
        &rights,
        &cp,
        me,
        now,
        timer_autosubmit_disabled,
        "record_events",
    )
    .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let time_left = qs
        .end_at
        .map(|e| {
            let secs = ((e - now).num_milliseconds() as f64 / 1000.0).round() as i64;
            Value::Number(secs.into())
        })
        .unwrap_or(Value::Null);
    Ok(call.json(json!({
        "end_at": fmt_time(qs.end_at),
        "time_left": time_left,
    })))
}

async fn submissions_complete_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    raw_sub_id: String,
    lang: Option<String>,
    remote_ip: Option<std::net::IpAddr>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };


    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let Some(qs) = resolve_quiz_submission(pool, Some(quiz.id), &raw_sub_id, me, false).await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };

    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let mut cp = eval_course_perms(&mut perm, &course, me).await?;
    load_observer_context(pool, course.id, me, &mut cp).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = if let Some(uid) = me {
        qdb::user_student_section_ids(pool, course.id, uid).await?
    } else {
        Vec::new()
    };
    let visible = quiz_visible_to_user(pool, &quiz, &cp, me, &q_ovs, &ov_students, &student_secs).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, visible, has_gp, call.ctx.clock.now_naive()).await?;

    // Validation & security checks from `QuizSubmissionService#complete`:
    if !rights.submit {
        return Ok(reject_json(
            &call,
            StatusCode::FORBIDDEN,
            "you are not allowed to complete this quiz submission",
        ));
    }
    if quiz.cant_go_back {
        return Ok(reject_json(
            &call,
            StatusCode::NOT_IMPLEMENTED,
            "that type of quizzes is not supported yet",
        ));
    }
    if let Some(code) = quiz.access_code.as_deref().filter(|s| !s.trim().is_empty()) {
        if call.params.get("access_code") != Some(code) {
            return Ok(reject_json(
                &call,
                StatusCode::FORBIDDEN,
                "invalid access code",
            ));
        }
    }
    // `participant.ip_address = request.remote_ip`
    if super::common::ip_denied(quiz.ip_filter.as_deref(), remote_ip)? {
        return Ok(reject_json(&call, StatusCode::FORBIDDEN, "IP address denied"));
    }
    // Validate ownership token
    let provided_tok = call.params.get("validation_token");
    if qs.validation_token.as_deref() != provided_tok || provided_tok.is_none() {
        return Ok(reject_json(&call, StatusCode::FORBIDDEN, "invalid token"));
    }
    if !qs.is_untaken() {
        return Ok(reject_json(
            &call,
            StatusCode::BAD_REQUEST,
            "quiz submission is already complete",
        ));
    }
    let Some(raw_att) = call.params.get("attempt") else {
        return Ok(reject_json(&call, StatusCode::BAD_REQUEST, "invalid attempt"));
    };
    let Ok(req_att) = raw_att.trim().parse::<i32>() else {
        return Ok(reject_json(&call, StatusCode::BAD_REQUEST, "invalid attempt"));
    };
    if !qs.is_preview() && qs.attempt != Some(req_att) {
        return Ok(reject_json(
            &call,
            StatusCode::BAD_REQUEST,
            &format!("attempt {req_att} can not be modified"),
        ));
    }

    // `@service.complete` -> `QuizSubmission#complete!(params)`
    let mut params = call.params.tree_json();
    for (k, v) in [
        ("controller", "quizzes/quiz_submissions_api".to_string()),
        ("action", "complete".to_string()),
        ("format", "json".to_string()),
        ("course_id", raw_course_id.clone()),
        ("quiz_id", raw_quiz_id.clone()),
        ("id", raw_sub_id.clone()),
    ] {
        params.insert(k.to_string(), Value::String(v));
    }
    let now = call.ctx.clock.now_naive();
    super::submit::complete_api(&call, &course, &quiz, qs.clone(), params, now).await?;
    let seen = qs.has_seen_results;
    let mut qs = qdb::find_quiz_submission(pool, Some(quiz.id), qs.id, false)
        .await?
        .ok_or(Fallback::AFTER_WRITE)?;
    // the rendered model is the in-memory one: `mark_completed` went through `update_all`
    qs.has_seen_results = seen;
    let body = render_quiz_submissions_payload(&call, pool, &course, &quiz, &[qs], None, &cp, &rights)
        .await.map_err(Fallback::after_write)?;
    Ok(call.json(body))
}

// ============================================================================
// Quiz Extensions (`POST .../quizzes/{quiz_id}/extensions` & `.../quiz_extensions`)
// ============================================================================

pub async fn quiz_extensions_create(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        extensions_create_action(call, course_id, Some(quiz_id), lang)
    })
    .await
}

pub async fn course_quiz_extensions_create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        extensions_create_action(call, course_id, None, lang)
    })
    .await
}

async fn extensions_create_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: Option<String>,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let pool = call.ctx.app.db.default_pool();
    let quizzes: Vec<QuizRow> = match raw_quiz_id.as_deref() {
        Some(qid_raw) => {
            let Some(qid) = parse_id(qid_raw)? else {
                return Ok(call.error(ApiError::NotFound));
            };
            let Some(q) = qdb::find_course_quiz(pool, course.id, qid).await? else {
                return Ok(call.error(ApiError::NotFound));
            };
            vec![q]
        }
        None => qdb::list_course_quizzes(pool, course.id, false, None, None).await?,
    };

    let Some(Param::List(ext_list)) = call.params.value("quiz_extensions") else {
        return Ok(reject_json(
            &call,
            StatusCode::BAD_REQUEST,
            "missing required key :quiz_extensions",
        ));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;

    // Check student lookup + `:add_attempts` (`manage_grades`) permission on all entries BEFORE writing
    let course_students = qdb::course_student_user_ids(pool, course.id, None).await?;
    let mut parsed_exts: Vec<(i64, &indexmap::IndexMap<String, Param>)> = Vec::new();
    for item in ext_list {
        let Param::Hash(obj) = item else {
            return Err(Fallback::raised(
                "TypeError",
                "no implicit conversion of Symbol into Integer".to_string(),
            ));
        };
        let Some(uid) = obj
            .get("user_id")
            .and_then(Param::text)
            .and_then(|s| s.trim().parse::<i64>().ok())
        else {
            return Ok(call.error(ApiError::NotFound));
        };
        if !course_students.contains(&uid) {
            return Ok(call.error(ApiError::NotFound));
        }
        parsed_exts.push((uid, obj));
    }

    if !quizzes.is_empty() && !parsed_exts.is_empty() && !cp.manage_grades {
        let msg = if raw_quiz_id.is_some() {
            "you are not allowed to change extension settings for this submission"
        } else {
            "you are not allowed to change extension settings for these submissions"
        };
        return Ok(reject_json(&call, StatusCode::FORBIDDEN, msg));
    }

    let now = call.ctx.clock.now_naive();
    let mut out = Vec::new();
    for q in &quizzes {
        for &(uid, obj) in &parsed_exts {
            let existing = qdb::find_quiz_submission_for_user(pool, q.id, uid, false).await?;
            let mut extra_attempts = existing.as_ref().and_then(|s| s.extra_attempts);
            let mut extra_time = existing.as_ref().and_then(|s| s.extra_time);
            let mut manually_unlocked = existing.as_ref().and_then(|s| s.manually_unlocked);
            let mut end_at = existing.as_ref().and_then(|s| s.end_at);

            if let Some(v) = obj.get("extra_attempts").and_then(Param::text) {
                let n = v.trim().parse::<i32>().unwrap_or(0).abs().min(1000);
                extra_attempts = Some(n);
            }
            if let Some(v) = obj.get("extra_time").and_then(Param::text) {
                let n = v.trim().parse::<i32>().unwrap_or(0).abs().min(10_080);
                extra_time = Some(n);
            }
            if let Some(mu_p) = obj.get("manually_unlocked") {
                if !matches!(mu_p, Param::Null) {
                    let unlocked = matches!(
                        mu_p,
                        Param::Bool(true)
                    ) || mu_p
                        .text()
                        .is_some_and(|s| matches!(s, "1" | "true"));
                    manually_unlocked = Some(unlocked);
                }
            }

            // `extendable?`: `untaken? && quiz.time_limit && end_at && end_at + 1.hour > now`
            let is_extendable = existing.as_ref().is_some_and(|s| {
                s.is_untaken()
                    && q.time_limit.is_some()
                    && s.end_at
                        .is_some_and(|e| e + chrono::TimeDelta::hours(1) > now)
            });
            if is_extendable {
                let from_now = obj
                    .get("extend_from_now")
                    .and_then(Param::text)
                    .and_then(|s| s.trim().parse::<i64>().ok())
                    .unwrap_or(0);
                let from_end = obj
                    .get("extend_from_end_at")
                    .and_then(Param::text)
                    .and_then(|s| s.trim().parse::<i64>().ok())
                    .unwrap_or(0);
                if from_now > 0 {
                    end_at = Some(now + chrono::TimeDelta::minutes(from_now.min(1440)));
                } else if from_end > 0 {
                    if let Some(cur_end) = end_at {
                        end_at = Some(cur_end + chrono::TimeDelta::minutes(from_end.min(1440)));
                    }
                }
            }

            let tok = random_hex_token();
            let saved = qdb::upsert_quiz_extension_submission(
                pool,
                q.id,
                uid,
                q.points_possible,
                q.root_account_id,
                &tok,
                extra_attempts,
                extra_time,
                manually_unlocked,
                end_at,
                now,
            )
            .await?;

            out.push(json!({
                "user_id": saved.user_id.map(|u| u.to_string()),
                "quiz_id": saved.quiz_id.to_string(),
                "extra_attempts": saved.extra_attempts,
                "extra_time": saved.extra_time,
                "manually_unlocked": saved.manually_unlocked,
                "end_at": fmt_time(saved.end_at),
            }));
        }
    }

    Ok(call.json(json!({ "quiz_extensions": out })))
}

// ============================================================================
// Quiz Submission Questions (`index`, `formatted_answer`, `flag`, `unflag`)
// ============================================================================

pub async fn submission_questions_index(
    State(app): State<AppState>,
    Path(qs_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        submission_questions_index_action(call, qs_id, lang)
    })
    .await
}

pub async fn submission_questions_answer(
    State(app): State<AppState>,
    Path(qs_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let remote_ip = crate::remote_ip::remote_ip(req.headers(), crate::remote_ip::peer(&req));
    api::serve_json(app, req, move |call| {
        submission_questions_answer_action(call, qs_id, lang, remote_ip)
    })
    .await
}

pub async fn submission_questions_formatted_answer(
    State(app): State<AppState>,
    Path((qs_id, question_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        formatted_answer_action(call, qs_id, question_id, lang)
    })
    .await
}

pub async fn submission_questions_flag(
    State(app): State<AppState>,
    Path((qs_id, question_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let remote_ip = crate::remote_ip::remote_ip(req.headers(), crate::remote_ip::peer(&req));
    api::serve_json(app, req, move |call| {
        flag_action(call, qs_id, question_id, true, lang, remote_ip)
    })
    .await
}

pub async fn submission_questions_unflag(
    State(app): State<AppState>,
    Path((qs_id, question_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let remote_ip = crate::remote_ip::remote_ip(req.headers(), crate::remote_ip::peer(&req));
    api::serve_json(app, req, move |call| {
        flag_action(call, qs_id, question_id, false, lang, remote_ip)
    })
    .await
}

fn deserialize_submission_answer(
    qtype: &str,
    qid: i64,
    qdata: &Value,
    sub_data: &Map<String, Value>,
) -> Result<Value, Fallback> {
    super::answer_serializers::deserialize_submission_answer(qtype, qid, qdata, sub_data, true)
}

async fn submission_questions_index_action(
    call: Call,
    raw_qs_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let Some(qs) = resolve_quiz_submission(pool, None, &raw_qs_id, me, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(quiz) = qdb::find_quiz_by_id(pool, qs.quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let course = match find_course(&call, &quiz.context_id.to_string()).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let qs = if let Some(raw_att) = call.params.get("quiz_submission_attempt").filter(|s| !s.trim().is_empty()) {
        let req_att = raw_att.trim().parse::<i32>().unwrap_or(-1);
        if qs.attempt != Some(req_att) {
            match load_quiz_submission_for_attempt(pool, &qs, req_att).await? {
                Some((_, hist_qs)) => hist_qs,
                None => return Ok(call.error(ApiError::NotFound)),
            }
        } else {
            qs
        }
    } else {
        qs
    };

    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;
    let censored = !rights.update;

    // Security check 1: one_question_at_a_time blocked for students
    if quiz.one_question_at_a_time && censored {
        return Ok(reject_json(
            &call,
            StatusCode::UNAUTHORIZED,
            "Cannot receive one question at a time questions in the API",
        ));
    }

    // Security check 2: completed quiz with hidden results blocked for students
    if qs.is_completed() && !rights.review_grades {
        let hidden = (quiz.one_time_results && qs.has_seen_results.unwrap_or(false))
            || quiz.hide_results.as_deref() == Some("always")
            || (quiz.hide_results.as_deref() == Some("until_after_last_attempt") && {
                let allowed = quiz.allowed_attempts.unwrap_or(1);
                let att = qs.attempt.unwrap_or(0);
                !(allowed < 1 || att > allowed || (qs.is_completed() && att >= allowed))
            });
        if hidden {
            return Ok(reject_json(
                &call,
                StatusCode::UNAUTHORIZED,
                "Cannot view questions due to quiz settings",
            ));
        }
    }

    // Security check 3: `authorized_action(@quiz_submission, @current_user, :read)`
    let now = call.ctx.clock.now_naive();
    let can_read = quiz_submission_grants_right(
        pool, &course, &quiz, &qs, &rights, &cp, me, now, false, "read",
    )
    .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let shuffle = quiz.shuffle_answers && !rights.manage;

    let parsed_qdata = decode_yaml_json(qs.quiz_data.as_deref())?;
    let qdata_arr = parsed_qdata
        .as_ref()
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut qdata_by_id: HashMap<i64, Value> = HashMap::new();
    let mut qids = Vec::new();
    for item in &qdata_arr {
        if let Some(id) = item.get("id").and_then(Value::as_i64) {
            qids.push(id);
            qdata_by_id.insert(id, item.clone());
        }
    }

    let questions = qdb::list_quiz_questions_by_ids(pool, &qids).await?;
    let sub_data_val = decode_yaml_json(qs.submission_data.as_deref())?.unwrap_or_else(|| json!({}));
    let includes = ruby_array(&call.params, "include").unwrap_or_default();
    let inc_qq = includes.iter().any(|i| i == "quiz_question");

    let mut qsq_out = Vec::with_capacity(questions.len());
    let mut qq_out = Vec::new();

    for q in &questions {
        let qd = qdata_by_id.get(&q.id);
        // `question_json(..., location: "quiz_submission_#{qs.id}")`, censored
        // (`meta[:censored] ||= true` turns `false` into `true`); HTML through
        // `api_user_content`: the controller's includes are strings, never `:plain_html`
        let mut base_json = serialize_question_json(q, qd, true, false, None)?;
        rewrite_question_html(&call, &mut base_json, course.id, &format!("quiz_submission_{}", qs.id)).await?;
        if inc_qq {
            let mut qq_item = base_json.clone();
            if shuffle {
                super::common::shuffle_question_answers(&mut qq_item);
            }
            qq_out.push(qq_item);
        }
        if shuffle {
            super::common::shuffle_question_answers(&mut base_json);
        }
        let mut obj = match base_json {
            Value::Object(m) => m,
            _ => Map::new(),
        };
        let qtype = obj
            .get("question_type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        match &sub_data_val {
            Value::Object(smap) => {
                let flagged = value_to_bool(smap.get(&format!("question_{}_marked", q.id)));
                let qd_ref = qd.unwrap_or(&Value::Null);
                let ans = deserialize_submission_answer(&qtype, q.id, qd_ref, smap)?;
                obj.insert("flagged".into(), Value::Bool(flagged));
                obj.insert("answer".into(), ans);
            }
            Value::Array(sarr) => {
                if let Some(found) = sarr
                    .iter()
                    .find(|h| h.get("question_id").and_then(Value::as_i64) == Some(q.id))
                {
                    obj.insert("flagged".into(), Value::Bool(false));
                    obj.insert(
                        "correct".into(),
                        found.get("correct").cloned().unwrap_or(Value::Null),
                    );
                }
            }
            _ => {}
        }
        qsq_out.push(Value::Object(obj));
    }

    let mut resp = Map::new();
    resp.insert("quiz_submission_questions".into(), Value::Array(qsq_out));
    if inc_qq {
        resp.insert("quiz_questions".into(), Value::Array(qq_out));
        resp.insert(
            "meta".into(),
            json!({ "primaryCollection": "quiz_submission_questions" }),
        );
    }
    Ok(call.json(Value::Object(resp)))
}

/// `GET /api/v1/quiz_submissions/{quiz_submission_id}/questions/{id}/formatted_answer`
async fn formatted_answer_action(
    call: Call,
    raw_qs_id: String,
    raw_q_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let Some(qs) = resolve_quiz_submission(pool, None, &raw_qs_id, me, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(quiz) = qdb::find_quiz_by_id(pool, qs.quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(qid) = parse_id(&raw_q_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(question) = qdb::find_quiz_question_any_state(pool, quiz.id, qid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let Some(raw_ans) = call.params.get("answer").filter(|s| !s.trim().is_empty()) else {
        return Ok(reject_json(
            &call,
            StatusCode::UNPROCESSABLE_ENTITY,
            "answer param is required",
        ));
    };

    let qdata = decode_yaml_json(question.question_data.as_deref())?.unwrap_or_else(|| json!({}));
    let qtype = qdata
        .get("question_type")
        .and_then(Value::as_str)
        .unwrap_or("");

    let formatted = if qtype == "numerical_question" {
        let has_prec = qdata
            .get("answers")
            .and_then(Value::as_array)
            .is_some_and(|arr| {
                arr.iter()
                    .any(|a| a.get("numerical_answer_type").and_then(Value::as_str) == Some("precision_answer"))
            });
        format_number_with_precision(raw_ans, has_prec).unwrap_or_else(|| {
            let trimmed = raw_ans.trim();
            if let Ok(f) = trimmed.parse::<f64>() {
                if f.is_finite() {
                    let dec = format!("{f:.16}");
                    return format_number_with_precision(&dec, has_prec)
                        .unwrap_or_else(|| raw_ans.to_string());
                }
            }
            raw_ans.to_string()
        })
    } else {
        raw_ans.to_string()
    };

    Ok(call.json(json!({ "formatted_answer": formatted })))
}

fn format_number_with_precision(raw: &str, significant_16: bool) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let (neg, rest) = if let Some(r) = s.strip_prefix('-') {
        (true, r)
    } else if let Some(r) = s.strip_prefix('+') {
        (false, r)
    } else {
        (false, s)
    };
    let (int_raw, frac_raw) = match rest.split_once('.') {
        Some((a, b)) => (a, b),
        None => (rest, ""),
    };
    if (int_raw.is_empty() && frac_raw.is_empty())
        || !int_raw.bytes().all(|b| b.is_ascii_digit())
        || !frac_raw.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let int_part = int_raw.trim_start_matches('0');
    if int_part.is_empty() && frac_raw.bytes().all(|b| b == b'0') {
        return Some("0".to_string());
    }

    let round_half_up = |digits: &mut Vec<u8>, keep: usize| -> bool {
        if digits.len() <= keep {
            return false;
        }
        let up = digits[keep] >= 5;
        digits.truncate(keep);
        if !up {
            return false;
        }
        for d in digits.iter_mut().rev() {
            if *d < 9 {
                *d += 1;
                return false;
            }
            *d = 0;
        }
        true
    };

    let out = if significant_16 {
        let (mut sig, dec_pos): (Vec<u8>, isize) = if !int_part.is_empty() {
            let mut v: Vec<u8> = int_part
                .bytes()
                .chain(frac_raw.bytes())
                .map(|b| b - b'0')
                .collect();
            let dp = int_part.len() as isize;
            if v.len() > 16 && round_half_up(&mut v, 16) {
                v.insert(0, 1);
                v.truncate(16);
                (v, dp + 1)
            } else {
                (v, dp)
            }
        } else {
            let lz = frac_raw.bytes().take_while(|&b| b == b'0').count();
            let mut v: Vec<u8> = frac_raw.bytes().skip(lz).map(|b| b - b'0').collect();
            let dp = -(lz as isize);
            if v.len() > 16 && round_half_up(&mut v, 16) {
                v.insert(0, 1);
                v.truncate(16);
                (v, dp + 1)
            } else {
                (v, dp)
            }
        };
        let sig_str: String = sig.drain(..).map(|d| (b'0' + d) as char).collect();
        if dec_pos <= 0 {
            let zeros = "0".repeat((-dec_pos) as usize);
            strip_trailing_zeros(&format!("0.{zeros}{sig_str}"))
        } else if (dec_pos as usize) >= sig_str.len() {
            let zeros = "0".repeat((dec_pos as usize) - sig_str.len());
            format!("{sig_str}{zeros}")
        } else {
            let split = dec_pos as usize;
            strip_trailing_zeros(&format!("{}.{}", &sig_str[..split], &sig_str[split..]))
        }
    } else {
        let int_use = if int_part.is_empty() { "0" } else { int_part };
        let mut int_len = int_use.len();
        let mut digits: Vec<u8> = int_use
            .bytes()
            .chain(frac_raw.bytes())
            .map(|b| b - b'0')
            .collect();
        let keep = int_len + 4;
        if digits.len() > keep && round_half_up(&mut digits, keep) {
            digits.insert(0, 1);
            int_len += 1;
        }
        let all: String = digits.into_iter().map(|d| (b'0' + d) as char).collect();
        let int_s = &all[..int_len];
        let frac_s = &all[int_len..];
        if frac_s.is_empty() {
            int_s.to_string()
        } else {
            strip_trailing_zeros(&format!("{int_s}.{frac_s}"))
        }
    };

    if neg && out != "0" {
        Some(format!("-{out}"))
    } else {
        Some(out)
    }
}

fn strip_trailing_zeros(s: &str) -> String {
    if !s.contains('.') {
        return s.to_string();
    }
    let t = s.trim_end_matches('0').trim_end_matches('.');
    if t == "-0" { "0".to_string() } else { t.to_string() }
}

/// `PUT /api/v1/quiz_submissions/{quiz_submission_id}/questions/{id}/{flag,unflag}`
async fn flag_action(
    call: Call,
    raw_qs_id: String,
    raw_q_id: String,
    flagged: bool,
    lang: Option<String>,
    remote_ip: Option<std::net::IpAddr>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let Some(qs) = resolve_quiz_submission(pool, None, &raw_qs_id, me, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(quiz) = qdb::find_quiz_by_id(pool, qs.quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let course = match find_course(&call, &quiz.context_id.to_string()).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(qid) = parse_id(&raw_q_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(question) = qdb::find_quiz_question_any_state(pool, quiz.id, qid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };


    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;
    let now = call.ctx.clock.now_naive();

    let can_update = quiz_submission_grants_right(
        pool, &course, &quiz, &qs, &rights, &cp, me, now, false, "update",
    )
    .await?;
    if !can_update {
        return Ok(reject_json(
            &call,
            StatusCode::FORBIDDEN,
            "you are not allowed to update questions for this quiz submission",
        ));
    }

    if qs.is_completed() {
        return Ok(reject_json(
            &call,
            StatusCode::BAD_REQUEST,
            "quiz submission is already complete",
        ));
    }
    if qs
        .end_at
        .is_some_and(|e| e < now - chrono::TimeDelta::minutes(5))
    {
        return Ok(reject_json(
            &call,
            StatusCode::BAD_REQUEST,
            "quiz submission is overdue",
        ));
    }
    if quiz.cant_go_back {
        return Ok(reject_json(
            &call,
            StatusCode::NOT_IMPLEMENTED,
            "that type of quizzes is not supported yet",
        ));
    }
    if let Some(code) = quiz.access_code.as_deref().filter(|s| !s.trim().is_empty()) {
        if call.params.get("access_code") != Some(code) {
            return Ok(reject_json(
                &call,
                StatusCode::FORBIDDEN,
                "invalid access code",
            ));
        }
    }
    // `participant.ip_address = request.remote_ip`
    if super::common::ip_denied(quiz.ip_filter.as_deref(), remote_ip)? {
        return Ok(reject_json(&call, StatusCode::FORBIDDEN, "IP address denied"));
    }
    let provided_tok = call.params.get("validation_token");
    if qs.validation_token.as_deref() != provided_tok || provided_tok.is_none() {
        return Ok(reject_json(&call, StatusCode::FORBIDDEN, "invalid token"));
    }
    let Some(raw_att) = call.params.get("attempt") else {
        return Ok(reject_json(&call, StatusCode::BAD_REQUEST, "invalid attempt"));
    };
    let Ok(req_att) = raw_att.trim().parse::<i32>() else {
        return Ok(reject_json(&call, StatusCode::BAD_REQUEST, "invalid attempt"));
    };
    if !qs.is_preview() && qs.attempt != Some(req_att) {
        return Ok(reject_json(
            &call,
            StatusCode::BAD_REQUEST,
            &format!("attempt {req_att} can not be modified"),
        ));
    }

    // `flag_current_question`: `question_record = {}.with_indifferent_access`,
    // `snapshot: false` -> `cnt: 1` (so `(1 + 1) % 5 = 2`, no snapshot).
    let mut incoming_entries = vec![
        (yaml::Value::Str(format!("question_{}_marked", question.id)), yaml::Value::Bool(flagged)),
        (yaml::Value::Str("validation_token".into()), yaml::Value::Str(provided_tok.unwrap_or("").to_string())),
        (yaml::Value::Str("cnt".into()), yaml::Value::Int(1)),
    ];
    let incoming_yaml = yaml::Value::HashWithIndifferentAccess(std::mem::take(&mut incoming_entries));
    let (new_yaml, snap_yaml, sub_map) = backup_submission_data_yaml(
        qs.submission_data.as_deref(),
        incoming_yaml,
        qs.attempt.unwrap_or(req_att),
    )?;

    // the question as rendered, before the write: a rewrite can fall back
    let quiz_data_yaml = match qs.quiz_data.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(s) => crate::api::raised::yaml(s)?,
        None => yaml::Value::Array(Vec::new()),
    };
    let parsed_qdata = Some(super::common::yaml_to_json(&quiz_data_yaml));
    let qd = parsed_qdata
        .as_ref()
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .find(|item| item.get("id").and_then(Value::as_i64) == Some(question.id))
        });

    let mut base_json = serialize_question_json(&question, qd, true, false, None)?;
    rewrite_question_html(&call, &mut base_json, course.id, &format!("quiz_submission_{}", qs.id)).await?;
    let event = super::submit::question_answered_event(&quiz_data_yaml, &sub_map)?;
    let mut obj = match base_json {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    let qtype = obj
        .get("question_type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let ans = deserialize_submission_answer(&qtype, question.id, qd.unwrap_or(&Value::Null), &sub_map)?;
    obj.insert("flagged".into(), Value::Bool(flagged));
    obj.insert("answer".into(), ans);

    if let Some(snap) = snap_yaml {
        let _ = qdb::insert_quiz_submission_snapshot(pool, qs.id, qs.attempt.unwrap_or(req_att), &snap, now).await;
    }
    let encoded_yaml = yaml::encode(&new_yaml);
    qdb::update_quiz_submission_data(pool, qs.id, qs.user_id, &encoded_yaml).await?;
    if let Some(answers) = event {
        super::submit::insert_answered_event(pool, &qs, qs.attempt.unwrap_or(req_att), answers, now).await?;
    }

    Ok(call.json(json!({ "quiz_submission_questions": [Value::Object(obj)] })))
}

/// `POST /api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions` (`Quizzes::QuizSubmissionsApiController#create`)
async fn submissions_create_action(
    call: Call,
    headers: axum::http::HeaderMap,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
    remote_ip: Option<std::net::IpAddr>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    // `previewing?`: `!!params[:preview]`
    let previewing = call.params.value("preview").is_some_and(|p| !matches!(p, Param::Null | Param::Bool(false)));

    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };


    let Some(me) = call.ctx.login.as_ref().map(|l| l.user.id) else {
        return Ok(unauthorized(&call));
    };
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let mut cp = eval_course_perms(&mut perm, &course, Some(me)).await?;
    load_observer_context(pool, course.id, Some(me), &mut cp).await?;
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = qdb::user_student_section_ids(pool, course.id, me).await?;
    let visible = quiz_visible_to_user(pool, &quiz, &cp, Some(me), &q_ovs, &ov_students, &student_secs).await?;

    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, Some(me), visible, has_gp, call.ctx.clock.now_naive()).await?;

    // `@service.create_preview(@quiz, session)`
    if previewing {
        if !rights.update {
            return Ok(reject_json(&call, StatusCode::FORBIDDEN, "you are not allowed to preview this quiz"));
        }
        let (qs_id, cookie) =
            super::take_page::generate_preview_submission(&call, &headers, &course, &quiz, me).await?;
        let Some(created_qs) = qdb::find_quiz_submission(pool, Some(quiz.id), qs_id, false).await? else {
            return Err(Fallback::AFTER_WRITE);
        };
        let body =
            render_quiz_submissions_payload(&call, pool, &course, &quiz, &[created_qs], None, &cp, &rights).await.map_err(Fallback::after_write)?;
        let mut resp = call.json(body);
        if let Some(c) = cookie {
            resp.headers_mut().append(axum::http::header::SET_COOKIE, c);
        }
        return Ok(resp);
    }

    // Module items that could be locked by their module (prerequisites,
    // `unlock_at`, sequential progress) go to Rails' `locked_for?`.
    let module_locked = if cp.read_as_admin || rights.update {
        super::module_action::load_unlockable(pool, quiz.id, quiz.assignment_id, call.ctx.clock.now_naive())
            .await?;
        false
    } else {
        super::module_action::load_with_lock(
            &call.ctx,
            course.id,
            quiz.id,
            quiz.assignment_id,
            me,
            call.ctx.clock.now_naive(),
            true,
        )
        .await?
        .1
        .is_some()
    };

    if module_locked {
        return Ok(reject_json(&call, StatusCode::BAD_REQUEST, "you are not allowed to participate in this quiz"));
    }

    // Security check: `module_locked?` (`locked_for?`) runs before `@service.create`,
    // returning 400 when missing `participate_as_student` on a non-public course,
    // and `@service.create` returns 403 when `!quiz.grants_right?(user, :submit)`.
    if !rights.submit {
        let status = if !cp.course_is_public && !cp.participate_as_student {
            StatusCode::BAD_REQUEST
        } else {
            StatusCode::FORBIDDEN
        };
        return Ok(reject_json(
            &call,
            status,
            "you are not allowed to participate in this quiz",
        ));
    }

    // `assert_takeability!`
    if quiz.cant_go_back {
        return Ok(reject_json(
            &call,
            StatusCode::NOT_IMPLEMENTED,
            "that type of quizzes is not supported yet",
        ));
    }
    if let Some(code) = quiz.access_code.as_deref().filter(|s| !s.trim().is_empty()) {
        if call.params.get("access_code") != Some(code) {
            return Ok(reject_json(
                &call,
                StatusCode::FORBIDDEN,
                "invalid access code",
            ));
        }
    }
    // `participant.ip_address = request.remote_ip`
    if super::common::ip_denied(quiz.ip_filter.as_deref(), remote_ip)? {
        return Ok(reject_json(&call, StatusCode::FORBIDDEN, "IP address denied"));
    }

    let now = call.ctx.clock.now_naive();
    let existing = qdb::find_quiz_submission_for_user(pool, quiz.id, me, false).await?;
    let in_paced = qdb::course_enable_paces(pool, course.id).await?;
    let (_eff_due, eff_unlock, eff_lock) = super::take_page::effective_dates_for_user(
        &quiz,
        &q_ovs,
        &ov_students,
        &student_secs,
        me,
    );
    let inactive_enrollment =
        !cp.read_as_admin && qdb::user_all_enrollments_inactive(pool, course.id, me).await?;
    let locked = !quiz.is_published()
        || inactive_enrollment
        || super::take_page::quiz_is_date_locked(eff_unlock, eff_lock, existing.as_ref(), in_paced, now);
    if locked {
        return Ok(reject_json(
            &call,
            StatusCode::BAD_REQUEST,
            "quiz is locked",
        ));
    }

    // `assert_retriability!`
    let settings_only_id = if let Some(ref ex) = existing {
        if ex.workflow_state == "settings_only" {
            Some(ex.id)
        } else {
            let allowed = quiz.allowed_attempts.unwrap_or(1);
            let extra = ex.extra_attempts.unwrap_or(0);
            let att = ex.attempt.unwrap_or(0);
            let retriable =
                ex.is_completed() && (allowed < 1 || att < allowed + extra);
            if !retriable {
                return Ok(reject_json(
                    &call,
                    StatusCode::CONFLICT,
                    "a quiz submission already exists",
                ));
            }
            // a retry: `generate_submission` starts the next attempt on this row
            Some(ex.id)
        }
    } else {
        None
    };

    let generated_qdata: Option<String> = if quiz.quiz_data.is_none()
        && qdb::count_active_quiz_questions(pool, quiz.id).await? > 0
    {
        let zone = crate::time_parse::request_zone(&call.ctx).await?;
        let (qdata, _, _) =
            super::classic_writes::build_quiz_data_for_publish_in(pool, &quiz, now, &zone).await?;
        Some(qdata)
    } else {
        None
    };
    let mut quiz_for_gen = quiz.clone();
    if let Some(ref gd) = generated_qdata {
        quiz_for_gen.quiz_data = Some(gd.clone());
    }
    let sub_questions = if quiz_for_gen.quiz_data.is_some() {
        super::take_page::build_submission_questions_json(&quiz_for_gen)?
    } else {
        Vec::new()
    };
    let quiz_data_yaml = super::take_page::submission_quiz_data_yaml(
        &sub_questions,
        quiz_for_gen.quiz_data.as_deref(),
        None,
    );
    let ver = qdb::version_number(pool, "Quizzes::Quiz", quiz.id).await?;
    let extra_time = existing.as_ref().and_then(|s| s.extra_time).unwrap_or(0);
    let manually_unlocked = existing
        .as_ref()
        .is_some_and(|s| s.manually_unlocked.unwrap_or(false));
    let end_at = super::take_page::compute_submission_end_at(
        &quiz,
        extra_time,
        manually_unlocked,
        eff_lock,
        in_paced,
        now,
    );
    let token = random_hex_token();

    // `update_assignment_submission`: a quiz for an online_quiz assignment
    // links the user's submission when it saves
    let link_submission = match quiz.assignment_id {
        Some(aid) => match canvas_db::media_services_rows::quiz_assignment_submission(pool, aid, me).await? {
            Some((types, Some(sub))) if types.as_deref() == Some("online_quiz") => Some(sub),
            Some((types, None)) if types.as_deref() == Some("online_quiz") => {
                let sid = canvas_db::submissions_rows::find_or_create_submission_minimal(
                    pool,
                    course.id,
                    aid,
                    me,
                    course.root_account_id,
                    now,
                )
                .await?;
                Some(sid)
            }
            _ => None,
        },
        None => None,
    };

    let qs_id = qdb::create_or_start_first_quiz_submission(
        pool,
        settings_only_id,
        quiz.id,
        me,
        quiz.points_possible,
        quiz.root_account_id.or(Some(course.root_account_id)),
        ver as i32,
        &quiz_data_yaml,
        &token,
        end_at,
        now,
    )
    .await?;

    if let Some(sub) = link_submission {
        canvas_db::media_services_rows::link_quiz_submission(pool, qs_id, sub).await?;
    }

    let ev_data = json!({
        "quiz_version": ver,
        "quiz_data": super::take_page::event_quiz_data(sub_questions, quiz.quiz_data.as_deref()),
    });
    // the json column encodes through `ActiveSupport::JSON`
    let ev_data_str = crate::api::json::escape_html_entities(&serde_json::to_string(&ev_data).unwrap_or_default());
    let new_attempt = existing.as_ref().map_or(1, |s| s.attempt.unwrap_or(0) + 1);
    let _ = qdb::insert_quiz_submission_event(
        pool,
        qs_id,
        new_attempt,
        "submission_created",
        Some(&ev_data_str),
        None,
        quiz.root_account_id.or(Some(course.root_account_id)),
        now,
    )
    .await;

    let _ = qdb::log_asset_user_access_level(
        pool,
        me,
        "Course",
        course.id,
        course.root_account_id,
        &format!("quizzes:quiz_{}", quiz.id),
        "quizzes",
        "quizzes",
        quiz.title.as_deref(),
        true,
        now,
    )
    .await;

    let Some(created_qs) = qdb::find_quiz_submission(pool, Some(quiz.id), qs_id, false).await?
    else {
        return Err(crate::api::Fallback::AFTER_WRITE);
    };

    let body = render_quiz_submissions_payload(
        &call,
        pool,
        &course,
        &quiz,
        &[created_qs],
        None,
        &cp,
        &rights,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;
    Ok(call.json(body))
}

/// `POST /api/v1/quiz_submissions/{quiz_submission_id}/questions`
/// (`Quizzes::QuizSubmissionQuestionsController#answer`)
async fn submission_questions_answer_action(
    call: Call,
    raw_qs_id: String,
    lang: Option<String>,
    remote_ip: Option<std::net::IpAddr>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let Some(qs) = resolve_quiz_submission(pool, None, &raw_qs_id, me, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(quiz) = qdb::find_quiz_by_id(pool, qs.quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let course = match find_course(&call, &quiz.context_id.to_string()).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;


    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;
    let now = call.ctx.clock.now_naive();

    let can_update = quiz_submission_grants_right(
        pool, &course, &quiz, &qs, &rights, &cp, me, now, false, "update",
    )
    .await?;
    if !can_update {
        return Ok(reject_json(
            &call,
            StatusCode::FORBIDDEN,
            "you are not allowed to update questions for this quiz submission",
        ));
    }

    if qs.is_completed() {
        return Ok(reject_json(
            &call,
            StatusCode::BAD_REQUEST,
            "quiz submission is already complete",
        ));
    }
    if qs
        .end_at
        .is_some_and(|e| e < now - chrono::TimeDelta::minutes(5))
    {
        return Ok(reject_json(
            &call,
            StatusCode::BAD_REQUEST,
            "quiz submission is overdue",
        ));
    }
    if quiz.cant_go_back {
        return Ok(reject_json(
            &call,
            StatusCode::NOT_IMPLEMENTED,
            "that type of quizzes is not supported yet",
        ));
    }
    if let Some(code) = quiz.access_code.as_deref().filter(|s| !s.trim().is_empty()) {
        if call.params.get("access_code") != Some(code) {
            return Ok(reject_json(
                &call,
                StatusCode::FORBIDDEN,
                "invalid access code",
            ));
        }
    }
    // `participant.ip_address = request.remote_ip`
    if super::common::ip_denied(quiz.ip_filter.as_deref(), remote_ip)? {
        return Ok(reject_json(&call, StatusCode::FORBIDDEN, "IP address denied"));
    }
    let provided_tok = call.params.get("validation_token");
    if qs.validation_token.as_deref() != provided_tok || provided_tok.is_none() {
        return Ok(reject_json(&call, StatusCode::FORBIDDEN, "invalid token"));
    }
    let Some(raw_att) = call.params.get("attempt") else {
        return Ok(reject_json(&call, StatusCode::BAD_REQUEST, "invalid attempt"));
    };
    let Ok(req_att) = raw_att.trim().parse::<i32>() else {
        return Ok(reject_json(&call, StatusCode::BAD_REQUEST, "invalid attempt"));
    };
    if !qs.is_preview() && qs.attempt != Some(req_att) {
        return Ok(reject_json(
            &call,
            StatusCode::BAD_REQUEST,
            &format!("attempt {req_att} can not be modified"),
        ));
    }

    let empty_list = Param::List(Vec::new());
    let mut answers_by_qid: HashMap<i64, &Param> = HashMap::new();
    let mut ordered_qids: Vec<i64> = Vec::new();
    if let Some(Param::List(items)) = call.params.value("quiz_questions") {
        for item in items {
            let Param::Hash(obj) = item else { continue };
            let Some(qid) = obj
                .get("id")
                .and_then(Param::text)
                .and_then(|s| s.trim().parse::<i64>().ok())
            else {
                continue;
            };
            let ans_param = match obj.get("answer") {
                Some(Param::Null) | None => &empty_list,
                Some(p) => p,
            };
            if !answers_by_qid.contains_key(&qid) {
                ordered_qids.push(qid);
            }
            answers_by_qid.insert(qid, ans_param);
        }
    }

    let loaded_qs = qdb::list_quiz_questions_by_ids(pool, &ordered_qids).await?;
    let quiz_questions: Vec<_> = loaded_qs
        .into_iter()
        .filter(|q| q.quiz_id == Some(quiz.id))
        .collect();

    let parsed_qdata = decode_yaml_json(qs.quiz_data.as_deref())?;
    let qdata_arr = parsed_qdata
        .as_ref()
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut qdata_by_id: HashMap<i64, Value> = HashMap::new();
    for item in &qdata_arr {
        if let Some(id) = item.get("id").and_then(Value::as_i64) {
            qdata_by_id.insert(id, item.clone());
        }
    }

    let mut record = Map::new();
    for q in &quiz_questions {
        let Some(ans_param) = answers_by_qid.get(&q.id) else {
            continue;
        };
        let fallback_qd = decode_yaml_json(q.question_data.as_deref())?.unwrap_or_else(|| json!({}));
        let effective_qd = qdata_by_id.get(&q.id).unwrap_or(&fallback_qd);
        let qtype = effective_qd
            .get("question_type")
            .and_then(Value::as_str)
            .or_else(|| fallback_qd.get("question_type").and_then(Value::as_str))
            .unwrap_or("");
        match super::answer_serializers::serialize_submission_answer(
            qtype,
            q.id,
            effective_qd,
            ans_param,
        )? {
            Ok(serialized_entries) => {
                for (k, v) in serialized_entries {
                    record.insert(k, v);
                }
            }
            Err(err_msg) => {
                return Ok(reject_json(&call, StatusCode::BAD_REQUEST, &err_msg));
            }
        }
    }

    // `QuizSubmissionService#update_question`: `question_record` is a plain Ruby Hash
    // with string keys, merged with `{ validation_token:, cnt: 5 }` (Symbol keys).
    let mut incoming_entries: Vec<(yaml::Value, yaml::Value)> = record
        .into_iter()
        .map(|(k, v)| (yaml::Value::Str(k), json_to_yaml(&v)))
        .collect();
    incoming_entries.push((
        yaml::Value::Symbol("validation_token".into()),
        yaml::Value::Str(provided_tok.unwrap_or("").to_string()),
    ));
    incoming_entries.push((yaml::Value::Symbol("cnt".into()), yaml::Value::Int(5)));
    let incoming_yaml = yaml::Value::Hash(incoming_entries);
    let (new_yaml, snap_yaml, sub_map) = backup_submission_data_yaml(
        qs.submission_data.as_deref(),
        incoming_yaml,
        qs.attempt.unwrap_or(req_att),
    )?;

    let quiz_data_yaml = match qs.quiz_data.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(s) => crate::api::raised::yaml(s)?,
        None => yaml::Value::Array(Vec::new()),
    };
    // the answer as rendered, before any write: a rewrite can fall back
    let mut qsq_out = Vec::with_capacity(quiz_questions.len());
    for q in &quiz_questions {
        let qd = qdata_by_id.get(&q.id);
        let mut base_json = serialize_question_json(q, qd, true, false, None)?;
        rewrite_question_html(&call, &mut base_json, course.id, &format!("quiz_submission_{}", qs.id))
            .await?;
        let mut obj = match base_json {
            Value::Object(m) => m,
            _ => Map::new(),
        };
        let qtype = obj
            .get("question_type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let flagged = value_to_bool(sub_map.get(&format!("question_{}_marked", q.id)));
        let ans = deserialize_submission_answer(&qtype, q.id, qd.unwrap_or(&Value::Null), &sub_map)?;
        obj.insert("flagged".into(), Value::Bool(flagged));
        obj.insert("answer".into(), ans);
        qsq_out.push(Value::Object(obj));
    }
    let event = super::submit::question_answered_event(&quiz_data_yaml, &sub_map)?;

    if let Some(snap) = snap_yaml {
        let _ = qdb::insert_quiz_submission_snapshot(pool, qs.id, qs.attempt.unwrap_or(req_att), &snap, now).await;
    }

    let encoded_yaml = yaml::encode(&new_yaml);
    qdb::update_quiz_submission_data(pool, qs.id, qs.user_id, &encoded_yaml).await?;
    if let Some(answers) = event {
        super::submit::insert_answered_event(pool, &qs, qs.attempt.unwrap_or(req_att), answers, now).await?;
    }

    Ok(call.json(json!({ "quiz_submission_questions": qsq_out })))
}

/// Exact port of `Quizzes::QuizSubmission#backup_submission_data(params)` preserving
/// Ruby `Hash` (with Symbol keys `:validation_token`, `:cnt`, `:attempt`) vs
/// `ActiveSupport::HashWithIndifferentAccess` (all String keys) and snapshot timing.
fn backup_submission_data_yaml(
    existing_raw: Option<&str>,
    incoming: yaml::Value,
    attempt: i32,
) -> Result<(yaml::Value, Option<String>, Map<String, Value>), Fallback> {
    use yaml::Value as Y;
    let existing = match existing_raw.filter(|s| !s.trim().is_empty()) {
        Some(s) => crate::api::raised::yaml(s)?,
        None => Y::Hash(Vec::new()),
    };

    let same_attempt = match &existing {
        Y::Hash(entries) => entries.iter().any(|(k, v)| {
            matches!(k, Y::Symbol(s) if s == "attempt") && matches!(v, Y::Int(n) if *n == i64::from(attempt))
        }),
        Y::HashWithIndifferentAccess(entries) => entries.iter().any(|(k, v)| {
            matches!(k, Y::Str(s) | Y::Symbol(s) if s == "attempt") && matches!(v, Y::Int(n) if *n == i64::from(attempt))
        }),
        _ => false,
    };

    fn key_eq(a: &Y, b: &Y, indifferent: bool) -> bool {
        if indifferent {
            match (a, b) {
                (Y::Str(x) | Y::Symbol(x), Y::Str(y) | Y::Symbol(y)) => x == y,
                _ => a == b,
            }
        } else {
            a == b
        }
    }

    fn set_entry(entries: &mut Vec<(Y, Y)>, key: Y, val: Y, indifferent: bool) {
        let key = if indifferent {
            match key {
                Y::Symbol(s) => Y::Str(s),
                other => other,
            }
        } else {
            key
        };
        if let Some((_, existing_v)) = entries.iter_mut().find(|(k, _)| key_eq(k, &key, indifferent)) {
            *existing_v = val;
        } else {
            entries.push((key, val));
        }
    }

    fn get_sym<'a>(entries: &'a [(Y, Y)], name: &str, indifferent: bool) -> Option<&'a Y> {
        entries.iter().find_map(|(k, v)| {
            let matched = if indifferent {
                matches!(k, Y::Str(s) | Y::Symbol(s) if s == name)
            } else {
                matches!(k, Y::Symbol(s) if s == name)
            };
            matched.then_some(v)
        })
    }

    fn deep_merge_yaml(dst: &mut Vec<(Y, Y)>, src: Vec<(Y, Y)>, indifferent: bool) {
        for (k, v) in src {
            let norm_k = if indifferent {
                match k {
                    Y::Symbol(s) => Y::Str(s),
                    other => other,
                }
            } else {
                k
            };
            if let Some((_, existing_v)) = dst.iter_mut().find(|(dk, _)| key_eq(dk, &norm_k, indifferent)) {
                match (existing_v, v) {
                    (Y::Hash(de), Y::Hash(se) | Y::HashWithIndifferentAccess(se)) => {
                        deep_merge_yaml(de, se, false);
                    }
                    (Y::HashWithIndifferentAccess(de), Y::Hash(se) | Y::HashWithIndifferentAccess(se)) => {
                        deep_merge_yaml(de, se, true);
                    }
                    (slot, val) => *slot = val,
                }
            } else {
                dst.push((norm_k, v));
            }
        }
    }

    let snap_before_mutation = if same_attempt { Some(incoming.clone()) } else { None };
    let (mut entries, indifferent) = if same_attempt {
        let src_entries = match incoming {
            Y::Hash(e) | Y::HashWithIndifferentAccess(e) => e,
            _ => Vec::new(),
        };
        match existing {
            Y::Hash(mut de) => {
                deep_merge_yaml(&mut de, src_entries, false);
                (de, false)
            }
            Y::HashWithIndifferentAccess(mut de) => {
                deep_merge_yaml(&mut de, src_entries, true);
                (de, true)
            }
            _ => (src_entries, false),
        }
    } else {
        match incoming {
            Y::Hash(e) => (e, false),
            Y::HashWithIndifferentAccess(e) => (e, true),
            _ => (Vec::new(), false),
        }
    };

    // `new_params[:attempt] = attempt`
    set_entry(&mut entries, Y::Symbol("attempt".into()), Y::Int(i64::from(attempt)), indifferent);
    // `new_params[:cnt] ||= 0; new_params[:cnt] = (new_params[:cnt].to_i + 1) % 5`
    let prev_cnt = match get_sym(&entries, "cnt", indifferent) {
        Some(Y::Int(n)) => *n,
        Some(Y::Str(s)) => s.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    };
    let next_cnt = (prev_cnt + 1) % 5;
    set_entry(&mut entries, Y::Symbol("cnt".into()), Y::Int(next_cnt), indifferent);

    let new_yaml = if indifferent {
        Y::HashWithIndifferentAccess(entries)
    } else {
        Y::Hash(entries)
    };
    let snap_yaml = if next_cnt == 1 {
        let snap_val = snap_before_mutation.as_ref().unwrap_or(&new_yaml);
        Some(yaml::encode(snap_val))
    } else {
        None
    };
    let sub_map = match super::common::yaml_to_json(&new_yaml) {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    Ok((new_yaml, snap_yaml, sub_map))
}

// ============================================================================
// Classic web `GET /courses/{course_id}/quizzes/{quiz_id}/submissions/{id}`
// (`Quizzes::QuizSubmissionsController#show`): redirect to the quiz history.
// ============================================================================

pub async fn web_submission_show(
    State(app): State<AppState>,
    Path((course_id, quiz_id, submission_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    crate::page::serve(app, req, move |req| {
        web_submission_show_action(req, headers, course_id, quiz_id, submission_id)
    })
    .await
}

async fn web_submission_show_action(
    req: crate::page::Req,
    headers: axum::http::HeaderMap,
    raw_course_id: String,
    raw_quiz_id: String,
    raw_sub_id: String,
) -> Result<Response, Fallback> {
    use super::not_found::{Before, course_not_found, find_active_course, quiz_not_found, quiz_unauthorized_on};
    crate::api::format::segment(&raw_course_id)?;
    crate::api::format::segment(&raw_quiz_id)?;
    crate::api::format::segment(&raw_sub_id)?;
    if req.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let Some(course_id) = find_active_course(&req, &raw_course_id, "").await? else {
        return Box::pin(course_not_found(&req, &headers, Before::NoTab)).await;
    };
    let shell = crate::page::Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    let Some(quiz_id) = crate::api::find::find_id(&raw_quiz_id)? else {
        return Box::pin(quiz_not_found(&req, &shell, course_id, &headers, Before::NoTab)).await;
    };
    let Some(quiz) = qdb::find_course_quiz(pool, course_id, quiz_id).await? else {
        return Box::pin(quiz_not_found(&req, &shell, course_id, &headers, Before::NoTab)).await;
    };
    let me = shell.user.id;
    let Some(qs) = resolve_quiz_submission(pool, Some(quiz.id), &raw_sub_id, Some(me), false).await?
    else {
        return Box::pin(quiz_not_found(&req, &shell, course_id, &headers, Before::NoTab)).await;
    };
    let ctx = crate::page::CourseShell::load(
        &req,
        &shell,
        course_id,
        &[
            "read",
            "read_as_admin",
            "manage",
            "manage_course_content_edit",
            "manage_assignments_add",
            "manage_assignments_edit",
            "manage_assignments_delete",
            "manage_grades",
            "view_all_grades",
            "participate_as_student",
            // `course_perms_from_shell` reads these three; unloaded, it panics
            "view_quiz_answer_audits",
            "read_sis",
            "manage_sis",
        ],
    )
    .await?;
    let course_env = canvas_db::page_env_store::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let course = canvas_db::serializer_rows::courses(pool, &[course_id])
        .await?
        .into_iter()
        .next()
        .ok_or(Fallback::NOT_FOUND)?;
    let cp = super::show_page::course_perms_from_shell(
        pool,
        &ctx,
        course_id,
        course_env.is_public.unwrap_or(false),
        me,
    )
    .await?;
    let now = req.ctx.clock.now_naive();
    let has_gp = qdb::course_has_grading_periods(pool, course_id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, Some(me), true, has_gp, now).await?;
    let can_read = quiz_submission_grants_right(
        pool, &course, &quiz, &qs, &rights, &cp, Some(me), now, false, "read",
    )
    .await?;
    if !can_read {
        let public = course_env.is_public.unwrap_or(false).then(|| course_env.name.unwrap_or_default());
        return quiz_unauthorized_on(&req, &shell, ctx, &headers, public, Map::new(), None).await;
    }
    let mut url = format!(
        "{}/courses/{}/quizzes/{}/history",
        shell.base_url, course.id, quiz.id
    );
    if let Some(uid) = qs.user_id {
        url.push_str(&format!("?user_id={uid}"));
    }
    super::super::modules::redirect_302(&url, true)
}

