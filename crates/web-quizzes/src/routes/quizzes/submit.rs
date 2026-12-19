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

use axum::extract::{Path, Request, State};
use axum::http::HeaderMap;
use axum::http::header::SET_COOKIE;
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
use crate::AppState;
use crate::api::{self, Call, Fallback};
use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_hash};

pub async fn create_web(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let uri = req.uri().clone();
    let lang = accept_language(&req);
    let remote_ip = crate::remote_ip::remote_ip(req.headers(), crate::remote_ip::peer(&req));
    let xhr = crate::routes::inbox::is_xhr(&req);
    let headers = req.headers().clone();
    api::serve(app, req, move |call| async move {
        let res = create_action(call, headers, course_id, quiz_id, lang, remote_ip, uri).await?;
        Ok(crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res))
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

pub(super) fn redirect_with_flash(
    call: &Call,
    mut sess: SessionHash,
    target: &str,
    flashes: &[(&str, &str)],
) -> Result<Response, Fallback> {
    let key = &call.ctx.app.cookie_key;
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
const PROTECTED: &str = "This quiz is protected and is only available from certain locations.  The computer you are currently using does not appear to be at a valid location for taking this quiz.";

#[allow(clippy::too_many_arguments)]
async fn create_action(
    call: Call,
    headers: HeaderMap,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
    remote_ip: Option<std::net::IpAddr>,
    uri: axum::http::Uri,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback::NOT_FOUND),
    };
    english_context(&call, &course).await?;
    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", course.id, None)));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        // `require_quiz`; the controller sets no tab
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", course.id, None)));
    };
    let key = &call.ctx.app.cookie_key;
    let mut sess = SessionHash::from_headers(key, &headers, call.ctx.clock.now().timestamp());
    let popup = matches!(sess.get("lockdown_browser_popup"), Some(v) if !matches!(v, SessionVal::Nil | SessionVal::Bool(false)));
    if quiz.access_code.as_deref().is_some_and(|c| !c.is_empty()) {
        // write-safety: the session, not the database
        super::common::delete_session_access_code(&mut sess, quiz.id);
    }
    let mut quiz_url = format!("{}/courses/{}/quizzes/{}", call.origin, course.id, quiz.id);

    let viewer = call.ctx.login.as_ref().map(|l| l.user.id);
    let me = viewer.unwrap_or_default();
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let mut cp = eval_course_perms(&mut perm, &course, viewer).await?;
    load_observer_context(pool, course.id, viewer, &mut cp).await?;
    let now = call.ctx.clock.now_naive();
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = qdb::user_student_section_ids(pool, course.id, me).await?;
    let visible = quiz_visible_to_user(pool, &quiz, &cp, viewer, &q_ovs, &ov_students, &student_secs).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, viewer, visible, has_gp, now).await?;

    // `is_previewing?` decides `previewing_params` on every redirect below
    let previewing = call.params.get("preview").is_some() && rights.preview;
    if previewing {
        quiz_url.push_str("?preview=1");
    }
    if quiz.ip_filter.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        let ip = super::common::quiz_client_ip(&call, &headers, remote_ip).await?;
        if super::common::ip_denied(quiz.ip_filter.as_deref(), ip)? {
            if popup {
                return close_popup(call, headers, uri, sess, course.id, quiz.id, true).await;
            }
            return redirect_with_flash(&call, sess, &quiz_url, &[("error", PROTECTED), ("notice", SUBMITTED)]);
        }
    }
    if !rights.submit {
        if popup {
            return close_popup(call, headers, uri, sess, course.id, quiz.id, false).await;
        }
        return redirect_with_flash(&call, sess, &quiz_url, &[("notice", SUBMITTED)]);
    }

    let temporary = previewing || viewer.is_none();
    let found = if temporary {
        match super::common::temporary_user_code(&sess) {
            Some(code) => qdb::find_preview_quiz_submission(pool, quiz.id, &code).await?,
            None => None,
        }
    } else {
        qdb::find_quiz_submission_for_user(pool, quiz.id, me, false).await?
    };
    let generated = found.is_none();
    let qs = if let Some(qs) = found {
        qs
    } else {
        let code = super::common::temporary_user_code(&sess);
        let id = if previewing {
            let code = code.unwrap_or_else(|| format!("user_{me}"));
            super::take_page::start_preview_attempt(&call, &course, &quiz, me, &code).await?
        } else {
            let (_, _, lock_at) = super::take_page::effective_dates_for_user(
                &quiz, &q_ovs, &ov_students, &student_secs, me,
            );
            let in_paced = qdb::course_enable_paces(pool, course.id).await?;
            let questions = super::take_page::build_submission_questions(&call, &quiz).await?;
            // SubmissionManager keys a non-User on user.to_s (nil.to_s is "").
            let guest = viewer.is_none().then(|| code.unwrap_or_default());
            let prior = if guest.as_deref() == Some("") {
                qdb::find_preview_quiz_submission(pool, quiz.id, "").await?
            } else { None };
            super::take_page::start_attempt(
                &call, &course, &quiz, viewer, guest.as_deref(),
                call.params.get("preview").map(|_| false), prior.as_ref(), questions, lock_at, in_paced,
            ).await?
        };
        qdb::find_quiz_submission(pool, Some(quiz.id), id, false).await
            .map_err(Fallback::after_write)?
            .ok_or_else(|| Fallback::after_write("missing generated quiz submission"))?
    };
    let token_ok = temporary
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

    let result = record_turn_in(&call, &course, &quiz, qs, generated, raw_course_id, raw_quiz_id, now).await;
    if generated { result.map_err(Fallback::after_write)?; } else { result?; }
    if popup {
        return close_popup(call, headers, uri, sess, course.id, quiz.id, false).await.map_err(Fallback::after_write);
    }
    redirect_with_flash(&call, sess, &quiz_url, &[("notice", SUBMITTED)]).map_err(Fallback::after_write)
}

