//! `quiz_statistics#index`: `Quizzes::QuizStatisticsSerializer` over the
//! student analysis (`QuizStatistics::StudentAnalysis#generate(legacy: false)`,
//! whose per-question stats come from the `canvas_quiz_statistics` analyzers)
//! and the item analysis (`QuizStatistics::ItemAnalysis::Summary`).
//!
//! Ruby's numeric types show in the JSON (`0` vs `0.0`), and `Array#sum` is
//! Kahan-Babuska compensated, so both are modelled with [`Num`] and [`rsum`].

use std::collections::HashMap;

use canvas_db::quizzes_store::{self as qdb, QuizRow, QuizSubmissionRow};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::common::{decode_yaml_json, load_submitted_attempts};
use crate::api::Fallback;

type Obj = Map<String, Value>;

// ============================================================================
// Ruby numbers
// ============================================================================

/// An Integer or a Float, as Ruby keeps them apart.
#[derive(Clone, Copy, Debug)]
enum Num {
    I(i64),
    F(f64),
}

impl Num {
    fn from_json(v: &Value) -> Option<Num> {
        let n = v.as_number()?;
        Some(match n.as_i64() {
            Some(i) => Num::I(i),
            None => Num::F(n.as_f64()?),
        })
    }

    fn f(self) -> f64 {
        match self {
            Num::I(i) => i as f64,
            Num::F(f) => f,
        }
    }

    fn is_zero(self) -> bool {
        self.f() == 0.0
    }

    /// `as_json`: non-finite floats encode as `null`.
    fn json(self) -> Value {
        match self {
            Num::I(i) => Value::from(i),
            Num::F(f) => float_json(f),
        }
    }

    fn sub(self, o: Num) -> Num {
        match (self, o) {
            (Num::I(a), Num::I(b)) => Num::I(a - b),
            _ => Num::F(self.f() - o.f()),
        }
    }

    fn add(self, o: Num) -> Num {
        match (self, o) {
            (Num::I(a), Num::I(b)) => Num::I(a + b),
            _ => Num::F(self.f() + o.f()),
        }
    }
}

fn float_json(f: f64) -> Value {
    serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number)
}

/// Ruby's `Array#sum`: Integers add exactly until the first Float, then the
/// rest are summed with Kahan-Babuska compensation.
fn rsum(items: impl IntoIterator<Item = Num>) -> Num {
    let mut it = items.into_iter();
    let mut v: i64 = 0;
    let first_float = loop {
        match it.next() {
            None => return Num::I(v),
            Some(Num::I(i)) => v += i,
            Some(Num::F(x)) => break x,
        }
    };
    let mut f = v as f64;
    let mut c = 0.0f64;
    for x in std::iter::once(first_float).chain(it.map(Num::f)) {
        if f.is_nan() {
            continue;
        }
        if x.is_nan() {
            f = x;
            continue;
        }
        if x.is_infinite() {
            f = if f.is_infinite() && x.is_sign_negative() != f.is_sign_negative() { f64::NAN } else { x };
            continue;
        }
        if f.is_infinite() {
            continue;
        }
        let t = f + x;
        if f.abs() >= x.abs() {
            c += (f - t) + x;
        } else {
            c += (x - t) + f;
        }
        f = t;
    }
    Num::F(f + c)
}

/// Every float in `v` as Canvas's `Oj.optimize_rails` writes it: `%0.16g`,
/// except that a 17+ character result ending in `0001` or `9999` falls back
/// to `Float#to_s`. Integral floats keep their shortest form.
pub(super) fn oj_floats(v: &mut Value) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(oj_floats),
        Value::Object(o) => o.values_mut().for_each(oj_floats),
        Value::Number(n) if n.is_f64() => {
            if let Some(f) = n.as_f64() {
                *v = float_json(crate::api::json::oj_round(f));
            }
        }
        _ => {}
    }
}

/// `floats.sum` in Ruby.
pub(super) fn ruby_float_sum(floats: &[f64]) -> f64 {
    rsum(floats.iter().map(|f| Num::F(*f))).f()
}

/// `SimpleStats.variance` (population).
fn simple_variance(items: &[Num]) -> Num {
    if items.len() < 2 {
        return Num::I(0);
    }
    let n = items.len() as f64;
    let mean = rsum(items.iter().copied()).f() / n;
    let sum = rsum(items.iter().map(|i| Num::F((i.f() - mean).powi(2))));
    Num::F(sum.f() / n)
}

/// Ruby's `Float#to_s` for the common range.
fn ruby_float_to_s(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e16 { format!("{v:.1}") } else { format!("{v}") }
}

/// `to_s` of a JSON value as Ruby would print the decoded object.
fn rto_s(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => match n.as_i64() {
            Some(i) => i.to_string(),
            None => ruby_float_to_s(n.as_f64().unwrap_or(0.0)),
        },
        Some(other) => other.to_string(),
    }
}

/// `to_f` of a JSON value (`nil.to_f` is `0.0`, strings parse their numeric prefix).
fn rto_f(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => {
            let t = s.trim_start();
            let end = t
                .char_indices()
                .take_while(|(i, c)| c.is_ascii_digit() || *c == '.' || (*i == 0 && (*c == '-' || *c == '+')))
                .map(|(i, c)| i + c.len_utf8())
                .last()
                .unwrap_or(0);
            t[..end].parse().unwrap_or(0.0)
        }
        _ => 0.0,
    }
}

/// `present?`
fn present(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::String(s)) => !s.chars().all(char::is_whitespace),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
        _ => true,
    }
}

/// Ruby `==` between two decoded values (Integer and Float compare by value).
fn req(a: &Value, b: &Value) -> bool {
    match (a.as_number(), b.as_number()) {
        (Some(x), Some(y)) => x.as_f64() == y.as_f64(),
        _ => a == b,
    }
}

fn md5_hex(s: &str) -> String {
    super::answer_serializers::md5_hex(s.as_bytes())
}

// ============================================================================
// canvas_quiz_statistics analyzers
// ============================================================================

fn build_answer(id: String, text: String, correct: bool) -> Obj {
    let mut m = Map::new();
    m.insert("id".into(), Value::String(id));
    m.insert("text".into(), Value::String(text));
    m.insert("correct".into(), Value::Bool(correct));
    m.insert("responses".into(), Value::from(0));
    m.insert("user_ids".into(), Value::Array(vec![]));
    m.insert("user_names".into(), Value::Array(vec![]));
    m
}

