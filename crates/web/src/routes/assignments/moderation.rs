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
    pub grader_section_id: Option<i64>,
    pub graders_anonymous_to_graders: bool,
    pub grader_comments_visible_to_graders: bool,
    pub grader_names_visible_to_final_grader: bool,
}

/// Validation failure from `plan`, distinguishing pre-save API parameter errors
/// (`assignment_final_grader_valid?`, no `invalid_record`) from AR model errors
/// (`grader_count`, `grader_section_ok?`, `final_grader_ok?`).
pub(super) enum PlanError {
    ApiValidation(Value),
    ModelValidation(Vec<(&'static str, &'static str, &'static str, &'static str)>),
    Fb(Fallback),
}

impl From<Fallback> for PlanError {
    fn from(f: Fallback) -> Self {
        PlanError::Fb(f)
    }
}

impl From<canvas_db::Error> for PlanError {
    fn from(e: canvas_db::Error) -> Self {
        PlanError::Fb(e.into())
    }
}

/// `value_to_boolean`.
fn boolean(p: &Param) -> bool {
    super::param_to_bool(p)
}

/// Whether the params turn moderated grading on for an unmoderated assignment.
pub(super) fn enabling(ap: &IndexMap<String, Param>, existing: &AssignmentWriteMeta) -> bool {
    !existing.moderated_grading && ap.get("moderated_grading").is_some_and(boolean)
}

/// The model's moderated validations and `assignment_final_grader_valid?`, checked
/// before any write; invalid requests return exact 400 validation errors.
pub(super) async fn plan(
    call: &Call,
    course_id: i64,
    ap: &IndexMap<String, Param>,
    existing: Option<&AssignmentWriteMeta>,
    graded: bool,
    has_group_category: bool,
    peer_reviews: bool,
) -> Result<Plan, PlanError> {
    let pool = call.ctx.app.db.default_pool();
    let cur_fg = existing.and_then(|e| e.final_grader_id);
    let cur_gc = existing.and_then(|e| e.grader_count);
    let cur_gs = existing.and_then(|e| e.grader_section_id);
    let final_grader_id = match ap.get("final_grader_id") {
        None => cur_fg,
        Some(Param::Null) => None,
        Some(p) => match p.text().map(str::trim) {
            None | Some("") => None,
            Some(s) => Some(crate::api::paginate::ruby_to_i128(s) as i64),
        },
    };
    // `assignment_final_grader_valid?` runs BEFORE `save!` (no `invalid_record`)
    if let Some(fg) = final_grader_id.filter(|fg| Some(*fg) != cur_fg) {
        if !canvas_db::assignments_submittable::is_participating_instructor(pool, course_id, fg).await? {
            let msg = "course has no active instructors with this ID";
            return Err(PlanError::ApiValidation(json!({
                "errors": { "final_grader_id": [{ "attribute": "final_grader_id", "message": msg, "type": msg }] }
            })));
        }
        let scope = GroupScope { users: vec![UserId(fg)], courses: vec![CourseId(course_id)], ..GroupScope::default() };
        let mut perm = CwPerm::load(call, &scope, &CourseworkScope::default()).await?;
        if !perm.ask(|p| p.grants(&p.facts.courses[&CourseId(course_id)], Some(UserId(fg)), "select_final_grade")).await? {
            let msg = "user does not have permission to select final grade";
            return Err(PlanError::ApiValidation(json!({
                "errors": { "final_grader_id": [{ "attribute": "final_grader_id", "message": msg, "type": msg }] }
            })));
        }
    }

    let mut model_errs: Vec<(&'static str, &'static str, &'static str, &'static str)> = Vec::new();
    // `moderation_setting_ok?`
    let enabling = !existing.is_some_and(|a| a.moderated_grading);
    if enabling && !graded {
        let msg = "Moderated grading setting cannot be enabled for ungraded assignments";
        model_errs.push(("moderated_grading", "Moderated grading", msg, msg));
    }
    if enabling && has_group_category {
        let msg = "Moderated grading setting cannot be enabled for group assignments";
        model_errs.push(("moderated_grading", "Moderated grading", msg, msg));
    }
    if enabling && peer_reviews {
        let msg = "Moderated grading setting cannot be enabled for peer reviewed assignments";
        model_errs.push(("moderated_grading", "Moderated grading", msg, msg));
    }

    let grader_count = match ap.get("grader_count") {
        Some(Param::Null) => None,
        Some(p) => match p.text().map(str::trim) {
            None | Some("") => None,
            Some(s) => Some(crate::api::paginate::ruby_to_i128(s) as i32),
        },
        None => cur_gc.or(Some(0)),
    };
    let grader_count = match grader_count {
        Some(c) if c > 0 => c,
        _ => {
            model_errs.push(("grader_count", "Grader count", "greater_than", "must be greater than 0"));
            0
        }
    };

    let grader_section_id = match ap.get("grader_section_id") {
        None => cur_gs,
        Some(Param::Null) => None,
        Some(p) => match p.text().map(str::trim) {
            None | Some("") => None,
            Some(s) => {
                let id = crate::api::paginate::ruby_to_i128(s) as i64;
                if id == 0 { None } else { Some(id) }
            }
        },
    };
    if let Some(sec_id) = grader_section_id {
        if canvas_db::assignments_store::find_active_section(pool, course_id, Some(sec_id)).await?.is_none() {
            let msg = "must be active and in same course as assignment";
            model_errs.push(("grader_section", "Grader section", msg, msg));
        } else if let Some(fg) = final_grader_id.filter(|fg| Some(*fg) != cur_fg) {
            if !canvas_db::assignments_store::user_enrolled_in_section(pool, course_id, sec_id, fg).await? {
                let msg = "must be enrolled in selected section";
                model_errs.push(("final_grader", "Final grader", msg, msg));
            }
        }
    }

    if !model_errs.is_empty() {
        return Err(PlanError::ModelValidation(model_errs));
    }
    let flag = |k: &str, cur: bool| -> bool {
        match ap.get(k) {
            None | Some(Param::Null) => cur,
            Some(p) => boolean(p),
        }
    };
    Ok(Plan {
        grader_count,
        final_grader_id,
        grader_section_id,
        graders_anonymous_to_graders: flag("graders_anonymous_to_graders", existing.is_some_and(|e| e.graders_anonymous_to_graders)),
        grader_comments_visible_to_graders: flag("grader_comments_visible_to_graders", existing.map_or(true, |e| e.grader_comments_visible_to_graders)),
        grader_names_visible_to_final_grader: flag("grader_names_visible_to_final_grader", existing.map_or(true, |e| e.grader_names_visible_to_final_grader)),
    })
}

