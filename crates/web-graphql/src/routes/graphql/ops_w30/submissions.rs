//! `SubmissionSearch` on an assignment: the SpeedGrader discussion
//! submissions and the submission comments tray.

use canvas_db::graphql_w30 as db;
use canvas_flags::Target;
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{CourseId, UserId};
use serde_json::{Value, json};

use super::super::helpers::{encode_relay_id, legacy_node_id, root_id_arg, var_id};
use super::super::raised::db_err;
use super::super::variables::required_variable;
use super::super::{GqlRequest, Outcome, flag_env};
use super::answer;
use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;

/// `GetSubmissionByAssignmentQuery`: `legacyNode(type: Assignment)` and its
/// `submissionsConnection` with no arguments.
pub(super) async fn submissions_by_assignment(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "assignmentId") else {
        return required_variable(req, "assignmentId");
    };
    let id = match legacy_node_id(req, &raw_id, "Assignment").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };
    let node = match search(req, id, None).await? {
        Some((a, nodes)) => assignment_json(&a, nodes),
        None => Value::Null,
    };
    answer(req, json!({"legacyNode": node}), None)
}

/// `GetSubmissionForComments`: `assignment(id:)` and its
/// `submissionsConnection(filter: {userId:})`.
pub(super) async fn for_comments(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "assignmentId") else {
        return required_variable(req, "assignmentId");
    };
    let Some(raw_user) = var_id(&req.variables, "userId") else {
        return required_variable(req, "userId");
    };
    let id = match root_id_arg(req, &raw_id, "Assignment", "assignment").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };
    // `SubmissionSearchFilterInput.userId` has no prepare: `where(user_id: raw)`
    let user = crate::api::find::where_id(&raw_user).unwrap_or(crate::api::find::NO_ROW);
    let node = match search(req, id, Some(user)).await? {
        Some((a, nodes)) => assignment_json(&a, nodes),
        None => Value::Null,
    };
    answer(req, json!({"assignment": node}), None)
}

fn assignment_json(a: &db::W30Assignment, nodes: Vec<Value>) -> Value {
    let (types, expects, non_digital) =
        super::super::ops_reads::submission_type_fields(a.submission_types.as_deref().unwrap_or_default());
    json!({
        "id": encode_relay_id("Assignment", a.id),
        "_id": a.id.to_string(),
        "name": a.title,
        "pointsPossible": a.points_possible,
        "expectsSubmission": expects,
        "nonDigitalSubmission": non_digital,
        "gradingType": super::super::ops_reads::grading_type_value(a.grading_type.as_deref()),
        "submissionTypes": types,
        "groupCategoryId": a.group_category_id,
        "gradeGroupStudentsIndividually": a.grade_group_students_individually,
        "submissionsConnection": {"nodes": nodes, "__typename": "SubmissionConnection"},
        "__typename": "Assignment",
    })
}

