//! `Types::CourseType` fields below a readable `course` root, for viewers
//! outside the course: anonymous viewers of a public course and signed-in
//! non-members of a course public to them.
//!
//! A field answers here when its answer reads the course and the viewer's
//! rights only. A field that also reads the viewer's own enrollments or
//! work is answered only where Rails' answer is fixed: the raise on a nil
//! `current_user`, or a permission's `nil`. Everything else keeps the 500
//! for unported fields.

use super::super::super::ops_modules;
use super::{GqlRequest, Op, Sel, Value, applies, argument, helpers, objects, outcome_groups, settings, unported};
use crate::api::{Fallback, raised::db_err};
use canvas_db::graphql_public as db;
use canvas_db::graphql_rows::CourseRow;
use canvas_flags::Target;
use canvas_policy::facts::Facts;
use serde_json::{Map, json};

const PAGING: &[&str] = &["after", "before", "first", "last"];
const MANAGE_ASSIGNMENTS: &[&str] = &["manage_assignments_add", "manage_assignments_edit", "manage_assignments_delete"];
const MANAGE_GROUPS: &[&str] = &["manage_groups_add", "manage_groups_manage", "manage_groups_delete"];
const MANAGE_TAGS: &[&str] = &["manage_tags_add", "manage_tags_manage", "manage_tags_delete"];
const ROSTER: &[&str] = &["read_roster", "view_all_grades", "manage_grades"];
const PERMISSIONS: &[(&str, &str)] = &[
    ("manageGrades", "manage_grades"),
    ("sendMessages", "send_messages"),
    ("viewAllGrades", "view_all_grades"),
    ("viewAnalytics", "view_analytics"),
    ("becomeUser", "become_user"),
];
/// `ModuleProgressionStatisticsType` counts and the progression state each counts.
const PROGRESSIONS: &[(&str, Option<&str>)] = &[
    ("completedModulesCount", Some("completed")),
    ("totalModulesCount", None),
    ("inProgressModulesCount", Some("started")),
    ("lockedModulesCount", Some("locked")),
];
const STATISTICS: &[&str] =
    &["submissionsDueThisWeekCount", "missingSubmissionsCount", "submittedSubmissionsCount", "submissionsDueCount"];

/// The node type of each connection field.
fn connection_kind(name: &str) -> Option<&'static str> {
    Some(match name {
        "assignmentGroupsConnection" => "AssignmentGroup",
        "modulesConnection" => "Module",
        "sectionsConnection" => "Section",
        "rubricsConnection" => "Rubric",
        "customGradeStatusesConnection" => "CustomGradeStatus",
        "gradingPeriodsConnection" => "GradingPeriod",
        "foldersConnection" => "Folder",
        "externalToolsConnection" => "ExternalTool",
        "submissionsConnection" => "Submission",
        "groupSetsConnection" => "GroupSet",
        "enrollmentsConnection" => "Enrollment",
        "groupsConnection" => "Group",
        "usersConnection" | "availableModerators" => "User",
        "assignmentPostPolicies" => "PostPolicy",
        "assignmentsConnection" => "Assignment",
        "discussionsConnection" => "Discussion",
        "pagesConnection" => "Page",
        "filesConnection" => "File",
        "quizzesConnection" => "Quiz",
        _ => return None,
    })
}

/// `Interfaces::*ConnectionInterface` scopes that call a method on
/// `current_user` before reading anything, and the method.
fn nil_user_method(name: &str) -> Option<&'static str> {
    Some(match name {
        // `can_current_user_read_given_user_submissions`: `user.id`
        "assignmentsConnection" => "id",
        "discussionsConnection" | "pagesConnection" | "filesConnection" | "quizzesConnection" => {
            "can_current_user_view_as_user"
        }
        "courseNickname" => "course_nickname",
        // `CourseDashboardCardType` loads `current_user`'s associations
        "dashboardCard" => "association",
        // `ActivityStreamSummaryLoader`: `current_user.shard`
        "activityStream" => "shard",
        _ => return None,
    })
}