/// The popup flag is consumed after grading. An invalid submission token
/// returns earlier, leaving the popup open for the form to retry.
async fn close_popup(
    call: Call, headers: HeaderMap, uri: axum::http::Uri, mut session: SessionHash,
    course_id: i64, quiz_id: i64, protected: bool,
) -> Outcome {
    use crate::page::{self, CourseShell, Page, Req, Shell};
    session.delete("lockdown_browser_popup");
    let (mut parts, ()) = axum::http::Request::post(uri)
        .body(()).expect("parsed URI").into_parts();
    parts.headers = headers;
    let mut req = Req::from_parts(call.ctx, &parts);
    req.params = call.params;
    let shell = if req.ctx.login.is_some() {
        Shell::load(&req).await?
    } else {
        Shell::load_anonymous(&req).await?
    };
    let course = CourseShell::load_any_root(&req, &shell, course_id, &["read"]).await?;
    let url = format!("{}/courses/{course_id}/quizzes/{quiz_id}", req.base_url());
    let target = serde_json::Value::String(url);
    let page = course.page(Page {
        content: format!(
            "\n<script type=\"text/javascript\">\n  setTimeout(function() {{\n    window.opener.location = {target};\n    window.close();\n  }}, 10);\n</script>\n"
        ),
        flash_now: if protected { vec![("error", PROTECTED.to_string())] } else { Vec::new() },
        ..Page::default()
    });
    let res = page::render(&req, &shell, page).await?;
    Ok(super::show_page::commit_session(&req, session, res))
}

async fn record_turn_in(
    call: &Call,
    course: &canvas_db::serializer_rows::Course,
    quiz: &QuizRow,
    qs: QuizSubmissionRow,
    generated: bool,
    raw_course_id: String,
    raw_quiz_id: String,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    // `params.to_unsafe_h`: body, then query, then path parameters.
    let mut body = call.params.tree_json();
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
        Some(super::module_action::load_tags(pool, quiz.id, quiz.assignment_id).await?)
    } else {
        None
    };

    if let Some(tags) = module_tags {
        complete(&call.ctx, &call.origin, course, quiz, qs, stored_map, sanitized, &tags, Completion::Web { generated }, now).await?;
    } else {
        let snap = yaml::encode(&params_yaml(&sanitized));
        qdb::insert_quiz_submission_snapshot(pool, qs.id, qs.attempt, &snap, now).await?;
    }
    Ok(())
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
    let stored = match decode_yaml_json(qs.submission_data.as_deref())? {
        Some(Value::Object(m)) => m,
        // `snapshot!(full_snapshot: true)`: `sanitize_params(...).merge!(submission_data)`
        Some(Value::Array(_)) => {
            return Err(Fallback::raised("TypeError", "no implicit conversion of Array into Hash".into()));
        }
        _ => Map::new(),
    };
    let tags = super::module_action::load_tags(pool, quiz.id, quiz.assignment_id).await?;
    complete(&call.ctx, &call.origin, course, quiz, qs, stored, params, &tags, Completion::Api, now).await
}

/// `Quizzes::SubmissionGrader.new(qs).grade_submission(finished_at: qs.finished_at_fallback)`
/// for an outstanding (overdue, unsubmitted) quiz submission.
pub(super) async fn grade_outstanding(
    ctx: &crate::ctx::Ctx,
    origin: &str,
    course: &canvas_db::serializer_rows::Course,
    quiz: &QuizRow,
    qs: QuizSubmissionRow,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    grade_pending_submission(ctx, origin, course, quiz, qs, now, false).await
}

