//! Classic Quiz web write routes (`Quizzes::QuizzesController` & `QuizSubmissionsController`):
//! - `POST /courses/{course_id}/quizzes` (`Quizzes::QuizzesController#create`)
//! - `POST/PUT /courses/{course_id}/quizzes/{id}` (`Quizzes::QuizzesController#update` & `#destroy`)
//! - `POST /courses/{course_id}/quizzes/publish` (`Quizzes::QuizzesController#publish`)
//! - `POST /courses/{course_id}/quizzes/unpublish` (`Quizzes::QuizzesController#unpublish`)
//! - `POST /courses/{course_id}/quizzes/{quiz_id}/extensions/{user_id}` (`QuizSubmissionsController#extensions`)
//!
//! Security: every handler enforces full Canvas quiz/course/submission authorization
//! before any write, checks Content-Type before reading `_method` tunneling, enforces
//! non-section-limited `manage_grades` + visible student check on extensions, and uses
//! `crate::redirect::found`.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::http::header::{ACCEPT, CONTENT_TYPE};
use axum::response::Response;
use canvas_core::yaml;
use canvas_db::quizzes_store::{
    self as qdb, AssignmentArRow, AssignmentGroupArRow, QuizGroupRow, QuizQuestionRow, QuizRow,
    QuizSubmissionRow,
};
use chrono::{NaiveDateTime, TimeDelta, Timelike};
use serde_json::{Map, Value, json};

use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, ruby_array,
    unauthorized,
};
use super::common::{
    decode_yaml_json, eval_course_perms, eval_quiz_rights, fmt_time, json_to_yaml,
    load_course_perm, load_observer_context, parse_id,
};
use super::index_page;
use super::quizzes_api::{parse_quiz_datetime_in, parse_quiz_due_or_lock_at, valid_ip_filter};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::redirect;

pub(super) fn wants_json(accept: Option<&str>, is_xhr: bool) -> bool {
    if let Some(a) = accept.filter(|a| is_xhr || !crate::api::format::browser_like_accept(a)) {
        let lower = a.to_ascii_lowercase();
        if lower.contains("application/json") || lower.contains("+json") {
            return true;
        }
        if lower.contains("text/html") {
            return false;
        }
    }
    is_xhr
}

fn add_web_no_store(mut resp: Response, is_xhr: bool) -> Response {
    if !is_xhr && resp.status().is_success() {
        resp.headers_mut().insert(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        );
        resp.headers_mut().insert(
            axum::http::header::PRAGMA,
            axum::http::HeaderValue::from_static("no-cache"),
        );
    }
    resp
}

fn param_bool_opt(h: &indexmap::IndexMap<String, Param>, key: &str) -> Option<bool> {
    h.get(key).and_then(|p| match p {
        Param::Bool(b) => Some(*b),
        Param::Str(s) | Param::Num(s) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                Some(matches!(t, "1" | "true" | "t" | "yes" | "on"))
            }
        }
        _ => None,
    })
}

fn param_str_opt(h: &indexmap::IndexMap<String, Param>, key: &str) -> Option<String> {
    h.get(key).and_then(|p| match p {
        Param::Str(s) | Param::Num(s) => Some(s.clone()),
        Param::Bool(b) => Some(b.to_string()),
        Param::Null => Some(String::new()),
        _ => None,
    })
}

fn param_truthy(p: Option<&Param>) -> bool {
    match p {
        None | Some(Param::Null) | Some(Param::Bool(false)) => false,
        Some(Param::Bool(true)) => true,
        Some(Param::Str(s) | Param::Num(s)) => {
            let t = s.trim();
            !t.is_empty() && !matches!(t, "0" | "false" | "f" | "no" | "off")
        }
        _ => true,
    }
}

fn is_empty_overrides_param(p: Option<&Param>) -> bool {
    match p {
        None | Some(Param::Null) | Some(Param::Bool(false)) => true,
        Some(Param::List(v)) => v.is_empty(),
        Some(Param::Hash(m)) => m.is_empty(),
        Some(Param::Str(s)) => matches!(s.trim(), "" | "[]" | "false" | "null"),
        _ => false,
    }
}

fn opt_f64_json(v: Option<f64>) -> Value {
    match v {
        Some(f) => serde_json::Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        None => Value::Null,
    }
}

fn opt_i64_json(v: Option<i64>) -> Value {
    v.map(|n| Value::Number(n.into())).unwrap_or(Value::Null)
}

fn opt_i32_json(v: Option<i32>) -> Value {
    v.map(|n| Value::Number(n.into())).unwrap_or(Value::Null)
}

fn opt_str_json(v: &Option<String>) -> Value {
    v.clone().map(Value::String).unwrap_or(Value::Null)
}

fn opt_bool_json(v: Option<bool>) -> Value {
    v.map(Value::Bool).unwrap_or(Value::Null)
}

// ============================================================================
// ActiveRecord `as_json` serializers
// ============================================================================

fn serialize_assignment_group_ar(ag: &AssignmentGroupArRow) -> Result<Value, Fallback> {
    let rules = match ag.rules.as_deref() {
        Some(s) if !s.is_empty() => decode_yaml_json(Some(s))?.unwrap_or(Value::Null),
        _ => Value::Null,
    };
    let integration_data = match ag.integration_data.as_deref() {
        Some(s) if !s.is_empty() => {
            decode_yaml_json(Some(s))?.unwrap_or_else(|| Value::Object(Map::new()))
        }
        _ => Value::Object(Map::new()),
    };
    let mut m = Map::new();
    m.insert("id".into(), json!(ag.id));
    m.insert("name".into(), opt_str_json(&ag.name));
    m.insert("rules".into(), rules);
    m.insert(
        "default_assignment_name".into(),
        opt_str_json(&ag.default_assignment_name),
    );
    m.insert("position".into(), opt_i32_json(ag.position));
    m.insert(
        "assignment_weighting_scheme".into(),
        opt_str_json(&ag.assignment_weighting_scheme),
    );
    m.insert("group_weight".into(), opt_f64_json(ag.group_weight));
    m.insert("context_id".into(), json!(ag.context_id));
    m.insert("context_type".into(), json!(ag.context_type));
    m.insert("workflow_state".into(), json!(ag.workflow_state));
    m.insert("created_at".into(), fmt_time(Some(ag.created_at)));
    m.insert("updated_at".into(), fmt_time(Some(ag.updated_at)));
    m.insert("cloned_item_id".into(), opt_i64_json(ag.cloned_item_id));
    m.insert("context_code".into(), opt_str_json(&ag.context_code));
    m.insert("migration_id".into(), opt_str_json(&ag.migration_id));
    m.insert("sis_source_id".into(), opt_str_json(&ag.sis_source_id));
    m.insert("integration_data".into(), integration_data);
    m.insert("root_account_id".into(), opt_i64_json(ag.root_account_id));
    Ok(json!({ "assignment_group": Value::Object(m) }))
}

fn serialize_assignment_ar(
    a: &AssignmentArRow,
    ag: Option<&AssignmentGroupArRow>,
) -> Result<Value, Fallback> {
    let allowed_extensions = match a.allowed_extensions.as_deref() {
        Some(s) if !s.is_empty() => decode_yaml_json(Some(s))?.unwrap_or_else(|| json!([])),
        _ => json!([]),
    };
    let turnitin_settings = match a.turnitin_settings.as_deref() {
        Some(s) if !s.is_empty() => decode_yaml_json(Some(s))?.unwrap_or_else(|| {
            json!({
                "originality_report_visibility": "immediate",
                "s_paper_check": "1",
                "internet_check": "1",
                "journal_check": "1",
                "exclude_biblio": "1",
                "exclude_quoted": "1",
                "exclude_type": "0",
                "exclude_value": "",
                "submit_papers_to": "1"
            })
        }),
        _ => json!({
            "originality_report_visibility": "immediate",
            "s_paper_check": "1",
            "internet_check": "1",
            "journal_check": "1",
            "exclude_biblio": "1",
            "exclude_quoted": "1",
            "exclude_type": "0",
            "exclude_value": "",
            "submit_papers_to": "1"
        }),
    };
    let integration_data = match a.integration_data.as_deref() {
        Some(s) if !s.is_empty() => {
            decode_yaml_json(Some(s))?.unwrap_or_else(|| Value::Object(Map::new()))
        }
        _ => Value::Object(Map::new()),
    };
    let mut m = Map::new();
    m.insert("id".into(), json!(a.id));
    m.insert("title".into(), opt_str_json(&a.title));
    m.insert("description".into(), opt_str_json(&a.description));
    m.insert("due_at".into(), fmt_time(a.due_at));
    m.insert("unlock_at".into(), fmt_time(a.unlock_at));
    m.insert("lock_at".into(), fmt_time(a.lock_at));
    m.insert("points_possible".into(), opt_f64_json(a.points_possible));
    m.insert("min_score".into(), opt_f64_json(a.min_score));
    m.insert("max_score".into(), opt_f64_json(a.max_score));
    m.insert("mastery_score".into(), opt_f64_json(a.mastery_score));
    m.insert("grading_type".into(), opt_str_json(&a.grading_type));
    m.insert("submission_types".into(), opt_str_json(&a.submission_types));
    m.insert("workflow_state".into(), json!(a.workflow_state));
    m.insert("context_id".into(), json!(a.context_id));
    m.insert("context_type".into(), json!(a.context_type));
    m.insert("assignment_group_id".into(), opt_i64_json(a.assignment_group_id));
    m.insert("grading_standard_id".into(), opt_i64_json(a.grading_standard_id));
    m.insert("created_at".into(), fmt_time(a.created_at));
    m.insert("updated_at".into(), fmt_time(a.updated_at));
    m.insert(
        "submissions_downloads".into(),
        opt_i32_json(a.submissions_downloads),
    );
    m.insert("peer_review_count".into(), opt_i32_json(a.peer_review_count));
    m.insert("peer_reviews_due_at".into(), fmt_time(a.peer_reviews_due_at));
    m.insert("peer_reviews_assigned".into(), json!(a.peer_reviews_assigned));
    m.insert("peer_reviews".into(), json!(a.peer_reviews));
    m.insert("automatic_peer_reviews".into(), json!(a.automatic_peer_reviews));
    m.insert("all_day".into(), json!(a.all_day));
    m.insert(
        "all_day_date".into(),
        a.all_day_date
            .map(|d| Value::String(d.format("%Y-%m-%d").to_string()))
            .unwrap_or(Value::Null),
    );
    m.insert("could_be_locked".into(), json!(a.could_be_locked));
    m.insert("cloned_item_id".into(), opt_i64_json(a.cloned_item_id));
    m.insert("position".into(), opt_i32_json(a.position));
    m.insert("migration_id".into(), opt_str_json(&a.migration_id));
    m.insert(
        "grade_group_students_individually".into(),
        json!(a.grade_group_students_individually),
    );
    m.insert(
        "anonymous_peer_reviews".into(),
        json!(a.anonymous_peer_reviews),
    );
    m.insert(
        "time_zone_edited".into(),
        Value::String(a.time_zone_edited.clone().unwrap_or_default()),
    );
    m.insert("turnitin_enabled".into(), json!(a.turnitin_enabled));
    m.insert("allowed_extensions".into(), allowed_extensions);
    m.insert("turnitin_settings".into(), turnitin_settings);
    m.insert("muted".into(), json!(a.muted));
    m.insert("group_category_id".into(), opt_i64_json(a.group_category_id));
    m.insert("freeze_on_copy".into(), json!(a.freeze_on_copy));
    m.insert("copied".into(), json!(a.copied));
    m.insert(
        "only_visible_to_overrides".into(),
        json!(a.only_visible_to_overrides),
    );
    m.insert("post_to_sis".into(), json!(a.post_to_sis));
    m.insert("integration_id".into(), opt_str_json(&a.integration_id));
    m.insert("integration_data".into(), integration_data);
    m.insert("turnitin_id".into(), opt_i64_json(a.turnitin_id));
    m.insert("moderated_grading".into(), json!(a.moderated_grading));
    m.insert("grades_published_at".into(), fmt_time(a.grades_published_at));
    m.insert("omit_from_final_grade".into(), json!(a.omit_from_final_grade));
    m.insert("vericite_enabled".into(), json!(a.vericite_enabled));
    m.insert(
        "intra_group_peer_reviews".into(),
        json!(a.intra_group_peer_reviews),
    );
    m.insert("lti_context_id".into(), opt_str_json(&a.lti_context_id));
    m.insert(
        "anonymous_instructor_annotations".into(),
        json!(a.anonymous_instructor_annotations),
    );
    m.insert("duplicate_of_id".into(), opt_i64_json(a.duplicate_of_id));
    m.insert("anonymous_grading".into(), opt_bool_json(a.anonymous_grading));
    m.insert(
        "graders_anonymous_to_graders".into(),
        opt_bool_json(a.graders_anonymous_to_graders),
    );
    m.insert("grader_count".into(), opt_i32_json(a.grader_count));
    m.insert(
        "grader_comments_visible_to_graders".into(),
        opt_bool_json(a.grader_comments_visible_to_graders),
    );
    m.insert("grader_section_id".into(), opt_i64_json(a.grader_section_id));
    m.insert("final_grader_id".into(), opt_i64_json(a.final_grader_id));
    m.insert(
        "grader_names_visible_to_final_grader".into(),
        opt_bool_json(a.grader_names_visible_to_final_grader),
    );
    m.insert(
        "duplication_started_at".into(),
        fmt_time(a.duplication_started_at),
    );
    m.insert(
        "importing_started_at".into(),
        fmt_time(a.importing_started_at),
    );
    m.insert("allowed_attempts".into(), opt_i32_json(a.allowed_attempts));
    m.insert("root_account_id".into(), json!(a.root_account_id));
    m.insert("sis_source_id".into(), opt_str_json(&a.sis_source_id));
    m.insert("migrate_from_id".into(), opt_i64_json(a.migrate_from_id));
    let settings_val = a
        .settings
        .as_deref()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or(Value::Null);
    m.insert("settings".into(), settings_val);
    m.insert(
        "annotatable_attachment_id".into(),
        opt_i64_json(a.annotatable_attachment_id),
    );
    m.insert("important_dates".into(), json!(a.important_dates));
    m.insert("hide_in_gradebook".into(), json!(a.hide_in_gradebook));
    m.insert("ab_guid".into(), json!(a.ab_guid));
    m.insert(
        "parent_assignment_id".into(),
        opt_i64_json(a.parent_assignment_id),
    );
    m.insert(
        "sub_assignment_tag".into(),
        opt_str_json(&a.sub_assignment_tag),
    );
    m.insert("has_sub_assignments".into(), json!(a.has_sub_assignments));
    m.insert(
        "rubric_self_assessment_enabled".into(),
        json!(a.rubric_self_assessment_enabled),
    );
    m.insert("suppress_assignment".into(), json!(a.suppress_assignment));
    m.insert(
        "peer_review_submission_required".into(),
        json!(a.peer_review_submission_required),
    );
    m.insert(
        "peer_review_across_sections".into(),
        json!(a.peer_review_across_sections),
    );
    m.insert("lti_resource_link_custom_params".into(), Value::Null);
    m.insert("lti_resource_link_lookup_uuid".into(), Value::Null);
    m.insert("lti_resource_link_url".into(), Value::Null);
    m.insert("lti_resource_link_title".into(), Value::Null);
    m.insert("line_item_resource_id".into(), Value::Null);
    m.insert("line_item_tag".into(), Value::Null);
    if let Some(grp) = ag {
        m.insert("assignment_group".into(), serialize_assignment_group_ar(grp)?);
    } else {
        m.insert("assignment_group".into(), Value::Null);
    }
    Ok(json!({ "assignment": Value::Object(m) }))
}

