//! Quiz-taking pages & start action for `Quizzes::QuizzesController#show` (`take=1`):
//! - `GET  /courses/{course_id}/quizzes/{id}/take` (`quizzes_take_get`)
//! - `GET  /courses/{course_id}/quizzes/{id}/take/questions/{question_id}` (`quizzes_take_question_get`)
//! - `POST /courses/{course_id}/quizzes/{id}/take` (`quizzes_take_post`)
//!
//! Renders `app/views/quizzes/quizzes/take_quiz.html.erb`, `_take_quiz_right_side.html.erb`,
//! `_question_list_right_side.html.erb`, `_display_question.html.erb` (`assessing: true`),
//! `_multi_answer.html.erb`, and `_single_answer.html.erb`.
//!
//! Security: enforces `rights.read`, `visible`, `rights.submit`, lock checks, access code,
//! IP filter, and LDB checks before creating or rendering any quiz submission.

pub use canvas_web_core::routes::quizzes::take_page::*;
use crate::time_parse::WideTime;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use axum::extract::{Path, Request, State};
use axum::http::header;
use crate::routes::auth::session_cookie::{SessionHash, SessionVal};
use super::not_found::{Before, course_not_found, find_active_course, quiz_not_found};
use super::common::{session_access_code, store_session_access_code};
use axum::response::{IntoResponse, Response};
use canvas_core::yaml;
use canvas_db::feature_flags::ContextRef;
use canvas_db::page_env_store as penv;
use canvas_db::quizzes_store::{self as qdb, QuizOverrideRow, QuizRow, QuizSubmissionRow};
use canvas_flags::{Env as FlagEnv, Target};
use chrono::{NaiveDateTime, TimeDelta};
use serde_json::{Map, Value, json};

use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course,
};
use super::common::{
    QuizJsonOpts, decode_yaml_json, eval_course_perms, eval_quiz_rights, json_to_yaml,
    load_course_perm, parse_id, quiz_visible_to_user, serialize_quiz_json_parts,
};
use super::show_page::{
    course_perms_from_shell, datetime_string_local, html_escape, masked_csrf_token,
    quiz_display_title, quiz_readable_type, render_score,
};
use crate::AppState;
use crate::api::{self, Call, Fallback};
use crate::page::env_helpers::{
    account_inherited_bool, course_date_range_json, section_list_json,
};
use crate::page::rce::{RceContext, RceInputs, insert_rce_js_env};
use crate::page::{self, CourseShell, Crumb, Page, Req, Shell};
use crate::redirect;

const TAKE_RIGHTS: &[&'static str] = &[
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
    "read_question_banks",
    "direct_share",
    "manage_files_add",
    "manage_files_edit",
    "manage_tags_add",
    "manage_tags_manage",
    "manage_tags_delete",
    "use_student_view",
];

pub async fn quizzes_take_get(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    let remote = crate::remote_ip::remote_ip(&headers, crate::remote_ip::peer(&req));
    page::serve(app, req, move |req| {
        quizzes_take_get_inner(req, headers, course, id, None, remote)
    })
    .await
}

pub async fn quizzes_take_question_get(
    State(app): State<AppState>,
    Path((course, id, question_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    let remote = crate::remote_ip::remote_ip(&headers, crate::remote_ip::peer(&req));
    page::serve(app, req, move |req| {
        quizzes_take_get_inner(req, headers, course, id, Some(question_id), remote)
    })
    .await
}

pub async fn quizzes_take_post(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    let uri = req.uri().clone();
    let app2 = app.clone();
    let remote = crate::remote_ip::remote_ip(&headers, crate::remote_ip::peer(&req));
    let xhr = crate::routes::inbox::is_xhr(&req);
    let res = api::serve_json(app, req, move |call| async move {
        let given = call.params.get("access_code").map(str::to_string);
        let key = &app2.cookie_key;
        let now = call.ctx.clock.now().timestamp();
        let mut sess = SessionHash::from_headers(key, &headers, now);
        let session_code = parse_id(&id).ok().flatten().and_then(|qid| session_access_code(&sess, qid));
        let mut resp =
            quizzes_take_post_action(
                call,
                headers.clone(),
                uri,
                course,
                id.clone(),
                lang,
                given.clone().or(session_code),
                &mut sess,
                remote,
            )
            .await?;
        // `QuizEligibility#store_session_access_code`
        if let (Some(code), Some(qid)) =
            (given, parse_id(&id).ok().flatten())
        {
            store_session_access_code(&mut sess, qid, &code);
        }
        if resp.status().is_redirection() && !resp.headers().contains_key(header::SET_COOKIE) {
            sess.flash_keep();
            resp.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now));
        }
        Ok(resp)
    })
    .await;
    // `cache_buster` is an `after_action`, which an exception skips
    if res.status() == axum::http::StatusCode::INTERNAL_SERVER_ERROR {
        return res;
    }
    crate::routes::auth::login_redirect::cache_buster(xhr, res)
}

/// `user_content(value, location:)` on a question or answer HTML field the
/// page shows, when it is `present?`.
async fn rewrite_field(
    ureq: &crate::user_content::Req<'_>,
    c: &crate::user_content::Content<'_>,
    v: &mut Value,
    key: &str,
) -> Result<(), Fallback> {
    if let Some(Value::String(s)) = v.get_mut(key) {
        if !s.trim().is_empty() {
            *s = crate::user_content::rewrite_html(ureq, s, c).await?;
        }
    }
    Ok(())
}

fn random_hex_token() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("OS randomness");
    let mut out = String::with_capacity(64);
    for byte in b {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn random_u64() -> u64 {
    let mut b = [0u8; 8];
    getrandom::fill(&mut b).expect("OS randomness");
    u64::from_le_bytes(b)
}

fn shuffle_slice<T>(slice: &mut [T]) {
    if slice.len() <= 1 {
        return;
    }
    for i in (1..slice.len()).rev() {
        let j = (random_u64() as usize) % (i + 1);
        slice.swap(i, j);
    }
}

/// Effective `(due_at, unlock_at, lock_at)` for a single user on a quiz.
pub(crate) fn effective_dates_for_user(
    quiz: &QuizRow,
    q_ovs: &[&QuizOverrideRow],
    ov_students: &HashMap<i64, Vec<i64>>,
    student_secs: &[i64],
    me: i64,
) -> (Option<WideTime>, Option<WideTime>, Option<WideTime>) {
    let matching: Vec<&QuizOverrideRow> = q_ovs
        .iter()
        .copied()
        .filter(|ov| match ov.set_type.as_str() {
            "ADHOC" => ov_students
                .get(&ov.id)
                .is_some_and(|uids| uids.contains(&me)),
            "CourseSection" => ov.set_id.is_some_and(|sid| student_secs.contains(&sid)),
            _ => false,
        })
        .collect();
    if matching.is_empty() {
        return (quiz.due_at, quiz.unlock_at, quiz.lock_at);
    }
    let due_at = matching
        .iter()
        .filter(|o| o.due_at_overridden)
        .filter_map(|o| o.due_at)
        .max()
        .map(Into::into).or(quiz.due_at);
    let unlock_at = matching
        .iter()
        .filter(|o| o.unlock_at_overridden)
        .filter_map(|o| o.unlock_at)
        .min()
        .map(Into::into).or(quiz.unlock_at);
    let lock_at = matching
        .iter()
        .filter(|o| o.lock_at_overridden)
        .filter_map(|o| o.lock_at)
        .max()
        .map(Into::into).or(quiz.lock_at);
    (due_at, unlock_at, lock_at)
}

pub(crate) fn quiz_is_date_locked(
    unlock_at: Option<WideTime>,
    lock_at: Option<WideTime>,
    sub: Option<&QuizSubmissionRow>,
    in_paced: bool,
    now: NaiveDateTime,
) -> bool {
    if sub.is_some_and(|s| s.manually_unlocked.unwrap_or(false)) || in_paced {
        return false;
    }
    if unlock_at.is_some_and(|u| u > now.into()) {
        return true;
    }
    if lock_at.is_some_and(|l| l <= now.into()) {
        return true;
    }
    false
}

/// Each entry is a local question or an index into a bank draw. Building
/// this plan is read-only so all eligibility checks can finish first.
#[derive(Default)]
pub(super) struct QuestionDraw {
    questions: Vec<(Value, Option<usize>)>,
    picks: Vec<qdb::BankPick>,
    copy_files: bool,
}

impl QuestionDraw {
    async fn materialize(self, call: &Call, quiz: &QuizRow) -> Result<Vec<Value>, Fallback> {
        let generated = if self.picks.is_empty() {
            Vec::new()
        } else {
            qdb::materialize_bank_questions(
                call.ctx.app.db.default_pool(), quiz.id, quiz.root_account_id, &self.picks,
                self.copy_files, call.ctx.clock.now_naive(),
            ).await?
        };
        let mut result = Vec::with_capacity(self.questions.len());
        let mut pos = 0;
        for (mut question, source) in self.questions {
            if let Some(index) = source {
                let row = &generated[index];
                let mut fields = super::classic_writes::quiz_question_data_value(row)
                    .map_err(Fallback::after_write)?;
                fields.shift_remove("position");
                fields.insert("points_possible".into(), question["question_points"].clone());
                fields.insert("published_at".into(), question["published_at"].clone());
                question = Value::Object(fields);
            }
            let decorated = decorate_submission_question(&mut question, &mut pos, quiz.shuffle_answers);
            if generated.is_empty() { decorated?; } else { decorated.map_err(Fallback::after_write)?; }
            result.push(question);
        }
        Ok(result)
    }
}

/// QuizQuestionBuilder#build_submission_questions. The first draw excludes
/// questions already in the quiz. Each extra draw permits repeats with a
/// distinct duplicate_index, as BankPool#draw does for undersized banks.
pub(super) async fn build_submission_questions(
    call: &Call, quiz: &QuizRow,
) -> Result<QuestionDraw, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let entries = match decode_yaml_json(quiz.quiz_data.as_deref())? {
        Some(Value::Array(entries)) => entries,
        None | Some(Value::Null | Value::Bool(false)) => Vec::new(),
        Some(_) => return Err(Fallback::raised("NoMethodError", "invalid stored quiz questions".into())),
    };
    let mut picked: std::collections::HashSet<_> = entries.iter()
        .filter(|entry| entry["entry_type"] != "quiz_group")
        .filter_map(|q| q["assessment_question_id"].as_i64()).collect();
    let mut draw = QuestionDraw::default();
    for entry in entries {
        if entry["entry_type"] != "quiz_group" {
            draw.questions.push((entry, None));
            continue;
        }
        let mut count = entry["pick_count"].as_u64().unwrap_or_default() as usize;
        if let Some(bank_id) = entry["assessment_question_bank_id"].as_i64() {
            if qdb::find_assessment_question_bank(pool, bank_id).await?.is_none() {
                return Err(Fallback::nil_method("each"));
            }
            let group_id = entry["id"].as_i64().ok_or_else(|| Fallback::nil_method("id"))?;
            let bank = qdb::list_active_assessment_questions(pool, bank_id).await?;
            let mut duplicate = 0;
            while count > 0 && !bank.is_empty() {
                let mut rows: Vec<_> = bank.iter().filter(|q| duplicate != 0 || !picked.contains(&q.id)).collect();
                shuffle_slice(&mut rows);
                rows.truncate(count);
                rows.sort_by_key(|q| q.id);
                let start = draw.picks.len();
                count -= rows.len();
                for row in rows {
                    picked.insert(row.id);
                    draw.picks.push(qdb::BankPick { group_id, duplicate, source: row.clone() });
                }
                let mut indices: Vec<_> = (start..draw.picks.len()).collect();
                shuffle_slice(&mut indices);
                draw.questions.extend(indices.into_iter().map(|i| (entry.clone(), Some(i))));
                duplicate += 1;
            }
        } else {
            let mut group = entry["questions"].as_array().cloned().unwrap_or_default();
            shuffle_slice(&mut group);
            for mut q in group.into_iter().take(count) {
                if let Some(id) = q["assessment_question_id"].as_i64() { picked.insert(id); }
                if let Some(pts) = entry.get("question_points") && let Some(obj) = q.as_object_mut() {
                    obj.insert("points_possible".into(), pts.clone());
                }
                draw.questions.push((q, None));
            }
        }
    }
    if !draw.picks.is_empty() {
        draw.copy_files = crate::user_content::association_creation_enabled(&call.ctx).await?;
    }
    Ok(draw)
}

