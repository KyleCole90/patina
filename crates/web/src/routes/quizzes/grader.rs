//! Classic Quiz Grader (`Quizzes::SubmissionGrader` & `Quizzes::QuizQuestion::*`).
//!
//! Shared module ported directly from:
//! - `app/models/quizzes/submission_grader.rb`
//! - `app/models/quizzes/quiz_question/{base,user_answer,file_upload_answer}.rb`
//! - `app/models/quizzes/quiz_question/{multiple_choice,multiple_answers,short_answer,
//!   fill_in_multiple_blanks,multiple_dropdowns,matching,numerical,calculated,essay,
//!   file_upload,text_only,unknown}_question.rb`
//!
//! Verified differentially against Rails' `Quizzes::SubmissionGrader.score_question`
//! via `rust/scripts/quizzes/grader_diff.sh` across every question type.

#![allow(dead_code)]

use std::cmp::Ordering;

use serde_json::{Map, Number, Value};

use crate::file_store::md5_hex;

/// Result of grading a single question (`Quizzes::SubmissionGrader.score_question`).
#[derive(Clone, Debug, PartialEq)]
pub struct GradedAnswer {
    pub question_id: i64,
    pub correct: Correctness,
    pub points: GradedPoints,
    pub answer_id: Option<Value>,
    pub details: Map<String, Value>,
}

/// Ruby `UserAnswer#correctness` return value (`true | false | "partial" | "no_score" | "undefined"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Correctness {
    True,
    False,
    Partial,
    NoScore,
    Undefined,
}

impl Correctness {
    pub fn to_json(&self) -> Value {
        match self {
            Correctness::True => Value::Bool(true),
            Correctness::False => Value::Bool(false),
            Correctness::Partial => Value::String("partial".into()),
            Correctness::NoScore => Value::String("no_score".into()),
            Correctness::Undefined => Value::String("undefined".into()),
        }
    }

    /// Ruby truthiness of `user_answer[:correct]` in `SubmissionGrader#grade_submission`:
    /// `tally += (user_answer[:points] || 0).to_d if user_answer[:correct]`
    /// Note: in Ruby, `true`, `"partial"`, `"no_score"`, and `"undefined"` are all truthy;
    /// only `false` (and `nil`) are falsy.
    pub fn is_ruby_truthy(&self) -> bool {
        !matches!(self, Correctness::False)
    }
}

/// Ruby `UserAnswer#score` returns integer `0` when `total_parts == 0` (text_only),
/// and a `Float` otherwise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GradedPoints {
    ZeroInt,
    Float(f64),
}

impl GradedPoints {
    pub fn as_f64(self) -> f64 {
        match self {
            GradedPoints::ZeroInt => 0.0,
            GradedPoints::Float(v) => v,
        }
    }

    pub fn to_json(self) -> Value {
        match self {
            GradedPoints::ZeroInt => Value::Number(0.into()),
            GradedPoints::Float(v) => Number::from_f64(v)
                .map(Value::Number)
                .unwrap_or(Value::Null),
        }
    }
}

impl GradedAnswer {
    /// Convert to the exact Hash shape returned by `Quizzes::SubmissionGrader.score_question`.
    pub fn to_json_map(&self) -> Map<String, Value> {
        let mut out = Map::new();
        out.insert("correct".into(), self.correct.to_json());
        out.insert("points".into(), self.points.to_json());
        out.insert("question_id".into(), Value::Number(self.question_id.into()));
        if let Some(aid) = &self.answer_id {
            if !aid.is_null() && *aid != Value::Bool(false) {
                out.insert("answer_id".into(), aid.clone());
            }
        }
        for (k, v) in &self.details {
            out.insert(k.clone(), v.clone());
        }
        out
    }

    /// Convert to `canvas_core::yaml::Value` with symbol keys matching Rails' serialized
    /// `QuizSubmission#submission_data` array elements.
    pub fn to_yaml(&self) -> canvas_core::yaml::Value {
        use canvas_core::yaml::Value as Y;
        let mut entries = Vec::new();
        entries.push((
            Y::Symbol("correct".into()),
            match self.correct {
                Correctness::True => Y::Bool(true),
                Correctness::False => Y::Bool(false),
                Correctness::Partial => Y::Str("partial".into()),
                Correctness::NoScore => Y::Str("no_score".into()),
                Correctness::Undefined => Y::Str("undefined".into()),
            },
        ));
        entries.push((
            Y::Symbol("points".into()),
            match self.points {
                GradedPoints::ZeroInt => Y::Int(0),
                GradedPoints::Float(f) => Y::Float(f),
            },
        ));
        entries.push((Y::Symbol("question_id".into()), Y::Int(self.question_id)));
        if let Some(aid) = &self.answer_id {
            if !aid.is_null() && *aid != Value::Bool(false) {
                entries.push((Y::Symbol("answer_id".into()), json_to_yaml(aid)));
            }
        }
        for (k, v) in &self.details {
            entries.push((Y::Symbol(k.clone()), json_to_yaml(v)));
        }
        Y::Hash(entries)
    }
}

