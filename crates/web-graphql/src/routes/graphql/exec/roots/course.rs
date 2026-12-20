//! `Types::CourseType` fields below a readable `course` root, for every
//! viewer who can read it: anonymous viewers of a public course, signed-in
//! outsiders of a course public to them, and members and admins.
//!
//! `supported` admits a selection when some viewer's answer to it is
//! ported; `resolve` answers the 500 for unported fields where this
//! viewer's answer to it is not (a node field `rendered` doesn't list on a
//! non-empty list, say).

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
/// The statistics `ops_extra::course_submission_counts` computes.
const OWN_STATISTICS: &[&str] = &["missingSubmissionsCount", "submissionsDueThisWeekCount", "__typename"];
const ALIGNMENT_STATS: &[&str] = &[
    "totalOutcomes", "alignedOutcomes", "totalAlignments", "totalArtifacts", "alignedArtifacts", "artifactAlignments",
    "__typename",
];
const STREAM_SUMMARY: &[&str] = &["type", "count", "unreadCount", "notificationCategory", "__typename"];
/// `CourseDashboardCardType` fields answered from the course and viewer.
const CARD: &[&str] = &[
    "shortName", "originalName", "longName", "courseCode", "assetString", "href", "isHomeroom", "published", "isFavorited",
    "subtitle", "enrollmentState", "enrollmentType", "observee", "isK5Subject", "useClassicFont",
    "canManage", "canReadAnnouncements", "image", "color", "position", "canChangeCoursePublishState",
    "defaultView", "pagesUrl", "frontPageTitle", "__typename",
];
const GRADER_ADMIN: &[&str] =
    &["read_as_admin", "view_all_grades", "manage_grades", "manage_students", "allow_course_admin_actions"];
/// `Types::SubmissionStateType::DEFAULT_SUBMISSION_STATES`
const SUBMISSION_STATES: &[&str] = &["submitted", "pending_review", "graded"];
/// `CourseSettingsType` fields and the `course_settings_json` key of each
/// (`None`: read from `settings` directly).
const SETTINGS: &[(&str, Option<&str>)] = &[
    ("allowFinalGradeOverride", Some("allow_final_grade_override")),
    ("allowStudentDiscussionTopics", Some("allow_student_discussion_topics")),
    ("allowStudentForumAttachments", Some("allow_student_forum_attachments")),
    ("allowStudentDiscussionEditing", Some("allow_student_discussion_editing")),
    ("allowStudentDiscussionReporting", Some("allow_student_discussion_reporting")),
    ("allowStudentAnonymousDiscussionTopics", Some("allow_student_anonymous_discussion_topics")),
    ("filterSpeedGraderByStudentGroup", Some("filter_speed_grader_by_student_group")),
    ("gradingStandardEnabled", Some("grading_standard_enabled")),
    ("gradingStandardId", Some("grading_standard_id")),
    ("gradePassbackSetting", Some("grade_passback_setting")),
    ("allowStudentOrganizedGroups", Some("allow_student_organized_groups")),
    ("hideFinalGrades", Some("hide_final_grades")),
    ("hideDistributionGraphs", Some("hide_distribution_graphs")),
    ("hideSectionsOnCourseUsersPage", Some("hide_sections_on_course_users_page")),
    ("lockAllAnnouncements", Some("lock_all_announcements")),
    ("usageRightsRequired", Some("usage_rights_required")),
    ("restrictStudentPastView", Some("restrict_student_past_view")),
    ("restrictStudentFutureView", Some("restrict_student_future_view")),
    ("restrictQuantitativeData", None),
    ("showAnnouncementsOnHomePage", Some("show_announcements_on_home_page")),
    ("homePageAnnouncementLimit", Some("home_page_announcement_limit")),
    ("syllabusCourseSummary", Some("syllabus_course_summary")),
    ("homeroomCourse", Some("homeroom_course")),
    ("imageUrl", Some("image_url")),
    ("imageId", Some("image_id")),
    ("bannerImageUrl", Some("banner_image_url")),
    ("bannerImageId", Some("banner_image_id")),
    ("courseColor", Some("course_color")),
    ("friendlyName", None),
    ("defaultDueTime", Some("default_due_time")),
    ("conditionalRelease", Some("conditional_release")),
    ("showTeacherOnlyModuleId", None),
    ("showStudentOnlyModuleId", None),
];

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
    if super::people::supported(kind, f) { return true; }
    if f.name == "__typename" {
        return plain(f);
    }
    if matches!(f.name.as_str(), "_id" | "id") {
        return plain(f);
    }
    if super::content::supported(kind, f) {
        return true;
    }
    match kind {
        // only ever empty or `nil` here: the type's own fields never resolve
        "GroupSet" | "Group" | "User" | "Enrollment" | "PostPolicy" | "Submission" | "File" => true,
        "Page" | "Discussion" => plain(f) && matches!(f.name.as_str(), "title" | "published"),
        "Quiz" => plain(f) && matches!(f.name.as_str(), "title" | "pointsPossible" | "published"),
        "Assignment" => plain(f) && matches!(f.name.as_str(), "name" | "pointsPossible" | "published"),
        "Module" | "ModuleItem" | "AssignmentGroup" | "Folder" | "Term" => objects::supported(kind, f),
        "Section" | "ExternalTool" => plain(f) && f.name == "name",
        "Rubric" => plain(f) && matches!(f.name.as_str(), "title" | "pointsPossible"),
        "CustomGradeStatus" => plain(f) && matches!(f.name.as_str(), "name" | "color"),
        "GradingPeriod" => plain(f) && f.name == "title",
        "Account" => plain(f) && matches!(f.name.as_str(), "name" | "workflowState"),
        "GradingStandard" => plain(f) && f.name == "title",
        _ => false,
    }
}

