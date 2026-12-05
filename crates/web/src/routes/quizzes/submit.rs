//! Classic quiz turn-in: `POST /courses/{course_id}/quizzes/{quiz_id}/submissions`
//! (`Quizzes::QuizSubmissionsController#create`).
//!
//! Ports the controller action and the completion it runs:
//! `QuizSubmission#snapshot!`, `#mark_completed`, `#record_answer`
//! (`QuestionAnsweredEventExtractor`), `SubmissionGrader#grade_submission` and the
//! `QuizSubmission` save callbacks (kept score, versioning, assignment submission,
//! planner override, ignores). Cases whose side effects aren't ported (previews,
//! anonymous takers, module items, regrades, outcome alignments, IP filters,
//! LockDown Browser) go to Rails.

use axum::body::{Body, to_bytes};
use axum::extract::{Path, Request, State};
use axum::http::HeaderMap;
use axum::http::header::{CONTENT_TYPE, SET_COOKIE};
use axum::response::Response;
use canvas_core::yaml::{self, Time as YamlTime, Value as Yaml};
use canvas_db::quizzes_store::{self as qdb, QuizOverrideRow, QuizRow, QuizSubmissionRow};
use canvas_db::submissions_grading::{self as sg, GradeError, QuizGradeFields};
use chrono::{Datelike, NaiveDateTime, Timelike};
use serde_json::{Map, Value};

use super::super::courses::{Outcome, accept_language, english, english_context, find_course};
use super::common::{
    decode_yaml_json, eval_course_perms, eval_quiz_rights, load_course_perm,
    load_observer_context, parse_id, quiz_visible_to_user,
};
use super::grader;
use super::web_mutations::parse_raw_incoming_map;
use crate::AppState;
use crate::api::{self, Call, Fallback};
use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_hash};

pub async fn create_web(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let (parts, body) = req.into_parts();
    let Ok(bytes) = to_bytes(body, 2 * 1024 * 1024).await else {
        return api::serve(app, Request::from_parts(parts, Body::empty()), |_| async {
            Err(Fallback("quiz submit body too large"))
        })
        .await;
    };
    let ct = parts
        .headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let raw_map = parse_raw_incoming_map(None, ct.as_deref(), &bytes);
    let query_map = parse_raw_incoming_map(parts.uri.query(), None, &[]);
    let headers = parts.headers.clone();
    let req = Request::from_parts(parts, Body::from(bytes));
    api::serve(app, req, move |call| {
        create_action(call, headers, course_id, quiz_id, lang, raw_map, query_map)
    })
    .await
}

/// Ruby truthiness of a decoded YAML/JSON value.
fn ruby_truthy(v: Option<&Value>) -> bool {
    !matches!(v, None | Some(Value::Null) | Some(Value::Bool(false)))
}

/// Ruby `String#to_i` (leading digits, optional sign; `0` otherwise).
fn ruby_to_i(s: &str) -> i64 {
    let t = s.trim_start();
    let (neg, rest) = match t.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let n = digits.parse::<i64>().unwrap_or(0);
    if neg { -n } else { n }
}

fn yaml_time(dt: NaiveDateTime) -> Yaml {
    Yaml::Time(YamlTime {
        year: dt.year(),
        month: dt.month() as u8,
        day: dt.day() as u8,
        hour: dt.hour() as u8,
        min: dt.minute() as u8,
        sec: dt.second() as u8,
        nsec: dt.nanosecond(),
        utc: true,
        utc_offset: 0,
    })
}

fn opt<T>(v: Option<T>, f: impl FnOnce(T) -> Yaml) -> Yaml {
    v.map(f).unwrap_or(Yaml::Nil)
}

/// `ActiveSupport::HashWithIndifferentAccess` of request params, string values.
fn params_yaml(map: &Map<String, Value>) -> Yaml {
    Yaml::HashWithIndifferentAccess(
        map.iter()
            .map(|(k, v)| (Yaml::Str(k.clone()), super::common::json_to_yaml(v)))
            .collect(),
    )
}