/// `HasAnswers#parse_answers`
fn parse_answers(source: Option<&Value>) -> Vec<Obj> {
    let Some(Value::Array(src)) = source else {
        return vec![];
    };
    src.iter()
        .filter_map(Value::as_object)
        .map(|a| {
            let correct = a.get("weight").is_some_and(|w| req(w, &Value::from(100)));
            build_answer(rto_s(a.get("id")), rto_s(a.get("text")), correct)
        })
        .collect()
}

fn push(a: &mut Obj, key: &str, v: Value) {
    if let Some(Value::Array(arr)) = a.get_mut(key) {
        arr.push(v);
    }
}

/// One response counted against an answer.
fn tally(a: &mut Obj, r: &Obj) {
    push(a, "user_ids", r.get("user_id").cloned().unwrap_or(Value::Null));
    push(a, "user_names", r.get("user_name").cloned().unwrap_or(Value::Null));
    let n = a.get("responses").and_then(Value::as_i64).unwrap_or(0);
    a.insert("responses".into(), Value::from(n + 1));
}

/// `__generate_incorrect_answer`: the aggregate "other" or "none" answer.
fn incorrect_answer(set: &mut Vec<Obj>, unknown: bool) -> usize {
    let (id, text) = if unknown { ("other", "Other") } else { ("none", "No Answer") };
    if let Some(i) = set.iter().position(|a| a.get("id").and_then(Value::as_str) == Some(id)) {
        return i;
    }
    set.push(build_answer(id.into(), text.into(), false));
    set.len() - 1
}

/// `HasAnswers#calculate_responses`
fn calculate_responses(
    responses: &[Obj],
    answers: &mut Vec<Obj>,
    locate: impl Fn(&Obj, &[Obj]) -> Option<usize>,
    unknown: impl Fn(&Obj) -> bool,
) {
    for r in responses {
        let i = match locate(r, answers) {
            Some(i) => i,
            None => incorrect_answer(answers, unknown(r)),
        };
        tally(&mut answers[i], r);
    }
}

fn by_id(answers: &[Obj], id: &str) -> Option<usize> {
    answers.iter().position(|a| a.get("id").and_then(Value::as_str) == Some(id))
}

fn grades(responses: &[Obj]) -> Vec<String> {
    responses.iter().map(|r| rto_s(r.get("correct"))).collect()
}

fn count(g: &[String], f: impl Fn(&str) -> bool) -> Value {
    Value::from(g.iter().filter(|s| f(s)).count())
}

fn correct_metric(g: &[String]) -> Value {
    count(g, |s| s == "true")
}

fn partial_metric(g: &[String]) -> Value {
    count(g, |s| s == "partial")
}

fn incorrect_metric(g: &[String]) -> Value {
    count(g, |s| matches!(s, "nil" | "null" | "false" | ""))
}

fn ans_list(q: &Obj) -> Vec<&Obj> {
    q.get("answers")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_object).collect())
        .unwrap_or_default()
}

/// The essay metrics (`Essay`), shared by `FileUpload` and `Calculated`.
fn essay_metrics(
    q: &Obj,
    responses: &mut [Obj],
    answer_present: impl Fn(&Obj) -> bool,
    calculated: bool,
) -> Result<Obj, Fallback> {
    let mut out = Map::new();
    let full = rto_f(q.get("points_possible"));
    out.insert("responses".into(), Value::from(responses.iter().filter(|r| answer_present(r)).count()));
    let graded = if calculated {
        responses.iter().filter(|r| rto_s(r.get("correct")) == "true").count()
    } else {
        responses.iter().filter(|r| is_defined(r)).count()
    };
    out.insert("graded".into(), Value::from(graded));
    out.insert(
        "full_credit".into(),
        Value::from(responses.iter().filter(|r| rto_f(r.get("points")) >= full).count()),
    );
    // point_distribution: `Hash.new(0)` keyed by points, sorted by score (nil as -1)
    let mut dist: Vec<(Value, i64)> = Vec::new();
    for r in responses.iter() {
        let p = r.get("points").cloned().unwrap_or(Value::Null);
        match dist.iter_mut().find(|(k, _)| *k == p) {
            Some(e) => e.1 += 1,
            None => dist.push((p, 1)),
        }
    }
    dist.sort_by(|a, b| {
        let ka = a.0.as_f64().unwrap_or(-1.0);
        let kb = b.0.as_f64().unwrap_or(-1.0);
        ka.partial_cmp(&kb).unwrap_or(std::cmp::Ordering::Equal)
    });
    out.insert(
        "point_distribution".into(),
        Value::Array(dist.into_iter().map(|(s, c)| json!({ "score": s, "count": c })).collect()),
    );
    out.insert("answers".into(), essay_answers(responses, full)?);
    Ok(out)
}

fn is_defined(r: &Obj) -> bool {
    r.get("correct").and_then(Value::as_str) == Some("defined")
}