/// Node fields this module renders on a non-empty list of `kind`, for the
/// kinds `node_supported` admits whatever the selection (their lists are
/// empty or `nil` for a viewer without the right).
fn rendered(kind: &str, f: &Sel) -> bool {
    if super::people::supported(kind, f) { return true; }
    if matches!(f.name.as_str(), "__typename" | "_id" | "id") {
        return plain(f);
    }
    if kind == "File" { return super::content::supported(kind, f); }
    plain(f)
        && match kind {
            "User" | "Group" | "GroupSet" => f.name == "name",
            "PostPolicy" => f.name == "postManually",
            "Enrollment" => matches!(f.name.as_str(), "type" | "state"),
            _ => false,
        }
}

/// Whether every node of a connection selection is `rendered`.
fn connection_rendered(kind: &str, f: &Sel) -> bool {
    f.children.iter().all(|c| match c.name.as_str() {
        "nodes" => c.children.iter().all(|n| rendered(kind, n)),
        "edges" => c.children.iter().all(|e| e.name != "node" || e.children.iter().all(|n| rendered(kind, n))),
        _ => true,
    })
}

/// `select` of a fixed-key object whose fields all answer from `obj`, or
/// the 500 for unported fields when one isn't in `known`.
fn known_object(field: &Sel, known: &[&str], obj: &Value) -> Result<Value, Fallback> {
    if !field.children.iter().all(|c| plain(c) && known.contains(&c.name.as_str())) {
        return Err(unported(field));
    }
    Ok(settings::select(field, obj))
}

/// The non-paging arguments a connection answers here (`filter` keys are
/// checked by [`filter`] when the field resolves).
fn connection_args(kind: &str) -> &'static [&'static str] {
    match kind {
        "Enrollment" => &["filter"],
        "Submission" => &["filter", "studentIds"],
        _ => &[],
    }
}

/// A connection's `filter` argument as JSON, with only `keys`. `None`
/// when absent or `null`; the 500 for unported fields when it holds
/// anything else or a nested variable.
fn filter(req: &GqlRequest, op: &Op, field: &Sel, keys: &[&str]) -> Result<Option<Map<String, Value>>, Fallback> {
    let Some((_, v)) = field.args.iter().find(|(k, _)| k == "filter") else {
        return Ok(None);
    };
    match argument(req, op, v) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(m)) if m.keys().all(|k| keys.contains(&k.as_str())) => Ok(Some(m)),
        _ => Err(unported(field)),
    }
}

