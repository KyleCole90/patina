//! Batch 2 high-frequency GraphQL operations:
//! 20. `GetCourseQuery` (discussion edit v2 / course metadata, #3 overall)
//! 21. `GetStudentEntriesDiscussionQuery` (discussion student entry lookup, #9 overall)
//! 22. `GetModuleItemsStudentQuery` (modules v2 student items, #11 overall)
//! 23. `GradebookEnrollmentsQuery` (SRGB enrollments, #26 overall)
//! 24. `GetDiscussionTopicEntryCount` (discussion reply count)
//! 25. `GetCourseUserQuery` (discussion course users)

use std::collections::HashMap;
use std::sync::OnceLock;

use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use canvas_db::graphql_rows as gdb;
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{CourseId, UserId};
use canvas_policy::modules_facts;

use crate::policy_flags::PolicyFlags;

use super::doc::doc_hash;
use super::helpers::{
    DEFAULT_MAX_PAGE_SIZE, data_response, encode_cursor, encode_relay_id, iso8601,
    paginate_connection, var_i64, var_id, var_str,
};
use super::{GqlRequest, Outcome, flag_env};

fn parse_legacy_id(raw: &str) -> Option<i64> {
    if !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()) {
        raw.parse::<i64>().ok()
    } else {
        None
    }
}

// ============================================================================
// Canonical query documents
// ============================================================================

const DOC_GET_COURSE_PLAIN: &str = r#"
  query GetCourseQuery($courseId: ID!) {
    legacyNode(_id: $courseId, type: Course) {
      ...EditV2Course
    }
  }
  fragment EditV2Course on Course {
    _id
    id
    name
    groupSets {
      ...EditV2GroupSet
    }
    assignmentGroupsConnection {
      nodes {
        ...EditV2AssignmentGroup
      }
    }
    assignmentGroups {
      ...EditV2AssignmentGroup
    }
    usersConnection(filter: {enrollmentTypes: StudentEnrollment, enrollmentStates: active}) {
      nodes {
        _id
        name
      }
    }
    groupSetsConnection {
      nodes {
        ...EditV2GroupSet
      }
    }
    sectionsConnection {
      nodes {
        _id
        name
      }
    }
  }
  fragment EditV2AssignmentGroup on AssignmentGroup {
    _id
    id
    name
  }
  fragment EditV2GroupSet on GroupSet {
    _id
    id
    name
    groups {
      ...EditV2Group
    }
  }
  fragment EditV2Group on Group {
    _id
    id
    name
  }
"#;

const DOC_GET_COURSE_APOLLO: &str = r#"
  query GetCourseQuery($courseId: ID!) {
    legacyNode(_id: $courseId, type: Course) {
      ...EditV2Course
      __typename
    }
  }
  fragment EditV2Course on Course {
    _id
    id
    name
    groupSets {
      ...EditV2GroupSet
      __typename
    }
    assignmentGroupsConnection {
      nodes {
        ...EditV2AssignmentGroup
        __typename
      }
      __typename
    }
    assignmentGroups {
      ...EditV2AssignmentGroup
      __typename
    }
    usersConnection(filter: {enrollmentTypes: StudentEnrollment, enrollmentStates: active}) {
      nodes {
        _id
        name
        __typename
      }
      __typename
    }
    groupSetsConnection {
      nodes {
        ...EditV2GroupSet
        __typename
      }
      __typename
    }
    sectionsConnection {
      nodes {
        _id
        name
        __typename
      }
      __typename
    }
    __typename
  }
  fragment EditV2AssignmentGroup on AssignmentGroup {
    _id
    id
    name
    __typename
  }
  fragment EditV2GroupSet on GroupSet {
    _id
    id
    name
    groups {
      ...EditV2Group
      __typename
    }
    __typename
  }
  fragment EditV2Group on Group {
    _id
    id
    name
    __typename
  }
"#;

const DOC_GET_MODULE_ITEMS_STUDENT: &str = r#"
  query GetModuleItemsStudentQuery($moduleId: ID!, $cursor: String, $first: Int) {
    legacyNode(_id: $moduleId, type: Module) {
      ... on Module {
        moduleItemsConnection(first: $first, after: $cursor) {
          edges {
            cursor
            node {
              _id
              id
              url
              title
              published
              newTab
              indent
              position
              masteryPaths {
                locked
                chooseUrl
                awaitingChoice
                stillProcessing
                assignmentSetCount
              }
              content {
                ... on Assignment {
                  _id
                  id
                  title
                  type: __typename
                  pointsPossible
                  isNewQuiz
                  submissionsConnection(filter: { includeUnsubmitted: true }) {
                    nodes {
                      _id
                      cachedDueDate
                      missing
                    }
                  }
                }
                ... on Discussion {
                  _id
                  id
                  title
                  type: __typename
                  lockAt
                  todoDate
                  discussionType
                  graded
                  replyToEntryRequiredCount
                  submissionsConnection(filter: { includeUnsubmitted: true }) {
                    nodes {
                      _id
                      cachedDueDate
                      missing
                    }
                  }
                  checkpoints {
                    dueAt(applyOverrides: true)
                    name
                    tag
                  }
                }
                ... on File {
                  _id
                  id
                  title: displayName
                  type: __typename
                  contentType
                  size
                  thumbnailUrl
                  url
                }
                ... on Page {
                  _id
                  id
                  title
                  type: __typename
                }
                ... on Quiz {
                  _id
                  id
                  title
                  type: __typename
                  pointsPossible
                  submissionsConnection(filter: { includeUnsubmitted: true }) {
                    nodes {
                      _id
                      cachedDueDate
                      missing
                    }
                  }
                }
                ... on ExternalUrl {
                  title
                  type: __typename
                  url
                  newTab
                }
                ... on ModuleExternalTool {
                  title
                  type: __typename
                  url
                }
                ... on ExternalTool {
                  type: __typename
                  url
                }
                ... on SubHeader {
                  title
                  type: __typename
                }
              }
            }
          }
          pageInfo {
            hasNextPage
            endCursor
          }
        }
      }
    }
  }
"#;

const DOC_GRADEBOOK_ENROLLMENTS: &str = r#"
  query GradebookEnrollmentsQuery($courseId: ID!, $cursor: String) {
    course(id: $courseId) {
      enrollmentsConnection(
        first: 100
        after: $cursor
        filter: {
          states: [active, invited, completed]
          types: [StudentEnrollment, StudentViewEnrollment]
        }
      ) {
        nodes {
          user {
            id: _id
            name
            sortableName
          }
          courseSectionId
          state
        }
        pageInfo {
          hasNextPage
          endCursor
        }
      }
    }
  }