/// `Essay` `metric :answers`: graded responses ranked into top/middle/bottom buckets.
fn essay_answers(responses: &mut [Obj], full: f64) -> Result<Value, Fallback> {
    let mut graded: Vec<usize> = Vec::new();
    let mut ungraded: Vec<usize> = Vec::new();
    for (i, r) in responses.iter().enumerate() {
        if is_defined(r) { graded.push(i) } else { ungraded.push(i) }
    }
    let mut ranked = graded.clone();
    if ranked.len() > 1 && ranked.iter().any(|&i| responses[i].get("points").and_then(Value::as_f64).is_none()) {
        return Err(Fallback::raised(
            "ArgumentError",
            "comparison of Float with nil failed".to_string(),
        ));
    }
    let pts = |r: &Obj| r.get("points").and_then(Value::as_f64).unwrap_or(0.0);
    ranked.sort_by(|a, b| pts(&responses[*a]).partial_cmp(&pts(&responses[*b])).unwrap_or(std::cmp::Ordering::Equal));
    let mut buckets: HashMap<usize, &'static str> = HashMap::new();
    let len = ranked.len();
    let mut previous_floor = len;
    for (name, cutoff) in [("top", 0.73f64), ("middle", 0.27), ("bottom", 0.0)] {
        let mut floor = (cutoff * len as f64).round() as usize;
        let floor_score = ranked.get(floor).map(|i| pts(&responses[*i]));
        while floor > 0 && Some(pts(&responses[ranked[floor - 1]])) == floor_score {
            floor -= 1;
        }
        for &i in ranked.get(floor..previous_floor).unwrap_or(&[]) {
            buckets.insert(i, name);
        }
        previous_floor = floor;
    }
    let bucket_of = |i: usize| buckets.get(&i).copied();
    // `graded.sort_by { bucket }.reverse`
    let mut sorted = graded.clone();
    sorted.sort_by(|a, b| bucket_of(*a).cmp(&bucket_of(*b)));
    sorted.reverse();
    let mut answers: Vec<(String, Obj)> = Vec::new();
    for i in sorted.into_iter().chain(ungraded) {
        let bucket = match bucket_of(i) {
            Some(b) => Value::String(b.into()),
            None if !is_defined(&responses[i]) => Value::String("ungraded".into()),
            None => Value::Null,
        };
        responses[i].insert("performance_bucket".into(), bucket.clone());
        let key = rto_s(Some(&bucket));
        let pos = match answers.iter().position(|(k, _)| *k == key) {
            Some(p) => p,
            None => {
                let mut h = Map::new();
                h.insert("user_ids".into(), Value::Array(vec![]));
                h.insert("user_names".into(), Value::Array(vec![]));
                h.insert("responses".into(), Value::from(0));
                answers.push((key, h));
                answers.len() - 1
            }
        };
        let r = &responses[i];
        let h = &mut answers[pos].1;
        if !h.get("id").is_some_and(truthy) {
            h.insert("id".into(), bucket);
        }
        if !h.get("score").is_some_and(truthy) {
            h.insert("score".into(), r.get("points").cloned().unwrap_or(Value::Null));
        }
        if !h.get("full_credit").is_some_and(truthy) {
            h.insert("full_credit".into(), Value::Bool(rto_f(r.get("points")) >= full));
        }
        tally(h, r);
    }
    Ok(Value::Array(answers.into_iter().map(|(_, h)| Value::Object(h)).collect()))
}

fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Null | Value::Bool(false))
}

/// `MultipleChoice` `metric :answers` (also `TrueFalse`, `ShortAnswer`).
fn choice_answers(q: &Obj, responses: &[Obj], unknown: impl Fn(&Obj) -> bool) -> Value {
    let mut answers = parse_answers(q.get("answers"));
    for (stats, a) in answers.iter_mut().zip(ans_list(q)) {
        if !present(a.get("text")) && present(a.get("html")) {
            stats.insert("text".into(), a.get("html").cloned().unwrap_or(Value::Null));
        }
    }
    calculate_responses(responses, &mut answers, |r, set| by_id(set, &rto_s(r.get("answer_id"))), unknown);
    Value::Array(answers.into_iter().map(Value::Object).collect())
}

fn mc_located(q: &Obj, r: &Obj) -> bool {
    let id = rto_s(r.get("answer_id"));
    ans_list(q).iter().any(|a| rto_s(a.get("id")) == id)
}

fn blanks(q: &Obj) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for a in ans_list(q) {
        let b = a.get("blank_id").cloned().unwrap_or(Value::Null);
        if !out.contains(&b) {
            out.push(b);
        }
    }
    out
}

fn blank_present(r: &Obj, blank: &str) -> bool {
    present(r.get(&format!("answer_id_for_{blank}"))) || present(r.get(&format!("answer_for_{blank}")))
}

/// `FillInMultipleBlanks` (and `MultipleDropdowns`, which inherits it unchanged).
fn fimb_metrics(q: &Obj, responses: &[Obj]) -> Obj {
    let g = grades(responses);
    let bl = blanks(q);
    let names: Vec<String> = bl.iter().map(|b| rto_s(Some(b))).collect();
    let mut out = Map::new();
    out.insert(
        "responses".into(),
        Value::from(responses.iter().filter(|r| names.iter().any(|b| blank_present(r, b))).count()),
    );
    out.insert(
        "answered".into(),
        Value::from(responses.iter().filter(|r| names.iter().all(|b| blank_present(r, b))).count()),
    );
    out.insert("correct".into(), correct_metric(&g));
    out.insert("partially_correct".into(), partial_metric(&g));
    out.insert("incorrect".into(), incorrect_metric(&g));
    let mut sets = Vec::new();
    for (blank, name) in bl.iter().zip(&names) {
        let src: Vec<Value> = ans_list(q)
            .into_iter()
            .filter(|a| a.get("blank_id").unwrap_or(&Value::Null) == blank)
            .map(|a| Value::Object(a.clone()))
            .collect();
        let mut answers = parse_answers(Some(&Value::Array(src)));
        calculate_responses(
            responses,
            &mut answers,
            |r, set| by_id(set, &rto_s(r.get(&format!("answer_id_for_{name}")))),
            |r| present(r.get(&format!("answer_for_{name}"))),
        );
        let mut set = Map::new();
        set.insert("id".into(), Value::String(md5_hex(name.trim())));
        set.insert("text".into(), blank.clone());
        set.insert("answers".into(), Value::Array(answers.into_iter().map(Value::Object).collect()));
        sets.push(Value::Object(set));
    }
    out.insert("answer_sets".into(), Value::Array(sets));
    out
}

/// `MultipleAnswers`
fn multiple_answers_metrics(q: &Obj, responses: &[Obj]) -> Obj {
    let g = grades(responses);
    let ids: Vec<String> = ans_list(q).iter().map(|a| rto_s(a.get("id"))).collect();
    let chosen = |r: &Obj, id: &str| rto_s(r.get(&format!("answer_{id}"))) == "1";
    let mut out = Map::new();
    out.insert("responses".into(), Value::from(responses.iter().filter(|r| ids.iter().any(|id| chosen(r, id))).count()));
    out.insert("correct".into(), correct_metric(&g));
    out.insert("partially_correct".into(), partial_metric(&g));
    let mut answers = parse_answers(q.get("answers"));
    for r in responses {
        let mut picks: Vec<usize> = (0..answers.len())
            .filter(|i| chosen(r, answers[*i].get("id").and_then(Value::as_str).unwrap_or("")))
            .collect();
        if picks.is_empty() {
            picks.push(incorrect_answer(&mut answers, false));
        }
        for i in picks {
            tally(&mut answers[i], r);
        }
    }
    out.insert("answers".into(), Value::Array(answers.into_iter().map(Value::Object).collect()));
    out
}

