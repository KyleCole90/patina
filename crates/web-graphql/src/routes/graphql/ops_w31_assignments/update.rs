//! `Mutations::UpdateAssignment` (`SetWorkflow`, `SaveAssignment`): the
//! state change (`ensure_restored`, `ensure_destroyed`), then
//! `update_api_assignment` through the ported REST update.

use canvas_db::graphql_reads as rdb;
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{CourseId, UserId};
use serde_json::{Map, Value, json};

use super::super::helpers::{Prepared, prepare_relay_or_legacy_id, root_field_error, var_id};
use super::super::ops_w12_inbox::{RestResult, rest_call};
use super::super::raised::db_err;
use super::super::variables::required_variable;
use super::super::{GqlRequest, Outcome, flag_env};
use super::answer;
use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;
use crate::routes::assignments::api_crud::{self, UpdateCaller, UpdateEntry};

const FIELD: &str = "updateAssignment";

/// The mutation's input from the document's variables: `SetWorkflow`
/// sends `{id, state: $workflow}`, `SaveAssignment` each field as its
/// own variable. A variable the request leaves out is no input key.
fn input(req: &GqlRequest, set_workflow: bool) -> Result<Map<String, Value>, &'static str> {
    let mut input = Map::new();
    if set_workflow {
        match req.variables.get("workflow") {
            Some(v) if !v.is_null() => {
                input.insert("state".into(), v.clone());
            }
            _ => return Err("workflow"),
        }
        return Ok(input);
    }
    for key in ["name", "description", "dueAt", "unlockAt", "lockAt", "pointsPossible", "state", "assignmentOverrides"] {
        if let Some(v) = req.variables.get(key) {
            input.insert(key.into(), v.clone());
        }
    }
    Ok(input)
}

pub(super) async fn update_assignment(req: &GqlRequest, set_workflow: bool) -> Outcome {
    let Some(raw) = var_id(&req.variables, "id") else {
        return required_variable(req, "id");
    };
    let input = match input(req, set_workflow) {
        Ok(input) => input,
        Err(var) => return required_variable(req, var),
    };
    // `GraphQLHelpers.parse_relay_or_legacy_id(input[:id], "Assignment")`
    let id_text = match prepare_relay_or_legacy_id(&raw, "Assignment") {
        Prepared::Id(t) => t,
        _ => return Err(Fallback::raised("GraphQLHelpers::InvalidIDError", "expected an id for Assignment".into())),
    };
    let pool = req.call.ctx.app.db.default_pool();
    // `Assignment.find`: an `Assignment` row of any state
    let row = match crate::api::find::find_id(&id_text) {
        Ok(Some(id)) => rdb::student_assignment(pool, id).await.map_err(db_err)?.filter(|a| a.kind.as_deref() == Some("Assignment")),
        _ => None,
    };
    let Some(a) = row else {
        return root_field_error(req, FIELD, &format!("assignment not found: {id_text}"));
    };
    let (can_update, can_delete) = rights(req, &a).await?;
    if !can_update {
        return root_field_error(req, FIELD, "insufficient permission");
    }

    let mut ap = Map::new();
    let mut destroy = false;
    let mut restore = false;
    let mut restored = false;
    if let Some(state) = input.get("state") {
        match state.as_str() {
            Some(s @ ("published" | "unpublished")) => {
                ap.insert("published".into(), json!(s == "published"));
                restore = true;
            }
            Some("deleted") => destroy = true,
            other => {
                return Err(Fallback::raised(
                    "RuntimeError",
                    format!("unable to handle state change: {}", other.unwrap_or_default()),
                ));
            }
        }
    }
    for (k, v) in &input {
        match k.as_str() {
            "name" | "description" => {
                ap.insert(k.clone(), v.clone());
            }
            "pointsPossible" => {
                ap.insert("points_possible".into(), v.clone());
            }
            "dueAt" | "unlockAt" | "lockAt" => {
                let key = match k.as_str() {
                    "dueAt" => "due_at",
                    "unlockAt" => "unlock_at",
                    _ => "lock_at",
                };
                ap.insert(key.into(), v.clone());
            }
            "assignmentOverrides" => {
                let list = match overrides(req, v) {
                    Ok(list) => list,
                    Err(out) => return out,
                };
                ap.insert("assignment_overrides".into(), list);
            }
            _ => {}
        }
    }

    let course_id = a.context_id;
    if restore && a.workflow_state == "deleted" {
        // `ensure_restored`
        if !can_delete {
            return root_field_error(req, FIELD, "insufficient permission");
        }
        // `@working_assignment.restore`
        use crate::routes::context_pages::undelete::Restore;
        let zone = crate::time_parse::request_zone(&req.call.ctx).await?;
        if let Some(plan) = Restore::plan_found(&req.call, course_id, a.id, &zone).await? {
            plan.apply(&req.call, &zone).await.map_err(Fallback::after_write)?;
            restored = true;
        }
    }
    if destroy {
        // `ensure_destroyed`
        if !can_delete {
            return root_field_error(req, FIELD, "insufficient permission");
        }
        if a.workflow_state != "deleted" {
            destroy_assignment(req, course_id, a.id).await?;
        }
    }

    // `update_api_assignment`: with nothing to change, `save!` only runs the touches
    let saved = if ap.is_empty() {
        true
    } else {
        let mut params = Map::new();
        params.insert("assignment".into(), Value::Object(ap));
        let result = rest_call(req, params, |call| {
            api_crud::update_action_as(call, course_id.to_string(), a.id.to_string(), None, UpdateCaller::Rest, UpdateEntry::Mutation { restored })
        })
        .await?;
        matches!(result, RestResult::Ok(_))
    };
    let assignment = if saved {
        // the save's `touch_assignment_group` and `touch_context`, which
        // run even when nothing changed
        let pool = req.call.ctx.app.db.default_pool();
        let now = req.call.ctx.clock.now_naive();
        canvas_db::assignments_store::touch_assignment_group_of(pool, a.id, now).await.map_err(Fallback::after_write)?;
        canvas_db::assignments_store::touch_course(pool, course_id, now).await.map_err(Fallback::after_write)?;
        payload_assignment(req, a.id).await?
    } else {
        Value::Null
    };
    answer(
        req,
        json!({FIELD: {"__typename": "UpdateAssignmentPayload", "assignment": assignment, "errors": Value::Null}}),
        None,
    )
}

