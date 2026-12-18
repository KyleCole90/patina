//! The gradebooks' course documents: `GradebookQuery` (the enhanced
//! individual gradebook) and `Gradebook__GetAssignmentGroups` /
//! `Gradebook__GetAssignments` (the default gradebook's stores).

use std::collections::{HashMap, HashSet};

use canvas_core::yaml;
use canvas_db::feature_flags::ContextRef;
use canvas_db::graphql_grading as ggdb;
use canvas_db::graphql_rows::{self as gdb, CourseRow};
use canvas_db::graphql_w31_gradebook::{self as db, GbAssignment};
use canvas_flags::Target;
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::facts::Facts;
use canvas_policy::ids::{CourseId, UserId};
use serde_json::{Map, Value, json};

use super::super::helpers::{
    DEFAULT_MAX_PAGE_SIZE, DEFAULT_PAGE_SIZE, EnrollmentVisibility, VisibilityLevel, invalid_input_error, iso8601, opt_iso8601,
    paginate_connection, relay_id_invalid_input, root_id_arg, var_id, var_str,
};
use super::super::ops_grading::{ALLOWED_GRADING_TYPES, course_feature_enabled, filter_submission_types, json_f64};
use super::super::ops_modules::load_readable_course;
use super::super::raised::db_err;
use super::super::variables::required_variable;
use super::super::{GqlRequest, Outcome, flag_env};
use super::{answer, body_of};
use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;

/// `course(id: $courseId)` when the viewer can read it, else the answer.
pub(super) async fn readable_course(req: &GqlRequest) -> Result<Result<(CourseRow, Facts), Outcome>, Fallback> {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return Ok(Err(required_variable(req, "courseId")));
    };
    let course_id = match root_id_arg(req, &raw_id, "Course", "course").await {
        Ok(id) => id,
        Err(out) => return Ok(Err(out)),
    };
    Ok(match load_readable_course(req, course_id).await? {
        Some(found) => Ok(found),
        None => Err(answer(req, json!({"course": null}), None)),
    })
}

/// A connection's `after:` that graphql-ruby's `Base64Encoder.decode`
/// refuses: `Invalid input` on `pageInfo.hasNextPage`, which nulls `field`.
pub(super) fn bad_cursor(req: &GqlRequest, path: &[&str]) -> Option<Value> {
    let after = var_str(&req.variables, "after").filter(|s| !s.is_empty())?;
    relay_id_invalid_input(after).then(|| json!([invalid_input_error(&req.raw_query, path, after)]))
}

pub(super) fn page_info(page: &super::super::helpers::ConnectionSlice<'_, impl Sized>) -> Value {
    json!({"__typename": "PageInfo", "hasNextPage": page.has_next_page, "endCursor": page.end_cursor})
}

/// `AssignmentGroup#rules_hash`: `drop_lowest`/`drop_highest` by `to_i`,
/// every `never_drop` id.
fn rules_hash(rules: Option<&str>) -> (Option<i64>, Option<i64>, Vec<i64>) {
    let (mut lowest, mut highest, mut never) = (None, None, Vec::new());
    for rule in rules.unwrap_or_default().split('\n') {
        let Some((key, value)) = rule.split_once(':') else { continue };
        let n = crate::routes::calendar::ruby_to_i_underscores(value);
        match key {
            "never_drop" => never.push(n),
            "drop_lowest" => lowest = Some(n),
            "drop_highest" => highest = Some(n),
            _ => {}
        }
    }
    (lowest, highest, never)
}