fn plain(f: &Sel) -> bool {
    !f.sub && f.args.is_empty()
}

/// Fields of a node this module renders.
fn node_supported(kind: &str, f: &Sel) -> bool {
    if f.name == "__typename" {
        return plain(f);
    }
    if matches!(f.name.as_str(), "_id" | "id") {
        // `GradingStandard.default_instance` has no id to encode
        return plain(f) && !(kind == "GradingStandard" && f.name == "id");
    }
    match kind {
        // only ever empty or `nil` here: the type's own fields never resolve
        "GroupSet" | "Group" | "User" | "Enrollment" | "PostPolicy" | "Submission" | "File" => true,
        "Page" | "Discussion" => plain(f) && matches!(f.name.as_str(), "title" | "published"),
        "Quiz" => plain(f) && matches!(f.name.as_str(), "title" | "pointsPossible" | "published"),
        "Assignment" => plain(f) && matches!(f.name.as_str(), "name" | "pointsPossible" | "published"),
        "Module" | "AssignmentGroup" | "Folder" | "Term" => objects::supported(kind, f),
        "Section" | "ExternalTool" => plain(f) && f.name == "name",
        "Rubric" => plain(f) && matches!(f.name.as_str(), "title" | "pointsPossible"),
        "CustomGradeStatus" => plain(f) && matches!(f.name.as_str(), "name" | "color"),
        "GradingPeriod" => plain(f) && f.name == "title",
        "Account" => plain(f) && matches!(f.name.as_str(), "name" | "workflowState"),
        "GradingStandard" => plain(f) && f.name == "title",
        _ => false,
    }
}

fn connection_supported(kind: &str, f: &Sel) -> bool {
    f.sub
        && f.args.iter().all(|(k, _)| PAGING.contains(&k.as_str()))
        && f.children.iter().all(|c| {
            c.args.is_empty()
                && match c.name.as_str() {
                    "__typename" => !c.sub,
                    "nodes" => c.sub && c.children.iter().all(|n| node_supported(kind, n)),
                    "edges" => {
                        c.sub
                            && c.children.iter().all(|e| match e.name.as_str() {
                                "node" => e.sub && e.args.is_empty() && e.children.iter().all(|n| node_supported(kind, n)),
                                "cursor" | "__typename" => plain(e),
                                _ => false,
                            })
                    }
                    "pageInfo" => {
                        c.sub
                            && c.children.iter().all(|p| {
                                plain(p)
                                    && matches!(
                                        p.name.as_str(),
                                        "startCursor" | "endCursor" | "hasNextPage" | "hasPreviousPage" | "__typename"
                                    )
                            })
                    }
                    _ => false,
                }
        })
}