/// A list input value: GraphQL coerces a single value to a one-item list.
/// `None` for absent or `null`.
fn strings(v: Option<&Value>, field: &Sel) -> Result<Option<Vec<String>>, Fallback> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(vec![s.clone()])),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| x.as_str().map(str::to_owned).ok_or_else(|| unported(field)))
            .collect::<Result<_, _>>()
            .map(Some),
        _ => Err(unported(field)),
    }
}

/// `relay_or_legacy_ids_prepare_func(kind)` over a list input value.
fn id_list(v: Option<&Value>, kind: &str, field: &Sel) -> Result<Option<Vec<i64>>, Fallback> {
    let Some(raw) = strings(v, field)? else {
        return Ok(None);
    };
    // a bad id is a `GraphQL::ExecutionError` Rails reports in `errors`
    raw.iter().map(|r| helpers::parse_relay_or_legacy_id(r, kind).map_err(|_| unported(field))).collect::<Result<_, _>>().map(Some)
}

pub(super) fn connection_supported(kind: &str, f: &Sel) -> bool {
    f.sub
        && f.args.iter().all(|(k, _)| PAGING.contains(&k.as_str()) || connection_args(kind).contains(&k.as_str()))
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
                                    && (matches!(kind, "User" | "Enrollment") && matches!(p.name.as_str(), "totalCount" | "totalNrOfPages") || matches!(
                                        p.name.as_str(),
                                        "startCursor" | "endCursor" | "hasNextPage" | "hasPreviousPage" | "__typename"
                                    ))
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
    if name == "dashboardCard" {
        return f.sub && f.args.is_empty() && f.children.iter().all(|c| match c.name.as_str() {
            "links" => c.children.iter().all(|l| plain(l) && matches!(l.name.as_str(), "cssClass" | "hidden" | "icon" | "label" | "path" | "__typename")),
            "term" => c.children.iter().all(|t| plain(t) && matches!(t.name.as_str(), "_id" | "id" | "name" | "__typename")),
            _ => plain(c) && CARD.contains(&c.name.as_str()),
        });
    }
    if name == "settings" {
        return f.sub
            && f.args.is_empty()
            && f.children.iter().all(|c| plain(c) && (c.name == "__typename" || SETTINGS.iter().any(|(k, _)| *k == c.name)));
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
async fn attributes(req: &GqlRequest, op: &Op, kind: &str, id: i64, sel: &Sel, attrs: Value) -> Result<Value, Fallback> {
    if sel.children.iter().any(|c| super::people::supported(kind, c) && attrs.get(&c.name).is_none()) {
        return Box::pin(super::people::attributes(req, op, kind, id, sel, attrs["courseId"].as_i64())).await;
    }
    let own = |c: &Sel| !matches!(c.name.as_str(), "__typename" | "id" | "_id");
    if matches!(kind, "Module" | "AssignmentGroup" | "Folder" | "Term") && sel.children.iter().any(own) {
        return objects::attributes(req, kind, id, sel).await;
    }
    Ok(attrs)
}

async fn connection_node(req: &GqlRequest, op: &Op, kind: &str, id: i64, sel: &Sel, attrs: &Value) -> Result<Value, Fallback> {
    if kind == "ModuleItem" || sel.children.iter().any(|c| super::content::supported(kind, c)) {
        return Box::pin(super::content::project(req, op, kind, id, sel)).await;
    }
    let attrs = attributes(req, op, kind, id, sel, attrs.clone()).await?;
    Ok(node(kind, id, &attrs, sel))
}

/// A `graphql-ruby` array connection over `items` (`id`, attributes).
pub(super) async fn connection(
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
                    nodes.push(Box::pin(connection_node(req, op, kind, *id, c, attrs)).await?);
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
                                Box::pin(connection_node(req, op, kind, *id, e, attrs)).await?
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
                &super::people::page_info(kind, items.len(), first.as_ref(), &page),
            ),
        };
        out.insert(c.key.clone(), v);
    }
    Ok(Value::Object(out))
}

