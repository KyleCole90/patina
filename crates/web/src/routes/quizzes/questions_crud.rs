//! Classic Quiz Question CRUD (`Quizzes::QuizQuestionsController` `create` / `update`):
//! - `POST /api/v1/courses/{course_id}/quizzes/{quiz_id}/questions(.json)`
//! - `PUT  /api/v1/courses/{course_id}/quizzes/{quiz_id}/questions/{id}`
//! - `POST /courses/{course_id}/quizzes/{quiz_id}/questions`
//! - `POST /courses/{course_id}/quizzes/{quiz_id}/questions/{id}` (dispatches `_method=put|delete`)
//! - `PUT  /courses/{course_id}/quizzes/{quiz_id}/questions/{id}`
//! - `GET  /courses/{course_id}/quizzes/{quiz_id}/questions/{id}`
//!
//! Ported directly from:
//! - `app/controllers/quizzes/quiz_questions_controller.rb`
//! - `app/models/quizzes/quiz_question.rb`
//! - `app/models/assessment_question.rb`
//! - `app/models/quizzes/quiz_question/{question_data,answer_group,raw_fields}.rb`
//! - `app/models/quizzes/quiz_question/answer_parsers/*.rb`
//!
//! Security: strictly requires `rights.update` on the quiz before creating, updating,
//! or viewing any question, and checks master-course restrictions before mutating.

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_core::yaml;
use canvas_db::quizzes_store::{self as qdb, AssessmentQuestionRow, QuizQuestionRow};
use serde_json::{Map, Number, Value, json};

use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, unauthorized,
};
use super::common::{
    decode_yaml_json, eval_course_perms, eval_quiz_rights, fmt_time, json_to_yaml,
    load_course_perm, load_observer_context, parse_id, serialize_question_json,
    site_admin_feature_enabled,
};
use super::groups_questions_api;
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};

const MAX_COMMENT_BYTES: usize = 5 * 1024;
const MAX_TEXT_BYTES: usize = 16 * 1024;

/// `did_edit`'s save of a `created` quiz. A graded quiz with no assignment yet
/// (an API create without a `quiz_type` leaves one) gets `build_assignment`
/// on that save; [`FirstEdit::plan`] runs before any write.
struct FirstEdit {
    build: Option<crate::routes::assignments::NewAssignmentSave>,
}

impl FirstEdit {
    async fn plan(call: &Call, course_id: i64, quiz: &qdb::QuizRow) -> Result<Self, Fallback> {
        if quiz.workflow_state != "created" || quiz.assignment_id.is_some() || !quiz.is_graded() {
            return Ok(Self { build: None });
        }
        let pool = call.ctx.app.db.default_pool();
        if qdb::quiz_assignment_build_blockers(pool, quiz.id).await? {
            return Err(Fallback("quiz build_assignment with overrides or module items"));
        }
        let slm = crate::routes::assignments::NewAssignmentSave::plan(
            call,
            course_id,
            "quiz build_assignment test_mode sync SLM edge case",
        )
        .await?;
        Ok(Self { build: Some(slm) })
    }

    #[allow(clippy::too_many_arguments)]
    async fn did_edit(
        &self,
        call: &Call,
        course_id: i64,
        root_account_id: i64,
        quiz: &qdb::QuizRow,
        before: &canvas_db::assignment_versions::RowAttrs,
        points: Option<f64>,
        count: i32,
        me: Option<i64>,
        now: chrono::NaiveDateTime,
    ) -> Result<(), Fallback> {
        let pool = call.ctx.app.db.default_pool();
        let Some(slm) = &self.build else {
            qdb::mark_quiz_did_edit(pool, before, None, points, count, now).await?;
            return Ok(());
        };
        let group_id = match quiz.assignment_group_id {
            Some(id) => id,
            None => qdb::ensure_default_assignment_group_id(pool, course_id, root_account_id).await?,
        };
        // `build_assignment` saves title, due date, group and workflow; the
        // quiz's `update_assignment` then syncs the rest, points included
        let aid = qdb::insert_quiz_linked_assignment(
            pool,
            course_id,
            root_account_id,
            group_id,
            quiz.title.as_deref().unwrap_or_default(),
            quiz.description.as_deref(),
            quiz.due_at,
            quiz.lock_at,
            quiz.unlock_at,
            None,
            "unpublished",
            quiz.only_visible_to_overrides,
            None,
            now,
        )
        .await?;
        qdb::set_quiz_assignment(pool, quiz.id, aid, group_id).await?;
        qdb::mark_quiz_did_edit(pool, before, Some((aid, group_id)), points, count, now).await?;
        slm.after_create(call, course_id, root_account_id, aid, me, "rust:quizzes/quiz_questions#create", now).await
    }
}

// ============================================================================
// Route entrypoints
// ============================================================================

fn add_web_no_store(mut res: Response) -> Response {
    if res.status() == axum::http::StatusCode::OK {
        let h = res.headers_mut();
        h.insert(
            axum::http::header::PRAGMA,
            axum::http::HeaderValue::from_static("no-cache"),
        );
        h.insert(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        );
    }
    res
}

pub async fn web_questions_create(
    state: State<AppState>,
    path: Path<(String, String)>,
    req: Request,
) -> Response {
    let is_xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let res = questions_create(state, path, req).await;
    if is_xhr { res } else { add_web_no_store(res) }
}

pub async fn web_questions_post_item(
    state: State<AppState>,
    path: Path<(String, String, String)>,
    req: Request,
) -> Response {
    add_web_no_store(questions_post_item(state, path, req).await)
}

pub async fn questions_create(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        questions_create_action(call, course_id, quiz_id, lang)
    })
    .await
}

pub async fn questions_update(
    State(app): State<AppState>,
    Path((course_id, quiz_id, question_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        questions_update_action(call, course_id, quiz_id, question_id, lang)
    })
    .await
}

/// Handles `POST /courses/{course_id}/quizzes/{quiz_id}/questions/{id}` with
/// Rails `_method` form tunneling (`_method=put` or `_method=delete`).
pub async fn questions_post_item(
    State(app): State<AppState>,
    Path((course_id, quiz_id, question_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let form = req
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| {
            ct.starts_with("application/x-www-form-urlencoded")
                || ct.starts_with("multipart/form-data")
        });
    api::serve_json(app, req, move |call| async move {
        if !form {
            return Err(Fallback::NO_ROUTE);
        }
        let method = call
            .params
            .get("_method")
            .unwrap_or("")
            .to_ascii_lowercase();
        match method.as_str() {
            "put" | "patch" => {
                questions_update_action(call, course_id, quiz_id, question_id, lang).await
            }
            "delete" => {
                groups_questions_api::questions_destroy_action(
                    call,
                    course_id,
                    quiz_id,
                    question_id,
                    lang,
                )
                .await
            }
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

// ============================================================================
// HTML sanitization & Param conversion helpers
// ============================================================================

/// Text Rails' `process_incoming_html_content` would rewrite (file links,
/// context paths, `$CANVAS_` tokens). clean_canvas alone can't match it.
fn needs_rails_link_processing(s: &str) -> bool {
    s.contains("/courses/")
        || s.contains("/users/")
        || s.contains("/media_attachments_iframe/")
        || s.contains("/files/")
        || s.contains("$CANVAS_")
        || s.contains("instructure_file_link")
}

#[allow(dead_code)]
pub(super) fn param_to_json_pub(p: &Param) -> Value {
    param_to_json(p)
}

fn param_to_json(p: &Param) -> Value {
    match p {
        Param::Null => Value::Null,
        Param::Bool(b) => Value::Bool(*b),
        Param::Num(s) => {
            if let Ok(i) = s.parse::<i64>() {
                Value::Number(i.into())
            } else if let Ok(f) = s.parse::<f64>() {
                Number::from_f64(f).map(Value::Number).unwrap_or(Value::Null)
            } else {
                Value::String(s.clone())
            }
        }
        Param::Str(s) => Value::String(s.clone()),
        Param::List(items) => Value::Array(items.iter().map(param_to_json).collect()),
        Param::Hash(map) => {
            let mut obj = Map::new();
            for (k, v) in map {
                obj.insert(k.clone(), param_to_json(v));
            }
            Value::Object(obj)
        }
    }
}

fn val_to_string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// Ruby `String#to_f` / `Numeric#to_f` / `nil.to_f` semantics.
fn ruby_to_f64(v: Option<&Value>) -> f64 {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(_)) => 0.0,
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                return 0.0;
            }
            // Match Ruby's prefix float parsing (e.g. "10" -> 10.0, "3.5pts" -> 3.5)
            let mut end = 0usize;
            let bytes = t.as_bytes();
            if bytes.first().is_some_and(|&b| b == b'+' || b == b'-') {
                end += 1;
            }
            let mut seen_dot = false;
            let mut seen_exp = false;
            while end < bytes.len() {
                let b = bytes[end];
                if b.is_ascii_digit() {
                    end += 1;
                } else if b == b'.' && !seen_dot && !seen_exp {
                    seen_dot = true;
                    end += 1;
                } else if (b == b'e' || b == b'E') && !seen_exp && end > 0 {
                    seen_exp = true;
                    end += 1;
                    if end < bytes.len() && (bytes[end] == b'+' || bytes[end] == b'-') {
                        end += 1;
                    }
                } else {
                    break;
                }
            }
            t[..end].parse::<f64>().unwrap_or(0.0)
        }
        _ => 0.0,
    }
}

/// Ruby `String#to_i` / `Numeric#to_i` / `nil.to_i` semantics.
fn ruby_to_i64(v: Option<&Value>) -> i64 {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(_)) => 0,
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        Some(Value::String(s)) => {
            let t = s.trim();
            let mut end = 0usize;
            let bytes = t.as_bytes();
            if bytes.first().is_some_and(|&b| b == b'+' || b == b'-') {
                end += 1;
            }
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            t[..end].parse::<i64>().unwrap_or(0)
        }
        _ => 0,
    }
}