/// `Gradebook__GetAssignmentGroups`: the course's available groups, 100 a page.
pub(super) async fn assignment_groups(req: &GqlRequest) -> Outcome {
    let (course, facts) = match readable_course(req).await? {
        Ok(found) => found,
        Err(out) => return out,
    };
    if let Some(errors) = bad_cursor(req, &["course", "assignmentGroupsConnection", "pageInfo", "hasNextPage"]) {
        return answer(req, json!({"course": null}), Some(errors));
    }
    let pool = req.call.ctx.app.db.default_pool();
    let env = flag_env(&req.call).await?;
    let now = req.call.ctx.clock.now_naive();
    let me = Some(UserId(req.user_id));
    let read_sis = PolicyFlags::new(&req.call.ctx.app.flags)
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            facts.courses.get(&CourseId(course.id)).is_some_and(|c| p.grants(c, me, "read_sis") || p.grants(c, me, "manage_sis"))
        })
        .await
        .map_err(db_err)?;
    let groups = gdb::gradebook_assignment_groups(pool, course.id).await.map_err(db_err)?;
    let page = paginate_connection(&groups, Some(100), var_str(&req.variables, "after"), None, None, DEFAULT_MAX_PAGE_SIZE);
    let mut nodes = Vec::with_capacity(page.edges.len());
    for (_, g) in &page.edges {
        let (lowest, highest, never) = rules_hash(g.rules.as_deref());
        let never_drop = if never.is_empty() {
            Value::Null
        } else {
            let found: HashSet<i64> = db::existing_assignment_ids(pool, &never).await.map_err(db_err)?.into_iter().collect();
            Value::Array(
                never
                    .iter()
                    .filter(|id| found.contains(id))
                    .map(|id| json!({"__typename": "Assignment", "_id": id.to_string()}))
                    .collect(),
            )
        };
        nodes.push(json!({"__typename": "AssignmentGroup", "_id": g.id.to_string(), "name": g.name,
            "position": g.position, "groupWeight": json_f64(g.group_weight),
            "sisId": if read_sis { json!(g.sis_source_id) } else { Value::Null },
            "rules": {"__typename": "AssignmentGroupRules", "dropHighest": highest, "dropLowest": lowest, "neverDrop": never_drop}}));
    }
    answer(
        req,
        json!({"course": {"__typename": "Course", "assignmentGroupsConnection": {
            "__typename": "AssignmentGroupConnection", "pageInfo": page_info(&page), "nodes": nodes}}}),
        None,
    )
}

/// `filter: {gradingPeriodId:}` of `AssignmentsConnectionInterface`.
#[derive(Clone, Copy)]
enum Period {
    /// The key is present and null: every assignment.
    All,
    /// The key is absent: `CurrentGradingPeriodLoader`.
    Current,
    /// Assignments with a submission in this period.
    Id(i64),
}

/// The assignment fields a gradebook document reads, by its options.
struct Listing<'a> {
    period: Period,
    /// `submissionTypes:` overlap filter.
    submission_types: Option<&'a [&'a str]>,
    /// `dueAt`/`lockAt`/`unlockAt` with `applyOverrides: true` (the default).
    apply_overrides: bool,
    first: Option<i64>,
    after: Option<&'a str>,
}

/// The submission types `Gradebook__GetAssignments` filters on.
const GRADEBOOK_SUBMISSION_TYPES: &[&str] = &[
    "attendance", "basic_lti_launch", "discussion_topic", "external_tool", "media_recording", "none", "not_graded",
    "on_paper", "online_quiz", "online_text_entry", "online_upload", "online_url", "student_annotation",
];

/// `Gradebook__GetAssignments`: `assignmentGroup(id:)`'s assignments.
pub(super) async fn assignments(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "assignmentGroupId") else {
        return required_variable(req, "assignmentGroupId");
    };
    let group_id = match root_id_arg(req, &raw_id, "AssignmentGroup", "assignmentGroup").await {
        Ok(id) => id,
        Err(out) => return out,
    };
    let pool = req.call.ctx.app.db.default_pool();
    let null = || answer(req, json!({"assignmentGroup": null}), None);
    let Some(group) = db::find_group(pool, group_id).await.map_err(db_err)? else {
        return null();
    };
    if group.context_type != "Course" {
        return null();
    }
    let Some((course, facts)) = load_readable_course(req, group.context_id).await? else {
        return null();
    };
    if let Some(errors) = bad_cursor(req, &["assignmentGroup", "assignmentsConnection", "pageInfo", "hasNextPage"]) {
        return answer(req, json!({"assignmentGroup": null}), Some(errors));
    }
    let period = match req.variables.get("gradingPeriodId") {
        None => Period::Current,
        Some(Value::Null) => Period::All,
        Some(v) => {
            let raw = v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
            Period::Id(crate::api::find::where_id(&raw).unwrap_or(crate::api::find::NO_ROW))
        }
    };
    let listing = Listing {
        period,
        submission_types: Some(GRADEBOOK_SUBMISSION_TYPES),
        apply_overrides: false,
        first: Some(100),
        after: var_str(&req.variables, "after"),
    };
    let (nodes, info) = group_assignments(req, &course, facts, group_id, &listing).await?;
    answer(
        req,
        json!({"assignmentGroup": {"__typename": "AssignmentGroup", "assignmentsConnection": {
            "__typename": "AssignmentConnection", "pageInfo": info, "nodes": nodes}}}),
        None,
    )
}