pub(super) fn decorate_submission_question(
    q: &mut Value,
    pos: &mut i64,
    shuffle_answers: bool,
) -> Result<(), Fallback> {
    let Some(obj) = q.as_object_mut() else {
        return Err(Fallback::nil_method("[]"));
    };
    let qtype = obj
        .get("question_type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    // `shuffle_quiz_data!` (in `stored_questions`): answers unless the type
    // isn't shuffleable, and matches always
    if obj.get("answers").is_some_and(|a| !a.is_null()) {
        let shuffleable =
            !matches!(qtype.as_str(), "true_false_question" | "matching_question" | "fill_in_multiple_blanks_question");
        if shuffle_answers && shuffleable {
            if let Some(Value::Array(arr)) = obj.get_mut("answers") {
                shuffle_slice(arr);
            }
        }
        if let Some(Value::Array(arr)) = obj.get_mut("matches") {
            shuffle_slice(arr);
        }
    }
    // `decorate_question_for_submission`: the counter skips text-only questions
    let name = if qtype == "text_only_question" {
        "Spacer".to_string()
    } else {
        *pos += 1;
        format!("Question {}", *pos)
    };
    obj.insert("position".into(), Value::Number((*pos).into()));
    match qtype.as_str() {
        "fill_in_multiple_blanks_question" => decorate_blanks(obj, false)?,
        "multiple_dropdowns_question" => decorate_blanks(obj, true)?,
        "calculated_question" => decorate_calculated(obj)?,
        _ => {}
    }
    // `q[:name] = q[:question_name] = question_name`
    obj.insert("name".into(), Value::String(name.clone()));
    obj.insert("question_name".into(), Value::String(name));
    Ok(())
}

/// `Regexp.new("\\[#{variable}\\]")` for a blank or variable name: Rails
/// inserts the name verbatim, so regex syntax in an imported name is read
/// by Onigmo, and a pattern it rejects raises `RegexpError`.
fn blank_regex(variable: &str) -> Result<onig::Regex, Fallback> {
    let source = format!(r"\[{variable}\]");
    onig::Regex::with_options(&source, onig::RegexOptions::REGEX_OPTION_NONE, onig::Syntax::ruby())
        .map_err(|e| Fallback::raised("RegexpError", format!("{}: /{source}/", e.description())))
}

/// Ruby `String#sub(re, replacement)` / `gsub`: the replacement's `\0`-`\9`,
/// `\&`, `` \` ``, `\'` and `\\` escapes.
fn ruby_sub(text: &str, re: &onig::Regex, replacement: &str, global: bool) -> String {
    let mut out = String::new();
    let mut last = 0;
    for caps in re.captures_iter(text) {
        let (start, end) = caps.pos(0).expect("whole match");
        out.push_str(&text[last..start]);
        let mut chars = replacement.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match chars.peek().copied() {
                Some('0' | '&') => {
                    chars.next();
                    out.push_str(&text[start..end]);
                }
                Some(n @ '1'..='9') => {
                    chars.next();
                    if let Some(group) = caps.at((n as u8 - b'0') as usize) {
                        out.push_str(group);
                    }
                }
                Some('`') => {
                    chars.next();
                    out.push_str(&text[..start]);
                }
                Some('\'') => {
                    chars.next();
                    out.push_str(&text[end..]);
                }
                Some('\\') => {
                    chars.next();
                    out.push('\\');
                }
                _ => out.push('\\'),
            }
        }
        last = end;
        if !global {
            break;
        }
    }
    out.push_str(&text[last..]);
    out
}

/// QuizQuestionBuilder interpolates identifiers and variable names with
/// String#to_s. Preserve nils in arrays (this data has not gone through Rack).
pub(super) fn interpolate(value: Option<&Value>) -> String {
    fn as_param(v: &Value) -> api::Param {
        use api::Param;
        match v {
            Value::Null => Param::Null,
            Value::String(s) => Param::Str(s.clone()),
            Value::Number(n) => Param::Num(n.to_string()),
            Value::Bool(b) => Param::Bool(*b),
            Value::Array(items) => Param::List(items.iter().map(as_param).collect()),
            Value::Object(fields) => Param::Hash(fields.iter().map(|(k, v)| (k.clone(), as_param(v))).collect()),
        }
    }
    value.map(|v| as_param(v).ruby_to_s()).unwrap_or_default()
}

/// The `question_text` a `fill_in_multiple_blanks_question` (an `<input>` per
/// blank) or `multiple_dropdowns_question` (a `<select>`) shows, each blank's
/// first `[name]` replaced; the original goes to `original_question_text`.
fn decorate_blanks(obj: &mut Map<String, Value>, dropdowns: bool) -> Result<(), Fallback> {
    let qid = interpolate(obj.get("id"));
    let Some(Value::Array(answers)) = obj.get("answers") else {
        return Err(Fallback::nil_method("pluck"));
    };
    let blank_of = |a: &Value| -> Result<Option<String>, Fallback> {
        match a.get("blank_id") {
            None | Some(Value::Null) => Ok(None),
            b => Ok(Some(interpolate(b))),
        }
    };
    let mut variables: Vec<Option<String>> = Vec::new();
    for a in answers {
        let b = blank_of(a)?;
        if !variables.contains(&b) {
            variables.push(b);
        }
    }
    let Some(Value::String(original)) = obj.get("question_text").cloned() else {
        return Err(Fallback::nil_method("sub"));
    };
    let mut text = original.clone();
    for variable in &variables {
        let name = variable.clone().unwrap_or_default();
        let vid = super::grader::variable_id(&name);
        let replacement = if dropdowns {
            let mut options = Vec::new();
            for a in answers.iter() {
                if blank_of(a)? != *variable {
                    continue;
                }
                let answer_text = match a.get("text") {
                    Some(Value::String(t)) => t.clone(),
                    _ => return Err(Fallback::raised("TypeError", "no implicit conversion of nil into String".into())),
                };
                let id = interpolate(a.get("id"));
                let option = format!("<option value='{id}'>{}</option>", super::show_page::html_escape(&answer_text));
                // `#{options}` interpolates the Array: `Array#inspect`
                options.push(
                    api::params::ruby_str_inspect(&option),
                );
            }
            format!(
                "<select class='question_input' name='question_{qid}_{vid}'>\n  <option value=''>\n    [ Select ]\n  </option>\n  [{}]\n</select>\n",
                options.join(", ")
            )
        } else {
            format!(
                "<input\n  class='question_input'\n  type='text'\n  autocomplete='off'\n  style='width: 120px;'\n  name='question_{qid}_{vid}'\n  value='{{{{question_{qid}_{vid}}}}}' />\n"
            )
        };
        text = ruby_sub(&text, &blank_regex(&name)?, &replacement, false);
    }
    obj.insert("original_question_text".into(), Value::String(original));
    obj.insert("question_text".into(), Value::String(text));
    Ok(())
}

/// `calculated_question`: one of the answers (`sample`), its variables'
/// values put into the text (`I18n.n(TextHelper.round_if_whole(value).to_s)`).
fn decorate_calculated(obj: &mut Map<String, Value>) -> Result<(), Fallback> {
    let mut answers = match obj.get("answers") {
        Some(Value::Array(a)) => a.clone(),
        _ => return Err(Fallback::nil_method("sample")),
    };
    let picked = match answers.len() {
        0 => None,
        n => Some(answers.swap_remove((random_u64() as usize) % n)),
    };
    let mut text = match obj.get("question_text") {
        Some(Value::String(t)) => Some(t.clone()),
        _ => None,
    };
    if let Some(answer) = &picked {
        let Some(Value::Array(variables)) = answer.get("variables") else {
            return Err(Fallback::nil_method("each"));
        };
        for variable in variables {
            let name = interpolate(variable.get("name"));
            // `TextHelper.round_if_whole(value).to_s`
            let value = match variable.get("value") {
                Some(Value::Number(n)) if n.is_f64() => {
                    let f = n.as_f64().unwrap_or(f64::NAN);
                    if f.is_finite() && f.fract() == 0.0 && f.abs() < 9.2e18 {
                        (f as i64).to_string()
                    } else {
                        crate::throttle::ruby_float(f)
                    }
                }
                v => interpolate(v),
            };
            let Some(t) = text.as_deref() else {
                return Err(Fallback::nil_method("gsub"));
            };
            text = Some(ruby_sub(t, &blank_regex(&name)?, &number_to_delimited(&value), true));
        }
    }
    obj.insert("answers".into(), Value::Array(picked.into_iter().collect()));
    obj.insert("question_text".into(), text.map_or(Value::Null, Value::String));
    Ok(())
}

/// `ActiveSupport::NumberHelper.number_to_delimited` in English on a
/// string: unchanged unless `Float()` reads it.
fn number_to_delimited(s: &str) -> String {
    static FLOAT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = FLOAT.get_or_init(|| {
        regex::Regex::new(r"^\s*[-+]?(\d+(_\d+)*)(\.\d+(_\d+)*)?([eE][-+]?\d+(_\d+)*)?\s*$").expect("float regex")
    });
    if !re.is_match(s) {
        return s.to_string();
    }
    let (left, right) = match s.split_once('.') {
        Some((l, r)) => (l, Some(r)),
        None => (s, None),
    };
    // `/(\d)(?=(\d\d\d)+(?!\d))/`: a comma after each digit followed by whole groups of three
    let b: Vec<char> = left.chars().collect();
    let mut out = String::new();
    for (i, c) in b.iter().enumerate() {
        out.push(*c);
        if c.is_ascii_digit() {
            let run = b[i + 1..].iter().take_while(|d| d.is_ascii_digit()).count();
            if run > 0 && run % 3 == 0 {
                out.push(',');
            }
        }
    }
    match right {
        Some(r) => format!("{out}.{r}"),
        None => out,
    }
}