fn ids(rows: impl IntoIterator<Item = i64>) -> Vec<(i64, Value)> {
    rows.into_iter().map(|id| (id, Value::Null)).collect()
}

/// Which of `users` hold `right` in the course.
async fn users_granted(req: &GqlRequest, course_id: i64, users: &[i64], right: &str) -> Result<Vec<bool>, Fallback> {
    use canvas_policy::ids::{CourseId, UserId};
    let pool = req.call.ctx.app.db.default_pool();
    let scope = canvas_policy::enrollment_facts::GroupScope {
        users: users.iter().map(|u| UserId(*u)).collect(),
        courses: vec![CourseId(course_id)],
        ..Default::default()
    };
    let facts = canvas_policy::enrollment_facts::load_groups(pool, &scope).await.map_err(db_err)?;
    let env = crate::routes::graphql::flag_env(&req.call).await?;
    let mut flags = crate::policy_flags::PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    flags
        .settle(&env, |f| {
            let p = canvas_policy::Policy::new(&facts, f, now);
            match facts.courses.get(&CourseId(course_id)) {
                Some(c) => users.iter().map(|u| p.grants(c, Some(UserId(*u)), right)).collect(),
                None => vec![false; users.len()],
            }
        })
        .await
        .map_err(db_err)
}

fn roster(course_id: i64, rows: Vec<(i64, Option<String>)>) -> Vec<(i64, Value)> {
    rows.into_iter().map(|(id, name)| (id, json!({"name": name, "courseId": course_id}))).collect()
}

/// A connection of nodes with `name` attributes.
fn named(rows: Vec<(i64, Option<String>)>) -> Vec<(i64, Value)> {
    rows.into_iter().map(|(id, name)| (id, json!({"name": name}))).collect()
}

/// A rights holder's connection: the 500 for unported fields when a node
/// field isn't `rendered`.
async fn listed(req: &GqlRequest, op: &Op, kind: &str, items: Vec<(i64, Value)>, field: &Sel) -> Result<Value, Fallback> {
    if !items.is_empty() && !connection_rendered(kind, field) {
        return Err(unported(field));
    }
    connection(req, op, kind, items, field).await
}

/// `apply_enrollment_visibility` for the viewer.
async fn visibility(req: &GqlRequest, course: &Course) -> Result<helpers::EnrollmentVisibility, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let read_roster = course.any(req, &["read_roster"]).await?;
    let admin = course.any(req, GRADER_ADMIN).await?;
    helpers::EnrollmentVisibility::load(pool, course.row.id, req.viewer_id().unwrap_or_default(), read_roster, admin).await
}

/// `UserSearch.scope_for(course, current_user, include_inactive_enrollments:
/// true)`, by `sortable_name`.
async fn course_users(req: &GqlRequest, course: &Course) -> Result<Vec<(i64, Option<String>)>, Fallback> {
    use canvas_db::graphql_people as gp;
    let pool = req.call.ctx.app.db.default_pool();
    let admin = course.any(req, GRADER_ADMIN).await?;
    let limits = super::super::super::ops_people::section_limits(pool, course.row.id, req.viewer_id().unwrap_or_default()).await?;
    let visibility = match (&limits, admin) {
        (Some(sids), true) => gp::VisibilityFilter::Sections(sids),
        (Some(sids), false) => gp::VisibilityFilter::SectionsLimited(sids),
        (None, true) => gp::VisibilityFilter::Full,
        (None, false) => gp::VisibilityFilter::Limited,
    };
    let query = gp::CourseUsersQuery {
        course_id: course.row.id,
        root_account_id: course.row.root_account_id,
        visibility,
        role_ids: None,
        search_term: None,
        search_id: None,
        include_login_search: false,
        include_sis_search: false,
        include_email_search: false,
        sort_field: "",
        sort_desc: false,
        limit: i64::from(i32::MAX),
    };
    Ok(gp::query_course_people_users(pool, &query).await.map_err(db_err)?.into_iter().map(|u| (u.id, u.name)).collect())
}