/// `Matching`
fn matching_metrics(q: &Obj, responses: &[Obj]) -> Result<Obj, Fallback> {
    let g = grades(responses);
    let matches_arr = q.get("matches").and_then(Value::as_array);
    let matches: Vec<&Obj> = matches_arr
        .map(|a| a.iter().filter_map(Value::as_object).collect())
        .unwrap_or_default();
    let match_ids: Vec<String> = matches.iter().map(|m| rto_s(m.get("match_id"))).collect();
    let answers = ans_list(q);
    let present_for = |r: &Obj, id: &str| match_ids.contains(&rto_s(r.get(&format!("answer_{id}"))));
    let ids: Vec<String> = answers.iter().map(|a| rto_s(a.get("id"))).collect();
    let mut out = Map::new();
    out.insert("correct".into(), correct_metric(&g));
    out.insert("partially_correct".into(), partial_metric(&g));
    out.insert("incorrect".into(), incorrect_metric(&g));
    out.insert("responses".into(), Value::from(responses.iter().filter(|r| ids.iter().any(|id| present_for(r, id))).count()));
    out.insert("answered".into(), Value::from(responses.iter().filter(|r| ids.iter().all(|id| present_for(r, id))).count()));
    let mut sets = parse_answers(q.get("answers"));
    for (set, a) in sets.iter_mut().zip(&answers) {
        let right = rto_s(a.get("match_id"));
        let mut opts: Vec<Obj> = matches
            .iter()
            .map(|m| build_answer(rto_s(m.get("match_id")), rto_s(m.get("text")), right == rto_s(m.get("match_id"))))
            .collect();
        let set_id = set.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        calculate_responses(responses, &mut opts, |r, o| by_id(o, &rto_s(r.get(&format!("answer_{set_id}")))), |_| false);
        set.insert("answers".into(), Value::Array(opts.into_iter().map(Value::Object).collect()));
    }
    out.insert("answer_sets".into(), Value::Array(sets.into_iter().map(Value::Object).collect()));
    Ok(out)
}

/// `sprintf("%.2f", value)`
fn fmt2(v: Option<&Value>) -> Result<String, Fallback> {
    let f = rto_f(v);
    Ok(format!("{f:.2}"))
}

fn num_of(v: Option<&Value>) -> Result<Num, Fallback> {
    Ok(v.and_then(Num::from_json).unwrap_or_else(|| Num::F(rto_f(v))))
}

/// `Numerical`
fn numerical_metrics(q: &Obj, responses: &[Obj]) -> Result<Obj, Fallback> {
    let g = grades(responses);
    let full = rto_f(q.get("points_possible"));
    let mut out = Map::new();
    out.insert("responses".into(), Value::from(responses.iter().filter(|r| present(r.get("text"))).count()));
    out.insert("full_credit".into(), Value::from(responses.iter().filter(|r| rto_f(r.get("points")) >= full).count()));
    out.insert("correct".into(), correct_metric(&g));
    out.insert("incorrect".into(), incorrect_metric(&g));
    let mut answers = parse_answers(q.get("answers"));
    for (stats, a) in answers.iter_mut().zip(ans_list(q)) {
        let kind = a.get("numerical_answer_type").and_then(Value::as_str);
        let (text, bounds) = match kind {
            Some("range_answer") => (
                format!("[{}..{}]", fmt2(a.get("start"))?, fmt2(a.get("end"))?),
                vec![float_json(rto_f(a.get("start"))), float_json(rto_f(a.get("end")))],
            ),
            Some("precision_answer") => {
                let (ap, pr) = (num_of(a.get("approximate"))?, num_of(a.get("precision"))?);
                (
                    format!("{} (with precision: {})", rto_s(a.get("approximate")), rto_s(a.get("precision"))),
                    vec![ap.sub(pr).json(), ap.add(pr).json()],
                )
            }
            _ => {
                let ex = num_of(a.get("exact"))?;
                let margin = Num::F(rto_f(a.get("margin")));
                (fmt2(a.get("exact"))?, vec![ex.sub(margin).json(), ex.add(margin).json()])
            }
        };
        stats.insert("text".into(), Value::String(text));
        stats.insert("value".into(), Value::Array(bounds));
        stats.insert("responses".into(), Value::from(0));
        stats.insert("margin".into(), float_json(rto_f(a.get("margin"))));
        stats.insert("is_range".into(), Value::Bool(kind == Some("range_answer")));
    }
    calculate_responses(responses, &mut answers, |r, set| by_id(set, &rto_s(r.get("answer_id"))), |r| present(r.get("text")));
    out.insert("answers".into(), Value::Array(answers.into_iter().map(Value::Object).collect()));
    Ok(out)
}

/// `CanvasQuizStatistics.analyze`, or `None` when no analyzer handles the type.
/// StudentAnalysis#stats_for_question falls back to QuizQuestion::Base#stats
/// for question types without a canvas_quiz_statistics analyzer.
fn legacy_stats(question: &Obj, responses: &[Obj]) -> Result<Obj, Fallback> {
    let mut stat = question.clone();
    let users: Vec<_> = responses.iter().map(|r| r.get("user_id").cloned().unwrap_or(Value::Null)).collect();
    let values: Vec<_> = responses.iter().map(|r| {
        let text = r.get("text").and_then(Value::as_str).unwrap_or_default();
        crate::stringex::strip_html_tags(text)
    }).collect();
    stat.insert("responses".into(), json!(responses.len()));
    stat.insert("response_values".into(), json!(values));
    stat.insert("unexpected_response_values".into(), json!([]));
    stat.insert("user_ids".into(), json!(users));
    let answers = stat.get_mut("answers").and_then(Value::as_array_mut)
        .ok_or_else(|| Fallback::raised("NoMethodError", "undefined method 'each' for quiz answers".into()))?;
    let mut matched = Vec::new();
    for answer in &mut *answers {
        if !answer.is_object() {
            return Err(Fallback::raised("TypeError", "invalid quiz answer".into()));
        }
        let mut ids = Vec::new();
        for (r, user) in responses.iter().zip(&users) {
            let md5 = r.get("text").and_then(Value::as_str).map(str::trim)
                .filter(|s| !s.is_empty()).map(|s| Value::String(md5_hex(s)));
            let id = &answer["id"];
            if id == r.get("answer_id").unwrap_or(&Value::Null) || id == md5.as_ref().unwrap_or(&Value::Null) {
                ids.push(user);
                matched.push(user);
            }
        }
        answer["responses"] = json!(ids.len());
        answer["user_ids"] = json!(ids);
    }
    if matched.len() < responses.len() {
        let missing: Vec<_> = users.iter().filter(|user| !matched.contains(user)).collect();
        answers.push(json!({
            "responses": responses.len() - matched.len(), "id": "none",
            "weight": 0, "text": "No Answer", "user_ids": missing,
        }));
    }
    Ok(stat)
}