/// `prepare_overrides!`: each override's ids parsed, as API params.
fn overrides(req: &GqlRequest, v: &Value) -> Result<Value, Outcome> {
    let items = super::super::helpers::list_items(Some(v)).to_vec();
    let mut out = Vec::with_capacity(items.len());
    for mut row in items {
        if let Value::Object(m) = &mut row {
            // `override.delete :id` when blank
            if m.get("id").is_some_and(|v| v.is_null() || v.as_str().is_some_and(|t| t.trim().is_empty())) {
                m.remove("id");
            }
            for (key, kind) in [("id", "AssignmentOverride"), ("groupId", "Group")] {
                let Some(raw) = m.get(key).filter(|v| !v.is_null()).map(super::super::helpers::id_text) else { continue };
                if raw.trim().is_empty() {
                    continue;
                }
                match prepare_relay_or_legacy_id(&raw, kind) {
                    Prepared::Id(t) => {
                        m.insert(key.into(), Value::String(t));
                    }
                    _ => {
                        return Err(Err(Fallback::raised(
                            "GraphQLHelpers::InvalidIDError",
                            format!("expected an id for {kind}"),
                        )));
                    }
                }
            }
            if let Some(ids) = m.get("studentIds").filter(|v| !v.is_null()) {
                let mut parsed = Vec::new();
                for id in super::super::helpers::list_items(Some(ids)) {
                    let raw = super::super::helpers::id_text(id);
                    match prepare_relay_or_legacy_id(&raw, "User") {
                        Prepared::Id(t) => parsed.push(Value::String(t)),
                        _ => {
                            return Err(Err(Fallback::raised(
                                "GraphQLHelpers::InvalidIDError",
                                "expected an id for User".into(),
                            )));
                        }
                    }
                }
                m.insert("studentIds".into(), Value::Array(parsed));
            }
        }
        out.push(override_params(&row));
    }
    let _ = req;
    Ok(Value::Array(out))
}

/// `grants_right?(current_user, :update)` and `:delete` on the assignment.
async fn rights(req: &GqlRequest, a: &rdb::StudentAsgRow) -> Result<(bool, bool), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let me = UserId(req.user_id);
    let scope = GroupScope { users: vec![me], courses: vec![CourseId(a.context_id)], ..Default::default() };
    let mut facts = load_groups(pool, &scope).await.map_err(db_err)?;
    let cw = CourseworkScope { assignments: vec![a.id], ..Default::default() };
    coursework_facts::load(pool, &mut facts, &cw).await.map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            match facts.coursework.assignments.get(&a.id) {
                Some(x) => (p.grants(x, Some(me), "update"), p.grants(x, Some(me), "delete")),
                None => (false, false),
            }
        })
        .await
        .map_err(db_err)
}