/// Whether this module answers a child of `Course` for this viewer.
pub(super) fn supported(f: &Sel, anonymous: bool) -> bool {
    let name = f.name.as_str();
    if anonymous && nil_user_method(name).is_some() {
        // Rails raises before it reads anything else
        return f.args.iter().all(|(k, _)| PAGING.contains(&k.as_str()));
    }
    // what Rails answers a signed-in viewer here reads their own data
    if name == "dashboardCard" {
        return false;
    }
    if name == "moduleProgressionStatistics" {
        return f.sub
            && f.args.is_empty()
            && f.children.iter().all(|c| plain(c) && (c.name == "__typename" || PROGRESSIONS.iter().any(|(k, _)| *k == c.name)));
    }
    // `summary` is `[]` when the viewer has no stream items here
    if name == "activityStream" {
        return f.sub
            && f.args.is_empty()
            && f.children.iter().all(|c| c.args.is_empty() && matches!(c.name.as_str(), "summary" | "__typename"));
    }
    if let Some(kind) = connection_kind(name) {
        return connection_supported(kind, f);
    }
    match name {
        "createdAt" | "updatedAt" | "syllabusBody" | "imageUrl" | "courseNickname" | "applyGroupWeights" | "horizonCourse" | "gradeStatuses"
        | "sisId" | "allowFinalGradeOverride" | "careerLearningLibraryOnly" | "usersConnectionCount"
        | "availableModeratorsCount" => plain(f),
        "account" | "term" | "gradingStandard" => {
            let kind = match name {
                "account" => "Account",
                "term" => "Term",
                _ => "GradingStandard",
            };
            f.sub && f.args.is_empty() && f.children.iter().all(|c| node_supported(kind, c))
        }
        "assignmentGroups" => f.sub && f.args.is_empty() && f.children.iter().all(|c| node_supported("AssignmentGroup", c)),
        "groupSets" => f.sub && f.args.is_empty() && f.children.iter().all(|c| node_supported("GroupSet", c)),
        "permissions" => {
            f.sub
                && f.args.is_empty()
                && f.children.iter().all(|c| plain(c) && (c.name == "__typename" || PERMISSIONS.iter().any(|(k, _)| *k == c.name)))
        }
        "submissionStatistics" => {
            f.sub
                && f.args.is_empty()
                && f.children.iter().all(|c| plain(c) && (c.name == "__typename" || STATISTICS.contains(&c.name.as_str())))
        }
        // `canEdit` reads the viewer's rights in the group's context
        "rootOutcomeGroup" => {
            f.sub
                && f.args.is_empty()
                && f.children.iter().all(|c| outcome_groups::supported(c) && !(anonymous && c.name == "canEdit"))
        }
        // `nil` without the right; anything else is unported
        "postPolicy" | "outcomeAlignmentStats" | "relevantGradingPeriodGroup" => f.sub && f.args.is_empty(),
        _ => false,
    }
}

/// The course and its viewer's rights, loaded once per `course` root.
pub(super) struct Course {
    row: CourseRow,
    facts: Facts,
    fields: Option<db::CourseFields>,
}

impl Course {
    pub(super) async fn load(req: &GqlRequest, id: i64) -> Result<Option<Self>, Fallback> {
        Ok(ops_modules::load_readable_course(req, id)
            .await?
            .map(|(row, facts)| Self { row, facts, fields: None }))
    }

    async fn any(&self, req: &GqlRequest, rights: &[&str]) -> Result<bool, Fallback> {
        ops_modules::course_has_any_right(req, &self.facts, self.row.id, rights).await
    }

    async fn fields(&mut self, req: &GqlRequest) -> Result<&db::CourseFields, Fallback> {
        if self.fields.is_none() {
            let pool = req.call.ctx.app.db.default_pool();
            self.fields = db::course_fields(pool, self.row.id).await.map_err(db_err)?;
        }
        // the root just loaded this course
        self.fields.as_ref().ok_or(Fallback::NOT_FOUND)
    }
}

async fn feature(req: &GqlRequest, account: Option<i64>, course: Option<i64>, flag: &str) -> Result<bool, Fallback> {
    let env = crate::routes::graphql::flag_env(&req.call).await?;
    if let Some(course) = course {
        return super::super::super::ops_grading::course_feature_enabled(&env, course, flag).await;
    }
    let Some(account) = account.or(env.site_admin_id) else {
        return Ok(false);
    };
    let target = Target::account(&env, account).await.map_err(db_err)?;
    Ok(env.feature_enabled(&target, flag).await.unwrap_or(false))
}

fn setting_true(row: &CourseRow, key: &str) -> bool {
    use canvas_core::yaml::Value as Y;
    row.settings
        .as_deref()
        .and_then(|s| canvas_core::yaml::decode(s).ok())
        .and_then(|v| v.get(key).cloned())
        .is_some_and(|v| matches!(v, Y::Str(ref s) if s == "true") || matches!(v, Y::Bool(true)))
}