fn analyze(q: &Obj, responses: &mut [Obj]) -> Result<Option<Obj>, Fallback> {
    let qt = q.get("question_type").and_then(Value::as_str).unwrap_or("");
    Ok(Some(match qt {
        "essay_question" => essay_metrics(q, responses, |r| present(r.get("text")), false)?,
        "file_upload_question" => essay_metrics(
            q,
            responses,
            |r| r.get("attachment_ids").and_then(Value::as_array).is_some_and(|a| a.iter().any(truthy)),
            false,
        )?,
        "calculated_question" => essay_metrics(q, responses, |r| present(r.get("text")), true)?,
        "multiple_choice_question" | "true_false_question" => {
            let mut out = Map::new();
            out.insert("responses".into(), Value::from(responses.iter().filter(|r| mc_located(q, r)).count()));
            out.insert("answers".into(), choice_answers(q, responses, |_| false));
            out
        }
        "short_answer_question" => {
            let mut out = Map::new();
            let sa_present = |r: &Obj| present(r.get("text")) || mc_located(q, r);
            out.insert("responses".into(), Value::from(responses.iter().filter(|r| sa_present(r)).count()));
            out.insert("answers".into(), choice_answers(q, responses, sa_present));
            out.insert("correct".into(), correct_metric(&grades(responses)));
            out
        }
        "fill_in_multiple_blanks_question" | "multiple_dropdowns_question" => fimb_metrics(q, responses),
        "multiple_answers_question" => multiple_answers_metrics(q, responses),
        "matching_question" => matching_metrics(q, responses)?,
        "numerical_question" => numerical_metrics(q, responses)?,
        _ => return Ok(None),
    }))
}

// ============================================================================
// Student analysis
// ============================================================================

pub(super) struct Stats<'a> {
    pub quiz: &'a QuizRow,
    pub course_id: i64,
    pub all_versions: bool,
    pub anonymous: bool,
    pub section_ids: Option<Vec<i64>>,
}

fn decode_array(raw: Option<&str>) -> Result<Option<Vec<Value>>, Fallback> {
    Ok(match decode_yaml_json(raw)? {
        Some(Value::Array(a)) => Some(a),
        _ => None,
    })
}

fn objs(v: Vec<Value>) -> Vec<Obj> {
    v.into_iter()
        .filter_map(|x| match x {
            Value::Object(o) => Some(o),
            _ => None,
        })
        .collect()
}

/// A completed attempt with Array `submission_data`, decoded.
struct Attempt {
    row: QuizSubmissionRow,
    quiz_data: Vec<Obj>,
    submission_data: Vec<Obj>,
}

/// `prep_submissions`: each quiz submission's attempts (all versions, or the kept one),
/// completed with Array `submission_data`, latest `updated_at` first.
async fn prep_submissions(
    pool: &canvas_db::PgPool,
    rows: Vec<QuizSubmissionRow>,
    all_versions: bool,
) -> Result<Vec<Attempt>, Fallback> {
    let mut subs: Vec<QuizSubmissionRow> = Vec::new();
    for qs in rows {
        if all_versions {
            subs.extend(load_submitted_attempts(pool, &qs).await?.into_iter().map(|(_, m)| m));
        } else if qs.score == qs.kept_score {
            subs.push(qs);
        } else {
            let kept = qs.kept_score;
            if let Some((_, m)) = load_submitted_attempts(pool, &qs).await?.into_iter().find(|(_, m)| m.score == kept) {
                subs.push(m);
            }
        }
    }
    let mut out = Vec::new();
    for row in subs {
        if !row.is_completed() {
            continue;
        }
        let Some(sd) = decode_array(row.submission_data.as_deref())? else {
            continue;
        };
        let qd = decode_array(row.quiz_data.as_deref())?.unwrap_or_default();
        out.push(Attempt { row, quiz_data: objs(qd), submission_data: objs(sd) });
    }
    out.sort_by_key(|a| a.row.updated_at);
    out.reverse();
    Ok(out)
}

fn quiz_questions(quiz: &QuizRow) -> Result<Vec<Obj>, Fallback> {
    let data = decode_array(quiz.quiz_data.as_deref())?.unwrap_or_default();
    let mut out = Vec::new();
    for q in objs(data) {
        match q.get("questions") {
            Some(Value::Array(qs)) => out.extend(objs(qs.clone())),
            Some(Value::Object(m)) => out.push(m.clone()),
            _ => out.push(q),
        }
    }
    Ok(out.into_iter().filter(|q| q.get("answers").is_some_and(truthy)).collect())
}

fn secs(a: crate::time_parse::WideTime, b: NaiveDateTime) -> f64 {
    (a.unix_nanos() - crate::time_parse::WideTime::from(b).unix_nanos()) as f64 / 1e9
}

