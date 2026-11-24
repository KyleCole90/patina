//! Quiz Reports (`quiz_reports#{index,show,create,abort}`),
//! Quiz Statistics (`quiz_statistics#index`),
//! Outstanding Quiz Submissions (`outstanding_quiz_submissions#{index,grade}`),
//! and Quiz Submission Users (`quiz_submission_users#index`).

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_db::quizzes_store::{self as qdb, QuizRow, QuizStatisticsRow};
use canvas_jobs::progress::{self, Progress};
use canvas_jobs::ruby::{self, Target};
use canvas_jobs::queue::Strand;
use serde_json::{Map, Value, json};

use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, unauthorized,
};
use super::common::{
    accepts_jsonapi, eval_course_perms, eval_quiz_rights, fmt_time, load_course_perm, parse_id,
    quiz_visible_to_user,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};

const REPORT_TYPES: &[&str] = &["student_analysis", "item_analysis"];
const DEFAULT_MAX_QUESTIONS: i64 = 100;
const DEFAULT_MAX_SUBMISSIONS: i64 = 1000;

fn parse_bool_str(v: Option<&str>) -> bool {
    matches!(
        v.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("true" | "1" | "yes" | "on")
    )
}

fn status_symbol(status: StatusCode) -> &'static str {
    match status {
        StatusCode::BAD_REQUEST => "bad_request",
        StatusCode::UNAUTHORIZED => "unauthorized",
        StatusCode::FORBIDDEN => "forbidden",
        StatusCode::NOT_FOUND => "not_found",
        StatusCode::CONFLICT => "conflict",
        StatusCode::UNPROCESSABLE_ENTITY => "unprocessable_entity",
        _ => "error",
    }
}

fn reject_json(call: &Call, status: StatusCode, msg: &str) -> Response {
    call.enc.render(
        status,
        json!({ "message": msg, "status": status_symbol(status) }),
    )
}

// ============================================================================
// Route entrypoints
// ============================================================================

pub async fn reports_index(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let jsonapi = accepts_jsonapi(req.headers());
    api::serve(app, req, move |call| {
        reports_index_action(call, course_id, quiz_id, lang, jsonapi)
    })
    .await
}

pub async fn reports_show(
    State(app): State<AppState>,
    Path((course_id, quiz_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let jsonapi = accepts_jsonapi(req.headers());
    api::serve(app, req, move |call| {
        reports_show_action(call, course_id, quiz_id, id, lang, jsonapi)
    })
    .await
}

pub async fn reports_create(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let jsonapi = accepts_jsonapi(req.headers());
    api::serve_json(app, req, move |call| {
        reports_create_action(call, course_id, quiz_id, lang, jsonapi)
    })
    .await
}

pub async fn reports_abort(
    State(app): State<AppState>,
    Path((course_id, quiz_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        reports_abort_action(call, course_id, quiz_id, id, lang)
    })
    .await
}

pub async fn statistics_index(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        statistics_index_action(call, course_id, quiz_id, lang)
    })
    .await
}

pub async fn outstanding_index(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        outstanding_index_action(call, course_id, quiz_id, lang)
    })
    .await
}

pub async fn outstanding_grade(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        outstanding_grade_action(call, course_id, quiz_id, lang)
    })
    .await
}

pub async fn submission_users_index(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        submission_users_index_action(call, course_id, quiz_id, lang)
    })
    .await
}

// ============================================================================
// Shared quiz + read_statistics authorization helper
// ============================================================================

async fn authorize_quiz_statistics(
    call: &Call,
    raw_course_id: &str,
    raw_quiz_id: &str,
    lang: Option<&str>,
) -> Result<Result<(canvas_db::serializer_rows::Course, QuizRow, bool), Response>, Fallback> {
    if let Some(resp) = require_user(call)? {
        return Ok(Err(resp));
    }
    english(call, lang).await?;
    let course = match find_course(call, raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(Err(resp)),
    };
    english_context(call, &course).await?;
    let Some(quiz_id) = parse_id(raw_quiz_id)? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp).await?;
    if !rights.read_statistics {
        return Ok(Err(unauthorized(call)));
    }
    let include_sis = cp.read_sis || cp.manage_sis;
    Ok(Ok((course, quiz, include_sis)))
}

