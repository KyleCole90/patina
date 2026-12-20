//! Audit exports use pure-Rust Classic Quiz answer deserializers matching
//! `app/models/quizzes/quiz_question/answer_serializers/*.rb`.
use crate::Result;
use canvas_core::yaml::{self, Value as YamlValue};
use md5::{Digest, Md5};
use serde_json::{Map, Value as JsonValue, json};
use sqlx::PgPool;
use std::{
    collections::{HashMap, HashSet},
    fs,
    time::Instant,
};

fn yaml_to_string(v: &YamlValue) -> Option<String> {
    match v {
        YamlValue::Str(s) | YamlValue::Symbol(s) => Some(s.clone()),
        YamlValue::Int(n) => Some(n.to_string()),
        YamlValue::BigInt(n) => Some(n.to_string()),
        YamlValue::Float(f) => Some(f.to_string()),
        YamlValue::Bool(b) => Some(b.to_string()),
        YamlValue::BigDecimal(dump) => Some(bigdecimal_dump_to_f_string(dump).unwrap_or_default()),
        _ => None,
    }
}

fn is_blank(v: &YamlValue) -> bool {
    match v {
        YamlValue::Nil | YamlValue::Bool(false) => true,
        YamlValue::Str(s) | YamlValue::Symbol(s) => s.chars().all(char::is_whitespace),
        YamlValue::Array(items) => items.is_empty(),
        YamlValue::Hash(entries) | YamlValue::HashWithIndifferentAccess(entries) => {
            entries.is_empty()
        }
        _ => false,
    }
}

/// Format a decimal string the way Ruby's `BigDecimal(raw).as_json` (`to_s("F")`) does.
/// Invalid input falls back to `"0.0"`, matching `Util.to_decimal`.
fn ruby_bigdecimal_to_f_string(raw: &str) -> String {
    parse_ruby_decimal_to_f(raw).unwrap_or_else(|| "0.0".into())
}

fn bigdecimal_dump_to_f_string(dump: &str) -> Option<String> {
    let (_, body) = dump.split_once(':')?;
    if matches!(body, "Infinity" | "-Infinity" | "NaN") {
        return None;
    }
    Some(parse_ruby_decimal_to_f(body).unwrap_or_else(|| "0.0".into()))
}

fn parse_ruby_decimal_to_f(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut neg = false;
    if bytes[i] == b'-' {
        neg = true;
        i += 1;
    } else if bytes[i] == b'+' {
        i += 1;
    }
    let mut digits = String::new();
    let mut frac_digits: i64 = 0;
    let mut seen_dot = false;
    let mut seen_digit = false;
    let mut prev_underscore = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_digit() {
            digits.push(b as char);
            seen_digit = true;
            prev_underscore = false;
            if seen_dot {
                frac_digits += 1;
            }
            i += 1;
        } else if b == b'.' && !seen_dot {
            if prev_underscore {
                return None;
            }
            seen_dot = true;
            i += 1;
        } else if b == b'_' && seen_digit && !prev_underscore {
            prev_underscore = true;
            i += 1;
        } else if matches!(b, b'e' | b'E' | b'd' | b'D') {
            if prev_underscore {
                return None;
            }
            i += 1;
            break;
        } else {
            return None;
        }
    }
    if !seen_digit || prev_underscore {
        return None;
    }
    let mut exp: i64 = 0;
    if i < bytes.len() {
        let mut exp_neg = false;
        if bytes[i] == b'-' {
            exp_neg = true;
            i += 1;
        } else if bytes[i] == b'+' {
            i += 1;
        }
        let exp_start = i;
        while i < bytes.len() {
            if bytes[i].is_ascii_digit() {
                exp = exp.checked_mul(10)?.checked_add(i64::from(bytes[i] - b'0'))?;
                i += 1;
            } else {
                return None;
            }
        }
        if i == exp_start {
            return None;
        }
        if exp_neg {
            exp = -exp;
        }
    }

    // Position of decimal point relative to the start of `digits`.
    let mut point = (digits.len() as i64) - frac_digits + exp;
    let trimmed_start = digits.trim_start_matches('0');
    let leading_zeros = (digits.len() - trimmed_start.len()) as i64;
    point -= leading_zeros;
    let sig = trimmed_start.trim_end_matches('0');
    if sig.is_empty() {
        return Some(if neg { "-0.0".into() } else { "0.0".into() });
    }
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    if point <= 0 {
        out.push_str("0.");
        for _ in 0..(-point) {
            out.push('0');
        }
        out.push_str(sig);
    } else if (point as usize) >= sig.len() {
        out.push_str(sig);
        for _ in 0..((point as usize) - sig.len()) {
            out.push('0');
        }
        out.push_str(".0");
    } else {
        let split = point as usize;
        out.push_str(&sig[..split]);
        out.push('.');
        out.push_str(&sig[split..]);
    }
    Some(out)
}