/// The `Assignment` row `id` and its `submissionsConnection` nodes
/// (`SubmissionSearch` over the default states, `submitted`,
/// `pending_review` and `graded`, cut to `user` when given), or `None`
/// when it is no assignment the viewer can read.
async fn search(req: &GqlRequest, id: i64, user: Option<i64>) -> Result<Option<(db::W30Assignment, Vec<Value>)>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(a) = db::assignment(pool, id).await.map_err(db_err)? else {
        return Ok(None);
    };
    // both roots load `Assignment` rows only
    if a.type_name.as_deref() != Some("Assignment") {
        return Ok(None);
    }
    let course_id = (a.context_type == "Course").then_some(a.context_id);
    let viewer = UserId(req.user_id);
    let scope = GroupScope {
        users: vec![viewer],
        courses: course_id.into_iter().map(CourseId).collect(),
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope).await.map_err(db_err)?;
    let mut cw = CourseworkScope { assignments: vec![a.id], ..Default::default() };
    coursework_facts::load(pool, &mut facts, &cw).await.map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let course_rights = |p: &Policy, right: &str| {
        course_id.is_some_and(|c| facts.courses.get(&CourseId(c)).is_some_and(|c| p.grants(c, Some(viewer), right)))
    };
    let (can_read, manage_or_view, view_all, read_grades, roster, admin) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let read = facts.coursework.assignments.get(&a.id).is_some_and(|x| p.grants(x, Some(viewer), "read"));
            let any = |rights: &[&str]| rights.iter().any(|r| course_rights(&p, r));
            (
                read,
                any(&["manage_grades", "view_all_grades"]),
                course_rights(&p, "view_all_grades"),
                course_rights(&p, "read_grades"),
                course_rights(&p, "read_roster"),
                any(&["read_as_admin", "view_all_grades", "manage_grades", "manage_students", "allow_course_admin_actions"]),
            )
        })
        .await
        .map_err(db_err)?;
    if !can_read {
        return Ok(None);
    }

    // `SubmissionSearch#add_filters`: graders and participating observers see
    // the users visible to them, others with `read_grades` their own row.
    let mut users: Vec<i64> = match course_id {
        Some(cid) if manage_or_view
            || canvas_db::graphql_grading::is_participating_observer(pool, cid, req.user_id).await.map_err(db_err)? =>
        {
            let vis = super::super::helpers::EnrollmentVisibility::load(pool, cid, req.user_id, roster, admin).await?;
            canvas_db::graphql_rows::course_current_user_enrollments(pool, cid)
                .await
                .map_err(db_err)?
                .into_iter()
                .filter(|e| e.workflow_state != "inactive"
                    && vis.user_scope_admits(e.course_section_id, &e.enrollment_type, &e.workflow_state, e.id))
                .map(|e| e.id)
                .collect()
        }
        Some(_) if read_grades => vec![req.user_id],
        _ => Vec::new(),
    };
    if let Some(user) = user {
        users.retain(|u| *u == user);
    }
    let anonymize = anonymize_students(pool, &a).await?;
    let subs = db::assignment_submissions(pool, a.id, &["submitted", "pending_review", "graded"], &users, anonymize)
        .await
        .map_err(db_err)?;

    // the grade fields need `Submission#user_can_read_grade?`
    cw.submissions = subs.iter().map(|s| s.id).collect();
    coursework_facts::load(pool, &mut facts, &cw).await.map_err(db_err)?;
    let honor_anonymous = match env.site_admin_id {
        Some(sa) => {
            let target = Target::account(&env, sa).await.map_err(db_err)?;
            env.feature_enabled(&target, "graphql_honor_anonymous_grading").await.unwrap_or(false)
        }
        None => false,
    };
    let quiz_anonymous = new_quizzes_anonymous_participants(a.settings.as_deref());
    let readable: Vec<bool> = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            subs.iter()
                .map(|s| facts.coursework.submissions.get(&s.id).is_some_and(|x| p.submission_user_can_read_grade(x, Some(viewer), false)))
                .collect()
        })
        .await
        .map_err(db_err)?;
    let nodes: Vec<Value> = subs
        .iter()
        .zip(readable)
        .map(|(s, can_read_grade)| {
            // `Submission#can_read_submission_user_name?`
            let names = !(s.user_id != req.user_id && (anonymize || quiz_anonymous))
                && (!a.anonymous_peer_reviews || s.user_id == req.user_id || view_all);
            let user = if honor_anonymous && !names {
                Value::Null
            } else {
                json!({
                    "id": encode_relay_id("User", s.user_id), "_id": s.user_id.to_string(),
                    "name": s.user_name, "__typename": "User",
                })
            };
            json!({
                "_id": s.id.to_string(),
                "id": encode_relay_id("Submission", s.id),
                "grade": if can_read_grade { json!(s.grade) } else { Value::Null },
                "score": if can_read_grade { json!(s.score) } else { Value::Null },
                "state": s.workflow_state,
                "attempt": s.attempt.unwrap_or(0),
                "gradingStatus": grading_status(s),
                "user": user,
                "__typename": "Submission",
            })
        })
        .collect();
    Ok(Some((a, nodes)))
}

/// `Submission#grading_status`.
fn grading_status(s: &db::W30Submission) -> Value {
    let excused = s.excused == Some(true);
    let graded = excused || (s.score.is_some() && s.workflow_state == "graded");
    let needs_grading = s.submission_type.is_some()
        && (s.workflow_state == "pending_review"
            || (matches!(s.workflow_state.as_str(), "submitted" | "graded")
                && (s.score.is_none() || s.grade_matches_current_submission != Some(true))));
    match () {
        _ if excused => json!("excused"),
        _ if s.workflow_state == "pending_review" => json!("needs_review"),
        _ if needs_grading => json!("needs_grading"),
        _ if graded => json!("graded"),
        _ => Value::Null,
    }
}

/// `AbstractAssignment#anonymize_students?`
async fn anonymize_students(pool: &canvas_db::PgPool, a: &db::W30Assignment) -> Result<bool, crate::api::Fallback> {
    if !a.anonymous_grading {
        return Ok(false);
    }
    if a.moderated_grading {
        return Ok(a.grades_published_at.is_none());
    }
    Ok(!canvas_db::graphql_grading::unposted_anonymous_assignment_ids(pool, &[a.id])
        .await
        .map_err(db_err)?
        .is_empty())
}

/// `AbstractAssignment#new_quizzes_anonymous_participants?`
fn new_quizzes_anonymous_participants(settings: Option<&str>) -> bool {
    let Some(v) = settings.and_then(|s| serde_json::from_str::<Value>(s).ok()) else {
        return false;
    };
    match &v["new_quizzes"]["anonymous_participants"] {
        Value::Bool(b) => *b,
        Value::String(s) => matches!(s.as_str(), "true" | "1" | "t"),
        Value::Number(n) => n.as_i64() == Some(1),
        _ => false,
    }
}