async fn current_statistics_for(
    pool: &canvas_db::PgPool,
    quiz: &QuizRow,
    report_type: &str,
    mut includes_all_versions: bool,
    mut includes_sis_ids: bool,
    now: chrono::NaiveDateTime,
) -> Result<QuizStatisticsRow, Fallback> {
    if report_type == "item_analysis" {
        includes_all_versions = true;
        includes_sis_ids = false;
    }
    let anonymous = quiz.anonymous_submissions;
    let last_completed = qdb::latest_completed_submission_updated_at(pool, quiz.id).await?;
    let base_activity = quiz.published_at.or(Some(quiz.created_at));
    let last_quiz_activity = match (base_activity, last_completed) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };

    if let Some(cand) = qdb::find_current_quiz_statistics(
        pool,
        quiz.id,
        report_type,
        includes_all_versions,
        includes_sis_ids,
        anonymous,
    )
    .await?
    {
        if last_quiz_activity.is_none_or(|act| cand.created_at >= act) {
            return Ok(cand);
        }
    }

    let created = qdb::insert_quiz_statistics(
        pool,
        quiz.id,
        report_type,
        includes_all_versions,
        includes_sis_ids,
        anonymous,
        now,
    )
    .await?;
    Ok(created)
}

async fn serialize_quiz_report(
    call: &Call,
    pool: &canvas_db::PgPool,
    course_id: i64,
    quiz: &QuizRow,
    stat: &QuizStatisticsRow,
    includes: &[&str],
    jsonapi: bool,
) -> Result<Value, Fallback> {
    // If a CSV attachment exists, fall back to Rails so AttachmentSerializer matches byte-for-byte.
    if qdb::find_quiz_statistics_attachment_id(pool, stat.id)
        .await?
        .is_some()
    {
        return Err(Fallback("quiz_report with csv attachment"));
    }

    let mut conn = pool.acquire().await?;
    let prog: Option<Progress> =
        progress::last(&mut conn, "Quizzes::QuizStatistics", "Quizzes::QuizStatistics", stat.id)
            .await?;

    let rt = stat.report_type.as_deref().unwrap_or("");
    let readable_type = match rt {
        "student_analysis" => "Student Analysis",
        "item_analysis" => "Item Analysis",
        other => other,
    };
    let generatable = if rt == "item_analysis" {
        !quiz.is_survey()
    } else {
        true
    };

    let url = format!(
        "{}/api/v1/courses/{}/quizzes/{}/reports/{}",
        call.origin, course_id, quiz.id, stat.id
    );

    let mut m = Map::new();
    if jsonapi {
        m.insert("id".into(), json!(stat.id.to_string()));
    } else {
        m.insert("id".into(), json!(stat.id));
    }
    m.insert("report_type".into(), json!(rt));
    m.insert("readable_type".into(), json!(readable_type));
    m.insert(
        "includes_all_versions".into(),
        json!(stat.includes_all_versions.unwrap_or(false)),
    );
    m.insert(
        "includes_sis_ids".into(),
        json!(stat.includes_sis_ids.unwrap_or(false)),
    );
    m.insert("generatable".into(), json!(generatable));
    m.insert("anonymous".into(), json!(stat.anonymous.unwrap_or(false)));
    m.insert("url".into(), json!(url));
    if !jsonapi {
        if let Some(ref p) = prog {
            m.insert(
                "progress_url".into(),
                json!(format!("{}/api/v1/progress/{}", call.origin, p.id)),
            );
        }
    }
    m.insert("created_at".into(), fmt_time(Some(stat.created_at)));
    m.insert("updated_at".into(), fmt_time(Some(stat.updated_at)));
    if let Some(ref p) = prog {
        if includes.contains(&"progress") {
            m.insert("progress".into(), p.json(None, &call.origin));
        }
    }
    if jsonapi {
        m.insert(
            "links".into(),
            json!({
                "quiz": format!("{}/api/v1/courses/{}/quizzes/{}", call.origin, course_id, quiz.id)
            }),
        );
    } else {
        m.insert("quiz_id".into(), json!(quiz.id));
    }
    Ok(Value::Object(m))
}