async fn serialize_quiz_ar_json(
    pool: &canvas_db::PgPool,
    quiz: &QuizRow,
) -> Result<Value, Fallback> {
    let mut m = quiz_ar_attributes(quiz)?;
    if let Some(aid) = quiz.assignment_id {
        if let Some(asg) = qdb::find_assignment_ar(pool, aid).await? {
            let ag = match asg.assignment_group_id {
                Some(gid) => qdb::find_assignment_group_ar(pool, gid).await?,
                None => None,
            };
            m.insert("assignment".into(), serialize_assignment_ar(&asg, ag.as_ref())?);
        }
    }

    Ok(json!({ "quiz": Value::Object(m) }))
}

/// `Quizzes::Quiz#as_json` attributes in column order, `access_code` left out.
pub(super) fn quiz_ar_attributes(quiz: &QuizRow) -> Result<Map<String, Value>, Fallback> {
    let quiz_data = match quiz.quiz_data.as_deref() {
        Some(s) if !s.is_empty() => decode_yaml_json(Some(s))?.unwrap_or(Value::Null),
        _ => Value::Null,
    };
    let mut m = Map::new();
    m.insert("id".into(), json!(quiz.id));
    m.insert("title".into(), opt_str_json(&quiz.title));
    m.insert("description".into(), opt_str_json(&quiz.description));
    m.insert("quiz_data".into(), quiz_data);
    m.insert("points_possible".into(), opt_f64_json(quiz.points_possible));
    m.insert("context_id".into(), json!(quiz.context_id));
    m.insert("context_type".into(), json!(quiz.context_type));
    m.insert("assignment_id".into(), opt_i64_json(quiz.assignment_id));
    m.insert("workflow_state".into(), json!(quiz.workflow_state));
    m.insert("shuffle_answers".into(), json!(quiz.shuffle_answers));
    m.insert("show_correct_answers".into(), json!(quiz.show_correct_answers));
    m.insert("time_limit".into(), opt_i32_json(quiz.time_limit));
    m.insert("allowed_attempts".into(), opt_i32_json(quiz.allowed_attempts));
    m.insert("scoring_policy".into(), opt_str_json(&quiz.scoring_policy));
    m.insert("quiz_type".into(), opt_str_json(&quiz.quiz_type));
    m.insert("created_at".into(), fmt_time(Some(quiz.created_at)));
    m.insert("updated_at".into(), fmt_time(Some(quiz.updated_at)));
    m.insert("lock_at".into(), fmt_time(quiz.lock_at));
    m.insert("unlock_at".into(), fmt_time(quiz.unlock_at));
    m.insert("deleted_at".into(), fmt_time(quiz.deleted_at));
    m.insert("could_be_locked".into(), json!(quiz.could_be_locked));
    m.insert("cloned_item_id".into(), opt_i64_json(quiz.cloned_item_id));
    // Note: Quiz#as_json intentionally omits `access_code` (Rails excludes secret attrs).
    m.insert("migration_id".into(), opt_str_json(&quiz.migration_id));
    m.insert(
        "unpublished_question_count".into(),
        opt_i32_json(quiz.unpublished_question_count),
    );
    m.insert("due_at".into(), fmt_time(quiz.due_at));
    m.insert("question_count".into(), opt_i32_json(quiz.question_count));
    m.insert("last_assignment_id".into(), opt_i64_json(quiz.last_assignment_id));
    m.insert("published_at".into(), fmt_time(quiz.published_at));
    m.insert("last_edited_at".into(), fmt_time(quiz.last_edited_at));
    m.insert(
        "anonymous_submissions".into(),
        json!(quiz.anonymous_submissions),
    );
    m.insert(
        "assignment_group_id".into(),
        opt_i64_json(quiz.assignment_group_id),
    );
    m.insert("hide_results".into(), opt_str_json(&quiz.hide_results));
    m.insert("ip_filter".into(), opt_str_json(&quiz.ip_filter));
    m.insert(
        "require_lockdown_browser".into(),
        json!(quiz.require_lockdown_browser),
    );
    m.insert(
        "require_lockdown_browser_for_results".into(),
        json!(quiz.require_lockdown_browser_for_results),
    );
    m.insert(
        "one_question_at_a_time".into(),
        json!(quiz.one_question_at_a_time),
    );
    m.insert("cant_go_back".into(), json!(quiz.cant_go_back));
    m.insert(
        "show_correct_answers_at".into(),
        fmt_time(quiz.show_correct_answers_at),
    );
    m.insert(
        "hide_correct_answers_at".into(),
        fmt_time(quiz.hide_correct_answers_at),
    );
    m.insert(
        "require_lockdown_browser_monitor".into(),
        json!(quiz.require_lockdown_browser_monitor),
    );
    m.insert(
        "lockdown_browser_monitor_data".into(),
        opt_str_json(&quiz.lockdown_browser_monitor_data),
    );
    m.insert(
        "only_visible_to_overrides".into(),
        json!(quiz.only_visible_to_overrides),
    );
    m.insert("one_time_results".into(), json!(quiz.one_time_results));
    m.insert(
        "show_correct_answers_last_attempt".into(),
        json!(quiz.show_correct_answers_last_attempt),
    );
    m.insert("root_account_id".into(), opt_i64_json(quiz.root_account_id));
    m.insert(
        "disable_timer_autosubmission".into(),
        json!(quiz.disable_timer_autosubmission),
    );
    Ok(m)
}

fn finished_in_words(
    started_at: Option<NaiveDateTime>,
    finished_at: Option<NaiveDateTime>,
) -> Value {
    let (Some(s), Some(f)) = (started_at, finished_at) else {
        return Value::Null;
    };
    let secs = (f - s).num_seconds().abs();
    let mins = (secs + 30) / 60;
    let text = match mins {
        0 => "less than a minute".to_string(),
        1 => "1 minute".to_string(),
        2..=44 => format!("{mins} minutes"),
        45..=89 => "about 1 hour".to_string(),
        90..=1439 => format!("about {} hours", (mins + 30) / 60),
        1440..=2519 => "1 day".to_string(),
        _ => format!("{} days", (mins + 720) / 1440),
    };
    Value::String(text)
}