/// `StudentAnalysis#generate(legacy: false, section_ids:)`
async fn student_analysis(pool: &canvas_db::PgPool, s: &Stats<'_>) -> Result<Obj, Fallback> {
    let quiz = s.quiz;
    let sections = s.section_ids.as_deref();
    let scope = qdb::statistics_quiz_submissions(pool, quiz.id, s.course_id, sections, false, false).await?;
    let logged_out = qdb::statistics_quiz_submissions(pool, quiz.id, s.course_id, sections, false, true).await?;
    let mut subs = prep_submissions(pool, scope, s.all_versions).await?;
    subs.extend(prep_submissions(pool, logged_out, s.all_versions).await?);

    let questions = quiz_questions(quiz)?;
    let quiz_points = current_points_possible(pool, quiz).await?.max(1.0);
    let user_ids: Vec<i64> = subs.iter().filter_map(|a| a.row.user_id).collect();
    let names: HashMap<i64, Option<String>> = qdb::user_names(pool, &user_ids).await?.into_iter().collect();

    let mut scores: Vec<(i64, i64)> = Vec::new();
    let mut temp_names: HashMap<String, String> = HashMap::new();
    let mut unique = 0i64;
    let mut seen: Vec<i64> = Vec::new();
    let (mut sum, mut sum_sq) = (Num::I(0), Num::I(0));
    let (mut max, mut min): (Option<f64>, Option<f64>) = (None, None);
    let (mut correct_cnt, mut incorrect_cnt) = (0usize, 0usize);
    let mut total_duration = Num::I(0);
    let mut questions_hash: Vec<(Value, Obj)> = Vec::new();
    for (index, sub) in subs.iter().enumerate() {
        let r = &sub.row;
        if r.user_id.is_none() {
            let code = r.temporary_user_code.clone().unwrap_or_default();
            temp_names.insert(code, format!("Logged Out User {}", index + 1));
        }
        if !seen.contains(&r.id) {
            let percentile = (r.score.unwrap_or(0.0) / quiz_points * 100.0).round() as i64;
            unique += 1;
            match scores.iter_mut().find(|(p, _)| *p == percentile) {
                Some(e) => e.1 += 1,
                None => scores.push((percentile, 1)),
            }
            seen.push(r.id);
        }
        let score = r.score.unwrap_or(0.0);
        sum = sum.add(Num::F(score));
        sum_sq = sum_sq.add(Num::F(score * score));
        if max.is_none() || min.is_none() {
            max = Some(score);
            min = Some(score);
        } else if score > max.unwrap_or(score) {
            max = Some(score);
        } else if score < min.unwrap_or(score) {
            min = Some(score);
        }
        correct_cnt += sub.submission_data.iter().filter(|a| a.get("correct") == Some(&Value::Bool(true))).count();
        incorrect_cnt += sub.submission_data.iter().filter(|a| a.get("correct") == Some(&Value::Bool(false))).count();
        total_duration = match (r.finished_at, r.started_at) {
            (Some(f), Some(st)) => total_duration.add(Num::F(secs(f, st))),
            _ => total_duration.add(Num::I(30)),
        };
        for q in &sub.quiz_data {
            let id = q.get("id").cloned().unwrap_or(Value::Null);
            if !questions_hash.iter().any(|(k, _)| *k == id) {
                questions_hash.push((id, q.clone()));
            }
        }
    }
    let n = subs.len();
    let mean = (n > 0).then(|| sum.f() / n as f64);
    let stdev = mean.map(|m| {
        let var = sum_sq.f() / n as f64 - m * m;
        if var > 0.0 { var.sqrt() } else { 0.0 }
    });

    let anonymous_survey = quiz.is_survey() && quiz.anonymous_submissions;
    let mut responses_for: Vec<(Value, Vec<Obj>)> = Vec::new();
    for sub in &subs {
        for a in &sub.submission_data {
            let mut a = a.clone();
            if !anonymous_survey {
                let (uid, uname) = match sub.row.user_id {
                    Some(u) => (Value::from(u), names.get(&u).cloned().flatten().map_or(Value::Null, Value::String)),
                    None => {
                        let code = sub.row.temporary_user_code.clone().unwrap_or_default();
                        let name = temp_names.get(&code).cloned().map_or(Value::Null, Value::String);
                        (Value::String(code), name)
                    }
                };
                a.insert("user_id".into(), uid);
                a.insert("user_name".into(), uname);
            }
            let qid = a.get("question_id").cloned().unwrap_or(Value::Null);
            match responses_for.iter_mut().find(|(k, _)| *k == qid) {
                Some(e) => e.1.push(a),
                None => responses_for.push((qid, vec![a])),
            }
        }
    }

    let mut question_stats = Vec::new();
    for (id, sub_q) in &questions_hash {
        let obj = questions.iter().find(|q| q.get("id") == Some(id)).unwrap_or(sub_q);
        if !obj.get("answers").is_some_and(truthy)
            || obj.get("question_type").and_then(Value::as_str) == Some("text_only_question")
        {
            continue;
        }
        let oid = obj.get("id").cloned().unwrap_or(Value::Null);
        let mut responses = responses_for
            .iter()
            .find(|(k, _)| *k == oid)
            .map(|(_, r)| r.clone())
            .unwrap_or_default();
        let mut stat = if let Some(analysis) = analyze(obj, &mut responses)? {
            let mut stat = Map::new();
            for k in ["id", "question_type", "question_text", "position"] {
                if let Some(v) = obj.get(k) {
                    stat.insert(k.into(), v.clone());
                }
            }
            stat.extend(analysis);
            stat
        } else {
            legacy_stats(obj, &responses)?
        };
        if s.anonymous {
            if let Some(Value::Array(ans)) = stat.get_mut("answers") {
                for a in ans.iter_mut().filter_map(Value::as_object_mut) {
                    a.remove("user_names");
                }
            }
        }
        question_stats.push(Value::Object(stat));
    }

    let mut out = Map::new();
    out.insert("questions".into(), Value::Array(question_stats));
    out.insert("multiple_attempts_exist".into(), Value::Bool(subs.iter().any(|a| a.row.attempt.unwrap_or(0) > 1)));
    let mut sub_stats = Map::new();
    let mut sc = Map::new();
    for (p, c) in scores {
        sc.insert(p.to_string(), Value::from(c));
    }
    sub_stats.insert("scores".into(), Value::Object(sc));
    sub_stats.insert("score_average".into(), mean.map_or(Value::Null, float_json));
    sub_stats.insert("score_high".into(), max.map_or(Value::Null, float_json));
    sub_stats.insert("score_low".into(), min.map_or(Value::Null, float_json));
    sub_stats.insert("score_stdev".into(), stdev.map_or(Value::Null, float_json));
    if n == 0 {
        // `a = b = c = 0` assigns right to left
        for k in ["duration_average", "incorrect_count_average", "correct_count_average"] {
            sub_stats.insert(k.into(), Value::from(0));
        }
    } else {
        let avg = |x: f64| float_json(x / n as f64);
        sub_stats.insert("correct_count_average".into(), avg(correct_cnt as f64));
        sub_stats.insert("incorrect_count_average".into(), avg(incorrect_cnt as f64));
        sub_stats.insert("duration_average".into(), avg(total_duration.f()));
    }
    sub_stats.insert("unique_count".into(), Value::from(unique));
    out.insert("submission_statistics".into(), Value::Object(sub_stats));
    Ok(out)
}