fn f64_val(f: f64) -> Value {
    Number::from_f64(f)
        .map(Value::Number)
        .unwrap_or_else(|| Value::Number(0.into()))
}

fn random_answer_id(taken: &mut HashSet<i64>) -> i64 {
    let mut buf = [0u8; 4];
    loop {
        getrandom::fill(&mut buf).expect("OS randomness");
        let id = (u32::from_le_bytes(buf) % 9999 + 1) as i64;
        if taken.insert(id) {
            return id;
        }
    }
}

fn assign_unique_id(suggested: Option<i64>, taken: &mut HashSet<i64>) -> i64 {
    if let Some(id) = suggested {
        if id > 0 && taken.insert(id) {
            return id;
        }
    }
    random_answer_id(taken)
}

fn fetch_any<'a>(map: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a Value> {
    for &k in keys {
        if let Some(v) = map.get(k) {
            if !v.is_null() {
                return Some(v);
            }
        }
    }
    None
}

fn fetch_str(map: &Map<String, Value>, keys: &[&str], default: &str) -> String {
    fetch_any(map, keys)
        .map(val_to_string)
        .unwrap_or_else(|| default.to_string())
}

fn fetch_str_enforced(
    map: &Map<String, Value>,
    keys: &[&str],
    default: &str,
    max_len: usize,
) -> Result<String, Fallback> {
    let s = fetch_str(map, keys, default);
    if s.chars().count() > max_len {
        let label = keys.first().copied().unwrap_or("field").replace('_', " ");
        return Err(Fallback::raised(
            "Quizzes::QuizQuestion::RawFields::FieldTooLongError",
            format!("{label} is too long, max length is {max_len} characters"),
        ));
    }
    Ok(s)
}

/// Links whose saves also write attachment associations (`LinkedAttachmentHandler`).
fn has_file_links(s: &str) -> bool {
    s.contains("/files/")
        || s.contains("$CANVAS_")
        || s.contains("/media_attachments_iframe/")
        || s.contains("/media_attachments/")
        || s.contains("instructure_file_link")
}

/// `links_processed`: the controller already ran `process_incoming_html_content`
/// on this value, so only file links still need Rails.
fn fetch_sanitized_enforced(
    map: &Map<String, Value>,
    keys: &[&str],
    default: &str,
    max_len: usize,
    links_processed: bool,
    allow_files: bool,
) -> Result<String, Fallback> {
    let s = fetch_str_enforced(map, keys, default, max_len)?;
    if if links_processed { !allow_files && has_file_links(&s) } else { needs_rails_link_processing(&s) } {
        return Err(Fallback("quiz_questions html link processing"));
    }
    crate::user_content::sanitize(&s)
}

fn extract_answers_list(raw: Option<&Value>) -> Result<Vec<Map<String, Value>>, Fallback> {
    match raw {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(arr)) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                match item {
                    Value::Object(m) => out.push(m.clone()),
                    Value::Null => return Err(Fallback::nil_method("key?")),
                    Value::Bool(true) => return Err(Fallback::raised("NoMethodError", "undefined method 'key?' for true".into())),
                    Value::Bool(false) => return Err(Fallback::raised("NoMethodError", "undefined method 'key?' for false".into())),
                    Value::String(_) => return Err(Fallback::raised("NoMethodError", "undefined method 'key?' for an instance of String".into())),
                    Value::Number(_) => return Err(Fallback::raised("NoMethodError", "undefined method 'key?' for an instance of Integer".into())),
                    Value::Array(_) => return Err(Fallback::raised("NoMethodError", "undefined method 'key?' for an instance of Array".into())),
                }
            }
            Ok(out)
        }
        Some(Value::Object(map)) => {
            let mut slots: Vec<Option<Map<String, Value>>> = Vec::new();
            for (k, v) in map {
                let idx = crate::api::paginate::ruby_to_i(k);
                if idx < 0 || idx > 10_000 {
                    return Err(Fallback::raised("IndexError", format!("index {idx} too small for array")));
                }
                let idx = idx as usize;
                let m = match v {
                    Value::Object(m) => m.clone(),
                    Value::Null => return Err(Fallback::nil_method("key?")),
                    _ => return Err(Fallback::raised("NoMethodError", "undefined method 'key?' for an instance of String".into())),
                };
                if slots.len() <= idx {
                    slots.resize(idx + 1, None);
                }
                slots[idx] = Some(m);
            }
            let mut out = Vec::with_capacity(slots.len());
            for slot in slots {
                match slot {
                    Some(m) => out.push(m),
                    None => return Err(Fallback::nil_method("key?")),
                }
            }
            Ok(out)
        }
        Some(Value::String(_)) => Err(Fallback::raised("NoMethodError", "undefined method 'each' for an instance of String".into())),
        Some(Value::Number(_)) => Err(Fallback::raised("NoMethodError", "undefined method 'each' for an instance of Integer".into())),
        Some(Value::Bool(true)) => Err(Fallback::raised("NoMethodError", "undefined method 'each' for true".into())),
        Some(Value::Bool(false)) => Err(Fallback::raised("NoMethodError", "undefined method 'each' for false".into())),
    }
}

fn set_correct_if_none(answers: &mut [Map<String, Value>]) {
    if answers.is_empty() {
        return;
    }
    let has_correct = answers
        .iter()
        .any(|a| ruby_to_i64(a.get("weight")) == 100);
    if !has_correct {
        answers[0].insert("weight".into(), f64_val(100.0));
    }
}

#[allow(dead_code)]
pub(super) fn build_question_data_pub(
    incoming: &Map<String, Value>,
    previous: Option<&Map<String, Value>>,
    assessment_question_id: Option<i64>,
) -> Result<Map<String, Value>, Fallback> {
    if regrade_option(incoming).is_some() {
        return Err(Fallback("question bank regrade_option"));
    }
    build_question_data(incoming, previous, assessment_question_id, false, false)
}

/// `QuizQuestionsController`'s `process_incoming_html_content` on `question_text`
/// and each answer's `answer_html` and `answer_comment_html`. Links to files
/// (whose saves also associate attachments) go to Rails.
async fn process_incoming_question_html(
    call: &Call,
    incoming: &mut Map<String, Value>,
) -> Result<(), Fallback> {
    async fn one(call: &Call, v: Option<&mut Value>) -> Result<(), Fallback> {
        let Some(Value::String(s)) = v else {
            return Ok(());
        };
        if s.trim().is_empty() {
            return Ok(());
        }
        *s = crate::user_content::process_incoming(&crate::user_content::Req::from(call), s).await?;
        Ok(())
    }
    one(call, incoming.get_mut("question_text")).await?;
    let answers: Vec<&mut Value> = match incoming.get_mut("answers") {
        Some(Value::Array(a)) => a.iter_mut().collect(),
        Some(Value::Object(m)) => m.values_mut().collect(),
        _ => Vec::new(),
    };
    for a in answers {
        if let Value::Object(am) = a {
            for key in ["answer_html", "answer_comment_html"] {
                one(call, am.get_mut(key)).await?;
            }
        }
    }
    Ok(())
}

/// `QuizQuestion#update_attachment_associations`' html: the question's HTML
/// fields, then each answer's `html` and `comments_html`, joined by newlines.
fn question_html_for_associations(qd: &Map<String, Value>) -> String {
    let present = |v: Option<&Value>| v.and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_string);
    let mut all: Vec<String> = Vec::new();
    for f in super::common::QUESTION_HTML_FIELDS {
        all.extend(present(qd.get(*f)));
    }
    if let Some(Value::Array(answers)) = qd.get("answers") {
        for a in answers {
            for f in ["html", "comments_html"] {
                all.extend(present(a.get(f)));
            }
        }
    }
    all.join("\n")
}

/// `valid_regrade_option?(data[:regrade_option])`: the option a question
/// update records for the quiz's next regrade.
fn regrade_option(incoming: &Map<String, Value>) -> Option<&str> {
    const REGRADE_OPTIONS: &[&str] =
        &["full_credit", "current_and_previous_correct", "current_correct_only", "no_regrade", "disabled"];
    incoming.get("regrade_option").and_then(Value::as_str).filter(|o| REGRADE_OPTIONS.contains(o))
}