fn yaml_to_json(v: &YamlValue) -> JsonValue {
    match v {
        YamlValue::Nil => JsonValue::Null,
        YamlValue::Bool(b) => JsonValue::Bool(*b),
        YamlValue::Int(n) => JsonValue::Number((*n).into()),
        YamlValue::BigInt(n) => JsonValue::Number(n.number()),
        YamlValue::Float(f) => serde_json::Number::from_f64(*f)
            .map(JsonValue::Number)
            .unwrap_or(JsonValue::Null),
        YamlValue::BigDecimal(dump) => bigdecimal_dump_to_f_string(dump)
            .map_or(JsonValue::Null, |s| decimal_json(&s)),
        YamlValue::Str(s) | YamlValue::Symbol(s) => JsonValue::String(s.clone()),
        YamlValue::Binary(bytes) => JsonValue::String(String::from_utf8_lossy(bytes).into_owned()),
        YamlValue::Date(d) => JsonValue::String(format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)),
        YamlValue::Time(t) | YamlValue::DateTime(t) => JsonValue::String(format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            t.year, t.month, t.day, t.hour, t.min, t.sec
        )),
        YamlValue::Array(items) => JsonValue::Array(items.iter().map(yaml_to_json).collect()),
        YamlValue::Hash(entries) | YamlValue::HashWithIndifferentAccess(entries) => {
            let mut map = Map::new();
            for (k, val) in entries {
                let key = yaml_to_string(k).unwrap_or_default();
                map.insert(key, yaml_to_json(val));
            }
            JsonValue::Object(map)
        }
        YamlValue::Object { ivars, .. } => {
            let mut map = Map::new();
            for (k, val) in ivars {
                let key = yaml_to_string(k).unwrap_or_default();
                map.insert(key, yaml_to_json(val));
            }
            JsonValue::Object(map)
        }
    }
}

/// `Canvas::Plugin.value_to_boolean(flag)`
fn value_to_boolean(v: Option<&YamlValue>) -> bool {
    let Some(val) = v else {
        return false;
    };
    match val {
        YamlValue::Bool(b) => *b,
        YamlValue::Str(s) | YamlValue::Symbol(s) => {
            let lower = s.to_ascii_lowercase();
            if matches!(lower.as_str(), "yes" | "y" | "true" | "t" | "on" | "1") {
                return true;
            }
            if matches!(lower.as_str(), "no" | "n" | "false" | "f" | "off" | "0") {
                return false;
            }
            ruby_to_i(s) != 0
        }
        YamlValue::Int(n) => *n != 0,
        YamlValue::Nil => false,
        _ => false,
    }
}

fn ruby_to_i(s: &str) -> i64 {
    let trimmed = s.trim_start();
    let mut chars = trimmed.chars().peekable();
    let mut neg = false;
    if let Some(&c) = chars.peek()
        && (c == '-' || c == '+')
    {
        neg = c == '-';
        chars.next();
    }
    let mut num = String::new();
    for c in chars {
        if c.is_ascii_digit() {
            num.push(c);
        } else {
            break;
        }
    }
    if num.is_empty() {
        return 0;
    }
    let parsed = num.parse::<i64>().unwrap_or(0);
    if neg { -parsed } else { parsed }
}