pub(super) fn serialize_qs_extension_json(
    quiz: &QuizRow,
    sub: &QuizSubmissionRow,
    now: NaiveDateTime,
) -> Result<Value, Fallback> {
    let submission_data = match sub.submission_data.as_deref() {
        Some(s) if !s.is_empty() => decode_yaml_json(Some(s))?.unwrap_or(Value::Null),
        _ => Value::Null,
    };
    let quiz_data = match sub.quiz_data.as_deref() {
        Some(s) if !s.is_empty() => decode_yaml_json(Some(s))?.unwrap_or(Value::Null),
        _ => Value::Null,
    };
    let extendable = sub.workflow_state == "untaken"
        && quiz.time_limit.is_some()
        && sub
            .end_at
            .is_some_and(|e| e + TimeDelta::hours(1) > now);
    let allowed = quiz.allowed_attempts.unwrap_or(1);
    let attempts_left = if allowed < 0 {
        -1
    } else {
        (allowed - sub.attempt.unwrap_or(0) + sub.extra_attempts.unwrap_or(0)).max(0)
    };

    let mut m = Map::new();
    m.insert("id".into(), json!(sub.id));
    m.insert("quiz_id".into(), json!(sub.quiz_id));
    m.insert("quiz_version".into(), opt_i32_json(sub.quiz_version));
    m.insert("user_id".into(), opt_i64_json(sub.user_id));
    m.insert("submission_data".into(), submission_data);
    m.insert("submission_id".into(), opt_i64_json(sub.submission_id));
    m.insert("score".into(), opt_f64_json(sub.score));
    m.insert("kept_score".into(), opt_f64_json(sub.kept_score));
    m.insert("quiz_data".into(), quiz_data);
    m.insert("started_at".into(), fmt_time(sub.started_at));
    m.insert("end_at".into(), fmt_time(sub.end_at));
    m.insert("finished_at".into(), fmt_time(sub.finished_at));
    m.insert("attempt".into(), opt_i32_json(sub.attempt));
    m.insert("workflow_state".into(), json!(sub.workflow_state));
    m.insert("created_at".into(), fmt_time(Some(sub.created_at)));
    m.insert("updated_at".into(), fmt_time(Some(sub.updated_at)));
    m.insert("fudge_points".into(), opt_f64_json(sub.fudge_points));
    m.insert(
        "quiz_points_possible".into(),
        opt_f64_json(sub.quiz_points_possible),
    );
    m.insert("extra_attempts".into(), opt_i32_json(sub.extra_attempts));
    m.insert(
        "temporary_user_code".into(),
        opt_str_json(&sub.temporary_user_code),
    );
    m.insert("extra_time".into(), opt_i32_json(sub.extra_time));
    m.insert("manually_unlocked".into(), opt_bool_json(sub.manually_unlocked));
    m.insert("manually_scored".into(), opt_bool_json(sub.manually_scored));
    m.insert(
        "validation_token".into(),
        opt_str_json(&sub.validation_token),
    );
    m.insert(
        "score_before_regrade".into(),
        opt_f64_json(sub.score_before_regrade),
    );
    m.insert("was_preview".into(), opt_bool_json(sub.was_preview));
    m.insert("has_seen_results".into(), opt_bool_json(sub.has_seen_results));
    m.insert(
        "question_references_fixed".into(),
        opt_bool_json(sub.question_references_fixed),
    );
    m.insert("root_account_id".into(), opt_i64_json(sub.root_account_id));
    m.insert("extendable?".into(), json!(extendable));
    m.insert(
        "finished_in_words".into(),
        finished_in_words(sub.started_at, sub.finished_at),
    );
    m.insert("attempts_left".into(), json!(attempts_left));
    Ok(Value::Object(m))
}

// ============================================================================
// Quiz `generate_quiz_data` helper (matches `Quizzes::Quiz#generate_quiz_data`)
// ============================================================================

