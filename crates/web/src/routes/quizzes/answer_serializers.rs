//! Answer serialization and deserialization for all 12 Classic Quiz question types,
//! matching `app/models/quizzes/quiz_question/answer_serializers/*.rb`.
//!
//! Used by `POST /api/v1/quiz_submissions/{quiz_submission_id}/questions` (`answer`)
//! and `GET /api/v1/quiz_submissions/{quiz_submission_id}/questions` (`index`).

use serde_json::{Map, Value};

use crate::api::{Fallback, Param};

const MAX_TEXTUAL_ANSWER_LENGTH: usize = 16 * 1024;

/// `AssessmentQuestion.variable_id(variable)`:
/// `Digest::MD5.hexdigest(["dropdown", variable, "instructure-key"].join(","))`
pub fn variable_id(variable: &str) -> String {
    let input = format!("dropdown,{variable},instructure-key");
    md5_hex(input.as_bytes())
}

/// Minimal RFC 1321 MD5 hex digest (no external crate dependency).
pub(super) fn md5_hex(msg: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
        5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
        0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
        0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
        0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
        0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
        0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
        0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];
    let mut data = msg.to_vec();
    let bit_len = (msg.len() as u64).wrapping_mul(8);
    data.push(0x80);
    while data.len() % 64 != 56 {
        data.push(0);
    }
    data.extend_from_slice(&bit_len.to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0): (u32, u32, u32, u32) =
        (0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476);

    for chunk in data.chunks_exact(64) {
        let mut m = [0u32; 16];
        for (i, w) in m.iter_mut().enumerate() {
            *w = u32::from_le_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | (!b & d), i),
                16..=31 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = String::with_capacity(32);
    for word in [a0, b0, c0, d0] {
        for byte in word.to_le_bytes() {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "{byte:02x}");
        }
    }
    out
}

fn value_to_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                t.parse::<i64>().ok()
            }
        }
        _ => None,
    }
}

fn param_to_i64(p: &Param) -> Option<i64> {
    match p {
        Param::Num(s) | Param::Str(s) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                t.parse::<i64>().ok()
            }
        }
        _ => None,
    }
}

fn param_to_string_strict(p: &Param) -> Option<String> {
    match p {
        Param::Str(s) => Some(s.clone()),
        _ => None,
    }
}

fn answer_ids_from_qdata(qdata: &Value) -> Vec<i64> {
    qdata
        .get("answers")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a.get("id").and_then(value_to_i64))
                .collect()
        })
        .unwrap_or_default()
}

fn match_ids_from_qdata(qdata: &Value) -> Vec<i64> {
    qdata
        .get("matches")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|m| m.get("match_id").and_then(value_to_i64))
                .collect()
        })
        .unwrap_or_default()
}

fn blank_ids_from_qdata(qdata: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(arr) = qdata.get("answers").and_then(Value::as_array) {
        for a in arr {
            if let Some(b) = a.get("blank_id").and_then(Value::as_str) {
                if !out.iter().any(|x| x == b) {
                    out.push(b.to_string());
                }
            }
        }
    }
    out
}

fn sanitize_text(s: &str) -> String {
    s.trim().to_lowercase()
}

fn value_to_bool(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64() == Some(1),
        Some(Value::String(s)) => matches!(s.as_str(), "true" | "1" | "t" | "yes" | "on"),
        _ => false,
    }
}