fn redirect_with_flash(
    call: &Call,
    mut sess: SessionHash,
    target: &str,
    flashes: &[(&str, &str)],
) -> Result<Response, Fallback> {
    let Some(key) = call.ctx.app.cookie_key.as_ref() else {
        return Err(Fallback("quiz submit flash without cookie key"));
    };
    let now = call.ctx.clock.now().timestamp();
    let vals = flashes
        .iter()
        .map(|(k, m)| {
            (
                *k,
                SessionVal::Str(m.as_bytes().to_vec(), canvas_core::marshal::Encoding::Utf8),
            )
        })
        .collect();
    sess.set(
        "flash",
        marshal_hash(vec![
            ("discard", SessionVal::Array(Vec::new())),
            ("flashes", marshal_hash(vals)),
        ]),
    );
    let mut res = crate::redirect::found(target);
    let cookie = sess.to_set_cookie(key, now);
    res.headers_mut().append(SET_COOKIE, cookie);
    Ok(res)
}

const SUBMITTED: &str = "Quiz submitted";

#[allow(clippy::too_many_arguments)]
async fn create_action(
    call: Call,
    headers: HeaderMap,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
    body_map: Option<Map<String, Value>>,
    query_map: Option<Map<String, Value>>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback("quiz submit course not found")),
    };
    english_context(&call, &course).await?;
    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Err(Fallback("quiz submit quiz not found"));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        // `require_quiz`; the controller sets no tab
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", course.id, None)));
    };
    let Some(key) = call.ctx.app.cookie_key.as_ref() else {
        return Err(Fallback("quiz submit flash without cookie key"));
    };
    let mut sess = SessionHash::from_headers(key, &headers, call.ctx.clock.now().timestamp());
    if sess.get("lockdown_browser_popup").is_some() {
        return Err(Fallback("quiz submit lockdown browser popup"));
    }
    if quiz.access_code.as_deref().is_some_and(|c| !c.is_empty()) {
        // write-safety: the session, not the database
        super::common::delete_session_access_code(&mut sess, quiz.id);
    }
    if quiz.ip_filter.as_deref().is_some_and(|s| !s.is_empty()) {
        return Err(Fallback("quiz submit ip_filter"));
    }
    let mut quiz_url = format!("{}/courses/{}/quizzes/{}", call.origin, course.id, quiz.id);

    let Some(me) = call.ctx.login.as_ref().map(|l| l.user.id) else {
        return Err(Fallback("quiz submit anonymous"));
    };
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let mut cp = eval_course_perms(&mut perm, &course, Some(me)).await?;
    load_observer_context(pool, course.id, Some(me), &mut cp).await?;
    let now = call.ctx.clock.now_naive();
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = qdb::user_student_section_ids(pool, course.id, me).await?;
    let visible = quiz_visible_to_user(&quiz, &cp, Some(me), &q_ovs, &ov_students, &student_secs)?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, Some(me), visible, has_gp, now).await?;

    if !rights.submit {
        return redirect_with_flash(&call, sess, &quiz_url, &[("notice", SUBMITTED)]);
    }
    let previewing = call.params.get("preview").is_some() && rights.preview;
    if previewing {
        quiz_url.push_str("?preview=1");
    }

    let Some(mut body) = body_map else {
        return Err(Fallback("quiz submit nested params"));
    };
    let Some(query) = query_map else {
        return Err(Fallback("quiz submit nested params"));
    };

    let found = if previewing {
        match super::common::temporary_user_code(&sess) {
            Some(code) => qdb::find_preview_quiz_submission(pool, quiz.id, &code).await?,
            None => None,
        }
    } else {
        qdb::find_quiz_submission_for_user(pool, quiz.id, me, false).await?
    };
    let Some(qs) = found else {
        return Err(Fallback("quiz submit generate_submission"));
    };
    if qs.is_settings_only() || (qs.is_preview() && !previewing) {
        return Err(Fallback("quiz submit preview or settings_only submission"));
    }
    let token_ok = previewing
        || match qs.validation_token.as_deref() {
            None | Some("") => true,
            Some(t) => call.params.get("validation_token") == Some(t),
        };
    if !token_ok {
        return redirect_with_flash(
            &call,
            sess,
            &quiz_url,
            &[(
                "error",
                "This quiz submission could not be verified as belonging to you.  Please try again.",
            )],
        );
    }

    // `params.to_unsafe_h`: body, then query, then path parameters.
    for (k, v) in query {
        body.insert(k, v);
    }
    for (k, v) in [
        ("controller", "quizzes/quiz_submissions".to_string()),
        ("action", "create".to_string()),
        ("course_id", raw_course_id.clone()),
        ("quiz_id", raw_quiz_id.clone()),
        ("context_id", course.id.to_string()),
        ("context_type", "Course".to_string()),
    ] {
        body.insert(k.to_string(), Value::String(v));
    }

    let stored = decode_yaml_json(qs.submission_data.as_deref())?;
    let graded = matches!(stored, Some(Value::Array(_)));
    let stored_map = match &stored {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    };

    // `sanitize_params`
    let mut sanitized = body;
    if graded {
        sanitized.insert("_already_graded".into(), Value::Bool(true));
    } else if quiz.cant_go_back {
        sanitized.retain(|k, _| {
            let Some(rest) = k.strip_prefix("question_") else {
                return true;
            };
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if digits.is_empty() {
                return true;
            }
            !ruby_truthy(stored_map.get(&format!("_question_{digits}_read")))
        });
    }

    let attempt = qs.attempt.unwrap_or(0);
    let req_attempt = sanitized.get("attempt").and_then(Value::as_str).map(ruby_to_i).unwrap_or(0);
    let completes = qs.is_preview() || (qs.is_untaken() && i64::from(attempt) == req_attempt);
    let module_tags = if completes {
        Some(guard_completion(pool, &quiz, &qs, now).await?)
    } else {
        None
    };

    if let Some(tags) = module_tags {
        complete(&call, &course, &quiz, qs, stored_map, sanitized, &tags, Completion::Web, now).await?;
    } else {
        let snap = yaml::encode(&params_yaml(&sanitized));
        qdb::insert_quiz_submission_snapshot(pool, qs.id, attempt, &snap, now).await?;
    }
    redirect_with_flash(&call, sess, &quiz_url, &[("notice", SUBMITTED)]).map_err(Fallback::after_write)
}

