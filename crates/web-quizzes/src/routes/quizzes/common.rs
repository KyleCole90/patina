//! Shared helpers for the `quizzes` route group: policy evaluation for
//! `Quizzes::Quiz` and `Quizzes::QuizSubmission`, date overrides & visibility
//! (`DatesOverridable`, `DifferentiableAssignment`), YAML <-> JSON codecs, and
//! API serializers (`QuizSerializer`, `QuizQuestion`, `QuizGroup`,
//! `QuizSubmission`).

pub use canvas_web_core::routes::quizzes::common::*;
use crate::time_parse::WideTime;
use std::collections::{HashMap, HashSet};

use axum::http::HeaderMap;
use canvas_core::id::GlobalId;
use canvas_core::yaml::{self, Value as YamlValue};
use canvas_db::quizzes_store as qdb;
use canvas_db::quizzes_store::{NewQuizFullRow, QuizGroupRow, QuizOverrideRow, QuizQuestionRow, QuizRow, QuizSubmissionRow};
use canvas_db::serializer_rows::Course;
use canvas_policy::ids::{CourseId, UserId};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::super::courses::{Perm, strip_json};
use crate::api::{Call, Fallback};

pub const GRANULAR_MANAGE_ASSIGNMENT_PERMISSIONS: &[&str] = &[
    "manage_assignments_add",
    "manage_assignments_edit",
    "manage_assignments_delete",
];

/// Whether the client requested JSON-API (`Accept: application/vnd.api+json`).
pub fn accepts_jsonapi(headers: &HeaderMap) -> bool {
    headers
        .get(axum::http::header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("application/vnd.api+json"))
}

pub fn parse_id(raw: &str) -> Result<Option<i64>, Fallback> {
    let s = strip_json(raw);
    let Some(gid) = GlobalId::parse(s) else {
        return Ok(None);
    };
    Ok(Some(gid.0))
}