/// The submission's `quiz_data` YAML. A JSON round trip turns each entry's
/// `published_at` (a `TimeWithZone`) into a plain hash, so put back the
/// quiz's own value, or `now` for a preview's freshly generated data.
pub(super) fn submission_quiz_data_yaml(
    questions: &[Value],
    quiz_data: Option<&str>,
    now: Option<NaiveDateTime>,
) -> String {
    use canvas_core::yaml::Value as Y;
    let originals: Vec<(i64, Y)> = match quiz_data.and_then(|raw| yaml::decode(raw).ok()) {
        Some(Y::Array(entries)) => entries
            .into_iter()
            .filter_map(|e| match e {
                Y::Hash(kv) | Y::HashWithIndifferentAccess(kv) => {
                    let get = |key: &str| {
                        kv.iter()
                            .find(|(k, _)| matches!(k, Y::Str(x) | Y::Symbol(x) if x == key))
                            .map(|(_, v)| v.clone())
                    };
                    match (get("id"), get("published_at")) {
                        (Some(Y::Int(id)), Some(p)) => Some((id, p)),
                        _ => None,
                    }
                }
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let mut out = json_to_yaml(&Value::Array(questions.to_vec()));
    if let Y::Array(entries) = &mut out {
        for e in entries {
            let (Y::Hash(kv) | Y::HashWithIndifferentAccess(kv)) = e else { continue };
            let id = kv.iter().find_map(|(k, v)| match (k, v) {
                (Y::Str(x), Y::Int(i)) if x == "id" => Some(*i),
                _ => None,
            });
            for (k, v) in kv.iter_mut() {
                if matches!(k, Y::Str(x) if x == "published_at") {
                    if let Some(orig) = id.and_then(|id| originals.iter().find(|o| o.0 == id))
                        .or_else(|| originals.iter().find(|o| super::common::yaml_to_json(&o.1) == super::common::yaml_to_json(v)))
                    {
                        *v = orig.1.clone();
                    } else if let Some(t) = now {
                        // the preview's regenerated questions share one `Time.zone.now`
                        *v = super::common::time_with_zone_utc(t);
                    }
                }
            }
        }
    }
    super::common::psych_anchor_published_at(&yaml::encode(&out))
}

/// `quiz_data` as the `submission_created` event's JSON stores it: each
/// `published_at` is `TimeWithZone#as_json` (whole seconds).
pub(super) fn event_quiz_data(mut questions: Vec<Value>, quiz_data: Option<&str>) -> Vec<Value> {
    use canvas_core::yaml::Value as Y;
    fn time_of(v: &Y) -> Option<String> {
        match v {
            // `ActiveSupport::JSON::Encoding.time_precision = 0`
            Y::Time(t) | Y::DateTime(t) => Some(format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
                t.year, t.month, t.day, t.hour, t.min, t.sec
            )),
            Y::Object { ivars, .. } => ivars.iter().find_map(|(k, v)| match k {
                Y::Str(s) | Y::Symbol(s) if s == "time" => time_of(v),
                _ => None,
            }),
            _ => None,
        }
    }
    let originals: Vec<(i64, String)> = match quiz_data.and_then(|raw| yaml::decode(raw).ok()) {
        Some(Y::Array(entries)) => entries
            .into_iter()
            .filter_map(|e| match e {
                Y::Hash(kv) | Y::HashWithIndifferentAccess(kv) => {
                    let id = kv.iter().find_map(|(k, v)| match (k, v) {
                        (Y::Str(x), Y::Int(i)) if x == "id" => Some(*i),
                        _ => None,
                    })?;
                    let t = kv.iter().find_map(|(k, v)| match k {
                        Y::Str(x) if x == "published_at" => time_of(v),
                        _ => None,
                    })?;
                    Some((id, t))
                }
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    for q in &mut questions {
        let id = q.get("id").and_then(Value::as_i64);
        if let Some(obj) = q.as_object_mut() {
            if obj.contains_key("published_at") {
                if let Some(t) = id.and_then(|id| originals.iter().find(|o| o.0 == id)) {
                    obj.insert("published_at".into(), Value::String(t.1.clone()));
                }
            }
        }
    }
    questions
}

/// Compute `submission.end_at` matching `Quiz#build_submission_end_at`.
pub fn compute_submission_end_at(
    quiz: &QuizRow,
    extra_time: i32,
    manually_unlocked: bool,
    eff_lock_at: Option<WideTime>,
    in_paced: bool,
    now: NaiveDateTime,
) -> Option<WideTime> {
    submission_deadline(quiz.time_limit, extra_time, manually_unlocked, eff_lock_at, in_paced, now)
}

fn submission_deadline(
    limit: Option<i32>,
    extra_time: i32,
    manually_unlocked: bool,
    eff_lock_at: Option<WideTime>,
    in_paced: bool,
    now: NaiveDateTime,
) -> Option<WideTime> {
    let mut end_at = limit
        .filter(|&tl| tl > 0)
        .map(|tl| WideTime::from(now + TimeDelta::minutes(i64::from(tl) + i64::from(extra_time))));
    if !manually_unlocked && !in_paced {
        if let Some(lock) = eff_lock_at {
            end_at = Some(match end_at {
                Some(e) => e.min(lock),
                None => lock,
            });
        }
    }
    end_at
}

// ============================================================================
// POST /courses/{course_id}/quizzes/{id}/take (`start_quiz!`)
// ============================================================================

async fn render_show_from_post(
    call: Call,
    uri: axum::http::Uri,
    headers: axum::http::HeaderMap,
    raw_course_id: String,
    raw_quiz_id: String,
    mode: super::show_page::ShowMode,
) -> Outcome {
    let (mut parts, ()) = axum::http::Request::post(uri)
        .body(())
        .expect("a parsed Uri builds a request")
        .into_parts();
    parts.headers = headers.clone();
    let params = call.params;
    let mut req = Req::from_parts(call.ctx, &parts);
    req.params = params;
    if req.ctx.session.as_ref().is_some_and(|s| s.require_terms) {
        return crate::session::terms_required(req).await;
    }
    super::show_page::quizzes_show_inner(req, headers, raw_course_id, raw_quiz_id, mode).await
}

/// `show` sets its js_env before `start_quiz!` generates the submission,
/// so an exception there leaves that js_env on Rails' 500 page. The raise
/// stands whatever this rerun of `show` answers.
fn is_raise(e: &Fallback) -> bool {
    e.0 == Fallback::RAISED.0
}

async fn note_show_env(call: Call, uri: axum::http::Uri, headers: axum::http::HeaderMap, raw_course_id: String, raw_quiz_id: String) {
    let mode = super::show_page::ShowMode::Raised;
    let _ = render_show_from_post(call, uri, headers, raw_course_id, raw_quiz_id, mode).await;
}

async fn quizzes_take_post_action(
    call: Call,
    headers: axum::http::HeaderMap,
    uri: axum::http::Uri,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
    access_code: Option<String>,
    session: &mut SessionHash,
    remote_ip: Option<std::net::IpAddr>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;

    let preview_param = call.params.get("preview").map(str::to_string);

    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let pool = call.ctx.app.db.default_pool();
    let quiz = match api::find::find_id(&raw_quiz_id)? {
        Some(quiz_id) => qdb::find_course_quiz(pool, course.id, quiz_id).await?,
        None => None,
    };
    let Some(quiz) = quiz else {
        return render_show_from_post(
            call,
            uri,
            headers,
            raw_course_id,
            raw_quiz_id,
            super::show_page::ShowMode::Show,
        )
        .await;
    };

    let viewer = call.ctx.login.as_ref().map(|l| l.user.id);
    let me = viewer.unwrap_or_default();
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let mut cp = eval_course_perms(&mut perm, &course, viewer).await?;
    super::common::load_observer_context(pool, course.id, viewer, &mut cp).await?;

    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = qdb::user_student_section_ids(pool, course.id, me).await?;
    let visible = quiz_visible_to_user(pool, &quiz, &cp, viewer, &q_ovs, &ov_students, &student_secs).await?;
    let now = call.ctx.clock.now_naive();
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, viewer, visible, has_gp, now).await?;

    if !rights.read || !visible || (viewer.is_none() && call.params.boolean("force_user")) {
        return render_show_from_post(
            call,
            uri,
            headers,
            raw_course_id,
            raw_quiz_id,
            super::show_page::ShowMode::Show,
        )
        .await;
    }

    // `can_take_quiz?`: `return true if params[:preview] && can_preview?` runs BEFORE access_code / ip_filter
    if let Some(preview) = preview_param.clone() {
        if rights.preview && quiz.workflow_state != "deleted" {
            let module_tags =
                super::module_action::load_tags(pool, quiz.id, quiz.assignment_id).await?;
            super::module_action::run(
                &call.ctx, &module_tags, course.id, quiz.assignment_id, me,
                super::module_action::Action::Read, None, now,
            )
            .await?;
            let started = start_preview(&call, &headers, &course, &quiz, &preview, me).await;
            if started.as_ref().is_err_and(is_raise) {
                note_show_env(call, uri, headers, raw_course_id, raw_quiz_id).await;
            }
            return started;
        }
    }

    if quiz.workflow_state != "available" || !rights.submit {
        return render_show_from_post(
            call,
            uri,
            headers,
            raw_course_id,
            raw_quiz_id,
            super::show_page::ShowMode::Show,
        )
        .await;
    }

    let code = viewer.is_none().then(|| super::common::ensure_temporary_user_code(session).0);
    let mut existing = match code.as_deref() {
        Some(code) => qdb::find_preview_quiz_submission(pool, quiz.id, code).await?,
        None => qdb::find_quiz_submission_for_user(pool, quiz.id, me, false).await?,
    };
    let timer_autosubmit_disabled = quiz.disable_timer_autosubmission
        && super::common::feature_enabled(
            &call,
            ContextRef::Account(course.root_account_id),
            "timer_without_autosubmission",
        )
        .await?;
    if let Some(ref sub) = existing {
        if super::common::submission_needs_grading_full(
            pool,
            course.id,
            &quiz,
            sub,
            now,
            timer_autosubmit_disabled,
            false,
            true,
        )
        .await?
        {
            let qsid = sub.id;
            let to_grade = existing.take().unwrap();
            // write-safety: grades; Rails' rerun finds it graded
            super::submit::grade_outstanding(&call.ctx, &call.origin, &course, &quiz, to_grade, now).await?;
            existing = qdb::find_quiz_submission(pool, Some(quiz.id), qsid, false).await?;
        }
    }

    // `can_take_quiz?`: `return false if @submission&.completed? && @submission.attempts_left == 0`
    if let Some(ref sub) = existing {
        let allowed = quiz.allowed_attempts.unwrap_or(1);
        let attempts_left = if allowed < 0 {
            -1
        } else {
            (allowed - sub.attempt.unwrap_or(0) + sub.extra_attempts.unwrap_or(0)).max(0)
        };
        if sub.is_completed() && attempts_left == 0 {
            return render_show_from_post(
                call,
                uri,
                headers,
                raw_course_id,
                raw_quiz_id,
                super::show_page::ShowMode::Show,
            )
            .await;
        }
    }

    let in_paced = qdb::course_enable_paces(pool, course.id).await?;
    let (_, eff_unlock_at, eff_lock_at) =
        effective_dates_for_user(&quiz, &q_ovs, &ov_students, &student_secs, me);
    if quiz_is_date_locked(eff_unlock_at, eff_lock_at, existing.as_ref(), in_paced, now)
        || (viewer.is_some() && !cp.read_as_admin && qdb::user_all_enrollments_inactive(pool, course.id, me).await?)
    {
        return render_show_from_post(
            call,
            uri,
            headers,
            raw_course_id,
            raw_quiz_id,
            super::show_page::ShowMode::Show,
        )
        .await;
    }

    // `QuizEligibility#need_access_code?` and `#invalid_ip?`
    if let Some(code) = quiz.access_code.as_deref().filter(|s| !s.is_empty()) {
        if access_code.as_deref() != Some(code) {
            return render_show_from_post(
                call,
                uri,
                headers,
                raw_course_id,
                raw_quiz_id,
                super::show_page::ShowMode::AccessCode,
            )
            .await;
        }
    }
    if quiz.ip_filter.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        let ip = super::common::quiz_client_ip(&call, &headers, remote_ip).await?;
        if super::common::ip_denied(quiz.ip_filter.as_deref(), ip)? {
            return render_show_from_post(
                call,
                uri,
                headers,
                raw_course_id,
                raw_quiz_id,
                super::show_page::ShowMode::InvalidIp,
            )
            .await;
        }
    }

    let module_tags = if let Some(uid) = viewer.filter(|_| !rights.update && !existing.as_ref().is_some_and(|s| s.manually_unlocked == Some(true))) {
        let (tags, lock) = super::module_action::load_with_lock(
            &call.ctx, course.id, quiz.id, quiz.assignment_id, uid, now, true,
        ).await?;
        if lock.is_some() {
            return render_show_from_post(
                call, uri, headers, raw_course_id, raw_quiz_id, super::show_page::ShowMode::Show,
            ).await;
        }
        tags
    } else {
        super::module_action::load_tags(pool, quiz.id, quiz.assignment_id).await?
    };
    let needs_new = existing.as_ref().is_none_or(|s| !s.is_untaken());
    let sub_questions = if needs_new {
        match build_submission_questions(&call, &quiz).await {
            Ok(draw) => draw,
            Err(e) => {
                if is_raise(&e) {
                    note_show_env(call, uri, headers, raw_course_id, raw_quiz_id).await;
                }
                return Err(e);
            }
        }
    } else {
        QuestionDraw::default()
    };
    if viewer.is_some() {
        super::module_action::run(
            &call.ctx, &module_tags, course.id, quiz.assignment_id, me,
            super::module_action::Action::Read, None, now,
        )
        .await?;
    }
    if let Some(ref sub) = existing {
        if sub.is_untaken() {
            // Already active untaken submission -> redirect directly to GET /take!
            let take_url = format!("{}/courses/{}/quizzes/{}/take", call.origin, course.id, quiz.id);
            return Ok(redirect::found(&take_url).into_response());
        }
    }

    let started = start_attempt(&call, &course, &quiz, viewer, code.as_deref(), Some(false), existing.as_ref(),
        sub_questions, eff_lock_at, in_paced).await;
    if let Err(e) = started {
        if is_raise(&e) {
            note_show_env(call, uri, headers, raw_course_id, raw_quiz_id).await;
        }
        return Err(e);
    }
    if let Some(me) = viewer {
        let _ = qdb::log_asset_user_access_level(
            pool,
            me,
            "Course",
            course.id,
            course.root_account_id,
            &format!("quizzes:quiz_{}", quiz.id),
            "quizzes",
            "quizzes",
            quiz.title.as_deref(),
            true,
            now,
        )
        .await;

    }
    let take_url = format!("{}/courses/{}/quizzes/{}/take", call.origin, course.id, quiz.id);
    Ok(redirect::found(&take_url).into_response())
}

/// Quiz#generate_submission for an attempt on the published questions.
/// Direct turn-in can create an attempt without visiting the take page.
pub(super) async fn start_attempt(
    call: &Call,
    course: &canvas_db::serializer_rows::Course,
    quiz: &QuizRow,
    viewer: Option<i64>,
    code: Option<&str>,
    was_preview: Option<bool>,
    existing: Option<&QuizSubmissionRow>,
    draw: QuestionDraw,
    eff_lock_at: Option<WideTime>,
    in_paced: bool,
) -> Result<i64, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let sub_questions = draw.materialize(call, quiz).await?;
    let quiz_data_yaml = submission_quiz_data_yaml(&sub_questions, quiz.quiz_data.as_deref(), None);
    let ver = qdb::version_number(pool, "Quizzes::Quiz", quiz.id).await?;
    let extra_time = existing.as_ref().and_then(|s| s.extra_time).unwrap_or(0);
    let manually_unlocked = existing
        .as_ref()
        .is_some_and(|s| s.manually_unlocked.unwrap_or(false));
    let end_at = compute_submission_end_at(
        quiz,
        extra_time,
        manually_unlocked,
        eff_lock_at,
        in_paced,
        now,
    );
    let token = random_hex_token();

    // `update_assignment_submission`: a quiz for an online_quiz assignment
    // links the user's submission when it saves
    let link_submission = match quiz.assignment_id.zip(viewer) {
        Some((aid, me)) => match canvas_db::media_services_rows::quiz_assignment_submission(pool, aid, me).await? {
            Some((types, Some(sub))) if types.as_deref() == Some("online_quiz") => Some(sub),
            Some((types, None)) if types.as_deref() == Some("online_quiz") => Some(
                canvas_db::submissions_rows::find_or_create_submission_minimal(
                    pool,
                    course.id,
                    aid,
                    me,
                    course.root_account_id,
                    now,
                )
                .await?,
            ),
            _ => None,
        },
        None => None,
    };

    let qs_id = qdb::create_or_start_first_quiz_submission(
        pool,
        existing.as_ref().map(|s| s.id),
        quiz.id,
        viewer,
        code,
        was_preview,
        quiz.points_possible,
        quiz.root_account_id.or(Some(course.root_account_id)),
        ver as i32,
        &quiz_data_yaml,
        &token,
        end_at,
        now,
    )
    .await?;

    if let Some(sub) = link_submission {
        canvas_db::media_services_rows::link_quiz_submission(pool, qs_id, sub).await?;
        qdb::touch_submission(pool, sub, now).await?;
    }

    // Record `submission_created` event (`QuizSubmission#record_creation_event`)
    let ev_data = json!({
        "quiz_version": ver,
        "quiz_data": event_quiz_data(sub_questions, quiz.quiz_data.as_deref()),
    });
    // the json column encodes through `ActiveSupport::JSON`
    let ev_data_str = crate::api::json::escape_html_entities(&serde_json::to_string(&ev_data).unwrap_or_default());
    let new_attempt = existing
        .as_ref()
        .map(|s| s.attempt.unwrap_or(0) + 1)
        .unwrap_or(1);
    let _ = qdb::insert_quiz_submission_event(
        pool,
        qs_id,
        new_attempt,
        "submission_created",
        Some(&ev_data_str),
        None,
        quiz.root_account_id.or(Some(course.root_account_id)),
        now,
    )
    .await;

    Ok(qs_id)
}

// ============================================================================
// GET /courses/{course_id}/quizzes/{id}/take (+ /questions/{question_id})
// ============================================================================

async fn quizzes_take_get_inner(
    req: Req,
    headers: axum::http::HeaderMap,
    raw_course: String,
    raw_quiz: String,
    raw_question_id: Option<String>,
    remote_ip: Option<std::net::IpAddr>,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    crate::api::format::segment(&raw_quiz)?;
    // `take/questions/:question_id(.:format)`
    let raw_question_id = match raw_question_id {
        Some(q) => Some(crate::api::format::split(&q)?.0.to_string()),
        None => None,
    };
    let preview_param = req.params.get("preview").is_some();
    let Some(course_id) = find_active_course(&req, &raw_course, "quizzes#take non-numeric course_id").await? else {
        return Box::pin(course_not_found(&req, &headers, Before::Plain)).await;
    };
    let quiz_id = crate::api::find::find_id(&raw_quiz)?;
    // `submission.question(params[:question_id])`: `q[:id].to_i == id.to_i`
    let req_question_id = raw_question_id.as_deref().map(api::paginate::ruby_to_i);

    let shell = if req.ctx.login.is_some() {
        Shell::load(&req).await?
    } else {
        Shell::load_anonymous(&req).await?
    };
    let ctx = CourseShell::load_any_root(&req, &shell, course_id, TAKE_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();

    let quiz = match quiz_id {
        Some(id) => qdb::find_course_quiz(pool, course_id, id).await?,
        None => None,
    };
    let Some(quiz) = quiz else {
        return Box::pin(quiz_not_found(&req, &shell, course_id, &headers, Before::Show)).await;
    };
    let quiz_id = quiz.id;
    // `authorized_action(@quiz, :read)` decides first for an unpublished quiz
    // (a deleted one redirects before that)
    if quiz.workflow_state == "deleted" {
        let loc = format!("{}/courses/{course_id}/quizzes", shell.base_url);
        return super::show_page::redirect_with_flash_error(&req, &headers, &loc, "That quiz has been deleted");
    }
    let unpublished = quiz.workflow_state != "available";
    let sess = Some(SessionHash::from_headers(&req.ctx.app.cookie_key, &headers, req.ctx.clock.now().timestamp()));

    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let course_row = canvas_db::serializer_rows::courses(pool, &[course_id])
        .await?
        .into_iter()
        .next()
        .ok_or(Fallback::NOT_FOUND)?;

    let me = shell.user.id;
    let course_is_public = course_env.is_public.unwrap_or(false);
    let viewer = (!shell.anonymous).then_some(me);
    let cp = if let Some(uid) = viewer {
        course_perms_from_shell(pool, &ctx, course_id, course_is_public, uid).await?
    } else {
        super::common::CoursePerms { read: ctx.can("read"), course_is_public, ..Default::default() }
    };
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = qdb::user_student_section_ids(pool, course_id, me).await?;
    let visible = quiz_visible_to_user(pool, &quiz, &cp, viewer, &q_ovs, &ov_students, &student_secs).await?;
    if !visible || (shell.anonymous && (req.params.boolean("force_user") || !cp.read)) {
        return super::show_page::quizzes_show_inner(
            req, headers, raw_course, raw_quiz, super::show_page::ShowMode::Show,
        )
        .await;
    }

    let now = req.ctx.clock.now_naive();
    let has_gp = qdb::course_has_grading_periods(pool, course_id).await?;
    let rights = eval_quiz_rights(pool, &course_row, &quiz, &cp, viewer, visible, has_gp, now).await?;
    if !rights.read {
        crate::page::html_denial(&req)?;
        let public = course_is_public.then(|| course_env.name.clone().unwrap_or_default());
        // `take` is `quizzes#show`: `rce_js_env` and `set_download_submission_dialog_title` ran first
        let mut env = Box::pin(super::not_found::course_rce_env(&req, &shell, &ctx)).await?;
        env.insert("SUBMISSION_DOWNLOAD_DIALOG_TITLE".into(), json!("Download All Quiz File Upload Submissions"));
        return super::not_found::quiz_unauthorized(&req, &shell, ctx, &headers, public, env).await;
    }

    if crate::page::missing_html_view(&req) {
        return Err(Fallback::unknown_format_at(crate::page::error_pages::ErrorAt::new("Course", course_id, Some("quizzes"))));
    }
    let previewing = preview_param && rights.preview;
    if !previewing {
        if unpublished || !rights.submit {
            return super::show_page::quizzes_show_inner(
                req, headers, raw_course, raw_quiz, super::show_page::ShowMode::Show,
            )
            .await;
        }
        if let Some(code) = quiz.access_code.as_deref().filter(|s| !s.is_empty()) {
            if sess.as_ref().and_then(|s| session_access_code(s, quiz.id)).as_deref() != Some(code) {
                return super::show_page::quizzes_show_inner(
                    req, headers, raw_course, raw_quiz, super::show_page::ShowMode::AccessCode,
                )
                .await;
            }
        }
        if quiz.ip_filter.as_deref().is_some_and(|s| !s.trim().is_empty()) {
            let fenv_ip = FlagEnv {
                pool,
                registry: &req.ctx.app.flags,
                site_admin_id: Some(shell.site_admin),
                domain_root_account_id: Some(shell.root.id),
                local: req.ctx.app.test_mode,
            };
            let sa_target = Target::existing(&fenv_ip, ContextRef::Account(shell.site_admin)).await?;
            let use_xff = fenv_ip
                .feature_enabled(&sa_target, "classic_quizzes_client_ip")
                .await?;
            let eff_ip = if use_xff {
                headers
                    .get("x-forwarded-for")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.split(',').next())
                    .map(str::trim)
                    .and_then(|s| s.parse::<std::net::IpAddr>().ok())
            } else {
                remote_ip
            };
            if super::common::ip_denied(quiz.ip_filter.as_deref(), eff_ip)? {
                return super::show_page::quizzes_show_inner(
                    req, headers, raw_course, raw_quiz, super::show_page::ShowMode::InvalidIp,
                )
                .await;
            }
        }
    }

    let found = if previewing || shell.anonymous {
        match sess.as_ref().and_then(super::common::temporary_user_code) {
            Some(code) => qdb::find_preview_quiz_submission(pool, quiz.id, &code)
                .await?
                .filter(|s| !previewing || s.is_preview()),
            None => None,
        }
    } else {
        qdb::find_quiz_submission_for_user(pool, quiz.id, me, false).await?
    };
    let sub = match found {
        Some(s) if s.is_untaken() || s.is_preview() => s,
        _ => {
            return super::show_page::quizzes_show_inner(
                req, headers, raw_course, raw_quiz, super::show_page::ShowMode::Implicit,
            )
            .await;
        }
    };

    let in_paced = qdb::course_enable_paces(pool, course_id).await?;
    let (eff_due_at, eff_unlock_at, eff_lock_at) =
        effective_dates_for_user(&quiz, &q_ovs, &ov_students, &student_secs, me);
    if !previewing && quiz_is_date_locked(eff_unlock_at, eff_lock_at, Some(&sub), in_paced, now) {
        return super::show_page::quizzes_show_inner(
            req, headers, raw_course, raw_quiz, super::show_page::ShowMode::Show,
        )
        .await;
    }

    let module_tags = if let Some(uid) = viewer.filter(|_| !rights.update && sub.manually_unlocked != Some(true)) {
        let (tags, lock) = super::module_action::load_with_lock(
            &req.ctx, course_id, quiz.id, quiz.assignment_id, uid, now, true,
        ).await?;
        if lock.is_some() {
            return super::show_page::quizzes_show_inner(
                req, headers, raw_course, raw_quiz, super::show_page::ShowMode::Show,
            ).await;
        }
        tags
    } else {
        super::module_action::load_tags(pool, quiz.id, quiz.assignment_id).await?
    };

    // Check `needs_grading?(strict: true)` -> grade overdue submission then render show
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let root_target = Target::existing(&fenv, ContextRef::Account(course_env.root_account_id))
        .await?;
    let timer_autosubmit_flag = fenv
        .feature_enabled(&root_target, "timer_without_autosubmission")
        .await?;
    let timer_autosubmit_disabled = quiz.disable_timer_autosubmission && timer_autosubmit_flag;
    if !previewing
        && super::common::submission_needs_grading_full(
            pool,
            course_id,
            &quiz,
            &sub,
            now,
            timer_autosubmit_disabled,
            false,
            true,
        )
        .await?
    {
        // write-safety: grades; Rails' rerun finds it graded
        super::submit::grade_outstanding(&req.ctx, &req.base_url(), &course_row, &quiz, sub, now).await?;
        return super::show_page::quizzes_show_inner(
            req, headers, raw_course, raw_quiz, super::show_page::ShowMode::Show,
        )
        .await;
    }

    // `flash.now[:notice]` when `less_than_allotted_time?`
    let short_time_notice = matches!(
        (quiz.time_limit, sub.started_at, sub.end_at),
        (Some(tl), Some(started), Some(end)) if end < (started + TimeDelta::minutes(i64::from(tl))).into()
    );

    ctx.configure_dates(&shell)?;

    // `user_content(..., location: "quiz_submission_#{@submission.id}")`
    let ureq = crate::user_content::Req {
        ctx: &req.ctx,
        origin: &shell.base_url,
        no_verifiers: req.params.get("no_verifiers").is_some(),
    };
    let location = format!("quiz_submission_{}", sub.id);
    let uc = crate::user_content::Content {
        ctx_type: "Course",
        ctx_id: course_id,
        media_ctx: None,
        location: Some(&location),
        viewer,
        is_public: course_is_public,
    };
    let description_html = match quiz.description.as_deref() {
        Some(d) => crate::user_content::rewrite_html(&ureq, d, &uc).await?,
        None => String::new(),
    };

    // Decode `submission.quiz_data` and `submission.submission_data`
    let mut all_questions: Vec<Value> = match decode_yaml_json(sub.quiz_data.as_deref())? {
        Some(Value::Array(arr)) => arr.into_iter().filter(|v| !v.is_null()).collect(),
        _ => Vec::new(),
    };
    let stored_params: Map<String, Value> = match decode_yaml_json(sub.submission_data.as_deref())? {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };

    // Validate `params[:question_id]`
    if let Some(req_qid) = req_question_id {
        let found = all_questions
            .iter()
            .any(|q| q.get("id").and_then(Value::as_i64) == Some(req_qid));
        if !found {
            let show_url = format!("{}/courses/{course_id}/quizzes/{quiz_id}", shell.base_url);
            return Ok(redirect::found(&show_url).into_response());
        }
    }

    // Determine current questions (`TakeQuizPresenter#determine_current_questions`)
    let current_indices: Vec<usize> = if quiz.cant_go_back {
        let first_unread = all_questions.iter().position(|q| {
            let qid = q.get("id").and_then(Value::as_i64).unwrap_or(0);
            !value_is_present(stored_params.get(&format!("_question_{qid}_read")))
        });
        match first_unread {
            Some(i) => vec![i],
            None if !all_questions.is_empty() => vec![all_questions.len() - 1],
            None => Vec::new(),
        }
    } else if let Some(req_qid) = req_question_id {
        all_questions
            .iter()
            .position(|q| q.get("id").and_then(Value::as_i64) == Some(req_qid))
            .map(|i| vec![i])
            .unwrap_or_default()
    } else if quiz.one_question_at_a_time {
        if all_questions.is_empty() {
            Vec::new()
        } else {
            vec![0]
        }
    } else {
        (0..all_questions.len()).collect()
    };

    let mut math_changes = Vec::new();
    if req.params.get("fixup_quiz_math_questions") == Some("1")
        && let Some(yaml) = super::math::fix(sub.quiz_data.as_deref(), None)
        && let Some(Value::Array(questions)) = decode_yaml_json(Some(&yaml))?
    {
        all_questions = questions.into_iter().filter(|q| !q.is_null()).collect();
        math_changes.push((sub.id, yaml));
    }

    let mut originals = Vec::with_capacity(current_indices.len());
    for &idx in &current_indices {
        let q = &mut all_questions[idx];
        originals.push(q.clone());
        rewrite_field(&ureq, &uc, q, "text_after_answers").await?;
        rewrite_field(&ureq, &uc, q, "question_text").await?;
        if let Some(Value::Array(arr)) = q.get_mut("answers") {
            for a in arr {
                rewrite_field(&ureq, &uc, a, "html").await?;
                rewrite_field(&ureq, &uc, a, "left_html").await?;
            }
        }
    }

    // Build ENV (matching `QuizzesController#show` + `take_quiz`)
    let account_chain = penv::account_chain_settings(pool, course_env.account_id).await?;
    let account_target = Target::existing(&fenv, ContextRef::Account(course_env.account_id))
        .await?;
    let new_sis_integrations = fenv
        .feature_enabled(&account_target, "new_sis_integrations")
        .await?;
    let sis_syncing = account_inherited_bool(&account_chain, "sis_syncing", false);
    let sis_due_date_flag =
        account_inherited_bool(&account_chain, "sis_require_assignment_due_date", false);
    let due_date_required = sis_syncing && sis_due_date_flag && new_sis_integrations;
    let assign_to_tags =
        account_inherited_bool(&account_chain, "allow_assign_to_differentiation_tags", false);
    let can_manage_tags = ctx.can("manage_tags_add")
        || ctx.can("manage_tags_manage")
        || ctx.can("manage_tags_delete");

    let asg_meta_map = qdb::quiz_assignments_meta(pool, &aids).await?;
    let asg_meta = quiz.assignment_id.and_then(|aid| asg_meta_map.get(&aid));
    let asg_title = asg_meta.and_then(|m| m.title.as_deref());
    let display_title = quiz_display_title(&quiz, asg_title);
    let sections = penv::active_course_sections(pool, course_id).await?;
    let ver = qdb::version_number(pool, "Quizzes::Quiz", quiz.id).await?;
    let subs_asg_ids = qdb::assignment_ids_with_submissions(pool, &aids).await?;
    let can_unpublish = quiz
        .assignment_id
        .is_none_or(|aid| !subs_asg_ids.contains(&aid));

    let quiz_json_val = serialize_quiz_json_parts(
        &req.ctx,
        &shell.base_url,
        viewer,
        now,
        timer_autosubmit_flag,
        pool,
        &course_row,
        &quiz,
        asg_meta,
        &cp,
        &rights,
        &q_ovs,
        &ov_students,
        &student_secs,
        sections.len() as i64,
        ver,
        can_unpublish,
        false,
        in_paced,
        &QuizJsonOpts::default(),
    )
    .await?;

    let mut env = Map::new();
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &shell.host,
            has_user: viewer.is_some(),
            context: RceContext::Course {
                account_id: course_env.account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
                read_as_admin: cp.read_as_admin,
                files_tab_enabled: ctx.tab_enabled(page::nav::TAB_FILES),
            },
            account_chain: Some(&account_chain),
        },
    )
    .await?;
    env.insert(
        "SUBMISSION_DOWNLOAD_DIALOG_TITLE".into(),
        json!("Download All Quiz File Upload Submissions"),
    );
    env.insert(
        "UPLOAD_URL".into(),
        json!(format!(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions/self/files"
        )),
    );
    env.insert("SUBMISSION_VERSIONS_URL".into(), json!(format!(
        "{}/courses/{course_id}/quizzes/{quiz_id}/submission_versions", shell.base_url
    )));
    if !sub.is_preview() {
        env.insert(
            "QUIZ_SUBMISSION_EVENTS_URL".into(),
            json!(format!(
                "{}/api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions/{}/events",
                shell.base_url, sub.id
            )),
        );
    }
    let attachments: Map<String, Value> = qdb::quiz_submission_attachments(pool, sub.id).await?
        .into_iter().map(|(id, name)| (id.to_string(), json!({ "id": id, "display_name": name }))).collect();
    env.insert("SECTION_LIST".into(), section_list_json(&sections, true));
    env.insert("ATTACHMENTS".into(), Value::Object(attachments.clone()));
    env.insert("CONTEXT_ACTION_SOURCE".into(), json!("quizzes"));
    env.insert("COURSE_ID".into(), json!(course_id));
    env.insert("LOCKDOWN_BROWSER".into(), json!(false));
    env.insert(
        "ALLOW_ASSIGN_TO_DIFFERENTIATION_TAGS".into(),
        json!(assign_to_tags),
    );
    env.insert(
        "CAN_MANAGE_DIFFERENTIATION_TAGS".into(),
        json!(can_manage_tags),
    );
    env.insert("QUIZ".into(), quiz_json_val);
    env.insert(
        "QUIZ_DETAILS_URL".into(),
        json!(format!(
            "{}/courses/{course_id}/quizzes/{quiz_id}/managed_quiz_data",
            shell.base_url
        )),
    );
    env.insert(
        "QUIZZES_URL".into(),
        json!(format!("{}/courses/{course_id}/quizzes", shell.base_url)),
    );
    env.insert("MAX_GROUP_CONVERSATION_SIZE".into(), json!(100));
    env.insert("VALID_DATE_RANGE".into(), course_date_range_json(&course_env));
    env.insert("HAS_GRADING_PERIODS".into(), json!(has_gp));
    env.insert(
        "DUE_DATE_REQUIRED_FOR_ACCOUNT".into(),
        json!(due_date_required),
    );
    env.insert(
        "PERMISSIONS".into(),
        json!({ "manage_rubrics": quiz.assignment_id.is_some() && rights.update }),
    );
    if sub.is_preview() {
        env.insert("IS_PREVIEW".into(), json!(true));
    }

    let answered_qids = resolve_answered_question_ids(&stored_params);
    let csrf = super::history_page::csrf_input(&req, &masked_csrf_token(&req));
    let mut session = SessionHash::from_ctx(&req.ctx);
    let persist = req.params.boolean("persist_headless");
    if persist {
        session.set("headless_quiz", SessionVal::Bool(true));
    }
    let no_headers = req.params.get("headless").is_some()
        || matches!(session.get("headless_quiz"), Some(SessionVal::Bool(true)));
    let meta_tags = if req.params.get("persist_headless").is_some() {
        env.insert("MOBILE_UI".into(), json!(true));
        r#"<meta name="viewport" id="vp" content="initial-scale=1.0,user-scalable=yes,width=device-width">"#.into()
    } else {
        String::new()
    };

    let first_cur_idx = current_indices.first().copied().unwrap_or(0);
    let next_q = if quiz.one_question_at_a_time && first_cur_idx + 1 < all_questions.len() {
        Some(&all_questions[first_cur_idx + 1])
    } else {
        None
    };
    let prev_q = if quiz.one_question_at_a_time && first_cur_idx > 0 {
        Some(&all_questions[first_cur_idx - 1])
    } else {
        None
    };

    let preview_q = if preview_param { "?preview=true" } else { "" };
    let user_query = viewer.map(|id| format!("user_id={id}")).unwrap_or_default();
    let submit_action = format!("/courses/{course_id}/quizzes/{quiz_id}/submissions{}{}",
        if viewer.is_some() { "?" } else { "" }, user_query);
    let extra = if viewer.is_some() { format!("&{user_query}") } else { String::new() };
    let next_action = next_q.and_then(|q| q.get("id").and_then(Value::as_i64)).map(|nqid| {
        let next_path = format!("/courses/{course_id}/quizzes/{quiz_id}/take/questions/{nqid}{preview_q}");
        format!(
            "/courses/{course_id}/quizzes/{quiz_id}/submissions/{}/record_answer?next_question_path={}{extra}",
            sub.id,
            url_encode_path(&next_path)
        )
    });
    let prev_action = prev_q.and_then(|q| q.get("id").and_then(Value::as_i64)).map(|pqid| {
        let prev_path = format!("/courses/{course_id}/quizzes/{quiz_id}/take/questions/{pqid}{preview_q}");
        format!(
            "/courses/{course_id}/quizzes/{quiz_id}/submissions/{}/record_answer?next_question_path={}{extra}",
            sub.id,
            url_encode_path(&prev_path)
        )
    });
    let form_action = if quiz.one_question_at_a_time {
        next_action.as_deref().unwrap_or(&submit_action)
    } else {
        &submit_action
    };

    let mut form_classes = Vec::new();
    form_classes.push(if quiz.one_question_at_a_time {
        "one_question_at_a_time"
    } else {
        "all_questions"
    });
    if quiz.cant_go_back {
        form_classes.push("cant_go_back");
    }
    if next_q.is_none() || !quiz.one_question_at_a_time {
        form_classes.push("last_page");
    }

    let content = render_take_content(TakeContentArgs {
        course_id,
        quiz: &quiz,
        description_html: &description_html,
        sub: &sub,
        display_title: &display_title,
        me: viewer,
        now,
        eff_due_at,
        eff_lock_at,
        timer_autosubmit_disabled,
        all_questions: &all_questions,
        current_indices: &current_indices,
        stored_params: &stored_params,
        originals: &originals,
        attachments: &attachments,
        csrf: &csrf,
        form_action,
        form_class: &form_classes.join(" "),
        submit_action: &submit_action,
        next_action: next_action.as_deref(),
        prev_action: prev_action.as_deref(),
        show_prev: prev_q.is_some() && !quiz.cant_go_back,
        show_next: next_q.is_some(),
        current_qid: all_questions
            .get(first_cur_idx)
            .and_then(|q| q.get("id").and_then(Value::as_i64)),
    });

    let right_side = render_take_right_side(
        preview_param,
        course_id,
        &quiz,
        &all_questions,
        first_cur_idx,
        &answered_qids,
        &stored_params,
        eff_due_at,
        now,
    );

    // `quiz.context_module_action(@current_user, :read)` from `show`
    if viewer.is_some() {
        super::module_action::run(
            &req.ctx, &module_tags, course_id, quiz.assignment_id, me,
            super::module_action::Action::Read, None, now,
        )
        .await?;
    }

    let readable = quiz_readable_type(&quiz);
    let page_title = format!("{readable}: {display_title}");

    let mut page = ctx.page_k5_mode(&shell, Page {
        flash_now: if short_time_notice {
            vec![(
                "notice",
                "You started this quiz near when it was due, so you won't have the full amount of time to take the quiz."
                    .to_string(),
            )]
        } else {
            Vec::new()
        },
        title: Some(page_title),
        deferred_js_bundles: vec!["take_quiz"],
        no_headers,
        meta_tags,
        css_bundles: vec!["quizzes", "tinymce"],
        env,
        body_classes: vec!["assessing"],
        crumbs: vec![
            Crumb::link("Quizzes", format!("/courses/{course_id}/quizzes")),
            Crumb::link(display_title, format!("/courses/{course_id}/quizzes/{quiz_id}")),
        ],
        active_tab: Some("quizzes".into()),
        context_in_env: true,
        content,
        right_side: Some(right_side),
        ..Page::default()
    });
    if no_headers {
        page.tabs = None;
    }
    let response = page::render(&req, &shell, page).await?;
    super::math::save(pool, math_changes, qdb::MathTarget::Submission, now).await;
    Ok(if persist {
        super::show_page::commit_session(&req, session, response)
    } else {
        response
    })
}