/// One node: `id`, `_id` and `__typename` from its key, the rest from `attrs`.
fn node(kind: &str, id: i64, attrs: &Value, sel: &Sel) -> Value {
    Value::Object(
        sel.children
            .iter()
            .filter(|c| applies(c, kind))
            .map(|c| {
                let v = match c.name.as_str() {
                    "__typename" => json!(kind),
                    "id" => json!(helpers::encode_relay_id(kind, id)),
                    "_id" => json!(id.to_string()),
                    name => settings::select(c, &attrs[name]),
                };
                (c.key.clone(), v)
            })
            .collect(),
    )
}

/// The attributes `objects::attributes` reads for a node, when it selects any.
async fn attributes(req: &GqlRequest, kind: &str, id: i64, sel: &Sel, attrs: Value) -> Result<Value, Fallback> {
    let own = |c: &Sel| !matches!(c.name.as_str(), "__typename" | "id" | "_id");
    if matches!(kind, "Module" | "AssignmentGroup" | "Folder" | "Term") && sel.children.iter().any(own) {
        return objects::attributes(req, kind, id, sel).await;
    }
    Ok(attrs)
}

/// A `graphql-ruby` array connection over `items` (`id`, attributes).
async fn connection(
    req: &GqlRequest,
    op: &Op,
    kind: &str,
    items: Vec<(i64, Value)>,
    field: &Sel,
) -> Result<Value, Fallback> {
    let arg = |name: &str| {
        let (_, v) = field.args.iter().find(|(k, _)| k == name)?;
        argument(req, op, v)
    };
    let (first, after, last, before) = (arg("first"), arg("after"), arg("last"), arg("before"));
    let page = helpers::paginate_connection(
        &items,
        first.as_ref().and_then(Value::as_i64),
        after.as_ref().and_then(Value::as_str),
        last.as_ref().and_then(Value::as_i64),
        before.as_ref().and_then(Value::as_str),
        helpers::DEFAULT_MAX_PAGE_SIZE,
    );
    let mut out = Map::new();
    for c in field.children.iter().filter(|c| applies(c, &format!("{kind}Connection"))) {
        let v = match c.name.as_str() {
            "__typename" => json!(format!("{kind}Connection")),
            "nodes" => {
                let mut nodes = Vec::new();
                for (_, (id, attrs)) in &page.edges {
                    let attrs = attributes(req, kind, *id, c, attrs.clone()).await?;
                    nodes.push(node(kind, *id, &attrs, c));
                }
                Value::Array(nodes)
            }
            "edges" => {
                let mut edges = Vec::new();
                for (index, (id, attrs)) in &page.edges {
                    let mut edge = Map::new();
                    for e in &c.children {
                        let v = match e.name.as_str() {
                            "__typename" => json!(format!("{kind}Edge")),
                            "cursor" => json!(helpers::encode_cursor(*index)),
                            _ => {
                                let attrs = attributes(req, kind, *id, e, attrs.clone()).await?;
                                node(kind, *id, &attrs, e)
                            }
                        };
                        edge.insert(e.key.clone(), v);
                    }
                    edges.push(Value::Object(edge));
                }
                Value::Array(edges)
            }
            _ => settings::select(
                c,
                &json!({"__typename": "PageInfo", "startCursor": page.start_cursor, "endCursor": page.end_cursor,
                    "hasNextPage": page.has_next_page, "hasPreviousPage": page.has_previous_page}),
            ),
        };
        out.insert(c.key.clone(), v);
    }
    Ok(Value::Object(out))
}

fn ids(rows: impl IntoIterator<Item = i64>) -> Vec<(i64, Value)> {
    rows.into_iter().map(|id| (id, Value::Null)).collect()
}

/// `next nil unless course.grants_any_right?(current_user, ...)`: the
/// answer with the right reads more than this module ports.
async fn gated(req: &GqlRequest, course: &Course, field: &Sel, rights: &[&str]) -> Result<Value, Fallback> {
    if course.any(req, rights).await? { Err(unported(field)) } else { Ok(Value::Null) }
}