/// `CourseSettingsType`: `course_settings_json`'s answer, plus the
/// settings it doesn't carry.
async fn course_settings(req: &GqlRequest, id: i64, field: &Sel) -> Result<Value, Fallback> {
    use canvas_web_core::routes::courses::settings as cs;
    use yaml_rust2::Yaml as Y;
    let pool = req.call.ctx.app.db.default_pool();
    let Some(full) = canvas_db::courses_rows::course_by_id(pool, id).await? else {
        return Ok(Value::Null);
    };
    let json = cs::build_course_settings_json(&req.call, &full).await?;
    let raw = canvas_policy::facts::Settings::parse(full.settings.as_deref());
    // `ID` fields answer a string; `Boolean` fields Ruby truthiness
    let id_of = |v: &Value| match v {
        Value::Number(n) => json!(n.to_string()),
        Value::String(s) => json!(s),
        _ => Value::Null,
    };
    let mut out = Map::new();
    for c in &field.children {
        let v = match SETTINGS.iter().find(|(k, _)| *k == c.name) {
            None => json!("CourseSettings"),
            Some((name, Some(key))) => match (*name, &json[*key]) {
                ("gradingStandardId" | "imageId" | "bannerImageId", v) => id_of(v),
                (_, v) => v.clone(),
            },
            Some((name, None)) => match *name {
                "friendlyName" => json!(cs::str_setting(&raw, "alt_name")?),
                // `"true"`/`"false"` strings answer booleans, anything else as stored
                "restrictQuantitativeData" => match raw.get("restrict_quantitative_data") {
                    None | Some(Y::Null) => json!(false),
                    Some(Y::Boolean(b)) => json!(b),
                    Some(Y::String(s)) if s == "true" => json!(true),
                    Some(Y::String(s)) if s == "false" => json!(false),
                    Some(_) => return Err(unported(field)),
                },
                key => {
                    let key = if key == "showTeacherOnlyModuleId" { "show_teacher_only_module_id" } else { "show_student_only_module_id" };
                    match raw.get(key) {
                        None | Some(Y::Null) => Value::Null,
                        Some(Y::Integer(n)) => json!(n.to_string()),
                        Some(Y::String(s)) => json!(s),
                        Some(_) => return Err(unported(field)),
                    }
                }
            },
        };
        out.insert(c.key.clone(), v);
    }
    Ok(Value::Object(out))
}