/// Errors when a question contains constructs that require Rails (e.g. non-trivial
/// HTML sanitization in an essay answer).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GradeError {
    NeedsHtmlSanitize,
}

/// `AssessmentQuestion.variable_id(variable)`
pub fn variable_id(variable: &str) -> String {
    let input = format!("dropdown,{variable},instructure-key");
    md5_hex(input.as_bytes())
}

/// Grade a full list of questions, matching `Quizzes::SubmissionGrader#grade_submission`
/// scoring loop and state determination.
pub struct SubmissionGrade {
    pub answers: Vec<GradedAnswer>,
    pub score: f64,
    pub workflow_state: &'static str,
}

pub fn grade_questions(
    questions: &[Value],
    submission_data: &Map<String, Value>,
    is_survey: bool,
    is_graded_survey: bool,
    quiz_points_possible: Option<f64>,
) -> Result<SubmissionGrade, GradeError> {
    let mut answers = Vec::with_capacity(questions.len());
    let mut tally = Decimal::zero();
    let mut pending_review = false;

    for q in questions {
        let graded = score_question(q, submission_data)?;
        if graded.correct.is_ruby_truthy() {
            let pts = Decimal::from_f64_ruby(graded.points.as_f64());
            tally = tally.add(&pts);
        }
        if graded.correct == Correctness::Undefined && !is_survey {
            pending_review = true;
        }
        answers.push(graded);
    }

    let score = if is_graded_survey {
        quiz_points_possible.unwrap_or(0.0)
    } else {
        tally.to_f64()
    };
    let workflow_state = if pending_review {
        "pending_review"
    } else {
        "complete"
    };

    Ok(SubmissionGrade {
        answers,
        score,
        workflow_state,
    })
}