pub(super) async fn grade_pending_submission(
    ctx: &crate::ctx::Ctx,
    origin: &str,
    course: &canvas_db::serializer_rows::Course,
    quiz: &QuizRow,
    qs: QuizSubmissionRow,
    now: NaiveDateTime,
    by_course: bool,
) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let stored = match decode_yaml_json(qs.submission_data.as_deref())? {
        Some(Value::Object(m)) => m,
        // `grade_submission` raises first
        Some(Value::Array(_)) => {
            return Err(Fallback::raised(
                "Quizzes::SubmissionGrader::AlreadyGradedError",
                format!("Can't grade an already-submitted submission: {} Array", qs.workflow_state),
            ));
        }
        _ => Map::new(),
    };
    let tags = super::module_action::load_tags(pool, quiz.id, quiz.assignment_id).await?;
    let mode = Completion::Outstanding { by_course, completed: qs.is_completed() };
    complete(ctx, origin, course, quiz, qs, stored, Map::new(), &tags, mode, now).await
}

/// Which `SubmissionGrader#grade_submission` caller runs: the web form's
/// `complete!(params)`, the API's `complete!`, or
/// `OutstandingQuizSubmissionManager#grade_by_ids` (grading the backed-up
/// answers with no snapshot, `mark_completed` or `question_answered` event).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Completion {
    Web { generated: bool },
    Api,
    /// Course-level eager loading leaves quiz_id in column order. Checking
    /// completed? && !graded? reads submission_data before scoring.
    Outstanding { by_course: bool, completed: bool },
}