/// The save's moderation columns, its audit event and manual posting.
/// `before` is [`audited`] read before the assignment was written (None on create).
pub(super) async fn apply_columns(
    pool: &canvas_db::PgPool,
    asg_id: i64,
    plan: &Plan,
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
    if plan.grader_section_id.is_some() {
        canvas_db::assignments_store::set_assignment_grader_section_id(pool, asg_id, plan.grader_section_id).await?;
    }
    Ok(())
}

/// Audit event + manual post policy for newly created or newly moderated/anonymous assignment.
pub(super) async fn apply_audit_and_policy(
    pool: &canvas_db::PgPool,
    course_id: i64,
    asg_id: i64,
    user_id: Option<i64>,
    before: Option<&[(String, Value)]>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    audit(pool, asg_id, user_id, before, now).await?;
    canvas_db::assignments_store::ensure_assignment_post_policy(pool, course_id, asg_id, true, now).await?;
    Ok(())
}

/// `create_assignment_created_audit_event!` (no `before`) or
/// `create_assignment_updated_audit_event!` for an auditable assignment.
pub(super) async fn audit(
    pool: &canvas_db::PgPool,
    asg_id: i64,
    user_id: Option<i64>,
    before: Option<&[(String, Value)]>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let after = audited(pool, asg_id).await.map_err(Fallback::after_write)?;
    let mut payload = Map::new();
    let event_type = match before {
        Some(before) => {
            // `became_auditable?`: every set attribute, else `saved_changes.slice`
            let flag = |list: &[(String, Value)], key: &str| {
                list.iter().any(|(k, v)| k == key && v.as_bool() == Some(true))
            };
            let became = (!flag(before, "anonymous_grading") && flag(&after, "anonymous_grading"))
                || (!flag(before, "moderated_grading") && flag(&after, "moderated_grading"));
            for ((k, old), (_, new)) in before.iter().zip(&after) {
                if if became { !new.is_null() } else { old != new } {
                    payload.insert(k.clone(), json!([old, new]));
                }
            }
            "assignment_updated"
        }
        None => {
            for (k, new) in &after {
                if !new.is_null() {
                    payload.insert(k.clone(), new.clone());
                }
            }
            "assignment_created"
        }
    };
    if user_id.is_some() && !payload.is_empty() {
        canvas_db::assignments_store::insert_assignment_audit_event(
            pool,
            asg_id,
            user_id,
            event_type,
            &Value::Object(payload).to_string(),
            now,
        )
        .await?;
    }
    Ok(())
}

/// `AUDITABLE_ATTRIBUTES` as JSON values (formats `due_at` as Rails UTC ISO8601).
pub(super) async fn audited(pool: &canvas_db::PgPool, asg_id: i64) -> Result<Vec<(String, Value)>, Fallback> {
    let v: Value = canvas_db::assignments_submittable::auditable_attributes_json(pool, asg_id)
        .await?
        .and_then(|t| serde_json::from_str(&t).ok())
        .ok_or(Fallback::NOT_FOUND)?;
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
    // a float column prints as one (`10.0`), which `json_build_object` drops;
    // `due_at` from PG `json_build_object` is `YYYY-MM-DDTHH:MM:SS(.ffffff)` without `Z`
    Ok(KEYS
        .iter()
        .map(|k| {
            let val = match (*k, v[*k].as_f64(), v[*k].as_str()) {
                ("points_possible", Some(f), _) => json!(f),
                ("due_at", _, Some(s)) => {
                    let base = s.split('.').next().unwrap_or(s);
                    let iso = if base.ends_with('Z') { base.to_string() } else { format!("{base}Z") };
                    Value::String(iso)
                }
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