/// Port of `Quizzes::SubmissionGrader.score_question(question, params)`.
///
/// `question` is a JSON object representing `question_data` (with string keys),
/// and `params` is the `submission_data` hash (with string keys).
pub fn score_question(
    question: &Value,
    params: &Map<String, Value>,
) -> Result<GradedAnswer, GradeError> {
    let qmap = question.as_object();
    let qid = qmap
        .and_then(|m| m.get("id"))
        .map(ruby_to_i64)
        .unwrap_or(0);
    let points_possible = qmap
        .and_then(|m| m.get("points_possible"))
        .map(ruby_to_f64)
        .unwrap_or(0.0);
    let incorrect_dock = qmap
        .and_then(|m| m.get("incorrect_dock"))
        .and_then(|v| if v.is_null() { None } else { Some(ruby_to_f64(v)) });
    let allows_partial_credit = match qmap.and_then(|m| m.get("allow_partial_credit")) {
        None => true,
        Some(v) => ruby_truthy(v),
    };
    let qtype = qmap
        .and_then(|m| m.get("question_type"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let answers: &[Value] = qmap
        .and_then(|m| m.get("answers"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let undefined_if_blank = params
        .get("undefined_if_blank")
        .is_some_and(ruby_truthy);

    let answer_key = format!("question_{qid}");
    let answer_text_val = params.get(&answer_key).filter(|v| !v.is_null());

    // Build default answer_details
    let mut details = Map::new();
    let is_file_upload = qtype == "file_upload_question";
    if is_file_upload {
        let att_ids = file_upload_attachment_ids(answer_text_val);
        details.insert("attachment_ids".into(), att_ids);
    } else {
        let text_val = match answer_text_val {
            Some(v) if ruby_truthy(v) => v.clone(),
            _ => Value::String(String::new()),
        };
        details.insert("text".into(), text_val);
    }

    let mut answer_id: Option<Value> = None;
    let total_parts: usize;
    let correct_parts_opt: Option<i64>;
    let mut incorrect_parts: i64 = 0;
    let mut requires_manual_scoring = false;

    match qtype {
        "multiple_choice_question" | "true_false_question" | "missing_word_question" => {
            total_parts = 1;
            correct_parts_opt = match answer_text_val {
                None => None,
                Some(v) => {
                    let chosen_id = ruby_to_i64(v);
                    match answers.iter().find(|a| {
                        a.get("id").is_some_and(|id| !id.is_null() && ruby_to_i64(id) == chosen_id)
                    }) {
                        None => Some(0),
                        Some(ans) => {
                            let id_val = ans
                                .get("id")
                                .filter(|v| ruby_truthy(v))
                                .or_else(|| ans.get("answer_id").filter(|v| ruby_truthy(v)))
                                .cloned();
                            answer_id = id_val;
                            if is_weight_100(ans) { Some(1) } else { Some(0) }
                        }
                    }
                }
            };
        }
        "multiple_answers_question" => {
            let count_100 = answers.iter().filter(|a| is_weight_100(a)).count();
            total_parts = if count_100 == 0 { 1 } else { count_100 };

            let mut total_ans = 0usize;
            let mut correct_ans = 0i64;
            let mut incorrect_ans = 0i64;

            for ans in answers {
                let aid = ans.get("id").map(value_to_ruby_str).unwrap_or_default();
                let key = format!("question_{qid}_answer_{aid}");
                let Some(resp) = params.get(&key) else {
                    continue;
                };
                if !ruby_truthy(resp) {
                    continue;
                }
                total_ans += 1;
                details.insert(format!("answer_{aid}"), resp.clone());
                let is_one = resp.as_str() == Some("1");
                if is_weight_100(ans) && is_one {
                    correct_ans += 1;
                } else if !is_weight_100(ans) && is_one {
                    incorrect_ans += 1;
                }
            }
            incorrect_parts = incorrect_ans;
            correct_parts_opt = if total_ans == 0 {
                None
            } else {
                Some(correct_ans)
            };
        }
        "short_answer_question" => {
            total_parts = 1;
            correct_parts_opt = match answer_text_val {
                None => None,
                Some(v) => {
                    let s = value_to_ruby_str(v);
                    let escaped = cgi_escape_html(&s);
                    let target = ruby_strip(&escaped).to_lowercase();

                    let mut sorted: Vec<&Value> = answers.iter().collect();
                    sorted.sort_by(|a, b| cmp_weight_nil_first(a, b));

                    let matched = sorted.into_iter().find(|ans| {
                        let raw = ans
                            .get("text")
                            .filter(|t| !t.is_null())
                            .map(value_to_ruby_str)
                            .unwrap_or_default();
                        let valid = ruby_strip(&raw).to_lowercase();
                        !ruby_blank(&valid) && cgi_escape_html(&valid) == target
                    });

                    match matched {
                        // Matches Ruby: `return nil if answer.nil?`
                        None => None,
                        Some(ans) => {
                            answer_id = ans.get("id").cloned();
                            Some(1)
                        }
                    }
                }
            };
        }
        "fill_in_multiple_blanks_question" => {
            let vars = unique_blank_ids(answers);
            total_parts = vars.len();
            let mut total_ans = 0usize;
            let mut chosen: Vec<(String, Option<Value>, String, bool)> = Vec::with_capacity(vars.len());

            for var in &vars {
                let vid = variable_id(var);
                let key = format!("question_{qid}_{vid}");
                let resp_val = params.get(&key).filter(|v| !v.is_null());
                let resp_str = resp_val.map(value_to_ruby_str).unwrap_or_default();
                if resp_val.is_some() && !ruby_blank(&resp_str) {
                    total_ans += 1;
                }
                let down = ruby_strip(&resp_str).to_lowercase();
                let matched = answers.iter().find(|a| {
                    a.get("blank_id").and_then(Value::as_str) == Some(var.as_str())
                        && ruby_strip(
                            &a.get("text")
                                .filter(|t| !t.is_null())
                                .map(value_to_ruby_str)
                                .unwrap_or_default(),
                        )
                        .to_lowercase()
                            == down
                });
                match matched {
                    Some(a) => {
                        chosen.push((
                            var.clone(),
                            a.get("id").cloned(),
                            resp_str,
                            is_weight_100(a),
                        ));
                    }
                    None => {
                        chosen.push((var.clone(), None, resp_str, false));
                    }
                }
            }

            if total_ans == 0 {
                correct_parts_opt = None;
            } else {
                let mut correct_cnt = 0i64;
                for (var, aid, text, is_100) in chosen {
                    details.insert(format!("answer_for_{var}"), Value::String(text));
                    details.insert(
                        format!("answer_id_for_{var}"),
                        aid.unwrap_or(Value::Null),
                    );
                    if is_100 && !vars.is_empty() {
                        correct_cnt += 1;
                    }
                }
                correct_parts_opt = Some(correct_cnt);
            }
        }
        "multiple_dropdowns_question" => {
            let vars = unique_blank_ids(answers);
            total_parts = vars.len();
            let mut total_ans = 0usize;
            let mut chosen: Vec<(String, Option<Value>, bool)> = Vec::with_capacity(vars.len());

            for var in &vars {
                let vid = variable_id(var);
                let key = format!("question_{qid}_{vid}");
                let resp_val = params.get(&key).filter(|v| !v.is_null());
                let resp_present = resp_val.is_some_and(|v| !ruby_value_blank(v));
                if resp_present {
                    total_ans += 1;
                }
                let resp_i = resp_val.map(ruby_to_i64).unwrap_or(0);
                let matched = answers.iter().find(|a| {
                    a.get("blank_id").and_then(Value::as_str) == Some(var.as_str())
                        && a.get("id").map(ruby_to_i64).unwrap_or(0) == resp_i
                });
                match matched {
                    Some(a) => {
                        chosen.push((var.clone(), a.get("id").cloned(), is_weight_100(a)));
                    }
                    None => {
                        chosen.push((var.clone(), None, false));
                    }
                }
            }

            if total_ans == 0 {
                correct_parts_opt = None;
            } else {
                let mut correct_cnt = 0i64;
                for (var, aid, is_100) in chosen {
                    let v = aid.unwrap_or(Value::Null);
                    details.insert(format!("answer_for_{var}"), v.clone());
                    details.insert(format!("answer_id_for_{var}"), v);
                    if is_100 && !vars.is_empty() {
                        correct_cnt += 1;
                    }
                }
                correct_parts_opt = Some(correct_cnt);
            }
        }
        "matching_question" => {
            total_parts = answers.len();
            let mut total_ans = 0usize;
            let mut correct_ans = 0i64;

            for (idx, ans) in answers.iter().enumerate() {
                let aid = ans.get("id").map(value_to_ruby_str).unwrap_or_default();
                let key = format!("question_{qid}_answer_{aid}");
                let mut answer_match = params
                    .get(&key)
                    .filter(|v| !v.is_null())
                    .map(value_to_ruby_str)
                    .unwrap_or_default();

                if !ruby_blank(&answer_match) {
                    total_ans += 1;
                    let match_i = ruby_str_to_i64(&answer_match);
                    let found = answers.iter().enumerate().find(|(_, a)| {
                        a.get("match_id").map(ruby_to_i64).unwrap_or(0) == match_i
                    });
                    if let Some((fidx, fa)) = found {
                        let same_entry = fidx == idx;
                        let same_right = fa
                            .get("right")
                            .filter(|r| ruby_truthy(r))
                            .is_some_and(|r| ans.get("right") == Some(r));
                        if same_entry || same_right {
                            correct_ans += 1;
                            answer_match = ans
                                .get("match_id")
                                .filter(|v| !v.is_null())
                                .map(value_to_ruby_str)
                                .unwrap_or_default();
                        }
                    }
                }
                details.insert(format!("answer_{aid}"), Value::String(answer_match));
            }
            correct_parts_opt = if total_ans == 0 {
                None
            } else {
                Some(correct_ans)
            };
        }
        "numerical_question" | "calculated_question" => {
            total_parts = 1;
            let effective_answers: Vec<Value> = if qtype == "calculated_question" {
                match answers.first() {
                    None => Vec::new(),
                    Some(first) => {
                        let mut m = Map::new();
                        if let Some(id) = first.get("id") {
                            m.insert("id".into(), id.clone());
                        }
                        m.insert("numerical_answer_type".into(), Value::String("exact_answer".into()));
                        if let Some(ans) = first.get("answer") {
                            m.insert("exact".into(), ans.clone());
                        }
                        if let Some(tol) = qmap.and_then(|qm| qm.get("answer_tolerance")) {
                            m.insert("margin".into(), tol.clone());
                        }
                        vec![Value::Object(m)]
                    }
                }
            } else {
                let mut sorted: Vec<Value> = answers.to_vec();
                sorted.sort_by(cmp_weight_nil_first);
                sorted
            };

            correct_parts_opt = match answer_text_val {
                None => None,
                Some(v) if ruby_value_blank(v) => Some(0),
                Some(v) => {
                    let answer_number = i18n_decimal(v);
                    let matched = effective_answers.iter().find(|ans| {
                        let ntype = ans
                            .get("numerical_answer_type")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        match ntype {
                            "exact_answer" => {
                                let exact_str = ans
                                    .get("exact")
                                    .filter(|x| !x.is_null())
                                    .map(value_to_ruby_str)
                                    .unwrap_or_default();
                                let val = if ruby_blank(&exact_str) {
                                    Decimal::zero()
                                } else {
                                    Decimal::parse(&exact_str).unwrap_or_else(Decimal::zero)
                                };
                                let margin_raw = ans
                                    .get("margin")
                                    .filter(|x| !x.is_null())
                                    .map(value_to_ruby_str)
                                    .unwrap_or_default();
                                let margin = if margin_raw.ends_with('%') {
                                    let pct = ruby_str_to_f64(&margin_raw) / 100.0;
                                    // Ruby: (answer[:margin].to_f / 100.0 * val).abs
                                    // In Ruby: Float * BigDecimal returns BigDecimal!
                                    let pct_dec = Decimal::from_f64_ruby(pct);
                                    val.mul(&pct_dec).abs()
                                } else if ruby_blank(&margin_raw) {
                                    Decimal::zero()
                                } else {
                                    Decimal::parse(&margin_raw).unwrap_or_else(Decimal::zero)
                                };
                                let min = val.sub(&margin);
                                let max = val.add(&margin);
                                answer_number >= min && answer_number <= max
                            }
                            "precision_answer" => {
                                let approx_str = ans
                                    .get("approximate")
                                    .filter(|x| !x.is_null())
                                    .map(value_to_ruby_str)
                                    .unwrap_or_default();
                                let expected = if ruby_blank(&approx_str) {
                                    Decimal::zero()
                                } else {
                                    Decimal::parse(&approx_str).unwrap_or_else(Decimal::zero)
                                };
                                let prec = ans
                                    .get("precision")
                                    .map(ruby_to_i64)
                                    .unwrap_or(0)
                                    .max(0) as usize;
                                let (sub_sign, sub_digits, sub_exp) = answer_number.ruby_split();
                                let (exp_sign, exp_digits, exp_exp) = expected.ruby_split();
                                let sub_trunc = &sub_digits[..sub_digits.len().min(prec)];
                                let exp_trunc = &exp_digits[..exp_digits.len().min(prec)];
                                sub_sign == exp_sign && sub_trunc == exp_trunc && sub_exp == exp_exp
                            }
                            _ => {
                                let start_str = ans
                                    .get("start")
                                    .filter(|x| !x.is_null())
                                    .map(value_to_ruby_str)
                                    .unwrap_or_default();
                                let end_str = ans
                                    .get("end")
                                    .filter(|x| !x.is_null())
                                    .map(value_to_ruby_str)
                                    .unwrap_or_default();
                                let a = Decimal::parse(&start_str).unwrap_or_else(Decimal::zero);
                                let b = Decimal::parse(&end_str).unwrap_or_else(Decimal::zero);
                                let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                                answer_number >= lo && answer_number <= hi
                            }
                        }
                    });
                    if let Some(m) = matched {
                        answer_id = m.get("id").cloned();
                        Some(1)
                    } else {
                        Some(0)
                    }
                }
            };
        }
        "essay_question" => {
            total_parts = 1;
            requires_manual_scoring = true;
            let raw = match answer_text_val {
                None => String::new(),
                Some(v) => value_to_ruby_str(v),
            };
            // Plain text without HTML tags or entities passes through `Sanitize.clean`
            // unchanged; complex HTML falls back so Rails' CanvasSanitize handles it.
            if raw.contains('<') || raw.contains('>') || raw.contains('&') {
                return Err(GradeError::NeedsHtmlSanitize);
            }
            details.insert("text".into(), Value::String(raw));
            correct_parts_opt = None;
        }
        "file_upload_question" => {
            total_parts = 1;
            requires_manual_scoring = true;
            correct_parts_opt = None;
        }
        "text_only_question" => {
            total_parts = 0;
            correct_parts_opt = None;
        }
        _ => {
            // UnknownQuestion
            total_parts = 1;
            correct_parts_opt = None;
        }
    }

    // `Base#score_question` tail logic:
    let mut final_correct_parts: i64 = 0;
    let mut final_incorrect_parts: i64 = 0;
    let mut final_incorrect_dock: Option<f64> = None;
    let mut undefined = false;

    if let Some(mut cp) = correct_parts_opt {
        final_incorrect_parts = incorrect_parts;
        if (cp - final_incorrect_parts) < (total_parts as i64) && !allows_partial_credit {
            cp = 0;
        }
        final_correct_parts = cp;
        if final_incorrect_parts > 0 {
            final_incorrect_dock = incorrect_dock;
        }
    } else if undefined_if_blank || requires_manual_scoring {
        undefined = true;
    }

    let points = if total_parts == 0 {
        GradedPoints::ZeroInt
    } else {
        let mut s = (final_correct_parts as f64 / total_parts as f64) * points_possible;
        if final_incorrect_parts > 0 {
            if let Some(dock) = final_incorrect_dock {
                s -= dock * (final_incorrect_parts as f64);
            } else {
                s -= (final_incorrect_parts as f64 / total_parts as f64) * points_possible;
            }
            if s < 0.0 {
                s = 0.0;
            }
        }
        GradedPoints::Float(s)
    };

    let correct = if total_parts == 0 {
        Correctness::NoScore
    } else if undefined {
        Correctness::Undefined
    } else if final_correct_parts == total_parts as i64 && final_incorrect_parts == 0 {
        Correctness::True
    } else if (final_correct_parts - final_incorrect_parts) > 0 {
        Correctness::Partial
    } else {
        Correctness::False
    };

    Ok(GradedAnswer {
        question_id: qid,
        correct,
        points,
        answer_id,
        details,
    })
}

fn file_upload_attachment_ids(val: Option<&Value>) -> Value {
    let Some(v) = val else {
        return Value::Null;
    };
    if !ruby_truthy(v) {
        return Value::Null;
    }
    let Some(arr) = v.as_array() else {
        return Value::Null;
    };
    let filtered: Vec<Value> = arr
        .iter()
        .filter(|item| !ruby_value_blank(item))
        .cloned()
        .collect();
    if filtered.is_empty() {
        Value::Null
    } else {
        Value::Array(filtered)
    }
}

fn unique_blank_ids(answers: &[Value]) -> Vec<String> {
    let mut vars = Vec::new();
    for a in answers {
        if let Some(b) = a.get("blank_id").and_then(Value::as_str) {
            if !vars.iter().any(|existing: &String| existing == b) {
                vars.push(b.to_string());
            }
        }
    }
    vars
}

fn is_weight_100(answer: &Value) -> bool {
    match answer.get("weight") {
        Some(Value::Number(n)) => n.as_f64() == Some(100.0),
        _ => false,
    }
}

fn cmp_weight_nil_first(a: &Value, b: &Value) -> Ordering {
    let wa = a.get("weight").and_then(|v| {
        if v.is_null() {
            None
        } else {
            Some(ruby_to_f64(v))
        }
    });
    let wb = b.get("weight").and_then(|v| {
        if v.is_null() {
            None
        } else {
            Some(ruby_to_f64(v))
        }
    });
    match (wa, wb) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Less,
        (Some(_), None) => Ordering::Greater,
        (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
    }
}

fn ruby_truthy(v: &Value) -> bool {
    !matches!(v, Value::Null | Value::Bool(false))
}

fn ruby_blank(s: &str) -> bool {
    s.chars().all(|c| c.is_whitespace() || c == '\0')
}

fn ruby_strip(s: &str) -> &str {
    s.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c' | '\0'))
}

fn ruby_value_blank(v: &Value) -> bool {
    match v {
        Value::Null | Value::Bool(false) => true,
        Value::Bool(true) | Value::Number(_) => false,
        Value::String(s) => ruby_blank(s),
        Value::Array(a) => a.is_empty(),
        Value::Object(m) => m.is_empty(),
    }
}

fn value_to_ruby_str(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn ruby_str_to_i64(s: &str) -> i64 {
    let trimmed = s.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let mut chars = trimmed.chars().peekable();
    let mut neg = false;
    match chars.peek() {
        Some('-') => {
            neg = true;
            chars.next();
        }
        Some('+') => {
            chars.next();
        }
        _ => {}
    }
    let mut acc: i64 = 0;
    let mut any = false;
    for c in chars {
        if let Some(d) = c.to_digit(10) {
            any = true;
            acc = acc.saturating_mul(10).saturating_add(d as i64);
        } else if c == '_' && any {
            continue;
        } else {
            break;
        }
    }
    if neg { -acc } else { acc }
}

fn ruby_to_i64(v: &Value) -> i64 {
    match v {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        Value::String(s) => ruby_str_to_i64(s),
        _ => 0,
    }
}

fn ruby_str_to_f64(s: &str) -> f64 {
    let trimmed = s.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let mut end = 0;
    let bytes = trimmed.as_bytes();
    if end < bytes.len() && (bytes[end] == b'+' || bytes[end] == b'-') {
        end += 1;
    }
    let mut has_digit = false;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        has_digit = true;
        end += 1;
    }
    if end < bytes.len() && bytes[end] == b'.' {
        let dot = end;
        end += 1;
        let mut frac_digit = false;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            frac_digit = true;
            has_digit = true;
            end += 1;
        }
        if !frac_digit {
            end = dot;
        }
    }
    if has_digit && end < bytes.len() && (bytes[end] == b'e' || bytes[end] == b'E') {
        let exp_start = end;
        end += 1;
        if end < bytes.len() && (bytes[end] == b'+' || bytes[end] == b'-') {
            end += 1;
        }
        let mut exp_digit = false;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            exp_digit = true;
            end += 1;
        }
        if !exp_digit {
            end = exp_start;
        }
    }
    if !has_digit {
        return 0.0;
    }
    trimmed[..end].parse::<f64>().unwrap_or(0.0)
}

fn ruby_to_f64(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => ruby_str_to_f64(s),
        _ => 0.0,
    }
}

/// `CGI.escapeHTML`
fn cgi_escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            other => out.push(other),
        }
    }
    out
}