/// Port of `AssessmentQuestion.parse_question` + `Quizzes::QuizQuestion::QuestionData.generate`
/// + `AnswerGroup.generate` + `QuizQuestion#validate_blank_questions`.
fn build_question_data(
    incoming: &Map<String, Value>,
    previous: Option<&Map<String, Value>>,
    assessment_question_id: Option<i64>,
    processed: bool,
    // file links may stay (the save associates them; nothing translates them)
    allow_files: bool,
) -> Result<Map<String, Value>, Fallback> {
    // Merge previous + incoming.compact, sliced to AssessmentQuestion.parse_question allowlist
    const ALLOWED_KEYS: &[&str] = &[
        "id",
        "regrade_option",
        "points_possible",
        "correct_comments",
        "incorrect_comments",
        "neutral_comments",
        "question_type",
        "question_name",
        "question_text",
        "answers",
        "formulas",
        "variables",
        "answer_tolerance",
        "formula_decimal_places",
        "matching_answer_incorrect_matches",
        "matches",
        "correct_comments_html",
        "incorrect_comments_html",
        "neutral_comments_html",
        "text_after_answers",
        "allow_partial_credit",
    ];

    let mut merged = Map::new();
    if let Some(prev) = previous {
        for (k, v) in prev {
            if ALLOWED_KEYS.contains(&k.as_str()) {
                merged.insert(k.clone(), v.clone());
            }
        }
    }
    for (k, v) in incoming {
        if !v.is_null() && ALLOWED_KEYS.contains(&k.as_str()) {
            merged.insert(k.clone(), v.clone());
        }
    }
    if !merged.contains_key("question_name") {
        if let Some(n) = incoming.get("name").filter(|v| !v.is_null()) {
            merged.insert("question_name".into(), n.clone());
        }
    }

    // Clear non-html comments when *_comments_html is explicitly blank and non-html is blank
    for (html_k, plain_k) in [
        ("correct_comments_html", "correct_comments"),
        ("incorrect_comments_html", "incorrect_comments"),
        ("neutral_comments_html", "neutral_comments"),
    ] {
        if incoming.contains_key(html_k) {
            let h_blank = incoming
                .get(html_k)
                .map(val_to_string)
                .is_none_or(|s| s.trim().is_empty());
            let p_blank = incoming
                .get(plain_k)
                .map(val_to_string)
                .is_none_or(|s| s.trim().is_empty());
            if h_blank && p_blank {
                merged.remove(plain_k);
            }
        }
    }

    let qtype = fetch_str(&merged, &["question_type"], "text_only_question");

    let mut q = Map::new();
    let qid_val = fetch_any(&merged, &["answer_id", "id"])
        .cloned()
        .unwrap_or(Value::Null);
    q.insert("id".into(), qid_val);
    q.insert(
        "regrade_option".into(),
        merged
            .get("regrade_option")
            .cloned()
            .unwrap_or(Value::Bool(false)),
    );
    q.insert(
        "points_possible".into(),
        f64_val(ruby_to_f64(merged.get("points_possible"))),
    );
    q.insert(
        "correct_comments".into(),
        Value::String(fetch_str_enforced(
            &merged,
            &["correct_comments"],
            "",
            MAX_COMMENT_BYTES,
        )?),
    );
    q.insert(
        "incorrect_comments".into(),
        Value::String(fetch_str_enforced(
            &merged,
            &["incorrect_comments"],
            "",
            MAX_COMMENT_BYTES,
        )?),
    );
    q.insert(
        "neutral_comments".into(),
        Value::String(fetch_str_enforced(
            &merged,
            &["neutral_comments"],
            "",
            MAX_COMMENT_BYTES,
        )?),
    );
    q.insert(
        "correct_comments_html".into(),
        Value::String(fetch_sanitized_enforced(
            &merged,
            &["correct_comments_html"],
            "",
            MAX_COMMENT_BYTES, false, false)?),
    );
    q.insert(
        "incorrect_comments_html".into(),
        Value::String(fetch_sanitized_enforced(
            &merged,
            &["incorrect_comments_html"],
            "",
            MAX_COMMENT_BYTES, false, false)?),
    );
    q.insert(
        "neutral_comments_html".into(),
        Value::String(fetch_sanitized_enforced(
            &merged,
            &["neutral_comments_html"],
            "",
            MAX_COMMENT_BYTES, false, false)?),
    );

    q.insert("question_type".into(), Value::String(qtype.clone()));
    let mut qname = fetch_str(&merged, &["question_name"], "Question");
    if qname.trim().is_empty() {
        qname = "Question".to_string();
    }
    q.insert("question_name".into(), Value::String(qname.clone()));
    q.insert("name".into(), Value::String(qname));
    q.insert(
        "question_text".into(),
        Value::String(fetch_sanitized_enforced(
            &merged,
            &["question_text"],
            "Question text",
            MAX_TEXT_BYTES, processed && incoming.contains_key("question_text"), allow_files)?),
    );
    // `question[:answers] = fields.fetch_any(:answers, [])` holds the key's place
    // ahead of `text_after_answers`; the parsed answers replace it below
    q.insert("answers".into(), Value::Array(Vec::new()));
    let text_after = fetch_sanitized_enforced(&merged, &["text_after_answers"], "", MAX_TEXT_BYTES, false, false)?;
    q.insert("text_after_answers".into(), Value::String(text_after));

    let raw_answers = extract_answers_list(merged.get("answers"))?;
    let mut taken_ids: HashSet<i64> = HashSet::new();
    let mut parsed_answers: Vec<Map<String, Value>> = Vec::with_capacity(raw_answers.len());

    match qtype.as_str() {
        "multiple_choice_question" => {
            for ans in &raw_answers {
                let suggested = fetch_any(ans, &["id", "answer_id"]).map(|v| ruby_to_i64(Some(v)));
                let id = assign_unique_id(suggested, &mut taken_ids);
                let text = fetch_str_enforced(ans, &["answer_text", "text"], "", MAX_TEXT_BYTES)?;
                let html = fetch_sanitized_enforced(ans, &["answer_html", "html"], "", MAX_TEXT_BYTES, processed && ans.contains_key("answer_html"), allow_files)?;
                let comments =
                    fetch_str_enforced(ans, &["answer_comment", "comments"], "", MAX_TEXT_BYTES)?;
                let comments_html = fetch_sanitized_enforced(
                    ans,
                    &["answer_comment_html", "comments_html"],
                    "",
                    MAX_TEXT_BYTES, processed && ans.contains_key("answer_comment_html"), allow_files)?;
                let weight = ruby_to_f64(fetch_any(ans, &["answer_weight", "weight"]));

                let mut m = Map::new();
                m.insert("id".into(), Value::Number(id.into()));
                m.insert("text".into(), Value::String(text));
                m.insert("html".into(), Value::String(html));
                m.insert("comments".into(), Value::String(comments));
                m.insert("comments_html".into(), Value::String(comments_html));
                m.insert("weight".into(), f64_val(weight));
                parsed_answers.push(m);
            }
            set_correct_if_none(&mut parsed_answers);
        }
        "true_false_question" => {
            for ans in &raw_answers {
                let suggested = fetch_any(ans, &["id", "answer_id"]).map(|v| ruby_to_i64(Some(v)));
                let id = assign_unique_id(suggested, &mut taken_ids);
                let text = fetch_str(ans, &["answer_text", "text"], "");
                let comments =
                    fetch_str_enforced(ans, &["answer_comment", "comments"], "", MAX_TEXT_BYTES)?;
                let comments_html = fetch_sanitized_enforced(
                    ans,
                    &["answer_comment_html", "comments_html"],
                    "",
                    MAX_TEXT_BYTES, processed && ans.contains_key("answer_comment_html"), allow_files)?;
                let weight = ruby_to_i64(fetch_any(ans, &["answer_weight", "weight"]));

                let mut m = Map::new();
                m.insert("comments".into(), Value::String(comments));
                m.insert("comments_html".into(), Value::String(comments_html));
                m.insert("text".into(), Value::String(text));
                m.insert("weight".into(), Value::Number(weight.into()));
                m.insert("id".into(), Value::Number(id.into()));
                parsed_answers.push(m);
            }
        }
        "multiple_answers_question" => {
            for ans in &raw_answers {
                let suggested = fetch_any(ans, &["id"]).map(|v| ruby_to_i64(Some(v)));
                let id = assign_unique_id(suggested, &mut taken_ids);
                let text = fetch_str_enforced(ans, &["answer_text", "text"], "", MAX_TEXT_BYTES)?;
                let comments =
                    fetch_str_enforced(ans, &["answer_comment", "comments"], "", MAX_TEXT_BYTES)?;
                let comments_html = fetch_sanitized_enforced(
                    ans,
                    &["answer_comment_html", "comments_html"],
                    "",
                    MAX_TEXT_BYTES, processed && ans.contains_key("answer_comment_html"), allow_files)?;
                let weight = ruby_to_f64(fetch_any(ans, &["answer_weight", "weight"]));

                let mut m = Map::new();
                m.insert("id".into(), Value::Number(id.into()));
                m.insert("text".into(), Value::String(text));
                m.insert("comments".into(), Value::String(comments));
                m.insert("comments_html".into(), Value::String(comments_html));
                m.insert("weight".into(), f64_val(weight));
                let raw_html = fetch_str(ans, &["answer_html"], "");
                if !raw_html.trim().is_empty() {
                    let clean_html = if if processed && ans.contains_key("answer_html") {
                        !allow_files && has_file_links(&raw_html)
                    } else {
                        needs_rails_link_processing(&raw_html)
                    } {
                        return Err(Fallback("quiz_questions html link processing"));
                    } else {
                        crate::user_content::sanitize(&raw_html)?
                    };
                    m.insert("html".into(), Value::String(clean_html));
                }
                parsed_answers.push(m);
            }
            set_correct_if_none(&mut parsed_answers);
        }
        "short_answer_question" => {
            for ans in &raw_answers {
                let text = fetch_str_enforced(ans, &["answer_text", "text"], "", MAX_TEXT_BYTES)?;
                // `validate_blank_questions` rejects answers with empty `text`
                if text.is_empty() {
                    continue;
                }
                let suggested = fetch_any(ans, &["id", "answer_id"]).map(|v| ruby_to_i64(Some(v)));
                let id = assign_unique_id(suggested, &mut taken_ids);
                let comments =
                    fetch_str_enforced(ans, &["answer_comment", "comments"], "", MAX_TEXT_BYTES)?;
                let comments_html = fetch_sanitized_enforced(
                    ans,
                    &["answer_comment_html", "comments_html"],
                    "",
                    MAX_TEXT_BYTES, processed && ans.contains_key("answer_comment_html"), allow_files)?;
                let mut m = Map::new();
                m.insert("id".into(), Value::Number(id.into()));
                m.insert("text".into(), Value::String(text));
                m.insert("comments".into(), Value::String(comments));
                m.insert("comments_html".into(), Value::String(comments_html));
                m.insert("weight".into(), Value::Number(100.into()));
                parsed_answers.push(m);
            }
        }
        "fill_in_multiple_blanks_question" => {
            for ans in &raw_answers {
                let text = fetch_str_enforced(ans, &["answer_text", "text"], "", MAX_TEXT_BYTES)?;
                // `validate_blank_questions` rejects answers with empty `text`
                if text.is_empty() {
                    continue;
                }
                let suggested = fetch_any(ans, &["id"]).map(|v| ruby_to_i64(Some(v)));
                let id = assign_unique_id(suggested, &mut taken_ids);
                let comments =
                    fetch_str_enforced(ans, &["answer_comment", "comments"], "", MAX_TEXT_BYTES)?;
                let comments_html = fetch_sanitized_enforced(
                    ans,
                    &["answer_comment_html", "comments_html"],
                    "",
                    MAX_TEXT_BYTES, processed && ans.contains_key("answer_comment_html"), allow_files)?;
                let weight = ruby_to_f64(fetch_any(ans, &["answer_weight", "weight"]));
                let blank_id = fetch_str_enforced(ans, &["blank_id"], "", MAX_TEXT_BYTES)?;

                let mut m = Map::new();
                m.insert("id".into(), Value::Number(id.into()));
                m.insert("text".into(), Value::String(text));
                m.insert("comments".into(), Value::String(comments));
                m.insert("comments_html".into(), Value::String(comments_html));
                m.insert("weight".into(), f64_val(weight));
                m.insert("blank_id".into(), Value::String(blank_id));
                parsed_answers.push(m);
            }
        }
        "multiple_dropdowns_question" => {
            let mut var_has_correct: Vec<(String, bool)> = Vec::new();
            for ans in &raw_answers {
                let suggested = fetch_any(ans, &["id", "answer_id"]).map(|v| ruby_to_i64(Some(v)));
                let id = assign_unique_id(suggested, &mut taken_ids);
                let text = fetch_str_enforced(ans, &["answer_text", "text"], "", MAX_TEXT_BYTES)?;
                let comments =
                    fetch_str_enforced(ans, &["answer_comment", "comments"], "", MAX_TEXT_BYTES)?;
                let comments_html = fetch_sanitized_enforced(
                    ans,
                    &["answer_comment_html", "comments_html"],
                    "",
                    MAX_TEXT_BYTES, processed && ans.contains_key("answer_comment_html"), allow_files)?;
                let weight = ruby_to_f64(fetch_any(ans, &["answer_weight", "weight"]));
                let blank_id = fetch_str_enforced(ans, &["blank_id"], "", MAX_TEXT_BYTES)?;

                let is_corr = (weight as i64) == 100;
                if let Some(entry) = var_has_correct.iter_mut().find(|(b, _)| b == &blank_id) {
                    if is_corr {
                        entry.1 = true;
                    }
                } else {
                    var_has_correct.push((blank_id.clone(), is_corr));
                }

                let mut m = Map::new();
                m.insert("id".into(), Value::Number(id.into()));
                m.insert("text".into(), Value::String(text));
                m.insert("comments".into(), Value::String(comments));
                m.insert("comments_html".into(), Value::String(comments_html));
                m.insert("weight".into(), f64_val(weight));
                m.insert("blank_id".into(), Value::String(blank_id));
                parsed_answers.push(m);
            }
            for (var, found) in var_has_correct {
                if !found {
                    if let Some(a) = parsed_answers
                        .iter_mut()
                        .find(|a| a.get("blank_id").and_then(Value::as_str) == Some(var.as_str()))
                    {
                        a.insert("weight".into(), Value::Number(100.into()));
                    }
                }
            }
        }
        "numerical_question" => {
            for ans in &raw_answers {
                let suggested = fetch_any(ans, &["id"]).map(|v| ruby_to_i64(Some(v)));
                let id = assign_unique_id(suggested, &mut taken_ids);
                let text = fetch_str_enforced(ans, &["answer_text", "text"], "", MAX_TEXT_BYTES)?;
                let comments =
                    fetch_str_enforced(ans, &["answer_comment", "comments"], "", MAX_TEXT_BYTES)?;
                let comments_html = fetch_sanitized_enforced(
                    ans,
                    &["answer_comment_html", "comments_html"],
                    "",
                    MAX_TEXT_BYTES, processed && ans.contains_key("answer_comment_html"), allow_files)?;
                let num_type = fetch_str(ans, &["numerical_answer_type"], "");

                let mut m = Map::new();
                m.insert("id".into(), Value::Number(id.into()));
                m.insert("text".into(), Value::String(text));
                m.insert("comments".into(), Value::String(comments));
                m.insert("comments_html".into(), Value::String(comments_html));
                m.insert("weight".into(), Value::Number(100.into()));
                match num_type.as_str() {
                    "exact_answer" => {
                        m.insert(
                            "numerical_answer_type".into(),
                            Value::String("exact_answer".into()),
                        );
                        m.insert(
                            "exact".into(),
                            f64_val(ruby_to_f64(fetch_any(ans, &["answer_exact", "exact"]))),
                        );
                        m.insert(
                            "margin".into(),
                            f64_val(ruby_to_f64(fetch_any(
                                ans,
                                &["answer_error_margin", "margin"],
                            ))),
                        );
                    }
                    "precision_answer" => {
                        m.insert(
                            "numerical_answer_type".into(),
                            Value::String("precision_answer".into()),
                        );
                        m.insert(
                            "approximate".into(),
                            f64_val(ruby_to_f64(fetch_any(
                                ans,
                                &["answer_approximate", "approximate"],
                            ))),
                        );
                        m.insert(
                            "precision".into(),
                            Value::Number(
                                ruby_to_i64(fetch_any(ans, &["answer_precision", "precision"]))
                                    .into(),
                            ),
                        );
                    }
                    _ => {
                        m.insert(
                            "numerical_answer_type".into(),
                            Value::String("range_answer".into()),
                        );
                        m.insert(
                            "start".into(),
                            f64_val(ruby_to_f64(fetch_any(
                                ans,
                                &["answer_range_start", "start"],
                            ))),
                        );
                        m.insert(
                            "end".into(),
                            f64_val(ruby_to_f64(fetch_any(ans, &["answer_range_end", "end"]))),
                        );
                    }
                }
                parsed_answers.push(m);
            }
        }
        "matching_question" => {
            let incorrect_matches =
                fetch_str(&merged, &["matching_answer_incorrect_matches"], "");
            q.insert(
                "matching_answer_incorrect_matches".into(),
                Value::String(incorrect_matches.clone()),
            );
            let mut match_ids: HashMap<String, i64> = HashMap::new();
            let mut taken_match_ids: HashSet<i64> = HashSet::new();
            let mut matches: Vec<Value> = Vec::new();
            let mut seen_match_texts: HashSet<String> = HashSet::new();

            for ans in &raw_answers {
                let suggested = fetch_any(ans, &["id"]).map(|v| ruby_to_i64(Some(v)));
                let id = assign_unique_id(suggested, &mut taken_ids);
                let left =
                    fetch_str_enforced(ans, &["answer_match_left", "left"], "", MAX_TEXT_BYTES)?;
                let right =
                    fetch_str_enforced(ans, &["answer_match_right", "right"], "", MAX_TEXT_BYTES)?;
                let comments =
                    fetch_str_enforced(ans, &["answer_comment", "comments"], "", MAX_TEXT_BYTES)?;
                let comments_html = fetch_sanitized_enforced(
                    ans,
                    &["answer_comment_html", "comments_html"],
                    "",
                    MAX_TEXT_BYTES, processed && ans.contains_key("answer_comment_html"), allow_files)?;
                let suggested_mid = fetch_any(ans, &["match_id"]).map(|v| ruby_to_i64(Some(v)));
                let mid = if let Some(&existing_mid) = match_ids.get(&right) {
                    existing_mid
                } else {
                    let generated = assign_unique_id(suggested_mid, &mut taken_match_ids);
                    match_ids.insert(right.clone(), generated);
                    generated
                };
                if seen_match_texts.insert(right.clone()) {
                    matches.push(json!({ "text": right, "match_id": mid }));
                }

                let mut m = Map::new();
                m.insert("id".into(), Value::Number(id.into()));
                m.insert("text".into(), Value::String(left.clone()));
                m.insert("left".into(), Value::String(left));
                m.insert("right".into(), Value::String(right));
                m.insert("comments".into(), Value::String(comments));
                m.insert("comments_html".into(), Value::String(comments_html));
                m.insert("match_id".into(), Value::Number(mid.into()));
                parsed_answers.push(m);
            }
            for line in incorrect_matches.split('\n') {
                if line.is_empty() && incorrect_matches.is_empty() {
                    continue;
                }
                let truncated: String = line.chars().take(256).collect();
                if !truncated.is_empty() && seen_match_texts.insert(truncated.clone()) {
                    let mid = assign_unique_id(None, &mut taken_match_ids);
                    matches.push(json!({ "text": truncated, "match_id": mid }));
                }
            }
            q.insert("matches".into(), Value::Array(matches));
        }
        "essay_question" => {
            let (comment, comments_html) = if let Some(first) = raw_answers.first() {
                (
                    fetch_str_enforced(
                        first,
                        &["answer_comments", "comments"],
                        "",
                        MAX_COMMENT_BYTES,
                    )?,
                    fetch_sanitized_enforced(
                        first,
                        &["answer_comment_html", "comments_html"],
                        "",
                        MAX_COMMENT_BYTES, processed && first.contains_key("answer_comment_html"), allow_files)?,
                )
            } else {
                (String::new(), String::new())
            };
            q.insert("comments".into(), Value::String(comment));
            q.insert("comments_html".into(), Value::String(comments_html));
            parsed_answers = raw_answers;
        }
        "file_upload_question" => {
            parsed_answers = raw_answers;
        }
        "missing_word_question" => {
            for ans in &raw_answers {
                let suggested = fetch_any(ans, &["id"]).map(|v| ruby_to_i64(Some(v)));
                let id = assign_unique_id(suggested, &mut taken_ids);
                let text = fetch_str_enforced(ans, &["answer_text", "text"], "", MAX_TEXT_BYTES)?;
                let comments =
                    fetch_str_enforced(ans, &["answer_comment", "comments"], "", MAX_TEXT_BYTES)?;
                let comments_html = fetch_sanitized_enforced(
                    ans,
                    &["answer_comment_html", "comments_html"],
                    "",
                    MAX_TEXT_BYTES,
                    processed && ans.contains_key("answer_comment_html"),
                    allow_files,
                )?;
                let weight = ruby_to_f64(fetch_any(ans, &["answer_weight", "weight"]));
                let mut m = Map::new();
                m.insert("text".into(), Value::String(text));
                m.insert("comments".into(), Value::String(comments));
                m.insert("comments_html".into(), Value::String(comments_html));
                m.insert("weight".into(), f64_val(weight));
                m.insert("id".into(), Value::Number(id.into()));
                parsed_answers.push(m);
            }
            set_correct_if_none(&mut parsed_answers);
            let taa = fetch_str_enforced(&merged, &["text_after_answers"], "", MAX_TEXT_BYTES)?;
            q.insert("text_after_answers".into(), Value::String(crate::user_content::sanitize(&taa)?));
        }
        "calculated_question" => {
            fn hash_or_array(v: Option<&Value>) -> Vec<Value> {
                match v {
                    Some(Value::Array(a)) => a.clone(),
                    Some(Value::Object(m)) => m.values().cloned().collect(),
                    _ => Vec::new(),
                }
            }
            let raw_formulas = hash_or_array(merged.get("formulas"));
            let mut formulas = Vec::with_capacity(raw_formulas.len());
            for f in raw_formulas {
                let fs = match &f {
                    Value::Object(m) => fetch_str(m, &["formula"], ""),
                    other => val_to_string(other),
                };
                let trimmed: String = fs.chars().take(1025).collect();
                formulas.push(json!({ "formula": trimmed }));
            }
            let raw_vars = hash_or_array(merged.get("variables"));
            let mut vars = Vec::with_capacity(raw_vars.len());
            let mut scales: HashMap<String, i64> = HashMap::new();
            for v in raw_vars {
                if let Value::Object(vm) = v {
                    let name: String = fetch_str(&vm, &["name"], "").chars().take(1025).collect();
                    let scale = ruby_to_i64(vm.get("scale"));
                    scales.insert(name.clone(), scale);
                    vars.push(json!({
                        "name": name,
                        "min": f64_val(ruby_to_f64(vm.get("min"))),
                        "max": f64_val(ruby_to_f64(vm.get("max"))),
                        "scale": scale,
                    }));
                }
            }
            q.insert("formulas".into(), Value::Array(formulas));
            q.insert("variables".into(), Value::Array(vars));
            q.insert(
                "answer_tolerance".into(),
                merged.get("answer_tolerance").cloned().unwrap_or(Value::Null),
            );
            q.insert(
                "formula_decimal_places".into(),
                Value::Number(ruby_to_i64(merged.get("formula_decimal_places")).into()),
            );
            for ans in &raw_answers {
                let suggested = fetch_any(ans, &["id"]).map(|v| ruby_to_i64(Some(v)));
                let id = assign_unique_id(suggested, &mut taken_ids);
                let answer_val = ruby_to_f64(fetch_any(ans, &["answer_text", "answer"]));
                let mut avars = Vec::new();
                for av in hash_or_array(ans.get("variables")) {
                    if let Value::Object(avm) = av {
                        let name = fetch_str_enforced(&avm, &["name"], "", MAX_TEXT_BYTES)?;
                        let fval = ruby_to_f64(avm.get("value"));
                        let formatted = match scales.get(&name) {
                            Some(&sc) if sc >= 0 => Value::String(format!("{:.*}", sc as usize, fval)),
                            _ => f64_val(fval),
                        };
                        avars.push(json!({ "name": name, "value": formatted }));
                    }
                }
                let mut m = Map::new();
                m.insert("weight".into(), Value::Number(100.into()));
                m.insert("variables".into(), Value::Array(avars));
                m.insert("answer".into(), f64_val(answer_val));
                m.insert("id".into(), Value::Number(id.into()));
                parsed_answers.push(m);
            }
        }
        "text_only_question" => {
            q.insert("points_possible".into(), Value::Number(0.into()));
            parsed_answers = raw_answers;
        }
        // `UnknownQuestion` / fallback `AnswerParser`: passes raw answers through unchanged.
        _ => {
            parsed_answers = raw_answers;
        }
    }

    q.insert(
        "answers".into(),
        Value::Array(parsed_answers.into_iter().map(Value::Object).collect()),
    );
    q.insert(
        "assessment_question_id".into(),
        assessment_question_id
            .map(|id| Value::Number(id.into()))
            .unwrap_or(Value::Null),
    );
    Ok(q)
}

