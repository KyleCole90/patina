//! Teacher score updates on a completed quiz submission
//! (`Quizzes::QuizSubmission#update_scores`):
//! - `PUT /courses/{course_id}/quizzes/{quiz_id}/submissions/{id}` (`quiz_submissions#update`)
//! - `PUT /api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions/{id}`
//!   (`quiz_submissions_api#update`, `QuizSubmissionService#update_scores`)
//!
//! Only the current attempt of a completed submission is handled; updates to
//! an older attempt, which reload and rescore the in-progress record, go to Rails.

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::quizzes_store::{self as qdb, QuizRow, QuizSubmissionRow};
use canvas_db::submissions_grading::{self as sg, QuizGradeFields};
use chrono::NaiveDateTime;
use serde_json::json;

use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user,
};
use super::common::{
    eval_course_perms, eval_quiz_rights, load_course_perm, parse_id, quiz_visible_to_user,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};

/// `update_scores` params in the legacy (web form) shape.
#[derive(Default)]
struct ScoreParams {
    version_number: Option<i64>,
    fudge_points: Option<f64>,
    /// `question_score_<id>`: `Some("")` clears the score.
    scores: HashMap<i64, String>,
    /// `question_comment_<id>`
    comments: HashMap<i64, String>,
    grader_id: Option<i64>,
}

/// Ruby `String#to_f` (leading float, `0.0` otherwise).
pub(super) fn ruby_to_f(s: &str) -> f64 {
    let t = s.trim_start();
    let mut end = 0;
    let b = t.as_bytes();
    if end < b.len() && (b[end] == b'-' || b[end] == b'+') {
        end += 1;
    }
    while end < b.len() && b[end].is_ascii_digit() {
        end += 1;
    }
    if end < b.len() && b[end] == b'.' {
        let mut e = end + 1;
        while e < b.len() && b[e].is_ascii_digit() {
            e += 1;
        }
        if e > end + 1 {
            end = e;
        }
    }
    t[..end].parse::<f64>().unwrap_or(0.0)
}

fn ruby_float_to_s(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e16 {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

fn hash_get<'a>(entries: &'a [(Yaml, Yaml)], key: &str) -> Option<&'a Yaml> {
    entries.iter().find_map(|(k, v)| match k {
        Yaml::Str(s) | Yaml::Symbol(s) if s == key => Some(v),
        _ => None,
    })
}

pub(super) fn hash_set(entries: &mut Vec<(Yaml, Yaml)>, key: &str, val: Yaml) {
    for (k, v) in entries.iter_mut() {
        if matches!(k, Yaml::Str(s) | Yaml::Symbol(s) if s == key) {
            *v = val;
            return;
        }
    }
    entries.push((Yaml::Str(key.to_string()), val));
}

pub(super) fn yaml_f64(v: Option<&Yaml>) -> Option<f64> {
    match v {
        Some(Yaml::Float(f)) => Some(*f),
        Some(Yaml::Int(i)) => Some(*i as f64),
        Some(Yaml::BigDecimal(s)) => s.split(':').nth(1).and_then(|x| x.parse().ok()),
        _ => None,
    }
}

fn yaml_i64(v: Option<&Yaml>) -> Option<i64> {
    match v {
        Some(Yaml::Int(i)) => Some(*i),
        _ => None,
    }
}

/// The load and authorization both endpoints share.
struct Loaded {
    course: canvas_db::serializer_rows::Course,
    quiz: QuizRow,
    qs: QuizSubmissionRow,
    me: i64,
    cp: super::common::CoursePerms,
    rights: super::common::QuizRights,
}

