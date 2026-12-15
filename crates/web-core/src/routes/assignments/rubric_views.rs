//! The part of `routes::assignments::rubric_views` other areas use; the rest is in
//! rust/crates/web-assignments/src/routes/assignments/rubric_views.rs.

use canvas_core::yaml::Value as YamlVal;
use canvas_db::assignments_store as store;
use canvas_db::serializer_assignment_rows as adb;
use canvas_db::speedgrader_rows as sgdb;
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};
use canvas_db::PgPool;

use crate::api::Fallback;
use crate::page::CourseShell;

pub struct ActiveRubricCtx {
    pub assoc: sgdb::SgRubricAssociation,
    pub rubric: sgdb::SgRubric,
    pub assessments_count: i64,
    pub can_update_assoc: bool,
    pub can_delete_assoc: bool,
    pub can_update_rubric: bool,
    pub data_json: Value,
}

pub fn json_number_f64(f: f64) -> Value {
    if !f.is_finite() {
        return Value::Null;
    }
    json!(f)
}

pub fn yaml_to_json(v: &YamlVal) -> Result<Value, Fallback> {
    // `as_json`, as checked against Rails in canvas-core's psych_diff
    crate::api::raised::yaml_json(v)
}

pub fn decode_rubric_data(raw: Option<&str>) -> Result<Value, Fallback> {
    match raw.filter(|s| !s.trim().is_empty()) {
        None => Ok(Value::Array(vec![])),
        Some(s) => {
            let doc = crate::api::raised::yaml(s)?;
            yaml_to_json(&doc)
        }
    }
}

/// Rubric#update checks the rubric's owner. The association still checks
/// the course in which the assignment is being edited.
pub async fn can_update_rubric(
    ctx: &crate::ctx::Ctx,
    rubric: &sgdb::SgRubric,
    user_id: i64,
    course_id: i64,
    can_edit_here: bool,
) -> Result<bool, Fallback> {
    use canvas_policy::coursework_facts::CourseworkScope;
    use canvas_policy::enrollment_facts::GroupScope;
    use canvas_policy::ids::{AccountId, CourseId, UserId};

    if rubric.read_only.unwrap_or(false)
        || store::rubric_for_grading_association_count(ctx.app.db.default_pool(), rubric.id).await? >= 2
    {
        return Ok(false);
    }
    let Some(id) = rubric.context_id else { return Ok(false) };
    let me = UserId(user_id);
    let mut scope = GroupScope {
        users: vec![me],
        ..Default::default()
    };
    match rubric.context_type.as_deref() {
        Some("Course") if id == course_id => return Ok(can_edit_here),
        Some("Course") => scope.courses.push(CourseId(id)),
        Some("Account") => scope.accounts.push(AccountId(id)),
        _ => return Ok(false),
    }
    let mut permission = super::CwPerm::load_for_context(ctx, &scope, &CourseworkScope::default(), None).await?;
    permission
        .ask(|p| {
            if rubric.context_type.as_deref() == Some("Course") {
                p.facts.courses.get(&CourseId(id)).is_some_and(|course| {
                    p.grants(course, Some(me), "manage_assignments_edit")
                        || p.grants(course, Some(me), "manage_rubrics")
                })
            } else {
                p.facts.accounts.get(&AccountId(id)).is_some_and(|account| {
                    p.grants(account, Some(me), "manage_assignments_edit")
                        || p.grants(account, Some(me), "manage_rubrics")
                })
            }
        })
        .await
}

pub async fn load_active_rubric(
    req: &crate::page::Req,
    shell: &crate::page::Shell,
    pool: &PgPool,
    ctx: &CourseShell,
    course_id: i64,
    asg_id: i64,
) -> Result<Option<ActiveRubricCtx>, Fallback> {
    let Some(assoc) = sgdb::active_rubric_association_for_assignment(pool, asg_id).await? else {
        return Ok(None);
    };
    let Some(rubric) = sgdb::find_rubric(pool, assoc.rubric_id).await? else {
        return Ok(None);
    };
    if rubric.workflow_state == "deleted" {
        return Ok(None);
    }
    let assessments_count = sgdb::rubric_assessment_count_for_association(pool, assoc.id).await?;
    let can_manage_rubrics = ctx.can("manage_rubrics");
    let can_update_assoc = can_manage_rubrics;
    let can_delete_assoc = can_manage_rubrics;
    let can_update_rubric = can_update_rubric(
        &req.ctx,
        &rubric,
        shell.user.id,
        course_id,
        ctx.can("manage_assignments_edit") || can_manage_rubrics,
    )
    .await?;
    let data_json = decode_rubric_data(rubric.data.as_deref())?;
    Ok(Some(ActiveRubricCtx {
        assoc,
        rubric,
        assessments_count,
        can_update_assoc,
        can_delete_assoc,
        can_update_rubric,
        data_json,
    }))
}