fn serialize_assessment_question_json(
    aq: &AssessmentQuestionRow,
    qdata: &Map<String, Value>,
    ctx_type: &str,
    ctx_id: i64,
) -> Value {
    // `api_json(question.assessment_question)`: the columns in table order
    json!({
        "id": aq.id,
        "name": aq.name,
        "question_data": Value::Object(qdata.clone()),
        "context_id": aq.context_id.unwrap_or(ctx_id),
        "context_type": aq.context_type.as_deref().unwrap_or(ctx_type),
        "workflow_state": aq.workflow_state,
        "created_at": fmt_time(aq.created_at),
        "updated_at": fmt_time(aq.updated_at),
        "assessment_question_bank_id": aq.assessment_question_bank_id,
        "deleted_at": fmt_time(aq.deleted_at),
        "migration_id": aq.migration_id,
        "position": aq.position,
        "root_account_id": aq.root_account_id,
    })
}

async fn render_created_or_updated_question(
    call: &Call,
    qq: &QuizQuestionRow,
    aq: Option<&AssessmentQuestionRow>,
    aq_qdata: Option<&Map<String, Value>>,
    ctx_type: &str,
    ctx_id: i64,
) -> Result<Response, Fallback> {
    let include_bank_id =
        site_admin_feature_enabled(call, "ams_add_question_bank_to_quiz_question").await?;
    let bank_id = aq.and_then(|a| a.assessment_question_bank_id);
    let mut val = serialize_question_json(qq, None, false, include_bank_id, bank_id)?;
    if let Value::Object(ref mut m) = val {
        let aq_json = match (aq, aq_qdata) {
            (Some(a), Some(qd)) => serialize_assessment_question_json(a, qd, ctx_type, ctx_id),
            _ => Value::Null,
        };
        m.insert("assessment_question".into(), aq_json);
    }
    Ok(call.json(val))
}