/// `GradebookQuery`: the course's outcomes, student enrollments, sections,
/// submissions and assignment groups with their assignments, each a
/// default-size page.
pub(super) async fn gradebook(req: &GqlRequest) -> Outcome {
    let (course, facts) = match readable_course(req).await? {
        Ok(found) => found,
        Err(out) => return out,
    };
    let mut data = Map::new();
    data.insert("__typename".into(), json!("Course"));
    // The single-connection documents answer each field with `first: 100`;
    // this document's connections are `default_page_size` pages of the same lists.
    let parts = [
        ("rootOutcomeGroup", super::super::ops_grading::gradebook_outcomes(req).await?),
        ("enrollmentsConnection", super::super::ops_batch2::gradebook_enrollments(req).await?),
        ("sectionsConnection", super::super::ops_extra::gradebook_sections(req).await?),
        ("submissionsConnection", super::super::ops_grading::gradebook_submissions(req).await?),
        ("assignmentGroupsConnection", super::super::ops_extra::gradebook_assignment_groups(req).await?),
    ];
    for (field, res) in parts {
        let body = match body_of(res).await? {
            Ok(body) => body,
            Err(res) => return Ok(res),
        };
        if body.get("errors").is_some() || body["data"]["course"].is_null() {
            return answer(req, body["data"].clone(), body.get("errors").cloned());
        }
        data.insert(field.into(), body["data"]["course"][field].clone());
    }
    rails_orders(req, &course, &facts, &mut data).await?;
    for (field, value) in data.iter_mut() {
        match field.as_str() {
            "rootOutcomeGroup" => truncate_nodes(&mut value["outcomes"]),
            "__typename" => {}
            _ => truncate_nodes(value),
        }
    }
    let listing = Listing { period: Period::All, submission_types: None, apply_overrides: true, first: None, after: None };
    if let Some(Value::Array(groups)) = data.get_mut("assignmentGroupsConnection").and_then(|c| c.get_mut("nodes")) {
        for g in groups.iter_mut() {
            let Some(id) = g["id"].as_str().and_then(|s| s.parse::<i64>().ok()) else {
                continue;
            };
            let (nodes, _) = group_assignments(req, &course, facts.clone(), id, &listing).await?;
            g["assignmentsConnection"] = json!({"__typename": "AssignmentConnection", "nodes": nodes});
        }
    }
    answer(req, json!({"course": data}), None)
}

/// The enrollment and submission `nodes` in the order Rails' unordered
/// reads return them: the plan decides it, so ask with Rails' own SQL.
async fn rails_orders(req: &GqlRequest, course: &CourseRow, facts: &Facts, data: &mut Map<String, Value>) -> Result<(), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let env = flag_env(&req.call).await?;
    let now = req.call.ctx.clock.now_naive();
    let me = Some(UserId(req.user_id));
    let (read_roster, admin, staff) = PolicyFlags::new(&req.call.ctx.app.flags)
        .settle(&env, |f| {
            let p = Policy::new(facts, f, now);
            let c = facts.courses.get(&CourseId(course.id));
            let any = |rights: &[&str]| c.is_some_and(|c| rights.iter().any(|r| p.grants(c, me, r)));
            (
                any(&["read_roster"]),
                any(&["read_as_admin", "view_all_grades", "manage_grades", "manage_students", "allow_course_admin_actions"]),
                any(&["manage_grades", "view_all_grades"]),
            )
        })
        .await
        .map_err(db_err)?;
    if let Some(Value::Array(nodes)) = data.get_mut("enrollmentsConnection").and_then(|c| c.get_mut("nodes")) {
        let vis = EnrollmentVisibility::load(pool, course.id, req.user_id, read_roster, admin).await?;
        let page = db::rails_enrollment_page(
            pool,
            course.id,
            !vis.sees_student_view(),
            &["active", "invited", "completed"],
            None,
            &["StudentEnrollment", "StudentViewEnrollment"],
            DEFAULT_PAGE_SIZE,
            0,
        )
        .await
        .map_err(db_err)?;
        let rank: HashMap<(String, String, String), usize> =
            page.into_iter().enumerate().map(|(i, (_, u, s, w))| ((u.to_string(), s.to_string(), w), i)).collect();
        let key = |n: &Value| {
            let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
            (s(&n["user"]["id"]), s(&n["courseSectionId"]), s(&n["state"]))
        };
        nodes.sort_by_key(|n| rank.get(&key(n)).copied().unwrap_or(usize::MAX));
    }
    if let Some(Value::Array(nodes)) = data.get_mut("submissionsConnection").and_then(|c| c.get_mut("nodes")) {
        // `CourseVisibleStudentUserIdsLoader`'s pluck, duplicates kept
        let users = if !staff {
            vec![req.user_id]
        } else if EnrollmentVisibility::load(pool, course.id, req.user_id, false, true).await?.level == VisibilityLevel::Full {
            db::rails_student_user_ids(pool, course.id).await.map_err(db_err)?
        } else {
            let mut ids: Vec<i64> = nodes.iter().filter_map(|n| n["userId"].as_str()?.parse().ok()).collect();
            ids.sort_unstable();
            ids.dedup();
            ids
        };
        let include_pr = course_feature_enabled(&env, course.id, "peer_review_allocation_and_grading").await?;
        let order = db::rails_submission_page(pool, course.id, &users, include_pr, DEFAULT_PAGE_SIZE).await.map_err(db_err)?;
        let rank: HashMap<String, usize> = order.iter().enumerate().map(|(i, id)| (id.to_string(), i)).collect();
        nodes.sort_by_key(|n| n["id"].as_str().and_then(|id| rank.get(id)).copied().unwrap_or(usize::MAX));
    }
    Ok(())
}