fn value_is_present(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(m)) => !m.is_empty(),
        Some(_) => true,
    }
}

fn url_encode_path(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                let _ = write!(&mut out, "%{b:02X}");
            }
        }
    }
    out
}

/// Port of `TakeQuizPresenter#resolve_answers`.
fn resolve_answered_question_ids(dataset: &Map<String, Value>) -> HashSet<i64> {
    let mut grouped: HashMap<i64, Vec<&String>> = HashMap::new();
    for k in dataset.keys() {
        if k.ends_with("_marked") || k.ends_with("_read") {
            continue;
        }
        if let Some(pos) = k.find("question_") {
            let rest = &k[pos + "question_".len()..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(qid) = digits.parse::<i64>() {
                grouped.entry(qid).or_default().push(k);
            }
        }
    }
    let mut out = HashSet::new();
    for (qid, keys) in grouped {
        if keys.is_empty() {
            continue;
        }
        let any_blank = keys.iter().any(|k| !value_is_present(dataset.get(*k)));
        let all_zero = keys
            .iter()
            .all(|k| dataset.get(*k).and_then(Value::as_str) == Some("0"));
        if !any_blank && !all_zero {
            out.insert(qid);
        }
    }
    out
}

struct TakeContentArgs<'a> {
    course_id: i64,
    quiz: &'a QuizRow,
    /// `user_content(@quiz.description, location:)`
    description_html: &'a str,
    sub: &'a QuizSubmissionRow,
    display_title: &'a str,
    me: Option<i64>,
    now: NaiveDateTime,
    eff_due_at: Option<WideTime>,
    eff_lock_at: Option<WideTime>,
    timer_autosubmit_disabled: bool,
    all_questions: &'a [Value],
    current_indices: &'a [usize],
    stored_params: &'a Map<String, Value>,
    originals: &'a [Value],
    attachments: &'a Map<String, Value>,
    csrf: &'a str,
    form_action: &'a str,
    form_class: &'a str,
    submit_action: &'a str,
    next_action: Option<&'a str>,
    prev_action: Option<&'a str>,
    show_prev: bool,
    show_next: bool,
    current_qid: Option<i64>,
}

