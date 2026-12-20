//! `GetTeacherAssignment`, `GetTeacherAssignmentDeprecated` and
//! `SearchStudents`: `assignment(id:)` with the teacher page's fields.

use canvas_db::graphql_reads as rdb;
use canvas_db::graphql_w31_assignments as db;
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{CourseId, UserId};
use serde_json::{Value, json};

use super::super::helpers::{DEFAULT_MAX_PAGE_SIZE, EnrollmentVisibility, encode_relay_id, opt_iso8601, paginate_connection, var_id};
use super::super::raised::db_err;
use super::super::variables::required_variable;
use super::super::{GqlRequest, Outcome, flag_env};
use super::answer;
use super::search::{self, NodeOpts, Options};
use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;

/// The document's `submissionsConnection(filter: {states:})`.
const PAGE_STATES: &[&str] = &["submitted", "unsubmitted", "graded", "ungraded", "pending_review"];

/// `assignment(id: $assignmentLid)`: the assignment row and the error
/// for a malformed id, or the root's answer.
async fn root(req: &GqlRequest, var: &str) -> Result<Result<(Option<rdb::StudentAsgRow>, Option<Value>), Outcome>, Fallback> {
    let Some(raw) = var_id(&req.variables, var) else {
        return Ok(Err(required_variable(req, var)));
    };
    let pool = req.call.ctx.app.db.default_pool();
    let (aid, error) = match super::super::ops_reads::node_id_arg(req, &req.raw_query, &raw, "Assignment", "assignment").await? {
        Ok(aid) => (aid, None),
        Err(e) => (None, Some(json!([e]))),
    };
    let row = match aid {
        Some(aid) => rdb::student_assignment(pool, aid).await.map_err(db_err)?,
        None => None,
    };
    Ok(Ok((row, error)))
}

/// `GetTeacherAssignment` and `GetTeacherAssignmentDeprecated`.
pub(super) async fn teacher_assignment(req: &GqlRequest) -> Outcome {
    let (row, error) = match root(req, "assignmentLid").await? {
        Ok(found) => found,
        Err(out) => return out,
    };
    let pool = req.call.ctx.app.db.default_pool();
    let mut touch = None;
    let node = match &row {
        Some(a) => match super::super::ops_reads::assignment_can_read(req, a).await? {
            (true, read_as_admin) => {
                let base = super::super::ops_reads::resolve_student_assignment_node(req, a, read_as_admin, &mut touch).await?;
                Some(teacher_fields(req, a, base).await?)
            }
            _ => None,
        },
        None => None,
    };
    if let Some((aid, unlock_at)) = touch {
        super::super::ops_reads::touch_on_unlock(pool, aid, unlock_at, req.call.ctx.clock.now_naive()).await?;
    }
    answer(req, json!({"assignment": node.unwrap_or(Value::Null)}), error)
}

/// `SearchStudents`: `assignment(id:)` and its filtered, sorted
/// `submissionsConnection`.
pub(super) async fn search_students(req: &GqlRequest) -> Outcome {
    let (row, error) = match root(req, "assignmentId").await? {
        Ok(found) => found,
        Err(out) => return out,
    };
    let pool = req.call.ctx.app.db.default_pool();
    let node = match &row {
        Some(a) if super::super::ops_reads::assignment_can_read(req, a).await?.0 => {
            let Some(t) = db::teacher_assignment(pool, a.id).await.map_err(db_err)? else {
                return Err(Fallback::AFTER_WRITE);
            };
            let rights = search::rights(req, a.context_id).await?;
            let opts = Options {
                states: PAGE_STATES.iter().map(|s| (*s).to_string()).collect(),
                enrollment_types: Some(vec!["StudentEnrollment".into()]),
                user_search: req.variables.get("userSearch").and_then(Value::as_str).map(str::to_string),
                orders: orders(req.variables.get("orderBy")),
            };
            let ids = match search::search(req, a, &t, &rights, &opts).await? {
                Ok(ids) => ids,
                Err(res) => return Ok(res),
            };
            let page = paginate_connection(&ids, None, None, None, None, DEFAULT_MAX_PAGE_SIZE);
            let ids: Vec<i64> = page.edges.iter().map(|(_, id)| **id).collect();
            let history = ["graded", "pending_review", "submitted", "ungraded"];
            let nodes = search::nodes(req, a, &t, &rights, &ids, &NodeOpts { history_states: Some(&history) }).await?;
            json!({
                "__typename": "Assignment",
                "id": encode_relay_id("Assignment", a.id),
                "submissionsConnection": {"__typename": "SubmissionConnection", "nodes": nodes},
            })
        }
        _ => Value::Null,
    };
    answer(req, json!({"assignment": node}), error)
}