pub(super) fn quiz_question_data_value(qq: &QuizQuestionRow) -> Result<Map<String, Value>, Fallback> {
    let mut obj = match decode_yaml_json(qq.question_data.as_deref())? {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    obj.insert("id".into(), json!(qq.id));
    obj.insert(
        "assessment_question_id".into(),
        opt_i64_json(qq.assessment_question_id),
    );
    let qname_blank = obj
        .get("question_name")
        .and_then(Value::as_str)
        .is_none_or(|s| s.trim().is_empty());
    if qname_blank {
        obj.insert("question_name".into(), json!("Question"));
    }
    obj.insert("position".into(), json!(qq.position.unwrap_or(0)));
    Ok(obj)
}

fn quiz_group_data_value(
    grp: &QuizGroupRow,
    group_questions: &[&QuizQuestionRow],
) -> Result<Map<String, Value>, Fallback> {
    let mut m = Map::new();
    m.insert("id".into(), json!(grp.id));
    m.insert("quiz_id".into(), json!(grp.quiz_id));
    m.insert("name".into(), opt_str_json(&grp.name));
    m.insert("pick_count".into(), opt_i32_json(grp.pick_count));
    m.insert("question_points".into(), opt_f64_json(grp.question_points));
    m.insert("position".into(), json!(grp.position.unwrap_or(0)));
    m.insert(
        "assessment_question_bank_id".into(),
        opt_i64_json(grp.assessment_question_bank_id),
    );
    m.insert("migration_id".into(), opt_str_json(&grp.migration_id));
    m.insert("entry_type".into(), json!("quiz_group"));
    let mut q_vals = Vec::new();
    if grp.assessment_question_bank_id.is_none() {
        let mut sorted: Vec<&QuizQuestionRow> = group_questions.to_vec();
        sorted.sort_by_key(|q| (q.position.is_none(), q.position.unwrap_or(0), q.id));
        for qq in sorted {
            q_vals.push(Value::Object(quiz_question_data_value(qq)?));
        }
    }
    m.insert("questions".into(), Value::Array(q_vals));
    Ok(m)
}

/// Build `quiz_data` YAML, `points_possible`, and `question_count` from active questions & groups.
pub(crate) async fn build_quiz_data_for_publish(
    pool: &canvas_db::PgPool,
    quiz: &QuizRow,
    now: NaiveDateTime,
) -> Result<(String, Option<f64>, i32), Fallback> {
    build_quiz_data_for_publish_in(pool, quiz, now, &crate::routes::calendar::tz::CalTz::utc()).await
}

pub(crate) async fn build_quiz_data_for_publish_in(
    pool: &canvas_db::PgPool,
    quiz: &QuizRow,
    now: NaiveDateTime,
    zone: &crate::routes::calendar::tz::CalTz,
) -> Result<(String, Option<f64>, i32), Fallback> {
    let questions = qdb::list_active_quiz_questions(pool, quiz.id).await?;
    let groups = qdb::list_quiz_groups(pool, quiz.id).await?;

    enum RootItem<'a> {
        Question(&'a QuizQuestionRow),
        Group(&'a QuizGroupRow),
    }
    let mut items: Vec<(bool, i32, i64, RootItem<'_>)> = Vec::new();
    for qq in &questions {
        if qq.quiz_group_id.is_none() {
            items.push((qq.position.is_none(), qq.position.unwrap_or(0), qq.id, RootItem::Question(qq)));
        }
    }
    for grp in &groups {
        items.push((grp.position.is_none(), grp.position.unwrap_or(0), grp.id, RootItem::Group(grp)));
    }
    items.sort_by_key(|(is_none, pos, id, _)| (*is_none, *pos, *id));

    let pub_ts = fmt_time(Some(now));
    let mut entries: Vec<Value> = Vec::with_capacity(items.len());
    let mut points_sum: f64 = 0.0;
    let mut q_count: i32 = 0;

    for (_, _, _, item) in items {
        match item {
            RootItem::Question(qq) => {
                let mut m = quiz_question_data_value(qq)?;
                let qtype = m.get("question_type").and_then(Value::as_str).unwrap_or("");
                if qtype != "text_only_question" {
                    q_count += 1;
                    let pts = m
                        .get("points_possible")
                        .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                        .unwrap_or(0.0);
                    points_sum += pts;
                }
                m.insert("published_at".into(), pub_ts.clone());
                entries.push(Value::Object(m));
            }
            RootItem::Group(grp) => {
                let gqs: Vec<&QuizQuestionRow> = questions
                    .iter()
                    .filter(|q| q.quiz_group_id == Some(grp.id))
                    .collect();
                let mut m = quiz_group_data_value(grp, &gqs)?;
                let pick = grp.pick_count.unwrap_or(0);
                q_count += pick;
                points_sum += f64::from(pick) * grp.question_points.unwrap_or(0.0);
                m.insert("published_at".into(), pub_ts.clone());
                entries.push(Value::Object(m));
            }
        }
    }

    let pts = if quiz.is_survey() {
        quiz.points_possible
    } else {
        Some(points_sum.max(0.0))
    };
    // `generate_quiz_data`: one `Time.zone.now` shared by every root entry
    let mut y = json_to_yaml(&Value::Array(entries));
    if let yaml::Value::Array(items) = &mut y {
        for e in items {
            if let yaml::Value::Hash(kv) | yaml::Value::HashWithIndifferentAccess(kv) = e {
                for (k, v) in kv.iter_mut() {
                    if matches!(k, yaml::Value::Str(x) if x == "published_at") {
                        *v = super::common::time_with_zone_in(zone, now);
                    }
                }
            }
        }
    }
    let yaml_str = super::common::psych_anchor_published_at(&yaml::encode(&y));
    Ok((yaml_str, pts, q_count))
}

// ============================================================================
// POST /courses/{course_id}/quizzes (`Quizzes::QuizzesController#create`)
// ============================================================================

pub async fn classic_quizzes_create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let is_xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    api::serve_json(app, req, move |call| {
        classic_quizzes_create_action(call, course_id, lang, is_xhr)
    })
    .await
}

async fn classic_quizzes_create_action(
    call: Call,
    raw_course_id: String,
    lang: Option<String>,
    is_xhr: bool,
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

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    if !cp.manage_assignments_add {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let qhash = match call.params.value("quiz") {
        Some(Param::Hash(h)) => h,
        None => {
            static EMPTY: std::sync::OnceLock<indexmap::IndexMap<String, Param>> =
                std::sync::OnceLock::new();
            EMPTY.get_or_init(indexmap::IndexMap::new)
        }
        _ => {
            // `get_quiz_params` raises on non-hash -> `rescue => render json: @quiz.errors, status: :bad_request`
            return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({})));
        }
    };
    let mut title = match param_str_opt(qhash, "title") {
        Some(t) if t == "undefined" || t.is_empty() => "New Quiz".to_string(),
        Some(t) => t,
        None => "New Quiz".to_string(),
    };
    let description = match param_str_opt(qhash, "description") {
        Some(d) => {
            let processed = crate::user_content::process_incoming(&crate::user_content::Req::from(&call), &d).await?;
            Some(crate::user_content::sanitize(&processed)?)
        }
        None => None,
    };
    let quiz_type = match param_str_opt(qhash, "quiz_type").as_deref() {
        None | Some("") => "assignment".to_string(),
        Some(qt @ ("assignment" | "practice_quiz" | "survey" | "graded_survey")) => {
            qt.to_string()
        }
        Some(_) => {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "invalid_quiz_type": ["Quiz type is not valid"] }),
            ));
        }
    };
    let due_at = match qhash.get("due_at") {
        Some(p) => parse_quiz_due_or_lock_at(p, &zone, now)?.0,
        None => None,
    };
    let lock_at = match qhash.get("lock_at") {
        Some(p) => parse_quiz_due_or_lock_at(p, &zone, now)?.0,
        None => None,
    };
    let unlock_at = qhash
        .get("unlock_at")
        .and_then(|p| parse_quiz_datetime_in(p, &zone, now));
    let show_correct_answers_at = qhash
        .get("show_correct_answers_at")
        .and_then(|p| parse_quiz_datetime_in(p, &zone, now));
    let hide_correct_answers_at = qhash
        .get("hide_correct_answers_at")
        .and_then(|p| parse_quiz_datetime_in(p, &zone, now));
    let time_limit = match param_str_opt(qhash, "time_limit") {
        Some(s) if s.trim().is_empty() => None,
        Some(s) => {
            let v = crate::api::paginate::ruby_to_i(&s);
            if v > 0 && v <= i32::MAX as i64 {
                Some(v as i32)
            } else if v == 0 {
                None
            } else {
                return Ok(call.enc.render(
                    StatusCode::BAD_REQUEST,
                    json!({ "invalid_time_limit": ["Time Limit is not valid"] }),
                ));
            }
        }
        None => None,
    };
    let disable_timer_autosubmission = if time_limit.is_none() {
        false
    } else {
        param_bool_opt(qhash, "disable_timer_autosubmission").unwrap_or(false)
    };
    let shuffle_answers = param_bool_opt(qhash, "shuffle_answers").unwrap_or(false);
    let show_correct_answers = param_bool_opt(qhash, "show_correct_answers").unwrap_or(true);
    let allowed_attempts = match param_str_opt(qhash, "allowed_attempts") {
        Some(s) if !s.trim().is_empty() => s.trim().parse::<i32>().unwrap_or(1),
        _ => 1,
    };
    let show_correct_answers_last_attempt = if show_correct_answers && allowed_attempts > 1 {
        param_bool_opt(qhash, "show_correct_answers_last_attempt").unwrap_or(false)
    } else {
        false
    };
    let scoring_policy = param_str_opt(qhash, "scoring_policy")
        .filter(|s| matches!(s.as_str(), "keep_highest" | "keep_latest" | "keep_average"))
        .unwrap_or_else(|| "keep_highest".to_string());
    let hide_results = param_str_opt(qhash, "hide_results").filter(|s| !s.trim().is_empty());
    let one_question_at_a_time = param_bool_opt(qhash, "one_question_at_a_time").unwrap_or(false);
    let cant_go_back = if one_question_at_a_time {
        param_bool_opt(qhash, "cant_go_back").unwrap_or(false)
    } else {
        false
    };
    let access_code = param_str_opt(qhash, "access_code").filter(|s| !s.is_empty());
    let ip_filter = match param_str_opt(qhash, "ip_filter") {
        Some(s) if !s.trim().is_empty() => {
            if !valid_ip_filter(&s) {
                return Ok(call.enc.render(
                    StatusCode::BAD_REQUEST,
                    json!({ "invalid_ip_filter": ["IP filter is not valid"] }),
                ));
            }
            Some(s)
        }
        _ => None,
    };
    let one_time_results = param_bool_opt(qhash, "one_time_results").unwrap_or(false);
    let only_visible_to_overrides =
        param_bool_opt(qhash, "only_visible_to_overrides").unwrap_or(false);
    let anonymous_submissions = param_bool_opt(qhash, "anonymous_submissions").unwrap_or(false);
    let points_possible = if quiz_type == "graded_survey" {
        param_str_opt(qhash, "points_possible")
            .and_then(|s| s.trim().parse::<f64>().ok())
    } else {
        None
    };

    let is_graded = matches!(quiz_type.as_str(), "assignment" | "graded_survey");
    // The create batch has no existing overrides or module items. Bind
    // the new quiz's real id when applying the prepared changes.
    let batch = match qhash.get("assignment_overrides") {
        Some(raw) if !is_empty_overrides_param(Some(raw)) => Some(
            crate::routes::assignments::prepare_quiz_override_batch(&call, course.id, 0, None, Some(raw)).await?
        ),
        _ => None,
    };
    if !cp.account_membership_allows && qdb::course_has_grading_periods(pool, course.id).await? {
        let periods = qdb::course_grading_periods(pool, course.id).await?;
        let error = if is_graded && !param_truthy(qhash.get("only_visible_to_overrides"))
            && super::common::date_in_closed_grading_period(due_at, &periods, now)
        {
            Some("Cannot set the due date to a date within a closed grading period")
        } else if let Some(batch) = &batch {
            batch.closed_grading_period_error(pool, &periods, now).await?
        } else { None };
        if let Some(message) = error {
            return Ok(crate::routes::auth::login_redirect::cache_buster(is_xhr, super::quizzes_api::render_quiz_errors(
                &call, StatusCode::FORBIDDEN, &[("due_at", "due_at", message)],
            )));
        }
    }
    let create_plan = if is_graded {
        let save = crate::routes::assignments::NewAssignmentSave::plan(
            &call, course.id, "quizzes#create",
        ).await?;
        let tz = canvas_db::assignments_store::course_write_meta(pool, course.id).await?.time_zone;
        let zone = crate::time_parse::course_zone(pool, tz.as_deref(), course.root_account_id).await?;
        Some((save, zone))
    } else { None };
    let mut assignment_group_id: Option<i64> = None;
    let mut assignment_id: Option<i64> = None;

    if let Some((save, zone)) = create_plan {
        let req_ag = param_str_opt(qhash, "assignment_group_id")
            .and_then(|s| s.trim().parse::<i64>().ok());
        let resolved_ag = match req_ag {
            Some(id) => qdb::find_active_course_assignment_group_id(pool, course.id, id).await?,
            None => Some(
                qdb::ensure_default_assignment_group_id(pool, course.id, course.root_account_id)
                    .await?,
            ),
        };
        if let Some(ag_id) = resolved_ag {
            assignment_group_id = Some(ag_id);
            // Rails `create` builds assignment with `due_at: quiz_params[:lock_at]`, then
            // `@quiz.update!(quiz_params)` syncs `due_at` from quiz.
            let aid = qdb::insert_quiz_linked_assignment(
                pool,
                course.id,
                course.root_account_id,
                ag_id,
                &title,
                description.as_deref(),
                lock_at,
                lock_at,
                unlock_at,
                points_possible,
                "unpublished",
                only_visible_to_overrides,
                None,
                now,
            )
            .await?;
            qdb::sync_quiz_linked_assignment(
                pool, aid, Some(&title), description.as_deref(), due_at, lock_at, unlock_at,
                points_possible, Some(ag_id), "unpublished", only_visible_to_overrides, None, now,
            ).await?;
            if let Some(due) = due_at {
                let local = zone.utc_to_local(due);
                qdb::set_assignment_all_day(pool, aid, local.hour() == 23 && local.minute() == 59, Some(local.date())).await?;
            }
            // Run the student submission refresh against the final due date.
            save.after_create(&call, course.id, course.root_account_id, aid, me, "rust:quizzes/quizzes#create", now)
                .await.map_err(Fallback::after_write)?;
            if title.is_empty() {
                title = "Unnamed Assignment".to_string();
            }
            let post_to_sis = call.params.get("post_to_sis").map(|s| s == "1");
            let important_dates = call
                .params
                .value("important_dates")
                .map(|p| param_truthy(Some(p)));
            if post_to_sis.is_some() || important_dates.is_some() {
                qdb::update_assignment_post_sis_and_important_dates(
                    pool,
                    aid,
                    post_to_sis,
                    important_dates,
                    None,
                    now,
                )
                .await?;
            }
            assignment_id = Some(aid);
        }
    }

    let mut quiz = qdb::insert_api_quiz(
        pool,
        course.id,
        course.root_account_id,
        &title,
        description.as_deref(),
        &quiz_type,
        assignment_group_id,
        time_limit,
        disable_timer_autosubmission,
        shuffle_answers,
        hide_results.as_deref(),
        show_correct_answers,
        show_correct_answers_last_attempt,
        show_correct_answers_at,
        hide_correct_answers_at,
        allowed_attempts,
        &scoring_policy,
        one_question_at_a_time,
        cant_go_back,
        access_code.as_deref(),
        ip_filter.as_deref(),
        due_at,
        lock_at,
        unlock_at,
        one_time_results,
        only_visible_to_overrides,
        anonymous_submissions,
        points_possible,
        now,
    )
    .await?;

    // `@quiz.update!(quiz_params)` versions the new record. Only an explicitly
    // graded `quiz_type` has the controller build its assignment first; otherwise
    // the `did_edit` save builds it, and this save's `set_defaults` sets the
    // points of a quiz with no questions and no assignment to 0.0.
    let explicit_graded = matches!(param_str_opt(qhash, "quiz_type").as_deref(), Some("assignment" | "graded_survey"));
    let mut first = canvas_db::quiz_versions::snapshot(pool, quiz.id).await?;
    if explicit_graded {
        if let Some(aid) = assignment_id {
            first.set("assignment_id", canvas_core::yaml::Value::Int(aid));
        }
    } else {
        first.set("assignment_group_id", canvas_core::yaml::Value::Nil);
        if quiz_type != "survey" {
            first.set("points_possible", canvas_core::yaml::Value::Float(0.0));
        }
    }
    canvas_db::quiz_versions::insert_first(pool, &first, now).await?;
    if let Some(batch) = &batch {
        crate::routes::assignments::apply_quiz_override_batch(
            pool, course.id, course.root_account_id, quiz.id, batch, now,
        ).await.map_err(Fallback::after_write)?;
    }
    // Rails `@quiz.did_edit if @quiz.created?` transitions `created` -> `edited`.
    if !explicit_graded && quiz_type != "survey" {
        quiz.points_possible = Some(0.0);
    }
    quiz.workflow_state = "edited".to_string();
    quiz.assignment_id = assignment_id;
    quiz.last_edited_at = Some(now);
    quiz.question_count = Some(0);
    quiz.unpublished_question_count = Some(0);
    qdb::update_quiz_full_fields(
        pool,
        quiz.id,
        quiz.title.as_deref(),
        quiz.description.as_deref(),
        quiz.quiz_type.as_deref(),
        quiz.assignment_group_id,
        quiz.assignment_id,
        &quiz.workflow_state,
        quiz.published_at,
        quiz.points_possible,
        quiz.due_at,
        quiz.lock_at,
        quiz.unlock_at,
        quiz.time_limit,
        quiz.disable_timer_autosubmission,
        quiz.shuffle_answers,
        quiz.hide_results.as_deref(),
        quiz.show_correct_answers,
        quiz.show_correct_answers_last_attempt,
        quiz.show_correct_answers_at,
        quiz.hide_correct_answers_at,
        quiz.allowed_attempts,
        quiz.scoring_policy.as_deref(),
        quiz.one_question_at_a_time,
        quiz.cant_go_back,
        quiz.access_code.as_deref(),
        quiz.ip_filter.as_deref(),
        quiz.one_time_results,
        quiz.only_visible_to_overrides,
        quiz.anonymous_submissions,
        quiz.require_lockdown_browser,
        quiz.require_lockdown_browser_for_results,
        quiz.require_lockdown_browser_monitor,
        quiz.lockdown_browser_monitor_data.as_deref(),
        None,
        now,
    )
    .await?;
    canvas_db::quiz_versions::after_save(pool, Some(&first), quiz.id, now).await?;
    qdb::update_quiz_counts_and_last_edited(pool, quiz.id, 0, 0, None, None).await?;

    canvas_db::assignments_store::touch_course(pool, course.id, now).await?;
    let fresh = qdb::find_course_quiz(pool, course.id, quiz.id)
        .await?
        .unwrap_or(quiz);
    let body = serialize_quiz_ar_json(pool, &fresh).await.map_err(Fallback::after_write)?;
    Ok(add_web_no_store(call.json(body), is_xhr))
}

// ============================================================================
// POST /courses/{course_id}/quizzes/publish & unpublish
// ============================================================================

pub async fn classic_quizzes_publish(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let accept = req
        .headers()
        .get(ACCEPT)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let is_xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    api::serve_json(app, req, move |call| {
        classic_quizzes_publish_action(call, course_id, lang, accept, is_xhr, true)
    })
    .await
}

pub async fn classic_quizzes_unpublish(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let accept = req
        .headers()
        .get(ACCEPT)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let is_xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    api::serve_json(app, req, move |call| {
        classic_quizzes_publish_action(call, course_id, lang, accept, is_xhr, false)
    })
    .await
}

