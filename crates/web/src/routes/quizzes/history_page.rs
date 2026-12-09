//! Classic Quiz Submission Results partial & History page:
//! - `GET /courses/{course_id}/quizzes/{id}/history` (`Quizzes::QuizzesController#history`)
//! - Shared `render_quiz_submission_results_html` and `render_quiz_right_side_html`
//!   used by `quizzes#show` (completed submission results) and `quizzes#history`.
//!
//! Security: enforces `ctx.can("read")`, `quiz_submission_grants_right(..., "read")`,
//! muted-quiz guard, `results_visible?`, and `show_correct_answers?` matching Rails
//! so students NEVER see hidden results, hidden correct answers, or another student's history.

use std::collections::HashMap;
use std::fmt::Write as _;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::feature_flags::ContextRef;
use canvas_db::page_env_store as penv;
use canvas_db::quizzes_store::{self as qdb, QuizOverrideRow, QuizRow, QuizSubmissionRow};
use canvas_flags::{Env as FlagEnv, Target};
use chrono::NaiveDateTime;
use serde_json::{Map, Value};

use super::not_found::{Before, course_not_found, find_active_course, quiz_not_found, quiz_unauthorized};
use super::show_page::redirect_with_flash;
use super::common::{
    decode_yaml_json, eval_quiz_rights, load_submitted_attempts, parse_id,
    quiz_submission_grants_right, quiz_visible_to_user,
};
use super::show_page::{
    course_perms_from_shell, datetime_string_utc, duration_in_minutes, html_escape, is_utc_tz,
    link_to_take_quiz, masked_csrf_token, quiz_display_title, render_score,
    submission_needs_grading,
};
use crate::AppState;
use crate::api::Fallback;
use crate::page::env_helpers::account_inherited_bool;
use crate::page::{self, CourseShell, Crumb, Page, Req, Shell};

const HISTORY_RIGHTS: &[&'static str] = &[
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
    "view_quiz_answer_audits",
    "read_sis",
    "manage_sis",
];

fn text_needs_rewrite(s: Option<&str>) -> bool {
    let Some(t) = s else {
        return false;
    };
    t.contains("/files/")
        || t.contains("$CANVAS_")
        || t.contains("equation_image")
        || t.contains("<iframe")
        || t.contains("<script")
        || t.contains("math_equation_latex")
        || t.contains("instructure_file_link")
        || t.contains("media_comment")
}

fn val_str(v: Option<&Value>) -> &str {
    v.and_then(Value::as_str).unwrap_or("")
}