"#;

const DOC_GET_DISCUSSION_ENTRY_COUNT_PLAIN: &str = r#"
  query GetDiscussionTopicEntryCount($discussionTopicId: ID!) {
    legacyNode(_id: $discussionTopicId, type: Discussion) {
      ... on Discussion {
        _id
        entryCounts {
          repliesCount
        }
      }
    }
  }
"#;

const DOC_GET_DISCUSSION_ENTRY_COUNT_APOLLO: &str = r#"
  query GetDiscussionTopicEntryCount($discussionTopicId: ID!) {
    legacyNode(_id: $discussionTopicId, type: Discussion) {
      ... on Discussion {
        _id
        entryCounts {
          repliesCount
          __typename
        }
        __typename
      }
      __typename
    }
  }
"#;

const DOC_GET_COURSE_USER_PLAIN: &str = r#"
  query GetCourseUserQuery($courseId: ID!) {
    legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        ...DiscussionPostCourse
      }
    }
  }
  fragment DiscussionPostCourse on Course {
    _id
    id
    name
    usersConnection {
      nodes {
        _id
        id
        name
      }
    }
  }
"#;

const DOC_GET_COURSE_USER_APOLLO: &str = r#"
  query GetCourseUserQuery($courseId: ID!) {
    legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        ...DiscussionPostCourse
        __typename
      }
      __typename
    }
  }
  fragment DiscussionPostCourse on Course {
    _id
    id
    name
    usersConnection {
      nodes {
        _id
        id
        name
        __typename
      }
      __typename
    }
    __typename
  }
"#;

/// Not a UI document: `course(id:)` users and each user's enrollments in
/// any course (`UserType#enrollments` without `courseId`). Ad hoc documents
/// over these fields project onto it.
const DOC_COURSE_USERS_ENROLLMENTS: &str = r#"
  query CourseUsersEnrollmentsQuery($courseId: ID!) {
    course(id: $courseId) {
      usersConnection {
        nodes {
          _id
          id
          name
          enrollments {
            _id
          }
        }
      }
    }
  }
"#;

struct Batch2Hashes {
    get_course_plain: String,
    get_course_apollo: String,
    get_module_items_student: String,
    gradebook_enrollments: String,
    get_discussion_entry_count_plain: String,
    get_discussion_entry_count_apollo: String,
    get_course_user_plain: String,
    get_course_user_apollo: String,
    course_users_enrollments: String,
}

/// Registers this module's documents with `doc::doc_hash`.
pub(super) fn warm() {
    hashes();
}

fn hashes() -> &'static Batch2Hashes {
    static H: OnceLock<Batch2Hashes> = OnceLock::new();
    H.get_or_init(|| Batch2Hashes {
        get_course_plain: doc_hash(DOC_GET_COURSE_PLAIN),
        get_course_apollo: doc_hash(DOC_GET_COURSE_APOLLO),
        get_module_items_student: doc_hash(DOC_GET_MODULE_ITEMS_STUDENT),
        gradebook_enrollments: doc_hash(DOC_GRADEBOOK_ENROLLMENTS),
        get_discussion_entry_count_plain: doc_hash(DOC_GET_DISCUSSION_ENTRY_COUNT_PLAIN),
        get_discussion_entry_count_apollo: doc_hash(DOC_GET_DISCUSSION_ENTRY_COUNT_APOLLO),
        get_course_user_plain: doc_hash(DOC_GET_COURSE_USER_PLAIN),
        get_course_user_apollo: doc_hash(DOC_GET_COURSE_USER_APOLLO),
        course_users_enrollments: doc_hash(DOC_COURSE_USERS_ENROLLMENTS),
    })
}

pub(super) fn lookup(req: super::Operation) -> Option<super::Resolver> {
    let h = hashes();
    let op = req.op_name;
    if req.doc_hash == h.get_course_plain && (op.is_empty() || op == "GetCourseQuery") {
        return Some(resolver!(get_course_query, false));
    }
    if req.doc_hash == h.get_course_apollo && (op.is_empty() || op == "GetCourseQuery") {
        return Some(resolver!(get_course_query, true));
    }
    if req.doc_hash == h.get_module_items_student
        && (op.is_empty() || op == "GetModuleItemsStudentQuery")
    {
        return Some(resolver!(get_module_items_student));
    }
    if req.doc_hash == h.gradebook_enrollments
        && (op.is_empty() || op == "GradebookEnrollmentsQuery")
    {
        return Some(resolver!(gradebook_enrollments));
    }
    if req.doc_hash == h.get_discussion_entry_count_plain
        && (op.is_empty() || op == "GetDiscussionTopicEntryCount")
    {
        return Some(resolver!(get_discussion_entry_count, false));
    }
    if req.doc_hash == h.get_discussion_entry_count_apollo
        && (op.is_empty() || op == "GetDiscussionTopicEntryCount")
    {
        return Some(resolver!(get_discussion_entry_count, true));
    }
    if req.doc_hash == h.get_course_user_plain && (op.is_empty() || op == "GetCourseUserQuery") {
        return Some(resolver!(get_course_user, false));
    }
    if req.doc_hash == h.get_course_user_apollo && (op.is_empty() || op == "GetCourseUserQuery") {
        return Some(resolver!(get_course_user, true));
    }
    if req.doc_hash == h.course_users_enrollments && (op.is_empty() || op == "CourseUsersEnrollmentsQuery") {
        return Some(resolver!(course_users_enrollments));
    }
    None
}

fn null_field(req: &GqlRequest, key: &str) -> Outcome {
    let mut data = Map::new();
    data.insert(key.into(), Value::Null);
    Ok(req.call.json(data_response(data)))
}

fn grants_any(
    p: &Policy<'_>,
    r: &canvas_policy::facts::Course,
    u: Option<UserId>,
    rights: &[&str],
) -> bool {
    rights.iter().any(|right| p.grants(r, u, right))
}

// ============================================================================
// 20. GetCourseQuery (EditV2Course)
// ============================================================================