async fn classic_quizzes_publish_action(
    call: Call,
    raw_course_id: String,
    lang: Option<String>,
    accept: Option<String>,
    is_xhr: bool,
    publish: bool,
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

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    if !cp.manage_assignments_edit {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();

    let raw_ids = ruby_array(&call.params, "quizzes").unwrap_or_default();
    let mut quiz_ids = Vec::new();
    for raw in raw_ids {
        if let Ok(id) = raw.trim().parse::<i64>() {
            quiz_ids.push(id);
        }
    }

    let now = call.ctx.clock.now_naive();
    let mut targets: Vec<QuizRow> = Vec::new();
    let mut refresh_counts = Vec::new();
    for qid in &quiz_ids {
        if let Some(q) = qdb::find_course_quiz(pool, course.id, *qid).await? {
            if !q.is_deleted() && publish != q.is_published() {
                targets.push(q);
            } else if publish && q.is_published() {
                // Saving an already-available quiz refreshes the draft
                // count, without replacing its published questions.
                let (_, _, count) = build_quiz_data_for_publish(pool, &q, now).await?;
                refresh_counts.push((q.id, count));
            }
        }
    }

    if !publish {
        let assignments: Vec<_> = targets.iter().filter_map(|q| q.assignment_id).collect();
        if !qdb::quiz_ids_with_student_submissions(pool, &quiz_ids).await?.is_empty()
            || !qdb::assignment_ids_with_submissions(pool, &assignments).await?.is_empty()
        {
            crate::after_write::note_error_at(crate::page::error_pages::ErrorAt::new(
                "Course", course.id, Some("quizzes"),
            ));
            return Err(Fallback::RECORD_INVALID);
        }
    }
    for q in &targets {
        let target_ws = if publish { "available" } else { "unpublished" };
        if q.workflow_state != target_ws {
            if let Some(msg) = crate::master_courses::check_child_write_restrictions(
                pool,
                q.migration_id.as_deref(),
                canvas_db::master_courses::RestrictedModel::Quiz,
                &["workflow_state"],
            )
            .await?
            {
                return Ok(call.enc.render(
                    StatusCode::BAD_REQUEST,
                    crate::master_courses::locked_error_reporter_json(&msg),
                ));
            }
        }
    }
    let mut befores = Vec::with_capacity(targets.len());
    for q in &targets {
        befores.push(canvas_db::quiz_versions::snapshot(pool, q.id).await?);
    }
    for (q, before) in targets.iter().zip(&befores) {
        if publish {
            let (qdata_yaml, pts, qcount) = build_quiz_data_for_publish(pool, q, now).await?;
            qdb::update_quiz_full_fields(
                pool,
                q.id,
                q.title.as_deref(),
                q.description.as_deref(),
                q.quiz_type.as_deref(),
                q.assignment_group_id,
                q.assignment_id,
                "available",
                Some(now),
                pts,
                q.due_at,
                q.lock_at,
                q.unlock_at,
                q.time_limit,
                q.disable_timer_autosubmission,
                q.shuffle_answers,
                q.hide_results.as_deref(),
                q.show_correct_answers,
                q.show_correct_answers_last_attempt,
                q.show_correct_answers_at,
                q.hide_correct_answers_at,
                q.allowed_attempts,
                q.scoring_policy.as_deref(),
                q.one_question_at_a_time,
                q.cant_go_back,
                q.access_code.as_deref(),
                q.ip_filter.as_deref(),
                q.one_time_results,
                q.only_visible_to_overrides,
                q.anonymous_submissions,
                q.require_lockdown_browser,
                q.require_lockdown_browser_for_results,
                q.require_lockdown_browser_monitor,
                q.lockdown_browser_monitor_data.as_deref(),
                Some(&qdata_yaml),
                now,
            )
            .await?;
            qdb::update_quiz_counts_and_last_edited(pool, q.id, qcount, qcount, None, None)
                .await?;
            if let Some(aid) = q.assignment_id {
                qdb::sync_quiz_linked_assignment(
                    pool,
                    aid,
                    q.title.as_deref(),
                    q.description.as_deref(),
                    q.due_at,
                    q.lock_at,
                    q.unlock_at,
                    pts,
                    q.assignment_group_id,
                    "published",
                    q.only_visible_to_overrides,
                    None,
                    now,
                )
                .await?;
            }
            if q.workflow_state != "available" {
                crate::master_courses::mark_downstream_if_child(
                    pool,
                    "Quizzes::Quiz",
                    q.id,
                    q.migration_id.as_deref(),
                    canvas_db::master_courses::RestrictedModel::Quiz,
                    &["workflow_state"],
                    false,
                    now,
                )
                .await?;
            }
        } else if q.is_published() {
            qdb::update_quiz_full_fields(
                pool,
                q.id,
                q.title.as_deref(),
                q.description.as_deref(),
                q.quiz_type.as_deref(),
                q.assignment_group_id,
                q.assignment_id,
                "unpublished",
                q.published_at,
                q.points_possible,
                q.due_at,
                q.lock_at,
                q.unlock_at,
                q.time_limit,
                q.disable_timer_autosubmission,
                q.shuffle_answers,
                q.hide_results.as_deref(),
                q.show_correct_answers,
                q.show_correct_answers_last_attempt,
                q.show_correct_answers_at,
                q.hide_correct_answers_at,
                q.allowed_attempts,
                q.scoring_policy.as_deref(),
                q.one_question_at_a_time,
                q.cant_go_back,
                q.access_code.as_deref(),
                q.ip_filter.as_deref(),
                q.one_time_results,
                q.only_visible_to_overrides,
                q.anonymous_submissions,
                q.require_lockdown_browser,
                q.require_lockdown_browser_for_results,
                q.require_lockdown_browser_monitor,
                q.lockdown_browser_monitor_data.as_deref(),
                None,
                now,
            )
            .await?;
            if let Some(aid) = q.assignment_id {
                qdb::sync_quiz_linked_assignment(
                    pool,
                    aid,
                    q.title.as_deref(),
                    q.description.as_deref(),
                    q.due_at,
                    q.lock_at,
                    q.unlock_at,
                    q.points_possible,
                    q.assignment_group_id,
                    "unpublished",
                    q.only_visible_to_overrides,
                    None,
                    now,
                )
                .await?;
            }
            crate::master_courses::mark_downstream_if_child(
                pool,
                "Quizzes::Quiz",
                q.id,
                q.migration_id.as_deref(),
                canvas_db::master_courses::RestrictedModel::Quiz,
                &["workflow_state"],
                false,
                now,
            )
            .await?;
        }
        canvas_db::quiz_versions::after_save(pool, Some(before), q.id, now).await?;
        if publish {
            super::common::review_after_publish(pool, course.id, q.id, now).await.map_err(Fallback::after_write)?;
        }
    }

    for (id, count) in refresh_counts {
        qdb::set_unpublished_question_count(pool, id, count).await?;
    }
    if !quiz_ids.is_empty() {
        canvas_db::assignments_store::touch_course(pool, course.id, now).await?;
    }
    if wants_json(accept.as_deref(), is_xhr) {
        Ok(add_web_no_store(call.json(json!({})), is_xhr))
    } else {
        let loc = format!("{}/courses/{}/quizzes", call.origin, course.id);
        Ok(crate::routes::auth::login_redirect::cache_buster(is_xhr, redirect::found(&loc)))
    }
}

// ============================================================================
// POST /courses/{course_id}/quizzes/{id} & PUT /courses/{course_id}/quizzes/{id}
// ============================================================================

pub async fn classic_quizzes_post_item(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let accept = req
        .headers()
        .get(ACCEPT)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let is_xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let form = req
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| {
            ct.starts_with("application/x-www-form-urlencoded")
                || ct.starts_with("multipart/form-data")
        });
    let headers = req.headers().clone();
    api::serve(app, req, move |call| async move {
        if !form {
            return Err(Fallback::NO_ROUTE);
        }
        let method = call
            .params
            .get("_method")
            .unwrap_or("")
            .to_ascii_lowercase();
        match method.as_str() {
            "delete" => {
                let json_resp = wants_json(accept.as_deref(), is_xhr);
                index_page::quizzes_web_destroy_action(call, course_id, id, lang, json_resp).await
            }
            "put" | "patch" => {
                classic_quizzes_update_action(call, course_id, id, lang, accept, is_xhr, headers).await
            }
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

pub async fn classic_quizzes_put_item(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let accept = req
        .headers()
        .get(ACCEPT)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let is_xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| {
        classic_quizzes_update_action(call, course_id, id, lang, accept, is_xhr, headers)
    })
    .await
}

/// The `rescue` in `QuizzesController#update`: `flash[:error] = "Quiz failed to
/// update"` (this request's own flash is swept), then `render json: @quiz.errors`.
fn update_failed_response(
    call: &Call,
    headers: &axum::http::HeaderMap,
    accept: Option<&str>,
    is_xhr: bool,
    course_id: i64,
    quiz_id: i64,
    errors_body: Value,
) -> Result<Response, Fallback> {
    if wants_json(accept, is_xhr) {
        return Ok(update_failed_json(call, headers, errors_body, is_xhr));
    }
    let key = &call.ctx.app.cookie_key;
    let sess = crate::routes::auth::session_cookie::SessionHash::from_headers(
        key,
        headers,
        call.ctx.clock.now().timestamp(),
    );
    let quiz_url = format!("{}/courses/{}/quizzes/{}", call.origin, course_id, quiz_id);
    super::submit::redirect_with_flash(call, sess, &quiz_url, &[("error", "Quiz failed to update")])
}

fn update_failed_json(call: &Call, headers: &axum::http::HeaderMap, body: Value, is_xhr: bool) -> Response {
    use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_hash};
    let mut res = add_web_no_store(call.enc.render(StatusCode::BAD_REQUEST, body), is_xhr);
    {
        let key = &call.ctx.app.cookie_key;
        let now = call.ctx.clock.now().timestamp();
        let mut sess = SessionHash::from_headers(key, headers, now);
        sess.set(
            "flash",
            marshal_hash(vec![
                ("discard", SessionVal::Array(Vec::new())),
                ("flashes", marshal_hash(vec![("error", SessionVal::str_utf8("Quiz failed to update"))])),
            ]),
        );
        res.headers_mut().append(axum::http::header::SET_COOKIE, sess.to_set_cookie(key, now));
    }
    res
}

/// ActiveRecord serializes attributes in the order in which they were
/// read. Grading period checks precede assign_attributes, infer_times,
/// generate_quiz_data and the model validations on the HTML update path.
fn web_update_order(
    quiz: &QuizRow,
    params: &indexmap::IndexMap<String, Param>,
    linked: bool,
    new_type: Option<&str>,
    periods: bool,
) -> Vec<&'static str> {
    let mut order = vec!["context_id"];
    if periods && params.contains_key("due_at") {
        order.extend(["due_at", "only_visible_to_overrides"]);
    } else if linked {
        order.extend(["only_visible_to_overrides", "due_at", "workflow_state"]);
    } else {
        order.extend(["due_at", "workflow_state", "only_visible_to_overrides"]);
    }
    for field in [
        "access_code", "allowed_attempts", "anonymous_submissions", "cant_go_back",
        "description", "hide_correct_answers_at", "ip_filter", "lock_at",
        "lockdown_browser_monitor_data", "one_question_at_a_time", "one_time_results",
        "points_possible", "quiz_type", "require_lockdown_browser",
        "require_lockdown_browser_for_results", "require_lockdown_browser_monitor",
        "scoring_policy", "show_correct_answers", "show_correct_answers_at",
        "show_correct_answers_last_attempt", "shuffle_answers", "time_limit",
        "disable_timer_autosubmission", "title", "unlock_at", "hide_results",
    ] {
        let assigned = match field {
            "points_possible" => new_type == Some("survey")
                || (new_type == Some("graded_survey") && params.contains_key(field)),
            _ => params.contains_key(field),
        };
        if assigned { order.push(field); }
    }
    if !params.contains_key("time_limit") { order.push("disable_timer_autosubmission"); }
    if matches!(new_type, Some("assignment" | "graded_survey")) {
        order.push("assignment_group_id");
    }
    order.extend([
        "lock_at", "quiz_data", "points_possible", "workflow_state", "published_at",
        "quiz_type", "ip_filter", "time_limit", "hide_results", "show_correct_answers_at",
        "hide_correct_answers_at", "context_type", "title", "description",
    ]);
    if !linked && quiz.assignment_id.is_some() { order.push("assignment_id"); }
    order.push("cant_go_back");
    if !quiz.show_correct_answers || quiz.allowed_attempts.unwrap_or(1) <= 1 {
        order.push("show_correct_answers_last_attempt");
    }
    order.push("assignment_id");
    if linked { order.push("last_assignment_id"); }
    order.extend(["require_lockdown_browser_for_results", "question_count"]);
    if !periods || !params.contains_key("due_at") { order.push("unlock_at"); }
    order
}

async fn classic_quizzes_update_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
    accept: Option<String>,
    is_xhr: bool,
    headers: axum::http::HeaderMap,
) -> Outcome {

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
    let Some(mut quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let mut cp = eval_course_perms(&mut perm, &course, me).await?;
    load_observer_context(pool, course.id, me, &mut cp).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let now = call.ctx.clock.now_naive();
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, now).await?;
    if !rights.update {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new(
            "Course", course.id, Some("quizzes"),
        )));
    }

    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let qhash = match call.params.value("quiz") {
        Some(Param::Hash(h)) => h,
        None => {
            static EMPTY: std::sync::OnceLock<indexmap::IndexMap<String, Param>> =
                std::sync::OnceLock::new();
            EMPTY.get_or_init(indexmap::IndexMap::new)
        }
        _ => {
            return update_failed_response(
                &call,
                &headers,
                accept.as_deref(),
                is_xhr,
                course.id,
                quiz.id,
                json!({ "errors": {} }),
            );
        }
    };
    let notify_of_update = param_bool_opt(qhash, "notify_of_update") == Some(true);
    let new_post_to_sis = call.params.get("post_to_sis") == Some("1");
    // `delete_override_params` + `prepare_assignment_overrides_for_batch_update`,
    // against the quiz as loaded
    let ov_batch = if qhash.contains_key("assignment_overrides") {
        let linked = match quiz.assignment_id {
            Some(aid) => canvas_db::assignments_store::find_active_assignment_meta(pool, course.id, aid).await?,
            None => None,
        };
        let sis_due_required =
            new_post_to_sis && super::common::due_date_required_for_account(&call, course.account_id).await?;
        // "false" (no overrides through form params) is an empty batch
        let raw = qhash.get("assignment_overrides").filter(|p| !is_empty_overrides_param(Some(p)));
        static EMPTY_LIST: Param = Param::List(Vec::new());
        Some(
            crate::routes::assignments::prepare_quiz_override_batch(
                &call,
                course.id,
                quiz.id,
                linked.as_ref().and_then(|a| a.group_category_id),
                Some(raw.unwrap_or(&EMPTY_LIST)),
            )
            .await?,
        )
        .map(|b| (b, sis_due_required))
    } else {
        None
    };
    // `validate_overrides_for_sis` raises `RecordInvalid` inside the update's
    // transaction; the rescue renders the quiz's (empty) errors
    if let (Some((batch, true)), Some(aid)) = (&ov_batch, quiz.assignment_id) {
        if !batch.sis_due_dates_ok(pool, aid).await? {
            return update_failed_response(
                &call,
                &headers,
                accept.as_deref(),
                is_xhr,
                course.id,
                quiz.id,
                json!({ "errors": {} }),
            );
        }
    }
    let ov_batch = ov_batch.map(|(b, _)| b);
    let overrides_affected = ov_batch.as_ref().map_or(0, |b| b.affected_count());
    let want_publish = param_truthy(call.params.value("publish"));

    // Parse all fields
    let new_title = match param_str_opt(qhash, "title") {
        Some(t) if t == "undefined" => Some("New Quiz".to_string()),
        Some(t) if t.trim().is_empty() => Some("Unnamed Quiz".to_string()),
        Some(t) => Some(t),
        None => quiz.title.clone(),
    };
    let new_desc = match param_str_opt(qhash, "description") {
        Some(d) => {
            Some(crate::user_content::sanitize(&d)?)
        }
        None => quiz.description.clone(),
    };
    let new_quiz_type = match param_str_opt(qhash, "quiz_type") {
        Some(qt) if !qt.trim().is_empty() => {
            if !matches!(
                qt.as_str(),
                "assignment" | "practice_quiz" | "survey" | "graded_survey"
            ) {
                let err = json!({ "errors": { "invalid_quiz_type": [{
                    "attribute": "invalid_quiz_type",
                    "message": "Quiz type is not valid",
                    "type": "Quiz type is not valid",
                }] } });
                return update_failed_response(
                    &call,
                    &headers,
                    accept.as_deref(),
                    is_xhr,
                    course.id,
                    quiz.id,
                    err,
                );
            }
            Some(qt)
        }
        _ => quiz.quiz_type.clone(),
    };

    let old_graded = quiz.is_graded();
    let new_graded = matches!(
        new_quiz_type.as_deref(),
        Some("assignment" | "graded_survey")
    );
    let mut new_ag_id = if new_graded {
        match param_str_opt(qhash, "assignment_group_id")
            .and_then(|s| s.trim().parse::<i64>().ok())
        {
            Some(req_id) => {
                match qdb::find_active_course_assignment_group_id(pool, course.id, req_id).await? {
                    Some(valid) => Some(valid),
                    None => quiz.assignment_group_id,
                }
            }
            None => quiz.assignment_group_id,
        }
    } else {
        quiz.assignment_group_id
    };

    // Quiz#infer_times runs again after assignment, including dates
    // already on the model when the request omitted the attribute.
    let infer = |date: Option<NaiveDateTime>| date.map(|d| {
        let local = zone.utc_to_local(d);
        if local.time() == chrono::NaiveTime::MIN {
            zone.local_to_utc(crate::routes::assignments::fancy_midnight_mem(local))
        } else {
            d
        }
    });
    let new_due_at = infer(match qhash.get("due_at") {
        Some(p) => parse_quiz_datetime_in(p, &zone, now),
        None => quiz.due_at,
    });
    let new_only_overrides = param_bool_opt(qhash, "only_visible_to_overrides")
        .unwrap_or(quiz.only_visible_to_overrides);

    if has_gp && !cp.account_membership_allows {
        use super::common::date_in_closed_grading_period as closed;
        let periods = qdb::course_grading_periods(pool, course.id).await?;
        let timestamp = |date: Option<NaiveDateTime>| date.map(|d| d.and_utc().timestamp());
        let changed = timestamp(new_due_at) != timestamp(quiz.due_at);
        let mut error = None;
        if old_graded && (changed || new_only_overrides != quiz.only_visible_to_overrides) {
            if !quiz.only_visible_to_overrides && closed(quiz.due_at, &periods, now) {
                error = Some(if changed {
                    ("due_at", "Cannot change the due date when due in a closed grading period")
                } else {
                    ("only_visible_to_overrides", "Cannot set only visible to overrides when due in a closed grading period")
                });
            } else if !(new_only_overrides && quiz.only_visible_to_overrides) && closed(new_due_at, &periods, now) {
                error = Some(("due_at", "Cannot change the due date to a date within a closed grading period"));
            }
        }
        if error.is_none() && let Some(batch) = &ov_batch {
            error = batch.closed_grading_period_error(pool, &periods, now).await?.map(|msg| ("due_at", msg));
        }
        if let Some((attribute, message)) = error {
            if wants_json(accept.as_deref(), is_xhr) {
                return Ok(super::quizzes_api::render_quiz_errors(
                    &call, StatusCode::FORBIDDEN, &[(attribute, attribute, message)],
                ));
            }
            let url = format!("{}/courses/{}/quizzes/{}", call.origin, course.id, quiz.id);
            let response = super::submit::redirect_with_flash(
                &call, crate::routes::auth::session_cookie::SessionHash::from_ctx(&call.ctx), &url, &[("error", message)],
            )?;
            return Ok(crate::routes::auth::login_redirect::cache_buster(is_xhr, response));
        }
    }
    let chain = canvas_db::page_env_store::account_chain_settings(pool, course.root_account_id).await?;
    let suppress = crate::page::env_helpers::account_inherited_bool(&chain, "suppress_assignments", false)
        .then(|| call.params.get("suppress_assignment") == Some("1"));
    let new_unlock_at = match qhash.get("unlock_at") {
        Some(p) => parse_quiz_datetime_in(p, &zone, now),
        None => quiz.unlock_at,
    };
    let new_lock_at = if param_str_opt(qhash, "do_lock_at").as_deref() == Some("false") {
        None
    } else {
        infer(match qhash.get("lock_at") {
            Some(p) => parse_quiz_datetime_in(p, &zone, now),
            None => quiz.lock_at,
        })
    };
    // `Assignment#due_date_ok?` (skipped while the assignment has overrides),
    // run when the quiz save saves its assignment: a failed `save!` rolls back
    // and the rescue answers `render json: @quiz.errors` (the quiz's own, empty)
    if let Some(aid) = quiz.assignment_id {
        let minute = |d: Option<NaiveDateTime>| d.map(|d| d.and_utc().timestamp().div_euclid(60));
        let (due, start, end) = (minute(new_due_at), minute(new_unlock_at), minute(new_lock_at));
        let out_of_range = (start.is_some() || end.is_some())
            && due.is_some()
            && !(start.is_none_or(|s| due >= Some(s)) && end.is_none_or(|e| due <= Some(e)));
        if out_of_range && !qdb::assignment_has_any_overrides(pool, aid).await? {
            return update_failed_response(
                &call,
                &headers,
                accept.as_deref(),
                is_xhr,
                course.id,
                quiz.id,
                json!({ "errors": {} }),
            );
        }
        // `AssignmentUtil.due_date_ok?` wants a due date for SIS-synced assignments
        if new_due_at.is_none()
            && new_post_to_sis
            && super::common::due_date_required_for_account(&call, course.account_id).await?
        {
            return update_failed_response(
                &call,
                &headers,
                accept.as_deref(),
                is_xhr,
                course.id,
                quiz.id,
                json!({ "errors": {} }),
            );
        }
    }
    let due_changed = new_due_at != quiz.due_at;

    let new_show_at = match qhash.get("show_correct_answers_at") {
        Some(p) => parse_quiz_datetime_in(p, &zone, now),
        None => quiz.show_correct_answers_at,
    };
    let new_hide_at = match qhash.get("hide_correct_answers_at") {
        Some(p) => parse_quiz_datetime_in(p, &zone, now),
        None => quiz.hide_correct_answers_at,
    };
    if let (Some(sa), Some(ha)) = (new_show_at, new_hide_at) {
        if ha <= sa {
            let err = json!({ "errors": { "show_correct_answers": [{
                "attribute": "show_correct_answers",
                "message": "bad_range",
                "type": "bad_range",
            }] } });
            return update_failed_response(
                &call,
                &headers,
                accept.as_deref(),
                is_xhr,
                course.id,
                quiz.id,
                err,
            );
        }
    }

    let new_access_code = match param_str_opt(qhash, "access_code") {
        Some(s) if s.is_empty() => None,
        Some(s) => Some(s),
        None => quiz.access_code.clone(),
    };
    let new_ip_filter = match param_str_opt(qhash, "ip_filter") {
        Some(s) if s.trim().is_empty() => None,
        Some(s) => {
            if !valid_ip_filter(&s) {
                let err = json!({ "errors": { "invalid_ip_filter": [{
                    "attribute": "invalid_ip_filter",
                    "message": "IP filter is not valid",
                    "type": "IP filter is not valid",
                }] } });
                return update_failed_response(
                    &call,
                    &headers,
                    accept.as_deref(),
                    is_xhr,
                    course.id,
                    quiz.id,
                    err,
                );
            }
            Some(s)
        }
        None => quiz.ip_filter.clone(),
    };
    let new_time_limit = match param_str_opt(qhash, "time_limit") {
        Some(s) if s.trim().is_empty() => None,
        Some(s) => {
            let v = crate::api::paginate::ruby_to_i(&s);
            if v > 0 && v <= i32::MAX as i64 {
                Some(v as i32)
            } else if v == 0 {
                None
            } else {
                let err = json!({ "errors": { "invalid_time_limit": [{
                    "attribute": "invalid_time_limit",
                    "message": "Time Limit is not valid",
                    "type": "Time Limit is not valid",
                }] } });
                return update_failed_response(
                    &call,
                    &headers,
                    accept.as_deref(),
                    is_xhr,
                    course.id,
                    quiz.id,
                    err,
                );
            }
        }
        None => quiz.time_limit,
    };
    let new_shuffle = param_bool_opt(qhash, "shuffle_answers").unwrap_or(quiz.shuffle_answers);
    let new_show_correct =
        param_bool_opt(qhash, "show_correct_answers").unwrap_or(quiz.show_correct_answers);
    let new_allowed_attempts = match param_str_opt(qhash, "allowed_attempts") {
        Some(s) if s.trim().is_empty() => Some(1),
        Some(s) => {
            let v = crate::api::paginate::ruby_to_i(&s);
            Some(v.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
        }
        None => quiz.allowed_attempts,
    };
    let eff_attempts = new_allowed_attempts.unwrap_or(1);
    let new_show_last = if new_show_correct && eff_attempts != 1 {
        param_bool_opt(qhash, "show_correct_answers_last_attempt")
            .unwrap_or(quiz.show_correct_answers_last_attempt)
    } else {
        false
    };
    let new_one_q =
        param_bool_opt(qhash, "one_question_at_a_time").unwrap_or(quiz.one_question_at_a_time);
    let new_cant_go_back = if new_one_q {
        param_bool_opt(qhash, "cant_go_back").unwrap_or(quiz.cant_go_back)
    } else {
        false
    };
    let new_one_time =
        param_bool_opt(qhash, "one_time_results").unwrap_or(quiz.one_time_results);
    let new_anon =
        param_bool_opt(qhash, "anonymous_submissions").unwrap_or(quiz.anonymous_submissions);
    let new_hide_results = match param_str_opt(qhash, "hide_results") {
        Some(s) if s.trim().is_empty() => None,
        Some(s) => Some(s),
        None => quiz.hide_results.clone(),
    };
    let new_scoring_policy = param_str_opt(qhash, "scoring_policy")
        .filter(|s| !s.trim().is_empty())
        .or_else(|| quiz.scoring_policy.clone());
    let new_disable_auto = if new_time_limit.is_none() {
        false
    } else {
        param_bool_opt(qhash, "disable_timer_autosubmission")
            .unwrap_or(quiz.disable_timer_autosubmission)
    };
    let new_ldb = param_bool_opt(qhash, "require_lockdown_browser")
        .unwrap_or(quiz.require_lockdown_browser);
    let new_ldb_res = if new_ldb {
        param_bool_opt(qhash, "require_lockdown_browser_for_results")
            .unwrap_or(quiz.require_lockdown_browser_for_results)
    } else {
        false
    };
    let new_ldb_mon = param_bool_opt(qhash, "require_lockdown_browser_monitor")
        .unwrap_or(quiz.require_lockdown_browser_monitor);
    let new_ldb_mon_data = param_str_opt(qhash, "lockdown_browser_monitor_data")
        .or_else(|| quiz.lockdown_browser_monitor_data.clone());
    // Points possible
    let mut new_points = quiz.points_possible;
    if new_quiz_type.as_deref() == Some("survey") {
        new_points = None;
    } else if new_quiz_type.as_deref() == Some("graded_survey") {
        if let Some(s) = param_str_opt(qhash, "points_possible") {
            new_points = s.trim().parse::<f64>().ok();
        }
    }

    let auto_publish = quiz.is_published() || want_publish;
    let (new_ws, new_published_at, new_quiz_data, new_q_count) = if auto_publish {
        quiz.quiz_type = new_quiz_type.clone();
        quiz.points_possible = new_points;
        let (qdata_yaml, pts, qcount) = build_quiz_data_for_publish(pool, &quiz, now).await?;
        new_points = pts;
        ("available", Some(now), Some(qdata_yaml), Some(qcount))
    } else {
        let ws = if quiz.workflow_state == "created" {
            "edited"
        } else {
            quiz.workflow_state.as_str()
        };
        (ws, quiz.published_at, None, None)
    };

    // `@quiz.update_cached_due_dates?` (`did_edit` already saved created -> edited,
    // and a published quiz stays available): the assignment save runs
    // `update_due_date_smart_alerts` and the controller then runs
    // `SubmissionLifecycleManager.recompute(..., update_grades: true)`
    // (`@overrides_affected > 0` recomputes too)
    let cached_due_dates_changed = quiz.assignment_id.is_some()
        && (due_changed || new_only_overrides != quiz.only_visible_to_overrides || overrides_affected > 0);
    let asg_before = match quiz.assignment_id {
        Some(aid) => canvas_db::assignments_store::find_active_assignment_meta(pool, course.id, aid).await?,
        None => None,
    };
    let (deprioritize_nonactive, checkpoints) = if cached_due_dates_changed && call.ctx.app.test_mode {
        let aid = quiz.assignment_id.unwrap_or_default();
        let deprioritize = perm.ask(|p| p.feature_enabled(p.site_admin(), "deprioritize_section_overrides_for_nonactive_enrollments"))
            .await?;
        let checkpoints = crate::routes::assignments::slm_checkpoints(&call, course.id, &[aid]).await?;
        (deprioritize, checkpoints)
    } else {
        (false, false)
    };

    let mut mc_changed: Vec<&'static str> = Vec::new();
    if new_title != quiz.title { mc_changed.push("title"); }
    if new_desc != quiz.description { mc_changed.push("description"); }
    if new_quiz_type != quiz.quiz_type { mc_changed.push("quiz_type"); }
    if new_ag_id != quiz.assignment_group_id { mc_changed.push("assignment_group_id"); }
    if new_shuffle != quiz.shuffle_answers { mc_changed.push("shuffle_answers"); }
    if new_time_limit != quiz.time_limit { mc_changed.push("time_limit"); }
    if new_disable_auto != quiz.disable_timer_autosubmission { mc_changed.push("disable_timer_autosubmission"); }
    if new_anon != quiz.anonymous_submissions { mc_changed.push("anonymous_submissions"); }
    if new_scoring_policy != quiz.scoring_policy { mc_changed.push("scoring_policy"); }
    if new_allowed_attempts != quiz.allowed_attempts { mc_changed.push("allowed_attempts"); }
    if new_hide_results != quiz.hide_results { mc_changed.push("hide_results"); }
    if new_one_time != quiz.one_time_results { mc_changed.push("one_time_results"); }
    if new_show_correct != quiz.show_correct_answers { mc_changed.push("show_correct_answers"); }
    if new_show_last != quiz.show_correct_answers_last_attempt { mc_changed.push("show_correct_answers_last_attempt"); }
    if (if new_show_correct { new_show_at } else { None }) != quiz.show_correct_answers_at { mc_changed.push("show_correct_answers_at"); }
    if (if new_show_correct { new_hide_at } else { None }) != quiz.hide_correct_answers_at { mc_changed.push("hide_correct_answers_at"); }
    if new_one_q != quiz.one_question_at_a_time { mc_changed.push("one_question_at_a_time"); }
    if new_cant_go_back != quiz.cant_go_back { mc_changed.push("cant_go_back"); }
    if new_access_code != quiz.access_code { mc_changed.push("access_code"); }
    if new_ip_filter != quiz.ip_filter { mc_changed.push("ip_filter"); }
    if new_ldb != quiz.require_lockdown_browser { mc_changed.push("require_lockdown_browser"); }
    if new_ldb_res != quiz.require_lockdown_browser_for_results { mc_changed.push("require_lockdown_browser_for_results"); }
    if new_due_at != quiz.due_at { mc_changed.push("due_at"); }
    if new_lock_at != quiz.lock_at { mc_changed.push("lock_at"); }
    if new_unlock_at != quiz.unlock_at { mc_changed.push("unlock_at"); }
    if new_points != quiz.points_possible { mc_changed.push("points_possible"); }
    if new_ws != quiz.workflow_state { mc_changed.push("workflow_state"); }
    if let Some(msg) = crate::master_courses::check_child_write_restrictions(
        pool,
        quiz.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::Quiz,
        &mc_changed,
    )
    .await?
    {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            crate::master_courses::locked_error_active_model_json(&msg),
        ));
    }

    // A changed due date or `notify_of_update` on a graded quiz runs `assignment.do_notifications!`.
    let mut quiz_broadcasts = Vec::new();
    if let Some(aid) = quiz.assignment_id
        && (notify_of_update || due_changed)
        && course.workflow_state == "available"
        && new_ws == "available"
    {
        let just_published = quiz.workflow_state != "available";
        let linked_muted = canvas_db::assignments_store::find_active_assignment_meta(pool, course.id, aid)
            .await?
            .is_some_and(|m| m.muted);
        let old_due_min = quiz.due_at.map(|d| d.and_utc().timestamp().div_euclid(60));
        let new_due_min = new_due_at.map(|d| d.and_utc().timestamp().div_euclid(60));
        if !just_published
            && old_due_min != new_due_min
            && qdb::course_active_now(pool, course.id, now).await?
        {
            if let Some(b) = crate::notifications::plan_assignment(
                pool,
                crate::notifications::AssignmentNote::DueDateChanged,
                course.id,
                course.root_account_id,
                now,
            )
            .await?
            {
                quiz_broadcasts.push(b);
            }
        }
        if !just_published && notify_of_update && !linked_muted {
            if let Some(b) = crate::notifications::plan_assignment(
                pool,
                crate::notifications::AssignmentNote::Changed,
                course.id,
                course.root_account_id,
                now,
            )
            .await?
            {
                quiz_broadcasts.push(b);
            }
        }
        if just_published {
            if let Some(b) = crate::notifications::plan_assignment(
                pool,
                crate::notifications::AssignmentNote::Created,
                course.id,
                course.root_account_id,
                now,
            )
            .await?
            {
                quiz_broadcasts.push(b);
            }
        }
    }

    // `Assignment#due_at=`'s `all_day_interpretation`, in the course's zone
    let course_tz = if due_changed && quiz.assignment_id.is_some() {
        let tz = canvas_db::assignments_store::course_write_meta(pool, course.id).await?.time_zone;
        Some(crate::time_parse::course_zone(pool, tz.as_deref(), course.root_account_id).await?)
    } else {
        None
    };
    // `with_versioning(enabled: auto_publish) { @quiz.save! }`
    let before = canvas_db::quiz_versions::snapshot(pool, quiz.id).await?;
    let assignment_change = if old_graded != new_graded {
        let mut changed = quiz.clone();
        changed.title = new_title.clone();
        changed.assignment_group_id = new_ag_id;
        changed.due_at = new_due_at;
        changed.only_visible_to_overrides = new_only_overrides;
        changed.workflow_state = new_ws.to_owned();
        let change = super::common::AssignmentChange::prepare(&call, &course, &mut changed, new_graded, now).await?;
        quiz.assignment_id = changed.assignment_id;
        new_ag_id = changed.assignment_group_id;
        change
    } else {
        super::common::AssignmentChange::Unchanged
    };
    qdb::update_quiz_full_fields(
        pool,
        quiz.id,
        new_title.as_deref(),
        new_desc.as_deref(),
        new_quiz_type.as_deref(),
        new_ag_id,
        quiz.assignment_id,
        new_ws,
        new_published_at,
        new_points,
        new_due_at,
        new_lock_at,
        new_unlock_at,
        new_time_limit,
        new_disable_auto,
        new_shuffle,
        new_hide_results.as_deref(),
        new_show_correct,
        new_show_last,
        if new_show_correct { new_show_at } else { None },
        if new_show_correct { new_hide_at } else { None },
        new_allowed_attempts,
        new_scoring_policy.as_deref(),
        new_one_q,
        new_cant_go_back,
        new_access_code.as_deref(),
        new_ip_filter.as_deref(),
        new_one_time,
        new_only_overrides,
        new_anon,
        new_ldb,
        new_ldb_res,
        new_ldb_mon,
        new_ldb_mon_data.as_deref(),
        new_quiz_data.as_deref(),
        now,
    )
    .await?;

    if let Some(qcount) = new_q_count {
        qdb::update_quiz_counts_and_last_edited(pool, quiz.id, qcount, qcount, None, None)
            .await?;
    }
    let changed_title = (quiz.title != new_title).then_some(new_title.as_deref()).flatten();
    if let Some(aid) = quiz.assignment_id {
        let asg_ws = if new_ws == "available" {
            "published"
        } else {
            "unpublished"
        };
        qdb::sync_quiz_linked_assignment(
            pool,
            aid,
            new_title.as_deref(),
            new_desc.as_deref(),
            new_due_at,
            new_lock_at,
            new_unlock_at,
            new_points,
            new_ag_id,
            asg_ws,
            new_only_overrides,
            None,
            now,
        )
        .await?;
        if overrides_affected > 0 || due_changed || changed_title.is_some() || new_ag_id != quiz.assignment_group_id {
            canvas_db::assignments_store::touch_assignment_group_of(pool, aid, now).await?;
        }
        // `Assignment#due_at=`: `all_day_interpretation` against the dates it had
        if due_changed {
            if let Some(a) = &asg_before {
                let (all_day, all_day_date) = match new_due_at {
                    Some(d) if Some(d) == a.due_at => (a.all_day, a.all_day_date),
                    Some(d) => {
                        let local = course_tz
                            .as_ref()
                            .map_or(d, |z| z.utc_to_local(d));
                        (local.hour() == 23 && local.minute() == 59, Some(local.date()))
                    }
                    None => (false, None),
                };
                qdb::set_assignment_all_day(pool, aid, all_day, all_day_date).await?;
            }
        }
        // `@quiz.assignment.post_to_sis = params[:post_to_sis] == "1"` and
        // `important_dates = value_to_boolean(params[:important_dates])`: absent is false
        qdb::update_assignment_post_sis_and_important_dates(
            pool,
            aid,
            Some(new_post_to_sis),
            Some(param_truthy(call.params.value("important_dates"))),
            suppress,
            now,
        )
        .await?;
    }
    assignment_change.update_assignment(&call, &course, quiz.id, changed_title, now).await.map_err(Fallback::after_write)?;
    if auto_publish {
        let order = web_update_order(&quiz, qhash, asg_before.is_some(), new_quiz_type.as_deref(), has_gp);
        canvas_db::quiz_versions::after_save_in_zone(pool, Some(&before), quiz.id, now, &order, |attrs| {
            // PostgreSQL stores microseconds. The in-memory end_of_day
            // is still nanosecond-precise when SimplyVersioned runs.
            for (field, date) in [("due_at", new_due_at), ("lock_at", new_lock_at)] {
                if let Some(d) = date {
                    attrs.set(field, canvas_db::assignment_versions::yaml_time(d));
                }
            }
            attrs.in_zone(&zone.iana, |d| zone.utc_to_local(d));
        }).await?;
    } else {
        canvas_db::quiz_versions::set_last_assignment_id(pool, &before).await?;
    }
    crate::master_courses::mark_downstream_if_child(
        pool,
        "Quizzes::Quiz",
        quiz.id,
        quiz.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::Quiz,
        &mc_changed,
        false,
        now,
    )
    .await?;

    assignment_change.finish(&call, &course, quiz.id, now).await.map_err(Fallback::after_write)?;
    // The web controller suspends due-date caching through the quiz save.
    assignment_change.refresh_students(&call, &course, now).await.map_err(Fallback::after_write)?;
    if auto_publish {
        super::common::review_after_publish(pool, course.id, quiz.id, now).await.map_err(Fallback::after_write)?;
    }
    if let Some(minutes) = new_time_limit.filter(|_| qhash.contains_key("time_limit")) {
        qdb::extend_quiz_attempts(pool, quiz.id, minutes).await.map_err(Fallback::after_write)?;
    }
    if let Some(batch) = &ov_batch {
        crate::routes::assignments::apply_quiz_override_batch(
            pool, course.id, course.root_account_id, quiz.id, batch, now,
        )
        .await
        .map_err(crate::api::Fallback::after_write)?;
    }
    if let Some(aid) = quiz.assignment_id {
        if !quiz_broadcasts.is_empty() {
            let base = crate::notifications::base_url(&call.ctx);
            let msg = crate::notifications::AssignmentMsg {
                course_id: course.id,
                assignment_id: aid,
                title: new_title.clone().unwrap_or_default(),
                due_at: new_due_at,
            };
            for b in quiz_broadcasts {
                b.send(pool, &base, &msg, now)
                    .await
                    .map_err(crate::api::Fallback::after_write)?;
            }
        }
        let asg_ws = if new_ws == "available" { "published" } else { "unpublished" };
        if cached_due_dates_changed {
            if asg_ws == "published" && qdb::course_active_now(pool, course.id, now).await? {
                qdb::sync_due_date_smart_alert(pool, aid, new_due_at, now).await?;
            }
            if call.ctx.app.test_mode {
                // `delay_if_production` runs the recompute inline
                canvas_db::assignment_slm::recompute(
                    pool,
                    &canvas_db::assignment_slm::SlmRun {
                        course_id: course.id,
                        root_account_id: course.root_account_id,
                        assignment_ids: &[aid],
                        update_grades: true,
                        deprioritize_nonactive,
                        checkpoints,
                        executing_user: me,
                        late_policy: true,
                    },
                    now,
                ).await.map_err(Fallback::after_write)?;
            } else {
                crate::routes::assignments::enqueue_slm_recompute(
                    pool, course.id, vec![aid], true, me, "rust:quizzes#update", now,
                ).await.map_err(Fallback::after_write)?;
            }
        }
    }

    if wants_json(accept.as_deref(), is_xhr) {
        let fresh = qdb::find_course_quiz(pool, course.id, quiz.id)
            .await?
            .unwrap_or(quiz);
        let body = serialize_quiz_ar_json(pool, &fresh).await.map_err(Fallback::after_write)?;
        Ok(add_web_no_store(call.json(body), is_xhr))
    } else {
        let loc = format!("{}/courses/{}/quizzes/{}", call.origin, course.id, quiz.id);
        Ok(crate::routes::auth::login_redirect::cache_buster(is_xhr, redirect::found(&loc)))
    }
}