/// Everything the completion would do that isn't ported goes to Rails before
/// any write.
async fn guard_completion(
    pool: &canvas_db::PgPool,
    quiz: &QuizRow,
    qs: &QuizSubmissionRow,
    now: NaiveDateTime,
) -> Result<super::module_action::QuizModuleTags, Fallback> {
    let tags = super::module_action::load_unlockable(pool, quiz.id, quiz.assignment_id, now).await?;
    if qdb::quiz_has_regrades(pool, quiz.id).await? {
        return Err(Fallback("quiz submit regrade"));
    }
    if quiz.quiz_type.as_deref() == Some("assignment")
        && qdb::quiz_submission_questions_aligned(pool, qs.id).await?
    {
        return Err(Fallback("quiz submit outcome alignments"));
    }
    if qs.end_at.is_some() {
        return Err(Fallback("quiz submit timed submission"));
    }
    Ok(tags)
}

fn deep_merge(dst: &mut Map<String, Value>, src: Map<String, Value>) {
    for (k, v) in src {
        match (dst.get_mut(&k), v) {
            (Some(Value::Object(d)), Value::Object(s)) => deep_merge(d, s),
            (_, v) => {
                dst.insert(k, v);
            }
        }
    }
}

/// `QuizSubmission#complete!(params)` for the API (`QuizSubmissionService#complete`):
/// a full snapshot of the params over the backed-up answers, then grading the
/// backed-up answers; no `question_answered` event.
pub(super) async fn complete_api(
    call: &Call,
    course: &canvas_db::serializer_rows::Course,
    quiz: &QuizRow,
    qs: QuizSubmissionRow,
    params: Map<String, Value>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let tags = guard_completion(pool, quiz, &qs, now).await?;
    let stored = match decode_yaml_json(qs.submission_data.as_deref())? {
        Some(Value::Object(m)) => m,
        Some(Value::Array(_)) => return Err(Fallback("quiz complete already graded")),
        _ => Map::new(),
    };
    complete(call, course, quiz, qs, stored, params, &tags, Completion::Api, now).await
}