fn preview_banner(published: bool) -> String {
    format!(
        "    <p>\n\
               <div class=\"alert\">\n\
                 <i class=\"icon-warning\" aria-hidden=\"true\"></i>\n\
                   {}\n\
               </div>\n\
             </p>\n",
        if published {
            "This is a preview of the published version of the quiz"
        } else {
            "This is a preview of the draft version of the quiz"
        }
    )
}

fn fmt_iso8601_opt(dt: Option<impl Into<WideTime>>) -> String {
    dt.map(|t| t.into().utc_iso())
        .unwrap_or_default()
}

fn render_take_content(a: TakeContentArgs<'_>) -> String {
    let cid = a.course_id;
    let qid = a.quiz.id;
    let mut out = String::with_capacity(16 * 1024);

    let started_display = a
        .sub
        .started_at
        .map(|t| datetime_string_local(t, a.now))
        .unwrap_or_default();
    let desc = a.description_html;
    let attempt = a.sub.attempt.unwrap_or(1);
    let time_left = a
        .sub
        .end_at
        .map(|e| e.seconds_since(a.now.into()).to_string())
        .unwrap_or_default();
    let tl_str = a
        .quiz
        .time_limit
        .map(|v| v.to_string())
        .unwrap_or_else(|| "&nbsp;".to_string());

    let _ = write!(
        out,
        "<h3 class=\"loading\">Loading...</h3>\n\
         <div class=\"loaded\" style=\"display:none\">\n\
           <header class=\"quiz-header\">\n\
             <h1>{}</h1>\n\
             {banner}Started: {started_display}\n\
             <h2>Quiz Instructions</h2>\n\
             <div id=\"quiz-instructions\" class=\"user_content\">{desc}</div>\n",
        html_escape(a.display_title),
        banner = if a.sub.is_preview() {
            preview_banner(a.quiz.workflow_state == "available")
        } else {
            String::new()
        },
    );
    if a.quiz.time_limit.is_some() {
        out.push_str(
            "    <div class=\"screenreader-only\" role=\"note\">\n\
                   Note: this is a timed quiz. You may check the remaining time you have\n\
                   at any point while taking the quiz by pressing the keyboard combination\n\
                   SHIFT, ALT, and T...\n\
                   Again: SHIFT, ALT, and T...\n\
                 </div>\n",
        );
    }
    let _ = write!(
        out,
        "  </header>\n\
           <form id=\"submit_quiz_form\" class=\"{}\" action=\"{}\" accept-charset=\"UTF-8\" method=\"post\">\n\
           <input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />{}\n\
           <div id=\"questions\" class=\"assessing\">\n\
             <input type=\"hidden\" name=\"attempt\" value=\"{attempt}\"/>\n",
        a.form_class,
        html_escape(a.form_action),
        a.csrf,
    );
    if let Some(tok) = a.sub.validation_token.as_deref().filter(|s| !s.is_empty()) {
        let _ = write!(
            out,
            "    <input type=\"hidden\" name=\"validation_token\" value=\"{}\"/>\n",
            html_escape(tok)
        );
    }
    if a.sub.is_preview() {
        out.push_str("    <input type=\"hidden\" name=\"preview\" value=\"1\"/>\n");
    }
    let _ = write!(
        out,
        "    <div style=\"display: none;\" id=\"quiz_urls\">\n\
               <a href=\"/courses/{cid}/quizzes/{qid}/submissions/backup?user_id={}{}\" class=\"backup_quiz_submission_url\">&nbsp;</a>\n\
               <span class=\"started_at\">{}</span>\n\
               <span class=\"now\">{}</span>\n\
               <span class=\"end_at\">{}</span>\n\
               <span class=\"end_at_without_time_limit\">{}</span>\n\
               <span class=\"due_at\">{}</span>\n\
               <span class=\"time_limit\">{tl_str}</span>\n\
               <span class=\"timer_autosubmit_disabled\">{}</span>\n\
               <span class=\"time_left\">{time_left}</span>\n\
             </div>\n",
        a.me.map(|id| id.to_string()).unwrap_or_default(),
        if a.sub.is_preview() { "&amp;preview=1" } else { "" },
        fmt_iso8601_opt(a.sub.started_at),
        fmt_iso8601_opt(Some(a.now)),
        fmt_iso8601_opt(a.sub.end_at),
        fmt_iso8601_opt(a.eff_lock_at),
        fmt_iso8601_opt(a.eff_due_at),
        a.timer_autosubmit_disabled,
    );

    let can_go_back = !a.quiz.cant_go_back;
    for (&idx, original) in a.current_indices.iter().zip(a.originals) {
        render_assessing_question(
            &mut out,
            cid,
            qid,
            &a.all_questions[idx],
            original,
            a.attachments,
            a.stored_params,
            can_go_back,
        );
    }

    out.push_str("    <div class=\"button-container clearfix\">\n");
    if a.quiz.one_question_at_a_time {
        if a.show_prev {
            if let Some(pa) = a.prev_action {
                let _ = write!(
                    out,
                    "      <button type=\"submit\" class=\"Button submit_button previous-question\" data-action=\"{}\" aria-label=\"Previous Question\" disabled>\n\
                             <i class=\"icon-mini-arrow-left\"></i>\n\
                             Previous\n\
                           </button>\n",
                    html_escape(pa)
                );
            }
        }
        if a.show_next {
            if let Some(cur_id) = a.current_qid {
                let _ = write!(
                    out,
                    "      <input type=\"hidden\" name=\"last_question_id\" id=\"last_question_id\" value=\"{cur_id}\" autocomplete=\"off\" />\n"
                );
            }
            if let Some(na) = a.next_action {
                let _ = write!(
                    out,
                    "      <button type=\"submit\" class=\"Button submit_button  next-question\" data-action=\"{}\" aria-label=\"Next Question\" disabled>\n\
                             Next\n\
                             <i class=\"icon-mini-arrow-right\"></i>\n\
                           </button>\n",
                    html_escape(na)
                );
            }
        }
    }
    let _ = write!(
        out,
        "    </div>\n\
           </div>\n\
           <div style=\"font-size: 1.2em; display: none;\" id=\"times_up_dialog\">\n\
             Time&#39;s Up!  Submitting results in:\n\
             <div style=\"text-align: center; font-size: 1.2em; margin: 10px;\" class=\"countdown_seconds\"></div>\n\
             <div class=\"button-container\">\n\
               <button type=\"submit\" class=\"submit_quiz_button btn quiz_submit\">Ok, fine</button>\n\
             </div>\n\
           </div>\n\
           <div class=form-actions>\n\
             <span id=\"last_saved_indicator\">Not saved</span>\n\
             <button type=\"submit\" class=\"btn submit_button quiz_submit btn-secondary\" id=\"submit_quiz_button\" data-action=\"{}\">Submit Quiz</button>\n\
           </div>\n\
           </form>\n\
           <form id=\"deauthorized_dialog\" class=\"hide\" title=\"Login Required\" action=\"/courses/{cid}/quizzes/{qid}\" method=\"get\">\n\
             <div class=\"text-center\"><strong>You have been logged out of canvas.</strong><br /> To continue please log in</div>\n\
           </form>\n\
         </div>\n",
        html_escape(a.submit_action),
    );
    out
}