/// `AssessmentQuestion.variable_id(blank)`
fn variable_id(blank: &str) -> String {
    format!("{:x}", Md5::digest(format!("dropdown,{blank},instructure-key")))
}

fn question_id_from_key(key: &str) -> Option<&str> {
    let rest = key.strip_prefix("question_")?;
    let end = rest
        .bytes()
        .take_while(|b| b.is_ascii_digit())
        .count();
    if end == 0 {
        None
    } else {
        Some(&rest[..end])
    }
}

/// Rails reads answer records as `record[:key]` after `qq.symbolize_keys`. For an HWIA
/// question that deep-converts nested hashes to string-keyed plain hashes, so nothing
/// matches; under a plain-hash question only symbol keys (or nested HWIA) match.
/// A miss is Ruby `nil`, which the serializers stringify to "".
fn record_field<'a>(rec: &'a YamlValue, key: &str, question_hwia: bool) -> Option<&'a YamlValue> {
    match rec {
        _ if question_hwia => None,
        YamlValue::Hash(entries) => entries.iter().find_map(|(k, v)| match k {
            YamlValue::Symbol(s) if s == key => Some(v),
            _ => None,
        }),
        YamlValue::HashWithIndifferentAccess(_) => rec.get(key),
        _ => None,
    }
}

/// Canvas encodes BigDecimal as `to_f` (config/initializers/json.rb).
fn decimal_json(fixed: &str) -> JsonValue {
    fixed
        .parse::<f64>()
        .ok()
        .and_then(serde_json::Number::from_f64)
        .map_or(JsonValue::Null, JsonValue::Number)
}

/// Ruby `Float#to_s`, which the JSON generator emits for floats.
fn ruby_float_to_s(v: f64) -> String {
    if v == 0.0 {
        return if v.is_sign_negative() { "-0.0" } else { "0.0" }.into();
    }
    let sci = format!("{:e}", v.abs());
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let decpt = exp + 1;
    let body = if (1..=16).contains(&decpt) {
        let d = decpt as usize;
        if digits.len() <= d {
            format!("{digits}{}.0", "0".repeat(d - digits.len()))
        } else {
            format!("{}.{}", &digits[..d], &digits[d..])
        }
    } else if (-3..=0).contains(&decpt) {
        format!("0.{}{digits}", "0".repeat((-decpt) as usize))
    } else {
        let rest = if digits.len() > 1 { &digits[1..] } else { "0" };
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{}.{rest}e{sign}{:02}", &digits[..1], exp.abs())
    };
    if v < 0.0 { format!("-{body}") } else { body }
}

/// ActiveSupport `to_json`: HTML-safe string escapes and Ruby float formatting.
fn to_rails_json(v: &JsonValue, out: &mut String) {
    match v {
        JsonValue::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() => out.push_str(&ruby_float_to_s(f)),
            _ => out.push_str(&n.to_string()),
        },
        JsonValue::String(s) => {
            let quoted = JsonValue::String(s.clone()).to_string();
            for c in quoted.chars() {
                match c {
                    '<' => out.push_str("\\u003c"),
                    '>' => out.push_str("\\u003e"),
                    '&' => out.push_str("\\u0026"),
                    '\u{2028}' => out.push_str("\\u2028"),
                    '\u{2029}' => out.push_str("\\u2029"),
                    c => out.push(c),
                }
            }
        }
        JsonValue::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                to_rails_json(item, out);
            }
            out.push(']');
        }
        JsonValue::Object(map) => {
            out.push('{');
            for (i, (k, val)) in map.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                to_rails_json(&JsonValue::String(k.clone()), out);
                out.push(':');
                to_rails_json(val, out);
            }
            out.push('}');
        }
        other => out.push_str(&other.to_string()),
    }
}