/// `Quizzes::SubmissionGrader.new(qs).grade_submission(finished_at: qs.finished_at_fallback)`
/// for an outstanding (overdue, unsubmitted) quiz submission.
pub(super) async fn grade_outstanding(
    call: &Call,
    course: &canvas_db::serializer_rows::Course,
    quiz: &QuizRow,
    qs: QuizSubmissionRow,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let tags = super::module_action::load_unlockable(pool, quiz.id, quiz.assignment_id, now).await?;
    if qdb::quiz_has_regrades(pool, quiz.id).await? {
        return Err(Fallback("outstanding grade regrade"));
    }
    if quiz.quiz_type.as_deref() == Some("assignment") && qdb::quiz_submission_questions_aligned(pool, qs.id).await? {
        return Err(Fallback("outstanding grade outcome alignments"));
    }
    let stored = match decode_yaml_json(qs.submission_data.as_deref())? {
        Some(Value::Object(m)) => m,
        Some(Value::Array(_)) => return Err(Fallback("outstanding grade already graded")),
        _ => Map::new(),
    };
    complete(call, course, quiz, qs, stored, Map::new(), &tags, Completion::Outstanding, now).await
}

/// Which `SubmissionGrader#grade_submission` caller runs: the web form's
/// `complete!(params)`, the API's `complete!`, or
/// `OutstandingQuizSubmissionManager#grade_by_ids` (grading the backed-up
/// answers with no snapshot, `mark_completed` or `question_answered` event).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Completion {
    Web,
    Api,
    Outstanding,
}