async fn load(
    call: &Call,
    raw_course_id: &str,
    raw_quiz_id: &str,
    raw_sub_id: &str,
    lang: Option<&str>,
    allow_self: bool,
) -> Result<Result<Loaded, Response>, Fallback> {
    if !allow_self && call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if let Some(resp) = require_user(call)? {
        return Ok(Err(resp));
    }
    english(call, lang).await?;
    let course = match find_course(call, raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(Err(resp)),
    };
    english_context(call, &course).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz_id) = parse_id(raw_quiz_id)? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id).expect("require_user returned without a login");
    let qs = if allow_self && raw_sub_id == "self" {
        qdb::find_quiz_submission_for_user(pool, quiz.id, me, false).await?
    } else {
        let Some(sub_id) = parse_id(raw_sub_id)? else {
            return Ok(Err(call.error(ApiError::NotFound)));
        };
        qdb::find_quiz_submission(pool, Some(quiz.id), sub_id, false).await?
    };
    let Some(qs) = qs else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    let mut perm = load_course_perm(call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, Some(me)).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights =
        eval_quiz_rights(pool, &course, &quiz, &cp, Some(me), true, has_gp, call.ctx.clock.now_naive())
            .await?;
    Ok(Ok(Loaded { course, quiz, qs, me, cp, rights }))
}

// ---------------------------------------------------------------------------
// Web: `quiz_submissions#update`
// ---------------------------------------------------------------------------

pub async fn update_web(
    State(app): State<AppState>,
    Path((course_id, quiz_id, sub_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    // `resources` routes PATCH to `update` as it does PUT
    let is_put = matches!(*req.method(), axum::http::Method::PUT | axum::http::Method::PATCH);
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| async move {
        if !is_put && call.params.get("_method").map(str::to_ascii_lowercase).as_deref() != Some("put")
        {
            return Err(Fallback::method_override_or_no_route(call.params.get("_method")));
        }
        let response = update_web_action(call, course_id, quiz_id, sub_id, lang).await?;
        Ok(crate::routes::auth::login_redirect::cache_buster_after_action(xhr, response))
    })
    .await
}

async fn update_web_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    raw_sub_id: String,
    lang: Option<String>,
) -> Outcome {
    let l = match load(&call, &raw_course_id, &raw_quiz_id, &raw_sub_id, lang.as_deref(), false).await? {
        Ok(l) => l,
        Err(resp) => return Ok(resp),
    };
    // `authorized_action(@submission, @current_user, :update_scores)`
    if !l.cp.manage_grades {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new(
            "Course",
            l.course.id,
            None,
        )));
    }
    let pool = call.ctx.app.db.default_pool();
    let student = l.qs.user_id;
    let visible = match student {
        Some(id) => student_sees_quiz(pool, &l, id).await?,
        None => !l.quiz.only_visible_to_overrides,
    };
    if !visible {
        return Ok(super::submissions_api::reject_json(
            &call, StatusCode::FORBIDDEN, "Quiz not assigned to student",
        ));
    }
    let mut p = ScoreParams { grader_id: Some(l.me), ..ScoreParams::default() };
    // `params[:"question_score_#{id}"]` for each answered question
    let qids: Vec<i64> = match super::common::decode_yaml_json(l.qs.quiz_data.as_deref())? {
        Some(serde_json::Value::Array(qs)) => {
            qs.iter().filter_map(|q| q.get("id").and_then(serde_json::Value::as_i64)).collect()
        }
        _ => Vec::new(),
    };
    for id in qids {
        if let Some(v) = call.params.get(&format!("question_score_{id}")) {
            p.scores.insert(id, v.to_string());
        }
        if let Some(v) = call.params.get(&format!("question_comment_{id}")) {
            p.comments.insert(id, v.to_string());
        }
    }
    if let Some(f) = call.params.get("fudge_points").filter(|s| !s.is_empty()) {
        p.fudge_points = Some(ruby_to_f(f));
    }
    p.version_number = call
        .params
        .get("submission_version_number")
        .filter(|s| !s.is_empty())
        .map(|s| ruby_to_f(s) as i64);
    if p.version_number.is_none() && !l.qs.is_completed() {
        return Err(Fallback::raised(
            "RuntimeError",
            "Can't update submission scores unless it's completed".to_string(),
        ));
    }
    let version = apply(&call, &l, &p).await?;
    // `params[:headless]` keeps SpeedGrader's frame headless; `url_for` sorts
    // the query keys and drops nil ones
    let headless = match call.params.get("headless") {
        Some(_) => {
            let hide = call
                .params
                .get("hide_student_name")
                .map(|h| format!("hide_student_name={}&", crate::api::params::cgi_escape(h)))
                .unwrap_or_default();
            format!("headless=1&{hide}score_updated=1&")
        }
        None => String::new(),
    };
    let student = student.map(|uid| format!("user_id={uid}&")).unwrap_or_default();
    let url = format!(
        "{}/courses/{}/quizzes/{}/history?{headless}{student}version={version}",
        call.origin, l.course.id, l.quiz.id
    );
    Ok(crate::redirect::found(&url).into_response())
}

