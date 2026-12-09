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

use crate::api::Fallback;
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

const DOC_GET_STUDENT_ENTRIES_DISCUSSION: &str = r#"
  query GetStudentEntriesDiscussionQuery(
    $discussionID: ID!
    $perPage: Int!
    $discussionPageAmount: Int!
    $userSearchId: String
    $cursor: String
  ) {
    legacyNode(_id: $discussionID, type: Discussion) {
      ... on Discussion {
        discussionEntriesConnection(userSearchId: $userSearchId, first: $perPage, after: $cursor) {
          nodes {
            _id
            rootEntryId
            rootEntryPageNumber(perPage: $discussionPageAmount)
          }
          pageInfo {
            endCursor
            hasNextPage
            hasPreviousPage
            startCursor
          }
        }
      }
    }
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

struct Batch2Hashes {
    get_course_plain: String,
    get_course_apollo: String,
    get_student_entries: String,
    get_module_items_student: String,
    gradebook_enrollments: String,
    get_discussion_entry_count_plain: String,
    get_discussion_entry_count_apollo: String,
    get_course_user_plain: String,
    get_course_user_apollo: String,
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
        get_student_entries: doc_hash(DOC_GET_STUDENT_ENTRIES_DISCUSSION),
        get_module_items_student: doc_hash(DOC_GET_MODULE_ITEMS_STUDENT),
        gradebook_enrollments: doc_hash(DOC_GRADEBOOK_ENROLLMENTS),
        get_discussion_entry_count_plain: doc_hash(DOC_GET_DISCUSSION_ENTRY_COUNT_PLAIN),
        get_discussion_entry_count_apollo: doc_hash(DOC_GET_DISCUSSION_ENTRY_COUNT_APOLLO),
        get_course_user_plain: doc_hash(DOC_GET_COURSE_USER_PLAIN),
        get_course_user_apollo: doc_hash(DOC_GET_COURSE_USER_APOLLO),
    })
}