#[allow(clippy::too_many_arguments)]
async fn complete(
    call: &Call,
    course: &canvas_db::serializer_rows::Course,
    quiz: &QuizRow,
    qs: QuizSubmissionRow,
    stored: Map<String, Value>,
    sanitized: Map<String, Value>,
    module_tags: &super::module_action::QuizModuleTags,
    mode: Completion,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let attempt = qs.attempt.unwrap_or(0);
    let quiz_data_yaml = match qs.quiz_data.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(s) => crate::api::raised::yaml(s)?,
        None => Yaml::Array(Vec::new()),
    };
    let questions: Vec<Value> = match super::common::yaml_to_json(&quiz_data_yaml) {
        Value::Array(a) => a,
        _ => Vec::new(),
    };

    // `submission_data[:attempt] == attempt` (backups store it as an Integer)
    let same_attempt = stored.get("attempt").and_then(Value::as_i64) == Some(i64::from(attempt));
    let (snap, params_hash, event) = match mode {
        Completion::Outstanding => (None, stored, None),
        Completion::Api => {
            // `complete!` with no data: `snapshot!({}, full_snapshot: true)` merges the
            // answers into a plain `{}` (a Hash, not indifferent access)
            let _ = sanitized;
            let plain = Yaml::Hash(stored.iter().map(|(k, v)| (Yaml::Str(k.clone()), super::common::json_to_yaml(v))).collect());
            (Some(yaml::encode(&plain)), stored, None)
        }
        Completion::Web => {
            let snap = yaml::encode(&params_yaml(&sanitized));
            let mut params_hash = if same_attempt { stored } else { Map::new() };
            deep_merge(&mut params_hash, sanitized);
            let event = question_answered_event(&quiz_data_yaml, &params_hash)?;
            (Some(snap), params_hash, event)
        }
    };
    let survey = matches!(quiz.quiz_type.as_deref(), Some("survey" | "graded_survey"));
    let graded_survey = quiz.quiz_type.as_deref() == Some("graded_survey");
    let grade = grader::grade_questions(
        &questions,
        &params_hash,
        survey,
        graded_survey,
        quiz.points_possible,
    )
    .map_err(|_| Fallback("quiz submit grade html sanitize"))?;

    let for_assignment = quiz.assignment_id.is_some()
        && qdb::assignment_is_online_quiz(pool, quiz.assignment_id.unwrap_or(0)).await?;
    let user_id = qs.user_id.unwrap_or(0);
    let for_assignment = for_assignment && qs.user_id.is_some();
    let kept = kept_score(pool, quiz, &qs, grade.score).await?;
    let pending = grade.workflow_state == "pending_review";
    // `finished_at ||= opts[:finished_at] || Time.zone.now` (grade_by_ids passes
    // `finished_at_fallback`: `[end_at, now].min`)
    let finished_at = match mode {
        Completion::Outstanding => qs.finished_at.unwrap_or_else(|| qs.end_at.map_or(now, |e| e.min(now))),
        _ => qs.finished_at.unwrap_or(now),
    };

    if for_assignment {
        // under a collector: the save below runs the module actions it owes
        canvas_db::module_events::collect(sg::quiz_grade_guards(pool, quiz.assignment_id.unwrap_or(0), user_id, now))
            .await
            .0
            .map_err(grade_fallback)?;
    }

    // Writes start here.
    if let Some(snap) = &snap {
        qdb::insert_quiz_submission_snapshot(pool, qs.id, attempt, snap, now).await?;
        qdb::mark_quiz_submission_completed(pool, qs.id).await?;
    }
    if let Some(answers) = event {
        insert_answered_event(pool, &qs, attempt, answers, now).await?;
    }

    let sub_yaml = Yaml::Array(grade.answers.iter().map(grader::GradedAnswer::to_yaml).collect());
    // The quiz submission's UPDATE lands before the assignment submission's
    // save (`grade_submission!` is an `after_update`), which reads its state.
    let mut row = qdb::complete_quiz_submission_row(
        pool,
        qs.id,
        qs.submission_id,
        grade.score,
        kept,
        &yaml::encode(&sub_yaml),
        grade.workflow_state,
        finished_at,
        quiz.points_possible,
        now,
    )
    .await?;
    let mut submission_id = qs.submission_id;
    if for_assignment {
        let aid = quiz.assignment_id.unwrap_or(0);
        let post_manually =
            canvas_db::speedgrader_rows::assignment_post_manually(pool, course.id, aid).await?;
        let request_id = call.ctx.request_id();
        let fields = QuizGradeFields {
            quiz_id: quiz.id,
            quiz_submission_id: qs.id,
            qs_score: Some(grade.score),
            kept_score: Some(kept),
            finished_at: Some(finished_at),
            pending_review: pending,
            attempt,
            post_manually,
            request_id: &request_id,
            grader_id: None,
            just_completed: true,
            instance: sg::QuizSubmissionInstance::Found,
        };
        let before_state = qdb::submission_workflow_state(pool, aid, user_id).await?;
        // `update_final_score`'s `multiple_module_actions`, inline outside production
        let sub = crate::routes::modules::module_action::with_module_actions(
            &call.ctx,
            sg::save_quiz_submission_grade(pool, aid, user_id, &fields, now),
        )
        .await?
        .map_err(grade_fallback)
        .map_err(Fallback::after_write)?;
        submission_id = Some(sub.id);
        if row.submission_id != submission_id {
            row = qdb::set_quiz_submission_submission_id(pool, qs.id, sub.id).await?;
        }
        enqueue_submission_save_jobs(pool, course.id, sub.id, now).await?;
        // `Submission#update_planner_override`
        if sub.workflow_state == "graded" && before_state.as_deref() == Some("unsubmitted") {
            qdb::complete_existing_planner_override(pool, quiz.id, aid, user_id, now).await?;
        }
    }

    // `QuizSubmission#update_planner_override`
    if qs.user_id.is_some() {
        if row.workflow_state == "complete" && submission_id.is_none() {
            qdb::complete_quiz_planner_override(pool, quiz.id, user_id, now).await?;
        }
        qdb::delete_quiz_submitting_ignores(pool, quiz.id, user_id).await?;
    }
    let version = version_yaml(&qs, &row, sub_yaml, quiz_data_yaml, now);
    let version = loaded_version_yaml(version, for_assignment);
    qdb::insert_quiz_submission_version(pool, qs.id, &version, now).await?;
    // `QuizSubmission#context_module_action` (after save, then again from
    // `SubmissionGrader#grade_submission`)
    if let Some(uid) = qs.user_id {
        use super::module_action::{Action, run};
        for _ in 0..2 {
            run(&call.ctx, module_tags, course.id, quiz.assignment_id, uid, Action::Scored, Some(kept), now).await?;
            run(&call.ctx, module_tags, course.id, quiz.assignment_id, uid, Action::Submitted, Some(kept), now)
                .await?;
        }
    }
    Ok(())
}