async fn get_course_query(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return super::variables::required_variable(req, "courseId");
    };
    let Some(course_id) = parse_legacy_id(&raw_id) else {
        return null_field(req, "legacyNode");
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(course) = gdb::find_course(pool, course_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return null_field(req, "legacyNode");
    };
    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let (can_read, can_manage_groups, can_read_users) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let Some(c) = facts.courses.get(&CourseId(course.id)) else {
                return (false, false, false);
            };
            let u = Some(UserId(req.user_id));
            let read = p.grants(c, u, "read");
            let mg = grants_any(
                &p,
                c,
                u,
                &[
                    "manage_groups_add",
                    "manage_groups_manage",
                    "manage_groups_delete",
                ],
            );
            let ru = grants_any(
                &p,
                c,
                u,
                &["read_roster", "view_all_grades", "manage_grades"],
            );
            (read, mg, ru)
        })
        .await
        .map_err(super::raised::db_err)?;
    if !can_read {
        return null_field(req, "legacyNode");
    }

    let visible_users = if can_read_users {
        super::ops_reads::section_visible_user_ids(req, course.id).await?
    } else {
        None
    };

    let ags = gdb::gradebook_assignment_groups(pool, course.id)
        .await
        .map_err(super::raised::db_err)?;
    let sections = gdb::active_course_sections(pool, course.id)
        .await
        .map_err(super::raised::db_err)?;

    let group_sets_json: Vec<Value> = if can_manage_groups {
        let cats = gdb::course_collaborative_group_categories(pool, course.id)
            .await
            .map_err(super::raised::db_err)?;
        let cat_ids: Vec<i64> = cats.iter().map(|c| c.id).collect();
        let groups = gdb::active_groups_for_categories(pool, &cat_ids)
            .await
            .map_err(super::raised::db_err)?;
        let mut by_cat: HashMap<i64, Vec<Value>> = HashMap::new();
        for g in groups {
            let mut gm = Map::new();
            gm.insert("_id".into(), Value::String(g.id.to_string()));
            gm.insert("id".into(), Value::String(encode_relay_id("Group", g.id)));
            gm.insert(
                "name".into(),
                g.name.map(Value::String).unwrap_or(Value::Null),
            );
            if with_typename {
                gm.insert("__typename".into(), Value::String("Group".into()));
            }
            by_cat.entry(g.group_category_id).or_default().push(Value::Object(gm));
        }
        cats.into_iter()
            .map(|c| {
                let mut m = Map::new();
                m.insert("_id".into(), Value::String(c.id.to_string()));
                m.insert(
                    "id".into(),
                    Value::String(encode_relay_id("GroupSet", c.id)),
                );
                m.insert(
                    "name".into(),
                    c.name.map(Value::String).unwrap_or(Value::Null),
                );
                m.insert(
                    "groups".into(),
                    Value::Array(by_cat.remove(&c.id).unwrap_or_default()),
                );
                if with_typename {
                    m.insert("__typename".into(), Value::String("GroupSet".into()));
                }
                Value::Object(m)
            })
            .collect()
    } else {
        vec![]
    };

    let ag_nodes: Vec<Value> = ags
        .iter()
        .map(|ag| {
            let mut m = Map::new();
            m.insert("_id".into(), Value::String(ag.id.to_string()));
            m.insert(
                "id".into(),
                Value::String(encode_relay_id("AssignmentGroup", ag.id)),
            );
            m.insert(
                "name".into(),
                ag.name.clone().map(Value::String).unwrap_or(Value::Null),
            );
            if with_typename {
                m.insert("__typename".into(), Value::String("AssignmentGroup".into()));
            }
            Value::Object(m)
        })
        .collect();

    // Connection defaults: first=20 (GraphQLTuning.default_page_size)
    let ag_conn_page =
        paginate_connection(&ag_nodes, None, None, None, None, DEFAULT_MAX_PAGE_SIZE);
    let mut ag_conn = Map::new();
    ag_conn.insert(
        "nodes".into(),
        Value::Array(
            ag_conn_page
                .edges
                .into_iter()
                .map(|(_, v)| v.clone())
                .collect(),
        ),
    );
    if with_typename {
        ag_conn.insert(
            "__typename".into(),
            Value::String("AssignmentGroupConnection".into()),
        );
    }

    let users_conn_val = if can_read_users {
        let users = gdb::course_active_students_ordered(pool, course.id)
            .await
            .map_err(super::raised::db_err)?;
        let users: Vec<_> = users
            .into_iter()
            .filter(|u| visible_users.as_ref().is_none_or(|v| v.contains(&u.id)))
            .collect();
        let user_nodes: Vec<Value> = users
            .into_iter()
            .map(|u| {
                let mut m = Map::new();
                m.insert("_id".into(), Value::String(u.id.to_string()));
                m.insert(
                    "name".into(),
                    u.name.map(Value::String).unwrap_or(Value::Null),
                );
                if with_typename {
                    m.insert("__typename".into(), Value::String("User".into()));
                }
                Value::Object(m)
            })
            .collect();
        let page = paginate_connection(&user_nodes, None, None, None, None, DEFAULT_MAX_PAGE_SIZE);
        let mut uc = Map::new();
        uc.insert(
            "nodes".into(),
            Value::Array(page.edges.into_iter().map(|(_, v)| v.clone()).collect()),
        );
        if with_typename {
            uc.insert("__typename".into(), Value::String("UserConnection".into()));
        }
        Value::Object(uc)
    } else {
        Value::Null
    };

    let gs_conn_page =
        paginate_connection(&group_sets_json, None, None, None, None, DEFAULT_MAX_PAGE_SIZE);
    let mut gs_conn = Map::new();
    gs_conn.insert(
        "nodes".into(),
        Value::Array(
            gs_conn_page
                .edges
                .into_iter()
                .map(|(_, v)| v.clone())
                .collect(),
        ),
    );
    if with_typename {
        gs_conn.insert(
            "__typename".into(),
            Value::String("GroupSetConnection".into()),
        );
    }

    let sec_nodes: Vec<Value> = sections
        .into_iter()
        .map(|s| {
            let mut m = Map::new();
            m.insert("_id".into(), Value::String(s.id.to_string()));
            m.insert("name".into(), Value::String(s.name));
            if with_typename {
                m.insert("__typename".into(), Value::String("Section".into()));
            }
            Value::Object(m)
        })
        .collect();
    let sec_conn_page =
        paginate_connection(&sec_nodes, None, None, None, None, DEFAULT_MAX_PAGE_SIZE);
    let mut sec_conn = Map::new();
    sec_conn.insert(
        "nodes".into(),
        Value::Array(
            sec_conn_page
                .edges
                .into_iter()
                .map(|(_, v)| v.clone())
                .collect(),
        ),
    );
    if with_typename {
        sec_conn.insert(
            "__typename".into(),
            Value::String("SectionConnection".into()),
        );
    }

    let mut node = Map::new();
    node.insert("_id".into(), Value::String(course.id.to_string()));
    node.insert("id".into(), Value::String(encode_relay_id("Course", course.id)));
    node.insert(
        "name".into(),
        course.name.map(Value::String).unwrap_or(Value::Null),
    );
    node.insert("groupSets".into(), Value::Array(group_sets_json));
    node.insert("assignmentGroupsConnection".into(), Value::Object(ag_conn));
    node.insert("assignmentGroups".into(), Value::Array(ag_nodes));
    node.insert("usersConnection".into(), users_conn_val);
    node.insert("groupSetsConnection".into(), Value::Object(gs_conn));
    node.insert("sectionsConnection".into(), Value::Object(sec_conn));
    if with_typename {
        node.insert("__typename".into(), Value::String("Course".into()));
    }

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 22. GetModuleItemsStudentQuery
// ============================================================================