fn deserialize_answer_full(
    question: &YamlValue,
    qid: &str,
    answers_map: &HashMap<String, &YamlValue>,
) -> JsonValue {
    let qtype = question
        .get("question_type")
        .and_then(yaml_to_string)
        .unwrap_or_default();
    let normalized = qtype.strip_suffix("_question").unwrap_or(&qtype);
    let qkey = format!("question_{qid}");
    let question_hwia = matches!(question, YamlValue::HashWithIndifferentAccess(_));
    let field = |rec: &YamlValue, key: &str| -> String {
        record_field(rec, key, question_hwia)
            .and_then(yaml_to_string)
            .unwrap_or_default()
    };
    let q_answers = question
        .get("answers")
        .and_then(|v| match v {
            YamlValue::Array(items) => Some(items.as_slice()),
            _ => None,
        })
        .unwrap_or(&[]);

    match normalized {
        "multiple_choice" | "true_false" => answers_map
            .get(&qkey)
            .map(|v| yaml_to_json(v))
            .unwrap_or(JsonValue::Null),
        "short_answer" | "essay" => match answers_map.get(&qkey) {
            Some(v) if !is_blank(v) => yaml_to_json(v),
            _ => JsonValue::Null,
        },
        "numerical" | "calculated" => match answers_map.get(&qkey) {
            Some(v) if !is_blank(v) => match v {
                YamlValue::Str(s) => {
                    let cleaned = s.replace(',', "");
                    decimal_json(&ruby_bigdecimal_to_f_string(&cleaned))
                }
                other => yaml_to_json(other),
            },
            _ => JsonValue::Null,
        },
        "file_upload" => match answers_map.get(&qkey) {
            Some(YamlValue::Array(items)) => items
                .iter()
                .find(|item| !is_blank(item))
                .map(yaml_to_json)
                .unwrap_or(JsonValue::Null),
            Some(v) if !is_blank(v) => yaml_to_json(v),
            _ => JsonValue::Null,
        },
        "multiple_answers" => {
            let mut out = Vec::new();
            for rec in q_answers {
                let aid = field(rec, "id");
                let key = format!("{qkey}_answer_{aid}");
                if value_to_boolean(answers_map.get(&key).copied()) {
                    out.push(JsonValue::String(aid));
                }
            }
            JsonValue::Array(out)
        }
        "fill_in_multiple_blanks" | "multiple_dropdowns" => {
            let mut out = Map::new();
            for rec in q_answers {
                let blank = field(rec, "blank_id");
                let key = format!("{qkey}_{}", variable_id(&blank));
                let val = match answers_map.get(&key) {
                    Some(v) if !is_blank(v) => yaml_to_json(v),
                    _ => JsonValue::Null,
                };
                out.insert(blank, val);
            }
            JsonValue::Object(out)
        }
        "matching" => {
            let mut out = Vec::new();
            for rec in q_answers {
                let aid = field(rec, "id");
                let key = format!("{qkey}_answer_{aid}");
                let match_id = match answers_map.get(&key) {
                    Some(v) if !is_blank(v) => yaml_to_json(v),
                    _ => JsonValue::Null,
                };
                let mut item = Map::new();
                item.insert("answer_id".into(), JsonValue::String(aid));
                item.insert("match_id".into(), match_id);
                out.push(JsonValue::Object(item));
            }
            JsonValue::Array(out)
        }
        // text_only and unknown serializers return nil
        _ => JsonValue::Null,
    }
}