/// `score_to_keep` for the attempt being graded (no version written yet).
pub(super) async fn kept_score(
    pool: &canvas_db::PgPool,
    quiz: &QuizRow,
    qs: &QuizSubmissionRow,
    score: f64,
) -> Result<f64, Fallback> {
    let policy = quiz.scoring_policy.as_deref().unwrap_or("keep_highest");
    if policy != "keep_highest" && policy != "keep_average" {
        return Ok(score);
    }
    let mut scores: Vec<(i64, f64)> = vec![(i64::from(qs.attempt.unwrap_or(0)), score)];
    let mut versions = qdb::quiz_submission_versions_raw(pool, qs.id).await?;
    versions.reverse();
    for (_, raw) in versions {
        let v = crate::api::raised::yaml(&raw)?;
        let Value::Object(m) = super::common::yaml_to_json(&v) else {
            return Err(Fallback("quiz submission version YAML"));
        };
        let att = m.get("attempt").and_then(Value::as_i64).unwrap_or(0);
        if scores.iter().any(|(a, _)| *a == att) {
            continue;
        }
        scores.push((att, m.get("score").and_then(Value::as_f64).unwrap_or(0.0)));
    }
    Ok(if policy == "keep_highest" {
        scores.iter().map(|(_, s)| *s).fold(f64::MIN, f64::max)
    } else {
        let avg = scores.iter().map(|(_, s)| *s).sum::<f64>() / scores.len() as f64;
        (avg * 100.0).round() / 100.0
    })
}

/// `QuestionAnsweredEventExtractor#extract_answers`. Answer records inside
/// `quiz_data` are plain string-keyed hashes, so the serializers that look
/// answers up by `answer[:id]` see `nil` ids; mirror that.
pub(super) fn question_answered_event(
    quiz_data: &Yaml,
    params: &Map<String, Value>,
) -> Result<Option<Vec<Value>>, Fallback> {
    let mut ids: Vec<String> = Vec::new();
    for k in params.keys() {
        if let Some(rest) = k.strip_prefix("question_") {
            let d: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if !d.is_empty() && !ids.contains(&d) {
                ids.push(d);
            }
        }
    }
    let Yaml::Array(qs) = quiz_data else {
        return Ok(None);
    };
    let mut answers = Vec::new();
    for q in qs {
        let qj = super::common::yaml_to_json(q);
        let Some(qid) = qj.get("id").and_then(Value::as_i64) else {
            continue;
        };
        if !ids.contains(&qid.to_string()) {
            continue;
        }
        let qtype = qj.get("question_type").and_then(Value::as_str).unwrap_or("");
        let answer = match qtype {
            "multiple_choice_question" | "true_false_question" | "short_answer_question"
            | "essay_question" | "numerical_question" | "text_only_question" => {
                super::answer_serializers::deserialize_submission_answer(
                    qtype, qid, &qj, params, true,
                )?
            }
            // `quiz_question.symbolize_keys` turns the nested answers into
            // string-keyed hashes, so `answer[:id]` is nil and nothing matches.
            "multiple_answers_question" => Value::Array(Vec::new()),
            _ => return Err(Fallback("quiz submit answer event question type")),
        };
        answers.push(serde_json::json!({
            "quiz_question_id": qid.to_string(),
            "answer": answer,
        }));
    }
    Ok((!answers.is_empty()).then_some(answers))
}

/// `QuestionAnsweredEventOptimizer#run!`: drop answers identical to the most
/// recent earlier answer for the same question.
fn optimize_answers(answers: Vec<Value>, prior: &[Option<String>]) -> Vec<Value> {
    let prior: Vec<Vec<Value>> = prior
        .iter()
        .map(|d| {
            d.as_deref()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default()
        })
        .collect();
    answers
        .into_iter()
        .filter(|a| {
            let qid = a.get("quiz_question_id");
            let previous = prior
                .iter()
                .find_map(|ev| ev.iter().find(|p| p.get("quiz_question_id") == qid));
            match previous {
                None => true,
                Some(p) => p.get("answer") != a.get("answer"),
            }
        })
        .collect()
}

