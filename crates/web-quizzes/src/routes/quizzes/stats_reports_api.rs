//! Quiz Reports (`quiz_reports#{index,show,create,abort}`),
//! Quiz Statistics (`quiz_statistics#index`),
//! Outstanding Quiz Submissions (`outstanding_quiz_submissions#{index,grade}`),
//! and Quiz Submission Users (`quiz_submission_users#index`).

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_db::quizzes_store::{self as qdb, QuizRow, QuizStatisticsRow};
use canvas_flags::Env as FlagEnv;
use canvas_jobs::progress::{self, Progress};
use canvas_jobs::ruby::{self, Target};
use canvas_jobs::queue::Strand;
use canvas_policy::Policy;
use canvas_policy::files_facts::load_files;
use canvas_policy::ids::AccountId;
use canvas_serializers::attachment::{
    AttachmentNeed, AttachmentOpts, AttachmentRows, AttachmentUrlOpts, attachment_json,
};
use canvas_serializers::user::UserArgs;
use canvas_serializers::{Need, Rows, ProjectionError};
use serde_json::{Map, Value, json};

use super::super::courses::{
    Outcome, Perm, accept_language, english, english_context, find_course, require_user,
    ruby_array, unauthorized, view,
};
use super::common::{
    accepts_jsonapi, eval_course_perms, eval_quiz_rights, fmt_time, load_course_perm,
    overrides_grant_visibility_to_user, parse_id, serialize_quiz_submission_json,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
use crate::policy_flags::PolicyFlags;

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
        // (Rack 3.1 names 422 `unprocessable_content`)
        StatusCode::UNPROCESSABLE_ENTITY => "unprocessable_content",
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
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;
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

    // write-safety: fresh statistics row; Rails' rerun finds it current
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
    let att_id = qdb::find_quiz_statistics_attachment_id(pool, stat.id).await?;
    let file_json: Option<Value> = if let Some(aid) = att_id {
        if includes.contains(&"file") {
            let me = call.ctx.login.as_ref().map(|l| l.user.id);
            let domain_root = call.ctx.domain_root_account.id;
            let arows = AttachmentRows::load(
                pool,
                &AttachmentNeed {
                    attachments: vec![aid],
                    ..AttachmentNeed::default()
                },
                domain_root,
            )
            .await?;
            let site_admin = crate::site_admin::id(&call.ctx).await?;
            let mut fscope = arows.policy_scope(me, domain_root);
            fscope.accounts.push(AccountId(site_admin));
            let facts = load_files(pool, &fscope).await?;
            let mut pflags = PolicyFlags::new(&call.ctx.app.flags);
            let fenv = FlagEnv {
                pool,
                registry: &call.ctx.app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(domain_root),
                local: call.ctx.app.test_mode,
            };
            let now = call.ctx.clock.now_naive();
            let url_opts = AttachmentUrlOpts::default();
            let att_opts = AttachmentOpts::default();
            let obj = pflags
                .settle(&fenv, |features| {
                    let p = Policy::new(&facts, features, now);
                    attachment_json(
                        &p,
                        &arows,
                        me,
                        domain_root,
                        &call.origin,
                        aid,
                        &url_opts,
                        &att_opts,
                    )
                })
                .await?
                .map_err(Fallback::from)?;
            Some(Value::Object(obj))
        } else {
            None
        }
    } else {
        None
    };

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
        call.origin, crate::shard::to_param(course_id), crate::shard::to_param(quiz.id), crate::shard::to_param(stat.id)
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
                json!(format!("{}/api/v1/progress/{}", call.origin, crate::shard::to_param(p.id))),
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
    if let Some(fval) = file_json {
        m.insert("file".into(), fval);
    }
    if jsonapi {
        m.insert(
            "links".into(),
            json!({
                "quiz": format!("{}/api/v1/courses/{}/quizzes/{}", call.origin, crate::shard::to_param(course_id), crate::shard::to_param(quiz.id))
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
        // `progresses.create`: on the statistics' shard
        let mut ptx = canvas_db::shards::begin_translated(pool, stat.id).await?;
        let mut prog = progress::create(
            &mut ptx,
            "Quizzes::QuizStatistics",
            "Quizzes::QuizStatistics",
            stat.id,
            None,
            now,
        )
        .await?;
        ptx.commit().await?;
        qdb::set_progress_completion_zero(pool, prog.id).await?;
        prog.completion = Some(0.0);
        let default_shard = canvas_db::default_shard_id(pool).await?;
        let mut opts = ruby::progress_job_options(ruby::shard_id_from_default(default_shard));
        opts.strand = Strand::One(format!("quiz_statistics_{}_{}", quiz.id, stat.id));
        // The job row is on the login shard; the progress may not be: its
        // `delayed_job_id` is stamped on its own shard below.
        let mut tx = canvas_db::shards::begin_write(pool).await?;
        let enqueued = ruby::progress_process_job(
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
        .map_err(Fallback::after_write)?;
        tx.commit().await?;
        if canvas_core::id::GlobalId(prog.id).shard() != 0 {
            let mut ptx = canvas_db::shards::begin_translated(pool, prog.id).await.map_err(Fallback::after_write)?;
            if let Some(job_id) = enqueued.id() {
                canvas_db::gradebook_rows::set_progress_delayed_job_id(&mut *ptx, prog.id, &job_id.to_string(), now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
            ptx.commit().await.map_err(Fallback::after_write)?;
        }
    }

    let inc_list = backward_compatible_includes(&call, jsonapi);
    let inc_refs: Vec<&str> = inc_list.iter().map(String::as_str).collect();
    let obj = serialize_quiz_report(&call, pool, course.id, &quiz, &stat, &inc_refs, jsonapi)
        .await.map_err(crate::api::Fallback::after_write)?;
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

    // Case 1: a generated CSV: `csv_attachment.destroy_permanently_plus`, then
    // `statistics.progress&.destroy`
    if let Some(att_id) = qdb::find_quiz_statistics_attachment_id(pool, stat.id).await?
    {
        let progresses = qdb::quiz_statistics_progress_ids(pool, stat.id).await?;
        crate::routes::files::purge_generated_attachment(&call, att_id).await?;
        if let Some(pid) = progresses.first() {
            qdb::delete_progress_row(pool, *pid).await?;
        }
        return Ok(StatusCode::NO_CONTENT.into_response());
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
    let (course, quiz, include_sis) =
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
    // `@service.generate_aggregate_statistics(all_versions, includes_sis_ids:, section_ids:)`
    let all_versions = parse_bool_str(call.params.get("all_versions"));
    let section_ids = match call.params.has("section_ids") {
        false => None,
        true => {
            let raw = match call.params.get("section_ids") {
                Some(one) => vec![one],
                None => call.params.list("section_ids"),
            };
            let ids: Vec<i64> = raw
                .iter()
                .flat_map(|s| s.split(','))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(crate::api::paginate::ruby_to_i)
                .collect();
            (!ids.is_empty()).then_some(ids)
        }
    };
    let now = call.ctx.clock.now_naive();
    let student = current_statistics_for(pool, &quiz, "student_analysis", all_versions, include_sis, now).await?;
    let item = current_statistics_for(pool, &quiz, "item_analysis", true, false, now).await?;
    let stats = super::statistics::Stats {
        quiz: &quiz,
        course_id: course.id,
        all_versions: student.includes_all_versions.unwrap_or(false),
        anonymous: student.anonymous.unwrap_or(false),
        section_ids,
    };
    let (questions, submission_stats, multiple_attempts) = super::statistics::generate(pool, &stats).await?;
    let course_param = canvas_core::id::GlobalId(course.id).to_param();
    let quiz_param = canvas_core::id::GlobalId(quiz.id).to_param();
    // `show_speed_grader?`
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let speed_grader_url = match quiz.assignment_id {
        Some(aid) if quiz.is_published() => {
            let mut perm = load_course_perm(&call, course.id, &[]).await?;
            let cp = eval_course_perms(&mut perm, &course, me).await?;
            if cp.manage_grades || cp.view_all_grades {
                json!(format!("{}/courses/{course_param}/gradebook/speed_grader?assignment_id={aid}", call.origin))
            } else {
                Value::Null
            }
        }
        _ => Value::Null,
    };
    // url helpers on records: Switchman's short `S~L` to_param
    let base = format!("{}/courses/{course_param}/quizzes/{quiz_param}", call.origin);
    let mut m = Map::new();
    m.insert("id".into(), json!(student.id.to_string()));
    m.insert("url".into(), json!(format!("{}/api/v1/courses/{course_param}/quizzes/{quiz_param}/statistics", call.origin)));
    m.insert("html_url".into(), json!(format!("{base}/statistics")));
    m.insert("multiple_attempts_exist".into(), multiple_attempts);
    m.insert("generated_at".into(), fmt_time(Some(student.created_at.min(item.created_at))));
    m.insert("includes_all_versions".into(), json!(student.includes_all_versions.unwrap_or(false)));
    m.insert("includes_sis_ids".into(), json!(student.includes_sis_ids.unwrap_or(false)));
    m.insert("points_possible".into(), quiz.points_possible.map_or(Value::Null, |p| json!(p)));
    m.insert("anonymous_survey".into(), json!(quiz.is_survey() && quiz.anonymous_submissions));
    m.insert("speed_grader_url".into(), speed_grader_url);
    m.insert("quiz_submissions_zip_url".into(), json!(format!("{}/courses/{course_param}/quizzes/{}/submissions?zip=1", call.origin, quiz.id)));
    m.insert("question_statistics".into(), questions);
    m.insert("submission_statistics".into(), submission_stats);
    m.insert(
        "links".into(),
        json!({ "quiz": format!("{}/api/v1/courses/{course_param}/quizzes/{quiz_param}", call.origin) }),
    );
    let mut out = json!({ "quiz_statistics": [Value::Object(m)] });
    super::statistics::oj_floats(&mut out);
    Ok(call.json(out))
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

    let qs_ids: Vec<i64> = slice.iter().map(|s| s.id).collect();
    let ver_map = qdb::version_numbers_batch(pool, "Quizzes::QuizSubmission", &qs_ids).await?;
    let timer_autosubmit_disabled = quiz.disable_timer_autosubmission
        && super::common::feature_enabled(
            &call,
            canvas_db::feature_flags::ContextRef::Account(course.root_account_id),
            "timer_without_autosubmission",
        )
        .await?;

    let mut subs_out = Vec::with_capacity(slice.len());
    let mut uids: Vec<i64> = Vec::new();
    for qs in slice {
        let excused = match qs.submission_id {
            Some(sid) => qdb::submission_is_excused(pool, sid).await?,
            None => false,
        };
        let ver = ver_map.get(&qs.id).copied().unwrap_or(0);
        subs_out.push(serialize_quiz_submission_json(
            &call.origin,
            course.id,
            &quiz,
            qs,
            excused,
            ver,
            now,
            timer_autosubmit_disabled,
        ));
        if let Some(uid) = qs.user_id {
            if !uids.contains(&uid) {
                uids.push(uid);
            }
        }
    }

    let users_out: Vec<Value> = if uids.is_empty() {
        Vec::new()
    } else {
        let domain_root = call.ctx.domain_root_account.id;
        let need = Need {
            users: uids.clone(),
            course_json: vec![course.id],
            ..Need::default()
        };
        let rows = Rows::load(pool, &need, domain_root).await?;
        let mut uperm = Perm::load(&call, &rows.policy_scope(me, domain_root)).await?;
        let avatar_inc = vec!["avatar_url".to_string()];
        uperm
            .ask(|p| {
                let v = view(&call, p, &rows);
                let mut out = Vec::with_capacity(slice.len());
                for qs in slice {
                    let uid = qs.user_id.unwrap();
                    let obj = v.user_json(&UserArgs {
                        user: uid,
                        includes: &avatar_inc,
                        course: Some(course.id),
                        enrollments: None,
                        excludes: &[],
                    })?;
                    out.push(Value::Object(obj));
                }
                Ok::<_, ProjectionError>(out)
            })
            .await?
            .map_err(Fallback::from)?
    };

    let base_url = format!("{}/api/v1/courses/{}/quizzes", call.origin, crate::shard::to_param(course.id));
    let link = page.link_header(&base_url, &call.params);
    Ok(api::with_link(
        // `quiz_submissions_json` fills the hash in this order
        call.json(json!({
            "quiz_submissions": subs_out,
            "users": users_out,
            "meta": { "primaryCollection": "quiz_submissions" }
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
    let mut ids: Vec<i64> = Vec::new();
    for s in raw_ids {
        if let Ok(id) = s.parse::<i64>() {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let now = call.ctx.clock.now_naive();
    let timer_autosubmit_disabled = quiz.disable_timer_autosubmission
        && super::common::feature_enabled(
            &call,
            canvas_db::feature_flags::ContextRef::Account(course.root_account_id),
            "timer_without_autosubmission",
        )
        .await?;
    // `grade_by_ids`: `quiz.quiz_submissions.where(id:).select(&:needs_grading?)`
    let mut pending = Vec::new();
    for qs in qdb::quiz_submissions_by_ids(pool, quiz.id, &ids).await? {
        if !super::common::submission_needs_grading_full(pool, course.id, &quiz, &qs, now, timer_autosubmit_disabled, false, false).await? {
            continue;
        }
        pending.push(qs);
    }
    // each in the order Postgres returned them, as `select(&:needs_grading?).each`
    for qs in pending {
        super::submit::grade_outstanding(&call.ctx, &call.origin, &course, &quiz, qs, now).await?;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ============================================================================
// Quiz Submission Users (`quiz_submission_users#index`)
// ============================================================================

pub(super) async fn caller_limited_sections(
    pool: &canvas_db::PgPool,
    course_id: i64,
    cp: &super::common::CoursePerms,
    me: Option<i64>,
) -> Result<Option<Vec<i64>>, Fallback> {
    if !cp.user_has_been_admin {
        return Ok(None);
    }
    let Some(uid) = me else {
        return Ok(None);
    };
    let limits = qdb::user_admin_section_limits(pool, course_id, uid).await?;
    if !limits.is_empty() && limits.iter().all(|(lim, _)| *lim) {
        Ok(Some(limits.into_iter().filter_map(|(_, sid)| sid).collect()))
    } else {
        Ok(None)
    }
}

pub(super) async fn filter_students_for_differentiated_quiz(
    pool: &canvas_db::PgPool,
    course_id: i64,
    quiz: &QuizRow,
    all_student_ids: Vec<i64>,
) -> Result<Vec<i64>, Fallback> {
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    if all_ovs.iter().any(|o| o.context_module_id.is_some() || o.set_type == "Group")
        || !qdb::quiz_module_overrides(pool, course_id, quiz.id).await?.is_empty()
    {
        let mut visible = Vec::new();
        for id in all_student_ids {
            if canvas_db::modules_rows::visible_quiz_ids_for_students(pool, course_id, &[id])
                .await?.contains(&quiz.id) {
                visible.push(id);
            }
        }
        return Ok(visible);
    }
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&_> = all_ovs.iter().collect();
    let sec_map = qdb::user_student_section_ids_multi(pool, course_id, &all_student_ids).await?;
    let mut out = Vec::new();
    for uid in all_student_ids {
        let secs = sec_map.get(&uid).map(Vec::as_slice).unwrap_or(&[]);
        if overrides_grant_visibility_to_user(uid, &q_ovs, &ov_students, secs)? {
            out.push(uid);
        }
    }
    Ok(out)
}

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

    // Respect limited section visibility for TAs/teachers with section restrictions.
    let limited_secs = caller_limited_sections(pool, course.id, &cp, me).await?;

    let all_student_ids =
        qdb::course_students_ordered_with_inactive(pool, course.id, limited_secs.as_deref(), crate::api::locale::collation(crate::api::locale::current()))
            .await?;

    // Differentiated assignments filter (`able_to_see_quiz_in_course_with_da`)
    let visible_student_ids: Vec<i64> = if quiz.only_visible_to_overrides {
        filter_students_for_differentiated_quiz(pool, course.id, &quiz, all_student_ids).await?
    } else {
        all_student_ids
    };

    let submitted_param = call.params.get("submitted");
    let filtered_ids: Vec<i64> = if let Some(s) = submitted_param {
        let want_submitted = parse_bool_str(Some(s));
        let subs =
            qdb::list_quiz_submissions_for_users(pool, quiz.id, &visible_student_ids).await?;
        let sub_uids: HashMap<i64, ()> = subs
            .iter()
            .filter(|qs| qs.workflow_state != "settings_only")
            .filter_map(|qs| qs.user_id.map(|u| (u, ())))
            .collect();
        visible_student_ids
            .into_iter()
            .filter(|uid| sub_uids.contains_key(uid) == want_submitted)
            .collect()
    } else {
        visible_student_ids
    };

    let per_page = call
        .params
        .get("per_page")
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(30)
        .min(100);
    let page_num = call
        .params
        .get("page")
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(1);
    let total_count = filtered_ids.len();
    let page_count = if total_count == 0 {
        0
    } else {
        total_count.div_ceil(per_page)
    };
    let start = (page_num - 1).saturating_mul(per_page);
    let page_uids: Vec<i64> = if start >= total_count {
        Vec::new()
    } else {
        let end = (start + per_page).min(total_count);
        filtered_ids[start..end].to_vec()
    };

    let includes = ruby_array(&call.params, "include").unwrap_or_default();
    let inc_qs = includes.iter().any(|i| i == "quiz_submissions");
    let user_includes: Vec<String> = includes
        .iter()
        .filter(|i| i.as_str() != "quiz_submissions")
        .cloned()
        .collect();

    let mut qs_by_uid: HashMap<i64, qdb::QuizSubmissionRow> = HashMap::new();
    let mut qs_sideload: Vec<Value> = Vec::new();
    if inc_qs && !page_uids.is_empty() {
        let subs = qdb::list_quiz_submissions_for_users(pool, quiz.id, &page_uids).await?;
        let qs_ids: Vec<i64> = subs.iter().map(|s| s.id).collect();
        let ver_map = qdb::version_numbers_batch(pool, "Quizzes::QuizSubmission", &qs_ids).await?;
        let now = call.ctx.clock.now_naive();
        let timer_autosubmit_disabled = quiz.disable_timer_autosubmission
            && super::common::feature_enabled(
                &call,
                canvas_db::feature_flags::ContextRef::Account(course.root_account_id),
                "timer_without_autosubmission",
            )
            .await?;
        for qs in subs {
            if let Some(uid) = qs.user_id {
                qs_by_uid.insert(uid, qs);
            }
        }
        for &uid in &page_uids {
            if let Some(qs) = qs_by_uid.get(&uid) {
                let excused = match qs.submission_id {
                    Some(sid) => qdb::submission_is_excused(pool, sid).await?,
                    None => false,
                };
                let ver = ver_map.get(&qs.id).copied().unwrap_or(0);
                let mut val = serialize_quiz_submission_json(
                    &call.origin,
                    course.id,
                    &quiz,
                    qs,
                    excused,
                    ver,
                    now,
                    timer_autosubmit_disabled,
                );
                if let Some(m) = val.as_object_mut() {
                    m.insert("id".into(), Value::String(qs.id.to_string()));
                    // `Quizzes::QuizSubmissionSerializer` invokes `quiz_submission_json`
                    // without a scope user, so `score`/`kept_score` are omitted here.
                    m.remove("score");
                    m.remove("kept_score");
                }
                qs_sideload.push(val);
            }
        }
    }

    let users_out: Vec<Value> = if page_uids.is_empty() {
        Vec::new()
    } else {
        let domain_root = call.ctx.domain_root_account.id;
        let need = Need {
            users: page_uids.clone(),
            ..Need::default()
        };
        let rows = Rows::load(pool, &need, domain_root).await?;
        let mut uperm = Perm::load(&call, &rows.policy_scope(me, domain_root)).await?;
        uperm
            .ask(|p| {
                let v = view(&call, p, &rows);
                let mut out = Vec::with_capacity(page_uids.len());
                for &uid in &page_uids {
                    let mut obj = v.user_json(&UserArgs {
                        user: uid,
                        includes: &user_includes,
                        course: None,
                        enrollments: None,
                        excludes: &[],
                    })?;
                    obj.insert("id".into(), Value::String(uid.to_string()));
                    if inc_qs {
                        let qs_link = qs_by_uid
                            .get(&uid)
                            .map(|qs| Value::String(qs.id.to_string()))
                            .unwrap_or(Value::Null);
                        obj.insert("links".into(), json!({ "quiz_submission": qs_link }));
                    }
                    out.push(Value::Object(obj));
                }
                Ok::<_, ProjectionError>(out)
            })
            .await?
            .map_err(Fallback::from)?
    };

    let base_url = format!(
        "{}/api/v1/courses/{}/quizzes/{}/submission_users",
        call.origin, crate::shard::to_param(course.id), crate::shard::to_param(quiz.id)
    );
    let build_page_url = |page_str: &str| -> String {
        let mut qs_parts: Vec<String> = Vec::new();
        for inc in &includes {
            qs_parts.push(format!(
                "include%5B%5D={}",
                form_urlencoded::byte_serialize(inc.as_bytes()).collect::<String>()
            ));
        }
        qs_parts.push(format!("page={page_str}"));
        qs_parts.push(format!("per_page={per_page}"));
        if let Some(s) = submitted_param {
            let b = if parse_bool_str(Some(s)) { "true" } else { "false" };
            qs_parts.push(format!("submitted={b}"));
        }
        format!("{base_url}?{}", qs_parts.join("&"))
    };
    let last_page = page_count.max(1);
    let cur_url = build_page_url(&page_num.to_string());
    let first_url = build_page_url("1");
    let last_url = build_page_url(&last_page.to_string());
    let template = build_page_url("{page}");

    let mut pag = Map::new();
    pag.insert("per_page".into(), Value::Number(per_page.into()));
    pag.insert("page".into(), Value::Number(page_num.into()));
    pag.insert("template".into(), Value::String(template));
    pag.insert("page_count".into(), Value::Number(page_count.into()));
    pag.insert("count".into(), Value::Number(total_count.into()));
    pag.insert("current".into(), Value::String(cur_url.clone()));
    pag.insert("first".into(), Value::String(first_url.clone()));
    pag.insert("last".into(), Value::String(last_url.clone()));
    let mut link_parts = vec![format!("<{cur_url}>; rel=\"current\"")];
    if page_num < last_page {
        let next_url = build_page_url(&(page_num + 1).to_string());
        pag.insert("next".into(), Value::String(next_url.clone()));
        link_parts.push(format!("<{next_url}>; rel=\"next\""));
    }
    if page_num > 1 {
        let prev_url = build_page_url(&(page_num - 1).to_string());
        pag.insert("prev".into(), Value::String(prev_url.clone()));
        link_parts.push(format!("<{prev_url}>; rel=\"prev\""));
    }
    link_parts.push(format!("<{first_url}>; rel=\"first\""));
    link_parts.push(format!("<{last_url}>; rel=\"last\""));

    // AMS ArraySerializer#as_json order: root, sideloads, then meta.
    let mut root = Map::new();
    root.insert("users".into(), Value::Array(users_out));
    if inc_qs {
        root.insert("quiz_submissions".into(), Value::Array(qs_sideload));
    }
    root.insert("meta".into(), json!({ "pagination": Value::Object(pag) }));
    let res = call.json(Value::Object(root));
    Ok(api::with_link(res, &link_parts.join(",")))
}

// ============================================================================
// GET /courses/{course_id}/quizzes/{id}/managed_quiz_data
// ============================================================================

pub async fn managed_quiz_data(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| managed_quiz_data_action(call, course_id, id, lang)).await
}

/// `QuizzesController#managed_quiz_data`: who has and hasn't taken the quiz,
/// rendered without a layout for the message-students dialog.
async fn managed_quiz_data_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
) -> Outcome {
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    english(&call, lang.as_deref()).await?;
    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;
    let pool = call.ctx.app.db.default_pool();
    let quiz = match crate::api::find::find_id(&raw_quiz_id)? {
        Some(quiz_id) => qdb::find_course_quiz(pool, course.id, quiz_id).await?,
        None => None,
    };
    let Some(quiz) = quiz else {
        return Ok(call.error(ApiError::NotFound));
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;
    if !rights.grade && !rights.read_statistics {
        return Ok(unauthorized(&call));
    }
    let limited_secs = caller_limited_sections(pool, course.id, &cp, me).await?;
    let mut students =
        qdb::course_students_ordered_with_inactive(pool, course.id, limited_secs.as_deref(), crate::api::locale::collation(crate::api::locale::current()))
            .await?;
    if quiz.only_visible_to_overrides {
        students = filter_students_for_differentiated_quiz(pool, course.id, &quiz, students).await?;
    }
    let subs = qdb::list_quiz_submissions_for_users(pool, quiz.id, &students).await?;
    let sub_by_user: HashMap<i64, &qdb::QuizSubmissionRow> = subs
        .iter()
        .filter(|s| !s.is_settings_only())
        .filter_map(|s| s.user_id.map(|u| (u, s)))
        .collect();
    let logged_out = qdb::logged_out_quiz_submission_ids(pool, quiz.id).await?;
    let (mut submitted, unsubmitted): (Vec<i64>, Vec<i64>) =
        students.iter().copied().partition(|u| sub_by_user.contains_key(u));
    let survey = matches!(quiz.quiz_type.as_deref(), Some("survey" | "graded_survey"));
    let anonymous_survey = survey && quiz.anonymous_submissions;

    let (submitted_json, unsubmitted_json) = if anonymous_survey {
        submitted.sort_by_key(|u| sub_by_user[u].id);
        (json!(submitted), json!(unsubmitted))
    } else {
        let mut all: Vec<i64> = submitted.iter().chain(unsubmitted.iter()).copied().collect();
        all.dedup();
        let names_json: HashMap<i64, Value> = if all.is_empty() {
            HashMap::new()
        } else {
            let domain_root = call.ctx.domain_root_account.id;
            let need = Need { users: all.clone(), course_json: vec![course.id], ..Need::default() };
            let rows = Rows::load(pool, &need, domain_root).await?;
            let mut uperm = Perm::load(&call, &rows.policy_scope(me, domain_root)).await?;
            uperm
                .ask(|p| {
                    let v = view(&call, p, &rows);
                    let mut out = HashMap::new();
                    for &uid in &all {
                        let obj = v.user_json(&UserArgs {
                            user: uid,
                            includes: &[],
                            course: Some(course.id),
                            enrollments: None,
                            excludes: &[],
                        })?;
                        out.insert(uid, Value::Object(obj));
                    }
                    Ok::<_, ProjectionError>(out)
                })
                .await?
                .map_err(Fallback::from)?
        };
        let pick = |ids: &[i64]| Value::Array(ids.iter().map(|u| names_json[u].clone()).collect());
        (pick(&submitted), pick(&unsubmitted))
    };
    let names = qdb::user_names(pool, &students).await?;
    let name_of: HashMap<i64, String> = names.into_iter().map(|(id, n)| (id, n.unwrap_or_default())).collect();

    let word = if survey { "survey" } else { "quiz" };
    let titled = |zero: &str, base: &str, n: usize| if n == 0 { zero.to_string() } else { format!("{base} ({n})") };
    let sub_title = titled(
        &format!("Students who have taken the {word}"),
        &format!("Students who have taken the {word}"),
        submitted.len() + logged_out.len(),
    );
    let unsub_title = titled(
        &format!("Student who haven&#39;t taken the {word}"),
        &format!("Students who haven&#39;t taken the {word}"),
        unsubmitted.len(),
    );
    let esc = |s: &str| super::show_page::html_escape(s);
    let (cid, qid) = (course.id, quiz.id);
    let mut out = String::new();
    out.push_str("\n<div id=\"quiz_details\">\n  <table class=\"table\">\n    <thead>\n      <th>\n");
    out.push_str(&format!("        {sub_title}\n      </th>\n      <th>\n        {unsub_title}\n      </th>\n    </thead>\n    <tbody>\n"));
    let rows_n = (submitted.len() + logged_out.len()).max(unsubmitted.len()).max(1);
    for index in 0..rows_n {
        out.push_str("      <tr>\n        <td>\n");
        let student = submitted.get(index);
        if submitted.is_empty() && logged_out.is_empty() && index == 0 {
            out.push_str(&format!("            No Students have taken the {word} yet\n"));
        } else if let Some(u) = student {
            let sub = sub_by_user[u];
            if sub.workflow_state == "pending_review" {
                out.push_str("              <i class=\"icon-warning\"><span class=\"screenreader-only\">This submission needs review</span></i>\n");
            }
            let label = if anonymous_survey {
                format!("Student {}", index + 1)
            } else {
                esc(name_of.get(u).map(String::as_str).unwrap_or(""))
            };
            out.push_str(&format!(
                "          <a href=\"/courses/{cid}/quizzes/{qid}/history?quiz_submission_id={}\" class=\"name\">\n              {label}\n          </a>\n",
                sub.id
            ));
        } else if let Some(lo) = index.checked_sub(submitted.len()).and_then(|i| logged_out.get(i)) {
            // (`course_quiz_history_path(@context, @quiz, :history, ...)`: `:history` lands as the format)
            let n = index - submitted.len() + 1;
            out.push_str(&format!(
                "            <a href=\"/courses/{cid}/quizzes/{qid}/history.history?quiz_submission_id={lo}&u_index={n}\" class=\"name\">\n              Logged Out User {n}\n            </a>\n"
            ));
        }
        out.push_str("        </td>\n        <td>\n          <span>\n");
        if unsubmitted.is_empty() && !submitted.is_empty() && index == 0 {
            out.push_str(&format!("              All Students have taken the {word}\n"));
        } else if let Some(u) = unsubmitted.get(index).filter(|_| !anonymous_survey) {
            out.push_str(&format!("              {}\n", esc(name_of.get(u).map(String::as_str).unwrap_or(""))));
        }
        out.push_str("          </span>\n        </td>\n      </tr>\n");
    }
    out.push_str("    </tbody>\n  </table>\n</div>\n\n<script>\nwindow.ENV = window.ENV || {};\n");
    let list = json!({ "UNSUBMITTED_STUDENTS": unsubmitted_json, "SUBMITTED_STUDENTS": submitted_json });
    out.push_str(&format!("window.ENV.QUIZ_SUBMISSION_LIST = {};\n</script>\n", list.to_string().replace('&', "\\u0026").replace('<', "\\u003c").replace('>', "\\u003e").replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")));
    Ok((StatusCode::OK, [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")], out).into_response())
}

// ============================================================================
// POST /api/v1/courses/{course_id}/quizzes/{quiz_id}/submission_users/message
// ============================================================================

pub async fn submission_users_message(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| submission_users_message_action(call, course_id, quiz_id, lang)).await
}

/// `QuizSubmissionUsersController#message`: `Quizzes::QuizUserMessager` with
/// `async: true`, i.e. `ConversationBatch.generate` and a queued `deliver`.
async fn submission_users_message_action(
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
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;
    // `authorized_action(@quiz, @current_user, [:grade, :read_statistics])`
    if !rights.grade && !rights.read_statistics {
        return Ok(unauthorized(&call));
    }
    // `Array(params[:conversations]).first`
    let conv_val = match call.params.value("conversations") {
        Some(Param::List(items)) => items.first(),
        Some(p) => Some(p),
        None => None,
    };
    let conv = match conv_val {
        None => {
            // `render json: [], status: :invalid_request` raises ArgumentError in Rack
            return Err(Fallback::raised(
                "ArgumentError",
                "Unrecognized status code :invalid_request".into(),
            ));
        }
        Some(Param::Hash(h)) => h,
        Some(_) => {
            // `conversation[:body]` on a String raises TypeError
            return Err(Fallback::raised(
                "TypeError",
                "no implicit conversion of Symbol into Integer".into(),
            ));
        }
    };
    let text = |k: &str| conv.get(k).and_then(Param::text).map(str::to_string);
    let body = text("body");
    let subject = text("subject");
    let limited_secs = caller_limited_sections(pool, course.id, &cp, me).await?;
    // `QuizUserFinder`: `students_visible_to(include: :inactive).order_by_sortable_name`,
    // split on a non-preview, non-settings-only quiz submission
    let mut students =
        qdb::course_students_ordered_with_inactive(pool, course.id, limited_secs.as_deref(), crate::api::locale::collation(crate::api::locale::current()))
            .await?;
    if quiz.only_visible_to_overrides {
        students = filter_students_for_differentiated_quiz(pool, course.id, &quiz, students).await?;
    }
    let taken: std::collections::HashSet<i64> = qdb::list_quiz_submissions_for_users(pool, quiz.id, &students)
        .await?
        .into_iter()
        .filter(|s| !s.is_settings_only())
        .filter_map(|s| s.user_id)
        .collect();
    let recipients: Vec<i64> = match text("recipients").as_deref() {
        Some("unsubmitted") => students.iter().copied().filter(|u| !taken.contains(u)).collect(),
        Some("submitted") => students.iter().copied().filter(|u| taken.contains(u)).collect(),
        _ => students,
    };
    let Some(uid) = me else {
        return Ok(unauthorized(&call));
    };
    // `sender.address_book.known_users(recipients)` (strict checks)
    let mut book = crate::routes::inbox::address_book::AddressBook::load(&call, uid, &[], &[]).await?;
    let known = book.load_messageable_users(pool, &recipients, None, None, true).await?;
    let now = call.ctx.clock.now_naive();
    let root = call.ctx.domain_root_account.id;
    // `Conversation.build_message(sender, body, root_account_id:)`, saved by
    // `generate` (no `root_account_ids` yet: there's no conversation)
    let msg_id = qdb::insert_quiz_conversation_message(pool, uid, body.as_deref(), root, now).await?;
    let ids_csv = known.iter().map(|k| k.user.id.to_string()).collect::<Vec<_>>().join(",");
    let batch = canvas_db::inbox_store::create_conversation_batch(
        pool, uid, msg_id, &ids_csv, "", None, Some(course.id), subject.as_deref(), false, "created", now,
    )
    .await?;
    // `queue_delivery`: `delay.deliver(update_progress: true)`
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        canvas_jobs::ruby::PerformableMethod::on_record("ConversationBatch", batch.id, "deliver")
            .kwarg("update_progress", canvas_jobs::ruby::RubyValue::Bool(true)),
    );
    let opts = canvas_jobs::ruby::RubyOptions {
        shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard),
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(call.enc.render(StatusCode::CREATED, json!({ "status": "created" })))
}