fn extract_events(quiz_yaml: &str, snapshots: &[(i64, String, String)]) -> Result<Vec<JsonValue>> {
    let questions = if quiz_yaml.trim().is_empty() {
        Vec::new()
    } else {
        match yaml::decode(quiz_yaml).map_err(|e| format!("unable to decode quiz_data: {e}"))? {
            YamlValue::Array(items) => items,
            YamlValue::Nil => Vec::new(),
            _ => return Err("unexpected quiz_data format".into()),
        }
    };

    let mut events = Vec::new();
    for (sub_id, created_at, data_yaml) in snapshots {
        let decoded = yaml::decode(data_yaml)
            .map_err(|e| format!("unable to decode snapshot data: {e}"))?;
        let entries = decoded
            .as_hash()
            .ok_or("snapshot data must be a YAML mapping")?;
        let mut answers_map: HashMap<String, &YamlValue> = HashMap::with_capacity(entries.len());
        let mut question_ids: HashSet<String> = HashSet::new();
        for (k, v) in entries {
            if let Some(ks) = yaml_to_string(k) {
                if let Some(qid) = question_id_from_key(&ks) {
                    question_ids.insert(qid.to_owned());
                }
                answers_map.insert(ks, v);
            }
        }

        let mut values = Vec::new();
        for question in &questions {
            // Rails filters with `qq["id"]`, which a plain Hash answers only for a string key.
            let id = match question {
                YamlValue::Hash(entries) => entries.iter().find_map(|(k, v)| match k {
                    YamlValue::Str(s) if s == "id" => Some(v),
                    _ => None,
                }),
                _ => question.get("id"),
            };
            let Some(qid) = id.and_then(yaml_to_string) else {
                continue;
            };
            if !question_ids.contains(&qid) {
                continue;
            }
            let answer = deserialize_answer_full(question, &qid, &answers_map);
            let mut record = Map::new();
            record.insert("quiz_question_id".into(), JsonValue::String(qid));
            record.insert("answer".into(), answer);
            values.push(JsonValue::Object(record));
        }

        if values.is_empty() {
            continue;
        }

        let attempt = match answers_map.get("attempt") {
            Some(YamlValue::Int(n)) => JsonValue::Number((*n).into()),
            Some(YamlValue::Str(s)) if !s.trim().is_empty() => JsonValue::Number(ruby_to_i(s).into()),
            Some(YamlValue::Float(f)) => JsonValue::Number((*f as i64).into()),
            _ => JsonValue::Null,
        };

        let mut event = Map::new();
        event.insert("id".into(), JsonValue::Null);
        event.insert("attempt".into(), attempt);
        event.insert("event_type".into(), json!("question_answered"));
        event.insert("quiz_submission_id".into(), json!(*sub_id));
        event.insert("event_data".into(), JsonValue::Array(values));
        event.insert("created_at".into(), JsonValue::String(created_at.clone()));
        event.insert("client_timestamp".into(), JsonValue::Null);
        event.insert("root_account_id".into(), JsonValue::Null);
        events.push(JsonValue::Object(event));
    }

    Ok(events)
}

pub async fn dump(pool: &PgPool, args: &str) -> Result<()> {
    let (raw, path) = args
        .split_once(',')
        .filter(|(_, p)| !p.is_empty())
        .ok_or("Missing path to output file.")?;
    let line = "*".repeat(80);
    println!(
        "{line}\n{}\nExtracting events from snapshots of quiz submission {raw}...",
        "-".repeat(80)
    );
    let start = Instant::now();
    let id = raw.parse::<i64>()?;
    let (attempt, quiz): (Option<i32>, Option<String>) =
        sqlx::query_as("SELECT attempt,quiz_data FROM quiz_submissions WHERE id=$1")
            .bind(id)
            .fetch_one(pool)
            .await?;
    let rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT quiz_submission_id,to_char(created_at,'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'),data
         FROM quiz_submission_snapshots WHERE quiz_submission_id=$1 AND attempt IS NOT DISTINCT FROM $2
         ORDER BY created_at,id",
    )
    .bind(id)
    .bind(attempt)
    .fetch_all(pool)
    .await?;
    let events = extract_events(quiz.as_deref().unwrap_or("[]"), &rows)?;
    // SnapshotScraper#optimize calls the nonexistent `optimizer.run` (instead
    // of `run!`) whenever more than one snapshot exists for a submission.
    if rows.len() > 1 {
        return Err(
            "rake aborted!\nNoMethodError: undefined method 'run' for an instance of Quizzes::LogAuditing::QuestionAnsweredEventOptimizer (NoMethodError)".into(),
        );
    }
    let count = events.len();
    let mut encoded = String::new();
    to_rails_json(&JsonValue::Array(events), &mut encoded);
    let bytes = encoded.len();
    println!("\tNumber of events extracted: {count}");
    println!(
        "\tExtraction finished in {:.0} milliseconds.",
        start.elapsed().as_secs_f64() * 1000.0
    );
    println!("Creating a JSON dump of the snapshot events to {path}...");
    fs::write(path, &encoded)?;
    println!("\tBlob size: {bytes}b ({}K)", bytes / 1000);
    println!("\tBlob signature: {:x}", Md5::digest(&encoded));
    println!("Done. Bye!\n{line}");
    Ok(())
}