/// `simply_versioned` YAML of the in-memory submission at save time: the row
/// as loaded plus the grader's changes (`mark_completed` went through
/// `update_all`, so `has_seen_results` keeps its loaded value).
fn version_yaml(
    before: &QuizSubmissionRow,
    row: &QuizSubmissionRow,
    submission_data: Yaml,
    quiz_data: Yaml,
    now: NaiveDateTime,
) -> Yaml {
    let s = |k: &str| Yaml::Str(k.to_string());
    let f = |v: Option<f64>| opt(v, Yaml::Float);
    let i = |v: Option<i64>| opt(v, Yaml::Int);
    let i32_ = |v: Option<i32>| opt(v, |n| Yaml::Int(i64::from(n)));
    let b = |v: Option<bool>| opt(v, Yaml::Bool);
    let t = |v: Option<NaiveDateTime>| opt(v, yaml_time);
    let st = |v: &Option<String>| opt(v.clone(), Yaml::Str);
    Yaml::Hash(vec![
        (s("id"), Yaml::Int(row.id)),
        (s("quiz_id"), Yaml::Int(row.quiz_id)),
        (s("quiz_version"), i32_(row.quiz_version)),
        (s("user_id"), i(row.user_id)),
        (s("submission_data"), submission_data),
        (s("submission_id"), i(row.submission_id)),
        (s("score"), f(row.score)),
        (s("kept_score"), f(row.kept_score)),
        (s("quiz_data"), quiz_data),
        (s("started_at"), t(row.started_at)),
        (s("end_at"), t(row.end_at)),
        (s("finished_at"), t(row.finished_at)),
        (s("attempt"), i32_(row.attempt)),
        (s("workflow_state"), Yaml::Str(row.workflow_state.clone())),
        (s("created_at"), yaml_time(row.created_at)),
        (s("updated_at"), yaml_time(now)),
        (s("fudge_points"), f(row.fudge_points)),
        (s("quiz_points_possible"), f(row.quiz_points_possible)),
        (s("extra_attempts"), i32_(row.extra_attempts)),
        (s("temporary_user_code"), st(&row.temporary_user_code)),
        (s("extra_time"), i32_(row.extra_time)),
        (s("manually_unlocked"), b(row.manually_unlocked)),
        (s("manually_scored"), b(row.manually_scored)),
        (s("validation_token"), st(&row.validation_token)),
        (s("score_before_regrade"), f(row.score_before_regrade)),
        (s("was_preview"), b(row.was_preview)),
        (s("has_seen_results"), b(before.has_seen_results)),
        (s("question_references_fixed"), b(row.question_references_fixed)),
        (s("root_account_id"), i(row.root_account_id)),
    ])
}

/// `grade_submission`'s assignments, then the save's callbacks: the order
/// Rails' in-memory attributes list them (captured from its version YAML).
/// `submission_id` is assigned only for an assignment's quiz with a user.
const GRADED_LEADING: &[&str] = &[
    "quiz_id",
    "id",
    "manually_scored",
    "score",
    "submission_data",
    "workflow_state",
    "score_before_regrade",
    "manually_unlocked",
    "finished_at",
    "submission_id",
    "quiz_points_possible",
    "kept_score",
    "root_account_id",
];

/// The version YAML of the graded in-memory submission: [`GRADED_LEADING`]
/// first, then column order, its times `ActiveSupport::TimeWithZone`s.
fn loaded_version_yaml(version: Yaml, for_assignment: bool) -> String {
    let Yaml::Hash(mut entries) = version else { unreachable!("version_yaml builds a Hash") };
    let mut ordered = Vec::with_capacity(entries.len());
    for name in GRADED_LEADING {
        if *name == "submission_id" && !for_assignment {
            continue;
        }
        if let Some(i) = entries.iter().position(|(k, _)| matches!(k, Yaml::Str(s) if s == name)) {
            ordered.push(entries.remove(i));
        }
    }
    ordered.extend(entries);
    let utc = || Yaml::Object {
        class: "ActiveSupport::TimeZone".into(),
        ivars: vec![(Yaml::Str("name".into()), Yaml::Str("Etc/UTC".into()))],
    };
    let ordered = ordered
        .into_iter()
        .map(|(k, v)| match v {
            Yaml::Time(t) => (
                k,
                Yaml::Object {
                    class: "ActiveSupport::TimeWithZone".into(),
                    ivars: vec![
                        (Yaml::Str("utc".into()), Yaml::Time(t.clone())),
                        (Yaml::Str("zone".into()), utc()),
                        (Yaml::Str("time".into()), Yaml::Time(t)),
                    ],
                },
            ),
            v => (k, v),
        })
        .collect();
    encode_version(ordered)
}

