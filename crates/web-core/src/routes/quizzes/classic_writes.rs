//! The part of `routes::quizzes::classic_writes` other areas use; the rest is in
//! rust/crates/web-quizzes/src/routes/quizzes/classic_writes.rs.

use canvas_core::yaml;
use canvas_db::quizzes_store as qdb;
use canvas_db::quizzes_store::{QuizGroupRow, QuizQuestionRow, QuizRow};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};
use super::common::{decode_yaml_json, fmt_time, json_to_yaml};
use crate::api::Fallback;

pub fn opt_f64_json(v: Option<f64>) -> Value {
    match v {
        Some(f) => serde_json::Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        None => Value::Null,
    }
}

pub fn opt_i64_json(v: Option<i64>) -> Value {
    v.map(|n| Value::Number(n.into())).unwrap_or(Value::Null)
}

pub fn opt_i32_json(v: Option<i32>) -> Value {
    v.map(|n| Value::Number(n.into())).unwrap_or(Value::Null)
}

pub fn opt_str_json(v: &Option<String>) -> Value {
    v.clone().map(Value::String).unwrap_or(Value::Null)
}

// ============================================================================
// Quiz `generate_quiz_data` helper (matches `Quizzes::Quiz#generate_quiz_data`)
// ============================================================================

pub fn quiz_question_data_value(qq: &QuizQuestionRow) -> Result<Map<String, Value>, Fallback> {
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

/// A group root entry: `e.attributes` in column order, then `entry_type`
/// and `questions` (`Quiz#root_entries`). The timestamps are placeholders
/// that [`build_quiz_data_for_publish_in`] turns into `TimeWithZone`s.
pub fn quiz_group_data_value(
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
    m.insert("created_at".into(), json!(grp.created_at.and_utc().timestamp_micros()));
    m.insert("updated_at".into(), json!(grp.updated_at.and_utc().timestamp_micros()));
    m.insert("migration_id".into(), opt_str_json(&grp.migration_id));
    m.insert(
        "assessment_question_bank_id".into(),
        opt_i64_json(grp.assessment_question_bank_id),
    );
    m.insert("root_account_id".into(), opt_i64_json(grp.root_account_id));
    m.insert("entry_type".into(), json!("quiz_group"));
    let mut q_vals = Vec::new();
    if grp.assessment_question_bank_id.is_none() {
        let mut sorted: Vec<&QuizQuestionRow> = group_questions.to_vec();
        sorted.sort_by_key(|q| (q.position.is_none(), q.position.unwrap_or(0), q.id));
        for qq in sorted {
            // `QuizQuestion#data`: only root entries get `position`
            let mut q = quiz_question_data_value(qq)?;
            if !has_stored_position(qq)? {
                q.remove("position");
            }
            q_vals.push(Value::Object(q));
        }
    }
    m.insert("questions".into(), Value::Array(q_vals));
    Ok(m)
}

fn has_stored_position(qq: &QuizQuestionRow) -> Result<bool, Fallback> {
    Ok(matches!(decode_yaml_json(qq.question_data.as_deref())?, Some(Value::Object(m)) if m.contains_key("position")))
}

/// Psych anchors an object the second time it emits it, numbering anchors
/// in that order. `quiz_data` shares two objects: `Time.zone` (in every
/// `TimeWithZone`) and the one `published_at` time of `generate_quiz_data`.
fn psych_anchor_shared(root: yaml::RubyValue) -> yaml::RubyValue {
    use std::collections::HashMap;
    use yaml::RubyValue as R;
    fn ident(key: Option<&R>, v: &R) -> Option<String> {
        match v {
            R::Object { class, ivars } if class == "ActiveSupport::TimeZone" => {
                Some(format!("zone:{:?}", ivars))
            }
            R::Object { class, .. }
                if class == "ActiveSupport::TimeWithZone"
                    && matches!(key, Some(R::Str(k)) if k == "published_at") =>
            {
                Some("published_at".into())
            }
            _ => None,
        }
    }
    fn children(v: &mut R) -> Vec<(Option<R>, &mut R)> {
        match v {
            R::Array(items) => items.iter_mut().map(|x| (None, x)).collect(),
            R::Hash(kv) | R::HashWithIndifferentAccess(kv) | R::Object { ivars: kv, .. } => {
                kv.iter_mut().map(|(k, x)| (Some(k.clone()), x)).collect()
            }
            _ => Vec::new(),
        }
    }
    fn count(v: &mut R, key: Option<&R>, seen: &mut HashMap<String, usize>, order: &mut Vec<String>) {
        if let Some(id) = ident(key, v) {
            let n = seen.entry(id.clone()).or_insert(0);
            *n += 1;
            if *n == 2 {
                order.push(id);
            }
            if *n >= 2 {
                return;
            }
        }
        for (k, x) in children(v) {
            count(x, k.as_ref(), seen, order);
        }
    }
    fn rewrite(v: &mut R, key: Option<&R>, order: &[String], emitted: &mut Vec<String>) {
        let anchor = ident(key, v).and_then(|id| Some((order.iter().position(|o| *o == id)? as u32 + 1, id)));
        if let Some((n, id)) = &anchor {
            if emitted.contains(id) {
                *v = R::Alias(*n);
                return;
            }
            emitted.push(id.clone());
        }
        for (k, x) in children(v) {
            rewrite(x, k.as_ref(), order, emitted);
        }
        if let Some((n, _)) = anchor {
            *v = R::Anchor(n, Box::new(std::mem::replace(v, R::Nil)));
        }
    }
    let mut root = root;
    let mut seen = HashMap::new();
    let mut order = Vec::new();
    count(&mut root, None, &mut seen, &mut order);
    rewrite(&mut root, None, &order, &mut Vec::new());
    root
}

/// Ruby writes `record.id` into serialized quiz hashes, and Switchman's
/// `id` is local to the record's shard: record ids of `shard` inside `v`
/// become shard-local. Answer ids and ids of other shards stay.
pub fn localize_record_ids(v: &mut [Value], shard: i64) {
    fn walk(v: &mut Value, shard: i64) {
        match v {
            Value::Object(m) => {
                for (k, x) in m.iter_mut() {
                    let key = matches!(
                        k.as_str(),
                        "id" | "quiz_id" | "assessment_question_id" | "quiz_group_id" | "assessment_question_bank_id"
                            | "root_account_id"
                    );
                    match x {
                        Value::Number(n) if key => {
                            if let Some(id) = n.as_i64().filter(|&id| canvas_core::id::GlobalId(id).shard() == shard) {
                                *x = Value::Number(canvas_core::id::GlobalId(id).local().into());
                            }
                        }
                        _ => walk(x, shard),
                    }
                }
            }
            Value::Array(a) => a.iter_mut().for_each(|x| walk(x, shard)),
            _ => {}
        }
    }
    if shard != 0 {
        v.iter_mut().for_each(|x| walk(x, shard));
    }
}

/// Build `quiz_data` YAML, `points_possible`, and `question_count` from active questions & groups.
pub async fn build_quiz_data_for_publish(
    pool: &canvas_db::PgPool,
    quiz: &QuizRow,
    now: NaiveDateTime,
) -> Result<(String, Option<f64>, i32), Fallback> {
    build_quiz_data_for_publish_in(pool, quiz, now, &crate::routes::calendar::tz::CalTz::utc()).await
}

pub async fn build_quiz_data_for_publish_in(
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

    localize_record_ids(&mut entries, canvas_core::id::GlobalId(quiz.id).shard());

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
                    } else if matches!(k, yaml::Value::Str(x) if x == "created_at" || x == "updated_at")
                        && let yaml::Value::Int(micros) = v
                        && let Some(t) = chrono::DateTime::from_timestamp_micros(*micros)
                    {
                        *v = super::common::time_with_zone_in(zone, t.naive_utc());
                    }
                }
            }
        }
    }
    let yaml_str = yaml::encode_ruby(&psych_anchor_shared(y.into()));
    Ok((yaml_str, pts, q_count))
}