fn stored_str(stored: &Map<String, Value>, key: &str) -> String {
    match stored.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// QuizzesHelper#fill_in_multiple_blanks_question operates on the serialized
/// user_content fragment. Graded answers are keyed by blank, temporary ones
/// by the entire input name. Only the first placeholder per stored key changes.
pub(super) fn fill_in_blanks_text(
    html: &str,
    q: &Value,
    stored: &Map<String, Value>,
    graded: bool,
) -> String {
    use std::sync::LazyLock;
    use regex::{Captures, Regex};
    static FIELD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?s)<input.*?name=\\?['"](question_.*?)\\?['"].*?>"#).unwrap()
    });
    static PLACEHOLDER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\{\{(question_[^}]+)\}\}").unwrap());
    let mut blanks = HashMap::new();
    if graded {
        for a in q.get("answers").and_then(Value::as_array).into_iter().flatten() {
            if let Some(name) = a.get("blank_id").and_then(Value::as_str) {
                let answer = stored_str(stored, &format!("answer_for_{name}"));
                blanks.insert(super::grader::variable_id(name), html_escape(&answer));
            }
        }
    }
    let labelled = FIELD.replace_all(html, |caps: &Captures<'_>| {
        let tag = caps[0].trim_end_matches('>').trim_end_matches('/');
        let label = "aria-label='Fill in the blank, read surrounding text' />";
        if blanks.is_empty() {
            return format!("{tag}{label}");
        }
        let id = caps[1].rsplit('_').next().unwrap_or_default().replace('\\', "");
        let value = blanks.get(&id).map(String::as_str).unwrap_or_default();
        let tag = PLACEHOLDER.replace(tag, regex::NoExpand(value));
        format!("{tag}readonly=\"readonly\" {label}")
    });
    if !blanks.is_empty() {
        return labelled.into_owned();
    }
    let prefix = format!("question_{}", q.get("id").and_then(Value::as_i64).unwrap_or_default());
    let mut used = HashSet::new();
    PLACEHOLDER.replace_all(&labelled, |caps: &Captures<'_>| {
        if caps[1].starts_with(&prefix) && used.insert(caps[1].to_string()) {
            html_escape(&stored_str(stored, &caps[1]))
        } else {
            String::new()
        }
    }).into_owned()
}