pub async fn insert_enhanced_rubrics_env(
    env: &mut Map<String, Value>,
    pool: &PgPool,
    a_row: &adb::Assignment,
    active: Option<&ActiveRubricCtx>,
    now: NaiveDateTime,
    ai_rubrics: bool,
    rubric_self_assess_ff: bool,
) -> Result<(), Fallback> {
    let has_group_cat = a_row.group_category_id.is_some();
    let self_assess_col = store::assignment_rubric_self_assessment_enabled(pool, a_row.id).await?;
    let rubric_self_assessment_enabled = !has_group_cat && self_assess_col;

    let (assigned_rubric_val, rubric_assoc_val, can_update_self_assess) = if let Some(ar) = active {
        let unassessed = store::rubric_is_unassessed(pool, ar.rubric.id).await?;
        let assoc_count = store::rubric_active_association_count(pool, ar.rubric.id).await?;

        let mut rm = Map::new();
        rm.insert("id".into(), json!(ar.rubric.id));
        rm.insert("title".into(), ar.rubric.title.as_deref().map_or(Value::Null, |s| json!(s)));
        rm.insert("context_id".into(), ar.rubric.context_id.map_or(Value::Null, |v| json!(v)));
        rm.insert(
            "context_type".into(),
            ar.rubric.context_type.as_deref().map_or(Value::Null, |s| json!(s)),
        );
        rm.insert(
            "points_possible".into(),
            ar.rubric.points_possible.map(json_number_f64).unwrap_or(Value::Null),
        );
        rm.insert("reusable".into(), ar.rubric.reusable.map_or(Value::Null, |b| json!(b)));
        rm.insert("public".into(), ar.rubric.public.map_or(Value::Null, |b| json!(b)));
        rm.insert("read_only".into(), ar.rubric.read_only.map_or(Value::Null, |b| json!(b)));
        rm.insert(
            "free_form_criterion_comments".into(),
            ar.rubric.free_form_criterion_comments.map_or(Value::Null, |b| json!(b)),
        );
        rm.insert(
            "hide_score_total".into(),
            ar.rubric.hide_score_total.map_or(Value::Null, |b| json!(b)),
        );
        rm.insert("data".into(), ar.data_json.clone());
        rm.insert(
            "rating_order".into(),
            ar.rubric.rating_order.as_deref().map_or(Value::Null, |s| json!(s)),
        );
        rm.insert(
            "button_display".into(),
            ar.rubric.button_display.as_deref().map_or(Value::Null, |s| json!(s)),
        );
        rm.insert("criteria".into(), ar.data_json.clone());
        rm.insert("unassessed".into(), json!(unassessed));
        rm.insert("can_update".into(), json!(ar.can_update_rubric));
        rm.insert("association_count".into(), json!(assoc_count));

        let mut am = Map::new();
        am.insert("id".into(), json!(ar.assoc.id));
        am.insert("rubric_id".into(), json!(ar.assoc.rubric_id));
        am.insert("association_type".into(), json!(ar.assoc.association_type));
        am.insert("association_id".into(), json!(ar.assoc.association_id));
        am.insert(
            "use_for_grading".into(),
            ar.assoc.use_for_grading.map_or(Value::Null, |b| json!(b)),
        );
        am.insert(
            "summary_data".into(),
            ar.assoc.summary_data.as_deref().map_or(Value::Null, |s| json!(s)),
        );
        am.insert("purpose".into(), ar.assoc.purpose.as_deref().map_or(Value::Null, |s| json!(s)));
        am.insert(
            "hide_score_total".into(),
            ar.assoc.hide_score_total.map_or(Value::Null, |b| json!(b)),
        );
        am.insert("hide_points".into(), ar.assoc.hide_points.map_or(Value::Null, |b| json!(b)));
        am.insert(
            "hide_outcome_results".into(),
            ar.assoc.hide_outcome_results.map_or(Value::Null, |b| json!(b)),
        );
        am.insert("can_update".into(), json!(ar.can_update_assoc));
        am.insert("can_delete".into(), json!(ar.can_delete_assoc));

        let can_upd_sa = if has_group_cat
            || store::rubric_association_has_self_assessment(pool, ar.assoc.id).await?
        {
            false
        } else {
            match store::assignment_earliest_submission_due_date(pool, a_row.id).await? {
                None => true,
                Some(earliest) => now < earliest,
            }
        };

        (Value::Object(rm), Value::Object(am), can_upd_sa)
    } else {
        (Value::Null, Value::Null, false)
    };

    env.insert("ASSIGNMENT_POINTS".into(), json!(a_row.points_possible));
    env.insert("assigned_rubric".into(), assigned_rubric_val);
    env.insert("rubric_association".into(), rubric_assoc_val);
    env.insert(
        "rubric_self_assessment_enabled".into(),
        json!(rubric_self_assessment_enabled),
    );
    env.insert(
        "can_update_rubric_self_assessment".into(),
        json!(can_update_self_assess),
    );
    env.insert("ACCOUNT_LEVEL_MASTERY_SCALES".into(), json!(false));
    env.insert("ai_rubrics_enabled".into(), json!(ai_rubrics));
    env.insert(
        "rubric_self_assessment_ff_enabled".into(),
        json!(rubric_self_assess_ff),
    );
    Ok(())
}