async fn get_module_items_student(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "moduleId") else {
        return super::variables::required_variable(req, "moduleId");
    };
    let mod_id = super::helpers::node_row_id(req, &raw_id, "Module", super::helpers::missing_module).await?;
    let pool = req.call.ctx.app.db.default_pool();
    let Some(cm) = gdb::find_module(pool, mod_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return Err(super::helpers::missing_module());
    };
    if cm.context_type != "Course" || cm.workflow_state == "deleted" {
        return null_field(req, "legacyNode");
    }

    let viewer_uid = req.viewer_id().map(UserId);
    let scope = GroupScope {
        users: viewer_uid.into_iter().collect(),
        courses: vec![CourseId(cm.context_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    modules_facts::load_into(pool, &mut facts, &[cm.id], &[])
        .await
        .map_err(super::raised::db_err)?;

    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let (can_read, is_admin, can_view_all_grades, can_read_grades, roster, admin_visibility, is_student, mastery_enabled) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let u = viewer_uid;
            let mod_read = facts
                .modules
                .context_modules
                .get(&cm.id)
                .is_some_and(|m| p.grants(m, u, "read"));
            let Some(c) = facts.courses.get(&CourseId(cm.context_id)) else {
                return (mod_read, false, false, false, false, false, false, false);
            };
            let is_admin = p.grants(c, u, "read_as_admin");
            let vag = grants_any(&p, c, u, &["manage_grades", "view_all_grades"]);
            let rg = p.grants(c, u, "read_grades");
            let admin = is_admin || vag || grants_any(&p, c, u, &["manage_students", "allow_course_admin_actions"]);
            let mastery = super::ops_discussions::course_conditional_release(&p, &facts, Some(cm.context_id));
            (mod_read, is_admin, vag, rg, p.grants(c, u, "read_roster"), admin,
             p.grants(c, u, "participate_as_student"), mastery)
        })
        .await
        .map_err(super::raised::db_err)?;

    if !can_read {
        return null_field(req, "legacyNode");
    }

    let visible_tags = super::ops_modules::visible_module_tags(req, &facts, cm.context_id, &[cm.id], is_admin).await?;
    let page = paginate_connection(
        &visible_tags,
        var_i64(&req.variables, "first"),
        var_str(&req.variables, "cursor"),
        None,
        None,
        DEFAULT_MAX_PAGE_SIZE,
    );

    // Collect content IDs by type
    let mut assignment_ids = vec![];
    let mut page_ids = vec![];
    let mut discussion_ids = vec![];
    let mut file_ids = vec![];
    let mut tool_ids = vec![];
    let mut quiz_ids = vec![];

    for (_, t) in &page.edges {
        match (t.content_type.as_deref(), t.content_id) {
            (Some("ContextModuleSubHeader"), _)
            | (Some("ExternalUrl"), _)
            | (Some("ContextExternalTool"), None | Some(0)) => {}
            (Some("Assignment"), Some(id)) if id != 0 => assignment_ids.push(id),
            (Some("WikiPage"), Some(id)) if id != 0 => page_ids.push(id),
            (Some("DiscussionTopic"), Some(id)) if id != 0 => discussion_ids.push(id),
            (Some("Quizzes::Quiz"), Some(id)) if id != 0 => quiz_ids.push(id),
            (Some("Attachment"), Some(id)) if id != 0 => file_ids.push(id),
            (Some("ContextExternalTool"), Some(id)) => tool_ids.push(id),
            _ => return Err(super::ops_modules::module_content_error(req, t).await),
        }
    }

    let files = canvas_db::graphql_modules_rows::module_item_files(pool, &file_ids)
        .await.map_err(super::raised::db_err)?.into_iter().map(|file| (file.id, file)).collect();
    let file_content = super::ops_modules::module_file_content(req, &files).await?;
    let mut tools = HashMap::new();
    for tool in canvas_db::lti_rows::find_external_tools_by_ids(pool, &tool_ids).await.map_err(super::raised::db_err)? {
        // ExternalToolType#url calls login_or_launch_url without a placement.
        let settings = crate::routes::lti::settings::parse_settings(tool.settings.as_deref())?;
        let mut url = settings.get("url").and_then(Value::as_str).or(tool.url.as_deref());
        let key;
        if tool.lti_version == "1.3" {
            url = settings.get("target_link_uri").and_then(Value::as_str).or(url);
            if let Some(id) = tool.developer_key_id {
                key = canvas_db::lti_rows::find_developer_key(pool, id).await.map_err(super::raised::db_err)?;
                url = key.as_ref().and_then(|k| k.oidc_initiation_url.as_deref()).or(url);
            }
        }
        tools.insert(tool.id, json!({"type": "ExternalTool", "url": url}));
    }
    let assignments_map: HashMap<i64, gdb::ModuleItemAssignmentRow> =
        gdb::module_item_assignments(pool, &assignment_ids)
            .await
            .map_err(super::raised::db_err)?
            .into_iter()
            .map(|r| (r.id, r))
            .collect();
    let pages_map: HashMap<i64, gdb::ModuleItemPageRow> =
        gdb::module_item_pages(pool, &page_ids)
            .await
            .map_err(super::raised::db_err)?
            .into_iter()
            .map(|r| (r.id, r))
            .collect();
    let discussions_map: HashMap<i64, gdb::ModuleItemDiscussionRow> =
        gdb::module_item_discussions(pool, &discussion_ids)
            .await
            .map_err(super::raised::db_err)?
            .into_iter()
            .map(|r| (r.id, r))
            .collect();
    let disc_asgn_ids: Vec<i64> = discussions_map
        .values()
        .filter_map(|d| d.assignment_id)
        .collect();
    let disc_asgns_map: HashMap<i64, gdb::ModuleItemAssignmentRow> = if disc_asgn_ids.is_empty() {
        HashMap::new()
    } else {
        gdb::module_item_assignments(pool, &disc_asgn_ids)
            .await
            .map_err(super::raised::db_err)?
            .into_iter()
            .map(|r| (r.id, r))
            .collect()
    };
    let disc_checkpoints_enabled = if let Some(course) = facts.courses.get(&CourseId(cm.context_id))
        && !disc_asgn_ids.is_empty()
    {
        let account = canvas_flags::Target::account(&env, course.account.0)
            .await.map_err(super::raised::db_err)?;
        env.feature_enabled(&account, "discussion_checkpoints").await.unwrap_or(false)
    } else {
        false
    };
    let quizzes_map: HashMap<i64, gdb::ModuleItemQuizRow> =
        gdb::module_item_quizzes(pool, &quiz_ids)
            .await
            .map_err(super::raised::db_err)?
            .into_iter()
            .map(|r| (r.id, r))
            .collect();

    let checkpoints = if disc_checkpoints_enabled {
        let ids: Vec<i64> = disc_asgns_map.values().filter(|a| a.has_sub_assignments).map(|a| a.id).collect();
        super::ops_modules::module_checkpoints(req, &mut facts, &ids).await?
    } else {
        Vec::new()
    };
    let mastery = if mastery_enabled && req.authenticated
        && gdb::course_has_conditional_release_rules(pool, cm.context_id).await.map_err(super::raised::db_err)?
    {
        let items: Vec<_> = page.edges.iter().map(|(_, t)| {
            let assignment = match (t.content_type.as_deref(), t.content_id) {
                (Some("Assignment"), id) => id,
                (Some("DiscussionTopic"), Some(id)) => discussions_map.get(&id).and_then(|d| d.assignment_id),
                (Some("Quizzes::Quiz"), Some(id)) => quizzes_map.get(&id).and_then(|q| q.assignment_id),
                (Some("WikiPage"), Some(id)) => pages_map.get(&id).and_then(|p| p.assignment_id),
                _ => None,
            };
            (t.id, assignment)
        }).collect();
        crate::routes::modules::sequence_mastery_paths(
            &req.call.ctx, &req.call.origin, cm.context_id, req.user_id, is_student, &items,
        ).await?
    } else {
        HashMap::new()
    };
    let mut graded_assignment_ids = assignment_ids;
    graded_assignment_ids.extend(disc_asgn_ids);
    graded_assignment_ids.extend(quizzes_map.values().filter_map(|q| q.assignment_id));

    // SubmissionSearch uses all visible users for graders and participating
    // observers. Only progression and statistics use the selected student.
    let mut subs_by_assignment: HashMap<i64, Vec<gdb::StudentModuleSubmissionRow>> = HashMap::new();
    if let Some(uid) = req.viewer_id() && !graded_assignment_ids.is_empty() {
        let users = if can_view_all_grades
            || canvas_db::graphql_grading::is_participating_observer(pool, cm.context_id, uid)
                .await.map_err(super::raised::db_err)?
        {
            let visibility = super::helpers::EnrollmentVisibility::load(pool, cm.context_id, uid, roster, admin_visibility).await?;
            gdb::course_current_user_enrollments(pool, cm.context_id).await.map_err(super::raised::db_err)?
                .into_iter()
                .filter(|e| e.workflow_state != "inactive" && visibility.user_scope_admits(
                    e.course_section_id, &e.enrollment_type, &e.workflow_state, e.id,
                ))
                .map(|e| e.id)
                .collect()
        } else if can_read_grades {
            vec![uid]
        } else {
            vec![]
        };
        for row in gdb::student_submissions_for_assignments(pool, &users, &graded_assignment_ids)
            .await.map_err(super::raised::db_err)?
        {
            subs_by_assignment.entry(row.assignment_id).or_default().push(row);
        }
    }

    let origin = &req.call.origin;

    let edges: Vec<Value> = page
        .edges
        .into_iter()
        .map(|(idx, t)| {
            let content = match (t.content_type.as_deref(), t.content_id) {
                (Some("Attachment"), Some(id)) => file_content.get(&id).cloned().map(Value::Object).unwrap_or(Value::Null),
                (Some("ContextExternalTool"), Some(id)) if id != 0 => tools.get(&id).cloned().unwrap_or(Value::Null),
                _ => build_student_module_item_content(
                    t,
                    &assignments_map,
                    &pages_map,
                    &discussions_map,
                    &quizzes_map,
                    &subs_by_assignment,
                    disc_checkpoints_enabled,
                    &checkpoints,
                    req.viewer_id().is_some(),
                    now,
                ),
            };
            let mut node = Map::new();
            node.insert("_id".into(), Value::String(t.id.to_string()));
            node.insert(
                "id".into(),
                Value::String(encode_relay_id("ModuleItem", t.id)),
            );
            node.insert(
                "url".into(),
                Value::String(format!(
                    "{}/courses/{}/modules/items/{}",
                    origin, cm.context_id, t.id
                )),
            );
            node.insert(
                "title".into(),
                t.title.clone().map(Value::String).unwrap_or(Value::Null),
            );
            node.insert("published".into(), Value::Bool(t.workflow_state == "active"));
            node.insert(
                "newTab".into(),
                t.new_tab.map(Value::Bool).unwrap_or(Value::Null),
            );
            node.insert(
                "indent".into(),
                t.indent.map(|v| json!(v)).unwrap_or(Value::Null),
            );
            node.insert(
                "position".into(),
                t.position.map(|v| json!(v)).unwrap_or(Value::Null),
            );
            let path = match mastery.get(&t.id) {
                Some(data @ Value::Object(_)) => json!({
                    "locked": data["locked"],
                    "chooseUrl": data["choose_url"],
                    "awaitingChoice": data["awaiting_choice"],
                    "stillProcessing": data["still_processing"],
                    "assignmentSetCount": data["assignment_sets"].as_array().map(Vec::len),
                }),
                _ => Value::Null,
            };
            node.insert("masteryPaths".into(), path);
            node.insert("content".into(), content);

            let mut em = Map::new();
            em.insert("cursor".into(), Value::String(encode_cursor(idx)));
            em.insert("node".into(), Value::Object(node));
            Value::Object(em)
        })
        .collect();

    let mut pi = Map::new();
    pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    pi.insert(
        "endCursor".into(),
        page.end_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    let mut conn = Map::new();
    conn.insert("edges".into(), Value::Array(edges));
    conn.insert("pageInfo".into(), Value::Object(pi));

    let mut mod_obj = Map::new();
    mod_obj.insert("moduleItemsConnection".into(), Value::Object(conn));
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(mod_obj));
    Ok(req.call.json(data_response(data)))
}