pub(super) fn missing_word_text(q: &Value, text: &str, after: &str, selected_id: &str) -> String {
    let qid = q.get("id").and_then(Value::as_i64).unwrap_or_default();
    let mut html = format!(
        r#"<span class="text_before_answers">{text}</span>
        <select class="answer_select question_input" name="question_{qid}">
        <option value="">[ Choose ]</option>"#
    );
    for ans in q.get("answers").and_then(Value::as_array).into_iter().flatten() {
        let id = ans.as_object().map(|a| stored_str(a, "id")).unwrap_or_default();
        let selected = if id == selected_id { "selected" } else { "" };
        let label = ans.get("text").and_then(Value::as_str).unwrap_or_default();
        let _ = write!(html, r#"<option value="{}" {selected}>{}</option>"#, html_escape(&id), html_escape(label));
    }
    let _ = write!(html, r#"</select><span class="text_after_answers">{after}</span>"#);
    html
}

#[allow(clippy::too_many_arguments)]
fn render_assessing_question(
    out: &mut String,
    cid: i64,
    quiz_id: i64,
    q: &Value,
    original: &Value,
    attachments: &Map<String, Value>,
    stored: &Map<String, Value>,
    can_go_back: bool,
) {
    let qid = q.get("id").and_then(Value::as_i64).unwrap_or(0);
    let qtype = q.get("question_type").and_then(Value::as_str).unwrap_or("");
    let qname = q.get("question_name").and_then(Value::as_str).unwrap_or("");
    let qtext = q.get("question_text").and_then(Value::as_str).unwrap_or("");
    let pts = q.get("points_possible").and_then(Value::as_f64).unwrap_or(0.0);
    let pts_str = render_score(Some(pts));
    let marked = value_is_present(stored.get(&format!("question_{qid}_marked")));
    let marked_cls = if marked { "marked" } else { "" };

    let (entry_type, display_answers) = match qtype {
        "multiple_choice_question" | "true_false_question" => ("radio", "multiple"),
        "multiple_answers_question" => ("checkbox", "multiple"),
        "matching_question" => ("matching", "multiple"),
        "short_answer_question" => ("text_box", "single"),
        "numerical_question" | "calculated_question" => ("numerical_text_box", "single"),
        "essay_question" => ("textarea", "single"),
        "file_upload_question" => ("file_upload", "single"),
        "text_only_question" => ("none", "none"),
        _ => ("", "none"),
    };
    let none_hide = if entry_type == "none" {
        " style=\"display: none;\""
    } else {
        ""
    };

    let after = q.get("text_after_answers").and_then(Value::as_str).unwrap_or_default();
    let regrade = q.as_object().map(|m| stored_str(m, "regrade_option")).unwrap_or_default();
    let assessment = q.get("assessment_question_id").and_then(Value::as_i64)
        .map(|id| id.to_string()).unwrap_or_else(|| "&nbsp;".into());
    let key = format!("question_{qid}");
    let attachment = stored.get(&key).and_then(Value::as_array).and_then(|ids| ids.first())
        .and_then(|id| id.as_i64().or_else(|| id.as_str()?.parse().ok()))
        .filter(|id| attachments.contains_key(&id.to_string()));
    let unanswered = if matches!(qtype, "file_upload_question" | "essay_question") { "unanswered" } else { "" };
    let text = match qtype {
        "fill_in_multiple_blanks_question" => fill_in_blanks_text(qtext, q, stored, false),
        "multiple_dropdowns_question" => canvas_a11y::user_content::quiz_dropdowns(
            qtext, true, |name| stored_str(stored, name),
        ),
        "missing_word_question" => missing_word_text(q, qtext, after, &stored_str(stored, &key)),
        _ => qtext.to_string(),
    };

    let _ = write!(
        out,
        r#"<div role="region" aria-label="Question" class="quiz_sortable question_holder " id="" style="" data-group-id="">
           <div style="display: block; height: 1px; overflow: hidden;">&nbsp;</div>
           <a name="question_{qid}"></a>
           <div class="display_question question {qtype} {marked_cls}   {unanswered} " id="question_{qid}">"#
    );
    super::edit_page::render_move_handle(out);
    if can_go_back {
        let _ = write!(
            out,
            r##"<a href="#" class="flag_question" role="checkbox" aria-checked="{marked}">
                   <span class="screenreader-only">Flag question: {}</span>
                 </a>"##,
            html_escape(qname)
        );
    }
    let style = if entry_type == "none" { "display: none;" } else { "" };
    let _ = write!(
        out,
        r##"<div class="header" {none_hide}>
               <span class="name question_name" role="heading" aria-level="2">{}</span>
               <span class="question_points_holder" style="{style}">
                 <span class="points question_points">{pts_str}</span> pts
               </span>
             </div>
             <div class="links" style="display: none;">
               <a href="#" class="edit_question_link no-hover" title="Edit this Question"><i class="icon-edit standalone-icon"><span class="screenreader-only">Edit this Question</span></i></a>
               <a href="#" class="delete_question_link no-hover" title="Delete this Question"><i class="icon-end standalone-icon"><span class="screenreader-only">Delete this Question</span></i></a>
             </div>
             <div style="display: none;">
               <span class="regrade_option">{}</span>
               <span class="regrade_disabled">{}</span>
               <span class="question_type">{qtype}</span>
               <span class="answer_selection_type"></span>
               <a href="/courses/{cid}/quizzes/{quiz_id}/questions/{qid}" class="update_question_url">&nbsp;</a>
               <span class="assessment_question_id">{assessment}</span>
             </div>
             <div class="text">
               <div class="original_question_text" style="display: none;">
                 <textarea disabled style="display: none;" name="text_after_answers" class="textarea_text_after_answers">{}</textarea>
                 <textarea disabled style="display: none;" name="question_text" class="textarea_question_text">{}</textarea>
               </div>
               <div id="question_{qid}_question_text" class="question_text user_content">{text}</div>
               <div class="answers">"##,
        html_escape(qname), html_escape(&regrade), u8::from(regrade == "disabled"),
        html_escape(original.get("text_after_answers").and_then(Value::as_str).unwrap_or_default()),
        html_escape(original.get("question_text").and_then(Value::as_str).unwrap_or_default()),
    );
    if display_answers == "multiple" {
        out.push_str(
            "        <fieldset>\n\
                       <legend class=\"screenreader-only\">Group of answer choices</legend>\n",
        );
        let answers = q
            .get("answers")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let matches = q
            .get("matches")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(answers);
        for ans in answers {
            let aid = ans
                .get("id")
                .and_then(|v| v.as_i64().map(|n| n.to_string()).or_else(|| v.as_str().map(str::to_string)))
                .unwrap_or_default();
            out.push_str("        <div class=\"answer\">\n");
            if entry_type == "radio" || entry_type == "checkbox" {
                let ans_html = ans.get("html").and_then(Value::as_str).filter(|s| !s.trim().is_empty());
                let ans_text = ans.get("text").and_then(Value::as_str).unwrap_or("");
                let label_id = format!("question_{qid}_answer_{aid}_label");
                out.push_str("          <label class=\"answer_row user_content\">\n            <span class=\"answer_input\">\n");
                if entry_type == "checkbox" {
                    let key = format!("question_{qid}_answer_{aid}");
                    let chk = if stored_str(stored, &key) == "1" {
                        " checked"
                    } else {
                        ""
                    };
                    let _ = write!(
                        out,
                        "              <input type=\"hidden\" name=\"{key}\" value=\"0\"/>\n\
                                       <input type=\"checkbox\"{chk} class=\"question_input\" name=\"{key}\" value=\"1\" id=\"{key}\" aria-labelledby=\"{label_id}\" />\n"
                    );
                } else {
                    let key = format!("question_{qid}");
                    let chk = if stored_str(stored, &key) == aid {
                        " checked"
                    } else {
                        ""
                    };
                    let _ = write!(
                        out,
                        "              <input type=\"radio\"{chk} class=\"question_input\" name=\"{key}\" value=\"{aid}\" id=\"question_{qid}_answer_{aid}\" aria-labelledby=\"{label_id}\" />\n"
                    );
                }
                let _ = write!(
                    out,
                    "            </span>\n\
                                 <div class=\"answer_label\" id=\"{label_id}\">{}</div>\n\
                               </label>\n",
                    match ans_html {
                        Some(h) => h.to_string(),
                        None => html_escape(ans_text),
                    }
                );
            } else if entry_type == "matching" {
                let left_html = ans
                    .get("left_html")
                    .or_else(|| ans.get("html"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                let left_text = ans
                    .get("left")
                    .or_else(|| ans.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let key = format!("question_{qid}_answer_{aid}");
                let cur_val = stored_str(stored, &key);
                let _ = write!(
                    out,
                    "          <div class=\"pull-left\" style=\"width: 40%; margin-top: 10px;\">\n\
                                 <label for=\"{key}\">{}</label><br/><div style=\"margin-left: 20px;\"></div>\n\
                               </div>\n\
                               <div class=\"pull-left\" style=\"width: 40%; margin-top: 10px;\">\n\
                                 <select name=\"{key}\" id=\"{key}\" class=\"question_input mathjax_ignore\" style=\"max-width: 90%;\">\n\
                                   <option value=\"\"{}>[ Choose ]</option>\n",
                    match left_html {
                        Some(h) => h.to_string(),
                        None => html_escape(left_text),
                    },
                    if cur_val.is_empty() { " selected" } else { "" }
                );
                let mut seen_texts = HashSet::new();
                for m in matches {
                    let mid = m
                        .get("match_id")
                        .and_then(|v| v.as_i64().map(|n| n.to_string()).or_else(|| v.as_str().map(str::to_string)))
                        .unwrap_or_default();
                    let mtext = m
                        .get("right")
                        .or_else(|| m.get("text"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if !seen_texts.insert(mtext.to_string()) {
                        continue;
                    }
                    let sel = if !cur_val.is_empty() && cur_val == mid {
                        " selected"
                    } else {
                        ""
                    };
                    let _ = write!(
                        out,
                        "            <option value=\"{mid}\"{sel}>{}</option>\n",
                        html_escape(mtext)
                    );
                }
                out.push_str(
                    "          </select>\n\
                               </div>\n\
                               <div class=\"clear\"></div>\n",
                );
            }
            out.push_str("        </div>\n");
        }
        out.push_str("        </fieldset>\n");
    } else if display_answers == "single" {
        let val = stored_str(stored, &format!("question_{qid}"));
        let holder_cls = match entry_type {
            "text_box" => "text-box-question-holder",
            "numerical_text_box" => "numerical-question-holder",
            "textarea" => "textarea-question-holder",
            "file_upload" => "file-upload-question-holder",
            _ => "",
        };
        let _ = write!(out, "        <div class=\"form-control {holder_cls}\">\n");
        match entry_type {
            "text_box" => {
                let _ = write!(
                    out,
                    "          <input type=\"text\" name=\"question_{qid}\" value=\"{}\" class=\"question_input\" autocomplete='off' aria-label=\"Fill in the blank answer\" />\n",
                    html_escape(&val)
                );
            }
            "numerical_text_box" => {
                let has_prec = q
                    .get("answers")
                    .and_then(Value::as_array)
                    .is_some_and(|arr| {
                        arr.iter().any(|a| {
                            a.get("numerical_answer_type").and_then(Value::as_str)
                                == Some("precision_answer")
                        })
                    });
                let num_cls = if has_prec {
                    "precision_question_input"
                } else {
                    "numerical_question_input"
                };
                let _ = write!(
                    out,
                    "          <input type=\"text\" name=\"question_{qid}\" value=\"{}\" class=\"form-control__input question_input {num_cls}\" autocomplete='off' aria-label=\"Numerical answer\" />\n\
                               <div class=\"form-control__message input-message__container hidden\">\n\
                                 <i class=\"input-message__icon icon-warning icon-Solid\" aria-hidden=\"true\"></i>\n\
                                 <span id=\"numerical_input_message\" class=\"input-message__text\"></span>\n\
                               </div>\n",
                    html_escape(&val)
                );
            }
            "file_upload" => {
                let _ = write!(
                    out,
                    r#"<div class="control-group">
                         <div class=controls>
                           <label class="control-label upload-label" for=file>Upload</label>
                           <div class="content-box border border-trbl file-upload-box"></div>
                         </div>
                       </div>
                       <input type="file" name="" value="" class="question_input file-upload hidden" />
                       <input type="hidden" class="attachment-id question_input" name="question_{qid}[]" value="{}"/>
                       <input type="hidden" id="fileupload_in_progress" value="false"/>"#,
                    attachment.map(|id| id.to_string()).unwrap_or_default()
                );
            }
            "textarea" => {
                let _ = write!(
                    out,
                    "          <textarea name=\"question_{qid}\" class=\"question_input\" autocomplete='off'>{}</textarea>\n",
                    html_escape(&val)
                );
            }
            _ => {}
        }
        out.push_str("        </div>\n");
    }

    out.push_str("      </div>\n      <div class=\"after_answers\"></div>\n    </div>\n    <div class=\"clear\"></div>\n  </div>\n</div>\n");
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn render_take_right_side(
    keep_editing: bool,
    course_id: i64,
    quiz: &QuizRow,
    all_questions: &[Value],
    current_idx: usize,
    answered_qids: &HashSet<i64>,
    stored: &Map<String, Value>,
    eff_due_at: Option<WideTime>,
    now: NaiveDateTime,
) -> String {
    let mut out = String::with_capacity(4096);
    let ro_cls = if quiz.cant_go_back { "read_only" } else { "" };
    let _ = write!(
        out,
        "<div>\n{}\
         <h3 style=\"margin: 0px;\">Questions</h3>\n\
         <ul id=\"question_list\" style=\"max-height: 200px; overflow: auto;\" class=\"{ro_cls}\">\n",
        if keep_editing {
            let t = if quiz.is_survey() { "Keep Editing This Survey" } else { "Keep Editing This Quiz" };
            format!(
                "    <a id=\"preview_mode_link\" href=\"/courses/{course_id}/quizzes/{}/edit\" class=\"btn button-sidebar-wide\"><i class=\"icon-edit\"><span class=\"screenreader-only\">{t}</span></i> {t}</a><br/>\n",
                quiz.id
            )
        } else {
            String::new()
        }
    );

    for (idx, q) in all_questions.iter().enumerate() {
        let qid = q.get("id").and_then(Value::as_i64).unwrap_or(0);
        let qname = q.get("question_name").and_then(Value::as_str).unwrap_or("");
        let is_text_only = q.get("question_type").and_then(Value::as_str) == Some("text_only_question");
        let answered = answered_qids.contains(&qid);
        let marked = value_is_present(stored.get(&format!("question_{qid}_marked")));
        let seen = idx <= current_idx;
        let is_cur = quiz.one_question_at_a_time && idx == current_idx;

        let mut cls = vec!["list_question"];
        if answered {
            cls.push("answered");
        }
        if marked {
            cls.push("marked");
        }
        if seen {
            cls.push("seen");
        }
        if is_cur {
            cls.push("current_question");
        }
        if is_text_only {
            cls.push("text_only");
        }
        let icon = if answered { "icon-check" } else { "icon-question" };
        let ans_txt = if answered {
            "Answered"
        } else {
            "Haven&#39;t Answered Yet"
        };
        let marked_txt = if marked {
            "You marked this question to come back to later"
        } else {
            ""
        };
        let _ = write!(
            out,
            "  <li id=\"list_question_{qid}\" class=\"{}\">\n",
            cls.join(" ")
        );
        if quiz.one_question_at_a_time {
            if quiz.cant_go_back {
                let _ = write!(
                    out,
                    "    <span><i class=\"placeholder {icon}\"><span class=\"screenreader-only icon-text\">{ans_txt}</span></i>{}<span class=\"screenreader-only marked-status\">{marked_txt}</span></span>\n",
                    html_escape(qname)
                );
            } else {
                let _ = write!(
                    out,
                    "    <a class=\"no-warning\" href=\"/courses/{course_id}/quizzes/{}/take/questions/{qid}{}\"><i class=\"placeholder {icon}\"><span class=\"screenreader-only icon-text\">{ans_txt}</span></i>{}<span class=\"screenreader-only marked-status\">{marked_txt}</span></a>\n",
                    quiz.id,
                    if keep_editing { "?preview=true" } else { "" },
                    html_escape(qname)
                );
            }
        } else {
            let _ = write!(
                out,
                "    <a class=\"jump_to_question_link\" href=\"#question_{qid}\"><i class=\"placeholder {icon}\"><span class=\"screenreader-only icon-text\">{ans_txt}</span></i>{}<span class=\"screenreader-only marked-status\">{marked_txt}</span></a>\n",
                html_escape(qname)
            );
        }
        out.push_str("  </li>\n");
    }

    let time_hdr = if quiz.time_limit.is_some() {
        "Time Running:"
    } else {
        "Time Elapsed:"
    };
    let _ = write!(
        out,
        "</ul>\n\
         <div id=\"quiz-time-elapsed\">\n\
           <div style=\"display: flex; align-items: center;\">\n\
             <span class=\"time_header\">{time_hdr}</span>\n\
             <span style=\"padding-left: 10px;\">\n\
               <a style=\"font-size: 0.8em; padding: 3px 6px\" href=\"#\" role=\"button\" class=\"btn hide_time_link\">Hide Time</a>\n\
             </span>\n\
           </div>\n"
    );
    if let Some(due) = eff_due_at {
        let _ = write!(
            out,
            "  <div style=\"font-size: 0.8em;\">Attempt due: {}</div>\n",
            super::show_page::format_quiz_date(due, now, datetime_string_local)
        );
    }
    out.push_str("  <div class=\"clear\"></div>\n  <div class=\"time_running\"></div>\n</div>\n</div>\n");
    out
}

/// `start_quiz!` with `params[:preview]` and `can_preview?`: regenerate the
/// session's preview submission from the live questions and redirect to it.
/// `quiz.generate_submission(temporary_user_code, preview: true)` for the
/// session's code (generating and storing one if needed): the preview
/// submission's id and, when the session changed, its cookie.
pub(super) async fn generate_preview_submission(
    call: &Call,
    headers: &axum::http::HeaderMap,
    course: &canvas_db::serializer_rows::Course,
    quiz: &QuizRow,
    me: i64,
) -> Result<(i64, Option<axum::http::HeaderValue>), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let key = &call.ctx.app.cookie_key;
    let now = call.ctx.clock.now_naive();
    let ts = call.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, ts);
    let (code, generated) = super::common::ensure_temporary_user_code(&mut sess);

    let qs_id = start_preview_attempt(call, course, quiz, me, &code).await?;
    let _ = qdb::log_asset_user_access_level(
        pool,
        me,
        "Course",
        course.id,
        course.root_account_id,
        &format!("quizzes:quiz_{}", quiz.id),
        "quizzes",
        "quizzes",
        quiz.title.as_deref(),
        true,
        now,
    )
    .await;
    let cookie = generated.then(|| sess.to_set_cookie(key, ts));
    Ok((qs_id, cookie))
}

async fn start_preview(
    call: &Call,
    headers: &axum::http::HeaderMap,
    course: &canvas_db::serializer_rows::Course,
    quiz: &QuizRow,
    preview: &str,
    me: i64,
) -> Outcome {
    let (_, cookie) = generate_preview_submission(call, headers, course, quiz, me).await?;
    let take_url = format!(
        "{}/courses/{}/quizzes/{}/take?preview={}",
        call.origin,
        course.id,
        quiz.id,
        url_encode_path(preview)
    );
    let mut resp = redirect::found(&take_url).into_response();
    if let Some(c) = cookie {
        resp.headers_mut().append(header::SET_COOKIE, c);
    }
    Ok(resp)
}

pub(super) async fn start_preview_attempt(
    call: &Call,
    course: &canvas_db::serializer_rows::Course,
    quiz: &QuizRow,
    me: i64,
    code: &str,
) -> Result<i64, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let (quiz_data, _, _) = super::classic_writes::build_quiz_data_for_publish(pool, quiz, now).await?;
    let mut live = quiz.clone();
    live.quiz_data = Some(quiz_data);
    let draw = build_submission_questions(call, &live).await?;
    let ver = qdb::version_number(pool, "Quizzes::Quiz", quiz.id).await?;
    let in_paced = qdb::course_enable_paces(pool, course.id).await?;
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = qdb::user_student_section_ids(pool, course.id, me).await?;
    let (_, _, eff_lock_at) = effective_dates_for_user(quiz, &q_ovs, &ov_students, &student_secs, me);
    let existing = qdb::find_preview_quiz_submission(pool, quiz.id, code).await?;
    let end_at = compute_submission_end_at(quiz, 0, false, eff_lock_at, in_paced, now);
    let sub_questions = draw.materialize(call, &live).await?;
    let quiz_data_yaml = submission_quiz_data_yaml(&sub_questions, None, Some(now));
    let qs_id = qdb::start_preview_quiz_submission(
        pool,
        existing.as_ref(),
        quiz.id,
        code,
        quiz.points_possible,
        quiz.root_account_id.or(Some(course.root_account_id)),
        ver as i32,
        &quiz_data_yaml,
        &random_hex_token(),
        end_at,
        now,
    )
    .await?;
    Ok(qs_id)
}

#[test]
fn submission_deadline_preserves_the_earliest_lock() {
    let now = NaiveDateTime::default();
    for raw in ["294275-12-31 23:59:59.123456", "0002-01-01 00:00:00 BC", "1582-10-04 00:00:00"] {
        let lock = WideTime::from_pg_text(raw).unwrap();
        let deadline = |limit, manual, paced| submission_deadline(limit, 5, manual, Some(lock), paced, now);
        assert_eq!(deadline(None, false, false), Some(lock));
        let timer = WideTime::from(now + TimeDelta::minutes(15));
        assert_eq!(deadline(Some(10), false, false), Some(timer.min(lock)));
        assert_eq!(deadline(Some(10), true, false), Some(timer));
        assert_eq!(deadline(None, false, true), None);
    }
}