/// `@working_assignment.destroy` (`AbstractAssignment#destroy`).
async fn destroy_assignment(req: &GqlRequest, course_id: i64, asg_id: i64) -> Result<(), Fallback> {
    use crate::routes::assignments::destroy::DestroyPlan;
    let pool = req.call.ctx.app.db.default_pool();
    let Some(course) = canvas_db::serializer_rows::courses(pool, &[course_id]).await.map_err(db_err)?.pop() else {
        return Err(Fallback::NOT_FOUND);
    };
    let Some(existing) = canvas_db::assignments_store::assignment_meta(pool, course_id, asg_id, false).await.map_err(db_err)? else {
        return Err(Fallback::NOT_FOUND);
    };
    let now = req.call.ctx.clock.now_naive();
    let plan = DestroyPlan::plan(&req.call, course_id, &existing, asg_id, None).await?;
    // `Assignment.find` assigned no context, so the deleted save's version
    // doesn't lead with `context_id` (else `DestroyPlan`'s own lead)
    let lead: &[&str] = if existing.points_possible.is_none() && existing.grading_type.as_deref() == Some("not_graded") {
        &["workflow_state", "id", "points_possible", "final_grader_id", "grader_count",
          "grader_names_visible_to_final_grader", "grader_comments_visible_to_graders", "graders_anonymous_to_graders", "grading_type"]
    } else if plan.rubric.is_some() {
        &["workflow_state", "id", "updated_at"]
    } else {
        &["workflow_state", "id", "final_grader_id", "grader_count", "grader_names_visible_to_final_grader",
          "grader_comments_visible_to_graders", "graders_anonymous_to_graders"]
    };
    plan.apply(&req.call, &course, &existing, asg_id, Some(lead), false, now).await
}

/// The payload's `assignment`: the teacher page's fields with the dates
/// overridden for the viewer (`dueAt` and friends apply overrides).
async fn payload_assignment(req: &GqlRequest, asg_id: i64) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(a) = rdb::student_assignment(pool, asg_id).await.map_err(Fallback::after_write)? else {
        return Ok(Value::Null);
    };
    let mut touch = None;
    let base = super::super::ops_reads::resolve_student_assignment_node(req, &a, true, &mut touch).await?;
    let mut node = super::teacher::teacher_fields(req, &a, base).await?;
    apply_dates(req, a.context_id, a.id, &mut node).await?;
    Ok(node)
}

/// Assignment and checkpoint dates use the same viewer-specific policy.
pub(in super::super) async fn apply_dates(req: &GqlRequest, course_id: i64, id: i64, node: &mut Value) -> Result<(), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let me = UserId(req.user_id);
    let scope = GroupScope { users: vec![me], courses: vec![CourseId(course_id)], ..Default::default() };
    let mut facts = load_groups(pool, &scope).await.map_err(db_err)?;
    let cw = CourseworkScope { assignments: vec![id], ..Default::default() };
    coursework_facts::load(pool, &mut facts, &cw).await.map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let dates = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            facts.coursework.assignments.get(&id).map(|x| p.assignment_overridden_dates(x, req.viewer_id().map(UserId)))
        })
        .await
        .map_err(db_err)?;
    if let (Some((unlock, lock, due)), Some(m)) = (dates, node.as_object_mut()) {
        let iso = |t: Option<canvas_db::civil_date::WideTime>| t.map_or(Value::Null, |t| json!(super::super::helpers::iso8601(t)));
        m.insert("dueAt".into(), iso(due));
        m.insert("unlockAt".into(), iso(unlock));
        m.insert("lockAt".into(), iso(lock));
    }
    Ok(())
}

/// An override input as API params: `input.to_h`'s snake_case keys.
fn override_params(row: &Value) -> Value {
    let Value::Object(m) = row else { return row.clone() };
    let snake = |k: &str| {
        let mut out = String::with_capacity(k.len() + 4);
        for c in k.chars() {
            if c.is_ascii_uppercase() {
                out.push('_');
                out.push(c.to_ascii_lowercase());
            } else {
                out.push(c);
            }
        }
        out
    };
    Value::Object(m.iter().map(|(k, v)| (snake(k), v.clone())).collect())
}