fn sub_is_missing(s: &gdb::StudentModuleSubmissionRow, now: NaiveDateTime) -> bool {
    if s.excused.unwrap_or(false) {
        return false;
    }
    if s.custom_grade_status_id.is_some() {
        return false;
    }
    if s.grader_id.is_some() && s.late_policy_status.is_none() {
        return false;
    }
    if let Some(ref lps) = s.late_policy_status {
        if !lps.is_empty() {
            return lps == "missing";
        }
    }
    if s.submitted_at.is_some() {
        return false;
    }
    let Some(due) = s.cached_due_date else {
        return false;
    };
    if due >= now {
        return false;
    }
    if s.assignment_quiz_lti {
        return true;
    }
    let st = s.assignment_submission_types.as_deref().unwrap_or("");
    let types: Vec<&str> = st.split(',').map(str::trim).filter(|x| !x.is_empty()).collect();
    !types.is_empty() && !types.iter().all(|x| matches!(*x, "none" | "not_graded" | "on_paper"))
}

fn build_subs_conn(
    subs: Option<&Vec<gdb::StudentModuleSubmissionRow>>,
    has_viewer: bool,
    now: NaiveDateTime,
) -> Value {
    if !has_viewer {
        return Value::Null;
    }
    let nodes: Vec<Value> = subs
        .map(|list| {
            list.iter().take(DEFAULT_MAX_PAGE_SIZE)
                .map(|s| {
                    let mut m = Map::new();
                    m.insert("_id".into(), Value::String(s.id.to_string()));
                    m.insert(
                        "cachedDueDate".into(),
                        s.cached_due_date
                            .map(|d| Value::String(iso8601(d)))
                            .unwrap_or(Value::Null),
                    );
                    m.insert("missing".into(), Value::Bool(sub_is_missing(s, now)));
                    Value::Object(m)
                })
                .collect()
        })
        .unwrap_or_default();
    let mut sc = Map::new();
    sc.insert("nodes".into(), Value::Array(nodes));
    Value::Object(sc)
}