fn i18n_decimal(v: &Value) -> Decimal {
    // English locale: delimiter = ",", separator = "."
    let s = match v {
        Value::String(raw) => raw.replace(',', ""),
        other => value_to_ruby_str(other),
    };
    Decimal::parse(&s).unwrap_or_else(Decimal::zero)
}

fn json_to_yaml(v: &Value) -> canvas_core::yaml::Value {
    use canvas_core::yaml::Value as Y;
    match v {
        Value::Null => Y::Nil,
        Value::Bool(b) => Y::Bool(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Y::Int(i)
            } else {
                Y::Float(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => Y::Str(s.clone()),
        Value::Array(arr) => Y::Array(arr.iter().map(json_to_yaml).collect()),
        Value::Object(map) => Y::Hash(
            map.iter()
                .map(|(k, v)| (Y::Str(k.clone()), json_to_yaml(v)))
                .collect(),
        ),
    }
}

// ============================================================================
// Exact decimal arithmetic matching Ruby `BigDecimal` (including `#split`)
// ============================================================================

/// Arbitrary-precision base-10 floating decimal: `sign * int(digits) * 10^scale`.
/// Normalized so `digits` has no leading zeros (and is empty iff zero, with `sign = 1, scale = 0`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Decimal {
    /// +1 or -1 (zero always has +1)
    sign: i8,
    /// Significant decimal digits, big-endian (MSD first), ASCII b'0'..=b'9',
    /// no leading zeros, no trailing zeros. Empty for 0.
    digits: Vec<u8>,
    /// Power of 10 of the LEAST significant digit: value = sign * int(digits) * 10^scale.
    scale: i32,
}

impl Decimal {
    pub fn zero() -> Self {
        Self {
            sign: 1,
            digits: Vec::new(),
            scale: 0,
        }
    }

    fn normalize(sign: i8, mut digits: Vec<u8>, mut scale: i32) -> Self {
        let first_nz = digits.iter().position(|&d| d != 0);
        let Some(start) = first_nz else {
            return Self::zero();
        };
        if start > 0 {
            digits.drain(..start);
        }
        while digits.last() == Some(&0) {
            digits.pop();
            scale += 1;
        }
        Self { sign, digits, scale }
    }

    /// Parse a Ruby `BigDecimal(...)` string.
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim();
        if s.is_empty() {
            return None;
        }
        let bytes = s.as_bytes();
        let mut i = 0;
        let mut sign: i8 = 1;
        if bytes[i] == b'-' {
            sign = -1;
            i += 1;
        } else if bytes[i] == b'+' {
            i += 1;
        }
        let mut digits = Vec::new();
        let mut seen_dot = false;
        let mut frac_len: i32 = 0;
        let mut any_digit = false;
        let mut prev_underscore = false;

        while i < bytes.len() {
            let b = bytes[i];
            if b.is_ascii_digit() {
                digits.push(b - b'0');
                any_digit = true;
                prev_underscore = false;
                if seen_dot {
                    frac_len += 1;
                }
                i += 1;
            } else if b == b'_' && any_digit && !prev_underscore {
                prev_underscore = true;
                i += 1;
            } else if b == b'.' && !seen_dot && !prev_underscore {
                seen_dot = true;
                i += 1;
            } else if (b == b'e' || b == b'E') && any_digit && !prev_underscore {
                i += 1;
                break;
            } else {
                return None;
            }
        }
        if !any_digit || prev_underscore {
            return None;
        }
        let mut exp: i32 = 0;
        if i < bytes.len() {
            let mut exp_sign: i32 = 1;
            if bytes[i] == b'-' {
                exp_sign = -1;
                i += 1;
            } else if bytes[i] == b'+' {
                i += 1;
            }
            let mut exp_any = false;
            while i < bytes.len() {
                let b = bytes[i];
                if b.is_ascii_digit() {
                    exp_any = true;
                    exp = exp.saturating_mul(10).saturating_add((b - b'0') as i32);
                    i += 1;
                } else {
                    return None;
                }
            }
            if !exp_any {
                return None;
            }
            exp = exp.saturating_mul(exp_sign);
        }
        Some(Self::normalize(sign, digits, exp - frac_len))
    }

    pub fn from_f64_ruby(f: f64) -> Self {
        if !f.is_finite() || f == 0.0 {
            return Self::zero();
        }
        let s = format!("{f}");
        Self::parse(&s).unwrap_or_else(Self::zero)
    }

    pub fn abs(&self) -> Self {
        let mut out = self.clone();
        out.sign = 1;
        out
    }

    pub fn neg(&self) -> Self {
        if self.digits.is_empty() {
            return Self::zero();
        }
        let mut out = self.clone();
        out.sign = -out.sign;
        out
    }

    pub fn add(&self, other: &Self) -> Self {
        if self.digits.is_empty() {
            return other.clone();
        }
        if other.digits.is_empty() {
            return self.clone();
        }
        let min_scale = self.scale.min(other.scale);
        let a = shift_left(&self.digits, (self.scale - min_scale) as usize);
        let b = shift_left(&other.digits, (other.scale - min_scale) as usize);
        if self.sign == other.sign {
            Self::normalize(self.sign, add_mag(&a, &b), min_scale)
        } else {
            match cmp_mag(&a, &b) {
                Ordering::Equal => Self::zero(),
                Ordering::Greater => Self::normalize(self.sign, sub_mag(&a, &b), min_scale),
                Ordering::Less => Self::normalize(other.sign, sub_mag(&b, &a), min_scale),
            }
        }
    }

    pub fn sub(&self, other: &Self) -> Self {
        self.add(&other.neg())
    }

    pub fn mul(&self, other: &Self) -> Self {
        if self.digits.is_empty() || other.digits.is_empty() {
            return Self::zero();
        }
        let n = self.digits.len();
        let m = other.digits.len();
        let mut prod = vec![0u32; n + m];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                prod[i + j + 1] += (self.digits[i] as u32) * (other.digits[j] as u32);
            }
        }
        let mut carry = 0u32;
        for slot in prod.iter_mut().rev() {
            let sum = *slot + carry;
            *slot = sum % 10;
            carry = sum / 10;
        }
        let digits: Vec<u8> = prod.into_iter().map(|d| d as u8).collect();
        Self::normalize(self.sign * other.sign, digits, self.scale + other.scale)
    }

    /// Matches Ruby `BigDecimal#split` -> `(sign, digits_str, exponent)`.
    /// Ruby docs:
    /// - `BigDecimal("0.0").split` => `[1, "0", 10, 0]`
    /// - `BigDecimal("12.340").split` => `[1, "1234", 10, 2]`
    /// - `BigDecimal("-0.0056").split` => `[-1, "56", 10, -2]`
    pub fn ruby_split(&self) -> (i8, String, i32) {
        if self.digits.is_empty() {
            return (1, "0".to_string(), 0);
        }
        let s: String = self.digits.iter().map(|&d| (b'0' + d) as char).collect();
        let exp = self.scale + (self.digits.len() as i32);
        (self.sign, s, exp)
    }

    pub fn to_f64(&self) -> f64 {
        if self.digits.is_empty() {
            return 0.0;
        }
        let (sign, digits, exp) = self.ruby_split();
        let prefix = if sign < 0 { "-" } else { "" };
        let s = format!("{prefix}0.{digits}e{exp}");
        s.parse::<f64>().unwrap_or(0.0)
    }
}

