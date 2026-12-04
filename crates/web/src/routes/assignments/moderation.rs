//! `update_api_assignment` turning moderated grading on: the grader settings,
//! the `assignment_updated` audit event (`became_auditable?`), manual posting
//! (`ensure_manual_posting_if_moderated`) and, after the lifecycle recompute,
//! `Moderation#create_moderation_selections_for_assignment`.

use canvas_db::assignments_store::AssignmentWriteMeta;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use chrono::NaiveDateTime;
use indexmap::IndexMap;
use serde_json::{Map, Value, json};

use super::CwPerm;
use crate::api::{Call, Fallback, Param};

/// The grader settings the save writes.
pub(super) struct Plan {
    pub grader_count: i32,
    pub final_grader_id: Option<i64>,
    pub graders_anonymous_to_graders: bool,
    pub grader_comments_visible_to_graders: bool,
    pub grader_names_visible_to_final_grader: bool,
}

/// `value_to_boolean`, unrecognized values left to Rails.
fn boolean(p: &Param) -> Result<bool, Fallback> {
    match p {
        Param::Bool(b) => Ok(*b),
        _ => match p.text().map(str::to_ascii_lowercase).as_deref() {
            Some("yes" | "true" | "on" | "1") => Ok(true),
            Some("no" | "false" | "off" | "0") => Ok(false),
            _ => Err(Fallback("assignment complex param moderated_grading")),
        },
    }
}

/// Whether the params turn moderated grading on for an unmoderated assignment.
pub(super) fn enabling(ap: &IndexMap<String, Param>, existing: &AssignmentWriteMeta) -> Result<bool, Fallback> {
    Ok(!existing.moderated_grading && ap.get("moderated_grading").map(boolean).transpose()?.unwrap_or(false))
}

/// The model's moderated validations and `assignment_final_grader_valid?`, checked
/// before any write; an invalid request falls back for Rails' error answer.
pub(super) async fn plan(call: &Call, course_id: i64, ap: &IndexMap<String, Param>, existing: &AssignmentWriteMeta) -> Result<Plan, Fallback> {
    let fb = |why| Err(Fallback(why));
    let pool = call.ctx.app.db.default_pool();
    if !call.ctx.app.test_mode {
        // the lifecycle recompute that makes the selections is a job outside test mode
        return fb("assignment complex param moderated_grading");
    }
    if existing.anonymous_grading || existing.grader_section_id.is_some() || ap.get("grader_section_id").is_some_and(|v| !matches!(v, Param::Null) && v.text() != Some("")) {
        return fb("assignment moderated grading section or anonymity");
    }
    let grader_count = match ap.get("grader_count") {
        Some(p) => p.text().and_then(|s| s.trim().parse::<i32>().ok()),
        None => existing.grader_count,
    };
    let Some(grader_count) = grader_count.filter(|c| *c > 0) else {
        return fb("assignment moderated grading grader_count");
    };
    let final_grader_id = match ap.get("final_grader_id") {
        None => existing.final_grader_id,
        Some(Param::Null) => None,
        Some(p) => match p.text().map(str::trim) {
            None | Some("") => None,
            Some(s) => Some(s.parse::<i64>().map_err(|_| Fallback("assignment moderated grading final_grader_id"))?),
        },
    };
    if let Some(fg) = final_grader_id.filter(|fg| Some(*fg) != existing.final_grader_id) {
        // `participating_instructors` with `:select_final_grade`
        if !canvas_db::assignments_submittable::is_participating_instructor(pool, course_id, fg).await? {
            return fb("assignment moderated grading final grader");
        }
        let scope = GroupScope { users: vec![UserId(fg)], courses: vec![CourseId(course_id)], ..GroupScope::default() };
        let mut perm = CwPerm::load(call, &scope, &CourseworkScope::default()).await?;
        if !perm.ask(|p| p.grants(&p.facts.courses[&CourseId(course_id)], Some(UserId(fg)), "select_final_grade")).await? {
            return fb("assignment moderated grading final grader");
        }
    }
    let flag = |k: &str, cur: bool| -> Result<bool, Fallback> {
        match ap.get(k) {
            None | Some(Param::Null) => Ok(cur),
            Some(p) => boolean(p),
        }
    };
    Ok(Plan {
        grader_count,
        final_grader_id,
        graders_anonymous_to_graders: flag("graders_anonymous_to_graders", existing.graders_anonymous_to_graders)?,
        grader_comments_visible_to_graders: flag("grader_comments_visible_to_graders", existing.grader_comments_visible_to_graders)?,
        grader_names_visible_to_final_grader: flag("grader_names_visible_to_final_grader", existing.grader_names_visible_to_final_grader)?,
    })
}