/// Parse a numerical string or number like Ruby `BigDecimal` (supporting scientific notation).
fn parse_numeric_answer(p: &Param) -> f64 {
    match p {
        Param::Num(s) => s.trim().parse::<f64>().unwrap_or(0.0),
        Param::Str(s) => s.trim().replace(',', "").parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Serialize a user-supplied answer for `question_id` into `submission_data` key-value pairs.
/// Returns `Ok(Ok(map))` on success, `Ok(Err(msg))` for a 400 validation rejection,
/// or `Err(Fallback(...))` for an unsupported edge case (e.g. HTML sanitization needed).
pub fn serialize_submission_answer(
    qtype: &str,
    qid: i64,
    qdata: &Value,
    answer: &Param,
) -> Result<Result<Map<String, Value>, String>, Fallback> {
    let qkey = format!("question_{qid}");
    let mut out = Map::new();

    match qtype {
        "multiple_choice_question" | "true_false_question" => {
            let Some(aid) = param_to_i64(answer) else {
                return Ok(Err("answer must be of type Integer".to_string()));
            };
            let valid_ids = answer_ids_from_qdata(qdata);
            if !valid_ids.contains(&aid) {
                return Ok(Err(format!("Unknown answer '{aid}'")));
            }
            out.insert(qkey, Value::String(aid.to_string()));
            Ok(Ok(out))
        }
        "short_answer_question" => {
            let Some(text) = param_to_string_strict(answer) else {
                return Ok(Err("answer must be of type String".to_string()));
            };
            if text.chars().count() >= MAX_TEXTUAL_ANSWER_LENGTH {
                return Ok(Err("Text is too long.".to_string()));
            }
            out.insert(qkey, Value::String(sanitize_text(&text)));
            Ok(Ok(out))
        }
        "essay_question" => {
            let Some(html) = param_to_string_strict(answer) else {
                return Ok(Err("answer must be of type String".to_string()));
            };
            if html.contains('<') || html.contains('>') {
                return Err(Fallback("quiz answer essay html sanitization"));
            }
            if html.chars().count() >= MAX_TEXTUAL_ANSWER_LENGTH {
                return Ok(Err("Text is too long.".to_string()));
            }
            out.insert(qkey, Value::String(html));
            Ok(Ok(out))
        }
        "numerical_question" | "calculated_question" => {
            let num = parse_numeric_answer(answer);
            let n = serde_json::Number::from_f64(num)
                .map(Value::Number)
                .unwrap_or_else(|| Value::Number(0.into()));
            out.insert(qkey, n);
            Ok(Ok(out))
        }
        "multiple_answers_question" => {
            let Param::List(items) = answer else {
                return Ok(Err("answer must be of type Array".to_string()));
            };
            let effective: &[Param] =
                if items.len() == 1 && matches!(&items[0], Param::Str(s) if s.is_empty()) {
                    &[]
                } else {
                    items.as_slice()
                };
            let valid_ids = answer_ids_from_qdata(qdata);
            let mut selected = Vec::with_capacity(effective.len());
            for (idx, item) in effective.iter().enumerate() {
                let Some(aid) = param_to_i64(item) else {
                    return Ok(Err(format!("answer[{idx}] must be of type Integer")));
                };
                if !valid_ids.contains(&aid) {
                    return Ok(Err(format!("Unknown answer '{aid}'")));
                }
                selected.push(aid);
            }
            for aid in valid_ids {
                let val = if selected.contains(&aid) { "1" } else { "0" };
                out.insert(format!("{qkey}_answer_{aid}"), Value::String(val.to_string()));
            }
            Ok(Ok(out))
        }
        "fill_in_multiple_blanks_question" => {
            let Param::Hash(map) = answer else {
                return Ok(Err("answer must be of type Hash".to_string()));
            };
            let valid_blanks = blank_ids_from_qdata(qdata);
            for (blank, val) in map {
                if !valid_blanks.iter().any(|b| b == blank) {
                    return Ok(Err(format!("Unknown blank '{blank}'")));
                }
                let Some(text) = param_to_string_strict(val) else {
                    return Ok(Err(format!("{blank}.answer must be of type String")));
                };
                if text.chars().count() >= MAX_TEXTUAL_ANSWER_LENGTH {
                    return Ok(Err("Text is too long.".to_string()));
                }
                let bkey = format!("{qkey}_{}", variable_id(blank));
                out.insert(bkey, Value::String(sanitize_text(&text)));
            }
            Ok(Ok(out))
        }
        "multiple_dropdowns_question" => {
            let Param::Hash(map) = answer else {
                return Ok(Err("answer must be of type Hash".to_string()));
            };
            let valid_blanks = blank_ids_from_qdata(qdata);
            let valid_ids = answer_ids_from_qdata(qdata);
            for (blank, val) in map {
                if !valid_blanks.iter().any(|b| b == blank) {
                    return Ok(Err(format!("Unknown blank '{blank}'")));
                }
                let Some(aid) = param_to_i64(val) else {
                    return Ok(Err(format!("answer.{blank} must be of type Integer")));
                };
                if !valid_ids.contains(&aid) {
                    return Ok(Err(format!("Unknown answer '{aid}'")));
                }
                let bkey = format!("{qkey}_{}", variable_id(blank));
                out.insert(bkey, Value::String(aid.to_string()));
            }
            Ok(Ok(out))
        }
        "matching_question" => {
            let Param::List(pairings) = answer else {
                return Ok(Err("answer must be of type Array".to_string()));
            };
            let valid_ids = answer_ids_from_qdata(qdata);
            let valid_matches = match_ids_from_qdata(qdata);
            for (idx, entry) in pairings.iter().enumerate() {
                let Param::Hash(h) = entry else {
                    return Ok(Err(format!("answer[{idx}] must be of type Hash")));
                };
                let Some(aid_p) = h.get("answer_id") else {
                    return Ok(Err(
                        "Matching pair is missing parameter \"answer_id\"".to_string(),
                    ));
                };
                let Some(mid_p) = h.get("match_id") else {
                    return Ok(Err(
                        "Matching pair is missing parameter \"match_id\"".to_string(),
                    ));
                };
                let Some(aid) = param_to_i64(aid_p) else {
                    return Ok(Err("answer_id must be of type Integer".to_string()));
                };
                if !valid_ids.contains(&aid) {
                    return Ok(Err(format!("Unknown answer '{aid}'")));
                }
                let Some(mid) = param_to_i64(mid_p) else {
                    return Ok(Err("match_id must be of type Integer".to_string()));
                };
                if !valid_matches.contains(&mid) {
                    return Ok(Err(format!("Unknown match '{mid}'")));
                }
                out.insert(format!("{qkey}_answer_{aid}"), Value::String(mid.to_string()));
            }
            Ok(Ok(out))
        }
        "file_upload_question" => {
            let mut arr = Vec::new();
            match answer {
                Param::Null => {}
                Param::List(list) => {
                    for p in list {
                        if let Some(s) = p.text() {
                            arr.push(Value::String(s.to_string()));
                        }
                    }
                }
                other => {
                    if let Some(s) = other.text() {
                        arr.push(Value::String(s.to_string()));
                    }
                }
            }
            out.insert(qkey, Value::Array(arr));
            Ok(Ok(out))
        }
        "text_only_question" => Ok(Ok(out)),
        _ => Err(Fallback("quiz answer serialize unknown question type")),
    }
}

/// Deserialize a question's stored answer from `QuizSubmission#submission_data`.
/// `full: true` returns `null` entries for unanswered blanks/matches (matching
/// `QuizSubmissionQuestion` serializer behavior).
pub fn deserialize_submission_answer(
    qtype: &str,
    qid: i64,
    qdata: &Value,
    sub_data: &Map<String, Value>,
    full: bool,
) -> Result<Value, Fallback> {
    let qkey = format!("question_{qid}");
    match qtype {
        "multiple_choice_question" | "true_false_question" | "missing_word_question" => {
            Ok(sub_data.get(&qkey).cloned().unwrap_or(Value::Null))
        }
        "short_answer_question" | "essay_question" => {
            match sub_data.get(&qkey).and_then(Value::as_str) {
                Some(s) if !s.trim().is_empty() => Ok(Value::String(s.to_string())),
                _ => Ok(Value::Null),
            }
        }
        "numerical_question" | "calculated_question" => match sub_data.get(&qkey) {
            None | Some(Value::Null) => Ok(Value::Null),
            Some(Value::String(s)) if s.trim().is_empty() => Ok(Value::Null),
            Some(Value::String(s)) => {
                let f = s.trim().replace(',', "").parse::<f64>().unwrap_or(0.0);
                Ok(serde_json::Number::from_f64(f)
                    .map(Value::Number)
                    .unwrap_or(Value::Null))
            }
            Some(Value::Number(n)) => Ok(Value::Number(n.clone())),
            _ => Ok(Value::Null),
        },
        "multiple_answers_question" => {
            let mut out = Vec::new();
            for aid in answer_ids_from_qdata(qdata) {
                let k = format!("{qkey}_answer_{aid}");
                if value_to_bool(sub_data.get(&k)) {
                    out.push(Value::String(aid.to_string()));
                }
            }
            Ok(Value::Array(out))
        }
        "fill_in_multiple_blanks_question" | "multiple_dropdowns_question" => {
            let mut out = Map::new();
            for blank in blank_ids_from_qdata(qdata) {
                let bkey = format!("{qkey}_{}", variable_id(&blank));
                let val = sub_data.get(&bkey).and_then(|v| match v {
                    Value::String(s) if !s.trim().is_empty() => Some(Value::String(s.clone())),
                    Value::Number(n) => Some(Value::String(n.to_string())),
                    _ => None,
                });
                if let Some(v) = val {
                    out.insert(blank, v);
                } else if full {
                    out.insert(blank, Value::Null);
                }
            }
            Ok(Value::Object(out))
        }
        "matching_question" => {
            let mut out = Vec::new();
            for aid in answer_ids_from_qdata(qdata) {
                let akey = format!("{qkey}_answer_{aid}");
                let mid = sub_data.get(&akey).and_then(|v| match v {
                    Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                });
                if mid.is_none() && !full {
                    continue;
                }
                let mut item = Map::new();
                item.insert("answer_id".into(), Value::String(aid.to_string()));
                item.insert(
                    "match_id".into(),
                    mid.map(Value::String).unwrap_or(Value::Null),
                );
                out.push(Value::Object(item));
            }
            Ok(Value::Array(out))
        }
        "file_upload_question" => {
            let first = match sub_data.get(&qkey) {
                Some(Value::Array(arr)) => arr.iter().find_map(|v| match v {
                    Value::String(s) if !s.trim().is_empty() => Some(Value::String(s.clone())),
                    Value::Number(n) => Some(Value::String(n.to_string())),
                    _ => None,
                }),
                Some(Value::String(s)) if !s.trim().is_empty() => Some(Value::String(s.clone())),
                _ => None,
            };
            Ok(first.unwrap_or(Value::Null))
        }
        "text_only_question" => Ok(Value::Null),
        _ => Err(Fallback("quiz_submission_questions answer deserialize complex type")),
    }
}