/// A quiz submission version's YAML as Psych dumps the loaded record: its
/// top-level `TimeWithZone`s share one zone object (`&1`, then `*1`);
/// `quiz_data`'s own times keep theirs.
pub(super) fn encode_version(entries: Vec<(Yaml, Yaml)>) -> String {
    use canvas_core::yaml::RubyValue as R;
    let mut zone_written = false;
    let out = entries
        .into_iter()
        .map(|(k, v)| {
            let v = match v {
                Yaml::Object { class, ivars } if class == "ActiveSupport::TimeWithZone" => R::Object {
                    class,
                    ivars: ivars
                        .into_iter()
                        .map(|(ik, iv)| {
                            let iv = if matches!(&ik, Yaml::Str(s) if s == "zone") {
                                let z = if zone_written { R::Alias(1) } else { R::Anchor(1, Box::new(iv.into())) };
                                zone_written = true;
                                z
                            } else {
                                iv.into()
                            };
                            (ik.into(), iv)
                        })
                        .collect(),
                },
                other => other.into(),
            };
            (R::from(k), v)
        })
        .collect();
    yaml::encode_ruby(&R::Hash(out))
}

/// `Submission` `after_save` jobs: `touch_graders` (`Course#clear_todo_list_cache_later(:admins)`)
/// and `update_assignment` (`Submission#context_module_action`).
pub(super) async fn enqueue_submission_save_jobs(
    pool: &canvas_db::PgPool,
    course_id: i64,
    sub_id: i64,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_jobs::queue::OnConflict;
    use canvas_jobs::ruby::{
        PerformableMethod, RubyJob, RubyOptions, RubyValue, Sender, enqueue, shard_id_from_default,
    };
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = shard_id_from_default(default_shard);
    let gid = |id: i64| if default_shard == 0 { id } else { default_shard * 10_000_000_000_000 + id };
    let mut conn = pool.acquire().await?;
    let clear = RubyJob::PerformableMethod(
        PerformableMethod::on_record("Course", course_id, "clear_todo_list_cache")
            .arg(RubyValue::Symbol("admins".into()))
            .sender(Sender::SelfObject),
    );
    let clear_opts = RubyOptions {
        run_at: Some(now + chrono::TimeDelta::seconds(15)),
        singleton: Some(format!("course_clear_cache_{}_admins", gid(course_id))),
        on_conflict: Some(OnConflict::Patient),
        shard_id,
        ..RubyOptions::default()
    };
    enqueue(&mut conn, &clear, &clear_opts, now)
        .await
        .map_err(Fallback::after_write)?;
    let module = RubyJob::PerformableMethod(
        PerformableMethod::on_record("Submission", sub_id, "context_module_action")
            .sender(Sender::SelfObject),
    );
    let module_opts = RubyOptions {
        singleton: Some(format!("submission_context_module_action_{}", gid(sub_id))),
        on_conflict: Some(OnConflict::Patient),
        shard_id,
        ..RubyOptions::default()
    };
    enqueue(&mut conn, &module, &module_opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
}

fn grade_fallback(e: GradeError) -> Fallback {
    match e {
        GradeError::Fallback(r) => Fallback(r),
        GradeError::Db(e) => Fallback::from(e),
        _ => Fallback("quiz submit assignment submission"),
    }
}

/// `QuestionAnsweredEventExtractor#create_event!` after `extract_answers`:
/// drop answers that repeat the latest earlier event, then save if any remain.
pub(super) async fn insert_answered_event(
    pool: &canvas_db::PgPool,
    qs: &QuizSubmissionRow,
    attempt: i32,
    answers: Vec<Value>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let started = qs.started_at.unwrap_or(qs.created_at);
    let prior = qdb::question_answered_events(pool, qs.id, attempt, started, now).await?;
    let answers = optimize_answers(answers, &prior);
    if !answers.is_empty() {
        let data = serde_json::to_string(&Value::Array(answers)).unwrap_or_default();
        qdb::insert_quiz_submission_event(
            pool,
            qs.id,
            attempt,
            "question_answered",
            Some(&data),
            None,
            qs.root_account_id,
            now,
        )
        .await?;
    }
    Ok(())
}