/// The save's moderation columns, its audit event and manual posting.
/// `before` is [`audited`] read before the assignment was written.
pub(super) async fn apply(
    pool: &canvas_db::PgPool,
    course_id: i64,
    asg_id: i64,
    user_id: Option<i64>,
    plan: &Plan,
    before: &[(String, Value)],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_db::assignments_submittable as sdb;
    sdb::enable_moderated_grading(
        pool,
        asg_id,
        plan.grader_count,
        plan.final_grader_id,
        plan.graders_anonymous_to_graders,
        plan.grader_comments_visible_to_graders,
        plan.grader_names_visible_to_final_grader,
    )
    .await?;
    // `became_auditable?`: every non-nil auditable attribute, as its change or
    // an unchanged pair
    let after = audited(pool, asg_id).await.map_err(Fallback::after_write)?;
    let mut payload = Map::new();
    for ((k, old), (_, new)) in before.iter().zip(&after) {
        if !new.is_null() {
            payload.insert(k.clone(), json!([old, new]));
        }
    }
    sdb::insert_assignment_updated_event(pool, asg_id, user_id, &Value::Object(payload).to_string(), now).await?;
    canvas_db::assignments_store::ensure_assignment_post_policy(pool, course_id, asg_id, true, now).await?;
    Ok(())
}

/// `AUDITABLE_ATTRIBUTES` as JSON values (a set `due_at` falls back: its JSON
/// time format isn't ported).
pub(super) async fn audited(pool: &canvas_db::PgPool, asg_id: i64) -> Result<Vec<(String, Value)>, Fallback> {
    let v: Value = canvas_db::assignments_submittable::auditable_attributes_json(pool, asg_id)
        .await?
        .and_then(|t| serde_json::from_str(&t).ok())
        .ok_or(Fallback("assignment moderated grading audit row"))?;
    const KEYS: [&str; 13] = [
        "muted",
        "due_at",
        "points_possible",
        "anonymous_grading",
        "moderated_grading",
        "final_grader_id",
        "grader_count",
        "omit_from_final_grade",
        "hide_in_gradebook",
        "grader_names_visible_to_final_grader",
        "grader_comments_visible_to_graders",
        "graders_anonymous_to_graders",
        "anonymous_instructor_annotations",
    ];
    if !v["due_at"].is_null() {
        return Err(Fallback("assignment moderated grading audit due_at"));
    }
    // a float column prints as one (`10.0`), which `json_build_object` drops
    Ok(KEYS
        .iter()
        .map(|k| {
            let val = match (*k, v[*k].as_f64()) {
                ("points_possible", Some(f)) => json!(f),
                _ => v[*k].clone(),
            };
            (k.to_string(), val)
        })
        .collect())
}

/// `create_moderation_selections_for_assignment` for the students the recompute
/// left with a submission.
pub(super) async fn create_selections(pool: &canvas_db::PgPool, asg_id: i64, now: NaiveDateTime) -> Result<(), Fallback> {
    canvas_db::assignments_submittable::create_moderation_selections(pool, asg_id, now).await?;
    Ok(())
}