/// Check if the `quizzes` navigation tab is enabled for this course and user.
pub async fn quizzes_tab_enabled(
    call: &Call,
    perm: &mut Perm<'_>,
    course: &Course,
    me: Option<i64>,
) -> Result<bool, Fallback> {
    // Teachers / admins can always see hidden tabs.
    let can_manage = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            p.grants(c, me.map(UserId), "manage")
                || p.grants(c, me.map(UserId), "manage_course_content_edit")
                || p.grants(c, me.map(UserId), "read_as_admin")
        })
        .await?;
    if can_manage {
        return Ok(true);
    }
    // Check course.tab_configuration for quizzes hidden flag (`Course::TAB_QUIZZES = 4`).
    let pool = call.ctx.app.db.default_pool();
    if let Some(raw_tc) = qdb::course_tab_configuration(pool, course.id).await? {
        if let Ok(YamlValue::Array(items)) = yaml::decode(&raw_tc) {
            for item in items {
                let is_quizzes_tab = match item.get("id") {
                    Some(YamlValue::Int(4)) => true,
                    Some(YamlValue::Str(s)) | Some(YamlValue::Symbol(s)) => {
                        s == "quizzes" || s == "4"
                    }
                    _ => false,
                };
                if is_quizzes_tab && item.get("hidden").and_then(YamlValue::as_bool) == Some(true) {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

/// Evaluate `Assignment#visible_to_user?(user)` for a New Quiz assignment.
pub async fn new_quiz_visible_to_user(
    pool: &canvas_db::PgPool,
    asg: &NewQuizFullRow,
    cp: &CoursePerms,
    me: Option<i64>,
    overrides: &[&QuizOverrideRow],
    override_students: &HashMap<i64, Vec<i64>>,
    student_section_ids: &[i64],
) -> Result<bool, Fallback> {
    if cp.is_teacher_or_admin_for_da() {
        return Ok(true);
    }
    if overrides.iter().any(|o| o.context_module_id.is_some() || o.set_type == "Group") {
        let item = ("Assignment", asg.id);
        return module_override_visible(pool, cp, me, overrides, asg.only_visible_to_overrides, item, asg.context_id)
            .await;
    }
    if !asg.only_visible_to_overrides {
        return Ok(true);
    }
    let Some(uid) = me else {
        return Ok(false);
    };
    if asg.workflow_state != "published" {
        return Ok(false);
    }
    if cp.user_is_observer {
        if cp.observed_student_ids.is_empty() {
            return Ok(true);
        }
        if overrides_grant_visibility_to_user(uid, overrides, override_students, student_section_ids)? {
            return Ok(true);
        }
        for &obs_stu in &cp.observed_student_ids {
            let secs = cp
                .observed_student_sections
                .get(&obs_stu)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if overrides_grant_visibility_to_user(obs_stu, overrides, override_students, secs)? {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    overrides_grant_visibility_to_user(uid, overrides, override_students, student_section_ids)
}

/// Port of `Api::V1::QuizGroup#quiz_group_json`.
pub fn serialize_quiz_group_json(g: &QuizGroupRow) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), Value::Number(g.id.into()));
    m.insert("quiz_id".into(), Value::Number(g.quiz_id.into()));
    m.insert("name".into(), fmt_opt_str(g.name.as_deref()));
    m.insert(
        "pick_count".into(),
        g.pick_count.map(|v| Value::Number(v.into())).unwrap_or(Value::Null),
    );
    m.insert("question_points".into(), fmt_opt_f64(g.question_points));
    m.insert(
        "assessment_question_bank_id".into(),
        g.assessment_question_bank_id
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "position".into(),
        g.position.map(|v| Value::Number(v.into())).unwrap_or(Value::Null),
    );
    Value::Object(m)
}

pub(super) const QUESTION_DATA_OUTPUT_FIELDS: &[&str] = &[
    "question_name",
    "question_type",
    "question_text",
    "position",
    "points_possible",
    "correct_comments",
    "incorrect_comments",
    "neutral_comments",
    "correct_comments_html",
    "incorrect_comments_html",
    "neutral_comments_html",
    "answers",
    "variables",
    "formulas",
    "answer_tolerance",
    "formula_decimal_places",
    "matches",
    "matching_answer_incorrect_matches",
];

const CENSOR_ATTR_ALLOWLIST: &[&str] = &[
    "id",
    "position",
    "quiz_group_id",
    "quiz_id",
    "assessment_question_id",
    "assessment_question",
    "question_name",
    "question_type",
    "question_text",
    "answers",
    "matches",
    "formulas",
    "variables",
    "answer_tolerance",
    "formula_decimal_places",
];

const CENSOR_QUESTION_TYPE_ANSWERS_ALLOWLIST: &[&str] = &[
    "multiple_choice_question",
    "true_false_question",
    "multiple_answers_question",
    "matching_question",
    "multiple_dropdowns_question",
    "calculated_question",
];

const CENSOR_ANSWER_ATTRS_ALLOWLIST: &[&str] = &["id", "text", "html", "blank_id", "variables"];

pub(super) const QUESTION_HTML_FIELDS: &[&str] = &[
    "question_text",
    "comments_html",
    "correct_comments_html",
    "incorrect_comments_html",
    "neutral_comments_html",
    "text_after_answers",
];

/// `handle_question_html_content(hash, @context, user, location)`: each present
/// question and answer HTML field through `api_user_content`.
pub async fn rewrite_question_html(
    call: &crate::api::Call,
    v: &mut Value,
    course_id: i64,
    location: &str,
) -> Result<(), Fallback> {
    rewrite_question_html_in(call, v, "Course", course_id, location).await
}

/// [`rewrite_question_html`] in a course or account context (a question
/// bank's); media comment links are supported in a course only.
pub async fn rewrite_question_html_in(
    call: &crate::api::Call,
    v: &mut Value,
    ctx_type: &str,
    ctx_id: i64,
    location: &str,
) -> Result<(), Fallback> {
    let c = crate::user_content::Content {
        ctx_type,
        ctx_id,
        media_ctx: (ctx_type == "Course").then_some(("courses", ctx_id)),
        location: Some(location),
        viewer: call.ctx.login.as_ref().map(|l| l.user.id),
        is_public: false,
    };
    let present = |x: &Value| x.as_str().is_some_and(|s| !s.trim().is_empty());
    let Some(obj) = v.as_object_mut() else {
        return Ok(());
    };
    for &field in QUESTION_HTML_FIELDS {
        if let Some(f) = obj.get_mut(field).filter(|f| present(f)) {
            let out = crate::user_content::rewrite(call, f.as_str().unwrap_or_default(), &c).await?;
            *f = Value::String(out);
        }
    }
    if let Some(Value::Array(answers)) = obj.get_mut("answers") {
        for a in answers {
            for af in ["html", "comments_html"] {
                if let Some(f) = a.get_mut(af).filter(|f| present(f)) {
                    let out = crate::user_content::rewrite(call, f.as_str().unwrap_or_default(), &c).await?;
                    *f = Value::String(out);
                }
            }
        }
    }
    Ok(())
}

/// `quiz.ip_filter && !quiz.valid_ip?(ip)`: a filter covering the address
/// (`IPAddr.new(filter).include?`) lets it through, one Ruby can't parse is
/// skipped (`rescue IPAddr::InvalidAddressError`), and a `nil` address
/// (`None`) never passes.
pub(super) fn ip_denied(ip_filter: Option<&str>, ip: Option<std::net::IpAddr>) -> Result<bool, Fallback> {
    let Some(filter) = ip_filter.filter(|s| !s.trim().is_empty()) else {
        return Ok(false);
    };
    let Some(ip) = ip else {
        return Ok(true);
    };
    for f in filter.split(',') {
        if f == f.trim() && crate::remote_ip::ip_filter_includes(f, ip) == Some(true) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `quiz_client_ip` (the web quiz controllers): `request.remote_ip`, or with
/// the site admin `classic_quizzes_client_ip` flag the first `X-Forwarded-For`
/// entry (`None`, which no filter passes, when it is missing or not an address).
pub(super) async fn quiz_client_ip(
    call: &Call,
    headers: &axum::http::HeaderMap,
    remote_ip: Option<std::net::IpAddr>,
) -> Result<Option<std::net::IpAddr>, Fallback> {
    if !site_admin_feature_enabled(call, "classic_quizzes_client_ip").await? {
        return Ok(remote_ip);
    }
    let first = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    Ok(first.and_then(|s| s.parse().ok()))
}

/// `Quizzes::Quiz.shuffleable_question_type?` + `hsh["answers"].shuffle!`.
pub(super) fn shuffle_question_answers(v: &mut Value) {
    let Some(obj) = v.as_object_mut() else {
        return;
    };
    let qtype = obj.get("question_type").and_then(Value::as_str).unwrap_or("");
    if matches!(
        qtype,
        "true_false_question" | "matching_question" | "fill_in_multiple_blanks_question"
    ) {
        return;
    }
    let Some(Value::Array(arr)) = obj.get_mut("answers") else {
        return;
    };
    if arr.len() < 2 {
        return;
    }
    let mut rnd = [0u8; 8];
    for i in (1..arr.len()).rev() {
        let _ = getrandom::fill(&mut rnd);
        let j = (u64::from_le_bytes(rnd) as usize) % (i + 1);
        arr.swap(i, j);
    }
}

/// `Api::V1::QuizQuestion#question_json`'s `includes.include?(:assessment_question)` block.
pub(super) async fn attach_assessment_question_json(
    call: &Call,
    v: &mut Value,
    aq: Option<&qdb::AssessmentQuestionRow>,
    course_id: i64,
    censored: bool,
    plain_html: bool,
) -> Result<(), Fallback> {
    let Some(aq) = aq else {
        if let Some(obj) = v.as_object_mut() {
            obj.insert("assessment_question".into(), Value::Null);
        }
        return Ok(());
    };
    let mut qdata = decode_yaml_json(aq.question_data.as_deref())?.unwrap_or_else(|| json!({}));
    if censored {
        if let Value::Object(m) = qdata {
            qdata = Value::Object(censor_question_map(m));
        }
    }
    if !plain_html {
        let loc = format!("assessment_question_{}", aq.id);
        rewrite_question_html(call, &mut qdata, course_id, &loc).await?;
    }
    let mut m = Map::new();
    m.insert("id".into(), json!(aq.id));
    m.insert("name".into(), fmt_opt_str(aq.name.as_deref()));
    m.insert("question_data".into(), qdata);
    m.insert("context_id".into(), json!(aq.context_id));
    m.insert("context_type".into(), fmt_opt_str(aq.context_type.as_deref()));
    m.insert("workflow_state".into(), fmt_opt_str(aq.workflow_state.as_deref()));
    m.insert("created_at".into(), fmt_time(aq.created_at));
    m.insert("updated_at".into(), fmt_time(aq.updated_at));
    m.insert("assessment_question_bank_id".into(), json!(aq.assessment_question_bank_id));
    m.insert("deleted_at".into(), fmt_time(aq.deleted_at));
    m.insert("migration_id".into(), fmt_opt_str(aq.migration_id.as_deref()));
    m.insert("position".into(), json!(aq.position));
    m.insert("root_account_id".into(), json!(aq.root_account_id));
    if let Some(obj) = v.as_object_mut() {
        obj.insert("assessment_question".into(), Value::Object(m));
    }
    Ok(())
}

/// `Quizzes::Quiz#build_submission_end_at(submission, with_time_limit: false)`.
pub(super) async fn end_at_without_time_limit(
    pool: &canvas_db::PgPool,
    course_id: i64,
    quiz: &QuizRow,
    sub: &QuizSubmissionRow,
    user_can_grade: bool,
) -> Result<Option<WideTime>, Fallback> {
    if user_can_grade {
        return Ok(None);
    }
    if let Some(lock) = quiz.lock_at {
        if !sub.manually_unlocked.unwrap_or(false) {
            return Ok(Some(lock));
        }
    }
    let Some(uid) = sub.user_id else {
        return Ok(None);
    };
    Ok(qdb::course_user_active_enrollment_valid_until(pool, course_id, uid).await?.map(Into::into))
}

/// Exact `QuizSubmission#needs_grading?(strict:)` including `timer_without_autosubmission`.
pub(super) async fn submission_needs_grading_full(
    pool: &canvas_db::PgPool,
    course_id: i64,
    quiz: &QuizRow,
    sub: &QuizSubmissionRow,
    now: NaiveDateTime,
    timer_autosubmit_disabled: bool,
    user_can_grade: bool,
    strict: bool,
) -> Result<bool, Fallback> {
    if sub.is_completed() {
        let is_graded = sub
            .submission_data
            .as_deref()
            .is_some_and(|s| s.trim_start().starts_with("---\n-") || s.trim_start().starts_with("--- []"));
        if !is_graded {
            return Ok(true);
        }
    }
    if !sub.is_untaken() {
        return Ok(false);
    }
    let Some(end_at) = sub.end_at else {
        return Ok(false);
    };
    let threshold = if strict {
        now - chrono::TimeDelta::minutes(1)
    } else {
        now
    };
    let check_time = if strict {
        end_at < threshold.into() || end_at < now.into()
    } else {
        end_at < now.into()
    };
    if !check_time {
        return Ok(false);
    }
    if !timer_autosubmit_disabled {
        return Ok(true);
    }
    let fallback_end = end_at_without_time_limit(pool, course_id, quiz, sub, user_can_grade).await?;
    Ok(fallback_end.is_some_and(|e| e < now.into() || (strict && e < threshold.into())))
}

/// Port of `Api::V1::QuizQuestion#question_json` including strict student censoring.
/// HTML fields come back raw; callers run [`rewrite_question_html`] unless `plain_html`.
pub fn serialize_question_json(
    q: &QuizQuestionRow,
    override_qdata: Option<&Value>,
    censored: bool,
    include_bank_id: bool,
    bank_id: Option<i64>,
) -> Result<Value, Fallback> {
    let qdata = match override_qdata {
        Some(v) => v.clone(),
        None => decode_yaml_json(q.question_data.as_deref())?.unwrap_or_else(|| json!({})),
    };

    let mut m = Map::new();
    m.insert("id".into(), Value::Number(q.id.into()));
    m.insert(
        "quiz_id".into(),
        q.quiz_id.map(|v| Value::Number(v.into())).unwrap_or(Value::Null),
    );
    // `api_json(question, ..., only: API_ALLOWED_QUESTION_OUTPUT_FIELDS)`: the `only` order
    m.insert(
        "position".into(),
        q.position.map(|v| Value::Number(v.into())).unwrap_or(Value::Null),
    );
    m.insert(
        "assessment_question_id".into(),
        q.assessment_question_id
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "quiz_group_id".into(),
        q.quiz_group_id
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert("created_at".into(), fmt_time(q.created_at));

    let qobj = qdata.as_object();
    for &field in QUESTION_DATA_OUTPUT_FIELDS {
        let val = qobj.and_then(|o| o.get(field)).cloned().unwrap_or(Value::Null);
        m.insert(field.into(), val);
    }

    if include_bank_id {
        m.insert(
            "assessment_question_bank_id".into(),
            bank_id.map(|v| Value::Number(v.into())).unwrap_or(Value::Null),
        );
    }

    if censored {
        Ok(Value::Object(censor_question_map(m)))
    } else {
        Ok(Value::Object(m))
    }
}

/// Strictly censor sensitive question fields (answer weights, comments, correct answers)
/// so students NEVER see answers (`Api::V1::QuizQuestion#censor`).
pub fn censor_question_map(mut m: Map<String, Value>) -> Map<String, Value> {
    m.retain(|k, _| CENSOR_ATTR_ALLOWLIST.contains(&k.as_str()));
    let qtype = m
        .get("question_type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if !CENSOR_QUESTION_TYPE_ANSWERS_ALLOWLIST.contains(&qtype.as_str()) {
        m.remove("answers");
    } else if let Some(Value::Array(arr)) = m.get_mut("answers") {
        for rec in arr.iter_mut() {
            if let Some(obj) = rec.as_object_mut() {
                obj.retain(|k, _| CENSOR_ANSWER_ATTRS_ALLOWLIST.contains(&k.as_str()));
            }
        }
    }
    m
}

/// Port of `Api::V1::QuizSubmission#quiz_submission_json`.
pub fn serialize_quiz_submission_json(
    origin: &str,
    course_id: i64,
    quiz: &QuizRow,
    qs: &QuizSubmissionRow,
    excused: bool,
    version_number: i64,
    now: NaiveDateTime,
    timer_autosubmit_disabled: bool,
) -> Value {
    let time_spent: Value = match (qs.started_at, qs.finished_at) {
        (Some(st), Some(fin)) => {
            let secs_f = (fin - st).num_microseconds().unwrap_or(0) as f64 / 1_000_000.0
                + f64::from(qs.extra_time.unwrap_or(0));
            Value::Number((secs_f.round() as i64).into())
        }
        _ => Value::Null,
    };

    let allowed = quiz.allowed_attempts.unwrap_or(1);
    let attempts_left = if allowed < 0 {
        -1
    } else {
        (allowed - qs.attempt.unwrap_or(0) + qs.extra_attempts.unwrap_or(0)).max(0)
    };

    let overdue_and_needs = if qs.is_untaken() {
        qs.end_at.is_some_and(|e| e < now.into()) && !timer_autosubmit_disabled
    } else {
        false
    };

    let mut m = Map::new();
    // `Quizzes::QuizSubmissionSerializer` attribute order
    m.insert("id".into(), Value::Number(qs.id.into()));
    m.insert(
        "user_id".into(),
        qs.user_id
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "submission_id".into(),
        qs.submission_id
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "quiz_id".into(),
        Value::Number(qs.quiz_id.into()),
    );
    m.insert(
        "quiz_points_possible".into(),
        fmt_opt_f64(qs.quiz_points_possible),
    );
    m.insert(
        "quiz_version".into(),
        qs.quiz_version
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "attempt".into(),
        qs.attempt
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "extra_attempts".into(),
        qs.extra_attempts
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "extra_time".into(),
        qs.extra_time
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    m.insert(
        "manually_unlocked".into(),
        qs.manually_unlocked
            .map(Value::Bool)
            .unwrap_or(Value::Null),
    );
    m.insert("started_at".into(), fmt_time(qs.started_at));
    m.insert("finished_at".into(), fmt_time(qs.finished_at));
    m.insert("end_at".into(), fmt_time(qs.end_at));
    m.insert("fudge_points".into(), fmt_opt_f64(qs.fudge_points));
    m.insert("kept_score".into(), fmt_opt_f64(qs.kept_score));
    m.insert("score".into(), fmt_opt_f64(qs.score));
    m.insert(
        "score_before_regrade".into(),
        fmt_opt_f64(qs.score_before_regrade),
    );
    m.insert(
        "has_seen_results".into(),
        qs.has_seen_results.map(Value::Bool).unwrap_or(Value::Null),
    );
    m.insert(
        "validation_token".into(),
        fmt_opt_str(qs.validation_token.as_deref()),
    );
    m.insert(
        "workflow_state".into(),
        Value::String(qs.workflow_state.clone()),
    );
    m.insert("time_spent".into(), time_spent);
    m.insert("attempts_left".into(), Value::Number(attempts_left.into()));
    m.insert(
        "overdue_and_needs_submission".into(),
        Value::Bool(overdue_and_needs),
    );
    m.insert(
        "excused?".into(),
        if qs.submission_id.is_some() {
            Value::Bool(excused)
        } else {
            Value::Null
        },
    );
    let course_param = canvas_core::id::GlobalId(course_id).to_param();
    let quiz_param = canvas_core::id::GlobalId(quiz.id).to_param();
    let qs_param = canvas_core::id::GlobalId(qs.id).to_param();
    m.insert(
        "html_url".into(),
        Value::String(format!(
            "{origin}/courses/{course_param}/quizzes/{quiz_param}/submissions/{qs_param}"
        )),
    );
    if qs.is_completed() || overdue_and_needs {
        m.insert(
            "result_url".into(),
            Value::String(format!(
                "{origin}/courses/{course_param}/quizzes/{quiz_param}/history?quiz_submission_id={}&version={version_number}",
                qs.id
            )),
        );
    }
    Value::Object(m)
}

/// Group overrides by `quiz_id` or `assignment_id` for batch serialization.
pub fn group_overrides_by_quiz(
    quizzes: &[QuizRow],
    overrides: &[QuizOverrideRow],
) -> HashMap<i64, Vec<usize>> {
    let mut asg_to_quiz: HashMap<i64, i64> = HashMap::new();
    let mut quiz_ids: HashSet<i64> = HashSet::new();
    for q in quizzes {
        quiz_ids.insert(q.id);
        if let Some(aid) = q.assignment_id {
            asg_to_quiz.insert(aid, q.id);
        }
    }
    let mut map: HashMap<i64, Vec<usize>> = HashMap::new();
    for (idx, o) in overrides.iter().enumerate() {
        let mut target_qid = None;
        if let Some(qid) = o.quiz_id {
            if quiz_ids.contains(&qid) {
                target_qid = Some(qid);
            }
        }
        if target_qid.is_none() {
            if let Some(aid) = o.assignment_id {
                if let Some(&qid) = asg_to_quiz.get(&aid) {
                    target_qid = Some(qid);
                }
            }
        }
        if let Some(qid) = target_qid {
            map.entry(qid).or_default().push(idx);
        }
    }
    map
}

/// Port of `Quizzes::QuizSubmission#model_for_attempt(attempt)`.
/// Returns `Ok(Some((version_number, row)))` if found, `Ok(None)` if no such attempt exists.
pub async fn load_quiz_submission_for_attempt(
    pool: &canvas_db::PgPool,
    current: &QuizSubmissionRow,
    attempt: i32,
) -> Result<Option<(i64, QuizSubmissionRow)>, Fallback> {
    if current.attempt == Some(attempt) {
        let ver = qdb::version_number(pool, "Quizzes::QuizSubmission", current.id).await?;
        return Ok(Some((ver, current.clone())));
    }
    let attempts = load_submitted_attempts(pool, current).await?;
    Ok(attempts
        .into_iter()
        .find(|(_, qs)| qs.attempt == Some(attempt)))
}

/// `session[:quiz_access_code][quiz.id]` (an Integer-keyed Hash in the Rails session).
pub fn session_access_code(
    sess: &crate::routes::auth::session_cookie::SessionHash,
    quiz_id: i64,
) -> Option<String> {
    use crate::routes::auth::session_cookie::SessionVal;
    let Some(SessionVal::Hash(entries, _)) = sess.get("quiz_access_code") else {
        return None;
    };
    entries
        .iter()
        .find(|(k, _)| k.as_i64() == Some(quiz_id))
        .and_then(|(_, v)| v.as_str())
}

/// `QuizEligibility#store_session_access_code`.
pub fn store_session_access_code(
    sess: &mut crate::routes::auth::session_cookie::SessionHash,
    quiz_id: i64,
    code: &str,
) {
    use crate::routes::auth::session_cookie::SessionVal;
    let mut entries = match sess.get("quiz_access_code") {
        Some(SessionVal::Hash(e, _)) => e.clone(),
        _ => Vec::new(),
    };
    entries.retain(|(k, _)| k.as_i64() != Some(quiz_id));
    entries.push((SessionVal::Int(quiz_id), SessionVal::str_utf8(code)));
    sess.set("quiz_access_code", SessionVal::Hash(entries, None));
}

/// `QuizSubmissionsController#delete_session_access_key!`.
pub fn delete_session_access_code(
    sess: &mut crate::routes::auth::session_cookie::SessionHash,
    quiz_id: i64,
) {
    use crate::routes::auth::session_cookie::SessionVal;
    if let Some(SessionVal::Hash(e, d)) = sess.get("quiz_access_code") {
        let mut e = e.clone();
        let d = d.clone();
        e.retain(|(k, _)| k.as_i64() != Some(quiz_id));
        sess.set("quiz_access_code", SessionVal::Hash(e, d));
    }
}

/// `temporary_user_code(generate: false)`: `session[:temporary_user_code]`.
pub fn temporary_user_code(sess: &crate::routes::auth::session_cookie::SessionHash) -> Option<String> {
    sess.get_str("temporary_user_code").filter(|s| !s.is_empty())
}

/// `temporary_user_code`: `session[:temporary_user_code] ||= "tmp_#{sha256}"`.
pub fn ensure_temporary_user_code(
    sess: &mut crate::routes::auth::session_cookie::SessionHash,
) -> (String, bool) {
    if let Some(c) = temporary_user_code(sess) {
        return (c, false);
    }
    let mut buf = [0u8; 32];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read as _;
        let _ = f.read_exact(&mut buf);
    }
    let hex: String = buf.iter().map(|b| format!("{b:02x}")).collect();
    let code = format!("tmp_{hex}");
    sess.set_str("temporary_user_code", &code);
    (code, true)
}

/// `set_master_course_js_env_data(@quiz, @context)`: `ENV.MASTER_COURSE_DATA`,
/// or `None` when Rails sets nothing (not a blueprint course, or no `read_as_admin`).
pub async fn quiz_master_course_data(
    pool: &canvas_db::PgPool,
    course_id: i64,
    quiz: &QuizRow,
    can_read_as_admin: bool,
) -> Result<Option<Value>, Fallback> {
    use canvas_db::page_env_store::{self as pedb, BlueprintStatus};
    use crate::routes::discussions::edit_page::{default_restrictions_for_type, parse_mc_restrictions};
    if !can_read_as_admin {
        return Ok(None);
    }
    let status = pedb::course_blueprint_status(pool, course_id).await?;
    let mut m = Map::new();
    match status {
        BlueprintStatus::None => return Ok(None),
        BlueprintStatus::Master => {
            let Some(tpl) = canvas_db::discussions_store::find_full_master_template(pool, course_id).await?
            else {
                return Ok(None);
            };
            let raw = canvas_db::discussions_store::master_content_tag_restrictions_by_content(
                pool,
                tpl.id,
                "Quizzes::Quiz",
                &[quiz.id],
            )
            .await?
            .into_iter()
            .next()
            .and_then(|(_, r)| r);
            let restrictions = parse_mc_restrictions(raw.as_deref());
            let is_restricted = restrictions.values().any(|v| v.as_bool() == Some(true));
            m.insert("is_master_course_master_content".into(), json!(true));
            m.insert("restricted_by_master_course".into(), json!(is_restricted));
            if is_restricted {
                m.insert("master_course_restrictions".into(), Value::Object(restrictions));
            }
            m.insert(
                "default_restrictions".into(),
                Value::Object(default_restrictions_for_type(&tpl, "Quizzes::Quiz")),
            );
        }
        BlueprintStatus::Child => {
            if let Some(mid) = quiz.migration_id.as_deref().filter(|m| m.starts_with("mastercourse_")) {
                let raw = canvas_db::assignments_store::master_course_restrictions_by_migration_id(pool, mid)
                    .await?;
                let restrictions = parse_mc_restrictions(raw.as_deref());
                let on = |k: &str| restrictions.get(k).and_then(Value::as_bool) == Some(true);
                let is_restricted = !restrictions.is_empty()
                    && (on("all")
                        || ["content", "settings", "due_dates", "availability_dates", "points", "state"]
                            .iter()
                            .any(|k| on(k)));
                m.insert("is_master_course_child_content".into(), json!(true));
                m.insert("restricted_by_master_course".into(), json!(is_restricted));
                if is_restricted {
                    m.insert("master_course_restrictions".into(), Value::Object(restrictions));
                }
            }
        }
    }
    Ok(Some(Value::Object(m)))
}

/// `Time.zone.now` (a UTC zone) as Psych dumps an `ActiveSupport::TimeWithZone`.
pub fn time_with_zone_utc(dt: NaiveDateTime) -> YamlValue {
    time_with_zone_in(&crate::routes::calendar::tz::CalTz::utc(), dt)
}

pub(super) struct AssignmentDestroy {
    assignment: canvas_db::assignments_store::AssignmentWriteMeta,
    cascade: crate::routes::assignments::DestroyPlan,
}

/// Resolve the assignment callbacks before deleting either record.
pub(super) async fn plan_assignment_destroy(
    call: &Call,
    course_id: i64,
    quiz_id: i64,
    assignment_id: Option<i64>,
) -> Result<Option<AssignmentDestroy>, Fallback> {
    let Some(id) = assignment_id else { return Ok(None) };
    let pool = call.ctx.app.db.default_pool();
    let Some(assignment) = canvas_db::assignments_store::find_active_assignment_meta(pool, course_id, id).await? else {
        return Ok(None);
    };
    let cascade = crate::routes::assignments::DestroyPlan::for_quiz(call, course_id, &assignment, quiz_id).await?;
    canvas_db::assignment_versions::load_attrs(pool, id).await?;
    Ok(Some(AssignmentDestroy { assignment, cascade }))
}

/// Quiz#destroy saves the quiz first. Its inline statistics see the
/// recomputed scores after the assignment's save.
pub(super) async fn destroy_quiz_assignment(
    call: &Call,
    course: &Course,
    plan: AssignmentDestroy,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_db::assignments_store as adb;
    let pool = call.ctx.app.db.default_pool();
    let course_id = course.id;
    let AssignmentDestroy { assignment, cascade } = plan;
    let lead = super::index_page::QUIZ_ASSIGNMENT_VERSION_LEAD;
    cascade.apply(call, course, &assignment, assignment.id, Some(lead), true, now)
        .await
        .map_err(Fallback::after_write)?;
    if call.ctx.app.test_mode && adb::course_has_student_enrollments(pool, course_id).await.map_err(Fallback::after_write)? {
        canvas_db::score_statistics::update(pool, course_id, now).await.map_err(Fallback::after_write)?;
    }
    Ok(())
}

/// Quiz#build_assignment and the ungraded branch of Quiz#update_assignment.
/// The controllers have already validated the incoming quiz and snapshotted
/// its old assignment id. A new assignment must exist before saving the quiz,
/// but its students' submissions must see the final quiz dates and points.
pub(super) enum AssignmentChange {
    Unchanged,
    Add(i64, crate::routes::assignments::NewAssignmentSave, bool),
    Remove(i64),
}

impl AssignmentChange {
    pub(super) async fn prepare(
        call: &Call, course: &Course, quiz: &mut QuizRow, graded: bool, now: NaiveDateTime,
    ) -> Result<Self, Fallback> {
        let pool = call.ctx.app.db.default_pool();
        if graded == quiz.assignment_id.is_some() || quiz.is_deleted() {
            return Ok(Self::Unchanged);
        }
        if let Some(id) = quiz.assignment_id {
            quiz.assignment_id = None;
            quiz.last_assignment_id = Some(id);
            return Ok(Self::Remove(id));
        }
        let save = crate::routes::assignments::NewAssignmentSave::plan(
            call, course.id, "quiz assignment creation with late policy",
        ).await?;
        let group = match quiz.assignment_group_id {
            Some(id) => id,
            None => qdb::ensure_default_assignment_group_id(pool, course.id, course.root_account_id, now).await?,
        };
        let id = qdb::insert_quiz_linked_assignment(
            pool, course.id, course.root_account_id, group,
            quiz.title.as_deref().unwrap_or_default(), None, quiz.due_at, None, None, None,
            if quiz.is_published() { "published" } else { "unpublished" },
            quiz.only_visible_to_overrides, None, now,
        ).await?;
        quiz.assignment_id = Some(id);
        quiz.assignment_group_id = Some(group);
        Ok(Self::Add(id, save, quiz.is_published()))
    }

    pub(super) async fn refresh_students(&self, call: &Call, course: &Course, now: NaiveDateTime) -> Result<(), Fallback> {
        let Self::Add(id, save, published) = self else { return Ok(()); };
        save.after_create_with_state(
            &call.ctx.app, course.id, course.root_account_id, *id,
            call.ctx.login.as_ref().map(|l| l.user.id), "rust:quizzes#update", now, *published,
        ).await
    }

    pub(super) fn version_order(&self) -> &'static [&'static str] {
        match self {
            Self::Unchanged => &[],
            Self::Add(..) => &[
                "context_id", "points_possible", "quiz_type", "title", "workflow_state", "ip_filter",
                "time_limit", "hide_results", "show_correct_answers_at", "hide_correct_answers_at",
                "context_type", "description", "assignment_id", "cant_go_back",
                "show_correct_answers_last_attempt", "require_lockdown_browser_for_results",
                "assignment_group_id", "question_count", "due_at", "lock_at", "unlock_at",
            ],
            Self::Remove(_) => &[
                "context_id", "only_visible_to_overrides", "due_at", "points_possible", "quiz_type",
                "title", "workflow_state", "ip_filter", "time_limit", "hide_results",
                "show_correct_answers_at", "hide_correct_answers_at", "context_type", "description",
                "cant_go_back", "show_correct_answers_last_attempt", "assignment_id", "last_assignment_id",
                "require_lockdown_browser_for_results", "question_count", "lock_at", "unlock_at",
            ],
        }
    }

    // Quiz#update_assignment saves existing attempts before versioning the
    // quiz and relinking its overrides. Both the version IDs and dates depend
    // on that order.
    pub(super) async fn update_assignment(
        &self, call: &Call, course: &Course, quiz_id: i64, title: Option<&str>, now: NaiveDateTime,
    ) -> Result<(), Fallback> {
        use crate::routes::assignments::{self, RecomputeFrom, recompute_student_scores};
        let pool = call.ctx.app.db.default_pool();
        canvas_db::assignments_store::touch_course(pool, course.id, now).await?;
        if let Some(title) = title {
            let modules = canvas_db::modules_rows::sync_content_tags_title(pool, "Quizzes::Quiz", quiz_id, title, now).await?;
            canvas_db::modules_rows::touch_context_modules(pool, &modules, now).await?;
        }
        match *self {
            Self::Unchanged => Ok(()),
            Self::Add(id, ..) => {
                update_linked_submissions(call, course, quiz_id, id, false, now).await?;
                if qdb::find_course_quiz(pool, course.id, quiz_id).await?.is_some_and(|q| q.points_possible.is_some()) {
                    assignments::sync_new_quiz_points(call, course.id, id, now).await?;
                }
                Ok(())
            },
            Self::Remove(id) => {
                let pool = call.ctx.app.db.default_pool();
                if qdb::assignment_is_online_quiz(pool, id).await? {
                    qdb::soft_delete_assignment(pool, id, now).await?;
                }
                recompute_student_scores(call.ctx.app.test_mode, pool, course.id, RecomputeFrom::AfterSave, now).await?;
                update_linked_submissions(call, course, quiz_id, id, true, now).await?;
                canvas_db::assignments_store::destroy_assignment_content_tags(pool, id, now).await?;
                Ok(())
            }
        }
    }

    pub(super) async fn finish(
        &self, call: &Call, course: &Course, quiz_id: i64, now: NaiveDateTime,
    ) -> Result<(), Fallback> {
        let assignment = match self {
            Self::Unchanged => return Ok(()),
            Self::Add(id, ..) => Some(*id),
            Self::Remove(_) => None,
        };
        finish_assignment_link(call.ctx.app.db.default_pool(), course.id, quiz_id, assignment, now).await
    }
}

async fn update_linked_submissions(
    call: &Call, course: &Course, quiz_id: i64, assignment_id: i64, remove: bool, now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_jobs::ruby::{PerformableMethod, RubyJob, RubyOptions};
    let pool = call.ctx.app.db.default_pool();
    if !call.ctx.app.test_mode {
        let mut opts = RubyOptions::default();
        let method = if remove {
            opts.priority = canvas_jobs::queue::priority::HIGH;
            "destroy_related_submissions"
        } else {
            "update_existing_submissions"
        };
        let job = PerformableMethod::on_record("Quizzes::Quiz", quiz_id, method);
        let mut conn = pool.acquire().await?;
        canvas_jobs::ruby::enqueue(&mut conn, &RubyJob::PerformableMethod(job), &opts, now)
            .await.map_err(Fallback::after_write)?;
        return Ok(());
    }
    apply_quiz_links((&call.ctx).into(), Some(&call.ctx), &call.ctx.request_id(), course, quiz_id, assignment_id, remove, now).await
}

#[allow(clippy::too_many_arguments)]
pub async fn apply_quiz_links(
    env: crate::routes::modules::module_action::ActionEnv<'_>, request: Option<&crate::Ctx>,
    request_id: &str, course: &Course, quiz_id: i64, assignment_id: i64, remove: bool, now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = env.app.db.default_pool();
    if remove {
        use canvas_db::submissions_rows as sdb;
        let manual = canvas_db::assignments_store::assignment_post_manually(pool, course.id, assignment_id).await?;
        let affected = qdb::destroy_related_submissions(pool, quiz_id, assignment_id, now).await?;
        for (id, user, posted, destroyed) in affected {
            if !destroyed {
                sdb::refresh_submission_comments_count(pool, id).await?;
            }
            let unread = !destroyed && sdb::submission_has_unread_comments(pool, id, user).await?;
            sdb::participate_submission(
                pool, id, course.id, user, course.root_account_id, "comment",
                if unread { "unread" } else { "read" }, !manual || posted, now,
            ).await?;
        }
    } else {
        let quiz = qdb::find_course_quiz(pool, course.id, quiz_id).await?.ok_or(Fallback::AFTER_WRITE)?;
        for row in qdb::submissions_to_relink(pool, quiz_id).await? {
            let Some(user) = row.user_id else { continue };
            let new_link = row.submission_id.is_none().then_some(row.id);
            if matches!(row.workflow_state.as_str(), "complete" | "pending_review") {
                super::submit::save_linked_grade(env, request, request_id, course, &quiz, row, false, now).await?;
            } else if row.submission_id.is_none() {
                let sub = canvas_db::submissions_grading::find_or_create_submission_full(
                    pool, course.id, assignment_id, user, course.root_account_id, now,
                ).await?;
                qdb::set_quiz_submission_submission_id(pool, row.id, sub.id).await?;
            }
            if let Some(id) = new_link {
                qdb::touch_linked_quiz_submission(pool, id, now).await?;
            }
        }
    }
    Ok(())
}
/// The worker and the outstanding-submissions endpoint use the same
/// autosubmission checks, answer grading, versioning and module callbacks.
pub async fn grade_pending(
    ctx: &crate::Ctx,
    course: &canvas_db::serializer_rows::Course,
    quiz: &QuizRow,
    submissions: Vec<QuizSubmissionRow>,
    timer_disabled: bool,
    by_course: bool,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let mut pending = Vec::new();
    for sub in submissions {
        if submission_needs_grading_full(
            pool,
            course.id,
            quiz,
            &sub,
            now,
            timer_disabled,
            false,
            false,
        )
        .await?
        {
            pending.push(sub);
        }
    }
    for sub in pending {
        super::submit::grade_pending_submission(
            ctx, "http://localhost", course, quiz, sub, now, by_course,
        ).await?;
    }
    Ok(())
}