/// `orderBy: [SubmissionSearchOrder!]` (a single object coerces to a list).
fn orders(v: Option<&Value>) -> Vec<(String, bool)> {
    let items: Vec<&Value> = match v {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(o @ Value::Object(_)) => vec![o],
        _ => vec![],
    };
    items
        .into_iter()
        .filter_map(|o| Some((o.get("field")?.as_str()?.to_string(), o.get("direction").and_then(Value::as_str) == Some("descending"))))
        .collect()
}

/// The student page's assignment node with the teacher page's fields.
pub(in super::super) async fn teacher_fields(req: &GqlRequest, a: &rdb::StudentAsgRow, mut node: Value) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(t) = db::teacher_assignment(pool, a.id).await.map_err(db_err)? else {
        return Ok(Value::Null);
    };
    let course_id = a.context_id;
    let me = UserId(req.user_id);
    let scope = GroupScope { users: vec![me], courses: vec![CourseId(course_id)], ..Default::default() };
    let facts = load_groups(pool, &scope).await.map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let (manage_assignments, manage_grades, read_as_admin) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let can = |r: &str| facts.courses.get(&CourseId(course_id)).is_some_and(|c| p.grants(c, Some(me), r));
            (
                ["manage_assignments_add", "manage_assignments_edit", "manage_assignments_delete"].iter().any(|r| can(r)),
                can("manage_grades"),
                can("read_as_admin"),
            )
        })
        .await
        .map_err(db_err)?;

    let (total, graded) = if manage_assignments {
        let (t, g) = db::submission_totals(pool, a.id).await.map_err(db_err)?;
        (json!(t), json!(g))
    } else {
        (Value::Null, Value::Null)
    };
    let needs_grading = if manage_grades {
        let api = crate::routes::assignments::api_crud::assignment_api_json(&req.call, course_id, a.id).await?;
        api.get("needs_grading_count").cloned().unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let has_submitted = rdb::assignment_submission_meta(pool, &[a.id])
        .await
        .map_err(db_err)?
        .first()
        .is_some_and(|(_, _, has)| *has);
    let modules: Vec<Value> = db::assignment_modules(pool, a.id)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|(id, name)| json!({"__typename": "Module", "id": encode_relay_id("Module", id), "_id": id.to_string(), "name": name}))
        .collect();
    let items = match t.submission_types.as_deref() {
        Some("online_quiz") => match t.quiz_id {
            Some(q) => Some(db::module_item_tags(pool, "Quizzes::Quiz", q).await.map_err(db_err)?),
            None => None,
        },
        Some("discussion_topic") => match t.topic_id {
            Some(d) => Some(db::module_item_tags(pool, "DiscussionTopic", d).await.map_err(db_err)?),
            None => None,
        },
        _ => Some(db::module_item_tags(pool, "Assignment", a.id).await.map_err(db_err)?),
    };
    let module_items = items.map_or(Value::Null, |items| {
        Value::Array(
            items
                .into_iter()
                .map(|(id, title)| json!({"__typename": "ModuleItem", "id": encode_relay_id("ModuleItem", id), "_id": id.to_string(), "title": title}))
                .collect(),
        )
    });
    let group = match db::assignment_group(pool, a.id).await.map_err(db_err)? {
        Some((id, name)) => json!({"__typename": "AssignmentGroup", "id": encode_relay_id("AssignmentGroup", id), "_id": id.to_string(), "name": name}),
        None => Value::Null,
    };
    let overrides = overrides(req, a, read_as_admin).await?;
    let course = course_json(req, course_id).await?;

    let rights = search::rights(req, course_id).await?;
    let opts = Options { states: PAGE_STATES.iter().map(|s| (*s).to_string()).collect(), ..Default::default() };
    let ids = match search::search(req, a, &t, &rights, &opts).await? {
        Ok(ids) => ids,
        Err(_) => Vec::new(),
    };
    let page = paginate_connection(&ids, None, None, None, None, DEFAULT_MAX_PAGE_SIZE);
    let page_ids: Vec<i64> = page.edges.iter().map(|(_, id)| **id).collect();
    let nodes = search::nodes(req, a, &t, &rights, &page_ids, &NodeOpts { history_states: None }).await?;
    let submissions = json!({
        "__typename": "SubmissionConnection",
        "pageInfo": {"__typename": "TotalCountPageInfo", "startCursor": page.start_cursor, "endCursor": page.end_cursor,
            "hasNextPage": page.has_next_page, "hasPreviousPage": page.has_previous_page},
        "nodes": nodes,
    });

    let anonymize = search::anonymize_students(pool, &t).await?;
    if let Some(m) = node.as_object_mut() {
        m.insert("__typename".into(), json!("Assignment"));
        m.insert("id".into(), json!(encode_relay_id("Assignment", a.id)));
        m.insert("_id".into(), json!(a.id.to_string()));
        m.insert("state".into(), json!(a.workflow_state));
        m.insert("totalSubmissions".into(), total);
        m.insert("totalGradedSubmissions".into(), graded);
        m.insert("needsGradingCount".into(), needs_grading);
        m.insert("onlyVisibleToOverrides".into(), json!(t.only_visible_to_overrides));
        m.insert("suppressAssignment".into(), json!(t.suppress_assignment));
        m.insert(
            "peerReviews".into(),
            json!({"__typename": "PeerReviews", "enabled": t.peer_reviews, "count": t.peer_review_count}),
        );
        m.insert("assignmentGroup".into(), group);
        m.insert("modules".into(), Value::Array(modules));
        m.insert("moduleItems".into(), module_items);
        m.insert("anonymizeStudents".into(), json!(anonymize));
        m.insert("course".into(), course);
        m.insert("assignmentOverrides".into(), overrides);
        m.insert("hasSubmittedSubmissions".into(), json!(has_submitted));
        m.insert("submissionsDownloads".into(), json!(t.submissions_downloads));
        m.insert("submissionsConnection".into(), submissions);
    }
    Ok(node)
}