// ============================================================================
// Quiz Reports actions
// ============================================================================

async fn reports_index_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
    jsonapi: bool,
) -> Outcome {
    let (course, quiz, include_sis) =
        match authorize_quiz_statistics(&call, &raw_course_id, &raw_quiz_id, lang.as_deref())
            .await?
        {
            Ok(v) => v,
            Err(resp) => return Ok(resp),
        };
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let all_versions = parse_bool_str(call.params.get("includes_all_versions"));

    let mut out = Vec::with_capacity(REPORT_TYPES.len());
    for &rt in REPORT_TYPES {
        let stat =
            current_statistics_for(pool, &quiz, rt, all_versions, include_sis, now).await?;
        let obj = serialize_quiz_report(
            &call,
            pool,
            course.id,
            &quiz,
            &stat,
            &["file", "progress"],
            jsonapi,
        )
        .await?;
        out.push(obj);
    }

    if jsonapi {
        Ok(call.json(json!({ "quiz_reports": out })))
    } else {
        Ok(call.json(Value::Array(out)))
    }
}

async fn reports_show_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    raw_id: String,
    lang: Option<String>,
    jsonapi: bool,
) -> Outcome {
    let (course, quiz, _include_sis) =
        match authorize_quiz_statistics(&call, &raw_course_id, &raw_quiz_id, lang.as_deref())
            .await?
        {
            Ok(v) => v,
            Err(resp) => return Ok(resp),
        };
    let Some(stat_id) = parse_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(stat) = qdb::find_quiz_statistics_by_id(pool, quiz.id, stat_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let inc_list = backward_compatible_includes(&call, jsonapi);
    let inc_refs: Vec<&str> = inc_list.iter().map(String::as_str).collect();
    let obj = serialize_quiz_report(&call, pool, course.id, &quiz, &stat, &inc_refs, jsonapi)
        .await?;
    if jsonapi {
        Ok(call.json(json!({ "quiz_reports": [obj] })))
    } else {
        Ok(call.json(obj))
    }
}

async fn reports_create_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
    jsonapi: bool,
) -> Outcome {
    let (course, quiz, include_sis) =
        match authorize_quiz_statistics(&call, &raw_course_id, &raw_quiz_id, lang.as_deref())
            .await?
        {
            Ok(v) => v,
            Err(resp) => return Ok(resp),
        };

    let report_node = if jsonapi {
        call.params.value("quiz_reports").and_then(|n| match n {
            Param::List(items) => items.first(),
            other => Some(other),
        })
    } else {
        call.params.value("quiz_report")
    };
    let report_type = report_node
        .and_then(|n| n.get("report_type"))
        .and_then(Param::text)
        .unwrap_or("");
    if !REPORT_TYPES.contains(&report_type) {
        return Ok(reject_json(
            &call,
            StatusCode::BAD_REQUEST,
            "invalid quiz report type",
        ));
    }
    let all_versions = parse_bool_str(
        report_node
            .and_then(|n| n.get("includes_all_versions"))
            .and_then(Param::text),
    );

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let stat =
        current_statistics_for(pool, &quiz, report_type, all_versions, include_sis, now).await?;

    let has_att = qdb::find_quiz_statistics_attachment_id(pool, stat.id)
        .await?
        .is_some();
    let mut conn = pool.acquire().await?;
    let existing_prog =
        progress::last(&mut conn, "Quizzes::QuizStatistics", "Quizzes::QuizStatistics", stat.id)
            .await?;

    if let Some(ref p) = existing_prog {
        if p.pending() {
            return Ok(reject_json(
                &call,
                StatusCode::CONFLICT,
                "report is already being generated",
            ));
        }
        if p.workflow_state == "failed" {
            let strand = format!("quiz_statistics_{}_{}", quiz.id, stat.id);
            qdb::delete_progress_and_strand_jobs(pool, p.id, &strand).await?;
        }
    }

    if !has_att && existing_prog.as_ref().is_none_or(|p| p.workflow_state == "failed") {
        // Replicate `Quizzes::QuizStatistics#generate_csv_in_background`:
        // create progress (completion = 0, workflow_state = queued) + enqueue Progress::Work.
        let mut pconn = pool.acquire().await?;
        let mut prog = progress::create(
            &mut pconn,
            "Quizzes::QuizStatistics",
            "Quizzes::QuizStatistics",
            stat.id,
            None,
            now,
        )
        .await?;
        drop(pconn);
        qdb::set_progress_completion_zero(pool, prog.id).await?;
        prog.completion = Some(0.0);
        let default_shard = canvas_db::default_shard_id(pool).await?;
        let mut opts = ruby::progress_job_options(ruby::shard_id_from_default(default_shard));
        opts.strand = Strand::One(format!("quiz_statistics_{}_{}", quiz.id, stat.id));
        let mut tx = pool.begin().await?;
        ruby::progress_process_job(
            &mut tx,
            &prog,
            Target::ActiveRecord {
                class: "Quizzes::QuizStatistics".into(),
                id: stat.id,
            },
            "__process_csv_job",
            vec![],
            vec![],
            opts,
            false,
            now,
        )
        .await
        .map_err(|_| Fallback("quiz_report enqueue progress_process_job"))?;
        tx.commit().await?;
    }

    let inc_list = backward_compatible_includes(&call, jsonapi);
    let inc_refs: Vec<&str> = inc_list.iter().map(String::as_str).collect();
    let obj = serialize_quiz_report(&call, pool, course.id, &quiz, &stat, &inc_refs, jsonapi)
        .await?;
    if jsonapi {
        Ok(call.json(json!({ "quiz_reports": [obj] })))
    } else {
        Ok(call.json(obj))
    }
}

