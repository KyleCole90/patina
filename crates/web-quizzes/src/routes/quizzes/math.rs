//! QuizMathDataFixup. Stage the attribute changes before rendering and
//! persist the original YAML types, including symbol keys and timestamps.
use canvas_core::yaml::{self, Value};
use canvas_db::quizzes_store as qdb;

fn field<'a>(value: &'a mut Value, name: &str) -> Option<&'a mut Value> {
    let (Value::Hash(pairs) | Value::HashWithIndifferentAccess(pairs)) = value else {
        return None;
    };
    pairs
        .iter_mut()
        .find(|(k, _)| matches!(k, Value::Str(s) | Value::Symbol(s) if s == name))
        .map(|(_, value)| value)
}

fn repair(value: &mut Value, name: &str) -> Result<bool, ()> {
    let Some(Value::Str(html)) = field(value, name) else {
        return Ok(false);
    };
    if html.trim().is_empty() {
        return Ok(false);
    }
    *html = canvas_a11y::user_content::quiz_math(html).map_err(|_| ())?;
    Ok(true)
}

fn question(value: &mut Value, submission: bool) -> Result<(), ()> {
    for key in [
        "neutral_comments_html",
        "correct_comments_html",
        "incorrect_comments_html",
        "question_text",
    ] {
        repair(value, key)?;
    }
    let Some(Value::Array(answers)) = field(value, "answers") else {
        return Err(());
    };
    for answer in answers {
        // QuizSubmission keeps the symbolized answers, unlike a
        // QuizQuestion which normalizes them on assignment.
        if submission && let Value::HashWithIndifferentAccess(pairs) | Value::Hash(pairs) = answer {
            let mut pairs = std::mem::take(pairs);
            for (key, _) in &mut pairs {
                if let Value::Str(name) = key {
                    *key = Value::Symbol(std::mem::take(name));
                }
            }
            *answer = Value::Hash(pairs);
        }
        for (key, title) in [("html", "text"), ("comments_html", "comments_text")] {
            if repair(answer, key)?
                && let Some(Value::Str(text)) = field(answer, title)
                && !text.trim().is_empty()
            {
                text.clear();
            }
        }
    }
    Ok(())
}

pub(super) fn fix(raw: Option<&str>, question_ids: Option<(i64, Option<i64>)>) -> Option<String> {
    let original = crate::api::raised::yaml(raw?).ok()?;
    let mut data = original.clone();
    if let Value::Array(questions) = &mut data {
        for q in questions {
            let mut copy = q.clone();
            if question(&mut copy, true).is_ok() {
                *q = copy;
            }
        }
    } else {
        question(&mut data, false).ok()?;
        if data != original && let Some((id, assessment_id)) = question_ids {
            if let Some(current) = field(&mut data, "id") {
                *current = Value::Int(id);
            }
            if let Some(current) = field(&mut data, "assessment_question_id") {
                *current = assessment_id.map_or(Value::Nil, Value::Int);
            }
        }
    }
    (data != original).then(|| yaml::encode(&data))
}

/// The Rails maintenance action rescues each failed save independently.
pub(super) async fn save(
    pool: &canvas_db::PgPool,
    changes: Vec<(i64, String)>,
    kind: qdb::MathTarget,
    now: chrono::NaiveDateTime,
) {
    for (id, yaml) in changes {
        if let Err(error) = qdb::save_quiz_math(pool, kind, id, &yaml, now).await {
            tracing::warn!(%error, id, "saving repaired quiz math");
        }
    }
}