/// `course { _id modulesConnection(first: 0) assignmentGroupsConnection(first: 0) }`:
/// whether either has a first node.
async fn course_json(req: &GqlRequest, course_id: i64) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(row) = canvas_db::modules_rows::find_course(pool, course_id).await.map_err(db_err)? else {
        return Ok(Value::Null);
    };
    let scope = GroupScope {
        users: req.viewer_id().into_iter().map(UserId).collect(),
        courses: vec![CourseId(course_id)],
        ..Default::default()
    };
    let mut perm = crate::routes::modules::ModPerm::load(&req.call, scope, None, &[], &[]).await?;
    let modules = crate::routes::modules::modules_visible_to(pool, &mut perm, &row, req.viewer_id()).await?;
    let groups = canvas_db::graphql_rows::gradebook_assignment_groups(pool, course_id).await.map_err(db_err)?;
    let page = |n: usize, kind: &str| {
        json!({"__typename": format!("{kind}Connection"), "pageInfo": {"__typename": "PageInfo", "hasNextPage": n > 0}})
    };
    Ok(json!({
        "__typename": "Course",
        "id": encode_relay_id("Course", course_id),
        "_id": course_id.to_string(),
        "modulesConnection": page(modules.len(), "Module"),
        "assignmentGroupsConnection": page(groups.len(), "AssignmentGroup"),
    }))
}

/// `assignmentOverrides`: `AssignmentOverrideApplicator.overrides_for_assignment_and_user`.
async fn overrides(req: &GqlRequest, a: &rdb::StudentAsgRow, read_as_admin: bool) -> Result<Value, Fallback> {
    let items = override_nodes(req, a, read_as_admin).await?;
    let page = paginate_connection(&items, None, None, None, None, DEFAULT_MAX_PAGE_SIZE);
    let nodes: Vec<_> = page.edges.iter().map(|(_, node)| node).collect();
    Ok(json!({
        "__typename": "AssignmentOverrideConnection",
        "pageInfo": {"__typename": "PageInfo", "startCursor": page.start_cursor, "endCursor": page.end_cursor,
            "hasNextPage": page.has_next_page, "hasPreviousPage": page.has_previous_page},
        "nodes": nodes,
    }))
}