/// `Quizzes::Quiz#current_points_possible` (`count_points_possible(root_entries)`).
async fn current_points_possible(pool: &canvas_db::PgPool, quiz: &QuizRow) -> Result<f64, Fallback> {
    let groups = qdb::list_quiz_groups(pool, quiz.id).await?;
    let qs = qdb::list_active_quiz_questions(pool, quiz.id).await?;
    let ungrouped: Vec<_> = qs.iter().filter(|q| q.quiz_group_id.is_none()).collect();
    if groups.is_empty() && ungrouped.is_empty() {
        if let Some(aid) = quiz.assignment_id {
            return Ok(qdb::assignment_muted_points(pool, aid).await?.1.unwrap_or(0.0));
        }
    }
    let mut total = 0.0;
    for g in &groups {
        total += g.pick_count.unwrap_or(0) as f64 * g.question_points.unwrap_or(0.0);
    }
    for q in ungrouped {
        let Some(Value::Object(d)) = decode_yaml_json(q.question_data.as_deref())? else {
            continue;
        };
        if d.get("unsupported").is_some_and(truthy) {
            continue;
        }
        total += rto_f(d.get("points_possible"));
    }
    Ok(total)
}

// ============================================================================
// Item analysis
// ============================================================================

struct Item {
    question: Obj,
    answers: Vec<Value>,
    respondent_ids: Vec<i64>,
    respondent_map: Vec<(Value, Vec<i64>)>,
    scores: Vec<Num>,
}

fn intersect(a: &[i64], b: &[i64]) -> Vec<i64> {
    let mut out: Vec<i64> = Vec::new();
    for x in a {
        if b.contains(x) && !out.contains(x) {
            out.push(*x);
        }
    }
    out
}

fn minus(a: &[i64], b: &[i64]) -> Vec<i64> {
    a.iter().copied().filter(|x| !b.contains(x)).collect()
}

struct Summary {
    items: Vec<Item>,
    respondent_scores: Vec<(i64, f64)>,
    buckets: Vec<(&'static str, Vec<i64>)>,
}

impl Summary {
    fn bucket(&self, name: &str) -> &[i64] {
        self.buckets.iter().find(|(n, _)| *n == name).map_or(&[], |(_, v)| v.as_slice())
    }

    fn scores_for(&self, ids: &[i64]) -> Vec<f64> {
        // `@respondent_scores.slice(*ids).values`
        let mut out = Vec::new();
        let mut seen: Vec<i64> = Vec::new();
        for id in ids {
            if seen.contains(id) {
                continue;
            }
            if let Some((_, s)) = self.respondent_scores.iter().find(|(r, _)| r == id) {
                out.push(*s);
                seen.push(*id);
            }
        }
        out
    }

    fn mean_score_for(&self, ids: &[i64]) -> Option<f64> {
        if ids.is_empty() {
            return None;
        }
        Some(rsum(self.scores_for(ids).into_iter().map(Num::F)).f() * 1.0 / ids.len() as f64)
    }

    fn variance_all(&self) -> Num {
        simple_variance(&self.respondent_scores.iter().map(|(_, s)| Num::F(*s)).collect::<Vec<_>>())
    }

    fn standard_deviation(&self, ids: &[i64]) -> f64 {
        let v: Vec<Num> = self.scores_for(ids).into_iter().map(Num::F).collect();
        simple_variance(&v).f().sqrt()
    }

    fn alpha(&self) -> Option<f64> {
        let size = self.items.len();
        let variance = self.variance_all();
        if size > 1 && !variance.is_zero() {
            let vsum = rsum(self.items.iter().map(Item::variance));
            Some(size as f64 / (size as f64 - 1.0) * (1.0 - vsum.f() / variance.f()))
        } else {
            None
        }
    }
}

impl Item {
    fn variance(&self) -> Num {
        simple_variance(&self.scores)
    }

    fn correct_answer(&self) -> Option<&Value> {
        self.answers.first()
    }

    fn by_answer(&self, answer: &Value) -> Vec<i64> {
        self.respondent_map.iter().find(|(k, _)| k == answer).map(|(_, v)| v.clone()).unwrap_or_default()
    }

    fn respondents_for(&self, s: &Summary, filter: &str) -> Vec<i64> {
        let correct = self.correct_answer().map(|a| self.by_answer(a)).unwrap_or_default();
        match filter {
            "correct" => correct,
            "incorrect" => minus(&self.respondent_ids, &correct),
            bucket => intersect(&self.respondent_ids, s.bucket(bucket)),
        }
    }

    fn num_respondents(&self, s: &Summary, filters: &[&str]) -> usize {
        let mut r = self.respondent_ids.clone();
        for f in filters {
            r = intersect(&r, &self.respondents_for(s, f));
        }
        r.len()
    }

    fn ratio(&self, these: usize) -> Num {
        let ratio = these as f64 / self.respondent_ids.len() as f64;
        if ratio.is_nan() { Num::I(0) } else { Num::F(ratio) }
    }