async fn reports_abort_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    let (_course, quiz, _include_sis) =
        match authorize_quiz_statistics(&call, &raw_course_id, &raw_quiz_id, lang.as_deref())
            .await?
        {
            Ok(v) => v,
            Err(resp) => return Ok(resp),
        };
    let Some(stat_id) = parse_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(stat) = qdb::find_quiz_statistics_by_id(pool, quiz.id, stat_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    // Case 1: already generated CSV attachment -> fallback to Rails `destroy_permanently_plus`
    if qdb::find_quiz_statistics_attachment_id(pool, stat.id)
        .await?
        .is_some()
    {
        return Err(Fallback("quiz_report abort destroys csv attachment"));
    }

    let mut conn = pool.acquire().await?;
    let prog =
        progress::last(&mut conn, "Quizzes::QuizStatistics", "Quizzes::QuizStatistics", stat.id)
            .await?;
    let Some(p) = prog else {
        return Ok(reject_json(
            &call,
            StatusCode::UNPROCESSABLE_ENTITY,
            "report is not being generated",
        ));
    };
    if p.workflow_state != "queued" && p.workflow_state != "failed" {
        return Ok(reject_json(
            &call,
            StatusCode::UNPROCESSABLE_ENTITY,
            "report generation can not be aborted",
        ));
    }

    let strand = format!("quiz_statistics_{}_{}", quiz.id, stat.id);
    qdb::delete_progress_and_strand_jobs(pool, p.id, &strand).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

fn backward_compatible_includes(call: &Call, jsonapi: bool) -> Vec<String> {
    if jsonapi {
        call.params
            .list("include")
            .into_iter()
            .filter(|s| *s == "file" || *s == "progress")
            .map(String::from)
            .collect()
    } else {
        vec!["file".to_string()]
    }
}

// ============================================================================
// Quiz Statistics (`quiz_statistics#index`)
// ============================================================================

async fn statistics_index_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
) -> Outcome {
    let (_course, quiz, _include_sis) =
        match authorize_quiz_statistics(&call, &raw_course_id, &raw_quiz_id, lang.as_deref())
            .await?
        {
            Ok(v) => v,
            Err(resp) => return Ok(resp),
        };
    let pool = call.ctx.app.db.default_pool();
    let max_q = qdb::get_setting_i64(pool, "quiz_statistics_max_questions", DEFAULT_MAX_QUESTIONS)
        .await?;
    let max_s =
        qdb::get_setting_i64(pool, "quiz_statistics_max_submissions", DEFAULT_MAX_SUBMISSIONS)
            .await?;
    let q_count = qdb::count_active_quiz_questions(pool, quiz.id).await?;
    let s_count = qdb::count_quiz_submissions(pool, quiz.id).await?;
    if q_count > max_q || s_count > max_s {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    // Aggregate item/point-biserial statistics computation falls back to Rails.
    Err(Fallback("quiz_statistics aggregate calculation"))
}

// ============================================================================
// Outstanding Quiz Submissions (`outstanding_quiz_submissions#{index,grade}`)
// ============================================================================

async fn outstanding_index_action(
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
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    if !cp.manage_grades {
        return Ok(unauthorized(&call));
    }

    let now = call.ctx.clock.now_naive();
    let outstanding = qdb::list_outstanding_quiz_submissions(pool, quiz.id, now).await?;
    let Some(page) = Page::from_params(&call.params, outstanding.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let slice = page.slice(&outstanding);
    // If there are outstanding rows with users to sideload, fall back so `user_json` sideload matches exactly.
    if !slice.is_empty() {
        return Err(Fallback("outstanding_quiz_submissions non-empty user sideload"));
    }

    let base_url = format!("{}/api/v1/courses/{}/quizzes", call.origin, course.id);
    let link = page.link_header(&base_url, &call.params);
    Ok(api::with_link(
        call.json(json!({
            "meta": { "primaryCollection": "quiz_submissions" },
            "quiz_submissions": [],
            "users": []
        })),
        &link,
    ))
}

async fn outstanding_grade_action(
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
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    if !cp.manage_grades {
        return Ok(unauthorized(&call));
    }

    let raw_ids = call.params.list("quiz_submission_ids");
    let mut ids = Vec::new();
    for s in raw_ids {
        if let Ok(id) = s.parse::<i64>() {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let now = call.ctx.clock.now_naive();
    let outstanding = qdb::list_outstanding_quiz_submissions(pool, quiz.id, now).await?;
    let any_matching = outstanding.iter().any(|qs| ids.contains(&qs.id));
    if !any_matching {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    // Grading writes version snapshots + linked Assignment Submission grades -> fallback to Rails.
    Err(Fallback("outstanding_quiz_submissions grade_by_ids write"))
}

// ============================================================================
// Quiz Submission Users (`quiz_submission_users#index`)
// ============================================================================

async fn submission_users_index_action(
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
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    // `user_has_teacher_level_access?`: read_as_admin || manage_grades
    if !(cp.read_as_admin || cp.manage_grades) {
        return Ok(unauthorized(&call));
    }

    // Check if there are any students; for non-empty or complex includes/DA, fall back to Rails.
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&_> = all_ovs.iter().collect();
    let _ = quiz_visible_to_user(&quiz, &cp, me, &q_ovs, &ov_students, &[])?;

    if quiz.only_visible_to_overrides || !all_ovs.is_empty() {
        return Err(Fallback("quiz_submission_users differentiated assignments"));
    }
    let student_ids = qdb::course_student_user_ids(pool, course.id, None).await?;
    let submitted_param = call.params.get("submitted");
    let filtered_ids: Vec<i64> = if let Some(s) = submitted_param {
        let want_submitted = parse_bool_str(Some(s));
        let subs = qdb::list_quiz_submissions_for_users(pool, quiz.id, &student_ids).await?;
        let sub_uids: HashMap<i64, ()> = subs
            .iter()
            .filter(|qs| qs.workflow_state != "settings_only")
            .filter_map(|qs| qs.user_id.map(|u| (u, ())))
            .collect();
        student_ids
            .into_iter()
            .filter(|uid| sub_uids.contains_key(uid) == want_submitted)
            .collect()
    } else {
        student_ids
    };

    if !filtered_ids.is_empty() {
        return Err(Fallback("quiz_submission_users non-empty user serializer"));
    }

    let per_page = call
        .params
        .get("per_page")
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(10)
        .min(100);
    let page_num = call
        .params
        .get("page")
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(1);
    let template = format!(
        "{}/api/v1/courses/{}/quizzes/{}/submission_users?page={{page}}",
        call.origin, course.id, quiz.id
    );
    Ok(call.json(json!({
        "meta": {
            "pagination": {
                "per_page": per_page,
                "page": page_num,
                "template": template,
                "page_count": 0,
                "count": 0
            }
        },
        "users": []
    })))
}
