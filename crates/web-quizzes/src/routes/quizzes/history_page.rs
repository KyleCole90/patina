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
use super::show_page::{format_quiz_date, redirect_with_flash};
use super::common::{
    decode_yaml_json, eval_quiz_rights, load_submitted_attempts, parse_id,
    quiz_submission_grants_right, quiz_visible_to_user, submission_needs_grading_full,
};
use super::show_page::{
    course_perms_from_shell, datetime_string_local, duration_in_minutes, html_escape,
    link_to_take_quiz, masked_csrf_token, quiz_display_title, render_score,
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
        if hide_at < now.into() {
            return false;
        }
    }
    if let Some(show_at) = quiz.show_correct_answers_at {
        return show_at < now.into();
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
        if hide_at < now.into() {
            return "Correct answers are no longer available.".to_string();
        }
    }
    match (quiz.show_correct_answers_at, quiz.hide_correct_answers_at) {
        (Some(show_at), Some(hide_at)) => {
            if show_at < now.into() {
                format!(
                    "Correct answers are available until {}.",
                    format_quiz_date(hide_at, now, datetime_string_local)
                )
            } else {
                format!(
                    "Correct answers will be available {} - {}.",
                    format_quiz_date(show_at, now, datetime_string_local),
                    format_quiz_date(hide_at, now, datetime_string_local)
                )
            }
        }
        (Some(show_at), None) => format!(
            "Correct answers will be available on {}.",
            format_quiz_date(show_at, now, datetime_string_local)
        ),
        (None, Some(hide_at)) => format!(
            "Correct answers are available until {}.",
            format_quiz_date(hide_at, now, datetime_string_local)
        ),
        (None, None) => String::new(),
    }
}

fn submission_duration_seconds(sub: &QuizSubmissionRow) -> i64 {
    match (sub.started_at, sub.finished_at) {
        (Some(s), Some(f)) => f.seconds_since(s.into()).max(0),
        _ => 0,
    }
}