/// `CourseDashboardCardType`'s fields that read the course and viewer.
async fn dashboard_card(req: &GqlRequest, id: i64, field: &Sel) -> Result<Value, Fallback> {
    use crate::routes::dashboard::cards::map_courses_for_menu_parts;
    let ctx = &req.call.ctx;
    let pool = ctx.app.db.default_pool();
    let Some(row) = canvas_db::dashboard_rows::dashboard_course(pool, id).await? else {
        return Ok(Value::Null);
    };
    let locale = crate::api::locale::select(ctx, crate::api::locale::Context::None).await?;
    let origin = crate::notifications::base_url(ctx);
    let tabs = field.children.iter().any(|c| c.name == "links");
    let mut cards = map_courses_for_menu_parts(
        &ctx.app, locale, ctx.domain_root_account.id, ctx.clock.now_naive(), &origin,
        req.user_id, std::slice::from_ref(&row), &Default::default(), tabs,
    ).await?;
    let Some(Value::Object(mut card)) = cards.pop() else {return Ok(Value::Null)};
    card.insert("enrollmentType".into(), Value::Null);
    card.insert("enrollmentState".into(), Value::Null);
    card.insert("isFavorited".into(), json!(db::course_favorited(pool, req.user_id, id).await.map_err(db_err)?));
    let value = super::super::super::ops_w31_gradebook::dashboard::graphql_card(&row, card);
    Ok(settings::select(field, &value))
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
            let user = req.viewer_id().unwrap_or_default();
            let summary = if db::has_course_stream_items(pool, user, id).await.map_err(db_err)? {
                let summary = field.children.iter().filter(|c| c.name == "summary");
                if !summary.clone().all(|c| c.children.iter().all(|s| plain(s) && STREAM_SUMMARY.contains(&s.name.as_str()))) {
                    return Err(unported(field));
                }
                super::super::super::ops_w31_gradebook::dashboard::course_summary(pool, user, id).await?
            } else {
                Vec::new()
            };
            let mut out = Map::new();
            for c in &field.children {
                let v = if c.name == "summary" {
                    Value::Array(summary.iter().map(|s| settings::select(c, s)).collect())
                } else {
                    json!("ActivityStream")
                };
                out.insert(c.key.clone(), v);
            }
            Ok(Value::Object(out))
        }
        "postPolicy" => {
            if !course.any(req, &["manage_grades"]).await? {
                return Ok(Value::Null);
            }
            match db::default_post_policy(pool, id).await.map_err(db_err)? {
                None => Ok(Value::Null),
                Some((pid, manual)) if field.children.iter().all(|c| rendered("PostPolicy", c)) => {
                    Ok(node("PostPolicy", pid, &json!({"postManually": manual}), field))
                }
                Some(_) => Err(unported(field)),
            }
        }
        "assignmentPostPolicies" => {
            if !course.any(req, &["manage_grades"]).await? {
                return Ok(Value::Null);
            }
            let rows = db::assignment_post_policies(pool, id).await.map_err(db_err)?;
            let items = rows.into_iter().map(|(pid, manual)| (pid, json!({"postManually": manual}))).collect();
            listed(req, op, "PostPolicy", items, field).await
        }
        "outcomeAlignmentStats" => {
            if !course.any(req, &["manage_outcomes"]).await? {
                return Ok(Value::Null);
            }
            match super::super::super::ops_reads::course_alignment_stats(req, id, course.row.root_account_id).await? {
                Value::Null => Ok(Value::Null),
                stats => known_object(field, ALIGNMENT_STATS, &stats),
            }
        }
        "availableModerators" | "availableModeratorsCount" => {
            if !course.any(req, MANAGE_ASSIGNMENTS).await? {
                return Ok(Value::Null);
            }
            // `participating_instructors.distinct.select { |u| grants_right?(u, :select_final_grade) }`
            let instructors = db::participating_instructors(pool, id).await.map_err(db_err)?;
            let ids: Vec<i64> = instructors.iter().map(|(u, _)| *u).collect();
            let granted = users_granted(req, id, &ids, "select_final_grade").await?;
            let moderators: Vec<_> = instructors.into_iter().zip(granted).filter(|(_, g)| *g).map(|(u, _)| u).collect();
            if name == "availableModeratorsCount" {
                return Ok(json!(moderators.len()));
            }
            listed(req, op, "User", roster(id, moderators), field).await
        }
        "enrollmentsConnection" => {
            if !course.any(req, ROSTER).await? {
                return Ok(Value::Null);
            }
            // `filter: null` replaces the `{}` default: `filter[:states]` raises
            if field.args.iter().any(|(k, v)| k == "filter" && matches!(argument(req, op, v), Some(Value::Null))) {
                return Err(Fallback::nil_method("[]"));
            }
            // `filter[:states].present? ? where(workflow_state: states) : active`
            let f = filter(req, op, field, &["states", "types", "userIds", "associatedUserIds"])?.unwrap_or_default();
            let states = strings(f.get("states"), field)?.filter(|s| !s.is_empty());
            let types = strings(f.get("types"), field)?.filter(|s| !s.is_empty());
            let users = id_list(f.get("userIds"), "User", field)?.filter(|s| !s.is_empty());
            let associated = id_list(f.get("associatedUserIds"), "User", field)?.filter(|s| !s.is_empty());
            let vis = visibility(req, course).await?;
            let rows = db::all_enrollments(pool, id).await.map_err(db_err)?;
            let items = rows
                .into_iter()
                .filter(|e| vis.admits(e.course_section_id, &e.kind, e.limit_privileges_to_course_section, e.user_id))
                .filter(|e| match &states {
                    Some(states) => states.contains(&e.workflow_state),
                    None => e.workflow_state != "deleted",
                })
                .filter(|e| associated.as_ref().is_none_or(|a| e.associated_user_id.is_some_and(|u| a.contains(&u))))
                .filter(|e| users.as_ref().is_none_or(|u| u.contains(&e.user_id)))
                .filter(|e| types.as_ref().is_none_or(|t| t.contains(&e.kind)))
                .map(|e| (e.id, json!({"courseId": id, "type": e.kind, "state": e.workflow_state})))
                .collect();
            listed(req, op, "Enrollment", items, field).await
        }
        "usersConnection" | "usersConnectionCount" => {
            if !course.any(req, ROSTER).await? {
                return Ok(Value::Null);
            }
            let users = course_users(req, course).await?;
            if name == "usersConnectionCount" {
                return Ok(json!(users.len()));
            }
            listed(req, op, "User", roster(id, users), field).await
        }
        "groupsConnection" => {
            if !course.any(req, &["read_roster"]).await? {
                return Ok(Value::Null);
            }
            let groups = db::active_groups(pool, id).await.map_err(db_err)?;
            listed(req, op, "Group", named(groups), field).await
        }
        "relevantGradingPeriodGroup" => {
            match canvas_db::graphql_grading::course_relevant_grading_period_group(pool, id).await.map_err(db_err)? {
                None => Ok(Value::Null),
                Some(g) => {
                    let known = ["_id", "id", "__typename", "title", "weighted", "displayTotals"];
                    if !field.children.iter().all(|c| plain(c) && known.contains(&c.name.as_str())) {
                        return Err(unported(field));
                    }
                    let attrs = json!({"title": g.title, "weighted": g.weighted, "displayTotals": g.display_totals_for_all_grading_periods});
                    Ok(node("GradingPeriodGroup", g.id, &attrs, field))
                }
            }
        }
        "groupSets" | "groupSetsConnection" => {
            // `get_group_sets`: `[]` unless the viewer manages groups, then the
            // collaborative sets (`include_non_collaborative` isn't ported)
            let sets = if course.any(req, MANAGE_GROUPS).await? {
                named(db::group_sets(pool, id, Some(false)).await.map_err(db_err)?)
            } else {
                Vec::new()
            };
            if name == "groupSets" {
                if !sets.is_empty() && !field.children.iter().all(|c| rendered("GroupSet", c)) {
                    return Err(unported(field));
                }
                let mut nodes = Vec::new();
                for (gid, attrs) in sets {
                    let attrs = attributes(req, op, "GroupSet", gid, field, attrs).await?;
                    nodes.push(node("GroupSet", gid, &attrs, field));
                }
                return Ok(Value::Array(nodes));
            }
            listed(req, op, "GroupSet", sets, field).await
        }
        "submissionsConnection" => {
            // `filter` beyond `states` (sections, dates, peer reviews) isn't ported
            let f = filter(req, op, field, &["states"])?.unwrap_or_default();
            let states = match strings(f.get("states"), field)? {
                Some(states) => states,
                None => SUBMISSION_STATES.iter().map(|s| s.to_string()).collect(),
            };
            let students = match field.args.iter().find(|(k, _)| k == "studentIds") {
                Some((_, v)) => id_list(argument(req, op, v).as_ref(), "User", field)?,
                None => None,
            };
            let mut users = if course.any(req, &["manage_grades", "view_all_grades"]).await? {
                // `CourseVisibleStudentUserIdsLoader`
                visibility(req, course).await?.visible_student_user_ids(pool, id).await?
            } else if course.any(req, &["read_grades"]).await? {
                req.viewer_id().into_iter().collect()
            } else {
                Vec::new()
            };
            // `allowed_user_ids &= student_ids` when present
            if let Some(students) = students.filter(|s| !s.is_empty()) {
                let mut seen = std::collections::HashSet::new();
                users.retain(|u| students.contains(u) && seen.insert(*u));
            }
            let states: Vec<&str> = states.iter().map(String::as_str).collect();
            let rows = if users.is_empty() {
                Vec::new()
            } else {
                db::course_submissions(pool, id, &users, &states).await.map_err(db_err)?
            };
            listed(req, op, "Submission", ids(rows), field).await
        }
        "submissionStatistics" => {
            if let Some(user) = req.viewer_id()
                && db::viewer_has_course_work(pool, user, id).await.map_err(db_err)?
            {
                if !field.children.iter().all(|c| plain(c) && OWN_STATISTICS.contains(&c.name.as_str())) {
                    return Err(unported(field));
                }
                let (missing, due) =
                    super::super::super::ops_extra::course_submission_counts(req, id, course.row.root_account_id).await?;
                return Ok(settings::select(
                    field,
                    &json!({"__typename": "SubmissionStatistics", "missingSubmissionsCount": missing,
                        "submissionsDueThisWeekCount": due}),
                ));
            }
            // `CourseSubmissionDataLoader` and `ObservedStudentsLoader` find
            // nothing for this viewer: every count is 0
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
            let attrs = attributes(req, op, "Term", term, field, Value::Null).await?;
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
                    "id" => json!(helpers::encode_relay_id("GradingStandard", standard.map(|gs| gs.to_string()).unwrap_or_default())),
                    _ => title.clone(),
                };
                out.insert(c.key.clone(), v);
            }
            Ok(Value::Object(out))
        }
        "rootOutcomeGroup" => {
            let group = match canvas_db::graphql_grading::find_course_root_outcome_group_id(pool, id).await.map_err(db_err)? {
                Some(group) => group,
                // `root_outcome_group` is `find_or_create_root(course, true)`;
                // a rerun after a later fallback finds the group
                None => {
                    let name = course.row.name.clone().unwrap_or_else(|| "ROOT".into());
                    super::super::super::ops_inbox_outcomes::find_or_create_root_outcome_group(
                        req,
                        Some(("Course", id)),
                        &name,
                        course.row.root_account_id,
                    )
                    .await?
                    .id
                }
            };
            outcome_groups::resolve(req, op, group, field, errors).await
        }
        "assignmentGroups" | "assignmentGroupsConnection" => {
            let rows = canvas_db::graphql_rows::gradebook_assignment_groups(pool, id).await.map_err(db_err)?;
            let items = ids(rows.iter().map(|g| g.id));
            if name == "assignmentGroups" {
                let mut out = Vec::new();
                for (gid, attrs) in items {
                    let attrs = attributes(req, op, "AssignmentGroup", gid, field, attrs).await?;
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
            // `Attachment.active` by id: its `public_download_url`
            let Some(raw) = setting("image_id") else {
                return Ok(Value::Null);
            };
            let Ok(aid) = raw.trim().parse::<i64>() else {
                return Err(unported(field));
            };
            match canvas_db::files_store::attachment_by_id(pool, aid).await? {
                Some(att) if att.file_state.as_deref() == Some("available") => {
                    Ok(json!(crate::routes::files::attachment_public_url(&req.call, &att).await?))
                }
                _ => Ok(Value::Null),
            }
        }
        "courseNickname" => {
            // signed in: `nil_user_method` raised for an anonymous viewer
            let user = req.viewer_id().unwrap_or_default();
            Ok(json!(canvas_db::courses_rows::course_nickname_for_user(pool, user, id).await.map_err(db_err)?))
        }
        "filesConnection" => {
            // A connection's type resolves without materializing the lazy attachment scope.
            if field.children.iter().all(|c| c.name == "__typename") {
                return Ok(settings::select(field, &json!({"__typename": "FileConnection"})));
            }
            if !course.any(req, &["read_as_admin"]).await? {
                return Err(files_visibility_error(id));
            }
            let rows = db::course_attachments(pool, id).await.map_err(db_err)?;
            let items = rows.into_iter().map(|(aid, name)| (aid, json!({"displayName": name}))).collect();
            listed(req, op, "File", items, field).await
        }
        "settings" => course_settings(req, id, field).await,
        "dashboardCard" => Box::pin(dashboard_card(req, id, field)).await,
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
