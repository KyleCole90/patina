//! The deprecated teacher assignment page's pickers
//! (`ui/features/assignments_show_teacher_deprecated`): a course's
//! assignment groups and modules, `first: 200` pages.

use canvas_db::graphql_rows::CourseRow;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use serde_json::{Value, json};

use super::super::helpers::{DEFAULT_MAX_PAGE_SIZE, encode_relay_id, paginate_connection, root_id_arg, var_id, var_str};
use super::super::ops_modules::load_readable_course;
use super::super::raised::db_err;
use super::super::variables::required_variable;
use super::super::{GqlRequest, Outcome};
use super::answer;

/// `(id, name, position)` of one connection node.
type Row = (i64, Option<String>, Option<i32>);

/// `GetCourseAssignmentGroups`: `assignment_groups.where(workflow_state: "available")`.
pub(super) async fn assignment_groups(req: &GqlRequest) -> Outcome {
    let course = match readable_course(req).await? {
        Ok(course) => course,
        Err(out) => return out,
    };
    let pool = req.call.ctx.app.db.default_pool();
    let rows: Vec<Row> = canvas_db::graphql_rows::gradebook_assignment_groups(pool, course.id)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|g| (g.id, g.name, g.position))
        .collect();
    connection(req, &course, "assignmentGroupsConnection", "AssignmentGroup", &rows)
}

/// `GetCourseModulesDeprecated`: `modules_visible_to(current_user)`.
pub(super) async fn modules(req: &GqlRequest) -> Outcome {
    let course = match readable_course(req).await? {
        Ok(course) => course,
        Err(out) => return out,
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(row) = canvas_db::modules_rows::find_course(pool, course.id).await.map_err(db_err)? else {
        return answer(req, json!({"course": null}), None);
    };
    let scope = GroupScope {
        users: req.viewer_id().into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = crate::routes::modules::ModPerm::load(&req.call, scope, None, &[], &[]).await?;
    let rows: Vec<Row> = crate::routes::modules::modules_visible_to(pool, &mut perm, &row, req.viewer_id())
        .await?
        .into_iter()
        .map(|m| (m.id, m.name, m.position))
        .collect();
    connection(req, &course, "modulesConnection", "Module", &rows)
}

/// `course(id: $courseId)` when the viewer can read it, else the answer.
async fn readable_course(req: &GqlRequest) -> Result<Result<CourseRow, Outcome>, crate::api::Fallback> {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return Ok(Err(required_variable(req, "courseId")));
    };
    let course_id = match root_id_arg(req, &raw_id, "Course", "course").await {
        Ok(id) => id,
        Err(out) => return Ok(Err(out)),
    };
    Ok(match load_readable_course(req, course_id).await? {
        Some((course, _)) => Ok(course),
        None => Err(answer(req, json!({"course": null}), None)),
    })
}

/// The course with one `first: 200, after: $cursor` connection.
fn connection(req: &GqlRequest, course: &CourseRow, field: &str, kind: &str, rows: &[Row]) -> Outcome {
    let page = paginate_connection(rows, Some(200), var_str(&req.variables, "cursor"), None, None, DEFAULT_MAX_PAGE_SIZE);
    let nodes: Vec<Value> = page
        .edges
        .iter()
        .map(|(_, (id, name, position))| {
            json!({"__typename": kind, "_id": id.to_string(), "id": encode_relay_id(kind, id),
                "name": name, "position": position})
        })
        .collect();
    answer(
        req,
        json!({"course": {
            "__typename": "Course",
            "_id": course.id.to_string(),
            "id": encode_relay_id("Course", course.id),
            field: {
                "__typename": format!("{kind}Connection"),
                "pageInfo": {"__typename": "PageInfo", "endCursor": page.end_cursor, "hasNextPage": page.has_next_page},
                "nodes": nodes,
            },
        }}),
        None,
    )
}