pub(in super::super) async fn override_nodes(req: &GqlRequest, a: &rdb::StudentAsgRow, read_as_admin: bool) -> Result<Vec<Value>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let course_id = a.context_id;
    let (been_admin, no_enrollments) = db::course_admin_history(pool, course_id, req.user_id).await.map_err(db_err)?;
    let rows = if (been_admin || no_enrollments) && read_as_admin {
        let rights = search::rights(req, course_id).await?;
        let vis = EnrollmentVisibility::load(pool, course_id, req.user_id, rights.read_roster, rights.admin).await?;
        let visible: Vec<i64> = canvas_db::graphql_rows::course_current_user_enrollments(pool, course_id)
            .await
            .map_err(db_err)?
            .into_iter()
            .filter(|e| e.workflow_state != "inactive" && vis.internal_admits(e.course_section_id, &e.enrollment_type, e.id))
            .map(|e| e.id)
            .collect();
        let mut rows = db::admin_overrides(pool, a.id, &visible).await.map_err(db_err)?;
        if !conditional_release(req, course_id).await? {
            rows.retain(|o| o.set_type.as_deref() != Some("Noop"));
        }
        rows
    } else {
        let ids = student_override_ids(req, a).await?;
        db::overrides_in_order(pool, &ids).await.map_err(db_err)?
    };
    let ids: Vec<i64> = rows.iter().map(|o| o.id).collect();
    let students = db::override_students(pool, &ids).await.map_err(db_err)?;
    let set_ids = |kind: &str| rows.iter().filter(|o| o.set_type.as_deref() == Some(kind)).filter_map(|o| o.set_id).collect::<Vec<_>>();
    let sections = db::set_names(pool, db::SetTable::Sections, &set_ids("CourseSection")).await.map_err(db_err)?;
    let groups = db::set_names(pool, db::SetTable::Groups, &set_ids("Group")).await.map_err(db_err)?;
    let course_name = canvas_db::graphql_rows::find_course(pool, course_id).await.map_err(db_err)?.map(|c| c.name);
    let nodes: Vec<Value> = rows
        .iter()
        .map(|o| {
            let named = |list: &[(i64, Option<String>)], kind: &str| match o.set_id.and_then(|id| list.iter().find(|(i, _)| *i == id)) {
                Some((id, name)) => json!({"__typename": kind, "id": encode_relay_id(kind, id), "_id": id.to_string(), "name": name}),
                None => Value::Null,
            };
            let set = match o.set_type.as_deref() {
                Some("ADHOC") => json!({"__typename": "AdhocStudents", "students": students.iter()
                    .filter(|(ov, _, _)| *ov == o.id)
                    .map(|(_, id, name)| json!({"__typename": "User", "id": encode_relay_id("User", id), "_id": id.to_string(), "name": name}))
                    .collect::<Vec<_>>()}),
                Some("CourseSection") => named(&sections, "Section"),
                Some("Group") => named(&groups, "Group"),
                Some("Course") => json!({"__typename": "Course", "id": encode_relay_id("Course", course_id),
                    "_id": course_id.to_string(), "name": course_name}),
                Some("Noop") => json!({"__typename": "Noop"}),
                _ => Value::Null,
            };
            json!({
                "__typename": "AssignmentOverride",
                "id": encode_relay_id("AssignmentOverride", o.id),
                "_id": o.id.to_string(),
                "title": o.title,
                "assignmentId": o.assignment_id.map(|id| id.to_string()),
                "assignment": o.assignment_id.map(|id| json!({"__typename":"Assignment","_id":id.to_string(),"id":encode_relay_id("Assignment", id)})),
                "contextModule": o.context_module_id.map(|id| json!({"__typename":"Module","_id":id.to_string(),"id":encode_relay_id("Module", id)})),
                "createdAt": opt_iso8601(o.created_at),
                "updatedAt": opt_iso8601(o.updated_at),
                "allDay": o.all_day,
                "allDayDate": opt_iso8601(o.all_day_date),
                "unassignItem": o.unassign_item,
                "setId": o.set_id.map(|id| id.to_string()),
                "setType": o.set_type,
                "dueAt": opt_iso8601(o.due_at),
                "lockAt": opt_iso8601(o.lock_at),
                "unlockAt": opt_iso8601(o.unlock_at),
                "set": set,
            })
        })
        .collect();
    Ok(nodes)
}

/// `ConditionalRelease::Service.enabled_in_context?(course)`
async fn conditional_release(req: &GqlRequest, course_id: i64) -> Result<bool, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let scope = GroupScope { courses: vec![CourseId(course_id)], ..Default::default() };
    let facts = load_groups(pool, &scope).await.map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            super::super::ops_discussions::course_conditional_release(&p, &facts, Some(course_id))
        })
        .await
        .map_err(db_err)
}

/// The student branch of `overrides_for_assignment_and_user`, in priority order.
async fn student_override_ids(req: &GqlRequest, a: &rdb::StudentAsgRow) -> Result<Vec<i64>, Fallback> {
    use canvas_policy::coursework_facts::{self, CourseworkScope};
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
            facts.coursework.assignments.get(&a.id).map(|x| p.assignment_overrides_for_user(x, Some(me))).unwrap_or_default()
        })
        .await
        .map_err(db_err)
}