#[allow(clippy::too_many_arguments)]
async fn complete(
    ctx: &crate::ctx::Ctx,
    origin: &str,
    course: &canvas_db::serializer_rows::Course,
    quiz: &QuizRow,
    qs: QuizSubmissionRow,
    stored: Map<String, Value>,
    sanitized: Map<String, Value>,
    module_tags: &super::module_action::QuizModuleTags,
    mode: Completion,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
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
    let overdue = matches!(mode, Completion::Web { .. })
        && qs.end_at.is_some_and(|e| {
            let cutoff = now - chrono::TimeDelta::minutes(5);
            e < cutoff.into() && !quiz.disable_timer_autosubmission
        });
    let (snap, params_hash, event) = match mode {
        Completion::Outstanding { .. } => (None, stored, None),
        Completion::Api => {
            // `complete!` with no data: `snapshot!({}, full_snapshot: true)` merges the
            // answers into a plain `{}` (a Hash, not indifferent access)
            let _ = sanitized;
            // the stored entries keep their key types (`:validation_token`, `:cnt` are Symbols)
            let raw = qs.submission_data.as_deref().filter(|s| !s.trim().is_empty()).map(crate::api::raised::yaml).transpose()?;
            let plain = match raw {
                Some(Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries)) => Yaml::Hash(entries),
                _ => Yaml::Hash(stored.iter().map(|(k, v)| (Yaml::Str(k.clone()), super::common::json_to_yaml(v))).collect()),
            };
            (Some(yaml::encode(&plain)), stored, None)
        }
        Completion::Web { .. } => {
            let snap = yaml::encode(&params_yaml(&sanitized));
            let mut merged = if same_attempt { stored.clone() } else { Map::new() };
            deep_merge(&mut merged, sanitized);
            let event = question_answered_event(&quiz_data_yaml, &merged)?;
            let grade_params = if overdue { stored } else { merged };
            (Some(snap), grade_params, event)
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
    )?;

    let for_assignment = quiz.assignment_id.is_some()
        && qdb::assignment_is_online_quiz(pool, quiz.assignment_id.unwrap_or(0)).await?;
    let user_id = qs.user_id.unwrap_or(0);
    let for_assignment = for_assignment && qs.user_id.is_some();
    let kept = kept_score(pool, quiz, &qs, grade.score).await?;
    // `finished_at ||= opts[:finished_at] || Time.zone.now` (grade_by_ids passes
    // `finished_at_fallback`: `[end_at, now].min`)
    let finished_at: crate::time_parse::WideTime = match mode {
        Completion::Outstanding { .. } => {
            qs.finished_at.unwrap_or_else(|| qs.end_at.map_or_else(|| now.into(), |e| e.min(now.into())))
        }
        _ => qs.finished_at.unwrap_or_else(|| now.into()),
    };
    // `[end_at, now].min` keeps `end_at` on a tie
    let finished_is_end_at = matches!(mode, Completion::Outstanding { .. })
        && qs.finished_at.is_none()
        && qs.end_at.is_some_and(|e| e <= now.into());

    if for_assignment {
        // under a collector: the save below runs the module actions it owes
        canvas_db::module_events::collect(sg::quiz_grade_guards(pool, quiz.assignment_id.unwrap_or(0), user_id, now))
            .await
            .0
            .map_err(grade_fallback)?;
    }

    // `update_attachment_associations`: the save changes `submission_data`
    let associations = crate::user_content::association_creation_enabled(ctx).await?;
    let req = crate::user_content::Req { ctx, origin, no_verifiers: false };
    let answer_plan = if associations {
        let html = grade.answers.iter().filter_map(|answer| {
            answer.details.get("text").and_then(Value::as_str).filter(|t| !t.trim().is_empty())
        }).collect::<Vec<_>>().join("\n");
        // Only the web form sets updating_user. The callback clears the
        // existing associations before scanning the final answers.
        let user = ctx.login.as_ref().filter(|_| matches!(mode, Completion::Web { .. })).map(|l| l.user.id);
        if user.is_none() {
            if ctx.app.test_mode && canvas_a11y::user_content::associable_links(&html)
                .is_ok_and(|ids| !ids.is_empty())
            {
                return Err(Fallback::raised("RuntimeError", format!(
                    "User is required to update attachment links for Quizzes::QuizSubmission:{}", qs.id
                )));
            }
            None
        } else {
            let owner = crate::user_content::Owner {
                class: "Quizzes::QuizSubmission", id: None,
                context: Some(("Course", course.id)), root_account_id: qs.root_account_id, concern: None,
            };
            Some(crate::user_content::plan_associations(&req, Some(&html), &owner, user).await?)
        }
    } else {
        None
    };
    let sub_yaml = Yaml::Array(grade.answers.iter().map(grader::GradedAnswer::to_yaml).collect());
    // The quiz submission's UPDATE lands before the assignment submission's
    // save (`grade_submission!` is an `after_update`), which reads its state.
    let outcomes = super::outcomes::Outcomes::plan(ctx, course, quiz, &qs, &quiz_data_yaml,
        &sub_yaml, attempt, finished_at.naive(), grade.workflow_state, None, kept).await?;
    let regrade = super::regrade::Run::plan(pool, quiz, &qs, super::regrade::Attempt {
        answers: sub_yaml.clone(), questions: quiz_data_yaml.clone(), score: grade.score,
    }, origin).await?;
    let quiz_data_ids: Vec<i64> = questions.iter().filter_map(|q| q.get("id").and_then(Value::as_i64)).collect();

    // Writes start here.
    if let Some(snap) = &snap {
        qdb::insert_quiz_submission_snapshot(pool, qs.id, attempt, snap, now).await?;
        qdb::mark_quiz_submission_completed(pool, qs.id).await?;
    }
    if let Some(answers) = event {
        insert_answered_event(pool, &qs, attempt, answers, now).await?;
    }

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
    if for_assignment {
        row = save_assignment_grade(ctx, course, quiz, row, true, now).await.map_err(Fallback::after_write)?;
    }
    let submission_id = row.submission_id;

    // `QuizSubmission#update_planner_override`
    if qs.user_id.is_some() {
        if row.workflow_state == "complete" && submission_id.is_none() {
            qdb::complete_quiz_planner_override(pool, quiz.id, user_id, now).await?;
        }
        qdb::delete_quiz_submitting_ignores(pool, quiz.id, user_id).await?;
    }
    if associations {
        qdb::clear_quiz_submission_associations(pool, qs.id).await?;
        if let Some(plan) = answer_plan {
            plan.apply(&req, qs.id).await.map_err(Fallback::after_write)?;
        }
        qdb::clone_quiz_submission_attachment_associations(pool, qs.id, quiz.id, &quiz_data_ids, row.root_account_id)
            .await?;
    }
    let version = version_yaml(&qs, &row, sub_yaml, quiz_data_yaml, now);
    let version = loaded_version_yaml(version, mode, for_assignment, finished_is_end_at);
    qdb::insert_quiz_submission_version(pool, qs.id, &version, now).await?;
    if let Some(outcomes) = outcomes {
        outcomes.save(pool, now).await.map_err(Fallback::after_write)?;
    }
    // `QuizSubmission#context_module_action` (after save, then again from
    // `SubmissionGrader#grade_submission`)
    if let Some(uid) = qs.user_id {
        use super::module_action::{Action, run};
        for _ in 0..2 {
            run(ctx, module_tags, course.id, quiz.assignment_id, uid, Action::Scored, Some(kept), now).await?;
            run(ctx, module_tags, course.id, quiz.assignment_id, uid, Action::Submitted, Some(kept), now)
                .await?;
        }
    }
    if let Some(run) = regrade {
        let run_id = run.start(pool, qs.id, now).await.map_err(Fallback::after_write)?;
        if let Some(current) = &run.current {
            let score = current.score;
            let kept = kept_score(pool, quiz, &row, score).await.map_err(Fallback::after_write)?;
            // The newest version of this attempt is rescored in place
            // before save_with_versioning! appends the next version.
            let number = qdb::version_number(pool, "Quizzes::QuizSubmission", row.id).await?;
            let mut rescored = row.clone();
            rescored.score_before_regrade = row.score;
            rescored.score = Some(score);
            let attrs = version_yaml(&qs, &rescored, current.answers.clone(), current.questions.clone(), now);
            let Yaml::Hash(entries) = attrs else { unreachable!("version_yaml builds a Hash") };
            let raw = version_in_order(entries, None);
            qdb::update_quiz_submission_version_yaml(pool, row.id, number, &raw).await?;
            row = qdb::save_regraded_attempt(pool, row.id, &yaml::encode(&current.answers),
                &yaml::encode(&current.questions), score, kept, now).await?;
            if for_assignment {
                row = save_assignment_grade(ctx, course, quiz, row, false, now).await.map_err(Fallback::after_write)?;
            }
            let attrs = version_yaml(&qs, &row, current.answers.clone(), current.questions.clone(), now);
            let raw = loaded_version_yaml(attrs, mode, for_assignment, finished_is_end_at);
            qdb::insert_quiz_submission_version(pool, row.id, &raw, now).await?;
            if let Some(uid) = qs.user_id {
                use super::module_action::{Action, run};
                run(ctx, module_tags, course.id, quiz.assignment_id, uid, Action::Scored, Some(kept), now).await?;
                run(ctx, module_tags, course.id, quiz.assignment_id, uid, Action::Submitted, Some(kept), now).await?;
            }
        }
        run.finish(pool, run_id, course.root_account_id, now).await.map_err(Fallback::after_write)?;
    }
    Ok(())
}

