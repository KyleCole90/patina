//! `ApplicationController#set_master_course_js_env_data` for an assignment.

use canvas_db::assignments_store as store;
use canvas_db::discussions_store as ddb;
use canvas_db::page_env_store::{self as pedb, BlueprintStatus};
use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::routes::discussions::edit_page::{default_restrictions_for_type, parse_mc_restrictions};

/// `Assignment.restricted_column_settings.keys`.
const LOCK_KEYS: &[&str] = &["content", "settings", "due_dates", "availability_dates", "points", "state"];

/// `ENV.MASTER_COURSE_DATA`, or `None` when Rails sets nothing (not a blueprint
/// course, or the user can't `read_as_admin`).
pub(super) async fn master_course_data(
    pool: &canvas_db::PgPool,
    course_id: i64,
    assignment_id: i64,
    can_read_as_admin: bool,
) -> Result<Option<Value>, Fallback> {
    if !can_read_as_admin {
        return Ok(None);
    }
    let status = pedb::course_blueprint_status(pool, course_id).await?;
    if matches!(status, BlueprintStatus::None) {
        return Ok(None);
    }
    let (migration_id, submission_types) = store::assignment_blueprint_meta(pool, assignment_id)
        .await?
        .ok_or(Fallback("assignment blueprint meta row"))?;
    let mut m = Map::new();
    match status {
        BlueprintStatus::Master => {
            let Some(tpl) = ddb::find_full_master_template(pool, course_id).await? else {
                return Ok(None);
            };
            let raw = ddb::master_content_tag_restrictions_by_content(pool, tpl.id, "Assignment", &[assignment_id])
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
            // `default_restrictions_for` uses the submittable object's class
            let class = match submission_types.as_deref() {
                Some("online_quiz") => "Quizzes::Quiz",
                Some("discussion_topic") => "DiscussionTopic",
                Some("wiki_page") => "WikiPage",
                _ => "Assignment",
            };
            m.insert("default_restrictions".into(), Value::Object(default_restrictions_for_type(&tpl, class)));
        }
        BlueprintStatus::Child => {
            if let Some(mid) = migration_id.filter(|m| m.starts_with("mastercourse_")) {
                let raw = store::master_course_restrictions_by_migration_id(pool, &mid).await?;
                let restrictions = parse_mc_restrictions(raw.as_deref());
                let on = |k: &str| restrictions.get(k).and_then(Value::as_bool) == Some(true);
                let is_restricted = !restrictions.is_empty() && (on("all") || LOCK_KEYS.iter().any(|k| on(k)));
                m.insert("is_master_course_child_content".into(), json!(true));
                m.insert("restricted_by_master_course".into(), json!(is_restricted));
                if is_restricted {
                    m.insert("master_course_restrictions".into(), Value::Object(restrictions));
                }
            }
        }
        BlueprintStatus::None => unreachable!(),
    }
    Ok(Some(Value::Object(m)))
}