// ============================================================================
// POST /courses/{course_id}/quizzes/{quiz_id}/extensions/{user_id}
// ============================================================================

pub async fn classic_extensions_create(
    State(app): State<AppState>,
    Path((course_id, quiz_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let accept = req
        .headers()
        .get(ACCEPT)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let is_xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    api::serve(app, req, move |call| {
        classic_extensions_create_action(call, course_id, quiz_id, user_id, lang, accept, is_xhr)
    })
    .await
}

async fn classic_extensions_create_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    raw_user_id: String,
    lang: Option<String>,
    accept: Option<String>,
    is_xhr: bool,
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
    let Some(student_id) = parse_id(&raw_user_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    // Rails looks up target with `@context.users_visible_to(@current_user, include_inactive: true)`
    // (404 when out of scope), then `authorized_action(@submission, :add_attempts)` (`manage_grades`).
    let Some(me) = call.ctx.login.as_ref().map(|l| l.user.id) else {
        return Err(Fallback::LOGIN_REQUIRED);
    };
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, Some(me)).await?;
    let mut vis = canvas_db::serializer_rows::visibilities(pool, course.id, me).await?;
    vis.retain(|(_, _, _, _, temporary, state)| !temporary || state.as_deref() == Some("active"));
    let limited_secs: Option<Vec<i64>> = if !vis.is_empty() && vis.iter().all(|v| v.1) {
        Some(vis.iter().map(|v| v.0).collect())
    } else {
        None
    };
    if !qdb::user_visible_in_course(pool, course.id, student_id, limited_secs.as_deref()).await? {
        return Ok(call.error(ApiError::NotFound));
    }
    if !cp.manage_grades {
        return Ok(unauthorized(&call));
    }

    let now = call.ctx.clock.now_naive();
    let existing = qdb::find_quiz_submission_for_user(pool, quiz.id, student_id, false).await?;
    let sub = match existing {
        Some(s) => s,
        None => {
            let linked_sub_id = if let Some(aid) = quiz.assignment_id {
                Some(
                    canvas_db::submissions_rows::find_or_create_submission_minimal(
                        pool,
                        course.id,
                        aid,
                        student_id,
                        course.root_account_id,
                        now,
                    )
                    .await?,
                )
            } else {
                None
            };
            qdb::insert_settings_only_quiz_submission(
                pool,
                quiz.id,
                student_id,
                linked_sub_id,
                quiz.points_possible,
                quiz.root_account_id.unwrap_or(course.root_account_id),
                now,
            )
            .await?
        }
    };

    let extra_attempts = match call.params.get("extra_attempts") {
        Some(s) => s.trim().parse::<i32>().unwrap_or(0),
        None => sub.extra_attempts.unwrap_or(0),
    };
    let extra_time = match call.params.get("extra_time") {
        Some(s) => Some(s.trim().parse::<i32>().unwrap_or(0)),
        None => sub.extra_time,
    };
    let has_seen_results = if call.params.get("reset_has_seen_results") == Some("1") {
        Some(false)
    } else {
        sub.has_seen_results
    };
    let manually_unlocked = match call.params.get("manually_unlocked") {
        Some(s) => Some(s == "1"),
        None => sub.manually_unlocked,
    };

    let extendable = sub.workflow_state == "untaken"
        && quiz.time_limit.is_some()
        && sub
            .end_at
            .is_some_and(|e| e + TimeDelta::hours(1) > now);
    let mut end_at = sub.end_at;
    if extendable {
        let ext_now = call
            .params
            .get("extend_from_now")
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(0);
        let ext_end = call
            .params
            .get("extend_from_end_at")
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(0);
        if ext_now > 0 {
            end_at = Some(now + TimeDelta::minutes(ext_now));
        } else if ext_end > 0 {
            if let Some(e) = end_at {
                end_at = Some(e + TimeDelta::minutes(ext_end));
            }
        }
    }

    let updated = qdb::update_quiz_submission_extension(
        pool,
        sub.id,
        extra_attempts,
        extra_time,
        manually_unlocked,
        has_seen_results,
        end_at,
        now,
    )
    .await?;

    if wants_json(accept.as_deref(), is_xhr) {
        let body = serialize_qs_extension_json(&quiz, &updated, now)?;
        Ok(add_web_no_store(call.json(body), is_xhr))
    } else {
        let loc = format!(
            "{}/courses/{}/quizzes/{}/history?user_id={student_id}",
            call.origin, course.id, quiz.id
        );
        Ok(crate::routes::auth::login_redirect::cache_buster(is_xhr, redirect::found(&loc)))
    }
}

#[allow(dead_code)]
fn _status_unused(_: StatusCode) {}