impl Ord for Decimal {
    fn cmp(&self, other: &Self) -> Ordering {
        let a_zero = self.digits.is_empty();
        let b_zero = other.digits.is_empty();
        if a_zero && b_zero {
            return Ordering::Equal;
        }
        if a_zero {
            return if other.sign > 0 {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        if b_zero {
            return if self.sign > 0 {
                Ordering::Greater
            } else {
                Ordering::Less
            };
        }
        if self.sign != other.sign {
            return self.sign.cmp(&other.sign);
        }
        let exp_a = self.scale + self.digits.len() as i32;
        let exp_b = other.scale + other.digits.len() as i32;
        let mag_ord = exp_a.cmp(&exp_b).then_with(|| self.digits.cmp(&other.digits));
        if self.sign > 0 {
            mag_ord
        } else {
            mag_ord.reverse()
        }
    }
}

impl PartialOrd for Decimal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn shift_left(digits: &[u8], zeros: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(digits.len() + zeros);
    v.extend_from_slice(digits);
    v.resize(digits.len() + zeros, 0);
    v
}

fn cmp_mag(a: &[u8], b: &[u8]) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

fn add_mag(a: &[u8], b: &[u8]) -> Vec<u8> {
    let n = a.len().max(b.len());
    let mut out = vec![0u8; n + 1];
    let mut carry = 0u8;
    for k in 0..n {
        let da = if k < a.len() { a[a.len() - 1 - k] } else { 0 };
        let db = if k < b.len() { b[b.len() - 1 - k] } else { 0 };
        let sum = da + db + carry;
        out[n - k] = sum % 10;
        carry = sum / 10;
    }
    out[0] = carry;
    out
}

/// Requires `a >= b`.
fn sub_mag(a: &[u8], b: &[u8]) -> Vec<u8> {
    let n = a.len();
    let mut out = vec![0u8; n];
    let mut borrow: i16 = 0;
    for k in 0..n {
        let da = a[n - 1 - k] as i16;
        let db = if k < b.len() { b[b.len() - 1 - k] as i16 } else { 0 };
        let mut diff = da - db - borrow;
        if diff < 0 {
            diff += 10;
            borrow = 1;
        } else {
            borrow = 0;
        }
        out[n - 1 - k] = diff as u8;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decimal_edge_cases() {
        // From Ruby comment: -11.7 with margin 0.02 must include -11.72
        let val = Decimal::parse("-11.7").unwrap();
        let margin = Decimal::parse("0.02").unwrap();
        let ans = Decimal::parse("-11.72").unwrap();
        assert!(ans >= val.sub(&margin) && ans <= val.add(&margin));

        assert_eq!(Decimal::parse("0.0").unwrap().ruby_split(), (1, "0".into(), 0));
        assert_eq!(
            Decimal::parse("12.340").unwrap().ruby_split(),
            (1, "1234".into(), 2)
        );
        assert_eq!(
            Decimal::parse("-0.0056").unwrap().ruby_split(),
            (-1, "56".into(), -2)
        );
    }

    #[test]
    fn variable_id_matches_canvas() {
        // Digest::MD5.hexdigest("dropdown,color,instructure-key")
        assert_eq!(variable_id("color"), "1813d2a7223184cf43e19db6622df40b");
    }

    #[test]
    fn differential_against_rails_fixtures() {
        let Ok(path) = std::env::var("QUIZ_GRADER_FIXTURES") else {
            return;
        };
        let raw = std::fs::read_to_string(&path).expect("read fixture file");
        let cases: Vec<Value> = serde_json::from_str(&raw).expect("parse fixtures json");
        assert!(!cases.is_empty(), "fixture list must be non-empty");
        let mut passed = 0usize;
        let mut diffs = Vec::new();
        for case in &cases {
            let name = case["name"].as_str().unwrap_or("unnamed");
            let q = &case["question"];
            let params = case["params"].as_object().expect("params object");
            let expected = &case["expected"];
            let got = match score_question(q, params) {
                Ok(g) => Value::Object(g.to_json_map()),
                Err(e) => {
                    diffs.push(format!("{name}: Rust returned error {e:?}, expected {expected}"));
                    continue;
                }
            };
            if got != *expected {
                diffs.push(format!("{name}:\n  rails: {expected}\n  rust:  {got}"));
            } else {
                passed += 1;
            }
        }
        assert!(
            diffs.is_empty(),
            "grader differential failed ({passed}/{} passed, {} diffs):\n{}",
            cases.len(),
            diffs.len(),
            diffs.join("\n")
        );
        eprintln!("grader differential: {passed}/{} identical (0 diffs)", cases.len());
    }

    #[test]
    fn smoke_multiple_choice() {
        let q = json!({
            "id": 10,
            "question_type": "multiple_choice_question",
            "points_possible": 5,
            "answers": [
                {"id": 100, "text": "A", "weight": 100},
                {"id": 200, "text": "B", "weight": 0}
            ]
        });
        let p: Map<String, Value> = serde_json::from_value(json!({"question_10": "100"})).unwrap();
        let g = score_question(&q, &p).unwrap();
        assert_eq!(g.correct, Correctness::True);
        assert_eq!(g.points.as_f64(), 5.0);
        assert_eq!(g.answer_id, Some(json!(100)));
    }
}