fn val_i64(v: Option<&Value>) -> Option<i64> {
    match v {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Some(Value::String(s)) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn val_f64(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// `QuizSubmission#attempts_left`
pub(super) fn attempts_left(quiz: &QuizRow, sub: &QuizSubmissionRow) -> i32 {
    let allowed = quiz.allowed_attempts.unwrap_or(1);
    if allowed < 0 {
        -1
    } else {
        (allowed - sub.attempt.unwrap_or(0) + sub.extra_attempts.unwrap_or(0)).max(0)
    }
}

/// `QuizSubmission#last_attempt_completed?`
fn last_attempt_completed(quiz: &QuizRow, sub: &QuizSubmissionRow) -> bool {
    let Some(allowed) = quiz.allowed_attempts else {
        return false;
    };
    sub.is_completed() && sub.attempt.unwrap_or(0) >= allowed
}

/// `QuizSubmission#results_visible?(user:)` (caller checks concluded-course restriction)
pub(super) fn results_visible_for_user(
    quiz: &QuizRow,
    sub: &QuizSubmissionRow,
    can_review_grades: bool,
) -> bool {
    if can_review_grades {
        return true;
    }
    if quiz.one_time_results && sub.has_seen_results.unwrap_or(false) {
        return false;
    }
    if quiz.hide_results.as_deref() == Some("always") {
        return false;
    }
    if quiz.hide_results.as_deref() == Some("until_after_last_attempt") {
        let Some(allowed) = quiz.allowed_attempts else {
            return true;
        };
        let att = sub.attempt.unwrap_or(0);
        return allowed < 1 || att > allowed || last_attempt_completed(quiz, sub);
    }
    true
}

/// `Quizzes::Quiz#show_correct_answers?(user, submission)`
pub(super) fn show_correct_answers_for_user(
    quiz: &QuizRow,
    sub: &QuizSubmissionRow,
    can_grade: bool,
    me: Option<i64>,
    now: NaiveDateTime,
) -> bool {
    if can_grade && sub.user_id.is_some() && sub.user_id != me {
        return true;
    }
    if !quiz.show_correct_answers {
        return false;
    }
    if quiz.show_correct_answers_last_attempt {
        return attempts_left(quiz, sub) == 0 && sub.is_completed();
    }
    if quiz.one_time_results {
        return true;
    }
    if let Some(hide_at) = quiz.hide_correct_answers_at {
        if now > hide_at {
            return false;
        }
    }
    if let Some(show_at) = quiz.show_correct_answers_at {
        return now > show_at;
    }
    true
}

fn render_result_protection(quiz: &QuizRow, sub: &QuizSubmissionRow) -> &'static str {
    if quiz.one_time_results && sub.has_seen_results.unwrap_or(false) {
        "Quiz results are protected for this quiz and can be viewed a single time immediately after submission."
    } else if quiz.hide_results.as_deref() == Some("until_after_last_attempt") {
        "Quiz results are protected for this quiz and are not visible to students until they have submitted their last attempt."
    } else {
        "Quiz results are protected for this quiz and are not visible to students."
    }
}

fn render_correct_answer_protection(
    quiz: &QuizRow,
    sub: &QuizSubmissionRow,
    now: NaiveDateTime,
) -> String {
    if quiz.show_correct_answers_last_attempt && !last_attempt_completed(quiz, sub) {
        return "Answers will be shown after your last attempt".to_string();
    }
    if !quiz.show_correct_answers {
        return "Correct answers are hidden.".to_string();
    }
    if let Some(hide_at) = quiz.hide_correct_answers_at {
        if hide_at < now {
            return "Correct answers are no longer available.".to_string();
        }
    }
    match (quiz.show_correct_answers_at, quiz.hide_correct_answers_at) {
        (Some(show_at), Some(hide_at)) => {
            if now > show_at {
                format!(
                    "Correct answers are available until {}.",
                    datetime_string_utc(hide_at, now)
                )
            } else {
                format!(
                    "Correct answers will be available {} - {}.",
                    datetime_string_utc(show_at, now),
                    datetime_string_utc(hide_at, now)
                )
            }
        }
        (Some(show_at), None) => format!(
            "Correct answers will be available on {}.",
            datetime_string_utc(show_at, now)
        ),
        (None, Some(hide_at)) => format!(
            "Correct answers are available until {}.",
            datetime_string_utc(hide_at, now)
        ),
        (None, None) => String::new(),
    }
}

fn submission_duration_seconds(sub: &QuizSubmissionRow) -> i64 {
    match (sub.started_at, sub.finished_at) {
        (Some(s), Some(f)) => (f - s).num_seconds().max(0),
        _ => 0,
    }
}

fn right_side_duration_seconds(sub: &QuizSubmissionRow) -> i64 {
    let Some(s) = sub.started_at else {
        return 0;
    };
    let end = sub.finished_at.or(sub.end_at).unwrap_or(s);
    (end - s).num_seconds().max(0)
}

fn render_number_f64(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 && v.abs() < 1e15 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{v}");
        s
    }
}

fn score_out_of_html(
    score: Option<f64>,
    points_possible: Option<f64>,
    cls: Option<&str>,
    id: Option<&str>,
    style: Option<&str>,
) -> String {
    let s_str = render_score(score);
    let p_str = render_score(points_possible);
    if cls.is_some() || id.is_some() || style.is_some() {
        let mut attrs = String::new();
        if let Some(c) = cls {
            let _ = write!(attrs, r#" class="{c}""#);
        }
        if let Some(i) = id {
            let _ = write!(attrs, r#" id="{i}""#);
        }
        if let Some(st) = style {
            let _ = write!(attrs, r#" style="{st}""#);
        }
        format!("<span{attrs}>{s_str}</span> out of {p_str}")
    } else {
        format!("{s_str} out of {p_str}")
    }
}

pub(super) fn answer_title_attr(
    answer_text: &str,
    selected: bool,
    correct: bool,
    show_correct: bool,
) -> String {
    let mut titles = Vec::new();
    if selected || correct || show_correct {
        titles.push(format!("{answer_text}."));
    }
    if selected {
        titles.push("You selected this answer.".to_string());
    }
    if correct && show_correct {
        titles.push("This was the correct answer.".to_string());
    }
    if titles.is_empty() {
        String::new()
    } else {
        let joined: Vec<String> = titles.iter().map(|t| html_escape(t)).collect();
        format!(r#" title="{}""#, joined.join(" "))
    }
}

fn render_question_comments(
    ua: Option<&Map<String, Value>>,
    q: &Value,
) -> Result<String, Fallback> {
    let Some(ua) = ua else {
        return Ok(String::new());
    };
    let is_correct = ua.get("correct") == Some(&Value::Bool(true));
    let is_incorrect = ua.get("correct") == Some(&Value::Bool(false));

    let extract = |field: &str, html_field: &str| -> Result<Option<String>, Fallback> {
        if let Some(h) = q.get(html_field).and_then(Value::as_str) {
            if !h.is_empty() {
                return Err(Fallback("quiz results comment html sanitize"));
            }
        }
        let plain = q.get(field).and_then(Value::as_str).unwrap_or("");
        if plain.is_empty() {
            Ok(None)
        } else {
            Ok(Some(html_escape(plain)))
        }
    };

    let mut parts = Vec::new();
    if is_correct {
        if let Some(t) = extract("correct_comments", "correct_comments_html")? {
            parts.push(format!(r#"<p class="correct_comments">{t}</p>"#));
        }
    }
    if is_incorrect {
        if let Some(t) = extract("incorrect_comments", "incorrect_comments_html")? {
            parts.push(format!(r#"<p class="incorrect_comments">{t}</p>"#));
        }
    }
    if let Some(t) = extract("neutral_comments", "neutral_comments_html")? {
        parts.push(format!(r#"<p class="neutral_comments">{t}</p>"#));
    }
    if parts.is_empty() {
        Ok(String::new())
    } else {
        Ok(format!(r#"<div class="quiz_comment">{}</div>"#, parts.join("")))
    }
}

fn render_answer_comment_html(a: &Value, show_comment: bool) -> Result<String, Fallback> {
    if !show_comment {
        return Ok(String::new());
    }
    let ch = val_str(a.get("comments_html"));
    if !ch.is_empty() {
        return Err(Fallback("quiz results answer comments_html sanitize"));
    }
    let c = val_str(a.get("comments"));
    let empty_cls = if c.is_empty() { " empty" } else { "" };
    Ok(format!(
        r#"<div class="quiz_comment{empty_cls}"><div class="answer_comment">{}</div><div class="answer_comment_html"></div></div>"#,
        html_escape(c)
    ))
}

fn point_value_for_input(quiz: &QuizRow, ua: &Map<String, Value>, q: &Value) -> Option<f64> {
    if ua.get("correct").and_then(Value::as_str) != Some("undefined") {
        return val_f64(ua.get("points"));
    }
    if matches!(
        quiz.quiz_type.as_deref(),
        Some("assignment" | "practice_quiz")
    ) {
        None
    } else {
        Some(val_f64(q.get("points_possible")).unwrap_or(0.0))
    }
}

/// Renders `_quiz_submission_results.html.erb` / `_quiz_submission.html.erb`.
/// Returns `Err(Fallback(...))` for question types or regrade/attachment/HTML constructs
/// that require Rails helpers.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_quiz_submission_results_html(
    base_url: &str,
    course_id: i64,
    quiz: &QuizRow,
    sub: &QuizSubmissionRow,
    current_quiz_version: i64,
    version_number: i32,
    is_posted: bool,
    results_visible: bool,
    show_correct_answers: bool,
    can_grade: bool,
    can_update: bool,
    editable: bool,
    headers: bool,
    sub_user_name: &str,
    attachments: &[(i64, String)],
    grade_by_question: bool,
    now: NaiveDateTime,
    preview_points: Option<f64>,
) -> Result<String, Fallback> {
    // `params[:preview] ? @submission.points_possible_at_submission_time : @quiz.points_possible`
    let shown_points = preview_points.or(quiz.points_possible);
    if !is_posted && !sub.was_preview.unwrap_or(false) {
        return Ok(r#"<div class="muted-notice">
  <h3>Your quiz has been muted</h3>
  <p>Your quiz score is unavailable because your instructor has not finished
     grading it. When your instructor finishes grading this quiz, your score
     will be available on this page.</p>
 </div>"#
            .to_string());
    }


    let mut out = String::new();
    let headless_cls = if !headers { "headless" } else { "" };
    let _ = write!(out, r#"<div class="quiz-submission {headless_cls}">"#);

    if !results_visible {
        let _ = write!(
            out,
            "<h4>{}</h4>",
            html_escape(render_result_protection(quiz, sub))
        );
    }

    if !show_correct_answers {
        let msg = render_correct_answer_protection(quiz, sub, now);
        let _ = write!(
            out,
            r#"<div class="alert"><i class="icon-warning" aria-label="Warning"></i><span>{}</span></div>"#,
            html_escape(&msg)
        );
    }

    let hidden_ungraded = if !quiz.is_graded() {
        "display: none;"
    } else {
        ""
    };
    let score_label = if quiz.allowed_attempts != Some(1) {
        "Score for this attempt:"
    } else if quiz.is_survey() {
        "Score for this survey:"
    } else {
        "Score for this quiz:"
    };
    let history_url = match sub.user_id {
        Some(uid) => format!(
            "{base_url}/courses/{course_id}/quizzes/{}/history?user_id={uid}&version={version_number}",
            quiz.id
        ),
        None => format!(
            "{base_url}/courses/{course_id}/quizzes/{}/history?version={version_number}",
            quiz.id
        ),
    };

    if !results_visible {
        let _ = write!(
            out,
            r#"<div class="quiz_score" style="{hidden_ungraded}">{score_label} {}"#,
            score_out_of_html(sub.score, shown_points, Some("score_value"), None, None)
        );
        if sub.workflow_state == "pending_review" {
            out.push_str(" *");
            if !quiz.is_survey() {
                out.push_str("<div class='question-not-graded-text'>");
                if can_grade {
                    let _ = write!(
                        out,
                        r#"<a href="{history_url}">Some questions not yet graded</a>"#
                    );
                } else {
                    out.push_str("Some questions not yet graded");
                }
                out.push_str("</div>");
            }
        }
        out.push_str("</div></div>");
        return Ok(out);
    }

    // Decode `quiz_data` and graded `submission_data`
    let qdata_val = decode_yaml_json(sub.quiz_data.as_deref())?;
    let questions = qdata_val
        .as_ref()
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let sdata_val = decode_yaml_json(sub.submission_data.as_deref())?;
    let Some(sdata_arr) = sdata_val.as_ref().and_then(Value::as_array) else {
        return Err(Fallback("quiz results ungraded submission_data"));
    };

    let mut ans_by_qid: HashMap<i64, &Map<String, Value>> = HashMap::new();
    for item in sdata_arr {
        if let Some(m) = item.as_object() {
            if let Some(qid) = val_i64(m.get("question_id")) {
                if m.get("more_comments_html")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
                {
                    return Err(Fallback("quiz results more_comments_html sanitize"));
                }
                ans_by_qid.insert(qid, m);
            }
        }
    }

    // Validate all questions are supported before emitting HTML
    for q in &questions {
        let qtype = val_str(q.get("question_type"));
        if !matches!(
            qtype,
            "multiple_choice_question"
                | "true_false_question"
                | "multiple_answers_question"
                | "short_answer_question"
                | "essay_question"
                | "numerical_question"
                | "text_only_question"
                | "fill_in_multiple_blanks_question"
                | "file_upload_question"
        ) {
            return Err(Fallback("quiz results complex question type"));
        }
        if text_needs_rewrite(q.get("question_text").and_then(Value::as_str)) {
            return Err(Fallback("quiz results question_text user_content"));
        }
        let qid = val_i64(q.get("id")).unwrap_or(0);
        if qtype == "essay_question" {
            if let Some(ua) = ans_by_qid.get(&qid) {
                if text_needs_rewrite(ua.get("text").and_then(Value::as_str)) {
                    return Err(Fallback("quiz results essay text user_content"));
                }
            }
        }
        if let Some(arr) = q.get("answers").and_then(Value::as_array) {
            for a in arr {
                if text_needs_rewrite(a.get("html").and_then(Value::as_str))
                    || a.get("comments_html")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.is_empty())
                {
                    return Err(Fallback("quiz results answer html user_content"));
                }
            }
        }
    }

    // Pending review alert for teachers
    if sub.workflow_state == "pending_review" && editable {
        if let Some(sub_qver) = sub.quiz_version {
            if i64::from(sub_qver) != current_quiz_version {
                return Err(Fallback("quiz results changed_significantly_since check"));
            }
        }
        let mut need_review: Vec<(i64, String)> = Vec::new();
        for q in &questions {
            let qid = val_i64(q.get("id")).unwrap_or(0);
            let qtype = val_str(q.get("question_type"));
            if qtype != "text_only_question" {
                if let Some(ua) = ans_by_qid.get(&qid) {
                    if ua.get("correct").and_then(Value::as_str) == Some("undefined") {
                        let name = val_str(q.get("name").or_else(|| q.get("question_name")));
                        need_review.push((qid, name.to_string()));
                    }
                }
            }
        }
        if !need_review.is_empty() {
            out.push_str(r#"<div class="alert"><i class="icon-warning"></i><h2 class="alert-header">The following questions need review:</h2><ul id="questions_needing_review" style="margin-top: 0;">"#);
            for (qid, name) in need_review {
                let _ = write!(
                    out,
                    r##"<li><a href="#question_{qid}">{}</a></li>"##,
                    html_escape(&name)
                );
            }
            out.push_str("</ul></div>");
        }
    }

    // Top score summary
    let _ = write!(
        out,
        r#"<div class="quiz_score" style="{hidden_ungraded}">{score_label} {}{}</div>"#,
        score_out_of_html(sub.score, shown_points, Some("score_value"), None, None),
        if sub.workflow_state == "pending_review" {
            " *"
        } else {
            ""
        }
    );
    if sub.workflow_state == "pending_review" {
        out.push_str("<div class='question-not-graded-text'>* ");
        if can_grade && !quiz.is_survey() {
            let _ = write!(
                out,
                r#"<a href="{history_url}">Some questions not yet graded</a>"#
            );
        } else if !quiz.is_survey() {
            out.push_str("Some questions not yet graded");
        }
        out.push_str("</div>");
    }
    if let Some(fin) = sub.finished_at {
        let _ = write!(out, "<div>Submitted {}</div>", datetime_string_utc(fin, now));
    }
    let _ = write!(
        out,
        r#"<div class="quiz_duration" style="{hidden_ungraded}">This attempt took {}.</div>"#,
        duration_in_minutes(submission_duration_seconds(sub))
    );

    let survey_cls = if quiz.is_survey() { "survey_results" } else { "" };
    let corr_cls = if show_correct_answers {
        "show_correct_answers"
    } else {
        "suppress_correct_answers"
    };
    let _ = write!(
        out,
        r#"<div id="questions" class="assessment_results {survey_cls} {corr_cls}">"#
    );

    let display_answer_show_corr = show_correct_answers && !(quiz.is_survey() && !can_update);

    for q in &questions {
        let qid = val_i64(q.get("id")).unwrap_or(0);
        let qtype = val_str(q.get("question_type"));
        let qname = val_str(q.get("question_name").or_else(|| q.get("name")));
        let qtext = val_str(q.get("question_text"));
        let pts_poss = val_f64(q.get("points_possible")).unwrap_or(0.0);
        let ua = ans_by_qid.get(&qid).copied();

        let is_correct = ua.is_some_and(|u| u.get("correct") == Some(&Value::Bool(true)));
        let is_incorrect = ua.is_some_and(|u| u.get("correct") == Some(&Value::Bool(false)));
        let is_partial =
            ua.is_some_and(|u| u.get("correct").and_then(Value::as_str) == Some("partial"));
        let is_undefined =
            ua.is_some_and(|u| u.get("correct").and_then(Value::as_str) == Some("undefined"));
        let ua_text = ua
            .and_then(|u| u.get("text"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let ua_aid = ua.and_then(|u| val_i64(u.get("answer_id")));
        let ua_pts = ua.and_then(|u| val_f64(u.get("points")));
        // `hash_get(user_answer, :score_before_regrade)` (truthy: not nil or false)
        let score_before_regrade = ua.and_then(|u| val_f64(u.get("score_before_regrade")));

        let unanswered = match qtype {
            "multiple_choice_question"
            | "true_false_question"
            | "short_answer_question"
            | "numerical_question" => is_incorrect && ua_text.trim().is_empty(),
            "essay_question" => ua_text.trim().is_empty(),
            "multiple_answers_question" => {
                is_incorrect
                    && ua.is_none_or(|u| {
                        !u.iter().any(|(k, v)| {
                            k.starts_with("answer_") && v.as_str().unwrap_or("0") != "0"
                        })
                    })
            }
            _ => false,
        };

        let mut q_classes = vec!["display_question", "question", qtype];
        if is_correct && show_correct_answers {
            q_classes.push("correct");
        }
        if is_incorrect {
            q_classes.push("incorrect");
        }
        if unanswered {
            q_classes.push("unanswered");
        }
        if is_partial {
            q_classes.push("partial_credit");
        }
        let is_text_only = qtype == "text_only_question";
        let hide_header = if is_text_only {
            r#" style="display: none;""#
        } else {
            ""
        };

        let _ = write!(
            out,
            r#"<div role="region" aria-label="Question" class="quiz_sortable question_holder">
  <div style="display: block; height: 1px; overflow: hidden;">&nbsp;</div>
  <a name="question_{qid}"></a>
  <div class="{}" id="question_{qid}">
    <div class="header"{hide_header}>
      <span class="name question_name" role="heading" aria-level="2">{}</span>
      <span class="question_points_holder"{hide_header}>"#,
            q_classes.join(" "),
            html_escape(qname),
        );

        if let Some(ua_map) = ua {
            let _ = write!(out, r#"<div class="user_points"{hide_header}>"#);
            if editable {
                let pt_val = point_value_for_input(quiz, ua_map, q)
                    .filter(|v| !v.is_nan())
                    .map(|v| render_score(Some(v)))
                    .unwrap_or_default();
                let _ = write!(
                    out,
                    r#"<input class="question_input_hidden" type="hidden" name="question_score_{qid}" value="{pt_val}" />
<label class="screenreader-only" for="question_score_{qid}_visible">Question Score</label>
<input class="question_input" placeholder="--" data-question-id="{qid}" name="question_score_{qid}_visible" id="question_score_{qid}_visible" value="{pt_val}" autocomplete="off" />"#
                );
            } else if is_undefined {
                out.push_str("Not yet graded");
            } else if let Some(before) = score_before_regrade {
                let _ = write!(out, "Original Score: {}", render_score(Some(before)));
            } else {
                out.push_str(&render_score(ua_pts));
            }
            let shown_pp = render_score(Some(if is_text_only { 0.0 } else { pts_poss }));
            let _ = write!(out, r#" <span class="points question_points"> / {shown_pp}</span> pts"#);
            if score_before_regrade.is_some() {
                let _ = write!(
                    out,
                    r#" <span class=user-regrade-points>Regraded Score: {} <span class="points question_points"> / {shown_pp}</span> pts</span>"#,
                    render_score(ua_pts)
                );
            }
            out.push_str("</div>");
        } else {
            let _ = write!(
                out,
                r#"<span class="points question_points">{}</span> pts"#,
                render_score(Some(pts_poss))
            );
        }

        let _ = write!(
            out,
            r#"</span></div>
    <div class="text">
      <div id="question_{qid}_question_text" class="question_text user_content">{}{}</div>
      <div class="answers">"#,
            if ua.and_then(|u| u.get("regrade_option")).is_some_and(|v| !matches!(v, Value::Null | Value::Bool(false))) {
                "<p class=\"ui-widget\">\n<div class=\"ui-state-warning ui-corner-all pad-box-micro text-center\">\n<i class=\"icon-warning\" aria-label=\"Warning\"></i>\n<strong>\nThis question has been regraded.\n</strong>\n</div>\n</p>\n"
            } else {
                ""
            },
            if qtype == "fill_in_multiple_blanks_question" {
                fill_in_blanks_text(qtext, q, ua)?
            } else {
                qtext.to_string()
            }
        );

        let answers = q
            .get("answers")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        match qtype {
            "essay_question" => {
                out.push_str("<div>Your Answer:<div class=\"user_content quiz_response_text\">");
                out.push_str(ua_text);
                out.push_str("</div></div>");
            }
            "file_upload_question" => {
                // `_single_answer` for an entry of type `file`, not editable
                let att = ua
                    .and_then(|u| u.get("attachment_ids"))
                    .and_then(|v| match v {
                        Value::Array(a) => a.first().cloned(),
                        other => Some(other.clone()),
                    })
                    .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())))
                    .and_then(|id| attachments.iter().find(|a| a.0 == id));
                out.push_str("<div><div class='answer selected_answer no_answer'><div class=\"form-control file-upload-question-holder\">");
                if let Some((id, name)) = att {
                    let _ = write!(
                        out,
                        r#"<a class="icon-download" href="{base_url}/files/{id}/download">{}</a>"#,
                        html_escape(name)
                    );
                }
                out.push_str(r#"<input type="hidden" id="fileupload_in_progress" value="false"/></div></div></div><div class="answers_wrapper"></div>"#);
            }
            "fill_in_multiple_blanks_question" => {
                // The `multiple_sets` branch: one answer group per blank
                let original = val_str(q.get("original_question_text"));
                let source = if original.is_empty() { qtext } else { original };
                let mut vars: Vec<String> = Vec::new();
                let mut rest = source;
                while let Some(i) = rest.find('[') {
                    let tail = &rest[i + 1..];
                    let Some(j) = tail.find(']') else { break };
                    let name = &tail[..j];
                    if !name.is_empty()
                        && name.chars().all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c))
                        && answers.iter().any(|a| val_str(a.get("blank_id")) == name)
                    {
                        vars.push(name.to_string());
                    }
                    rest = &tail[j + 1..];
                }
                if let Some(u) = ua {
                    for (idx, var) in vars.iter().enumerate() {
                        let group: Vec<&Value> =
                            answers.iter().filter(|a| val_str(a.get("blank_id")) == var).collect();
                        let text = u
                            .get(&format!("answer_for_{var}"))
                            .and_then(Value::as_str)
                            .filter(|t| !t.trim().is_empty());
                        let aid = u
                            .get(&format!("answer_id_for_{var}"))
                            .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
                        let matched = group.iter().find(|a| {
                            text.is_some_and(|t| val_str(a.get("text")) == t)
                                || (aid.is_some() && val_i64(a.get("id")) == aid)
                        });
                        let mut ac = vec!["answer", "selected_answer"];
                        if show_correct_answers {
                            ac.push(if matched.is_some_and(|m| val_f64(m.get("weight")) == Some(100.0)) {
                                "correct_answer"
                            } else {
                                "wrong_answer"
                            });
                        }
                        if text.is_none() {
                            ac.push("no_answer");
                        }
                        let shown = matched
                            .map(|m| val_str(m.get("text")).to_string())
                            .or(text.map(str::to_string))
                            .unwrap_or_else(|| "(You left this blank)".to_string());
                        let _ = write!(
                            out,
                            r#"<div class="answer_group"><b class="answer-group-heading">Answer {}:</b><div class='{}'>{}"#,
                            idx + 1,
                            ac.join(" "),
                            html_escape(&shown)
                        );
                        if let Some(m) = matched {
                            // `comment_get`: `comments_html` when the key is there, even empty
                            let comment = match m.get("comments_html") {
                                Some(h) if !h.is_null() => crate::user_content::sanitize(val_str(Some(h)))?,
                                _ => html_escape(val_str(m.get("comments"))),
                            };
                            if !comment.trim().is_empty() {
                                let _ = write!(
                                    out,
                                    r#"<div class="hide_right_arrow {}"><div class="quiz_comment">{comment}</div></div><div class="clear"></div>"#,
                                    if show_correct_answers { "correct_answer" } else { "" }
                                );
                            }
                        }
                        out.push_str("</div>");
                        if display_answer_show_corr {
                            for a in &group {
                                let a_id = val_i64(a.get("id")).unwrap_or(0);
                                let atext = val_str(a.get("text"));
                                let selected = matched.is_some_and(|m| val_i64(m.get("id")) == Some(a_id));
                                let correct = val_f64(a.get("weight")) == Some(100.0) || selected;
                                let skip = selected && correct || atext.trim().is_empty();
                                let mut cls = vec!["answer".to_string(), format!("answer_for_{var}")];
                                if skip {
                                    cls.push("skipped".into());
                                }
                                if selected {
                                    cls.push("selected_answer".into());
                                }
                                if val_f64(a.get("weight")) == Some(100.0) {
                                    cls.push("correct_answer".into());
                                }
                                let title = answer_title_attr(atext, selected, val_f64(a.get("weight")) == Some(100.0), true);
                                let _ = write!(
                                    out,
                                    r#"<div class="{}" id="answer_{a_id}"{title}><span class='hidden id'>{a_id}</span><div class="select_answer answer_type"><div class="answer_text">{}</div></div><div class="clear"></div></div>"#,
                                    cls.join(" "),
                                    html_escape(atext)
                                );
                            }
                        }
                        out.push_str("</div>");
                    }
                }
            }
            "short_answer_question" => {
                let mut ac = vec!["answer", "selected_answer"];
                if show_correct_answers {
                    ac.push(if is_correct {
                        "correct_answer"
                    } else {
                        "wrong_answer"
                    });
                }
                if ua_text.trim().is_empty() {
                    ac.push("no_answer");
                }
                let _ = write!(
                    out,
                    r#"<div><div class="{}"><div class="form-control text-box-question-holder"><input type="text" name="question_{qid}" value="{}" class="question_input" autocomplete='off' readonly="readonly" aria-label="Fill in the blank answer" /></div></div></div>"#,
                    ac.join(" "),
                    html_escape(ua_text)
                );
                if display_answer_show_corr {
                    out.push_str(r#"<div class="answers_wrapper">"#);
                    for a in answers {
                        let aid = val_i64(a.get("id")).unwrap_or(0);
                        let atext = val_str(a.get("text"));
                        let title = answer_title_attr(atext, false, true, true);
                        let _ = write!(
                            out,
                            r#"<div class="answer correct_answer" id="answer_{aid}"{title}><span class='hidden id'>{aid}</span><div class="answer_type short_answer"><input name="answer_text" type="text" style="width: 200px; margin-bottom: 5px; color: #000;" disabled="true" value="{}" /></div><div class="clear"></div></div>"#,
                            html_escape(atext)
                        );
                    }
                    out.push_str("</div>");
                }
            }
            "numerical_question" => {
                let mut ac = vec!["answer", "selected_answer"];
                if show_correct_answers {
                    ac.push(if is_correct {
                        "correct_answer"
                    } else {
                        "wrong_answer"
                    });
                }
                if ua_text.trim().is_empty() {
                    ac.push("no_answer");
                }
                let has_precision = answers
                    .iter()
                    .any(|a| val_str(a.get("numerical_answer_type")) == "precision_answer");
                let input_cls = if has_precision {
                    "precision_question_input"
                } else {
                    "numerical_question_input"
                };
                let _ = write!(
                    out,
                    r#"<div><div class="{}"><div class="form-control numerical-question-holder"><input type="text" name="question_{qid}" value="{}" class="form-control__input question_input {input_cls}" autocomplete='off' readonly="readonly" aria-label="Numerical answer" /></div></div></div>"#,
                    ac.join(" "),
                    html_escape(ua_text)
                );
                if display_answer_show_corr {
                    out.push_str(r#"<div class="answers_wrapper">"#);
                    for a in answers {
                        let aid = val_i64(a.get("id")).unwrap_or(0);
                        let ntype = val_str(a.get("numerical_answer_type"));
                        let title = answer_title_attr(val_str(a.get("text")), false, true, true);
                        let _ = write!(
                            out,
                            r#"<div class="answer correct_answer" id="answer_{aid}"{title}><span class='hidden id'>{aid}</span>"#
                        );
                        match ntype {
                            "exact_answer" => {
                                let exact = render_number_f64(val_f64(a.get("exact")).unwrap_or(0.0));
                                let margin =
                                    render_number_f64(val_f64(a.get("margin")).unwrap_or(0.0));
                                let _ = write!(
                                    out,
                                    r#"<div class="numerical_exact_answer answer_type"><span class="answer_exact">{exact}</span> (with margin: <span class="answer_error_margin">{margin}</span>)</div>"#
                                );
                            }
                            "precision_answer" => {
                                let approx =
                                    render_score(Some(val_f64(a.get("approximate")).unwrap_or(0.0)));
                                let prec = val_i64(a.get("precision")).unwrap_or(10);
                                let _ = write!(
                                    out,
                                    r#"<div class="numerical_precision_answer answer_type"><span class="answer_approximate">{approx}</span> (with precision: <span class="answer_precision">{prec}</span>)</div>"#
                                );
                            }
                            _ => {
                                let start = render_number_f64(val_f64(a.get("start")).unwrap_or(0.0));
                                let end = render_number_f64(val_f64(a.get("end")).unwrap_or(0.0));
                                let _ = write!(
                                    out,
                                    r#"<div class="numerical_range_answer answer_type">Between <span class="answer_range_start">{start}</span> and <span class="answer_range_end">{end}</span></div>"#
                                );
                            }
                        }
                        out.push_str(r#"<div class="clear"></div></div>"#);
                    }
                    out.push_str("</div>");
                }
            }
            "multiple_choice_question" | "true_false_question" | "multiple_answers_question" => {
                let input_type = if qtype == "multiple_answers_question" {
                    "checkbox"
                } else {
                    "radio"
                };
                out.push_str(r#"<div class="answers_wrapper">"#);
                for a in answers {
                    let aid = val_i64(a.get("id")).unwrap_or(0);
                    let atext = val_str(a.get("text"));
                    let ahtml = val_str(a.get("html"));
                    let is_selected = if qtype == "multiple_answers_question" {
                        ua.and_then(|u| u.get(&format!("answer_{aid}")))
                            .and_then(Value::as_str)
                            == Some("1")
                    } else {
                        ua_aid == Some(aid)
                    };
                    let weight_100 = val_f64(a.get("weight")).is_some_and(|w| (w - 100.0).abs() < 1e-9);
                    let corr_ans = weight_100 && (display_answer_show_corr || is_selected);
                    let wrong_ans = is_selected && !corr_ans;

                    let mut cls = vec!["answer"];
                    if wrong_ans && display_answer_show_corr {
                        cls.push("wrong_answer");
                    }
                    if is_selected {
                        cls.push("selected_answer");
                    }
                    if display_answer_show_corr {
                        if corr_ans {
                            cls.push("correct_answer");
                        }
                    } else {
                        cls.push("unspecified_answer");
                    }
                    let checked = if is_selected { " checked" } else { "" };
                    let hide_text = if !ahtml.is_empty() {
                        r#" style="display: none;""#
                    } else {
                        ""
                    };
                    let title =
                        answer_title_attr(atext, is_selected, corr_ans, display_answer_show_corr);
                    let comment_html = render_answer_comment_html(a, is_selected)?;
                    let _ = write!(
                        out,
                        r#"<div class="{}" id="answer_{aid}"{title}>
  <span class='hidden id'>{aid}</span>
  <div class="select_answer answer_type">
    <input id="answer-{aid}" name="question-{qid}" type="{input_type}"{checked} class="question_input" aria-disabled="true" disabled />&nbsp;
    <label for="answer-{aid}">
      <div class="answer_text"{hide_text}>{}</div>
      <div class="answer_html">{ahtml}</div>
    </label>
  </div>{comment_html}<div class="clear"></div>
</div>"#,
                        cls.join(" "),
                        html_escape(atext),
                    );
                }
                out.push_str("</div>");
            }
            "text_only_question" => {}
            _ => {}
        }

        out.push_str("</div></div>");

        // Question-level comments (`question_comment`)
        out.push_str(&render_question_comments(ua, q)?);

        // Additional comments textarea for teachers or existing comments
        let more_comments = ua
            .and_then(|u| u.get("more_comments"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if !more_comments.is_empty() || (editable && !is_text_only) {
            out.push_str(r#"<div class="quiz_comment">"#);
            if editable {
                let _ = write!(
                    out,
                    r#"<label for="question_comment_{qid}"><span style="font-size: 0.8em;">Additional Comments:</span></label>
<textarea id="question_comment_{qid}" name="question_comment_{qid}" style="display: block; width: auto; margin-left: 5px; margin-right: 5px; height: 50px;">{}</textarea>"#,
                    html_escape(more_comments)
                );
            } else {
                out.push_str(&html_escape(more_comments));
            }
            out.push_str("</div>");
        }

        out.push_str(r#"<div class="clear"></div></div></div>"#);
    }

    out.push_str("</div>"); // #questions

    // Bottom update_scores or final quiz_score block
    if !headers && editable && grade_by_question {
        out.push_str(r#"<div id="speed_update_scores_container">"#);
    } else {
        out.push_str(r#"<div id="update_scores">"#);
    }
    if editable {
        let fudge = sub.fudge_points.unwrap_or(0.0);
        let fudge_display = if fudge == 0.0 {
            String::new()
        } else {
            render_score(Some(fudge))
        };
        let fudge_text = match (sub.quiz_points_possible, quiz.points_possible) {
            (Some(sqp), Some(qp)) if (sqp - qp).abs() > 1e-9 => {
                let kind = if quiz.is_survey() { "survey" } else { "quiz" };
                format!(
                    "Since {} took this {kind}, the number of points possible\nhas changed by {}. You can adjust for this\nchange and manually add positive or negative points using\nthis box.\n",
                    sub_user_name,
                    render_score(Some(qp - sqp))
                )
            }
            _ => "You can manually adjust the score by adding positive or negative points to this box.".to_string(),
        };
        let _ = write!(
            out,
            r#"<div class="update_scores_fudge">
  <label for="fudge_points_entry">Fudge Points:</label>
  <input id="fudge_points_input" type="hidden" name="fudge_points" value="{fudge}">
  <input id="fudge_points_entry" type="text" value="{fudge_display}" placeholder="--" autocomplete="off" />
  {}
</div>
<div class="update_scores">
  <div class="button-container">
    <button type="submit" class="btn btn-primary update-scores">Update Scores</button>
  </div>
</div>
<div class="update_scores_final_score">
  <b>Final Score:</b> {}
</div>"#,
            if grade_by_question {
                format!(
                    r#"<span class="non-screenreader" aria-hidden=true><i class="icon-question" data-tooltip='{{"tooltipClass":"popover", "position":"bottom", "tooltipClass":"center bottom vertical"}}' title="{0}"></i></span><span class="screenreader-only">{0}</span>"#,
                    html_escape(&fudge_text)
                )
            } else {
                format!("<div><small>{}</small></div>", html_escape(&fudge_text))
            },
            score_out_of_html(
                Some(sub.score.unwrap_or(0.0)),
                Some(quiz.points_possible.unwrap_or(0.0)),
                None,
                Some("after_fudge_points_total"),
                Some("font-size: 1.5em; padding-left: 5px")
            )
        );
    } else {
        let label = if quiz.is_survey() {
            "Survey Score:"
        } else {
            "Quiz Score:"
        };
        let _ = write!(
            out,
            r#"<div class="quiz_score" style="text-align: right; font-size: 1.2em; {hidden_ungraded}">{label} {}"#,
            score_out_of_html(sub.score, shown_points, Some("score_value"), None, None)
        );
        if let Some(fudge) = sub.fudge_points {
            if fudge != 0.0 {
                let kind = if quiz.is_survey() { "survey" } else { "quiz" };
                let sign = if fudge > 0.0 { "+" } else { "" };
                let _ = write!(
                    out,
                    "<div><small>This {kind} score has been manually adjusted by {sign}{fudge} points.</small></div>"
                );
            }
        }
        if sub.workflow_state == "pending_review" {
            out.push_str("<div class='question-not-graded-text'>* ");
            if can_grade {
                let _ = write!(
                    out,
                    r#"<a href="{history_url}">Some questions not yet graded</a>"#
                );
            } else {
                out.push_str("Some questions not yet graded");
            }
            out.push_str("</div>");
        }
        out.push_str("</div>");
    }
    out.push_str("</div></div>"); // #update_scores, .quiz-submission
    Ok(out)
}

// ============================================================================
// GET /courses/{course_id}/quizzes/{id}/history (`Quizzes::QuizzesController#history`)
// ============================================================================

pub async fn quizzes_history_page(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| {
        quizzes_history_page_inner(req, course, id, headers)
    })
    .await
}

fn parse_grade_by_question_pref(raw_prefs: Option<&str>) -> Option<bool> {
    let val = decode_yaml_json(raw_prefs).ok().flatten()?;
    let v = val.get("enable_speedgrader_grade_by_question")?;
    match v {
        Value::Bool(b) => Some(*b),
        Value::String(s) => Some(matches!(s.as_str(), "1" | "true" | "t")),
        Value::Null => None,
        _ => Some(true),
    }
}

async fn quizzes_history_page_inner(
    req: Req,
    raw_course: String,
    raw_quiz: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    crate::api::format::segment(&raw_quiz)?;
    let Some(course_id) = find_active_course(&req, &raw_course, "quizzes#history non-numeric course_id").await? else {
        return Box::pin(course_not_found(&req, &headers, Before::Plain)).await;
    };
    let quiz_id = crate::api::find::find_id(&raw_quiz)?;

    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, HISTORY_RIGHTS).await?;

    let pool = req.ctx.app.db.default_pool();
    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let course_row = canvas_db::serializer_rows::courses(pool, &[course_id])
        .await?
        .into_iter()
        .next()
        .ok_or(Fallback::NOT_FOUND)?;

    let quiz = match quiz_id {
        Some(id) => qdb::find_course_quiz(pool, course_id, id).await?,
        None => None,
    };
    let Some(quiz) = quiz else {
        return Box::pin(quiz_not_found(&req, &shell, course_id, &headers, Before::Plain)).await;
    };
    // `authorized_action(@context, @current_user, :read)`, after `require_quiz`
    if !ctx.can("read") {
        let public = course_env.is_public.unwrap_or(false).then(|| course_env.name.clone().unwrap_or_default());
        return quiz_unauthorized(&req, &shell, ctx, &headers, public, Map::new()).await;
    }
    let quizzes_url = format!("{}/courses/{course_id}/quizzes", shell.base_url);
    let quiz_url = format!("{quizzes_url}/{}", quiz.id);

    let now = req.ctx.clock.now_naive();
    let me = shell.user.id;
    let cp =
        course_perms_from_shell(pool, &ctx, course_id, course_env.is_public.unwrap_or(false), me)
            .await?;
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = qdb::user_student_section_ids(pool, course_id, me).await?;
    let visible = quiz_visible_to_user(&quiz, &cp, Some(me), &q_ovs, &ov_students, &student_secs)?;
    // `flash.now[:notice]` when the quiz no longer applies to the user
    let not_visible_notice = !visible;
    let has_gp = qdb::course_has_grading_periods(pool, course_id).await?;
    let rights =
        eval_quiz_rights(pool, &course_row, &quiz, &cp, Some(me), visible, has_gp, now).await?;

    // Check grade-by-question preference
    let raw_prefs = qdb::user_preferences_raw(pool, me).await?;
    let grade_by_q_pref = parse_grade_by_question_pref(raw_prefs.as_deref());
    let grade_by_question = grade_by_q_pref == Some(true);


    // Locate target submission
    let sub_opt = if let Some(raw_qsid) = req.params.get("quiz_submission_id") {
        let Some(qsid) = parse_id(raw_qsid)? else {
            return Err(Fallback("quizzes#history invalid quiz_submission_id"));
        };
        qdb::find_quiz_submission(pool, Some(quiz.id), qsid, false).await?
    } else {
        let target_uid = match req.params.get("user_id").filter(|s| !s.trim().is_empty()) {
            Some(s) => match parse_id(s)? {
                Some(u) => u,
                None => return Err(Fallback("quizzes#history invalid user_id")),
            },
            None => me,
        };
        qdb::find_quiz_submission_for_user(pool, quiz.id, target_uid, false).await?
    };

    // `@submission = nil if @submission&.settings_only?`; with none, nothing is graded
    // before the deleted-quiz and no-submission redirects
    let Some(current_sub) = sub_opt.filter(|s| !s.is_settings_only()) else {
        if quiz.is_deleted() {
            return redirect_with_flash(&req, &headers, &quizzes_url, "error", "That quiz has been deleted");
        }
        return redirect_with_flash(&req, &headers, &quiz_url, "notice", "There is no submission available for that user");
    };
    if current_sub.user_id.is_none() {
        return Err(Fallback("quizzes#history logged out submission"));
    }

    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let course_target = Target::existing(&fenv, ContextRef::Course(course_id))
        .await?;
    let root_target = Target::existing(&fenv, ContextRef::Account(course_env.root_account_id))
        .await?;
    let timer_autosubmit_flag = fenv
        .feature_enabled(&root_target, "timer_without_autosubmission")
        .await?;
    let timer_autosubmit_disabled = quiz.disable_timer_autosubmission && timer_autosubmit_flag;

    // `SubmissionGrader#grade_submission(finished_at: finished_at_fallback)`, then
    // `reload`; this runs before the submission's own `:read` check, as in Rails
    let mut current_sub = current_sub;
    let overdue = current_sub.is_untaken() && current_sub.end_at.is_some_and(|e| e < now);
    if overdue && quiz.disable_timer_autosubmission && timer_autosubmit_flag {
        // `end_at_without_time_limit < now` decides it
        return Err(Fallback("quizzes#history overdue without timer autosubmission"));
    }
    if current_sub.is_completed() && submission_needs_grading(&current_sub, &quiz, now, false, false) {
        return Err(Fallback("quizzes#history completed ungraded submission"));
    }
    if overdue {
        let qsid = current_sub.id;
        // write-safety: grades; Rails' rerun finds it graded
        super::submit::grade_outstanding(&req.ctx, &course_row, &quiz, current_sub, now).await?;
        current_sub = qdb::find_quiz_submission(pool, Some(quiz.id), qsid, false)
            .await?
            .ok_or(Fallback("quizzes#history graded submission vanished"))?;
    }
    if quiz.is_deleted() {
        return redirect_with_flash(&req, &headers, &quizzes_url, "error", "That quiz has been deleted");
    }

    // Muted check (exact Rails `QuizSubmission#posted?` + `hide_quiz?`)
    let is_posted = if !quiz.is_graded() {
        true
    } else if let Some(sid) = current_sub.submission_id {
        qdb::submission_is_posted(pool, sid).await?
    } else {
        false
    };
    if !is_posted && !rights.review_grades {
        return redirect_with_flash(
            &req,
            &headers,
            &quiz_url,
            "notice",
            "You cannot view the quiz history while the quiz is muted.",
        );
    }

    // Authorization on submission (`authorized_action(@submission, @current_user, :read)`)
    let can_read_sub = quiz_submission_grants_right(
        pool,
        &course_row,
        &quiz,
        &current_sub,
        &rights,
        &cp,
        Some(me),
        now,
        timer_autosubmit_disabled,
        "read",
    )
    .await?;
    if !can_read_sub {
        return Err(Fallback("quizzes#history unauthorized submission"));
    }

    // Check concluded-course restriction (`restrict_answers_for_concluded_course?`)
    let course_concluded = course_row.workflow_state == "completed"
        || course_env
            .conclude_at
            .is_some_and(|c| c <= now && course_env.restrict_enrollments_to_course_dates.unwrap_or(false))
        || course_env.term_end_at.is_some_and(|c| c <= now);
    if course_concluded && !rights.review_grades {
        let account_chain = penv::account_chain_settings(pool, course_env.account_id).await?;
        if account_inherited_bool(&account_chain, "restrict_quiz_questions", false) {
            return Err(Fallback("quizzes#history concluded course restrict"));
        }
    }

    // Check non-UTC timezone when formatting dates
    shell.utc_only()?;
    let course_tz = qdb::course_time_zone(pool, course_id).await?;
    if !is_utc_tz(course_tz.as_deref()) {
        return Err(Fallback("quizzes#history non-UTC timezone"));
    }

    let mut versions = load_submitted_attempts(pool, &current_sub).await?;
    versions.sort_by_key(|(v, _)| *v);
    let current_ver_num = qdb::version_number(pool, "Quizzes::QuizSubmission", current_sub.id)
        .await?
        .max(versions.last().map(|(n, _)| *n).unwrap_or(0));

    let (active_sub, active_ver_num, ver_label) =
        if let Some(raw_v) = req.params.get("version").filter(|s| !s.trim().is_empty()) {
            let req_v = raw_v
                .trim()
                .parse::<i64>()
                .map_err(|_| Fallback("quizzes#history invalid version"))?;
            let found = versions
                .iter()
                .find(|(n, _)| *n >= req_v)
                .ok_or(Fallback("quizzes#history version not found"))?;
            let is_cur = found.0 == current_ver_num;
            (
                found.1.clone(),
                found.0,
                if is_cur {
                    "current".to_string()
                } else {
                    found.0.to_string()
                },
            )
        } else if current_sub.is_untaken() && !versions.is_empty() {
            let first = &versions[0];
            let is_cur = first.0 == current_ver_num;
            (
                first.1.clone(),
                first.0,
                if is_cur {
                    "current".to_string()
                } else {
                    first.0.to_string()
                },
            )
        } else {
            (current_sub.clone(), current_ver_num, "current".to_string())
        };

    // `@submission&.submission&.mark_read(@current_user)` for the student's own
    // attempt: `change_read_state("read")` (stream items, then the grade's
    // content participation); repeating it is a no-op
    if active_sub.user_id == Some(me) {
        if let Some(sid) = active_sub.submission_id {
            if qdb::submission_needs_mark_read(pool, sid, me).await? {
                let aid = quiz.assignment_id.ok_or(Fallback("quizzes#history mark_read without assignment"))?;
                let post_manually = canvas_db::speedgrader_rows::assignment_post_manually(pool, course_id, aid).await?;
                let content_posted = !post_manually || qdb::submission_posted_at(pool, sid).await?.is_some();
                // write-safety: marks read; Rails' rerun finds it read
                canvas_db::submissions_rows::update_stream_item_instances_read_state(pool, sid, me, "read").await?;
                canvas_db::submissions_rows::participate_submission(
                    pool,
                    sid,
                    course_id,
                    me,
                    course_env.root_account_id,
                    "grade",
                    "read",
                    content_posted,
                    req.ctx.clock.now_naive(),
                )
                .await?;
            }
        }
    }

    let hide_student_name = req
        .params
        .get("hide_student_name")
        .and_then(|s| s.parse::<i32>().ok())
        .is_some_and(|n| n != 0);
    let raw_sub_user_name = if let Some(uid) = active_sub.user_id {
        let names = qdb::user_names_by_ids(pool, &[uid]).await?;
        names.get(&uid).cloned().unwrap_or_else(|| "Student".into())
    } else {
        "Student".to_string()
    };
    let user_name = if hide_student_name || (quiz.is_survey() && quiz.anonymous_submissions) {
        "Student".to_string()
    } else {
        raw_sub_user_name.clone()
    };

    let headers = req.params.get("headless").is_none();
    let origin = &shell.base_url;
    let display_title = quiz_display_title(&quiz, None);
    let results_visible = results_visible_for_user(&quiz, &current_sub, rights.review_grades);
    let show_correct =
        show_correct_answers_for_user(&quiz, &active_sub, rights.grade, Some(me), now);
    let current_quiz_ver = qdb::version_number(pool, "Quizzes::Quiz", quiz.id).await?;
    let log_auditing = fenv
        .feature_enabled(&course_target, "quiz_log_auditing")
        .await?;

    let csrf = masked_csrf_token(&req);
    let mut content = String::new();
    if grade_by_question {
        // the question navigation bar of `history.html.erb`
        let nav_class = if req.params.get("headless").is_some() { "quiz-nav" } else { "quiz-nav-fullpage" };
        let _ = write!(
            content,
            r#"<div class='{nav_class} pagination'><ul class='nav'><li class='nav-arrow' id='nav-prev'><a href='#' id='nav-link-prev' title='Previous questions'>&lt;</a></li><li><div id='quiz-nav-inner-wrapper'><ul>"#
        );
        let nav_questions: Vec<Value> = match decode_yaml_json(active_sub.quiz_data.as_deref())? {
            Some(Value::Array(a)) => a,
            _ => Vec::new(),
        };
        for (i, q) in nav_questions.iter().enumerate() {
            let id = val_i64(q.get("id")).unwrap_or(0);
            let _ = write!(
                content,
                r##"<li id='quiz_nav_{id}' class="q{} quiz-nav-li" data-id='{id}' data-index='{i}'><a class='question_{id} question-nav-link' data-id='{id}' href="#question_{id}">{}</a></li>"##,
                i + 1,
                i + 1
            );
        }
        content.push_str(r#"</ul></div></li><li class='nav-arrow' id='nav-next'><a href='#' id='nav-link-next' title='Next questions'>&gt;</a></li></ul></div><div class=quizzes-speedgrader-padding></div>"#);
        if qdb::quiz_has_groups(pool, quiz.id).await? {
            content.push_str(r#"<div class="grade-by-question-warning">The grade by question feature is affected by questions that are shuffled in a group.</div>"#);
        }
    }
    let _ = write!(
        content,
        r#"<header class="quiz-header"><h2>{} Results for {}"#,
        html_escape(&display_title),
        html_escape(&user_name),
    );
    if log_auditing && cp.manage_grades {
        let _ = write!(
            content,
            r#" <a class="pull-right" href="{origin}/courses/{course_id}/quizzes/{}/submissions/{}/log">View Log</a>"#,
            quiz.id, active_sub.id
        );
    }
    content.push_str(r#"</h2></header><div id="feel_free_to_toggle_message"></div>"#);

    if active_sub.is_untaken() {
        if quiz.is_survey() {
            content.push_str("Survey hasn't been taken yet or is currently in progress");
        } else {
            content.push_str("Quiz hasn't been taken yet or is currently in progress");
        }
    } else {
        let qs_attachments = qdb::quiz_submission_attachments(pool, active_sub.id).await?;
        let sub_html = render_quiz_submission_results_html(
            origin,
            course_id,
            &quiz,
            &active_sub,
            current_quiz_ver,
            active_ver_num as i32,
            is_posted,
            results_visible,
            show_correct,
            rights.grade,
            rights.update,
            rights.grade,
            headers,
            &raw_sub_user_name,
            &qs_attachments,
            grade_by_question,
            now,
            None,
        )?;
        let hide_sn_val = req.params.get("hide_student_name").unwrap_or("0");
        let _ = write!(
            content,
            r#"<form id="update_history_form" action="/courses/{course_id}/quizzes/{}/submissions/{}" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" />
  <input type="hidden" name="_method" value="put" autocomplete="off" />{}
  <input type="hidden" name="override_scores" value="true"/>
  <input type="hidden" name="hide_student_name" value="{}"/>"#,
            quiz.id,
            active_sub.id,
            csrf_input(&req, &csrf),
            html_escape(hide_sn_val),
        );
        if !headers {
            content.push_str(r#"<input type="hidden" name="headless" value="1"/>"#);
        }
        let _ = write!(
            content,
            r#"<input type="hidden" name="submission_version_number" value="{active_ver_num}"/>{sub_html}</form>"#
        );
    }

    let _ = write!(
        content,
        r#"<div style="display: none;" id="submission_details">
  <div class="version_number">{}</div>
  <div class="user_id">{}</div>
</div>"#,
        html_escape(&ver_label),
        active_sub
            .user_id
            .map(|u| u.to_string())
            .unwrap_or_default()
    );

    let right_side = if headers {
        let mut rs = String::new();
        if ver_label == "current" && rights.grade {
            let kind = if quiz.is_survey() { "survey" } else { "quiz" };
            let _ = write!(
                rs,
                "<p>Here's the latest {kind} results for {}. You can modify the points for any question and add more comments, then click \"Update Scores\" at the bottom of the page.</p>",
                html_escape(&user_name)
            );
        }
        let h2 = if quiz.is_survey() {
            "Survey Submissions"
        } else {
            "Quiz Submissions"
        };
        let _ = write!(
            rs,
            r#"<h2>{h2}</h2><div><ul id="quiz_versions" style="max-height: 250px; overflow: auto;">"#
        );
        for (vnum, vsub) in &versions {
            let sel = if *vnum == active_ver_num {
                "selected"
            } else {
                ""
            };
            let uid_qs = if active_sub.user_id.is_some_and(|u| u != me) {
                format!("&user_id={}", active_sub.user_id.unwrap())
            } else {
                String::new()
            };
            let pending_icon = if vsub.workflow_state == "pending_review" {
                if rights.grade {
                    r#"<i class="icon-warning" title="This submission needs review"><span class="screenreader-only">This submission needs review</span></i> "#
                } else {
                    r#"<i class="icon-hour-glass" title="This score is pending review, and may change"><span class="screenreader-only">This score is pending review, and may change</span></i> "#
                }
            } else {
                ""
            };
            let _ = write!(
                rs,
                r#"<li class="quiz_version {sel}"><a class="no-hover" href="?version={vnum}{uid_qs}">{pending_icon}Attempt {}: {}</a></li>"#,
                vsub.attempt.unwrap_or(1),
                render_score(vsub.score)
            );
        }
        rs.push_str("</ul><div style=\"margin-bottom: 10px;\">");
        let allowed = quiz.allowed_attempts.unwrap_or(1);
        if allowed == -1 {
            rs.push_str(if quiz.is_survey() {
                "This survey has unlimited attempts"
            } else {
                "This quiz has unlimited attempts"
            });
        } else {
            let left = attempts_left(&quiz, &current_sub);
            if left <= 0 {
                let _ = write!(rs, "{} has no attempts left", html_escape(&user_name));
            } else if left == 1 {
                let _ = write!(rs, "{} has 1 attempt left", html_escape(&user_name));
            } else {
                let _ = write!(rs, "{} has {left} attempts left", html_escape(&user_name));
            }
            if cp.manage_grades {
                if let Some(uid) = active_sub.user_id {
                    let next_extra = current_sub.extra_attempts.unwrap_or(0) + 1;
                    let _ = write!(
                        rs,
                        r#"<form action="/courses/{course_id}/quizzes/{}/extensions/{uid}" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" />{}
  <input type="hidden" name="extra_attempts" value="{next_extra}"/>
  <button type="submit" class="btn">Allow this student an extra attempt</button>
</form>"#,
                        quiz.id,
                        csrf_input(&req, &csrf)
                    );
                }
            }
        }
        let _ = write!(
            rs,
            r#"</div><a href="/courses/{course_id}/quizzes/{}" class="no-hover icon-arrow-left"> {}</a></div>"#,
            quiz.id,
            if quiz.is_survey() {
                "Back to Survey"
            } else {
                "Back to Quiz"
            }
        );
        Some(rs)
    } else {
        None
    };

    let mut env = Map::new();
    env.insert(
        "GRADE_BY_QUESTION".into(),
        match grade_by_q_pref {
            Some(b) => Value::Bool(b),
            None => Value::Null,
        },
    );
    if !active_sub.is_untaken() && (is_posted || active_sub.was_preview.unwrap_or(false)) {
        env.insert("IS_SURVEY".into(), Value::Bool(quiz.is_survey()));
    }
    if req.params.get("score_updated").is_some() {
        env.insert("SCORE_UPDATED".into(), Value::Bool(true));
    }

    let dont_show_name = quiz.anonymous_submissions
        || active_sub.user_id.is_none()
        || active_sub.user_id == Some(me);
    let hist_crumb = if dont_show_name {
        "History".to_string()
    } else {
        raw_sub_user_name.clone()
    };

    let page_title = if quiz.is_survey() {
        format!("{user_name}'s Survey History: {display_title}")
    } else {
        format!("{user_name}'s Quiz History: {display_title}")
    };

    let mut body_classes = Vec::new();
    if !headers {
        body_classes.push("quizzes-speedgrader");
    }

    let mut js_bundles = vec!["quiz_history"];
    if !active_sub.is_untaken()
        && (is_posted || active_sub.was_preview.unwrap_or(false))
        && results_visible
    {
        js_bundles.push("quiz_submission");
    }
    let css_bundles = if !active_sub.is_untaken()
        && (is_posted || active_sub.was_preview.unwrap_or(false))
        && results_visible
    {
        vec!["quizzes"]
    } else {
        vec![]
    };

    let quiz_crumb_name = quiz.title.as_deref().unwrap_or(&display_title).to_string();
    let page = ctx.page(Page {
        flash_now: if not_visible_notice {
            vec![("notice", "This quiz will no longer count towards your grade.".to_string())]
        } else {
            Vec::new()
        },
        title: Some(page_title),
        js_bundles,
        css_bundles,
        env,
        body_classes,
        crumbs: vec![
            Crumb::link("Quizzes", format!("/courses/{course_id}/quizzes")),
            Crumb::link(
                quiz_crumb_name,
                format!("/courses/{course_id}/quizzes/{}", quiz.id),
            ),
            Crumb::text(hist_crumb),
        ],
        active_tab: Some("quizzes".into()),
        context_in_env: true,
        content,
        right_side,
        no_headers: !headers,
        ..Page::default()
    });
    let resp = page::render(&req, &shell, page).await?;
    // Log asset access (`log_asset_access(@quiz, "quizzes", "quizzes")`), once no Fallback can follow.
    let _ = qdb::log_asset_user_access(
        pool,
        me,
        "Course",
        course_id,
        course_env.root_account_id,
        &format!("quizzes:quiz_{}", quiz.id),
        "quizzes",
        "quizzes",
        Some(&display_title),
        now,
    )
    .await;
    Ok(resp)
}

/// Renders `app/views/quizzes/quizzes/_quiz_right_side.html.erb` for a completed
/// student submission on `quizzes#show`.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_quiz_right_side_html(
    base_url: &str,
    course_id: i64,
    quiz: &QuizRow,
    sub: &QuizSubmissionRow,
    version_number: i32,
    is_posted: bool,
    can_grade: bool,
    can_update: bool,
    can_submit: bool,
    locked: bool,
    me: i64,
    preview_points: Option<f64>,
) -> String {
    // `@quiz.available? || (params[:preview] && @submission)`
    if !quiz.is_published() && preview_points.is_none() {
        return String::new();
    }
    let shown_points = preview_points.or(quiz.points_possible);
    let mut out = String::new();
    let heading = if quiz.allowed_attempts == Some(1) {
        "Submission Details:"
    } else {
        "Last Attempt Details:"
    };
    let hidden_survey = if quiz.quiz_type.as_deref() == Some("survey") {
        "display: none;"
    } else {
        ""
    };
    let _ = write!(
        out,
        r#"<div>
  <div style="border-bottom: 1px solid #888; font-size: 1.1em; font-weight: bold;">{heading}</div>
  <div>
    <table class="summary" style="font-size: 1.1em;">"#
    );
    if sub.workflow_state == "pending_review" {
        let hist_url = match sub.user_id {
            Some(uid) => format!(
                "{base_url}/courses/{course_id}/quizzes/{}/history?user_id={uid}&version={version_number}",
                quiz.id
            ),
            None => format!(
                "{base_url}/courses/{course_id}/quizzes/{}/history?version={version_number}",
                quiz.id
            ),
        };
        let _ = write!(
            out,
            r#"<tfoot><tr style="{hidden_survey}"><td colspan="2" class="footnote">* "#
        );
        if can_grade && !quiz.is_survey() {
            let _ = write!(
                out,
                r#"<a href="{hist_url}">Some questions not yet graded</a>"#
            );
        } else {
            out.push_str("Some questions not yet graded");
        }
        out.push_str("</td></tr></tfoot>");
    }
    let _ = write!(
        out,
        r#"<tbody><tr><th>Time:</th><td>{}</td></tr>"#,
        duration_in_minutes(right_side_duration_seconds(sub))
    );
    if is_posted {
        let star = if sub.workflow_state == "pending_review" {
            r#"<span aria-label="Some questions not yet graded">*</span>"#
        } else {
            ""
        };
        let _ = write!(
            out,
            r#"<tr style="{hidden_survey}"><th>Current Score:</th><td>{}{star}</td></tr>
<tr style="{hidden_survey}"><th>Kept Score:</th><td>{}</td></tr>"#,
            score_out_of_html(sub.score, shown_points, None, None, None),
            score_out_of_html(sub.kept_score, shown_points, None, None, None),
        );
        if sub.manually_scored.unwrap_or(false) {
            out.push_str(r#"<tr><td colspan="2">This score was set by the teacher</td></tr>"#);
        }
    }
    out.push_str("</tbody></table></div></div>");

    let single_attempt = quiz.allowed_attempts == Some(1);
    let unlimited = quiz.allowed_attempts == Some(-1);
    if preview_points.is_some() {
        let label = if quiz.is_survey() { "Preview the Survey Again" } else { "Preview the Quiz Again" };
        let _ = write!(
            out,
            r#"<a rel="nofollow" data-method="post" href="{base_url}/courses/{course_id}/quizzes/{}/take?preview=1">{label}</a><br/>"#,
            quiz.id
        );
    } else if !single_attempt || can_update {
        let att = sub.attempt.unwrap_or(0);
        let left = attempts_left(quiz, sub);
        out.push_str(r#"<div style="margin-left: 20px; margin-top: 20px; line-height: 1.3em;">"#);
        if (att > 1 || (att == 1 && can_update)) && (can_grade || is_posted) {
            if att == 1 {
                out.push_str("1 Attempt so far<br/>");
            } else {
                let _ = write!(out, "{att} Attempts so far<br/>");
            }
            let _ = write!(
                out,
                r#"<a href="{base_url}/courses/{course_id}/quizzes/{}/history" class="icon-clock">View Previous Attempts</a><br/>"#,
                quiz.id
            );
        }
        if unlimited {
            out.push_str("Unlimited Attempts<br/>");
        } else if !can_update {
            if left <= 0 {
                out.push_str("No More Attempts available<br/>");
            } else if can_submit {
                if left == 1 {
                    out.push_str("1 More Attempt available<br/>");
                } else {
                    let _ = write!(out, "{left} More Attempts available<br/>");
                }
            }
        }
        out.push_str("</div>");
        if !locked && can_submit && (unlimited || left > 0 || can_update) {
            let label = if quiz.is_survey() {
                "Take the Survey Again"
            } else {
                "Take the Quiz Again"
            };
            let link = link_to_take_quiz(course_id, quiz, label, "", None, false, me);
            let keep_msg = match quiz.scoring_policy.as_deref() {
                Some("keep_latest") => "Will keep the latest of all your scores",
                Some("keep_average") => "Will keep the average of all your scores",
                _ => "Will keep the highest of all your scores",
            };
            let _ = write!(
                out,
                r#"<div style="margin-top: 10px; font-size: 1.2em;">{link}<br/><span style="font-size: 0.7em; padding-left: 20px;">({keep_msg})</span></div>"#
            );
        }
    }
    out
}

/// `QuizzesHelper#fill_in_multiple_blanks_question` with the user's answers:
/// each blank's `<input>` shows the answer, read-only and labelled.
fn fill_in_blanks_text(
    qtext: &str,
    q: &Value,
    ua: Option<&Map<String, Value>>,
) -> Result<String, Fallback> {
    let answers = q.get("answers").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
    let mut blanks: Vec<(String, String)> = Vec::new();
    for a in answers {
        let b = val_str(a.get("blank_id"));
        if b.is_empty() || blanks.iter().any(|x| x.0 == super::grader::variable_id(b)) {
            continue;
        }
        let ans = ua
            .and_then(|u| u.get(&format!("answer_for_{b}")))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        blanks.push((super::grader::variable_id(b), ans));
    }
    let mut out = String::with_capacity(qtext.len() + 256);
    let mut rest = qtext;
    while let Some(start) = rest.find("<input") {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let Some(end) = tail.find('>') else {
            out.push_str(tail);
            rest = "";
            break;
        };
        let tag = &tail[..=end];
        rest = &tail[end + 1..];
        // Only the builder's plain `<input ...>` blanks are rewritten; anything
        // a string scan could misread (a `>` or `<` inside a value, odd quoting)
        // goes to Rails' HTML parser instead.
        if tag[1..].contains('<')
            || tag.matches('\'').count() % 2 != 0
            || tag.matches('"').count() % 2 != 0
        {
            return Err(Fallback("quiz results blank input html"));
        }
        // `user_content` re-serializes the tag with double quotes and no `/`
        let mut attrs: Vec<(String, String)> = Vec::new();
        let inner = tag.trim_start_matches("<input").trim_end_matches('>').trim_end_matches('/');
        let b = inner.as_bytes();
        let mut i = 0;
        while i < b.len() {
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            let ks = i;
            while i < b.len() && b[i] != b'=' && !b[i].is_ascii_whitespace() {
                i += 1;
            }
            let key = &inner[ks..i];
            if key.is_empty() {
                i += 1;
                continue;
            }
            if i < b.len() && b[i] == b'=' {
                i += 1;
                let q = b.get(i).copied();
                if q == Some(b'\'') || q == Some(b'"') {
                    i += 1;
                    let vs = i;
                    while i < b.len() && Some(b[i]) != q {
                        i += 1;
                    }
                    attrs.push((key.to_string(), inner[vs..i].to_string()));
                    i += 1;
                } else {
                    let vs = i;
                    while i < b.len() && !b[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    attrs.push((key.to_string(), inner[vs..i].to_string()));
                }
            } else {
                attrs.push((key.to_string(), String::new()));
            }
        }
        if attrs.iter().any(|(k, _)| !k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')) {
            return Err(Fallback("quiz results blank input html"));
        }
        let name = attrs.iter().find(|a| a.0 == "name").map(|a| a.1.clone()).unwrap_or_default();
        if !name.starts_with("question_") {
            out.push_str(tag);
            continue;
        }
        let blank = name.rsplit('_').next().unwrap_or("");
        let answer = blanks.iter().find(|x| x.0 == blank).map(|x| x.1.as_str()).unwrap_or("");
        out.push_str("<input");
        for (k, v) in &attrs {
            let v = if k == "value" && v.starts_with("{{question_") { answer.to_string() } else { v.clone() };
            let _ = write!(out, " {k}=\"{}\"", html_escape(&v));
        }
        out.push_str("readonly=\"readonly\" aria-label='Fill in the blank, read surrounding text' />");
    }
    out.push_str(rest);
    Ok(out)
}

/// `form_tag`'s token input, emitted while forgery protection is on.
fn csrf_input(req: &Req, masked: &str) -> String {
    if req.ctx.csrf.protect {
        format!("\n  <input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />", html_escape(masked))
    } else {
        String::new()
    }
}