fn right_side_duration_seconds(sub: &QuizSubmissionRow) -> i64 {
    let Some(s) = sub.started_at else {
        return 0;
    };
    let end = sub.finished_at.or(sub.end_at).unwrap_or_else(|| s.into());
    end.seconds_since(s.into()).max(0)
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

fn comment_get_html(obj: &Map<String, Value>, field: &str) -> Result<Option<String>, Fallback> {
    let html_field = format!("{field}_html");
    if let Some(h) = obj.get(&html_field).and_then(Value::as_str) {
        let clean = crate::user_content::sanitize(h)?;
        return Ok(Some(clean));
    }
    let plain = obj.get(field).and_then(Value::as_str).unwrap_or("");
    if plain.is_empty() {
        Ok(None)
    } else {
        Ok(Some(html_escape(plain)))
    }
}

fn render_question_comments(
    ua: Option<&Map<String, Value>>,
    q: &Value,
) -> Result<String, Fallback> {
    let Some(ua) = ua else {
        return Ok(String::new());
    };
    let Some(qobj) = q.as_object() else {
        return Ok(String::new());
    };
    let is_correct = ua.get("correct") == Some(&Value::Bool(true));
    let is_incorrect = ua.get("correct") == Some(&Value::Bool(false));

    let extract = |field: &str| -> Result<Option<String>, Fallback> {
        Ok(comment_get_html(qobj, field)?.filter(|s| !s.trim().is_empty()))
    };

    let mut parts = Vec::new();
    if is_correct {
        if let Some(t) = extract("correct_comments")? {
            parts.push(format!(r#"<p class="correct_comments">{t}</p>"#));
        }
    }
    if is_incorrect {
        if let Some(t) = extract("incorrect_comments")? {
            parts.push(format!(r#"<p class="incorrect_comments">{t}</p>"#));
        }
    }
    if let Some(t) = extract("neutral_comments")? {
        parts.push(format!(r#"<p class="neutral_comments">{t}</p>"#));
    }
    if parts.is_empty() {
        Ok(String::new())
    } else {
        Ok(format!(r#"<div class="quiz_comment">{}</div>"#, parts.join("")))
    }
}

/// Renders `_display_answer.html.erb` for `assessment_results: true`.
#[allow(clippy::too_many_arguments)]
async fn render_results_display_answer(
    out: &mut String,
    ureq: &crate::user_content::Req<'_>,
    uc: &crate::user_content::Content<'_>,
    qid: i64,
    qtype: &str,
    q: &Value,
    a: &Value,
    ua: Option<&Map<String, Value>>,
    display_answer_show_corr: bool,
    matched_answer_id: Option<i64>,
    skip_if_correct: bool,
) -> Result<(), Fallback> {
    if matches!(
        qtype,
        "short_answer_question" | "fill_in_multiple_blanks_question"
    ) && !display_answer_show_corr
    {
        return Ok(());
    }
    let (entry_type, display_answers, answer_type) = super::edit_page::question_type_info(qtype);
    let aid = val_i64(a.get("id"));
    let aid_str = aid.map(|n| n.to_string()).unwrap_or_default();
    let aid_attr = if aid_str.is_empty() {
        "template"
    } else {
        aid_str.as_str()
    };
    let mut selected_answer = ua.is_some()
        && aid.is_some()
        && ua.and_then(|u| val_i64(u.get("answer_id"))) == aid;
    if ua.is_some() && qtype == "multiple_answers_question" {
        selected_answer = ua
            .and_then(|u| u.get(&format!("answer_{aid_str}")))
            .and_then(Value::as_str)
            == Some("1");
    }
    if display_answers == "single" {
        selected_answer = false;
    }
    if qtype == "fill_in_multiple_blanks_question"
        && matched_answer_id.is_some()
        && matched_answer_id == aid
    {
        selected_answer = true;
    }

    let weight = val_f64(a.get("weight")).unwrap_or(0.0);
    let weight_100 = (weight - 100.0).abs() < 1e-9;
    let matching = answer_type == "matching_answer";
    let choice = val_i64(ua.and_then(|u| u.get(&format!("answer_{aid_str}")))).unwrap_or_default();
    let correct_answer = if matching {
        selected_answer = ua.is_some();
        selected_answer && choice == val_i64(a.get("match_id")).unwrap_or_default()
    } else {
        weight_100 && (display_answer_show_corr || selected_answer)
    };
    let correct_answer_class = if display_answer_show_corr {
        if correct_answer {
            "correct_answer"
        } else {
            ""
        }
    } else {
        "unspecified_answer"
    };
    let wrong_answer = selected_answer && !correct_answer;
    let no_answer = wrong_answer
        && ua
            .and_then(|u| u.get(&format!("answer_{aid_str}")))
            .and_then(Value::as_str)
            == Some("");
    let show_comment = if matching { wrong_answer } else { selected_answer };
    let atext = val_str(a.get("text"));
    let raw_ahtml = val_str(a.get("html"));
    let should_skip = (skip_if_correct && selected_answer && correct_answer)
        || (qtype == "multiple_dropdowns_question" && ua.is_some() && !correct_answer && !selected_answer)
        || (qtype == "fill_in_multiple_blanks_question"
            && atext.trim().is_empty()
            && raw_ahtml.trim().is_empty());

    let ahtml = if !raw_ahtml.is_empty() {
        crate::user_content::rewrite_html(ureq, raw_ahtml, uc).await?
    } else {
        String::new()
    };
    let left = a
        .get("left")
        .or_else(|| a.get("text"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let raw_left_html = a
        .get("left_html")
        .or_else(|| a.get("html"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let left_html = if !raw_left_html.is_empty() {
        crate::user_content::rewrite_html(ureq, raw_left_html, uc).await?
    } else {
        String::new()
    };

    let blank_id = val_str(a.get("blank_id"));
    let blank_id_span = if blank_id.is_empty() { "none" } else { blank_id };
    let match_id_val = val_i64(a.get("match_id"));
    let match_id = match_id_val.map(|n| n.to_string()).unwrap_or_default();
    let num_type_raw = a
        .get("numerical_answer_type")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("exact_answer");

    let mut cls = format!("answer answer_for_{blank_id}");
    if should_skip {
        cls.push_str(" skipped");
    }
    if wrong_answer && display_answer_show_corr {
        cls.push_str(" wrong_answer");
    }
    if no_answer {
        cls.push_str(" no_answer");
    }
    if selected_answer {
        cls.push_str(" selected_answer");
    }
    cls.push(' ');
    cls.push_str(correct_answer_class);

    let match_label = |id: i64| q.get("matches").and_then(Value::as_array).into_iter().flatten()
        .find(|m| val_i64(m.get("match_id")) == Some(id))
        .and_then(|m| m.get("text")).and_then(Value::as_str).unwrap_or_default();
    let display_choice = match_label(choice);
    let right = a.get("right").and_then(Value::as_str)
        .unwrap_or_else(|| match_label(val_i64(ua.and_then(|u| u.get("match_id"))).unwrap_or_default()));
    let title_raw = if matching {
        let mut titles = Vec::new();
        if selected_answer || display_answer_show_corr { titles.push(format!("{atext}.")); }
        if selected_answer { titles.push("You selected".into()); }
        titles.push(format!("{display_choice}."));
        if display_answer_show_corr {
            titles.push(if correct_answer { "This was the correct answer.".into() } else {
                format!("The correct answer was {right}.")
            });
        }
        format!(r#" title="{}""#, html_escape(&titles.join(" ")))
    } else {
        answer_title_attr(atext, selected_answer, correct_answer, display_answer_show_corr)
    };
    let title = if title_raw.is_empty() {
        " ".to_string()
    } else {
        title_raw
    };

    let sel_hide = if answer_type == "select_answer" { " " } else { " style='display:none;'" };
    let short_hide = if answer_type == "short_answer" { " " } else { " style='display:none;'" };
    let match_hide = if answer_type == "matching_answer" { " " } else { " style='display:none;'" };
    let text_hide = if !raw_ahtml.is_empty() { " style='display:none;'" } else { " " };
    let left_hide = if !raw_left_html.is_empty() { " style='display:none;'" } else { " " };
    let left_html_hide = if raw_left_html.is_empty() { " style='display:none;'" } else { " " };
    let checked = if selected_answer { " checked" } else { "" };

    let _ = write!(
        out,
        "<div class=\"{cls}\" id=\"answer_{aid_attr}\" style=\"\"{title}>\n\
           <span class='hidden id'>{aid_str}</span>\n\
           <div class=\"select_answer answer_type\"{sel_hide}>\n"
    );
    if entry_type == "radio" || entry_type == "checkbox" {
        let _ = write!(
            out,
            "    <input id=\"answer-{aid_str}\" name=\"question-{qid}\" type=\"{entry_type}\"{checked} class=\"question_input\" aria-disabled=\"true\" disabled />&nbsp;\n"
        );
    }
    let _ = write!(
        out,
        "    <label for=\"answer-{aid_str}\">\n\
               <div class=\"answer_text\"{text_hide}>{}</div>\n\
               <div class=\"answer_html\">{ahtml}</div>\n\
             </label>\n\
           </div>\n\
           <div class=\"answer_type short_answer\"{short_hide}>\n\
             <input name=\"answer_text\" type=\"text\" style=\"width: 200px; margin-bottom: 5px; color: #000;\" disabled=\"true\" value=\"{}\"/>\n\
           </div>\n\
           <div class=\"answer_match matching_answer answer_type\"{match_hide}>\n\
             <div class=\"answer_match_left\"{left_hide}>{}</div>\n\
             <div class=\"answer_match_left_html\"{left_html_hide}>{left_html}</div>\n\
             <div class=\"answer_match_middle\">&nbsp;</div>\n\
             <div class=\"answer_match_right\">\n",
        html_escape(atext),
        html_escape(atext),
        html_escape(left),
    );
    if matching && ua.is_some() {
        let _ = write!(out, r#"<select class="question_input" readonly='readonly' style="max-width: 90%;"><option value="" selected>{}</option></select>"#, html_escape(display_choice));
    } else if let Some(u) = ua {
        let ua_ans_int = u
            .get(&format!("answer_{aid_str}"))
            .and_then(|v| {
                v.as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
            })
            .unwrap_or(0);
        let ans_match_int = match_id_val.unwrap_or(0);
        if ua_ans_int == ans_match_int {
            if let Some(r) = a.get("right").and_then(Value::as_str) {
                out.push_str(&html_escape(r));
            }
        } else {
            out.push_str(
                "<span class=\"text_box_answer \">Your Answer: <b>(You left this blank)</b></span>",
            );
            if display_answer_show_corr {
                let right = a.get("right").and_then(Value::as_str).unwrap_or("");
                let _ = write!(out, "<br/>It was really: {}", html_escape(right));
            }
        }
    } else {
        let right = a.get("right").and_then(Value::as_str).unwrap_or("");
        let _ = write!(
            out,
            "<span class=\"correct_answer\">{}</span>",
            html_escape(right)
        );
    }
    let _ = write!(
        out,
        "\n</div>\n\
           <div class=\"clear\"></div>\n\
         </div>\n\
         <div style=\"display: none;\">\n\
           <span class=\"numerical_answer_type\">{num_type_raw}</span>\n\
           <span class=\"blank_id\">{blank_id_span}</span>\n\
           <span class=\"question_id\">{qid}</span>\n\
           <span class=\"id\">{aid_str}</span>\n\
           <span class=\"match_id\">{match_id}</span>\n\
         </div>\n"
    );

    let mut number_type: Option<&str> = None;
    if display_answer_show_corr {
        if answer_type == "numerical_answer" {
            number_type = Some(if a.get("variables").is_some() {
                "equation"
            } else {
                match num_type_raw {
                    "exact_answer" => "exact",
                    "precision_answer" => "precision",
                    _ => "range",
                }
            });
        }
        let exact_hide = if number_type == Some("exact") { " " } else { " style='display:none;'" };
        let prec_hide = if number_type == Some("precision") { " " } else { " style='display:none;'" };
        let range_hide = if number_type == Some("range") { " " } else { " style='display:none;'" };
        let exact = render_number_f64(val_f64(a.get("exact")).unwrap_or(0.0));
        let margin = render_number_f64(val_f64(a.get("margin")).unwrap_or(0.0));
        let approx = render_score(Some(val_f64(a.get("approximate")).unwrap_or(0.0)));
        let prec = render_number_f64(val_f64(a.get("precision")).unwrap_or(10.0));
        let start = render_number_f64(val_f64(a.get("start")).unwrap_or(0.0));
        let end = render_number_f64(val_f64(a.get("end")).unwrap_or(0.0));
        let _ = write!(
            out,
            "<div class=\"numerical_exact_answer answer_type\"{exact_hide}>\n\
               <span class=\"answer_exact\">{exact}</span> (with margin: <span class=\"answer_error_margin\">{margin}</span>)\n\
             </div>\n\
             <div class=\"numerical_precision_answer answer_type\"{prec_hide}>\n\
               <span class=\"answer_approximate\">{approx}</span> (with precision: <span class=\"answer_precision\">{prec}</span>)\n\
             </div>\n\
             <div class=\"numerical_range_answer answer_type\"{range_hide}>\n\
               Between <span class=\"answer_range_start\">{start}</span> and <span class=\"answer_range_end\">{end}</span>\n\
             </div>\n"
        );
    }

    let eq_hide = if number_type == Some("equation") { " " } else { " style='display:none;'" };
    let eq_ans = val_f64(a.get("answer").or_else(|| a.get("exact")))
        .map(render_number_f64)
        .unwrap_or_default();
    let tol_val = val_f64(q.get("answer_tolerance"));
    let tol_hide = if tol_val.unwrap_or(0.0) > 0.0 { "" } else { "display: none;" };
    let tol_str = tol_val.map(render_number_f64).unwrap_or_default();
    let _ = write!(
        out,
        "<div class=\"numerical_range_answer answer_type\"{eq_hide}>\n\
           <span class=\"answer_equation\">{eq_ans}</span>\n\
           <span class=\"margin\" style=\"{tol_hide}\">margin of error <span style=\"font-size: 0.8em;\">+/-</span> <span class=\"answer_tolerance\">{tol_str}</span></span>\n\
         </div>\n"
    );

    if display_answer_show_corr {
        let _ = write!(
            out,
            "<span class=\"answer_weight\" style=\"display: none;\">{}</span>\n",
            render_number_f64(weight)
        );
    }

    if show_comment {
        let raw_ch = val_str(a.get("comments_html"));
        let ch_shown = if !raw_ch.is_empty() {
            let clean = crate::user_content::sanitize(raw_ch)?;
            crate::user_content::rewrite_html(ureq, &clean, uc).await?
        } else {
            String::new()
        };
        let comment_text = match a.as_object() {
            Some(aobj) => comment_get_html(aobj, "comments")?.unwrap_or_default(),
            None => String::new(),
        };
        let has_comment = !raw_ch.trim().is_empty() || !comment_text.trim().is_empty();
        let empty_cls = if has_comment { "" } else { "empty" };
        let comment_txt_hide = if !raw_ch.trim().is_empty() {
            " style='display:none;'"
        } else {
            " "
        };
        let _ = write!(
            out,
            "<div class=\"quiz_comment {empty_cls}\">\n\
               <div class=\"answer_comment\"{comment_txt_hide}>{comment_text}</div>\n\
               <div class=\"answer_comment_html\">{ch_shown}</div>\n\
             </div>\n"
        );
    }

    out.push_str("<div class=\"clear\"></div>\n</div>\n");
    if matching && wrong_answer && display_answer_show_corr {
        let _ = write!(out, r#"<div class="answer full-opacity">
            <div class="answer_match matching_answer answer_type">
              <div class="answer_match_left">&nbsp;</div><div class="answer_match_left_html"></div>
              <div class="answer_match_middle">&nbsp;</div>
              <div class="answer_match_right"><div class='answer correct_answer'><div class='answer_text'>{}</div></div></div>
              <div class="clear"></div>
            </div></div>"#, html_escape(right));
    }
    out.push_str("<div class=\"clear\"></div>\n");
    Ok(())
}

fn point_value_for_input(quiz: &QuizRow, ua: &Map<String, Value>, q: &Value) -> Option<f64> {
    if ua.get("correct").and_then(Value::as_str) != Some("undefined") {
        return ua.get("points").filter(|p| p.is_f64()).and_then(Value::as_f64);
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
/// Returns an error fallback for question types or regrade constructs
/// that require Rails helpers.
#[allow(clippy::too_many_arguments)]
pub(super) async fn render_quiz_submission_results_html(
    ureq: &crate::user_content::Req<'_>,
    viewer: Option<i64>,
    is_public: bool,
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
            "/courses/{course_id}/quizzes/{}/history?user_id={uid}&amp;version={version_number}",
            quiz.id
        ),
        None => format!(
            "/courses/{course_id}/quizzes/{}/history?version={version_number}",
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
        // QuizSubmission#data raises before the template can iterate these answers.
        return Err(Fallback::raised("RuntimeError", "Cannot view data for uncompleted quiz".into()));
    };

    let mut ans_by_qid: HashMap<i64, &Map<String, Value>> = HashMap::new();
    for item in sdata_arr {
        if let Some(m) = item.as_object() {
            if let Some(qid) = val_i64(m.get("question_id")) {
                ans_by_qid.insert(qid, m);
            }
        }
    }

    let asset_string = format!("quiz_submission_{}", sub.id);
    let uc = crate::user_content::Content {
        ctx_type: "Course",
        ctx_id: course_id,
        media_ctx: None,
        location: Some(&asset_string),
        viewer,
        is_public,
    };

    // Pending review alert for teachers
    if sub.workflow_state == "pending_review" && editable {
        if let Some(sub_qver) = sub.quiz_version {
            if i64::from(sub_qver) != current_quiz_version
                && super::common::quiz_changed_since(ureq.ctx.app.db.default_pool(), quiz, sub_qver).await?
            {
                let _ = write!(out,
                    r#"<img alt="" src="{}" /> The quiz has changed significantly since this submission was made. This submission may need re-grading.<br/>"#,
                    super::show_page::image_url(crate::cdn::scheme_of(base_url), "pending_review.png"),
                );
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
        let _ = write!(out, "<div>Submitted {}</div>", super::show_page::format_quiz_date(fin, now, datetime_string_local));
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
        let raw_qtext = val_str(q.get("question_text"));
        let raw_text_after = val_str(q.get("text_after_answers"));
        let qtext_shown = if !raw_qtext.is_empty() {
            crate::user_content::rewrite_html(ureq, raw_qtext, &uc).await?
        } else {
            String::new()
        };
        let pts_poss = val_f64(q.get("points_possible")).unwrap_or(0.0);
        let ua = ans_by_qid.get(&qid).copied();

        let answer_text = |key: &str| {
            ua.and_then(|u| u.get(key)).map(|v| match v {
                Value::String(text) => text.clone(),
                Value::Number(n) => n.to_string(),
                _ => String::new(),
            }).unwrap_or_default()
        };
        let qtext_shown = match qtype {
            "fill_in_multiple_blanks_question" =>
                super::take_page::fill_in_blanks_text(&qtext_shown, q, ua.unwrap_or(&Map::new()), true),
            "multiple_dropdowns_question" => {
                let mut blanks = Vec::new();
                for answer in q.get("answers").and_then(Value::as_array).into_iter().flatten() {
                    if let Some(blank) = answer.get("blank_id").and_then(Value::as_str) {
                        if !blanks.contains(&blank) {
                            blanks.push(blank);
                        }
                    }
                }
                let mut names = blanks.into_iter();
                canvas_a11y::user_content::quiz_dropdowns(&qtext_shown, false, |_| {
                    names.next().map(|b| answer_text(&format!("answer_id_for_{b}"))).unwrap_or_default()
                })
            }
            "missing_word_question" => {
                let after = crate::user_content::rewrite_html(ureq, raw_text_after, &uc).await?;
                super::take_page::missing_word_text(q, &qtext_shown, &after, &answer_text("answer_id"))
            }
            _ => qtext_shown,
        };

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
        let ua_pts = ua.and_then(|u| val_f64(u.get("points")));
        // `hash_get(user_answer, :score_before_regrade)` (truthy: not nil or false)
        let score_before_regrade = ua.and_then(|u| val_f64(u.get("score_before_regrade")));

        let unanswered = match qtype {
            "multiple_choice_question"
            | "true_false_question"
            | "short_answer_question"
            | "numerical_question"
            | "calculated_question" => is_incorrect && ua_text.trim().is_empty(),
            "essay_question" => ua_text.trim().is_empty(),
            "file_upload_question" => ua
                .and_then(|u| u.get("attachment_ids"))
                .is_none_or(|v| match v {
                    Value::Null => true,
                    Value::Array(a) => a.is_empty(),
                    Value::String(s) => s.trim().is_empty(),
                    _ => false,
                }),
            "fill_in_multiple_blanks_question" | "multiple_dropdowns_question" | "matching_question" => {
                is_incorrect
                    && ua.is_none_or(|u| {
                        !u.iter().any(|(k, v)| {
                            k.contains("answer_") && !v.is_null() && v.as_str() != Some("")
                        })
                    })
            }
            "multiple_answers_question" => {
                is_incorrect
                    && ua.is_none_or(|u| {
                        !u.iter().any(|(k, v)| {
                            k.contains("answer_") && v.as_str().unwrap_or("0") != "0"
                        })
                    })
            }
            _ => false,
        };

        let mut q_classes = format!("display_question question {qtype}");
        if is_correct && show_correct_answers {
            q_classes.push_str(" correct");
        }
        if is_incorrect {
            q_classes.push_str(" incorrect");
        }
        if unanswered {
            q_classes.push_str(" unanswered");
        }
        if is_partial {
            q_classes.push_str(" partial_credit");
        } else {
            q_classes.push(' ');
        }
        let is_text_only = qtype == "text_only_question";
        let hide_header = if is_text_only {
            " style='display:none;'"
        } else {
            " "
        };
        let pts_hide = if is_text_only { "display: none;" } else { "" };
        let links_hide = if ua.is_some() { "display: none;" } else { "" };
        let regrade_opt = q
            .get("regrade_option")
            .map(|v| match v {
                Value::String(s) => html_escape(s),
                Value::Null => String::new(),
                other => other.to_string(),
            })
            .unwrap_or_default();
        let regrade_dis = u8::from(
            q.get("regrade_option").and_then(Value::as_str) == Some("disabled"),
        );
        let aq_id = val_i64(q.get("assessment_question_id"))
            .map(|id| id.to_string())
            .unwrap_or_else(|| "&nbsp;".to_string());

        let _ = write!(
            out,
            "<div role=\"region\" aria-label=\"Question\" class=\"quiz_sortable question_holder \" id=\"\" style=\"\" data-group-id=\"\">\n\
               <div style=\"display: block; height: 1px; overflow: hidden;\">&nbsp;</div>\n\
               <a name=\"question_{qid}\"></a>\n\
               <div class=\"{q_classes}\" id=\"question_{qid}\">\n"
        );
        super::edit_page::render_move_handle(&mut out);
        let _ = write!(
            out,
            "    <div class=\"header\"{hide_header}>\n\
                   <span class=\"name question_name\" role=\"heading\" aria-level=\"2\">{}</span>\n\
                   <span class=\"question_points_holder\" style=\"{pts_hide}\">",
            html_escape(qname),
        );

        if let Some(ua_map) = ua {
            let _ = write!(out, "<div class=\"user_points\"{hide_header}>");
            if editable {
                let pt_val = point_value_for_input(quiz, ua_map, q)
                    .filter(|v| !v.is_nan())
                    .map(|v| render_score(Some(v)))
                    .unwrap_or_default();
                let _ = write!(
                    out,
                    "<input class=\"question_input_hidden\" type=\"hidden\" name=\"question_score_{qid}\" value=\"{pt_val}\" />\n\
                     <label class=\"screenreader-only\" for=\"question_score_{qid}_visible\">Question Score</label>\n\
                     <input class=\"question_input\" placeholder=\"--\" data-question-id=\"{qid}\" name=\"question_score_{qid}_visible\" id=\"question_score_{qid}_visible\" value=\"{pt_val}\" autocomplete='off'/>"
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
            "</span></div>\n\
             <div class=\"links\" style=\"{links_hide}\">\n\
               <a href=\"#\" class=\"edit_question_link no-hover\" title=\"Edit this Question\"><i class=\"icon-edit standalone-icon\"><span class=\"screenreader-only\">Edit this Question</span></i></a>\n\
               <a href=\"#\" class=\"delete_question_link no-hover\" title=\"Delete this Question\"><i class=\"icon-end standalone-icon\"><span class=\"screenreader-only\">Delete this Question</span></i></a>\n\
             </div>\n\
             <div style=\"display: none;\">\n\
               <span class=\"regrade_option\">{regrade_opt}</span>\n\
               <span class=\"regrade_disabled\">{regrade_dis}</span>\n\
               <span class=\"question_type\">{qtype}</span>\n\
               <span class=\"answer_selection_type\"></span>\n\
               <a href=\"/courses/{course_id}/quizzes/{}/questions/{qid}\" class=\"update_question_url\">&nbsp;</a>\n\
               <span class=\"assessment_question_id\">{aq_id}</span>\n\
             </div>\n\
             <div class=\"text\">\n\
               <div class=\"original_question_text\" style=\"display: none;\">\n\
                 <textarea disabled style=\"display: none;\" name=\"text_after_answers\" class=\"textarea_text_after_answers\">{}</textarea>\n\
                 <textarea disabled style=\"display: none;\" name=\"question_text\" class=\"textarea_question_text\">{}</textarea>\n\
               </div>\n\
               <div id=\"question_{qid}_question_text\" class=\"question_text user_content\">{}{}</div>\n\
               <div class=\"answers\">",
            quiz.id,
            html_escape(raw_text_after),
            html_escape(raw_qtext),
            if ua.and_then(|u| u.get("regrade_option")).is_some_and(|v| !matches!(v, Value::Null | Value::Bool(false))) {
                "<p class=\"ui-widget\">\n<div class=\"ui-state-warning ui-corner-all pad-box-micro text-center\">\n<i class=\"icon-warning\" aria-label=\"Warning\"></i>\n<strong>\nThis question has been regraded.\n</strong>\n</div>\n</p>\n"
            } else {
                ""
            },
            qtext_shown
        );

        let answers = q
            .get("answers")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        match qtype {
            "essay_question" => {
                let essay_html = if !ua_text.is_empty() {
                    crate::user_content::rewrite_html(ureq, ua_text, &uc).await?
                } else {
                    String::new()
                };
                out.push_str("<div>Your Answer:<div class=\"user_content quiz_response_text\">");
                out.push_str(&essay_html);
                out.push_str("</div></div><div class=\"answers_wrapper\"></div>");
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
            "fill_in_multiple_blanks_question" | "multiple_dropdowns_question" => {
                // The `multiple_sets` branch: one answer group per blank
                let original = val_str(q.get("original_question_text"));
                let source = if original.is_empty() { raw_qtext } else { original };
                let mut vars: Vec<String> = Vec::new();
                let mut rest = source;
                while let Some(i) = rest.find('[') {
                    let tail = &rest[i + 1..];
                    let Some(j) = tail.find(']') else { break };
                    let name = &tail[..j];
                    if !name.is_empty()
                        && name.chars().all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c))
                        && !vars.iter().any(|v| v == name)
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
                        if qtype == "multiple_dropdowns_question" {
                            let _ = write!(out, r#"<div class="answer_group"><b class="answer-group-heading">Answer {}:</b>"#, idx + 1);
                            let mut choice = u.clone();
                            if let Some(id) = aid {
                                choice.insert("answer_id".into(), Value::from(id));
                            } else {
                                choice.remove("answer_id");
                                out.push_str("<div class='answer selected_answer wrong_answer no_answer'>(You left this blank)</div>");
                            }
                            for a in group {
                                render_results_display_answer(
                                    &mut out, ureq, &uc, qid, qtype, q, a, Some(&choice),
                                    display_answer_show_corr, None, false,
                                ).await?;
                            }
                            out.push_str("</div>");
                            continue;
                        }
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
                            let comment = match m.as_object() {
                                Some(mobj) => comment_get_html(mobj, "comments")?.unwrap_or_default(),
                                None => String::new(),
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
                            let matched_id = matched.and_then(|m| val_i64(m.get("id")));
                            for a in &group {
                                render_results_display_answer(
                                    &mut out,
                                    ureq,
                                    &uc,
                                    qid,
                                    qtype,
                                    q,
                                    a,
                                    ua,
                                    display_answer_show_corr,
                                    matched_id,
                                    true,
                                )
                                .await?;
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
                    r#"<div><div class='{}'><div class="form-control text-box-question-holder"><input type="text" name="question_{qid}" value="{}" class="question_input" autocomplete='off' readonly="readonly" aria-label="Fill in the blank answer" /></div></div></div>"#,
                    ac.join(" "),
                    html_escape(ua_text)
                );
                if show_correct_answers && ua.is_some() {
                    out.push_str(r#"<div class="answers_wrapper">"#);
                    for a in answers {
                        render_results_display_answer(
                            &mut out,
                            ureq,
                            &uc,
                            qid,
                            qtype,
                            q,
                            a,
                            ua,
                            display_answer_show_corr,
                            None,
                            false,
                        )
                        .await?;
                    }
                    out.push_str("</div>");
                }
            }
            "numerical_question" | "calculated_question" => {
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
                    r#"<div><div class='{}'><div class="form-control numerical-question-holder"><input type="text" name="question_{qid}" value="{}" class="form-control__input question_input {input_cls}" autocomplete='off' readonly="readonly" aria-label="Numerical answer" /></div></div></div>"#,
                    ac.join(" "),
                    html_escape(ua_text)
                );
                if show_correct_answers && ua.is_some() {
                    out.push_str(r#"<div class="answers_wrapper">"#);
                    for a in answers {
                        render_results_display_answer(
                            &mut out,
                            ureq,
                            &uc,
                            qid,
                            qtype,
                            q,
                            a,
                            ua,
                            display_answer_show_corr,
                            None,
                            false,
                        )
                        .await?;
                    }
                    out.push_str("</div>");
                }
            }
            "multiple_choice_question" | "true_false_question" | "multiple_answers_question"
            | "missing_word_question" | "matching_question" => {
                out.push_str(r#"<div class="answers_wrapper">"#);
                for a in answers {
                    render_results_display_answer(
                        &mut out,
                        ureq,
                        &uc,
                        qid,
                        qtype,
                        q,
                        a,
                        ua,
                        display_answer_show_corr,
                        None,
                        false,
                    )
                    .await?;
                }
                out.push_str("</div>");
            }
            "text_only_question" => {
                out.push_str(r#"<div class="answers_wrapper"></div>"#);
            }
            _ => {}
        }

        out.push_str("</div><div class=\"after_answers\">");
        if qtype == "matching_question" && show_correct_answers {
            let mut extras = q.get("matches").and_then(Value::as_array).into_iter().flatten()
                .filter(|m| !answers.iter().any(|a| a.get("match_id") == m.get("match_id"))).peekable();
            if extras.peek().is_some() {
                out.push_str(r#"Other Incorrect Match Options:<ul class="matching_answer_incorrect_matches_list">"#);
                for m in extras {
                    let _ = write!(out, "<li>{}</li>", html_escape(val_str(m.get("right").or_else(|| m.get("text")))));
                }
                out.push_str("</ul>");
            }
        }
        out.push_str("</div></div>");

        // Question-level comments (`question_comment`)
        out.push_str(&render_question_comments(ua, q)?);

        // Additional comments textarea for teachers or existing comments (`comment_get(user_answer, :more_comments)`)
        let more_comments = match ua {
            Some(u) => comment_get_html(u, "more_comments")?.unwrap_or_default(),
            None => String::new(),
        };
        if !more_comments.trim().is_empty() || (editable && !is_text_only) {
            out.push_str(r#"<div class="quiz_comment">"#);
            if editable {
                let _ = write!(
                    out,
                    r#"<label for="question_comment_{qid}"><span style="font-size: 0.8em;">Additional Comments:</span></label>
<textarea id="question_comment_{qid}" name="question_comment_{qid}" style="display: block; width: auto; margin-left: 5px; margin-right: 5px; height: 50px;">{more_comments}</textarea>"#,
                );
            } else {
                out.push_str(&more_comments);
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
  <input id="fudge_points_entry" type="text" value="{fudge_display}" placeholder="--" autocomplete='off' />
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
    out.push_str("</div> <!-- #speed_update_scores || #update_scores --></div>"); // #update_scores, .quiz-submission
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
    let (parts, body) = req.into_parts();
    let original = parts.clone();
    let req = Request::from_parts(parts, body);
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        quizzes_history_page_inner(req, course, id, original, headers)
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
    original: axum::http::request::Parts,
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
    let visible = quiz_visible_to_user(pool, &quiz, &cp, Some(me), &q_ovs, &ov_students, &student_secs).await?;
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
            return quiz_not_found(&req, &shell, course_id, &headers, Before::Plain).await;
        };
        let Some(found) = qdb::find_quiz_submission(pool, Some(quiz.id), qsid, false).await? else {
            return quiz_not_found(&req, &shell, course_id, &headers, Before::Plain).await;
        };
        Some(found)
    } else {
        let target_uid = match req.params.get("user_id").filter(|s| !s.trim().is_empty()) {
            Some(s) => match parse_id(s)? {
                Some(u) => Some(u),
                None => None,
            },
            None => Some(me),
        };
        match target_uid {
            Some(uid) => qdb::find_quiz_submission_for_user(pool, quiz.id, uid, false).await?,
            None => None,
        }
    };

    // `@submission = nil if @submission&.settings_only?`; with none, nothing is graded
    // before the deleted-quiz and no-submission redirects
    let Some(current_sub) = sub_opt.filter(|s| !s.is_settings_only()) else {
        if quiz.is_deleted() {
            return redirect_with_flash(&req, &headers, &quizzes_url, "error", "That quiz has been deleted");
        }
        return redirect_with_flash(&req, &headers, &quiz_url, "notice", "There is no submission available for that user");
    };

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
    if submission_needs_grading_full(pool, course_id, &quiz, &current_sub, now, timer_autosubmit_disabled, false, false).await? {
        let qsid = current_sub.id;
        // write-safety: grades; Rails' rerun finds it graded
        super::submit::grade_outstanding(&req.ctx, &req.base_url(), &course_row, &quiz, current_sub, now).await?;
        current_sub = qdb::find_quiz_submission(pool, Some(quiz.id), qsid, false)
            .await?
            .ok_or(Fallback::AFTER_WRITE)?;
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
    let mut env = Map::new();
    env.insert(
        "GRADE_BY_QUESTION".into(),
        match grade_by_q_pref {
            Some(b) => Value::Bool(b),
            None => Value::Null,
        },
    );
    if !can_read_sub {
        return quiz_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            course_env.is_public.unwrap_or(false).then(|| course_env.name.clone().unwrap_or_default()),
            env,
        )
        .await;
    }

    // Check concluded-course restriction (`restrict_answers_for_concluded_course?`)
    let course_concluded = course_row.workflow_state == "completed"
        || course_env
            .conclude_at
            .is_some_and(|c| c <= now && course_env.restrict_enrollments_to_course_dates.unwrap_or(false))
        || course_env.term_end_at.is_some_and(|c| c <= now);
    let restricted_concluded = if course_concluded && !rights.review_grades {
        let account_chain = penv::account_chain_settings(pool, course_env.account_id).await?;
        account_inherited_bool(&account_chain, "restrict_quiz_questions", false)
    } else {
        false
    };

    ctx.configure_dates(&shell)?;

    let mut versions = load_submitted_attempts(pool, &current_sub).await?;
    versions.sort_by_key(|(v, _)| *v);
    let current_ver_num = qdb::version_number(pool, "Quizzes::QuizSubmission", current_sub.id)
        .await?
        .max(versions.last().map(|(n, _)| *n).unwrap_or(0));

    let (active_sub, active_ver_num, ver_label) =
        if let Some(raw_v) = req.params.get("version").filter(|s| !s.trim().is_empty()) {
            let req_v = crate::api::paginate::ruby_to_i(raw_v);
            let Some(found) = versions.iter().find(|(n, _)| *n >= req_v) else {
                return Box::pin(quiz_not_found(&req, &shell, course_id, &headers, Before::Plain)).await;
            };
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
                let post_manually = match quiz.assignment_id {
                    Some(aid) => canvas_db::speedgrader_rows::assignment_post_manually(pool, course_id, aid).await?,
                    None => false,
                };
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
        format!("Logged Out User {}", req.params.get("u_index").unwrap_or_default())
    };
    let user_name = if hide_student_name || (quiz.is_survey() && quiz.anonymous_submissions) {
        "Student".to_string()
    } else {
        raw_sub_user_name.clone()
    };

    let headers = req.params.get("headless").is_none();
    let origin = &shell.base_url;
    let display_title = quiz_display_title(&quiz, None);
    let results_visible = !restricted_concluded && results_visible_for_user(&quiz, &current_sub, rights.review_grades);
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
        // The changed-points explanation for graders reads @submission.user.name.
        // A logged-out attempt has no User, even with hide_student_name.
        if rights.grade && results_visible && active_sub.user_id.is_none()
            && matches!((active_sub.quiz_points_possible, quiz.points_possible), (Some(a), Some(b)) if a != b)
        {
            let action = crate::rescue::Action {
                controller: "quizzes/quizzes", action: "history",
                path_params: &[("course_id", &raw_course), ("quiz_id", &raw_quiz)],
                format_json: false, context: Some(("Course", course_id)),
            };
            let raised = crate::rescue::Raised {
                class: "ActionView::Template::Error",
                message: "undefined method 'name' for nil caused by undefined method 'name' for nil",
            };
            let facts = crate::rescue::RequestFacts::new(&original);
            crate::rescue::log_only(&req.ctx, &facts, &action, &raised).await?;
            // The streamed template has already started. Rendering the
            // error layout raises again when it tries to set a body class.
            if let Some(rc) = original.extensions.get::<crate::request_context::RequestContext>() {
                rc.store_request_meta(original.method.as_str(), original.uri.path());
                rc.add_meta("t", "Course");
                rc.add_meta("i", course_id);
            }
            let layout = r#"call add_body_class for ["full-width"] in the controller when using streaming templates"#;
            let message = format!("{layout} caused by {layout} caused by {}", raised.message);
            crate::api::error_report::capture(&req.ctx, &original, raised.class, &message, vec![], None)
                .await.map_err(Fallback::after_write)?;
            use axum::response::IntoResponse;
            return Ok((axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                [(axum::http::header::CONTENT_TYPE, "text/html")], "").into_response());
        }
        let qs_attachments = qdb::quiz_submission_attachments(pool, active_sub.id).await?;
        let ureq = crate::user_content::Req {
            ctx: &req.ctx,
            origin,
            no_verifiers: req.params.get("no_verifiers").is_some(),
        };
        let sub_html = render_quiz_submission_results_html(
            &ureq,
            Some(me),
            cp.course_is_public,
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
        )
        .await?;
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
                "<p>Here&#39;s the latest {kind} results for {}. You can modify the points for any question and add more comments, then click &quot;Update Scores&quot; at the bottom of the page.</p>",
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
            let uid_qs = if active_sub.user_id != Some(me) {
                format!("&amp;user_id={}", active_sub.user_id.map(|id| id.to_string()).unwrap_or_default())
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
            r#"</div><a href="/courses/{course_id}/quizzes/{}" class='no-hover icon-arrow-left'> {}</a></div>"#,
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
    let page = ctx.page_k5_mode(&shell, Page {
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
    me: Option<i64>,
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
                "/courses/{course_id}/quizzes/{}/history?user_id={uid}&amp;version={version_number}",
                quiz.id
            ),
            None => format!(
                "/courses/{course_id}/quizzes/{}/history?version={version_number}",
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

/// `form_tag`'s token input, emitted while forgery protection is on.
pub(super) fn csrf_input(req: &Req, masked: &str) -> String {
    if req.ctx.csrf.protect {
        format!("\n  <input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />", html_escape(masked))
    } else {
        String::new()
    }
}