pub async fn dispatch(req: &GqlRequest) -> Option<Outcome> {
    let h = hashes();
    let op = req.op_name.as_str();
    if req.doc_hash == h.get_course_plain && (op.is_empty() || op == "GetCourseQuery") {
        return Some(get_course_query(req, false).await);
    }
    if req.doc_hash == h.get_course_apollo && (op.is_empty() || op == "GetCourseQuery") {
        return Some(get_course_query(req, true).await);
    }
    if req.doc_hash == h.get_student_entries
        && (op.is_empty() || op == "GetStudentEntriesDiscussionQuery")
    {
        return Some(get_student_entries_discussion(req).await);
    }
    if req.doc_hash == h.get_module_items_student
        && (op.is_empty() || op == "GetModuleItemsStudentQuery")
    {
        return Some(get_module_items_student(req).await);
    }
    if req.doc_hash == h.gradebook_enrollments
        && (op.is_empty() || op == "GradebookEnrollmentsQuery")
    {
        return Some(gradebook_enrollments(req).await);
    }
    if req.doc_hash == h.get_discussion_entry_count_plain
        && (op.is_empty() || op == "GetDiscussionTopicEntryCount")
    {
        return Some(get_discussion_entry_count(req, false).await);
    }
    if req.doc_hash == h.get_discussion_entry_count_apollo
        && (op.is_empty() || op == "GetDiscussionTopicEntryCount")
    {
        return Some(get_discussion_entry_count(req, true).await);
    }
    if req.doc_hash == h.get_course_user_plain && (op.is_empty() || op == "GetCourseUserQuery") {
        return Some(get_course_user(req, false).await);
    }
    if req.doc_hash == h.get_course_user_apollo && (op.is_empty() || op == "GetCourseUserQuery") {
        return Some(get_course_user(req, true).await);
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
// 21. GetStudentEntriesDiscussionQuery
// ============================================================================

async fn get_student_entries_discussion(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "discussionID") else {
        return super::variables::required_variable(req, "discussionID");
    };
    let Some(per_page) = var_i64(&req.variables, "perPage") else {
        return super::variables::required_variable(req, "perPage");
    };
    let Some(page_amount) = var_i64(&req.variables, "discussionPageAmount") else {
        return super::variables::required_variable(req, "discussionPageAmount");
    };
    let user_search_id = match var_str(&req.variables, "userSearchId") {
        Some(s) if !s.is_empty() => match s.parse::<i64>() {
            Ok(id) => Some(id),
            Err(_) => return Err(Fallback("graphql: non-integer userSearchId")),
        },
        _ => None,
    };
    let cursor = var_str(&req.variables, "cursor");

    let topic_id = super::helpers::node_row_id(&raw_id, super::helpers::missing_discussion)?;
    let pool = req.call.ctx.app.db.default_pool();
    let Some(topic) = gdb::find_discussion_topic_for_entries(pool, topic_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return Err(super::helpers::missing_discussion());
    };
    if topic.context_type != "Course" || topic.workflow_state == "deleted" {
        return Err(Fallback("graphql: non-course or deleted discussion"));
    }

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(topic.context_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let cw_scope = CourseworkScope {
        discussion_topics: vec![topic.id],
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
                .get(&topic.id)
                .is_some_and(|dt| p.grants(dt, Some(UserId(req.user_id)), "read"))
        })
        .await
        .map_err(super::raised::db_err)?;
    if !can_read {
        return null_field(req, "legacyNode");
    }

    // Fall back for topics with initial-post gating, date/explicit locks, or section scoping
    if topic.require_initial_post
        || topic.locked
        || topic.lock_at.is_some()
        || topic.delayed_post_at.is_some()
        || topic.is_section_specific
        || topic.could_be_locked
    {
        return Err(Fallback("graphql: gated/locked discussion entries"));
    }

    // Compute sort_order_for_user
    let topic_sort = topic.sort_order.as_deref().unwrap_or("desc");
    let sort_asc = if topic.sort_order_locked {
        topic_sort == "asc"
    } else {
        let participant_sort = gdb::find_discussion_participant_sort(pool, topic.id, req.user_id)
            .await
            .map_err(super::raised::db_err)?;
        match participant_sort.as_deref() {
            Some("asc") => true,
            Some("desc") => false,
            Some("inherit") => topic_sort == "asc",
            _ => false, // DiscussionTopic::SortOrder::DEFAULT == "desc"
        }
    };

    let all_entries = gdb::discussion_entries_for_topic(pool, topic.id, sort_asc)
        .await
        .map_err(super::raised::db_err)?;

    // Root entries in the exact same order (for rootEntryPageNumber)
    let root_positions: HashMap<i64, usize> = all_entries
        .iter()
        .filter(|e| e.parent_id.is_none())
        .enumerate()
        .map(|(i, e)| (e.id, i))
        .collect();

    let filtered: Vec<&gdb::DiscussionEntryPosRow> = match user_search_id {
        Some(uid) => all_entries
            .iter()
            .filter(|e| e.user_id == Some(uid))
            .collect(),
        None => all_entries.iter().collect(),
    };

    let page = paginate_connection(
        &filtered,
        Some(per_page),
        cursor,
        None,
        None,
        DEFAULT_MAX_PAGE_SIZE,
    );
    // `(root_entry_index / per_page).floor`: Ruby's Integer#/ floors
    if page_amount == 0 && !page.edges.is_empty() {
        return Err(super::helpers::ruby_zero_division());
    }
    let nodes: Vec<Value> = page
        .edges
        .into_iter()
        .map(|(_, entry)| {
            let root_id = entry.root_entry_id.unwrap_or(entry.id);
            let idx = root_positions.get(&root_id).copied().unwrap_or(0) as i64;
            let page_num = idx.div_euclid(page_amount) - i64::from(page_amount < 0 && idx % page_amount != 0);
            let mut m = Map::new();
            m.insert("_id".into(), Value::String(entry.id.to_string()));
            m.insert(
                "rootEntryId".into(),
                entry
                    .root_entry_id
                    .map(|r| Value::String(r.to_string()))
                    .unwrap_or(Value::Null),
            );
            m.insert("rootEntryPageNumber".into(), json!(page_num));
            Value::Object(m)
        })
        .collect();

    // Field order in query: endCursor, hasNextPage, hasPreviousPage, startCursor
    let mut pi = Map::new();
    pi.insert(
        "endCursor".into(),
        page.end_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    pi.insert("hasPreviousPage".into(), Value::Bool(page.has_previous_page));
    pi.insert(
        "startCursor".into(),
        page.start_cursor.map(Value::String).unwrap_or(Value::Null),
    );

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    conn.insert("pageInfo".into(), Value::Object(pi));

    let mut disc = Map::new();
    disc.insert("discussionEntriesConnection".into(), Value::Object(conn));
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(disc));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 22. GetModuleItemsStudentQuery
// ============================================================================

async fn get_module_items_student(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "moduleId") else {
        return super::variables::required_variable(req, "moduleId");
    };
    let mod_id = super::helpers::node_row_id(&raw_id, super::helpers::missing_module)?;
    let pool = req.call.ctx.app.db.default_pool();
    let Some(cm) = gdb::find_module(pool, mod_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return Err(super::helpers::missing_module());
    };
    if cm.context_type != "Course" || cm.workflow_state == "deleted" {
        return Err(Fallback("graphql: non-course or deleted module"));
    }

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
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
    let (can_read, can_manage_content, can_view_all_grades, can_read_grades) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let u = Some(UserId(req.user_id));
            let mod_read = facts
                .modules
                .context_modules
                .get(&cm.id)
                .is_some_and(|m| p.grants(m, u, "read"));
            let Some(c) = facts.courses.get(&CourseId(cm.context_id)) else {
                return (mod_read, false, false, false);
            };
            let mc = grants_any(
                &p,
                c,
                u,
                &[
                    "manage_course_content_edit",
                    "manage_course_content_add",
                    "manage_course_content_delete",
                ],
            );
            let vag = grants_any(&p, c, u, &["manage_grades", "view_all_grades"]);
            let rg = p.grants(c, u, "read_grades");
            (mod_read, mc, vag, rg)
        })
        .await
        .map_err(super::raised::db_err)?;

    if !can_read {
        return null_field(req, "legacyNode");
    }

    if gdb::course_has_conditional_release_rules(pool, cm.context_id)
        .await
        .map_err(super::raised::db_err)?
    {
        return Err(Fallback("graphql: module items with mastery paths"));
    }
    if gdb::has_observer_enrollments(pool, cm.context_id, req.user_id)
        .await
        .map_err(super::raised::db_err)?
    {
        return Err(Fallback("graphql: observer student module items"));
    }

    let raw_tags = gdb::module_content_tags(pool, &[cm.id])
        .await
        .map_err(super::raised::db_err)?;

    // Collect content IDs by type
    let mut assignment_ids = vec![];
    let mut page_ids = vec![];
    let mut discussion_ids = vec![];
    let mut quiz_ids = vec![];

    for t in &raw_tags {
        if !can_manage_content && t.workflow_state != "active" {
            continue;
        }
        match (t.content_type.as_deref(), t.content_id) {
            (Some("ContextModuleSubHeader"), _)
            | (Some("ExternalUrl"), _)
            | (Some("ContextExternalTool"), None | Some(0)) => {}
            (Some("Assignment"), Some(id)) if id > 0 => assignment_ids.push(id),
            (Some("WikiPage"), Some(id)) if id > 0 => page_ids.push(id),
            (Some("DiscussionTopic"), Some(id)) if id > 0 => discussion_ids.push(id),
            (Some("Quizzes::Quiz"), Some(id)) if id > 0 => quiz_ids.push(id),
            (Some("Attachment"), _) | (Some("ContextExternalTool"), Some(_)) => {
                return Err(Fallback("graphql: file or lti student module item"));
            }
            _ => return Err(Fallback("graphql: unsupported student module item type")),
        }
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
    let disc_checkpoints_enabled = if disc_asgn_ids.is_empty() {
        false
    } else if let Some(target) = canvas_flags::Target::load(
        &env,
        canvas_db::feature_flags::ContextRef::Course(cm.context_id),
    )
    .await
    .map_err(super::raised::db_err)?
    {
        env.feature_enabled(&target, "discussion_checkpoints")
            .await
            .unwrap_or(false)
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

    // Filter tags visible to the user (students only see published tags with published, non-override-only content)
    let mut visible_tags = Vec::with_capacity(raw_tags.len());
    let mut graded_assignment_ids: Vec<i64> = vec![];
    for t in &raw_tags {
        if !can_manage_content && t.workflow_state != "active" {
            continue;
        }
        match (t.content_type.as_deref(), t.content_id) {
            (Some("Assignment"), Some(id)) => {
                let Some(a) = assignments_map.get(&id) else {
                    return Err(Fallback("graphql: missing assignment content"));
                };
                if a.only_visible_to_overrides || a.has_sub_assignments {
                    return Err(Fallback("graphql: override-only or checkpoint assignment"));
                }
                if !can_manage_content && a.workflow_state != "published" {
                    continue;
                }
                if can_view_all_grades && a.has_submissions {
                    return Err(Fallback("graphql: teacher student-query with submissions"));
                }
                graded_assignment_ids.push(a.id);
            }
            (Some("WikiPage"), Some(id)) => {
                let Some(pg) = pages_map.get(&id) else {
                    return Err(Fallback("graphql: missing page content"));
                };
                if pg.only_visible_to_overrides {
                    return Err(Fallback("graphql: override-only page"));
                }
                if !can_manage_content && pg.workflow_state != "active" {
                    continue;
                }
            }
            (Some("DiscussionTopic"), Some(id)) => {
                let Some(d) = discussions_map.get(&id) else {
                    return Err(Fallback("graphql: missing discussion content"));
                };
                if d.only_visible_to_overrides {
                    return Err(Fallback("graphql: override-only discussion"));
                }
                if !can_manage_content && d.workflow_state != "active" {
                    continue;
                }
                if let Some(aid) = d.assignment_id {
                    let Some(a) = disc_asgns_map.get(&aid) else {
                        return Err(Fallback("graphql: missing graded discussion assignment"));
                    };
                    if a.only_visible_to_overrides || a.has_sub_assignments {
                        return Err(Fallback("graphql: graded discussion checkpoints or overrides"));
                    }
                    if !can_manage_content && a.workflow_state != "published" {
                        continue;
                    }
                    if can_view_all_grades && a.has_submissions {
                        return Err(Fallback("graphql: teacher student-query discussion submissions"));
                    }
                    graded_assignment_ids.push(aid);
                }
            }
            (Some("Quizzes::Quiz"), Some(id)) => {
                let Some(q) = quizzes_map.get(&id) else {
                    return Err(Fallback("graphql: missing quiz content"));
                };
                if q.only_visible_to_overrides {
                    return Err(Fallback("graphql: override-only quiz"));
                }
                if !can_manage_content && q.workflow_state != "available" {
                    continue;
                }
                if let Some(aid) = q.assignment_id {
                    if can_view_all_grades && q.has_quiz_submissions {
                        return Err(Fallback("graphql: teacher student-query quiz submissions"));
                    }
                    graded_assignment_ids.push(aid);
                }
            }
            _ => {}
        }
        visible_tags.push(t);
    }

    // Load current student's own submissions for graded items (when not teacher)
    let mut subs_by_assignment: HashMap<i64, Vec<gdb::StudentModuleSubmissionRow>> = HashMap::new();
    if !graded_assignment_ids.is_empty() && !can_view_all_grades && can_read_grades {
        let rows = gdb::student_submissions_for_assignments(
            pool,
            req.user_id,
            &graded_assignment_ids,
        )
        .await
        .map_err(super::raised::db_err)?;
        for r in rows {
            subs_by_assignment.entry(r.assignment_id).or_default().push(r);
        }
    }

    let first = var_i64(&req.variables, "first");
    let cursor = var_str(&req.variables, "cursor");
    let page = paginate_connection(
        &visible_tags,
        first,
        cursor,
        None,
        None,
        DEFAULT_MAX_PAGE_SIZE,
    );
    let origin = &req.call.origin;

    let edges: Vec<Value> = page
        .edges
        .into_iter()
        .map(|(idx, t)| {
            let content = build_student_module_item_content(
                t,
                &assignments_map,
                &pages_map,
                &discussions_map,
                &quizzes_map,
                &subs_by_assignment,
                disc_checkpoints_enabled,
                now,
            );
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
            node.insert("masteryPaths".into(), Value::Null);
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
    now: NaiveDateTime,
) -> Value {
    let nodes: Vec<Value> = subs
        .map(|list| {
            list.iter()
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
    t: &gdb::ModuleTagRow,
    assignments: &HashMap<i64, gdb::ModuleItemAssignmentRow>,
    pages: &HashMap<i64, gdb::ModuleItemPageRow>,
    discussions: &HashMap<i64, gdb::ModuleItemDiscussionRow>,
    quizzes: &HashMap<i64, gdb::ModuleItemQuizRow>,
    subs_by_assignment: &HashMap<i64, Vec<gdb::StudentModuleSubmissionRow>>,
    disc_checkpoints_enabled: bool,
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
            let pg = &pages[&id];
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
            let a = &assignments[&id];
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
                build_subs_conn(subs_by_assignment.get(&a.id), now),
            );
            Value::Object(m)
        }
        (Some("DiscussionTopic"), Some(id)) => {
            let d = &discussions[&id];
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
                    Some(aid) => build_subs_conn(subs_by_assignment.get(&aid), now),
                    None => Value::Null,
                },
            );
            m.insert(
                "checkpoints".into(),
                if d.assignment_id.is_some() && disc_checkpoints_enabled {
                    Value::Array(vec![])
                } else {
                    Value::Null
                },
            );
            Value::Object(m)
        }
        (Some("Quizzes::Quiz"), Some(id)) => {
            let q = &quizzes[&id];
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
                    Some(aid) => build_subs_conn(subs_by_assignment.get(&aid), now),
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

async fn gradebook_enrollments(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return super::variables::required_variable(req, "courseId");
    };
    let course_id = match super::helpers::root_id_arg(req, &raw_id, "Course", "course") {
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
    let topic_id = super::helpers::node_row_id(&raw_id, super::helpers::missing_discussion)?;
    let pool = req.call.ctx.app.db.default_pool();
    let Some((id, ctx_type, ctx_id, ws)) = gdb::find_discussion_topic_for_node(pool, topic_id)
        .await
        .map_err(super::raised::db_err)?
    else {
        return Err(super::helpers::missing_discussion());
    };
    if ctx_type != "Course" || ws == "deleted" {
        return Err(Fallback("graphql: non-course or deleted discussion"));
    }

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(ctx_id)],
        ..Default::default()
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
        return null_field(req, "legacyNode");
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
    node.insert("_id".into(), Value::String(course.id.to_string()));
    node.insert("id".into(), Value::String(encode_relay_id("Course", course.id)));
    node.insert(
        "name".into(),
        course.name.map(Value::String).unwrap_or(Value::Null),
    );
    node.insert("usersConnection".into(), users_conn);
    if with_typename {
        node.insert("__typename".into(), Value::String("Course".into()));
    }

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}