fn build_student_module_item_content(
    t: &canvas_db::modules_rows::ContentTagRow,
    assignments: &HashMap<i64, gdb::ModuleItemAssignmentRow>,
    pages: &HashMap<i64, gdb::ModuleItemPageRow>,
    discussions: &HashMap<i64, gdb::ModuleItemDiscussionRow>,
    quizzes: &HashMap<i64, gdb::ModuleItemQuizRow>,
    subs_by_assignment: &HashMap<i64, Vec<gdb::StudentModuleSubmissionRow>>,
    disc_checkpoints_enabled: bool,
    checkpoints: &[super::ops_modules::ModuleCheckpoint],
    has_viewer: bool,
    now: NaiveDateTime,
) -> Value {
    match (t.content_type.as_deref(), t.content_id) {
        (Some("ContextModuleSubHeader"), _) => {
            let mut m = Map::new();
            m.insert(
                "title".into(),
                t.title.clone().map(Value::String).unwrap_or(Value::Null),
            );
            m.insert("type".into(), Value::String("SubHeader".into()));
            Value::Object(m)
        }
        (Some("ExternalUrl"), _) => {
            let mut m = Map::new();
            m.insert(
                "title".into(),
                t.title.clone().map(Value::String).unwrap_or(Value::Null),
            );
            m.insert("type".into(), Value::String("ExternalUrl".into()));
            m.insert(
                "url".into(),
                t.url.clone().map(Value::String).unwrap_or(Value::Null),
            );
            m.insert(
                "newTab".into(),
                t.new_tab.map(Value::Bool).unwrap_or(Value::Null),
            );
            Value::Object(m)
        }
        (Some("ContextExternalTool"), None | Some(0)) => {
            let mut m = Map::new();
            m.insert(
                "title".into(),
                t.title.clone().map(Value::String).unwrap_or(Value::Null),
            );
            m.insert("type".into(), Value::String("ModuleExternalTool".into()));
            m.insert(
                "url".into(),
                t.url.clone().map(Value::String).unwrap_or(Value::Null),
            );
            Value::Object(m)
        }
        (Some("WikiPage"), Some(id)) => {
            let Some(pg) = pages.get(&id) else { return Value::Null };
            let mut m = Map::new();
            m.insert("_id".into(), Value::String(pg.id.to_string()));
            m.insert("id".into(), Value::String(encode_relay_id("Page", pg.id)));
            m.insert(
                "title".into(),
                pg.title.clone().map(Value::String).unwrap_or(Value::Null),
            );
            m.insert("type".into(), Value::String("Page".into()));
            Value::Object(m)
        }
        (Some("Assignment"), Some(id)) => {
            let Some(a) = assignments.get(&id) else { return Value::Null };
            let is_nq = a.quiz_lti
                && a.submission_types
                    .as_deref()
                    .is_some_and(|s| s.split(',').any(|x| x.trim() == "external_tool"));
            let mut m = Map::new();
            m.insert("_id".into(), Value::String(a.id.to_string()));
            m.insert(
                "id".into(),
                Value::String(encode_relay_id("Assignment", a.id)),
            );
            m.insert(
                "title".into(),
                a.title.clone().map(Value::String).unwrap_or(Value::Null),
            );
            m.insert("type".into(), Value::String("Assignment".into()));
            m.insert(
                "pointsPossible".into(),
                a.points_possible.map(|v| json!(v)).unwrap_or(Value::Null),
            );
            m.insert("isNewQuiz".into(), Value::Bool(is_nq));
            m.insert(
                "submissionsConnection".into(),
                build_subs_conn(subs_by_assignment.get(&a.id), has_viewer, now),
            );
            Value::Object(m)
        }
        (Some("DiscussionTopic"), Some(id)) => {
            let Some(d) = discussions.get(&id) else { return Value::Null };
            let mut m = Map::new();
            m.insert("_id".into(), Value::String(d.id.to_string()));
            m.insert(
                "id".into(),
                Value::String(encode_relay_id("Discussion", d.id)),
            );
            m.insert(
                "title".into(),
                d.title.clone().map(Value::String).unwrap_or(Value::Null),
            );
            m.insert("type".into(), Value::String("Discussion".into()));
            m.insert(
                "lockAt".into(),
                d.lock_at
                    .map(|dt| Value::String(iso8601(dt)))
                    .unwrap_or(Value::Null),
            );
            m.insert(
                "todoDate".into(),
                d.todo_date
                    .map(|dt| Value::String(iso8601(dt)))
                    .unwrap_or(Value::Null),
            );
            m.insert(
                "discussionType".into(),
                d.discussion_type
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            m.insert("graded".into(), Value::Bool(d.assignment_id.is_some()));
            m.insert(
                "replyToEntryRequiredCount".into(),
                json!(d.reply_to_entry_required_count.unwrap_or(0)),
            );
            m.insert(
                "submissionsConnection".into(),
                match d.assignment_id {
                    Some(aid) => build_subs_conn(subs_by_assignment.get(&aid), has_viewer, now),
                    None => Value::Null,
                },
            );
            m.insert(
                "checkpoints".into(),
                if let Some(id) = d.assignment_id.filter(|_| disc_checkpoints_enabled) {
                    Value::Array(checkpoints.iter().filter(|cp| cp.row.parent_assignment_id == id)
                        .map(super::ops_modules::checkpoint_fields).collect())
                } else {
                    Value::Null
                },
            );
            Value::Object(m)
        }
        (Some("Quizzes::Quiz"), Some(id)) => {
            let Some(q) = quizzes.get(&id) else { return Value::Null };
            let mut m = Map::new();
            m.insert("_id".into(), Value::String(q.id.to_string()));
            m.insert("id".into(), Value::String(encode_relay_id("Quiz", q.id)));
            m.insert(
                "title".into(),
                q.title.clone().map(Value::String).unwrap_or(Value::Null),
            );
            m.insert("type".into(), Value::String("Quiz".into()));
            m.insert(
                "pointsPossible".into(),
                q.points_possible.map(|v| json!(v)).unwrap_or(Value::Null),
            );
            m.insert(
                "submissionsConnection".into(),
                match q.assignment_id {
                    Some(aid) => build_subs_conn(subs_by_assignment.get(&aid), has_viewer, now),
                    None => Value::Null,
                },
            );
            Value::Object(m)
        }
        _ => Value::Null,
    }
}

// ============================================================================
// 23. GradebookEnrollmentsQuery
// ============================================================================

pub(super) async fn gradebook_enrollments(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return super::variables::required_variable(req, "courseId");
    };
    let course_id = match super::helpers::root_id_arg(req, &raw_id, "Course", "course").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(course) = gdb::find_course(pool, course_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return null_field(req, "course");
    };
    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let (can_read, can_read_roster, (has_read_roster, has_admin)) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let Some(c) = facts.courses.get(&CourseId(course.id)) else {
                return (false, false, (false, false));
            };
            let u = Some(UserId(req.user_id));
            let r = p.grants(c, u, "read");
            let rr = grants_any(
                &p,
                c,
                u,
                &["read_roster", "view_all_grades", "manage_grades"],
            );
            let admin = grants_any(
                &p,
                c,
                u,
                &["read_as_admin", "view_all_grades", "manage_grades", "manage_students", "allow_course_admin_actions"],
            );
            (r, rr, (p.grants(c, u, "read_roster"), admin))
        })
        .await
        .map_err(super::raised::db_err)?;
    if !can_read {
        return null_field(req, "course");
    }
    if !can_read_roster {
        let mut c_obj = Map::new();
        c_obj.insert("enrollmentsConnection".into(), Value::Null);
        let mut data = Map::new();
        data.insert("course".into(), Value::Object(c_obj));
        return Ok(req.call.json(data_response(data)));
    }
    // `course.apply_enrollment_visibility(course.all_enrollments, current_user)`
    let vis = super::helpers::EnrollmentVisibility::load(pool, course.id, req.user_id, has_read_roster, has_admin).await?;
    let mut rows = gdb::gradebook_enrollments(pool, course.id, vis.sees_student_view())
        .await
        .map_err(super::raised::db_err)?;
    // only student types: `limit_privileges_to_course_section` never admits one
    rows.retain(|r| vis.admits(r.course_section_id.unwrap_or_default(), "StudentEnrollment", true, r.user_id));
    let cursor = var_str(&req.variables, "cursor");
    let page = paginate_connection(&rows, Some(100), cursor, None, None, DEFAULT_MAX_PAGE_SIZE);

    let nodes: Vec<Value> = page
        .edges
        .into_iter()
        .map(|(_, r)| {
            let mut u = Map::new();
            u.insert("id".into(), Value::String(r.user_id.to_string()));
            u.insert(
                "name".into(),
                r.user_name.clone().map(Value::String).unwrap_or(Value::Null),
            );
            u.insert(
                "sortableName".into(),
                r.sortable_name
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            let mut m = Map::new();
            m.insert("user".into(), Value::Object(u));
            m.insert(
                "courseSectionId".into(),
                r.course_section_id
                    .map(|s| Value::String(s.to_string()))
                    .unwrap_or(Value::Null),
            );
            m.insert("state".into(), Value::String(r.workflow_state.clone()));
            Value::Object(m)
        })
        .collect();

    let mut pi = Map::new();
    pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    pi.insert(
        "endCursor".into(),
        page.end_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    conn.insert("pageInfo".into(), Value::Object(pi));

    let mut c_obj = Map::new();
    c_obj.insert("enrollmentsConnection".into(), Value::Object(conn));
    let mut data = Map::new();
    data.insert("course".into(), Value::Object(c_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 24. GetDiscussionTopicEntryCount
// ============================================================================

async fn get_discussion_entry_count(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "discussionTopicId") else {
        return super::variables::required_variable(req, "discussionTopicId");
    };
    let topic_id = super::helpers::node_row_id(req, &raw_id, "Discussion", super::helpers::missing_discussion).await?;
    let pool = req.call.ctx.app.db.default_pool();
    let Some((id, ctx_type, ctx_id, ws)) = gdb::find_discussion_topic_for_node(pool, topic_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return Err(super::helpers::missing_discussion());
    };
    if ws == "deleted" {
        return null_field(req, "legacyNode");
    }

    let scope = match ctx_type.as_str() {
        "Course" => GroupScope {
            users: vec![UserId(req.user_id)],
            courses: vec![CourseId(ctx_id)],
            ..Default::default()
        },
        "Group" => GroupScope {
            users: vec![UserId(req.user_id)],
            groups: vec![ctx_id],
            ..Default::default()
        },
        _ => return null_field(req, "legacyNode"),
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let cw_scope = CourseworkScope {
        discussion_topics: vec![id],
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let can_read = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            facts
                .coursework
                .discussion_topics
                .get(&id)
                .is_some_and(|dt| p.grants(dt, Some(UserId(req.user_id)), "read"))
        })
        .await
        .map_err(super::raised::db_err)?;
    if !can_read {
        return null_field(req, "legacyNode");
    }

    let replies = gdb::discussion_topic_replies_count(pool, id)
        .await
        .map_err(super::raised::db_err)?;

    let mut counts = Map::new();
    counts.insert("repliesCount".into(), json!(replies));
    if with_typename {
        counts.insert(
            "__typename".into(),
            Value::String("DiscussionEntryCounts".into()),
        );
    }
    let mut node = Map::new();
    node.insert("_id".into(), Value::String(id.to_string()));
    node.insert("entryCounts".into(), Value::Object(counts));
    if with_typename {
        node.insert("__typename".into(), Value::String("Discussion".into()));
    }
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 25. GetCourseUserQuery
// ============================================================================

async fn get_course_user(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return super::variables::required_variable(req, "courseId");
    };
    let Some(course_id) = parse_legacy_id(&raw_id) else {
        return null_field(req, "legacyNode");
    };
    course_users(req, course_id, CourseRoot::LegacyNode { with_typename }).await
}

/// `CourseUsersEnrollmentsQuery`.
async fn course_users_enrollments(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return super::variables::required_variable(req, "courseId");
    };
    let course_id = match super::helpers::root_id_arg(req, &raw_id, "Course", "course").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };
    course_users(req, course_id, CourseRoot::Course).await
}

/// The course root a users document reads through.
#[derive(Clone, Copy)]
enum CourseRoot {
    /// `legacyNode(_id:, type: Course)` selecting `_id id name usersConnection`.
    LegacyNode { with_typename: bool },
    /// `course(id:)` selecting `usersConnection`, each user's `enrollments`.
    Course,
}

async fn course_users(req: &GqlRequest, course_id: i64, root: CourseRoot) -> Outcome {
    let (key, with_typename) = match root {
        CourseRoot::LegacyNode { with_typename } => ("legacyNode", with_typename),
        CourseRoot::Course => ("course", false),
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(course) = gdb::find_course(pool, course_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return null_field(req, key);
    };
    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let (can_read, can_read_roster, has_read_roster, has_admin) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let Some(c) = facts.courses.get(&CourseId(course.id)) else {
                return (false, false, false, false);
            };
            let u = Some(UserId(req.user_id));
            (
                p.grants(c, u, "read"),
                grants_any(
                    &p,
                    c,
                    u,
                    &["read_roster", "view_all_grades", "manage_grades"],
                ),
                p.grants(c, u, "read_roster"),
                grants_any(
                    &p,
                    c,
                    u,
                    &["read_as_admin", "view_all_grades", "manage_grades", "manage_students", "allow_course_admin_actions"],
                ),
            )
        })
        .await
        .map_err(super::raised::db_err)?;
    if !can_read {
        return null_field(req, key);
    }

    let users_conn = if can_read_roster {
        // `UserSearch.scope_for(course, current_user, include_inactive_enrollments: true)`
        let vis = super::helpers::EnrollmentVisibility::load(pool, course.id, req.user_id, has_read_roster, has_admin).await?;
        let mut rows: Vec<gdb::SimpleUserRow> = Vec::new();
        for e in gdb::course_current_user_enrollments(pool, course.id)
            .await
            .map_err(super::raised::db_err)?
        {
            if vis.user_scope_admits(e.course_section_id, &e.enrollment_type, &e.workflow_state, e.id)
                && rows.last().is_none_or(|r| r.id != e.id)
            {
                rows.push(gdb::SimpleUserRow { id: e.id, name: e.name });
            }
        }
        let page = paginate_connection(&rows, None, None, None, None, DEFAULT_MAX_PAGE_SIZE);
        let mut enrollments = match root {
            CourseRoot::Course if req.selects_field("enrollments") => {
                let ids: Vec<i64> = page.edges.iter().map(|(_, u)| u.id).collect();
                visible_enrollments(req, &ids).await?
            }
            _ => HashMap::new(),
        };
        let nodes: Vec<Value> = page
            .edges
            .into_iter()
            .map(|(_, u)| {
                let mut m = Map::new();
                m.insert("_id".into(), Value::String(u.id.to_string()));
                m.insert("id".into(), Value::String(encode_relay_id("User", u.id)));
                m.insert(
                    "name".into(),
                    u.name.clone().map(Value::String).unwrap_or(Value::Null),
                );
                if with_typename {
                    m.insert("__typename".into(), Value::String("User".into()));
                }
                if matches!(root, CourseRoot::Course) {
                    let ids = enrollments.remove(&u.id).unwrap_or_default();
                    m.insert("enrollments".into(), ids.into_iter().map(|id| json!({"_id": id.to_string()})).collect());
                }
                Value::Object(m)
            })
            .collect();
        let mut uc = Map::new();
        uc.insert("nodes".into(), Value::Array(nodes));
        if with_typename {
            uc.insert("__typename".into(), Value::String("UserConnection".into()));
        }
        Value::Object(uc)
    } else {
        Value::Null
    };

    let mut node = Map::new();
    if matches!(root, CourseRoot::LegacyNode { .. }) {
        node.insert("_id".into(), Value::String(course.id.to_string()));
        node.insert("id".into(), Value::String(encode_relay_id("Course", course.id)));
        node.insert(
            "name".into(),
            course.name.map(Value::String).unwrap_or(Value::Null),
        );
    }
    node.insert("usersConnection".into(), users_conn);
    if with_typename {
        node.insert("__typename".into(), Value::String("Course".into()));
    }

    let mut data = Map::new();
    data.insert(key.into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}

/// `UserType#enrollments` with no arguments, per user: every enrollment
/// the loader finds that is the viewer's own or that the viewer can read.
async fn visible_enrollments(req: &GqlRequest, user_ids: &[i64]) -> Result<HashMap<i64, Vec<i64>>, crate::api::Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let rows = canvas_db::graphql_people::user_enrollments_any_course(pool, user_ids)
        .await
        .map_err(super::raised::db_err)?;
    let viewer = req.viewer_id().map(UserId);
    let mut courses: Vec<CourseId> = rows.iter().map(|r| CourseId(r.2)).collect();
    courses.sort_by_key(|c| c.0);
    courses.dedup();
    let mut users: Vec<UserId> = user_ids.iter().copied().map(UserId).collect();
    users.extend(viewer);
    let scope = GroupScope {
        users,
        courses,
        enrollments: rows.iter().map(|r| r.1).collect(),
        ..Default::default()
    };
    let facts = load_groups(pool, &scope).await.map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let readable: Vec<bool> = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            rows.iter()
                .map(|(user, id, _)| {
                    viewer == Some(UserId(*user))
                        || facts.group_facts.enrollments.get(id).is_some_and(|e| p.grants(e, viewer, "read"))
                })
                .collect()
        })
        .await
        .map_err(super::raised::db_err)?;
    let mut out: HashMap<i64, Vec<i64>> = HashMap::new();
    for ((user, id, _), ok) in rows.iter().zip(readable) {
        if ok {
            out.entry(*user).or_default().push(*id);
        }
    }
    Ok(out)
}
