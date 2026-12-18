//! Direct share (`ui/shared/direct-sharing`): the course picker's
//! assignments, `course.assignmentsConnection` with each one's rubric
//! association.

use std::collections::HashMap;

use canvas_db::graphql_grading as ggdb;
use canvas_db::graphql_w30 as db;
use serde_json::{Value, json};

use super::super::helpers::{DEFAULT_MAX_PAGE_SIZE, encode_relay_id, paginate_connection, root_id_arg, var_id};
use super::super::ops_modules::{course_has_any_right, da_filter_user_ids, load_readable_course};
use super::super::raised::db_err;
use super::super::variables::required_variable;
use super::super::{GqlRequest, Outcome};
use super::answer;

/// `CourseAndModulePicker_AssignmentsByCourseIdQuery`:
/// `Assignments::ScopedToUser` for the viewer, cut to the current grading
/// period (`CurrentGradingPeriodLoader`), in `apply_assignment_order`.
pub(super) async fn assignments_by_course(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return required_variable(req, "courseId");
    };
    let course_id = match root_id_arg(req, &raw_id, "Course", "course").await {
        Ok(id) => id,
        Err(out) => return out,
    };
    let Some((course, facts)) = load_readable_course(req, course_id).await? else {
        return answer(req, json!({"course": null}), None);
    };
    let pool = req.call.ctx.app.db.default_pool();
    let sees_unpublished = course_has_any_right(
        req,
        &facts,
        course.id,
        &["read_as_admin", "manage_assignments_add", "manage_assignments_edit", "manage_assignments_delete"],
    )
    .await?;
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await.map_err(db_err)?.map(|a| a.id);
    let hide_zero = match site_admin {
        Some(id) => super::super::ops_reads::flag_on(req, id, "hide_zero_point_quizzes_option").await?,
        None => false,
    };
    let now = req.call.ctx.clock.now_naive();
    let period = if ggdb::course_has_active_grading_periods(pool, course.id).await.map_err(db_err)? {
        let current = canvas_db::dashboard_rows::current_grading_period_ids_for_courses(pool, &[course.id], now)
            .await
            .map_err(db_err)?;
        Some(current.get(&course.id).copied().flatten())
    } else {
        None
    };
    let mut list = match period {
        // grading periods, none current
        Some(None) => Vec::new(),
        period => ggdb::course_assignments_for_asset_reports(pool, course.id, !sees_unpublished, hide_zero, period.flatten())
            .await
            .map_err(db_err)?,
    };
    if let Some(users) = da_filter_user_ids(req, &facts, course.id).await? {
        let visible = canvas_db::modules_rows::visible_assignment_ids_for_students(pool, course.id, &users)
            .await
            .map_err(db_err)?;
        list.retain(|a| visible.contains(&a.id));
    }
    let page = paginate_connection(&list, None, None, None, None, DEFAULT_MAX_PAGE_SIZE);
    let ids: Vec<i64> = page.edges.iter().map(|(_, a)| a.id).collect();
    let associations: HashMap<i64, (i64, bool)> = db::grading_rubric_associations(pool, &ids)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|(aid, id, active)| (aid, (id, active)))
        .collect();
    let nodes: Vec<Value> = page
        .edges
        .iter()
        .map(|(_, a)| {
            let association = match associations.get(&a.id) {
                Some((id, true)) => json!({"__typename": "RubricAssociation", "_id": id.to_string()}),
                _ => Value::Null,
            };
            json!({
                "__typename": "Assignment",
                "_id": a.id.to_string(),
                "id": encode_relay_id("Assignment", a.id),
                "name": a.title,
                "rubricAssociation": association,
            })
        })
        .collect();
    answer(
        req,
        json!({"course": {
            "__typename": "Course",
            "_id": course.id.to_string(),
            "id": encode_relay_id("Course", course.id),
            "name": course.name,
            "assignmentsConnection": {"__typename": "AssignmentConnection", "nodes": nodes},
        }}),
        None,
    )
}