pub(super) async fn save_assignment_grade(
    ctx: &crate::ctx::Ctx, course: &canvas_db::serializer_rows::Course, quiz: &QuizRow,
    row: QuizSubmissionRow, just_completed: bool, now: NaiveDateTime,
) -> Result<QuizSubmissionRow, Fallback> {
    save_linked_grade(ctx.into(), Some(ctx), &ctx.request_id(), course, quiz, row, just_completed, now).await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn save_linked_grade(
    env: crate::routes::modules::module_action::ActionEnv<'_>, ctx: Option<&crate::Ctx>,
    request_id: &str, course: &canvas_db::serializer_rows::Course, quiz: &QuizRow,
    mut row: QuizSubmissionRow, just_completed: bool, now: NaiveDateTime,
) -> Result<QuizSubmissionRow, Fallback> {
    let pool = env.app.db.default_pool();
    let user_id = row.user_id.unwrap_or_default();
    let aid = quiz.assignment_id.unwrap_or(0);
    let post_manually =
        canvas_db::speedgrader_rows::assignment_post_manually(pool, course.id, aid).await?;
    let before_state = qdb::submission_workflow_state(pool, aid, user_id).await?;
    let fields = QuizGradeFields {
        quiz_id: quiz.id,
        quiz_submission_id: row.id,
        qs_score: row.score,
        kept_score: row.kept_score,
        finished_at: row.finished_at.and_then(|t| t.naive()),
        pending_review: row.workflow_state == "pending_review",
        attempt: row.attempt.unwrap_or(0),
        post_manually,
        request_id,
        grader_id: None,
        just_completed,
        instance: if !just_completed && row.submission_id.is_none() {
            sg::QuizSubmissionInstance::Relink { created: before_state.is_none() }
        } else {
            sg::QuizSubmissionInstance::Found
        },
    };
    // `update_final_score`'s `multiple_module_actions`, inline outside production
    let base = ctx.map(crate::notifications::base_url).unwrap_or_else(|| "http://localhost".into());
    let sub = crate::routes::modules::module_action::with_module_actions_inner(
        env, &base, ctx,
        sg::save_quiz_submission_grade(pool, aid, user_id, &fields, now),
    )
    .await?
    .map_err(grade_fallback)
    .map_err(Fallback::after_write)?;
    let submission_id = Some(sub.id);
    if row.submission_id != submission_id {
        row = qdb::set_quiz_submission_submission_id(pool, row.id, sub.id).await?;
    }
    enqueue_submission_save_jobs(pool, course.id, sub.id, now).await?;
    // `Submission#update_planner_override`
    if sub.workflow_state == "graded" && before_state.as_deref() == Some("unsubmitted") {
        qdb::complete_existing_planner_override(pool, quiz.id, aid, user_id, now).await?;
    }
    Ok(row)
}

/// `score_to_keep` for the attempt being graded (no version written yet).
pub(super) async fn kept_score(
    pool: &canvas_db::PgPool,
    quiz: &QuizRow,
    qs: &QuizSubmissionRow,
    score: f64,
) -> Result<f64, Fallback> {
    score_to_keep(pool, quiz, qs, Some(score)).await
}

pub(super) async fn score_to_keep(
    pool: &canvas_db::PgPool,
    quiz: &QuizRow,
    qs: &QuizSubmissionRow,
    score: Option<f64>,
) -> Result<f64, Fallback> {
    let policy = quiz.scoring_policy.as_deref().unwrap_or("keep_highest");
    let mut scores: Vec<(i64, f64)> = score.into_iter().map(|s| (i64::from(qs.attempt.unwrap_or(0)), s)).collect();
    let mut versions = qdb::quiz_submission_versions_raw(pool, qs.id).await?;
    versions.reverse();
    for (_, raw) in versions {
        let v = crate::api::raised::yaml(&raw)?;
        let Value::Object(m) = super::common::yaml_to_json(&v) else {
            continue;
        };
        let att = m.get("attempt").and_then(Value::as_i64).unwrap_or(0);
        if scores.iter().any(|(a, _)| *a == att) {
            continue;
        }
        scores.push((att, m.get("score").and_then(Value::as_f64).unwrap_or(0.0)));
    }
    if scores.is_empty() || !matches!(policy, "keep_highest" | "keep_average") {
        return Ok(scores.first().map_or(0.0, |s| s.1));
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
        // `quiz_question.symbolize_keys` is shallow, so nested `answers` hashes
        // with plain string keys expose `nil` for `answer[:id]` / `answer[:blank_id]`,
        // while `HashWithIndifferentAccess` or symbol-keyed entries expose their keys.
        let nested_sym_ok = |ans_yaml: &Yaml, key: &str| -> bool {
            match ans_yaml {
                Yaml::HashWithIndifferentAccess(_) => true,
                Yaml::Hash(entries) => entries.iter().any(|(k, _)| matches!(k, Yaml::Symbol(s) if s == key)),
                _ => false,
            }
        };
        let raw_answers: &[Yaml] = match q {
            Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => entries
                .iter()
                .find_map(|(k, v)| match (k, v) {
                    (Yaml::Str(s) | Yaml::Symbol(s), Yaml::Array(a)) if s == "answers" => Some(a.as_slice()),
                    _ => None,
                })
                .unwrap_or(&[]),
            _ => &[],
        };
        let answer = match qtype {
            "multiple_choice_question"
            | "true_false_question"
            | "short_answer_question"
            | "essay_question"
            | "numerical_question"
            | "calculated_question"
            | "file_upload_question"
            | "text_only_question" => super::answer_serializers::deserialize_submission_answer(
                qtype, qid, &qj, params, true,
            )?,
            "multiple_answers_question" => {
                if raw_answers.iter().any(|a| nested_sym_ok(a, "id")) {
                    super::answer_serializers::deserialize_submission_answer(qtype, qid, &qj, params, true)?
                } else {
                    Value::Array(Vec::new())
                }
            }
            "matching_question" => {
                if raw_answers.iter().any(|a| nested_sym_ok(a, "id")) {
                    super::answer_serializers::deserialize_submission_answer(qtype, qid, &qj, params, true)?
                } else {
                    let blank_key = format!("question_{qid}_answer_");
                    let mid = params
                        .get(&blank_key)
                        .and_then(|v| match v {
                            Value::String(s) if !s.trim().is_empty() => Some(Value::String(s.clone())),
                            Value::Number(n) => Some(Value::String(n.to_string())),
                            _ => None,
                        })
                        .unwrap_or(Value::Null);
                    Value::Array(
                        raw_answers
                            .iter()
                            .map(|_| serde_json::json!({ "answer_id": "", "match_id": mid }))
                            .collect(),
                    )
                }
            }
            "fill_in_multiple_blanks_question" | "multiple_dropdowns_question" => {
                if raw_answers.iter().any(|a| nested_sym_ok(a, "blank_id")) {
                    super::answer_serializers::deserialize_submission_answer(qtype, qid, &qj, params, true)?
                } else if raw_answers.is_empty() {
                    Value::Object(Map::new())
                } else {
                    let bkey = format!("question_{qid}_{}", super::answer_serializers::variable_id(""));
                    let val = params
                        .get(&bkey)
                        .and_then(|v| match v {
                            Value::String(s) if !s.trim().is_empty() => Some(Value::String(s.clone())),
                            Value::Number(n) => Some(Value::String(n.to_string())),
                            _ => None,
                        })
                        .unwrap_or(Value::Null);
                    let mut m = Map::new();
                    m.insert(String::new(), val);
                    Value::Object(m)
                }
            }
            _ => Value::Null,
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
        (s("end_at"), opt(row.end_at, |end| {
            let mut time = canvas_jobs::ruby::naive_utc_to_yaml_time(end.representative);
            time.year = end.year as i32;
            Yaml::Time(time)
        })),
        (s("finished_at"), opt(row.finished_at, |fin| {
            let mut time = canvas_jobs::ruby::naive_utc_to_yaml_time(fin.representative);
            time.year = fin.year as i32;
            Yaml::Time(time)
        })),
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
/// Rails' in-memory attributes list them (first read or assigned; captured
/// from its version YAML). `submission_id` is assigned only for an
/// assignment's quiz with a user.
const GRADED_TAIL: &[&str] = &[
    "workflow_state",
    "score_before_regrade",
    "manually_unlocked",
    "finished_at",
    "submission_id",
    "quiz_points_possible",
    "kept_score",
    "root_account_id",
];

/// The attributes read before [`GRADED_TAIL`]: the web `create` reads
/// `submission_data` first (`sanitize_params`' `graded?`); `grade_by_ids`
/// loads by ids and never reads `id` before the save.
fn graded_leading(mode: Completion) -> &'static [&'static str] {
    match mode {
        Completion::Web { .. } => &["quiz_id", "id", "submission_data", "manually_scored", "score"],
        Completion::Api => &["quiz_id", "id", "manually_scored", "score", "submission_data"],
        Completion::Outstanding { by_course, completed } => {
            let attrs: &'static [&'static str] = if completed {
                &["quiz_id", "submission_data", "manually_scored", "score"]
            } else {
                &["quiz_id", "manually_scored", "score", "submission_data"]
            };
            &attrs[usize::from(by_course)..]
        }
    }
}

/// The version YAML of the graded in-memory submission: [`graded_leading`]
/// and [`GRADED_TAIL`] first, then column order, its times
/// `ActiveSupport::TimeWithZone`s.
fn loaded_version_yaml(version: Yaml, mode: Completion, for_assignment: bool, finished_is_end_at: bool) -> String {
    let Yaml::Hash(mut entries) = version else { unreachable!("version_yaml builds a Hash") };
    // A direct turn-in grades the instance just returned by generate_submission.
    // Its attributes still follow the database column order.
    if matches!(mode, Completion::Web { generated: true }) {
        return version_in_order(entries, None);
    }
    let mut ordered = Vec::with_capacity(entries.len());
    for name in graded_leading(mode).iter().chain(GRADED_TAIL) {
        if *name == "submission_id" && !for_assignment {
            continue;
        }
        if let Some(i) = entries.iter().position(|(k, _)| matches!(k, Yaml::Str(s) if s == name)) {
            ordered.push(entries.remove(i));
        }
    }
    ordered.extend(entries);
    // finished_at_fallback can reuse the very same Time object as end_at.
    version_in_order(ordered, finished_is_end_at.then_some(("finished_at", "end_at")))
}

fn version_in_order(ordered: Vec<(Yaml, Yaml)>, shared: Option<(&str, &str)>) -> String {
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
    encode_version_sharing(ordered, shared)
}

/// A quiz submission version's YAML as Psych dumps the loaded record: its
/// top-level `TimeWithZone`s share one zone object (`&1`, then `*1`);
/// `quiz_data`'s own times keep theirs.
pub(super) fn encode_version(entries: Vec<(Yaml, Yaml)>) -> String {
    encode_version_sharing(entries, None)
}

/// [`encode_version`] where the attributes `shared` name hold one `Time`:
/// the first one's `utc` is anchored (`&2`), the second's an alias.
fn encode_version_sharing(entries: Vec<(Yaml, Yaml)>, shared: Option<(&str, &str)>) -> String {
    use canvas_core::yaml::RubyValue as R;
    // Psych assigns anchor numbers on the *second* visit. A repeated
    // published_at within quiz_data can precede the second top-level zone.
    let mut zones_seen = 0;
    let mut zone_id = 1;
    let mut published_id = 0;
    for (key, value) in &entries {
        if matches!(value, Yaml::Object { class, .. } if class == "ActiveSupport::TimeWithZone") {
            zones_seen += 1;
        }
        // a group's picked questions carry no published_at of their own
        if matches!(key, Yaml::Str(name) if name == "quiz_data")
            && let Yaml::Array(rows) = value
            && let stamped = rows.iter().filter_map(|q| q.get("published_at")).collect::<Vec<_>>()
            && stamped.len() > 1
            && matches!(stamped[0], Yaml::Object { .. })
            && stamped.iter().all(|p| *p == stamped[0])
        {
            if zones_seen < 2 {
                zone_id = 2;
                published_id = 1;
            } else {
                published_id = 2;
            }
        }
    }
    let mut zone_written = false;
    let utc_id = if published_id == 0 { 2 } else { 3 };
    let out = entries
        .into_iter()
        .map(|(k, v)| {
            let name = match &k {
                Yaml::Str(n) => n.as_str(),
                _ => "",
            };
            let utc_ref = match shared {
                Some((first, _)) if first == name => Some(true),
                Some((_, second)) if second == name => Some(false),
                _ => None,
            };
            let v = match v {
                Yaml::Object { class, ivars } if class == "ActiveSupport::TimeWithZone" => R::Object {
                    class,
                    ivars: ivars
                        .into_iter()
                        .map(|(ik, iv)| {
                            let iv = if matches!(&ik, Yaml::Str(s) if s == "zone") {
                                let z = if zone_written { R::Alias(zone_id) } else { R::Anchor(zone_id, Box::new(iv.into())) };
                                zone_written = true;
                                z
                            } else if matches!(&ik, Yaml::Str(s) if s == "utc") {
                                match utc_ref {
                                    Some(true) => R::Anchor(utc_id, Box::new(iv.into())),
                                    Some(false) => R::Alias(utc_id),
                                    None => iv.into(),
                                }
                            } else {
                                iv.into()
                            };
                            (ik.into(), iv)
                        })
                        .collect(),
                },
                Yaml::Array(questions) if name == "quiz_data" && published_id != 0 => {
                    let mut rows = questions.into_iter().map(R::from).collect::<Vec<_>>();
                    let mut anchored = false;
                    for row in rows.iter_mut() {
                        if let R::Hash(entries) | R::HashWithIndifferentAccess(entries) = row {
                            for (k, v) in entries {
                                if matches!(k, R::Str(s) | R::Symbol(s) if s == "published_at") {
                                    let first = !std::mem::replace(&mut anchored, true);
                                    *v = if first {
                                        R::Anchor(published_id, Box::new(std::mem::replace(v, R::Nil)))
                                    } else {
                                        R::Alias(published_id)
                                    };
                                }
                            }
                        }
                    }
                    R::Array(rows)
                }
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
    let gid = |id: i64| canvas_db::shards::global_id(default_shard, id);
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

pub(super) fn grade_fallback(e: GradeError) -> Fallback {
    match e {
        GradeError::Db(e) => Fallback::from(e),
        GradeError::NotFound => Fallback::NOT_FOUND,
        GradeError::NilMethod(method) => Fallback::nil_method(method),
        GradeError::Forbidden(msg) | GradeError::BadRequest(msg) => {
            Fallback::raised("Assignment::GradeError", msg)
        }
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
        let data = crate::api::json::escape_html_entities(&serde_json::to_string(&Value::Array(answers)).unwrap_or_default());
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

/// One QuizRegradeRun covers all affected submissions. The original quiz
/// version selects the regrade even if the teacher has published again.
pub async fn regrade_quiz(
    ctx: &crate::Ctx,
    course: &canvas_db::serializer_rows::Course,
    quiz: &QuizRow,
    version: i64,
) -> Result<(), Fallback> {
    use super::module_action::{self, Action};
    use super::regrade::{Attempt, Run};
    let pool = ctx.app.db.default_pool();
    let now = ctx.clock.now_naive();
    let Some((id, first)) = qdb::current_regrade_run(pool, quiz.id, version).await? else {
        return Ok(());
    };
    let host = crate::routes::modules::default_host(ctx).unwrap_or_default();
    let origin = format!("http://{host}");
    let tags = module_action::load_tags(pool, quiz.id, quiz.assignment_id).await?;
    let assignment = match quiz.assignment_id {
        Some(id) => qdb::assignment_is_online_quiz(pool, id).await?,
        None => false,
    };
    let run_id = qdb::start_regrade_run(pool, id, now).await?;
    let finish = Run::for_batch(pool, quiz, id, first, &origin).await?;
    for qs in qdb::list_completed_quiz_submissions_for_quiz(pool, quiz.id).await? {
        let decode =
            |s: &Option<String>| crate::api::raised::yaml(s.as_deref().unwrap_or("--- []"));
        let attempt = Attempt {
            answers: decode(&qs.submission_data)?,
            questions: decode(&qs.quiz_data)?,
            score: qs.score.unwrap_or_default(),
        };
        let run = Run::plan_version(pool, quiz, &qs, attempt, id, version, true).await?;
        let Some(current) = &run.current else {
            continue;
        };
        run.update_versions(pool, qs.id).await?;
        let kept = kept_score(pool, quiz, &qs, current.score).await?;
        let mut saved = qdb::save_regraded_attempt(
            pool,
            qs.id,
            &yaml::encode(&current.answers),
            &yaml::encode(&current.questions),
            current.score,
            kept,
            now,
        )
        .await?;
        let linked = assignment && qs.user_id.is_some();
        if linked {
            saved = save_assignment_grade(ctx, course, quiz, saved, false, now).await?;
        }
        let Yaml::Hash(mut attrs) = version_yaml(
            &qs,
            &saved,
            current.answers.clone(),
            current.questions.clone(),
            now,
        ) else {
            unreachable!()
        };
        let mut fields = Vec::with_capacity(attrs.len());
        for name in [
            "score",
            "score_before_regrade",
            "quiz_data",
            "workflow_state",
            "submission_id",
            "quiz_points_possible",
            "kept_score",
            "root_account_id",
        ] {
            if name == "submission_id" && !linked {
                continue;
            }
            if let Some(i) = attrs.iter().position(|(k, _)| k.as_str() == Some(name)) {
                fields.push(attrs.remove(i));
            }
        }
        fields.extend(attrs);
        let raw = version_in_order(fields, None);
        qdb::insert_quiz_submission_version(pool, qs.id, &raw, now).await?;
        if let Some(uid) = qs.user_id {
            for action in [Action::Scored, Action::Submitted] {
                module_action::run(
                    ctx,
                    &tags,
                    course.id,
                    quiz.assignment_id,
                    uid,
                    action,
                    Some(kept),
                    now,
                )
                .await?;
            }
        }
    }
    finish
        .finish(pool, run_id, course.root_account_id, now)
        .await
}