/// `files_scope` for a viewer without `read_as_admin` filters on
/// `attachments.visibility`, a column Canvas doesn't have: Postgres rejects
/// the query. The report carries libpq's excerpt of the statement around
/// the error (50 columns before it, 10 after).
fn files_visibility_error(course_id: i64) -> Fallback {
    let before = format!("(attachments.context_id = {course_id} AND attachments.context_type = 'Course') AND (");
    let before = &before[before.len().saturating_sub(50)..];
    let pg = format!(
        "ERROR:  column attachments.visibility does not exist\nLINE 1: ...{before}attachment...\n{}^\n",
        " ".repeat(8 + 3 + before.len())
    );
    Fallback::raised("ActiveRecord::StatementInvalid", format!("PG::UndefinedColumn: {pg} caused by {pg}"))
}

/// One child of a readable `course` root that [`supported`] accepted.
pub(super) async fn resolve(
    req: &GqlRequest,
    op: &Op,
    course: &mut Course,
    field: &Sel,
    errors: &mut Vec<Value>,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let id = course.row.id;
    let name = field.name.as_str();
    if !req.authenticated
        && let Some(method) = nil_user_method(name)
    {
        return Err(Fallback::nil_method(method));
    }
    match name {
        "moduleProgressionStatistics" => {
            // `next nil unless current_user`
            let Some(user) = req.viewer_id() else {
                return Ok(Value::Null);
            };
            let states = db::module_progression_states(pool, user, id).await.map_err(db_err)?;
            let mut out = Map::new();
            for c in &field.children {
                let v = match PROGRESSIONS.iter().find(|(k, _)| *k == c.name) {
                    Some((_, state)) => json!(states.iter().filter(|s| state.is_none_or(|st| st == s.as_str())).count()),
                    None => json!("ModuleProgressionStatistics"),
                };
                out.insert(c.key.clone(), v);
            }
            Ok(Value::Object(out))
        }
        "activityStream" => {
            // signed in: `nil_user_method` raised for an anonymous viewer
            if db::has_course_stream_items(pool, req.viewer_id().unwrap_or_default(), id).await.map_err(db_err)? {
                return Err(unported(field));
            }
            let mut out = Map::new();
            for c in &field.children {
                let v = if c.name == "summary" { json!([]) } else { json!("ActivityStream") };
                out.insert(c.key.clone(), v);
            }
            Ok(Value::Object(out))
        }
        "postPolicy" | "assignmentPostPolicies" => gated(req, course, field, &["manage_grades"]).await,
        "outcomeAlignmentStats" => gated(req, course, field, &["manage_outcomes"]).await,
        "availableModerators" | "availableModeratorsCount" => gated(req, course, field, MANAGE_ASSIGNMENTS).await,
        "enrollmentsConnection" | "usersConnection" | "usersConnectionCount" => gated(req, course, field, ROSTER).await,
        "groupsConnection" => gated(req, course, field, &["read_roster"]).await,
        "relevantGradingPeriodGroup" => {
            match canvas_db::graphql_grading::course_relevant_grading_period_group(pool, id).await.map_err(db_err)? {
                None => Ok(Value::Null),
                Some(_) => Err(unported(field)),
            }
        }
        "groupSets" | "groupSetsConnection" => {
            // `get_group_sets`: `[]` unless the viewer manages groups or tags
            if course.any(req, MANAGE_GROUPS).await? || course.any(req, MANAGE_TAGS).await? {
                return Err(unported(field));
            }
            if name == "groupSets" {
                return Ok(json!([]));
            }
            connection(req, op, "GroupSet", Vec::new(), field).await
        }
        "submissionsConnection" => {
            // no right to any user's grades: `allowed_user_ids` is `[]`
            if course.any(req, &["manage_grades", "view_all_grades", "read_grades"]).await? {
                return Err(unported(field));
            }
            connection(req, op, "Submission", Vec::new(), field).await
        }
        "submissionStatistics" => {
            // `CourseSubmissionDataLoader` and `ObservedStudentsLoader` find
            // nothing for this viewer: every count is 0
            if let Some(user) = req.viewer_id()
                && db::viewer_has_course_work(pool, user, id).await.map_err(db_err)?
            {
                return Err(unported(field));
            }
            Ok(settings::select(
                field,
                &json!({"__typename": "SubmissionStatistics", "submissionsDueThisWeekCount": 0,
                    "missingSubmissionsCount": 0, "submittedSubmissionsCount": 0, "submissionsDueCount": 0}),
            ))
        }
        "permissions" => {
            let mut out = Map::new();
            for c in &field.children {
                let v = match PERMISSIONS.iter().find(|(k, _)| *k == c.name) {
                    Some((_, right)) => json!(course.any(req, &[right]).await?),
                    None => json!("CoursePermissions"),
                };
                out.insert(c.key.clone(), v);
            }
            Ok(Value::Object(out))
        }
        "createdAt" => Ok(json!(helpers::iso8601(course.fields(req).await?.created_at))),
        "updatedAt" => Ok(json!(helpers::iso8601(course.fields(req).await?.updated_at))),
        "syllabusBody" => Ok(json!(course.fields(req).await?.syllabus_body)),
        "applyGroupWeights" => {
            Ok(json!(course.fields(req).await?.group_weighting_scheme.as_deref() == Some("percent")))
        }
        // `horizon_course && account&.feature_enabled?(:horizon_course_setting)`
        "horizonCourse" => Ok(match course.fields(req).await?.horizon_course {
            Some(true) => json!(feature(req, Some(course.row.account_id), None, "horizon_course_setting").await?),
            other => json!(other),
        }),
        "careerLearningLibraryOnly" => {
            if !feature(req, Some(course.row.root_account_id), None, "horizon_learning_library_ms2").await? {
                return Ok(Value::Null);
            }
            Ok(json!(course.fields(req).await?.career_learning_library_only))
        }
        "gradeStatuses" => {
            let mut statuses = vec!["late", "missing", "none", "excused"];
            if feature(req, Some(course.row.root_account_id), None, "extended_submission_state").await? {
                statuses.push("extended");
            }
            Ok(json!(statuses))
        }
        "allowFinalGradeOverride" => Ok(json!(
            feature(req, None, Some(id), "final_grades_override").await?
                && setting_true(&course.row, "allow_final_grade_override")
        )),
        "sisId" => {
            if !course.any(req, &["read_sis", "manage_sis"]).await? {
                return Ok(Value::Null);
            }
            Ok(json!(course.fields(req).await?.sis_source_id))
        }
        "account" => {
            let Some(row) = canvas_db::accounts_rows::find_account(pool, course.row.account_id).await.map_err(db_err)?
            else {
                return Ok(Value::Null);
            };
            Ok(node("Account", row.id, &json!({"name": row.name, "workflowState": row.workflow_state}), field))
        }
        "term" => {
            let Some(term) = course.fields(req).await?.enrollment_term_id else {
                return Ok(Value::Null);
            };
            let attrs = attributes(req, "Term", term, field, Value::Null).await?;
            if attrs.is_null() && field.children.iter().any(|c| !matches!(c.name.as_str(), "__typename" | "id" | "_id")) {
                return Ok(Value::Null);
            }
            Ok(node("Term", term, &attrs, field))
        }
        "gradingStandard" => {
            // `default_grading_standard || GradingStandard.default_instance`
            let fields = course.fields(req).await?;
            let standard = match fields.grading_standard_id {
                Some(gs) => Some(gs),
                None if canvas_db::notify_store::course_concluded(pool, id, req.call.ctx.clock.now_naive())
                    .await
                    .map_err(db_err)? =>
                {
                    None
                }
                None => canvas_db::grading_config_rows::account_chain(pool, course.row.account_id)
                    .await
                    .map_err(db_err)?
                    .into_iter()
                    .find_map(|a| a.grading_standard_id),
            };
            let title = match standard {
                Some(gs) => match db::grading_standard_title(pool, gs).await.map_err(db_err)? {
                    Some(title) => json!(title),
                    // `grading_standard` belongs_to a missing row: nil
                    None => return Ok(Value::Null),
                },
                None => json!("Default Grading Scheme"),
            };
            let mut out = Map::new();
            for c in &field.children {
                let v = match c.name.as_str() {
                    "__typename" => json!("GradingStandard"),
                    "_id" => json!(standard.map(|gs| gs.to_string())),
                    _ => title.clone(),
                };
                out.insert(c.key.clone(), v);
            }
            Ok(Value::Object(out))
        }
        "rootOutcomeGroup" => {
            match canvas_db::graphql_grading::find_course_root_outcome_group_id(pool, id).await.map_err(db_err)? {
                Some(group) => outcome_groups::resolve(req, op, group, field, errors).await,
                // `root_outcome_group` creates the missing root group
                None => Err(unported(field)),
            }
        }
        "assignmentGroups" | "assignmentGroupsConnection" => {
            let rows = canvas_db::graphql_rows::gradebook_assignment_groups(pool, id).await.map_err(db_err)?;
            let items = ids(rows.iter().map(|g| g.id));
            if name == "assignmentGroups" {
                let mut out = Vec::new();
                for (gid, attrs) in items {
                    let attrs = attributes(req, "AssignmentGroup", gid, field, attrs).await?;
                    out.push(node("AssignmentGroup", gid, &attrs, field));
                }
                return Ok(Value::Array(out));
            }
            connection(req, op, "AssignmentGroup", items, field).await
        }
        "modulesConnection" => {
            let Some(row) = canvas_db::modules_rows::find_course(pool, id).await.map_err(db_err)? else {
                return Ok(Value::Null);
            };
            let scope = canvas_policy::enrollment_facts::GroupScope {
                users: req.viewer_id().into_iter().map(canvas_policy::ids::UserId).collect(),
                courses: vec![canvas_policy::ids::CourseId(id)],
                ..Default::default()
            };
            let mut perm = crate::routes::modules::ModPerm::load(&req.call, scope, None, &[], &[]).await?;
            let modules = crate::routes::modules::modules_visible_to(pool, &mut perm, &row, req.viewer_id()).await?;
            connection(req, op, "Module", ids(modules.iter().map(|m| m.id)), field).await
        }
        "sectionsConnection" => {
            let rows = db::active_sections(pool, id).await.map_err(db_err)?;
            let items = rows.into_iter().map(|(sid, name)| (sid, json!({"name": name}))).collect();
            connection(req, op, "Section", items, field).await
        }
        "rubricsConnection" => {
            let rows = canvas_db::graphql_inbox_outcomes::bookmarked_rubrics_for_context(pool, "Course", id, None)
                .await
                .map_err(db_err)?;
            let items = rows
                .into_iter()
                .map(|r| (r.id, json!({"title": r.title, "pointsPossible": r.points_possible})))
                .collect();
            connection(req, op, "Rubric", items, field).await
        }
        "customGradeStatusesConnection" => {
            if !feature(req, None, None, "custom_gradebook_statuses").await? {
                return Ok(Value::Null);
            }
            let rows = canvas_db::graphql_grading::account_custom_grade_statuses(pool, course.row.root_account_id)
                .await
                .map_err(db_err)?;
            let items = rows.into_iter().map(|s| (s.id, json!({"name": s.name, "color": s.color}))).collect();
            connection(req, op, "CustomGradeStatus", items, field).await
        }
        "gradingPeriodsConnection" => {
            let rows = canvas_db::graphql_grading::course_grading_periods(pool, id).await.map_err(db_err)?;
            let items = rows.into_iter().map(|p| (p.id, json!({"title": p.title}))).collect();
            connection(req, op, "GradingPeriod", items, field).await
        }
        "foldersConnection" => {
            let rows = db::active_folder_ids(pool, id).await.map_err(db_err)?;
            connection(req, op, "Folder", ids(rows), field).await
        }
        "externalToolsConnection" => {
            let chain: Vec<i64> = canvas_db::accounts_rows::account_chain(pool, course.row.account_id)
                .await
                .map_err(db_err)?
                .into_iter()
                .map(|a| a.id)
                .collect();
            let mut tools = canvas_db::lti_rows::list_active_tools_for_contexts(pool, &[id], &chain, &[])
                .await
                .map_err(db_err)?;
            if tools.len() > 1 {
                // `all_tools_for`: `best_unicode_collation_key(name), id`
                let names: Vec<String> = tools.iter().map(|t| t.name.clone()).collect();
                let order = canvas_db::graphql_reads::icu_order(pool, &names).await.map_err(db_err)?;
                tools.sort_by_key(|t| (order.iter().position(|n| n == &t.name), t.id));
            }
            let items = tools.into_iter().map(|t| (t.id, json!({"name": t.name}))).collect();
            connection(req, op, "ExternalTool", items, field).await
        }
        "imageUrl" => {
            let setting = |key: &str| {
                course.row.settings.as_deref().and_then(|s| canvas_core::yaml::decode(s).ok()).and_then(|v| {
                    v.get(key).and_then(|v| v.as_str().map(str::to_owned)).filter(|v| !v.trim().is_empty())
                })
            };
            if let Some(url) = setting("image_url") {
                return Ok(json!(url));
            }
            // an uploaded image answers a signed download URL
            if setting("image_id").is_some() {
                return Err(unported(field));
            }
            Ok(Value::Null)
        }
        "courseNickname" => {
            // signed in: `nil_user_method` raised for an anonymous viewer
            let user = req.viewer_id().unwrap_or_default();
            Ok(json!(canvas_db::courses_rows::course_nickname_for_user(pool, user, id).await.map_err(db_err)?))
        }
        "filesConnection" => {
            if course.any(req, &["read_as_admin"]).await? {
                return Err(unported(field));
            }
            Err(files_visibility_error(id))
        }
        "pagesConnection" => {
            let rows = ops_modules::course_pages(req, &course.row, &course.facts, None).await?;
            let items = rows
                .into_iter()
                .map(|p| (p.id, json!({"title": p.title, "published": p.workflow_state == "active"})))
                .collect();
            connection(req, op, "Page", items, field).await
        }
        "discussionsConnection" => {
            let rows = ops_modules::course_topics(req, &course.row, &course.facts, None).await?;
            let items = rows
                .into_iter()
                .map(|t| {
                    let published = t.workflow_state != "unpublished"
                        && !(t.workflow_state == "post_delayed" && t.topic_type.as_deref() == Some("Announcement"));
                    (t.id, json!({"title": t.title, "published": published}))
                })
                .collect();
            connection(req, op, "Discussion", items, field).await
        }
        "quizzesConnection" => {
            let rows = ops_modules::course_quiz_items(req, &course.row, &course.facts, None).await?;
            let items = rows
                .into_iter()
                .map(|q| (q.id, json!({"title": q.title, "pointsPossible": q.points_possible, "published": q.published})))
                .collect();
            connection(req, op, "Quiz", items, field).await
        }
        "assignmentsConnection" => {
            let rows = ops_modules::course_assignment_rows(req, &course.row, &mut course.facts, None).await?;
            let items = rows
                .into_iter()
                .map(|a| {
                    (a.id, json!({"name": a.title, "pointsPossible": a.points_possible,
                        "published": a.workflow_state == "published"}))
                })
                .collect();
            connection(req, op, "Assignment", items, field).await
        }
        // `supported` admits nothing else for a signed-in viewer
        _ => Err(unported(field)),
    }
}