async fn add_existing_questions_action(
    call: &Call,
    course: &canvas_db::serializer_rows::Course,
    quiz: &canvas_db::quizzes_store::QuizRow,
    me: i64,
    can_read_banks: bool,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let Some(raw_bank_id) = call.params.get("assessment_question_bank_id") else {
        if !can_read_banks {
            return Ok(unauthorized(call));
        }
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let Some(bank_id) = parse_id(raw_bank_id)? else {
        if !can_read_banks {
            return Ok(unauthorized(call));
        }
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let Some(bank) = qdb::find_assessment_question_bank(pool, bank_id).await? else {
        if !can_read_banks {
            return Ok(unauthorized(call));
        }
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    if bank.workflow_state == "deleted" {
        if !can_read_banks {
            return Ok(unauthorized(call));
        }
        return Ok(StatusCode::NO_CONTENT.into_response());
    }

    // Authorize bank readability: same course, bookmarked by user, or inherited account bank.
    let same_course =
        bank.context_type.as_deref() == Some("Course") && bank.context_id == Some(course.id);
    let bookmarked = qdb::user_has_bookmarked_bank(pool, bank.id, me).await?;
    let inherited = if !same_course && !bookmarked && bank.context_type.as_deref() == Some("Account")
    {
        let chain = qdb::account_chain_for_ip_filters(pool, course.account_id).await?;
        bank.context_id
            .is_some_and(|cid| chain.iter().any(|a| a.id == cid))
    } else {
        false
    };
    if !same_course && !bookmarked && !inherited {
        if !can_read_banks {
            return Ok(unauthorized(call));
        }
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    if (same_course || inherited) && !bookmarked && !can_read_banks {
        return Ok(unauthorized(call));
    }

    // If bank has outcome alignments, fall back so `LearningOutcome.ensure_presence_in_context` runs.
    if !qdb::list_bank_outcome_alignments(pool, bank.id)
        .await?
        .is_empty()
    {
        return Err(Fallback("quiz_questions existing_questions bank alignments"));
    }

    let raw_ids = call
        .params
        .get("assessment_questions_ids")
        .unwrap_or("");
    let wanted_ids: std::collections::HashSet<i64> = raw_ids
        .split(',')
        .filter_map(|s| s.trim().parse::<i64>().ok())
        .collect();
    if wanted_ids.is_empty() {
        return Ok(call.json(Value::Array(Vec::new())));
    }

    let quiz_group_id = match call
        .params
        .get("quiz_group_id")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .filter(|&id| id > 0)
    {
        Some(gid) => {
            if qdb::find_quiz_group(pool, quiz.id, gid).await?.is_some() {
                Some(gid)
            } else {
                None
            }
        }
        None => None,
    };

    let all_aqs = qdb::list_active_assessment_questions(pool, bank.id).await?;
    let aqs: Vec<AssessmentQuestionRow> = all_aqs
        .into_iter()
        .filter(|aq| wanted_ids.contains(&aq.id))
        .collect();
    let aq_ids: Vec<i64> = aqs.iter().map(|a| a.id).collect();
    let versions = qdb::version_numbers_batch(pool, "AssessmentQuestion", &aq_ids).await?;

    let include_bank_id =
        site_admin_feature_enabled(call, "ams_add_question_bank_to_quiz_question").await?;
    let now = call.ctx.clock.now_naive();
    let quiz_before = canvas_db::quiz_versions::snapshot(pool, quiz.id).await?;
    let first_edit = FirstEdit::plan(&call, course.id, &quiz).await?;
    let root_account_id = quiz.root_account_id.unwrap_or(course.root_account_id);
    let mut pos = match quiz_group_id {
        Some(gid) => qdb::max_question_position_in_group(pool, gid).await?,
        None => qdb::root_entries_max_position(pool, quiz.id).await?,
    };

    let mut out = Vec::with_capacity(aqs.len());
    for aq in &aqs {
        pos += 1;
        let mut qdata = match decode_yaml_json(aq.question_data.as_deref())? {
            Some(Value::Object(m)) => m,
            _ => Map::new(),
        };
        qdata.insert("assessment_question_id".into(), Value::Number(aq.id.into()));
        let qq_yaml = yaml::encode(&json_to_yaml(&Value::Object(qdata.clone())));
        let aq_ver = versions.get(&aq.id).copied().unwrap_or(0) as i32;
        let qq = qdb::insert_quiz_question(
            pool,
            quiz.id,
            quiz_group_id,
            Some(aq.id),
            Some(aq_ver),
            pos,
            &qq_yaml,
            root_account_id,
            now,
        )
        .await?;
        let mut val = serialize_question_json(
            &qq,
            None,
            false,
            include_bank_id,
            aq.assessment_question_bank_id,
        )
        .map_err(crate::api::Fallback::after_write)?;
        // `questions_json(..., includes: [:assessment_question])`: both HTML sets
        // through `api_user_content` in the course
        super::common::rewrite_question_html(&call, &mut val, course.id, &format!("quiz_question_{}", qq.id))
            .await
            .map_err(crate::api::Fallback::after_write)?;
        let mut aq_json = serialize_assessment_question_json(
            aq,
            &qdata,
            bank.context_type.as_deref().unwrap_or("Course"),
            bank.context_id.unwrap_or(course.id),
        );
        if let Some(qd) = aq_json.get_mut("question_data") {
            super::common::rewrite_question_html(&call, qd, course.id, &format!("assessment_question_{}", aq.id))
                .await
                .map_err(crate::api::Fallback::after_write)?;
        }
        if let Value::Object(ref mut m) = val {
            m.insert("assessment_question".into(), aq_json);
        }
        out.push(val);
    }

    if !out.is_empty() {
        qdb::mark_quiz_edited(pool, quiz.id, now).await?;
        if quiz.workflow_state == "created" {
            let (_, points, count) = super::classic_writes::build_quiz_data_for_publish(pool, &quiz, now).await.map_err(Fallback::after_write)?;
            let points = if quiz.is_survey() { quiz.points_possible } else { points };
            first_edit.did_edit(&call, course.id, course.root_account_id, &quiz, &quiz_before, points, count, Some(me), now).await?;
        }
    }
    Ok(call.json(Value::Array(out)))
}

// ============================================================================
// POST /questions (`create`)
// ============================================================================

async fn questions_create_action(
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
    let now = call.ctx.clock.now_naive();
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, now).await?;

    if !rights.update {
        return Ok(unauthorized(&call));
    }
    if call.params.get("existing_questions").is_some() {
        let u = me.map(canvas_policy::ids::UserId);
        let cid = canvas_policy::ids::CourseId(course.id);
        let can_read_banks = perm
            .ask(|p| p.grants(&p.facts.courses[&cid], u, "read_question_banks"))
            .await?;
        return add_existing_questions_action(&call, &course, &quiz, me.unwrap_or(0), can_read_banks)
            .await;
    }

    let mut incoming: Map<String, Value> = match call.params.value("question") {
        None | Some(Param::Null) => Map::new(),
        Some(Param::Hash(h)) => {
            let mut m = Map::new();
            for (k, v) in h {
                m.insert(k.clone(), param_to_json(v));
            }
            m
        }
        Some(other) => return Err(Fallback::no_method_on("to_unsafe_h", other)),
    };

    let quiz_group_id = match incoming.get("quiz_group_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.trim().is_empty() => None,
        Some(v) => {
            let gid = ruby_to_i64(Some(v));
            if qdb::find_quiz_group(pool, quiz.id, gid).await?.is_none() {
                return Ok(call.error(ApiError::NotFound));
            }
            Some(gid)
        }
    };

    let explicit_pos = incoming
        .get("position")
        .filter(|v| !v.is_null() && !matches!(v, Value::String(s) if s.trim().is_empty()))
        .map(|v| ruby_to_i64(Some(v)) as i32);

    // a new question's regrade row has no question id to save (`save!` raises)
    if regrade_option(&incoming).is_some() {
        return Err(Fallback("quiz_questions create regrade_option"));
    }
    process_incoming_question_html(&call, &mut incoming).await?;
    let qdata = build_question_data(&incoming, None, None, true, true)?;
    let now = call.ctx.clock.now_naive();
    let quiz_before = canvas_db::quiz_versions::snapshot(pool, quiz.id).await?;
    let first_edit = FirstEdit::plan(&call, course.id, &quiz).await?;
    let root_account_id = quiz.root_account_id.unwrap_or(course.root_account_id);

    // `translate_links` (after the new assessment question saves) copies each
    // linked course file into it; plan the copies before any write
    let mut linked_files: Vec<i64> = Vec::new();
    for_each_string(&Value::Object(qdata.clone()), &mut |s| {
        for l in aq_file_links(s, course.id)? {
            if !linked_files.contains(&l.file_id) {
                linked_files.push(l.file_id);
            }
        }
        Ok(())
    })?;
    let has_html_files = !linked_files.is_empty() || has_file_links(&question_html_for_associations(&qdata));
    // a text-only question has no assessment question to translate
    if qdata.get("question_type").and_then(Value::as_str) == Some("text_only_question") {
        linked_files.clear();
    }
    if !linked_files.is_empty() {
        let u = me.map(canvas_policy::ids::UserId);
        let cid = canvas_policy::ids::CourseId(course.id);
        let can_add = perm.ask(|p| p.grants(&p.facts.courses[&cid], u, "manage_files_add")).await?;
        if !can_add {
            return Err(Fallback("quiz_questions translate_links without manage_files_add"));
        }
        if super::common::feature_enabled(
            &call,
            canvas_db::feature_flags::ContextRef::Account(course.root_account_id),
            "disable_file_verifier_access",
        )
        .await?
        {
            return Err(Fallback("quiz_questions translate_links disable_file_verifier_access"));
        }
        for fid in &linked_files {
            if !qdb::attachment_clonable_from_course(pool, *fid, course.id).await? {
                return Err(Fallback("quiz_questions translate_links file"));
            }
        }
    }
    // `update_attachment_associations` after the save
    let assoc = if has_html_files {
        let html = question_html_for_associations(&qdata);
        let owner = crate::user_content::Owner {
            class: "Quizzes::QuizQuestion",
            id: None,
            context: Some(("Course", course.id)),
            root_account_id: quiz.root_account_id.or(Some(course.root_account_id)),
            concern: None,
        };
        let plan = crate::user_content::plan_associations(&crate::user_content::Req::from(&call), Some(&html), &owner, me).await?;
        (!plan.is_empty()).then_some(plan)
    } else {
        None
    };

    let position = match explicit_pos {
        Some(p) => p,
        None => match quiz_group_id {
            Some(gid) => qdb::max_question_position_in_group(pool, gid).await? + 1,
            None => qdb::root_entries_max_position(pool, quiz.id).await? + 1,
        },
    };

    let qq_locked = crate::master_courses::check_child_write_restrictions(
        pool,
        quiz.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::QuizQuestion,
        &["question_data", "position", "quiz_group_id", "workflow_state"],
    )
    .await?
    .is_some();
    if qq_locked {
        if quiz.workflow_state == "created" {
            let (_, points, count) = super::classic_writes::build_quiz_data_for_publish(pool, &quiz, now).await?;
            let points = if quiz.is_survey() { quiz.points_possible } else { points };
            first_edit.did_edit(&call, course.id, course.root_account_id, &quiz, &quiz_before, points, count, me, now).await?;
        }
        let qq_yaml = yaml::encode(&json_to_yaml(&Value::Object(qdata.clone())));
        let unsaved = qdb::QuizQuestionRow {
            id: 0,
            quiz_id: Some(quiz.id),
            quiz_group_id,
            assessment_question_id: None,
            assessment_question_version: None,
            position: Some(position),
            workflow_state: Some("active".to_string()),
            question_data: Some(qq_yaml),
            created_at: None,
            updated_at: None,
            migration_id: None,
            root_account_id: Some(root_account_id),
            duplicate_index: None,
        };
        let include_bank_id =
            site_admin_feature_enabled(&call, "ams_add_question_bank_to_quiz_question").await?;
        let mut val = serialize_question_json(&unsaved, None, false, include_bank_id, None)
            .map_err(crate::api::Fallback::after_write)?;
        if let Value::Object(ref mut m) = val {
            m.insert("id".into(), Value::Null);
            m.insert("assessment_question".into(), Value::Null);
        }
        return Ok(call.json(val));
    }

    let is_text_only = qdata.get("question_type").and_then(Value::as_str)
        == Some("text_only_question");

    let mut aq_qdata = qdata.clone();
    let aq_row = if is_text_only {
        None
    } else {
        let bank_id = qdb::find_or_create_unfiled_bank(
            pool,
            "Course",
            course.id,
            root_account_id,
            now,
        )
        .await?;
        let aq_name = qdata
            .get("question_name")
            .and_then(Value::as_str)
            .unwrap_or("Question");
        let aq_yaml = yaml::encode(&json_to_yaml(&Value::Object(qdata.clone())));
        let aq = qdb::insert_assessment_question(
            pool,
            bank_id,
            "Course",
            course.id,
            aq_name,
            &aq_yaml,
            root_account_id,
            now,
        )
        .await?;
        // (`create_assessment_question` links the row; the question data keeps
        // the `assessment_question_id` it was built with)
        if linked_files.is_empty() {
            Some(aq)
        } else {
            let mut subs = HashMap::new();
            for fid in &linked_files {
                let key = crate::routes::migrations::cc_create_key(&format!("attachment_{fid}"), "", false);
                let uuid = crate::file_store::generate_uuid();
                if let Some(copy) = canvas_db::files_store::clone_attachment_into(
                    pool, *fid, "AssessmentQuestion", aq.id, Some(root_account_id), &key, &uuid, now,
                )
                .await?
                {
                    subs.insert(*fid, copy);
                }
            }
            let mut translated = Value::Object(qdata.clone());
            aq_translate(&mut translated, course.id, aq.id, &subs).map_err(Fallback::after_write)?;
            let aq_yaml = yaml::encode(&json_to_yaml(&translated));
            qdb::update_assessment_question_data(pool, aq.id, &aq_yaml, now).await?;
            if let Value::Object(m) = translated {
                aq_qdata = m;
            }
            qdb::find_assessment_question(pool, aq.id).await?
        }
    };

    let qq_yaml = yaml::encode(&json_to_yaml(&Value::Object(qdata.clone())));
    let qq = qdb::insert_quiz_question(
        pool,
        quiz.id,
        quiz_group_id,
        aq_row.as_ref().map(|a| a.id),
        aq_row.as_ref().map(|_| 0),
        position,
        &qq_yaml,
        root_account_id,
        now,
    )
    .await?;

    if let Some(plan) = assoc {
        plan.apply(&crate::user_content::Req::from(&call), qq.id).await?;
    }

    qdb::mark_quiz_edited(pool, quiz.id, now).await?;
    crate::master_courses::mark_collection_downstream_if_child(
        pool,
        "Quizzes::Quiz",
        quiz.id,
        quiz.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::QuizQuestion,
        &["question_data", "position", "quiz_group_id", "workflow_state"],
        true,
        now,
    )
    .await?;
    if quiz.workflow_state == "created" {
        let (_, points, count) = super::classic_writes::build_quiz_data_for_publish(pool, &quiz, now).await.map_err(Fallback::after_write)?;
        let points = if quiz.is_survey() { quiz.points_possible } else { points };
        first_edit.did_edit(&call, course.id, course.root_account_id, &quiz, &quiz_before, points, count, me, now).await?;
    }

    render_created_or_updated_question(
        &call,
        &qq,
        aq_row.as_ref(),
        Some(&aq_qdata),
        "Course",
        course.id,
    )
    .await.map_err(Fallback::after_write)
}

// ============================================================================
// PUT /questions/{id} (`update`)
// ============================================================================

async fn questions_update_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    raw_question_id: String,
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
    let Some(question_id) = parse_id(&raw_question_id)? else {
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
    let now = call.ctx.clock.now_naive();
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, now).await?;

    if !rights.update {
        return Ok(unauthorized(&call));
    }

    let Some(existing) = qdb::find_active_quiz_question(pool, quiz.id, question_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let is_generated = existing.workflow_state.as_deref() == Some("generated");

    let h = match call.params.value("question") {
        Some(Param::Hash(h)) => h,
        None | Some(Param::Null) => return Err(Fallback::nil_method("to_unsafe_h")),
        Some(other) => return Err(Fallback::no_method_on("to_unsafe_h", other)),
    };
    let mut incoming = Map::new();
    for (k, v) in h {
        incoming.insert(k.clone(), param_to_json(v));
    }

    let mut new_group_id = existing.quiz_group_id;
    let mut new_position = existing.position.unwrap_or(1);
    if let Some(v) = incoming.get("quiz_group_id") {
        if !v.is_null() && !matches!(v, Value::String(s) if s.trim().is_empty()) {
            let gid = ruby_to_i64(Some(v));
            if qdb::find_quiz_group(pool, quiz.id, gid).await?.is_none() {
                return Ok(call.error(ApiError::NotFound));
            }
            if Some(gid) != existing.quiz_group_id {
                new_group_id = Some(gid);
                new_position = qdb::count_active_questions_in_group(pool, gid).await? as i32;
            }
        }
    }
    if let Some(v) = incoming.get("position") {
        if !v.is_null() && !matches!(v, Value::String(s) if s.trim().is_empty()) {
            new_position = ruby_to_i64(Some(v)) as i32;
        }
    }

    let existing_aq = match existing.assessment_question_id {
        Some(aid) => qdb::find_assessment_question(pool, aid).await?,
        None => None,
    };
    let prev_qdata_val = match &existing_aq {
        Some(aq) => decode_yaml_json(aq.question_data.as_deref())?,
        None => decode_yaml_json(existing.question_data.as_deref())?,
    };
    let prev_qdata_map = prev_qdata_val.as_ref().and_then(Value::as_object);

    // an existing assessment question isn't saved here, so `translate_links`
    // (which clones linked files) doesn't run: file links can stay
    process_incoming_question_html(&call, &mut incoming).await?;
    let qdata = build_question_data(
        &incoming,
        prev_qdata_map,
        existing_aq.as_ref().map(|a| a.id),
        true,
        true,
    )?;
    // a text-only or generated question has no assessment question to save either
    let files_ok = existing_aq.is_some()
        || is_generated
        || qdata.get("question_type").and_then(Value::as_str) == Some("text_only_question");
    if !files_ok {
        for_each_string(&Value::Object(qdata.clone()), &mut |s| {
            if has_file_links(s) { Err(Fallback("quiz_questions html link processing")) } else { Ok(()) }
        })?;
    }
    // `update_attachment_associations` after the save (question_data changed)
    let assoc = if files_ok {
        let html = question_html_for_associations(&qdata);
        let owner = crate::user_content::Owner {
            class: "Quizzes::QuizQuestion",
            id: Some(existing.id),
            context: Some(("Course", course.id)),
            root_account_id: quiz.root_account_id.or(Some(course.root_account_id)),
            concern: None,
        };
        let plan = crate::user_content::plan_associations(
            &crate::user_content::Req::from(&call),
            Some(&html),
            &owner,
            me,
        )
        .await?;
        (!plan.is_empty()).then_some(plan)
    } else {
        None
    };
    let now = call.ctx.clock.now_naive();
    let quiz_before = canvas_db::quiz_versions::snapshot(pool, quiz.id).await?;
    let first_edit = FirstEdit::plan(&call, course.id, &quiz).await?;
    let root_account_id = quiz.root_account_id.unwrap_or(course.root_account_id);
    let is_text_only = qdata.get("question_type").and_then(Value::as_str)
        == Some("text_only_question");

    let qq_yaml = yaml::encode(&json_to_yaml(&Value::Object(qdata.clone())));
    let mut mc_changed: Vec<&'static str> = Vec::new();
    if existing.question_data.as_deref() != Some(qq_yaml.as_str()) {
        mc_changed.push("question_data");
    }
    if existing.position != Some(new_position) {
        mc_changed.push("position");
    }
    if existing.quiz_group_id != new_group_id {
        mc_changed.push("quiz_group_id");
    }
    let qq_locked = crate::master_courses::check_child_write_restrictions(
        pool,
        quiz.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::QuizQuestion,
        &mc_changed,
    )
    .await?
    .is_some();

    // Update or create linked AssessmentQuestion when editable (only runs in before_save, after validation)
    let aq_row = if qq_locked || is_text_only || is_generated {
        existing_aq
    } else if let Some(aq) = existing_aq {
        let bank_title = match aq.assessment_question_bank_id {
            Some(bid) => qdb::find_assessment_question_bank_title(pool, bid).await?,
            None => None,
        };
        let qq_count = qdb::count_quiz_questions_for_aq(pool, aq.id).await?;
        let created_out_of_window = match (aq.created_at, existing.created_at) {
            (Some(aq_c), Some(qq_c)) => {
                aq_c < qq_c + chrono::TimeDelta::minutes(5)
                    && aq_c > qq_c + chrono::TimeDelta::seconds(30)
            }
            _ => false,
        };
        let editable = aq.workflow_state.as_deref() != Some("independently_edited")
            && !created_out_of_window
            && bank_title.as_deref().is_none_or(|t| t == "Unfiled Questions")
            && qq_count <= 1;
        if editable {
            // `create_assessment_question`: `aq.question_data = question_data`, but
            // only a new record is saved; the reply shows the unsaved data
            // (the shared hash gains the question's id once `QuizQuestion#data` runs)
            let mut shown = qdata.clone();
            shown.insert("id".into(), Value::Number(existing.id.into()));
            let aq_yaml = yaml::encode(&json_to_yaml(&Value::Object(shown)));
            Some(AssessmentQuestionRow { question_data: Some(aq_yaml), ..aq })
        } else {
            Some(aq)
        }
    } else {
        let bank_id = qdb::find_or_create_unfiled_bank(
            pool,
            "Course",
            course.id,
            root_account_id,
            now,
        )
        .await?;
        let aq_name = qdata
            .get("question_name")
            .and_then(Value::as_str)
            .unwrap_or("Question");
        let aq_yaml = yaml::encode(&json_to_yaml(&Value::Object(qdata.clone())));
        let aq = qdb::insert_assessment_question(
            pool,
            bank_id,
            "Course",
            course.id,
            aq_name,
            &aq_yaml,
            root_account_id,
            now,
        )
        .await?;
        // (`create_assessment_question` links the row; the question data keeps
        // the `assessment_question_id` it was built with)
        Some(aq)
    };

    let updated_qq = if qq_locked {
        qdb::QuizQuestionRow {
            quiz_group_id: new_group_id,
            position: Some(new_position),
            question_data: Some(qq_yaml),
            ..existing.clone()
        }
    } else {
        let saved = qdb::update_quiz_question(
            pool,
            existing.id,
            new_group_id,
            aq_row.as_ref().map(|a| a.id),
            existing.assessment_question_version.or(Some(0)),
            new_position,
            &qq_yaml,
            now,
        )
        .await?;
        crate::master_courses::mark_collection_downstream_if_child(
            pool,
            "Quizzes::Quiz",
            quiz.id,
            quiz.migration_id.as_deref(),
            canvas_db::master_courses::RestrictedModel::QuizQuestion,
            &mc_changed,
            false,
            now,
        )
        .await?;
        saved
    };

    if !qq_locked {
        if let Some(option) = regrade_option(&incoming) {
            // `update_question_regrade`: the quiz version's regrade, then this question's option
            let uid = me.ok_or(crate::api::Fallback::AFTER_WRITE)?;
            let ver = qdb::version_number(pool, "Quizzes::Quiz", quiz.id).await?;
            qdb::record_question_regrade(pool, quiz.id, ver as i32, uid, existing.id, option, now).await?;
        }
        if let Some(plan) = &assoc {
            plan.apply(&crate::user_content::Req::from(&call), existing.id).await?;
        }
        qdb::mark_quiz_edited(pool, quiz.id, now).await?;
    }
    if quiz.workflow_state == "created" {
        let (_, points, count) = super::classic_writes::build_quiz_data_for_publish(pool, &quiz, now).await.map_err(Fallback::after_write)?;
        let points = if quiz.is_survey() { quiz.points_possible } else { points };
        first_edit.did_edit(&call, course.id, course.root_account_id, &quiz, &quiz_before, points, count, me, now).await?;
    }

    let aq_qdata_for_json = if let Some(ref aq) = aq_row {
        decode_yaml_json(aq.question_data.as_deref()).map_err(crate::api::Fallback::after_write)?
            .and_then(|v| v.as_object().cloned())
    } else {
        None
    };

    render_created_or_updated_question(
        &call,
        &updated_qq,
        aq_row.as_ref(),
        aq_qdata_for_json.as_ref(),
        "Course",
        course.id,
    )
    .await.map_err(Fallback::after_write)
}

/// One `AssessmentQuestion#translate_link_regex` match: the byte range it
/// replaces and the course file it names.
struct AqFileLink {
    start: usize,
    end: usize,
    file_id: i64,
    /// `match_data[:rest]`: everything after the id up to a quote.
    rest_start: usize,
}

/// The `translate_link_regex` matches in `s`. Only `/courses/:id/files/:id`
/// links are ported; user files, media attachments, course file paths and
/// sharded `~` ids fall back.
fn aq_file_links(s: &str, course_id: i64) -> Result<Vec<AqFileLink>, Fallback> {
    let b = s.as_bytes();
    let digits = |from: usize| b[from..].iter().take_while(|c| c.is_ascii_digit()).count();
    let course_files = format!("courses/{course_id}/files/");
    let course_paths = format!("courses/{course_id}/file_contents/course%20files/");
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(off) = s[i..].find('/') {
        let at = i + off;
        let tail = &s[at + 1..];
        let unported = |why| Err(Fallback(why));
        if let Some(t) = tail.strip_prefix("users/") {
            let n = digits(at + 7);
            if n > 0 && t[n..].starts_with("/files/") || n > 0 && t[n..].starts_with('~') {
                return unported("quiz_questions translate_links user file");
            }
        } else if tail.starts_with("media_attachments_iframe/") && digits(at + 26) > 0 {
            return unported("quiz_questions translate_links media attachment");
        } else if tail.starts_with(&course_paths) {
            return unported("quiz_questions translate_links course file path");
        } else if tail.starts_with(&course_files) {
            let id_at = at + 1 + course_files.len();
            let n = digits(id_at);
            if n > 0 {
                if b.get(id_at + n) == Some(&b'~') {
                    return unported("quiz_questions translate_links sharded id");
                }
                let file_id = s[id_at..id_at + n].parse().map_err(|_| Fallback("quiz_questions translate_links id"))?;
                let rest_start = id_at + n;
                let rest_len = b[rest_start..].iter().take_while(|c| **c != b'"' && **c != b'\'').count();
                let end = rest_start + rest_len;
                out.push(AqFileLink { start: at, end, file_id, rest_start });
                i = end.max(at + 1);
                continue;
            }
        }
        i = at + 1;
    }
    Ok(out)
}

/// Every string in the question data, for `translate_links`' `deep_translate`.
fn for_each_string(v: &Value, f: &mut impl FnMut(&str) -> Result<(), Fallback>) -> Result<(), Fallback> {
    match v {
        Value::String(s) => f(s),
        Value::Array(a) => a.iter().try_for_each(|x| for_each_string(x, f)),
        Value::Object(m) => m.values().try_for_each(|x| for_each_string(x, f)),
        _ => Ok(()),
    }
}

/// `translate_file_link`'s replacement of each course file link with its copy
/// in the assessment question (`/assessment_questions/:aq/files/:copy/download`).
fn aq_translate(v: &mut Value, course_id: i64, aq_id: i64, subs: &HashMap<i64, (i64, String)>) -> Result<(), Fallback> {
    match v {
        Value::String(s) => {
            let links = aq_file_links(s, course_id)?;
            if links.is_empty() {
                return Ok(());
            }
            let mut out = String::with_capacity(s.len());
            let mut last = 0;
            for l in &links {
                out.push_str(&s[last..l.start]);
                let Some((copy_id, uuid)) = subs.get(&l.file_id) else {
                    out.push_str(&s[l.start..l.end]);
                    last = l.end;
                    continue;
                };
                let rest = &s[l.rest_start..l.end];
                let query = rest.split_once('?').map_or("", |(_, q)| q);
                let query = if query.trim().is_empty() { format!("?verifier={uuid}") } else { format!("?verifier={uuid}&{query}") };
                out.push_str(&format!("/assessment_questions/{aq_id}/files/{copy_id}/download{query}"));
                last = l.end;
            }
            out.push_str(&s[last..]);
            *s = out;
            Ok(())
        }
        Value::Array(a) => a.iter_mut().try_for_each(|x| aq_translate(x, course_id, aq_id, subs)),
        Value::Object(m) => m.values_mut().try_for_each(|x| aq_translate(x, course_id, aq_id, subs)),
        _ => Ok(()),
    }
}