    fn point_biserial_for(&self, s: &Summary, answer: &Value) -> Value {
        let these = self.by_answer(answer);
        let others = minus(&self.respondent_ids, &these);
        let (Some(mean), Some(mean_other)) = (s.mean_score_for(&these), s.mean_score_for(&others)) else {
            return Value::Null;
        };
        let ratio = self.ratio(these.len()).f();
        let sd = s.standard_deviation(&self.respondent_ids);
        let resp = (mean - mean_other) / sd * (ratio * (1.0 - ratio)).sqrt();
        float_json(resp)
    }
}

/// `ItemAnalysis::Summary.new(quiz, {}, section_ids:)`
async fn item_summary(pool: &canvas_db::PgPool, s: &Stats<'_>) -> Result<Summary, Fallback> {
    let rows = qdb::statistics_quiz_submissions(pool, s.quiz.id, s.course_id, s.section_ids.as_deref(), true, false).await?;
    let mut items: Vec<Item> = Vec::new();
    let mut respondent_scores: Vec<(i64, f64)> = Vec::new();
    for qs in rows {
        let Some((_, attempt)) = load_submitted_attempts(pool, &qs).await?.into_iter().next() else {
            continue;
        };
        let uid = attempt.user_id.unwrap_or(0);
        let score = attempt.score.unwrap_or(0.0);
        match respondent_scores.iter_mut().find(|(u, _)| *u == uid) {
            Some(e) => e.1 = score,
            None => respondent_scores.push((uid, score)),
        }
        let quiz_data = objs(decode_array(attempt.quiz_data.as_deref())?.unwrap_or_default());
        let sdata = decode_yaml_json(attempt.submission_data.as_deref())?;
        let sdata = match sdata {
            Some(Value::Array(a)) => a,
            None | Some(Value::Null) => vec![],
            Some(_) => return Err(Fallback::nil_method("[]")),
        };
        for (i, question) in quiz_data.into_iter().enumerate() {
            let qt = question.get("question_type").and_then(Value::as_str).unwrap_or("");
            if !matches!(qt, "multiple_choice_question" | "true_false_question") {
                continue;
            }
            let id = question.get("id").cloned().unwrap_or(Value::Null);
            let pos = match items.iter().position(|it| it.question.get("id") == Some(&id)) {
                Some(p) => p,
                None => {
                    let mut ans: Vec<(f64, usize, Value)> = Vec::new();
                    for (j, a) in ans_list(&question).into_iter().enumerate() {
                        let w = rto_f(a.get("weight"));
                        ans.push((-w, j, a.get("id").cloned().unwrap_or(Value::Null)));
                    }
                    ans.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
                    items.push(Item {
                        question,
                        answers: ans.into_iter().map(|(_, _, id)| id).collect(),
                        respondent_ids: vec![],
                        respondent_map: vec![],
                        scores: vec![],
                    });
                    items.len() - 1
                }
            };
            let item = &mut items[pos];
            let Some(Value::Object(answer)) = sdata.get(i) else {
                return Err(Fallback::nil_method("[]"));
            };
            let Some(answer_id) = answer.get("answer_id").filter(|v| truthy(v)).cloned() else {
                continue;
            };
            let correct = item.answers.first().is_some_and(|f| req(&answer_id, f));
            let pp = item.question.get("points_possible").and_then(Num::from_json).unwrap_or(Num::I(0));
            item.scores.push(if correct { pp } else { Num::I(0) });
            item.respondent_ids.push(uid);
            match item.respondent_map.iter_mut().find(|(k, _)| *k == answer_id) {
                Some(e) => e.1.push(uid),
                None => item.respondent_map.push((answer_id, vec![uid])),
            }
        }
    }
    // `buckets`: respondents ranked by score
    let mut ranked = respondent_scores.clone();
    ranked.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    let mut buckets = Vec::new();
    let mut previous_floor = ranked.len();
    for (name, cutoff) in [("top", 0.73f64), ("middle", 0.27), ("bottom", 0.0)] {
        let mut floor = (cutoff * ranked.len() as f64).round() as usize;
        let floor_score = ranked.get(floor).map(|r| r.1);
        while floor > 0 && Some(ranked[floor - 1].1) == floor_score {
            floor -= 1;
        }
        buckets.push((name, ranked.get(floor..previous_floor).unwrap_or(&[]).iter().map(|r| r.0).collect()));
        previous_floor = floor;
    }
    Ok(Summary { items, respondent_scores, buckets })
}

/// `ItemAnalysis#generate`, keyed by question id.
fn item_analysis(s: &Summary) -> Vec<(String, Obj)> {
    let alpha = s.alpha();
    s.items
        .iter()
        .map(|item| {
            let n = |f: &[&str]| Value::from(item.num_respondents(s, f));
            let mut m = Map::new();
            m.insert("answered_student_count".into(), n(&[]));
            m.insert("top_student_count".into(), n(&["top"]));
            m.insert("middle_student_count".into(), n(&["middle"]));
            m.insert("bottom_student_count".into(), n(&["bottom"]));
            m.insert("correct_student_count".into(), n(&["correct"]));
            m.insert("incorrect_student_count".into(), n(&["incorrect"]));
            let correct_ratio = item.ratio(item.respondents_for(s, "correct").len());
            m.insert("correct_student_ratio".into(), correct_ratio.json());
            m.insert("incorrect_student_ratio".into(), item.ratio(item.respondents_for(s, "incorrect").len()).json());
            m.insert("correct_top_student_count".into(), n(&["top", "correct"]));
            m.insert("correct_middle_student_count".into(), n(&["middle", "correct"]));
            m.insert("correct_bottom_student_count".into(), n(&["bottom", "correct"]));
            let variance = item.variance();
            m.insert("variance".into(), variance.json());
            m.insert("stdev".into(), float_json(variance.f().sqrt()));
            m.insert("difficulty_index".into(), correct_ratio.json());
            m.insert("alpha".into(), alpha.map_or(Value::Null, float_json));
            let pbs: Vec<Value> = item
                .answers
                .iter()
                .enumerate()
                .map(|(i, a)| {
                    json!({
                        "answer_id": a,
                        "point_biserial": item.point_biserial_for(s, a),
                        "correct": i == 0,
                        "distractor": i != 0,
                    })
                })
                .collect();
            m.insert("point_biserials".into(), Value::Array(pbs));
            (rto_s(item.question.get("id")), m)
        })
        .collect()
}

/// The student analysis report and the item analysis merged per question
/// (`QuizStatisticsSerializer#question_statistics` and `#submission_statistics`).
pub(super) async fn generate(pool: &canvas_db::PgPool, s: &Stats<'_>) -> Result<(Value, Value, Value), Fallback> {
    let mut report = student_analysis(pool, s).await?;
    let summary = item_summary(pool, s).await?;
    let items = item_analysis(&summary);
    let mut questions = match report.remove("questions") {
        Some(Value::Array(q)) => q,
        _ => vec![],
    };
    for q in questions.iter_mut().filter_map(Value::as_object_mut) {
        let id = rto_s(q.get("id"));
        q.insert("id".into(), Value::String(id.clone()));
        if let Some((_, item)) = items.iter().find(|(qid, _)| *qid == id) {
            q.extend(item.clone());
        }
    }
    Ok((
        Value::Array(questions),
        report.remove("submission_statistics").unwrap_or(Value::Null),
        report.remove("multiple_attempts_exist").unwrap_or(Value::Bool(false)),
    ))
}

mod csv;
pub use csv::{CsvStudent, statistics_csv};