async fn student_sees_quiz(
    pool: &canvas_db::PgPool,
    l: &Loaded,
    student: i64,
) -> Result<bool, Fallback> {
    if !l.quiz.only_visible_to_overrides {
        return Ok(true);
    }
    let aids: Vec<i64> = l.quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[l.quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&qdb::QuizOverrideRow> = all_ovs.iter().collect();
    let secs = qdb::user_student_section_ids(pool, l.course.id, student).await?;
    let student_cp = super::common::CoursePerms {
        participate_as_student: true,
        user_is_student: true,
        user_has_been_student: true,
        observer_loaded: true,
        ..Default::default()
    };
    Ok(quiz_visible_to_user(pool, &l.quiz, &student_cp, Some(student), &q_ovs, &ov_students, &secs).await?)
}

// ---------------------------------------------------------------------------
// API: `quiz_submissions_api#update`
// ---------------------------------------------------------------------------

pub async fn update_api(
    State(app): State<AppState>,
    Path((course_id, quiz_id, sub_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| update_api_action(call, course_id, quiz_id, sub_id, lang))
        .await
}

fn reject(call: &Call, status: StatusCode, msg: &str) -> Response {
    let sym = match status {
        StatusCode::BAD_REQUEST => "bad_request",
        StatusCode::FORBIDDEN => "forbidden",
        _ => "error",
    };
    // a `Quizzes::QuizSubmissionService::RequestError` renders `{ status:, message: }`
    call.enc.render(status, json!({ "status": sym, "message": msg }))
}

async fn update_api_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    raw_sub_id: String,
    lang: Option<String>,
) -> Outcome {
    let l = match load(&call, &raw_course_id, &raw_quiz_id, &raw_sub_id, lang.as_deref(), true).await? {
        Ok(l) => l,
        Err(resp) => return Ok(resp),
    };
    let Some(Param::List(list)) = call.params.value("quiz_submissions") else {
        return Ok(reject(&call, StatusCode::BAD_REQUEST, "missing required key :quiz_submissions"));
    };
    let rp_opt = match list.first() {
        None | Some(Param::Null) => None,
        Some(Param::Hash(rp)) => Some(rp),
        Some(other) => return Err(Fallback::no_method_on("[]", other)),
    };
    if let Some(rp) = rp_opt {
        if !l.cp.manage_grades {
            return Ok(reject(
                &call,
                StatusCode::FORBIDDEN,
                "you are not allowed to update scores for this quiz submission",
            ));
        }
        let Some(attempt) = rp.get("attempt").and_then(|a| match a {
            Param::Null => None,
            other => other.text().map(|s| ruby_to_f(s) as i64),
        }) else {
            return Ok(reject(&call, StatusCode::BAD_REQUEST, "invalid attempt"));
        };
        let pool = call.ctx.app.db.default_pool();
        let versions = qdb::quiz_submission_versions_raw(pool, l.qs.id).await?;
        let Some((_, raw)) = versions.iter().find(|(n, _)| *n == attempt) else {
            return Ok(reject(&call, StatusCode::BAD_REQUEST, "invalid attempt"));
        };
        let v = crate::api::raised::yaml(raw)?;
        let state = match &v {
            Yaml::Hash(e) => match hash_get(e, "workflow_state") {
                Some(Yaml::Str(s)) => s.clone(),
                _ => String::new(),
            },
            _ => String::new(),
        };
        if state != "complete" && state != "pending_review" {
            return Ok(reject(
                &call,
                StatusCode::BAD_REQUEST,
                "quiz submission attempt must be complete",
            ));
        }
        let mut p = ScoreParams { version_number: Some(attempt), ..ScoreParams::default() };
        if let Some(f) = rp.get("fudge_points").and_then(Param::text).filter(|s| !s.trim().is_empty()) {
            p.fudge_points = Some(ruby_to_f(f));
        }
        if let Some(Param::Hash(qh)) = rp.get("questions") {
            for (qid, qd) in qh {
                let id = ruby_to_f(qid) as i64;
                let Param::Hash(qd) = qd else { continue };
                if let Some(score) = qd.get("score").and_then(Param::text).filter(|s| !s.trim().is_empty())
                {
                    // `score.to_f`, then the legacy param's `to_f` again
                    p.scores.insert(id, ruby_float_to_s(ruby_to_f(score)));
                }
                match qd.get("comment") {
                    None | Some(Param::Null) => {}
                    Some(c) => {
                        p.comments.insert(id, c.text().unwrap_or("").to_string());
                    }
                }
            }
        }
        if p.fudge_points.is_some() || !p.scores.is_empty() || !p.comments.is_empty() {
            apply(&call, &l, &p).await?;
        }
    }
    let pool = call.ctx.app.db.default_pool();
    let qs = match qdb::find_quiz_submission(pool, Some(l.quiz.id), l.qs.id, false).await? {
        Some(qs) => qs,
        None => return Ok(call.error(ApiError::NotFound)),
    };
    let body = super::submissions_api::render_quiz_submissions_payload(
        &call, pool, &l.course, &l.quiz, &[qs], None, &l.cp, &l.rights,
    )
    .await.map_err(Fallback::after_write)?;
    Ok(call.json(body))
}

// ---------------------------------------------------------------------------
// `QuizSubmission#update_scores`
// ---------------------------------------------------------------------------

/// Returns the version number the web redirect names.
async fn apply(call: &Call, l: &Loaded, p: &ScoreParams) -> Result<i64, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let qs = &l.qs;
    let quiz = &l.quiz;
    let versions = qdb::quiz_submission_versions_raw(pool, qs.id).await?;
    let Some(current) = versions.last().map(|v| v.0) else {
        return Err(Fallback::nil_method("model"));
    };
    let number = p.version_number.unwrap_or(current);
    let Some((_, raw)) = versions.iter().find(|(n, _)| *n == number) else {
        return Err(Fallback::nil_method("model"));
    };
    let mut ver = match crate::api::raised::yaml(raw)? {
        Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => e,
        _ => return Err(Fallback::nil_method("submission_data")),
    };
    let ver_attempt = yaml_i64(hash_get(&ver, "attempt"));
    let older = ver_attempt != qs.attempt.map(i64::from) || !qs.is_completed();
    let data = match hash_get(&ver, "submission_data").cloned() {
        Some(Yaml::Array(d)) => d,
        None | Some(Yaml::Nil) => Vec::new(),
        Some(Yaml::Hash(h) | Yaml::HashWithIndifferentAccess(h)) if h.is_empty() => Vec::new(),
        _ => return Err(Fallback::raised(
            "RuntimeError",
            "Quizzes::QuizSubmission.update_scores called on a quiz that appears to be in progress".into(),
        )),
    };
    let user_id = qs.user_id.unwrap_or_default();
    let for_assignment = match quiz.assignment_id.filter(|_| qs.user_id.is_some()) {
        Some(aid) => qdb::assignment_is_online_quiz(pool, aid).await?,
        None => false,
    };
    if for_assignment {
        // under a collector: the save below runs the module actions it owes
        canvas_db::module_events::collect(sg::quiz_grade_guards(pool, quiz.assignment_id.unwrap_or(0), user_id, now))
            .await
            .0
            .map_err(super::submit::grade_fallback).map_err(Fallback::after_write)?;
    }
    let module_tags =
        super::module_action::load_tags(pool, quiz.id, quiz.assignment_id).await?;
    let quiz_data = match qs.quiz_data.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(s) => crate::api::raised::yaml(s)?,
        None => Yaml::Array(Vec::new()),
    };

    // Rescore each answer (`answer.with_indifferent_access`)
    let mut workflow = "complete";
    let fudge = p.fudge_points.or(qs.fudge_points);
    let mut tally = fudge.unwrap_or(0.0);
    let mut res = Vec::with_capacity(data.len());
    for answer in data {
        let mut a = match answer {
            Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => e
                .into_iter()
                .map(|(k, v)| match k {
                    Yaml::Symbol(s) => (Yaml::Str(s), v),
                    k => (k, v),
                })
                .collect::<Vec<_>>(),
            _ => {
                return Err(Fallback::raised(
                    "RuntimeError",
                    "Quizzes::QuizSubmission.update_scores called on a quiz that appears to be in progress".to_string(),
                ));
            }
        };
        let qid = yaml_i64(hash_get(&a, "question_id")).unwrap_or(0);
        if let Some(c) = p.comments.get(&qid) {
            hash_set(&mut a, "more_comments", Yaml::Str(c.clone()));
        }
        match p.scores.get(&qid) {
            Some(s) if !s.trim().is_empty() => {
                hash_set(&mut a, "points", Yaml::Float(ruby_to_f(s)));
                if matches!(hash_get(&a, "correct"), Some(Yaml::Str(c)) if c == "undefined") {
                    hash_set(&mut a, "correct", Yaml::Str("defined".into()));
                }
            }
            Some(_) => {
                hash_set(&mut a, "points", Yaml::Int(0));
                hash_set(&mut a, "correct", Yaml::Str("undefined".into()));
            }
            None => {}
        }
        if matches!(hash_get(&a, "correct"), Some(Yaml::Str(c)) if c == "undefined") {
            let qtype = match &quiz_data {
                Yaml::Array(qs) => qs.iter().find_map(|q| match q {
                    Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e)
                        if yaml_i64(hash_get(e, "id")) == Some(qid) =>
                    {
                        match hash_get(e, "question_type") {
                            Some(Yaml::Str(t)) => Some(t.clone()),
                            _ => None,
                        }
                    }
                    _ => None,
                }),
                _ => None,
            };
            if qtype.is_some_and(|t| t != "text_only_question") {
                workflow = "pending_review";
            }
        }
        tally += yaml_f64(hash_get(&a, "points")).unwrap_or(0.0);
        res.push(Yaml::HashWithIndifferentAccess(a));
    }
    let score = if quiz.quiz_type.as_deref() == Some("graded_survey") {
        quiz.points_possible.unwrap_or(0.0)
    } else {
        tally
    };
    let new_data = Yaml::Array(res);

    // `update_submission_version`
    let old_score = yaml_f64(hash_get(&ver, "score"));
    hash_set(&mut ver, "submission_data", new_data.clone());
    hash_set(
        &mut ver,
        "temporary_user_code",
        Yaml::Str(format!(
            "was {} until {} UTC",
            old_score.map(ruby_float_to_s).unwrap_or_default(),
            now.format("%Y-%m-%d %H:%M:%S")
        )),
    );
    hash_set(&mut ver, "score", Yaml::Float(score));
    hash_set(&mut ver, "fudge_points", fudge.map(Yaml::Float).unwrap_or(Yaml::Nil));
    hash_set(&mut ver, "workflow_state", Yaml::Str(workflow.to_string()));

    let post_manually = match quiz.assignment_id {
        Some(aid) if for_assignment => {
            canvas_db::speedgrader_rows::assignment_post_manually(pool, l.course.id, aid).await?
        }
        _ => false,
    };

    let outcome_questions = if older { hash_get(&ver, "quiz_data").unwrap_or(&quiz_data) } else { &quiz_data };
    let projected_kept = if older { qs.kept_score.unwrap_or_default() } else {
        super::submit::kept_score(pool, quiz, qs, score).await?
    };
    let outcomes = super::outcomes::Outcomes::plan(&call.ctx, &l.course, quiz, qs, outcome_questions,
        &new_data, ver_attempt.unwrap_or_default() as i32, qs.finished_at.and_then(|t| t.naive()), workflow, p.grader_id, projected_kept).await?;

    // Writes start here.
    if let Some(sid) = qs.submission_id.filter(|_| qs.user_id.is_some()) {
        mark_unread(pool, sid, user_id, l.course.id, post_manually, now).await?;
    }
    qdb::update_quiz_submission_version_yaml(pool, qs.id, number, &super::submit::encode_version(ver))
        .await?;
    let mut sent_to_stream = false;
    if for_assignment {
        sent_to_stream = sg::save_quiz_submission_explicit_version(
            pool,
            quiz.assignment_id.unwrap_or(0),
            user_id,
            &call.ctx.request_id(),
            now,
        )
        .await
        .map_err(super::submit::grade_fallback).map_err(Fallback::after_write)?;
    }
    // When grading a prior attempt, Rails reloads the current row after
    // rewriting that version. Only the kept score belongs on the current row.
    let effective_score = if older { qs.score } else { Some(score) };
    let kept = super::submit::score_to_keep(pool, quiz, qs, effective_score)
        .await.map_err(Fallback::after_write)?;
    let row = if older {
        qdb::save_quiz_kept_score(pool, qs.id, kept, now).await?
    } else {
        qdb::save_quiz_submission_scores(
            pool, qs.id, &yaml::encode(&new_data), score, fudge, workflow, kept, quiz.points_possible, now,
        ).await?
    };
    if for_assignment {
        let aid = quiz.assignment_id.unwrap_or(0);
        let request_id = call.ctx.request_id();
        let fields = QuizGradeFields {
            quiz_id: quiz.id,
            quiz_submission_id: qs.id,
            qs_score: effective_score,
            kept_score: Some(kept),
            finished_at: qs.finished_at.and_then(|t| t.naive()),
            pending_review: row.workflow_state == "pending_review",
            attempt: qs.attempt.unwrap_or(1),
            post_manually,
            request_id: &request_id,
            grader_id: p.grader_id,
            just_completed: qs.workflow_state != row.workflow_state,
            instance: sg::QuizSubmissionInstance::AfterExplicitSave { sent_to_stream },
        };
        // `update_final_score`'s `multiple_module_actions`, inline outside production
        let sub = crate::routes::modules::module_action::with_module_actions(
            &call.ctx,
            sg::save_quiz_submission_grade(pool, aid, user_id, &fields, now),
        )
        .await?
        .map_err(super::submit::grade_fallback).map_err(Fallback::after_write)?;
        super::submit::enqueue_submission_save_jobs(pool, l.course.id, sub.id, now).await?;
    }
    if let Some(outcomes) = outcomes {
        outcomes.save(pool, now).await.map_err(Fallback::after_write)?;
    }
    if qs.user_id.is_none() { return Ok(number); }
    if row.workflow_state == "complete"
        && qs.workflow_state != "complete"
        && row.submission_id.is_none()
    {
        qdb::complete_quiz_planner_override(pool, quiz.id, user_id, now).await?;
    }
    qdb::delete_quiz_submitting_ignores(pool, quiz.id, user_id).await?;
    use super::module_action::{Action, run};
    run(&call.ctx, &module_tags, l.course.id, quiz.assignment_id, user_id, Action::Scored, Some(kept), now)
        .await?;
    run(&call.ctx, &module_tags, l.course.id, quiz.assignment_id, user_id, Action::Submitted, Some(kept), now)
        .await?;
    Ok(number)
}

/// `submission.mark_unread(student)`: `change_read_state("unread", user)`.
async fn mark_unread(
    pool: &canvas_db::PgPool,
    submission_id: i64,
    user_id: i64,
    course_id: i64,
    post_manually: bool,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    if qdb::submission_needs_mark_read(pool, submission_id, user_id).await? {
        return Ok(());
    }
    let (posted, root_account_id) = qdb::submission_posted_and_root(pool, submission_id).await?;
    canvas_db::submissions_rows::update_stream_item_instances_read_state(
        pool,
        submission_id,
        user_id,
        "unread",
    )
    .await?;
    canvas_db::submissions_rows::participate_submission(
        pool,
        submission_id,
        course_id,
        user_id,
        root_account_id,
        "grade",
        "unread",
        if post_manually { posted } else { true },
        now,
    )
    .await?;
    Ok(())
}