// The rake transaction rolls back when it reads the undefined local
// variable "events". Count the same snapshots without firing insert hooks.
pub async fn generate(pool: &PgPool, arg: Option<&str>) -> Result<()> {
    let quiz = arg.and_then(|s| s.split(',').next()?.trim().parse::<i64>().ok());
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM quiz_submission_snapshots s
         JOIN quiz_submissions q ON q.id=s.quiz_submission_id WHERE q.quiz_id=$1",
    )
    .bind(quiz)
    .fetch_one(pool)
    .await?;
    println!("Generating {count} events...");
    Err("rake aborted!\nNameError: undefined local variable or method 'events' for main (NameError)".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_ruby_bigdecimal_as_fixed_string() {
        assert_eq!(ruby_bigdecimal_to_f_string("42"), "42.0");
        assert_eq!(ruby_bigdecimal_to_f_string("42.50"), "42.5");
        assert_eq!(ruby_bigdecimal_to_f_string("0.005"), "0.005");
        assert_eq!(ruby_bigdecimal_to_f_string("2.3e-6"), "0.0000023");
        assert_eq!(ruby_bigdecimal_to_f_string("-1.2e3"), "-1200.0");
        assert_eq!(ruby_bigdecimal_to_f_string("0"), "0.0");
        assert_eq!(ruby_bigdecimal_to_f_string("-0"), "-0.0");
        assert_eq!(ruby_bigdecimal_to_f_string("not-a-number"), "0.0");
        assert_eq!(
            bigdecimal_dump_to_f_string("9:0.1234e2").as_deref(),
            Some("12.34")
        );
        assert_eq!(bigdecimal_dump_to_f_string("9:Infinity"), None);
    }

    #[test]
    fn extracts_all_classic_quiz_question_types() {
        let color_var = variable_id("color");
        let size_var = variable_id("size");
        let pick_var = variable_id("pick");
        let quiz_yaml = r#"---
- !ruby/hash:ActiveSupport::HashWithIndifferentAccess
  id: 1
  question_type: multiple_choice_question
  answers:
  - !ruby/hash:ActiveSupport::HashWithIndifferentAccess
    id: 11
- !ruby/hash:ActiveSupport::HashWithIndifferentAccess
  id: 2
  question_type: true_false_question
  answers:
  - !ruby/hash:ActiveSupport::HashWithIndifferentAccess
    id: 21
- !ruby/hash:ActiveSupport::HashWithIndifferentAccess
  id: 3
  question_type: short_answer_question
- !ruby/hash:ActiveSupport::HashWithIndifferentAccess
  id: 4
  question_type: essay_question
- !ruby/hash:ActiveSupport::HashWithIndifferentAccess
  id: 5
  question_type: numerical_question
- !ruby/hash:ActiveSupport::HashWithIndifferentAccess
  id: 6
  question_type: calculated_question
- !ruby/hash:ActiveSupport::HashWithIndifferentAccess
  id: 7
  question_type: file_upload_question
- !ruby/hash:ActiveSupport::HashWithIndifferentAccess
  id: 8
  question_type: multiple_answers_question
  answers:
  - !ruby/hash:ActiveSupport::HashWithIndifferentAccess
    id: 81
  - !ruby/hash:ActiveSupport::HashWithIndifferentAccess
    id: 82
  - !ruby/hash:ActiveSupport::HashWithIndifferentAccess
    id: 83
- !ruby/hash:ActiveSupport::HashWithIndifferentAccess
  id: 9
  question_type: fill_in_multiple_blanks_question
  answers:
  - !ruby/hash:ActiveSupport::HashWithIndifferentAccess
    id: 91
    blank_id: color
  - !ruby/hash:ActiveSupport::HashWithIndifferentAccess
    id: 92
    blank_id: size
- !ruby/hash:ActiveSupport::HashWithIndifferentAccess
  id: 10
  question_type: multiple_dropdowns_question
  answers:
  - !ruby/hash:ActiveSupport::HashWithIndifferentAccess
    id: 101
    blank_id: pick
- !ruby/hash:ActiveSupport::HashWithIndifferentAccess
  id: 11
  question_type: matching_question
  answers:
  - !ruby/hash:ActiveSupport::HashWithIndifferentAccess
    id: 111
  - !ruby/hash:ActiveSupport::HashWithIndifferentAccess
    id: 112
- !ruby/hash:ActiveSupport::HashWithIndifferentAccess
  id: 12
  question_type: text_only_question
- !ruby/hash:ActiveSupport::HashWithIndifferentAccess
  id: 13
  question_type: unknown_custom_question
"#;
        let snap_yaml = format!(
            "--- !ruby/hash:ActiveSupport::HashWithIndifferentAccess\n\
             attempt: '2'\n\
             question_1: '11'\n\
             question_2: '21'\n\
             question_3: '  '\n\
             question_4: '<p>hello</p>'\n\
             question_5: '1,234.50'\n\
             question_6: !ruby/object:BigDecimal 9:0.42e2\n\
             question_7:\n  - ''\n  - '77'\n\
             question_8_answer_81: '1'\n\
             question_8_answer_82: '0'\n\
             question_8_answer_83: 'true'\n\
             question_9_{color_var}: 'red'\n\
             question_9_{size_var}: ''\n\
             question_10_{pick_var}: '101'\n\
             question_11_answer_111: '9001'\n\
             question_11_answer_112: ''\n\
             question_12: 'ignored'\n\
             question_13: 'ignored'\n"
        );
        let events = extract_events(
            quiz_yaml,
            &[(99, "2026-12-17T10:00:00Z".into(), snap_yaml)],
        )
        .unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["attempt"], json!(2));
        assert_eq!(events[0]["quiz_submission_id"], json!(99));
        let data = events[0]["event_data"].as_array().unwrap();
        assert_eq!(data.len(), 13);
        assert_eq!(data[0], json!({"quiz_question_id": "1", "answer": "11"}));
        assert_eq!(data[1], json!({"quiz_question_id": "2", "answer": "21"}));
        assert_eq!(data[2], json!({"quiz_question_id": "3", "answer": null}));
        assert_eq!(data[3], json!({"quiz_question_id": "4", "answer": "<p>hello</p>"}));
        assert_eq!(data[4], json!({"quiz_question_id": "5", "answer": 1234.5}));
        assert_eq!(data[5], json!({"quiz_question_id": "6", "answer": 42.0}));
        assert_eq!(data[6], json!({"quiz_question_id": "7", "answer": "77"}));
        assert_eq!(data[7], json!({"quiz_question_id": "8", "answer": []}));
        assert_eq!(data[8], json!({"quiz_question_id": "9", "answer": {"": null}}));
        assert_eq!(data[9], json!({"quiz_question_id": "10", "answer": {"": null}}));
        assert_eq!(
            data[10],
            json!({"quiz_question_id": "11", "answer": [{"answer_id": "", "match_id": null}, {"answer_id": "", "match_id": null}]})
        );
        assert_eq!(data[11], json!({"quiz_question_id": "12", "answer": null}));
        assert_eq!(data[12], json!({"quiz_question_id": "13", "answer": null}));
        let mut encoded = String::new();
        to_rails_json(&json!(["<a&b>", 42.0, 1e20, 0.00001, -1.5, 7]), &mut encoded);
        assert_eq!(encoded, r#"["\u003ca\u0026b\u003e",42.0,1.0e+20,1.0e-05,-1.5,7]"#);
    }
}