/// `nodes` cut to `default_page_size`.
fn truncate_nodes(conn: &mut Value) {
    if let Some(Value::Array(nodes)) = conn.get_mut("nodes") {
        nodes.truncate(DEFAULT_PAGE_SIZE);
    }
}

/// `assignment_group.assignmentsConnection(filter:)`: the viewer's
/// assignments of the group (`Assignments::ScopedToUser`), filtered and
/// paged, with every gradebook field.
async fn group_assignments(
    req: &GqlRequest,
    course: &CourseRow,
    mut facts: Facts,
    group_id: i64,
    listing: &Listing<'_>,
) -> Result<(Vec<Value>, Value), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let me = Some(UserId(req.user_id));
    let any = |p: &Policy, rights: &[&str]| {
        facts.courses.get(&CourseId(course.id)).is_some_and(|c| rights.iter().any(|r| p.grants(c, me, r)))
    };
    let (see_unpublished, teacher, see_visibility) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            (
                any(&p, &["read_as_admin", "manage_assignments_add", "manage_assignments_edit", "manage_assignments_delete"]),
                any(
                    &p,
                    &[
                        "read_as_admin", "manage_grades", "manage_assignments_add", "manage_assignments_edit",
                        "manage_assignments_delete", "manage_course_content_add", "manage_course_content_edit",
                        "manage_course_content_delete",
                    ],
                ),
                any(&p, &["read_as_admin", "manage_grades", "manage_assignments_add", "manage_assignments_edit", "manage_assignments_delete"]),
            )
        })
        .await
        .map_err(db_err)?;

    // `Account.site_admin.feature_enabled?(:hide_zero_point_quizzes_option)`
    let hide_in_gradebook = match env.site_admin_id {
        Some(id) => {
            let target = Target::account(&env, id).await.map_err(db_err)?;
            env.feature_enabled(&target, "hide_zero_point_quizzes_option").await.unwrap_or(false)
        }
        None => false,
    };
    let mut rows = db::group_assignments(pool, course.id, group_id, !see_unpublished, hide_in_gradebook)
        .await
        .map_err(db_err)?;
    if let Some(types) = listing.submission_types {
        rows.retain(|a| {
            a.submission_types.as_deref().is_some_and(|s| {
                let s = if s.is_empty() { "none" } else { s };
                s.split(',').any(|t| types.contains(&t))
            })
        });
    }
    let period = match listing.period {
        Period::Current => {
            let current = canvas_db::dashboard_rows::current_grading_period_ids_for_courses(pool, &[course.id], now)
                .await
                .map_err(db_err)?
                .get(&course.id)
                .copied()
                .flatten();
            match current {
                Some(gp) => Some(gp),
                None if ggdb::course_has_active_grading_periods(pool, course.id).await.map_err(db_err)? => {
                    rows.clear();
                    None
                }
                None => None,
            }
        }
        Period::Id(gp) => Some(gp),
        Period::All => None,
    };
    if let Some(gp) = period {
        let ids: Vec<i64> = rows.iter().map(|a| a.id).collect();
        let keep: HashSet<i64> = db::assignment_ids_in_grading_period(pool, &ids, gp).await.map_err(db_err)?.into_iter().collect();
        rows.retain(|a| keep.contains(&a.id));
    }
    if !teacher
        && !rows.is_empty()
        && (rows.iter().any(|a| a.only_visible_to_overrides)
            || ggdb::course_has_module_or_cr_overrides(pool, course.id).await.map_err(db_err)?)
    {
        // `DifferentiableAssignment.scope_filter`: the viewer and, for an
        // observer, their students
        if let Some(ids) = super::super::ops_modules::da_filter_user_ids(req, &facts, course.id).await? {
            let visible = canvas_db::modules_rows::visible_assignment_ids_for_students(pool, course.id, &ids)
                .await
                .map_err(db_err)?;
            rows.retain(|a| visible.contains(&a.id));
        }
    }

    let page = paginate_connection(&rows, listing.first, listing.after, None, None, DEFAULT_MAX_PAGE_SIZE);
    let info = page_info(&page);
    let parents: Vec<&GbAssignment> = page.edges.iter().map(|(_, a)| *a).collect();

    let pr_enabled = course_feature_enabled(&env, course.id, "peer_review_allocation_and_grading").await?;
    let checkpoints_enabled = match Target::load(&env, ContextRef::Account(course.account_id)).await.map_err(db_err)? {
        Some(t) => env.feature_enabled(&t, "discussion_checkpoints").await.unwrap_or(false),
        None => false,
    };
    let pr_ids: Vec<i64> = if pr_enabled { parents.iter().filter(|a| a.peer_reviews).map(|a| a.id).collect() } else { Vec::new() };
    let pr_subs = db::peer_review_subs(pool, &pr_ids).await.map_err(db_err)?;
    let all: Vec<&GbAssignment> = parents.iter().copied().chain(pr_subs.iter()).collect();
    let all_ids: Vec<i64> = all.iter().map(|a| a.id).collect();

    let cp_parents: Vec<i64> = if checkpoints_enabled {
        parents.iter().filter(|a| a.has_sub_assignments).map(|a| a.id).collect()
    } else {
        Vec::new()
    };
    let checkpoints = ggdb::checkpoints_for_assignments(pool, &cp_parents).await.map_err(db_err)?;

    // Policy facts for the page: dates, visibility, closed grading periods.
    let cw_scope = CourseworkScope {
        assignments: all_ids.iter().copied().chain(checkpoints.iter().map(|c| c.id)).collect(),
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope).await.map_err(db_err)?;
    let has_periods = ggdb::course_has_active_grading_periods(pool, course.id).await.map_err(db_err)?;
    type Dates = (Option<crate::time_parse::WideTime>, Option<crate::time_parse::WideTime>, Option<crate::time_parse::WideTime>);
    let facts = &facts;
    let checkpoints_ref = &checkpoints;
    let (dates, everyone, closed): (HashMap<i64, Dates>, HashSet<i64>, HashSet<i64>) = flags
        .settle(&env, |f| {
            let p = Policy::new(facts, f, now);
            let mut dates = HashMap::new();
            let mut everyone = HashSet::new();
            let mut closed = HashSet::new();
            let ids = all_ids.iter().copied().chain(checkpoints_ref.iter().map(|c| c.id));
            for id in ids {
                let Some(a) = facts.coursework.assignments.get(&id) else { continue };
                dates.insert(id, p.assignment_overridden_dates(a, me));
                if p.assignment_visible_to_everyone(a) {
                    everyone.insert(id);
                }
                if has_periods && p.assignment_in_closed_grading_period(a) {
                    closed.insert(id);
                }
            }
            (dates, everyone, closed)
        })
        .await
        .map_err(db_err)?;

    let submitted: HashSet<i64> = ggdb::assignments_with_submitted_submissions(pool, &all_ids).await.map_err(db_err)?.into_iter().collect();
    let graded: HashSet<i64> = db::graded_submissions_exist(pool, &all_ids).await.map_err(db_err)?.into_iter().collect();
    let rubric: HashSet<i64> = db::with_active_rubric(pool, &all_ids).await.map_err(db_err)?.into_iter().collect();
    let anon_ids: Vec<i64> = all.iter().filter(|a| a.anonymous_grading && !a.moderated_grading).map(|a| a.id).collect();
    let unposted_anon: HashSet<i64> = ggdb::unposted_anonymous_assignment_ids(pool, &anon_ids).await.map_err(db_err)?.into_iter().collect();
    let mut course_post_manually = false;
    let mut post_manually: HashMap<i64, bool> = HashMap::new();
    for pp in ggdb::course_post_policies(pool, course.id, &all_ids).await.map_err(db_err)? {
        match pp.assignment_id {
            Some(id) => {
                post_manually.insert(id, pp.post_manually);
            }
            None => course_post_manually = pp.post_manually,
        }
    }
    let mut module_items: HashMap<i64, Vec<Value>> = HashMap::new();
    for (aid, position, module) in db::module_items(pool, &all_ids).await.map_err(db_err)? {
        module_items.entry(aid).or_default().push(json!({"__typename": "ModuleItem", "position": position,
            "module": {"__typename": "Module", "_id": module.to_string()}}));
    }
    let due_date_required =
        crate::routes::quizzes::common::due_date_required_for_account(&req.call, course.account_id).await?;
    // `AssignmentVisibilityService.assignments_with_user_visibilities`
    let mut visibility: HashMap<i64, Vec<Value>> = HashMap::new();
    if see_visibility && all.iter().any(|a| !everyone.contains(&a.id)) {
        let students = db::course_student_ids(pool, course.id).await.map_err(db_err)?;
        for a in all.iter().filter(|a| !everyone.contains(&a.id)) {
            let mut ids: Vec<i64> = canvas_db::modules_rows::visible_students_for_assignment(pool, course.id, &students, a.id)
                .await
                .map_err(db_err)?
                .into_iter()
                .collect();
            ids.sort_unstable_by(|x, y| y.cmp(x));
            visibility.insert(a.id, ids.into_iter().map(|id| json!(id.to_string())).collect());
        }
    }

    let origin = &req.call.origin;
    let node = |a: &GbAssignment, typename: &str| -> Value {
        let grades_published = !a.moderated_grading || a.grades_published_at.is_some();
        let anonymize = a.anonymous_grading && if a.moderated_grading { !grades_published } else { unposted_anon.contains(&a.id) };
        let url_id = if typename == "PeerReviewSubAssignment" { a.parent_assignment_id.unwrap_or(a.id) } else { a.id };
        let (unlock_at, lock_at, due_at) = if listing.apply_overrides {
            dates.get(&a.id).copied().unwrap_or((a.unlock_at.map(Into::into), a.lock_at.map(Into::into), a.due_at.map(Into::into)))
        } else {
            (a.unlock_at.map(Into::into), a.lock_at.map(Into::into), a.due_at.map(Into::into))
        };
        let checkpoints = if checkpoints_enabled {
            Value::Array(
                checkpoints
                    .iter()
                    .filter(|c| c.parent_assignment_id == a.id)
                    .map(|c| {
                        let (cu, cl, cd) = if listing.apply_overrides {
                            dates.get(&c.id).copied().unwrap_or((c.unlock_at.map(Into::into), c.lock_at.map(Into::into), c.due_at.map(Into::into)))
                        } else {
                            (c.unlock_at.map(Into::into), c.lock_at.map(Into::into), c.due_at.map(Into::into))
                        };
                        json!({"__typename": "Checkpoint", "unlockAt": opt_iso8601(cu), "lockAt": opt_iso8601(cl),
                            "dueAt": opt_iso8601(cd), "name": c.title, "pointsPossible": c.points_possible,
                            "tag": c.sub_assignment_tag, "onlyVisibleToOverrides": c.only_visible_to_overrides})
                    })
                    .collect(),
            )
        } else {
            Value::Null
        };
        let assignment_visibility = if !see_visibility {
            Value::Null
        } else {
            Value::Array(visibility.get(&a.id).cloned().unwrap_or_default())
        };
        let mut m = json!({
            "__typename": typename,
            "_id": a.id.to_string(),
            "allowedAttempts": a.allowed_attempts.filter(|&n| n > 0),
            "allowedExtensions": allowed_extensions(a.allowed_extensions.as_deref()),
            "anonymizeStudents": anonymize,
            "anonymousGrading": a.anonymous_grading,
            "anonymousInstructorAnnotations": a.anonymous_instructor_annotations,
            "assignmentGroupId": a.assignment_group_id.map(|id| id.to_string()),
            "assignmentVisibility": assignment_visibility,
            "checkpoints": checkpoints,
            "courseId": a.context_id.to_string(),
            "createdAt": iso8601(a.created_at),
            "dueAt": opt_iso8601(due_at),
            "dueDateRequired": a.post_to_sis == Some(true) && due_date_required,
            "gradedSubmissionsExist": graded.contains(&a.id),
            "gradeGroupStudentsIndividually": a.grade_group_students_individually,
            "gradesPublished": grades_published,
            "gradingStandardId": a.grading_standard_id.map(|id| id.to_string()),
            "gradingType": a.grading_type.as_deref().filter(|t| ALLOWED_GRADING_TYPES.contains(t)),
            "groupCategoryId": a.group_category_id,
            "hasRubric": rubric.contains(&a.id),
            "hasSubAssignments": a.has_sub_assignments,
            "hasSubmittedSubmissions": submitted.contains(&a.id),
            "htmlUrl": format!("{origin}/courses/{}/assignments/{url_id}", a.context_id),
            "importantDates": a.important_dates,
            "inClosedGradingPeriod": closed.contains(&a.id),
        });
        let rest = json!({
            "lockAt": opt_iso8601(lock_at),
            "moderatedGradingEnabled": a.moderated_grading,
            "moduleItems": module_items.get(&a.id).cloned().unwrap_or_default(),
            "muted": a.muted,
            "name": a.title,
            "newQuizzesAnonymousParticipants": new_quizzes_anonymous_participants(a.settings.as_deref()),
            "omitFromFinalGrade": a.omit_from_final_grade,
            "onlyVisibleToOverrides": a.only_visible_to_overrides,
            "peerReviews": {"__typename": "AssignmentPeerReviews", "anonymousReviews": a.anonymous_peer_reviews,
                "automaticReviews": a.automatic_peer_reviews, "enabled": a.peer_reviews,
                "intraReviews": a.intra_group_peer_reviews},
            "pointsPossible": json_f64(a.points_possible),
            "position": a.position,
            "postManually": post_manually.get(&a.id).copied().unwrap_or(course_post_manually),
            "postToSis": a.post_to_sis,
            "published": a.workflow_state == "published",
            "state": a.workflow_state,
            "submissionTypes": filter_submission_types(a.submission_types.as_deref()),
            "unlockAt": opt_iso8601(unlock_at),
            "updatedAt": iso8601(a.updated_at),
            "visibleToEveryone": everyone.contains(&a.id),
        });
        if let (Value::Object(m), Value::Object(rest)) = (&mut m, rest) {
            m.extend(rest);
        }
        m
    };
    let nodes = parents
        .iter()
        .map(|a| {
            let mut m = node(a, "Assignment");
            let sub = if pr_enabled && a.peer_reviews {
                pr_subs.iter().find(|s| s.parent_assignment_id == Some(a.id)).map(|s| node(s, "PeerReviewSubAssignment"))
            } else {
                None
            };
            m["peerReviewSubAssignment"] = sub.unwrap_or(Value::Null);
            m
        })
        .collect();
    Ok((nodes, info))
}

/// `serialize :allowed_extensions, type: Array`.
fn allowed_extensions(raw: Option<&str>) -> Value {
    let Some(parsed) = raw.filter(|s| !s.trim().is_empty()).and_then(|s| yaml::decode(s).ok()) else {
        return json!([]);
    };
    Value::Array(
        parsed
            .as_array()
            .map(|items| items.iter().filter_map(|v| v.as_str().map(|s| json!(s))).collect())
            .unwrap_or_default(),
    )
}

/// `settings.dig("new_quizzes", "anonymous_participants")` cast to a boolean.
fn new_quizzes_anonymous_participants(settings: Option<&str>) -> bool {
    let Some(v) = settings.and_then(|s| serde_json::from_str::<Value>(s).ok()) else {
        return false;
    };
    match &v["new_quizzes"]["anonymous_participants"] {
        Value::Bool(b) => *b,
        Value::String(s) => !matches!(s.as_str(), "" | "0" | "f" | "F" | "false" | "FALSE" | "off" | "OFF"),
        Value::Number(n) => n.as_f64() != Some(0.0),
        _ => false,
    }
}
