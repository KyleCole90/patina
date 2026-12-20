//! GraphQL operations owned by `modules`, `courses`, `assignments`, `files`,
//! `pages`, `discussions`, and `quizzes` (starting with the highest-volume
//! `context_modules_v2` operations).
//!
//! Each operation verifies BOTH `operationName` AND the SHA-256 of its
//! normalized document before executing. Unrecognized query shapes fall back
//! through to the executor (`exec`), or to Rails when it can't plan them.

use super::variables::required_variable;
use super::raised::db_err;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use canvas_core::yaml::{self, Value as YVal};
use canvas_db::graphql_modules_rows as gmdb;
use canvas_db::graphql_rows as gdb;
use canvas_db::modules_rows as mdb;
use canvas_flags::Target;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::files_facts::{FilesScope, load_files};
use canvas_policy::ids::{CourseId, UserId};
use canvas_policy::modules_facts;
use canvas_policy::Policy;
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::doc::doc_hash;
use super::helpers::{
    DEFAULT_MAX_PAGE_SIZE, DEFAULT_PAGE_SIZE, data_response, encode_cursor, encode_relay_id,
    execution_error_response, iso8601, opt_iso8601, paginate_connection,
    parse_relay_or_legacy_id, var_i64, var_id, var_str,
};
use super::{GqlRequest, Outcome, flag_env};
use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;

// ============================================================================
// Known normalized document hashes (computed once from exact frontend queries)
// ============================================================================

const DOC_GET_COURSE_TEACHER: &str = r#"
  query GetCourseTeacherQuery($courseId: ID!) {
    legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        name
        settings {
          showStudentOnlyModuleId
          showTeacherOnlyModuleId
        }
      }
    }
  }
"#;

const DOC_GET_COURSE_NAME: &str = r#"
  query GetCourseName($courseId: ID!) {
    legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        _id
        name
      }
    }
  }
"#;

const DOC_GET_COURSE_FOLDERS: &str = r#"
  query GetCourseFolders($courseId: ID!) {
    legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        id
        name
        foldersConnection {
          nodes {
            _id
            canUpload
            fullName
            id
            name
          }
        }
      }
    }
  }
"#;

const DOC_GET_ASSIGNMENT_GROUPS: &str = r#"
  query GetAssignmentGroupsQuery($courseId: ID!) {
    course: legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        assignmentGroupsConnection(first: 100) {
          edges {
            cursor
            node {
              _id
              id
              name
              state
            }
          }
        }
      }
    }
  }
"#;

const DOC_GET_PAGES: &str = r#"
  query GetPagesQuery($courseId: ID!, $searchTerm: String, $after: String) {
    course: legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        pagesConnection(first: 25, after: $after, filter: {searchTerm: $searchTerm}) {
          nodes {
            _id
            id
            title
            published
          }
          pageInfo {
            hasNextPage
            hasPreviousPage
            endCursor
            startCursor
          }
        }
      }
    }
  }
"#;

const DOC_GET_DISCUSSIONS: &str = r#"
  query GetDiscussionsQuery($courseId: ID!, $searchTerm: String, $after: String) {
    course: legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        discussionsConnection(first: 25, after: $after, filter: {searchTerm: $searchTerm}) {
          nodes {
            _id
            id
            title
            published
          }
          pageInfo {
            hasNextPage
            hasPreviousPage
            endCursor
            startCursor
          }
        }
      }
    }
  }
"#;

const DOC_GET_FILES: &str = r#"
  query GetFilesQuery($courseId: ID!, $searchTerm: String, $after: String) {
    course: legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        filesConnection(first: 25, after: $after, filter: {searchTerm: $searchTerm}) {
          nodes {
            _id
            id
            displayName
            contentType
            size
            published
            folder {
              _id
              name
              fullName
            }
          }
          pageInfo {
            hasNextPage
            hasPreviousPage
            endCursor
            startCursor
          }
        }
      }
    }
  }
"#;

const DOC_GET_QUIZZES: &str = r#"
  query GetQuizzesQuery($courseId: ID!, $searchTerm: String, $after: String) {
    course: legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        quizzesConnection(first: 25, after: $after, filter: {searchTerm: $searchTerm}) {
          nodes {
            _id
            id
            title
            pointsPossible
            published
            quizType
          }
          pageInfo {
            hasNextPage
            hasPreviousPage
            endCursor
            startCursor
          }
        }
      }
    }
  }
"#;

const DOC_GET_ASSIGNMENTS: &str = r#"
  query GetAssignmentsQuery($courseId: ID!, $searchTerm: String, $after: String) {
    course: legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        assignmentsConnection(first: 25, after: $after, filter: {searchTerm: $searchTerm}) {
          nodes {
            _id
            id
            name
            pointsPossible
            submissionTypes
            dueAt
            published
            assignmentGroup {
              _id
              name
            }
          }
          pageInfo {
            hasNextPage
            hasPreviousPage
            endCursor
            startCursor
          }
        }
      }
    }
  }
"#;

const DOC_GET_MODULES: &str = r#"
  query GetModulesQuery($courseId: ID!, $cursor: String) {
    legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        modulesConnection(first: 100, after: $cursor) {
          edges {
            cursor
            node {
              id
              _id
              name
              moduleItemsTotalCount
              position
              published
              unlockAt
              requirementCount
              requireSequentialProgress
              hasActiveOverrides
              prerequisites {
                id
                name
                type
              }
              completionRequirements {
                id
                type
                minScore
                minPercentage
              }
              progression {
                id
                _id
                collapsed
              }
              moduleItemsTotalCount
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

const DOC_GET_MODULE_ITEM_TITLES: &str = r#"
  query GetModuleItemTitlesQuery($moduleId: ID!) {
    legacyNode(_id: $moduleId, type: Module) {
      ... on Module {
        moduleItemsConnection(first: 1000) {
          edges {
            node {
              _id
              id
              title
              content {
                type: __typename
                ... on Assignment {
                  isNewQuiz
                }
              }
            }
          }
        }
      }
    }
  }
"#;

const DOC_REORDER_MODULE_ITEMS: &str = r#"
  mutation ReorderModuleItems($input: ReorderModuleItemsInput!) {
    reorderModuleItems(input: $input) {
      module {
        id
        name
        moduleItems {
          id
          title
          position
        }
      }
      oldModule {
        id
        name
        moduleItems {
          id
          title
          position
        }
      }
      errors {
        attribute
        message
      }
    }
  }
"#;

const DOC_GET_MODULE_ITEMS: &str = r#"
  query GetModuleItemsQuery($moduleId: ID!, $cursor: String, $first: Int) {
    legacyNode(_id: $moduleId, type: Module) {
      ... on Module {
        moduleItemsConnection(first: $first, after: $cursor) {
          edges {
            cursor
            node {
              _id
              id
              url
              moduleItemUrl
              title
              published
              indent
              newTab
              position
              masterCourseRestrictions {
                content
                points
                availabilityDates
                settings
                dueDates
                all
              }
              content {
                ... on Assignment {
                  _id
                  id
                  title
                  type: __typename
                  pointsPossible
                  graded
                  dueAt(applyOverrides: false)
                  lockAt(applyOverrides: false)
                  unlockAt(applyOverrides: false)
                  isNewQuiz
                  canUnpublish
                  isLockedByMasterCourse
                  canDuplicate
                  canManageAssignTo
                  assignmentOverrides(first: 100) {
                    edges {
                      cursor
                      node {
                        _id
                        dueAt
                        lockAt
                        unlockAt
                        set {
                          ... on AdhocStudents {
                            students {
                              id
                            }
                          }
                          ... on Course {
                            courseId: id
                          }
                          ... on Group {
                            groupId: id
                          }
                          ... on Section {
                            sectionId: id
                          }
                        }
                      }
                    }
                  }
                  assignedToDates {
                    id
                    dueAt
                    unlockAt
                    lockAt
                    title
                    base
                    set {
                      id
                      type
                    }
                  }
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
                  canUnpublish
                  isLockedByMasterCourse
                  canDuplicate
                  canManageAssignTo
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
                    assignedToDates {
                      id
                      dueAt
                      unlockAt
                      lockAt
                      title
                      base
                      set {
                        id
                        type
                      }
                    }
                  }
                  assignment {
                    _id
                    dueAt(applyOverrides: false)
                    assignmentOverrides(first: 100) {
                      edges {
                        cursor
                        node {
                          _id
                          dueAt
                          lockAt
                          unlockAt
                          set {
                            ... on AdhocStudents {
                              students {
                                id
                              }
                            }
                            ... on Course {
                              courseId: id
                            }
                            ... on Group {
                              groupId: id
                            }
                            ... on Section {
                              sectionId: id
                            }
                          }
                        }
                      }
                    }
                  }
                  assignedToDates {
                    id
                    dueAt
                    unlockAt
                    lockAt
                    title
                    base
                    set {
                      id
                      type
                    }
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
                  canUnpublish
                  isLockedByMasterCourse
                  canDuplicate
                  fileState
                  locked
                  lockAt
                  unlockAt
                  graded
                }
                ... on Page {
                  _id
                  id
                  title
                  canUnpublish
                  type: __typename
                  isLockedByMasterCourse
                  canDuplicate
                  canManageAssignTo
                  graded
                }
                ... on Quiz {
                  _id
                  id
                  title
                  type: __typename
                  pointsPossible
                  canUnpublish
                  isLockedByMasterCourse
                  canDuplicate
                  canManageAssignTo
                  graded
                  assignedToDates {
                    id
                    dueAt
                    unlockAt
                    lockAt
                    title
                    base
                    set {
                      id
                      type
                    }
                  }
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
                  canUnpublish
                  newTab
                  graded
                }
                ... on ModuleExternalTool {
                  title
                  type: __typename
                  canUnpublish
                  graded
                }
                ... on ExternalTool {
                  type: __typename
                  canUnpublish
                  graded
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

const DOC_GET_COURSE_MODULES_FOR_PEER_REVIEWS_PLAIN: &str = r#"
  query GetCourseModulesForPeerReviews($courseId: ID!, $cursor: String) {
    course(id: $courseId) {
      modulesConnection(first: 100, after: $cursor) {
        nodes {
          id: _id
          moduleItems {
            content {
              ... on Assignment {
                name
                _id
                peerReviews {
                  anonymousReviews
                  count
                  pointsPossible
                }
                peerReviewSubAssignment {
                  dueAt
                }
                assessmentRequestsForCurrentUser {
                  id: _id
                  anonymousId
                  available
                  createdAt
                  workflowState
                  user {
                    id: _id
                    name
                  }
                  anonymizedUser {
                    id: _id
                    name
                  }
                }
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
"#;

const DOC_GET_COURSE_MODULES_FOR_PEER_REVIEWS_APOLLO: &str = r#"
  query GetCourseModulesForPeerReviews($courseId: ID!, $cursor: String) {
    course(id: $courseId) {
      modulesConnection(first: 100, after: $cursor) {
        nodes {
          id: _id
          moduleItems {
            content {
              ... on Assignment {
                name
                _id
                peerReviews {
                  anonymousReviews
                  count
                  pointsPossible
                  __typename
                }
                peerReviewSubAssignment {
                  dueAt
                  __typename
                }
                assessmentRequestsForCurrentUser {
                  id: _id
                  anonymousId
                  available
                  createdAt
                  workflowState
                  user {
                    id: _id
                    name
                    __typename
                  }
                  anonymizedUser {
                    id: _id
                    name
                    __typename
                  }
                  __typename
                }
                __typename
              }
              __typename
            }
            __typename
          }
          __typename
        }
        pageInfo {
          hasNextPage
          endCursor
          __typename
        }
        __typename
      }
      __typename
    }
  }
"#;

struct KnownHashes {
    get_course_teacher: String,
    get_course_name: String,
    get_course_folders: String,
    get_assignment_groups: String,
    get_pages: String,
    get_discussions: String,
    get_files: String,
    get_quizzes: String,
    get_assignments: String,
    get_modules: String,
    get_module_item_titles: String,
    reorder_module_items: String,
    get_module_items: String,
    get_course_modules_for_peer_reviews_plain: String,
    get_course_modules_for_peer_reviews_apollo: String,
}

/// Registers this module's documents with `doc::doc_hash`.
pub(super) fn warm() {
    hashes();
}

fn hashes() -> &'static KnownHashes {
    static H: OnceLock<KnownHashes> = OnceLock::new();
    H.get_or_init(|| KnownHashes {
        get_course_teacher: doc_hash(DOC_GET_COURSE_TEACHER),
        get_course_name: doc_hash(DOC_GET_COURSE_NAME),
        get_course_folders: doc_hash(DOC_GET_COURSE_FOLDERS),
        get_assignment_groups: doc_hash(DOC_GET_ASSIGNMENT_GROUPS),
        get_pages: doc_hash(DOC_GET_PAGES),
        get_discussions: doc_hash(DOC_GET_DISCUSSIONS),
        get_files: doc_hash(DOC_GET_FILES),
        get_quizzes: doc_hash(DOC_GET_QUIZZES),
        get_assignments: doc_hash(DOC_GET_ASSIGNMENTS),
        get_modules: doc_hash(DOC_GET_MODULES),
        get_module_item_titles: doc_hash(DOC_GET_MODULE_ITEM_TITLES),
        reorder_module_items: doc_hash(DOC_REORDER_MODULE_ITEMS),
        get_module_items: doc_hash(DOC_GET_MODULE_ITEMS),
        get_course_modules_for_peer_reviews_plain: doc_hash(
            DOC_GET_COURSE_MODULES_FOR_PEER_REVIEWS_PLAIN,
        ),
        get_course_modules_for_peer_reviews_apollo: doc_hash(
            DOC_GET_COURSE_MODULES_FOR_PEER_REVIEWS_APOLLO,
        ),
    })
}

pub(super) fn lookup(req: super::Operation) -> Option<super::Resolver> {
    let h = hashes();
    match req.op_name {
        "GetCourseTeacherQuery" => Some(if req.doc_hash == h.get_course_teacher {
            resolver!(get_course_teacher)
        } else {
            return None
        }),
        "GetCourseName" => Some(if req.doc_hash == h.get_course_name {
            resolver!(get_course_name)
        } else {
            return None
        }),
        "GetCourseFolders" => Some(if req.doc_hash == h.get_course_folders {
            resolver!(get_course_folders)
        } else {
            return None
        }),
        "GetAssignmentGroupsQuery" => Some(if req.doc_hash == h.get_assignment_groups {
            resolver!(get_assignment_groups)
        } else {
            return None
        }),
        "GetPagesQuery" => Some(if req.doc_hash == h.get_pages {
            resolver!(get_pages)
        } else {
            return None
        }),
        "GetDiscussionsQuery" => Some(if req.doc_hash == h.get_discussions {
            resolver!(get_discussions)
        } else {
            return None
        }),
        "GetFilesQuery" => Some(if req.doc_hash == h.get_files {
            resolver!(get_files)
        } else {
            return None
        }),
        "GetQuizzesQuery" => Some(if req.doc_hash == h.get_quizzes {
            resolver!(get_quizzes)
        } else {
            return None
        }),
        "GetAssignmentsQuery" => Some(if req.doc_hash == h.get_assignments {
            resolver!(get_assignments)
        } else {
            return None
        }),
        "GetModulesQuery" => Some(if req.doc_hash == h.get_modules {
            resolver!(super::ops_batch3::get_modules, false)
        } else {
            return None
        }),
        "GetModuleItemTitlesQuery" => Some(if req.doc_hash == h.get_module_item_titles {
            resolver!(get_module_item_titles)
        } else {
            return None
        }),
        "ReorderModuleItems" => Some(if req.doc_hash == h.reorder_module_items {
            resolver!(reorder_module_items)
        } else {
            return None
        }),
        "GetModuleItemsQuery" => Some(if req.doc_hash == h.get_module_items {
            resolver!(get_module_items)
        } else {
            return None
        }),
        "GetCourseModulesForPeerReviews" => {
            Some(if req.doc_hash == h.get_course_modules_for_peer_reviews_plain {
                resolver!(get_course_modules_for_peer_reviews, false)
            } else if req.doc_hash == h.get_course_modules_for_peer_reviews_apollo {
                resolver!(get_course_modules_for_peer_reviews, true)
            } else {
                return None
            })
        }
        _ => None,
    }
}

// ============================================================================
// Policy / course helpers
// ============================================================================

pub(super) async fn load_readable_course(
    req: &GqlRequest,
    course_id: i64,
) -> Result<Option<(gdb::CourseRow, canvas_policy::facts::Facts)>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(course) = gdb::find_course(pool, course_id)
        .await
        .map_err(db_err)?
    else {
        return Ok(None);
    };
    let viewer_uid = req.viewer_id().map(UserId);
    let scope = GroupScope {
        users: viewer_uid.into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let can_read = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            facts
                .courses
                .get(&CourseId(course.id))
                .is_some_and(|c| p.grants(c, viewer_uid, "read"))
        })
        .await
        .map_err(db_err)?;
    if !can_read {
        return Ok(None);
    }
    Ok(Some((course, facts)))
}

/// `DifferentiableAssignment.filter`'s user ids: `None` for a teacher or a
/// user outside the course (no filter), else the user and, for an
/// observer, the students they observe (`None` when there are none).
pub(super) async fn da_filter_user_ids(
    req: &GqlRequest,
    facts: &canvas_policy::facts::Facts,
    course_id: i64,
) -> Result<Option<Vec<i64>>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let uid = req.user_id;
    // `teacher_or_public_user?`
    if !mdb::course_includes_user(pool, course_id, uid).await.map_err(db_err)?
        || course_has_any_right(req, facts, course_id, &[
            "read_as_admin",
            "manage_grades",
            "manage_assignments_add",
            "manage_assignments_edit",
            "manage_assignments_delete",
            "manage_course_content_add",
            "manage_course_content_edit",
            "manage_course_content_delete",
        ])
        .await?
    {
        return Ok(None);
    }
    if !mdb::course_user_has_been_observer(pool, course_id, uid).await.map_err(db_err)? {
        return Ok(Some(vec![uid]));
    }
    let observed = mdb::observed_student_ids(pool, course_id, uid).await.map_err(db_err)?;
    if observed.is_empty() {
        return Ok(None);
    }
    Ok(Some(std::iter::once(uid).chain(observed).collect()))
}

pub(super) async fn course_has_any_right(
    req: &GqlRequest,
    facts: &canvas_policy::facts::Facts,
    course_id: i64,
    rights: &[&str],
) -> Result<bool, Fallback> {
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let viewer_uid = req.viewer_id().map(UserId);
    flags
        .settle(&env, |f| {
            let p = Policy::new(facts, f, now);
            let Some(c) = facts.courses.get(&CourseId(course_id)) else {
                return false;
            };
            rights.iter().any(|r| p.grants(c, viewer_uid, r))
        })
        .await
        .map_err(db_err)
}

fn yaml_setting_id_str(settings_raw: Option<&str>, key: &str) -> Value {
    let Some(raw) = settings_raw.filter(|s| !s.trim().is_empty()) else {
        return Value::Null;
    };
    let s = Settings::parse(Some(raw));
    if let Some(v) = s.str(key) {
        return Value::String(v.to_string());
    }
    if let Some(n) = s.int(key) {
        return Value::String(n.to_string());
    }
    Value::Null
}

fn build_page_info_full(
    has_next: bool,
    has_prev: bool,
    end_cursor: Option<String>,
    start_cursor: Option<String>,
) -> Value {
    let mut m = Map::new();
    m.insert("hasNextPage".into(), Value::Bool(has_next));
    m.insert("hasPreviousPage".into(), Value::Bool(has_prev));
    m.insert(
        "endCursor".into(),
        end_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    m.insert(
        "startCursor".into(),
        start_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    Value::Object(m)
}

fn build_page_info_next(has_next: bool, end_cursor: Option<String>) -> Value {
    let mut m = Map::new();
    m.insert("hasNextPage".into(), Value::Bool(has_next));
    m.insert(
        "endCursor".into(),
        end_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    Value::Object(m)
}

fn null_legacy_node(req: &GqlRequest, alias: &str) -> Outcome {
    let mut data = Map::new();
    data.insert(alias.into(), Value::Null);
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 1. GetCourseTeacherQuery
// ============================================================================

async fn get_course_teacher(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return required_variable(req, "courseId");
    };
    let course_id = match super::helpers::legacy_node_id(req, &raw_id, "Course").await {
        Ok(id) => id,
        Err(response) => return response,
    };
    let Some((course, _facts)) = load_readable_course(req, course_id).await? else {
        return null_legacy_node(req, "legacyNode");
    };

    let mut settings = Map::new();
    settings.insert(
        "showStudentOnlyModuleId".into(),
        yaml_setting_id_str(course.settings.as_deref(), "show_student_only_module_id"),
    );
    settings.insert(
        "showTeacherOnlyModuleId".into(),
        yaml_setting_id_str(course.settings.as_deref(), "show_teacher_only_module_id"),
    );

    let mut node = Map::new();
    node.insert(
        "name".into(),
        Value::String(course.name.unwrap_or_default()),
    );
    node.insert("settings".into(), Value::Object(settings));

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 2. GetCourseName
// ============================================================================

async fn get_course_name(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return required_variable(req, "courseId");
    };
    let course_id = match super::helpers::legacy_node_id(req, &raw_id, "Course").await {
        Ok(id) => id,
        Err(response) => return response,
    };
    let Some((course, _facts)) = load_readable_course(req, course_id).await? else {
        return null_legacy_node(req, "legacyNode");
    };

    let mut node = Map::new();
    node.insert("_id".into(), Value::String(course.id.to_string()));
    node.insert(
        "name".into(),
        Value::String(course.name.unwrap_or_default()),
    );

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 3. GetCourseFolders
// ============================================================================

async fn get_course_folders(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return required_variable(req, "courseId");
    };
    let course_id = match super::helpers::legacy_node_id(req, &raw_id, "Course").await {
        Ok(id) => id,
        Err(response) => return response,
    };
    let Some((course, _facts)) = load_readable_course(req, course_id).await? else {
        return null_legacy_node(req, "legacyNode");
    };

    let pool = req.call.ctx.app.db.default_pool();
    let folders = gdb::active_course_folders(pool, course.id)
        .await
        .map_err(db_err)?;
    let page = paginate_connection(
        &folders,
        None,
        None,
        None,
        None,
        DEFAULT_MAX_PAGE_SIZE,
    );
    let _ = DEFAULT_PAGE_SIZE;

    let folder_ids: Vec<i64> = page.edges.iter().map(|(_, f)| f.id).collect();
    let files_scope = FilesScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(course.id)],
        folders: folder_ids.clone(),
        ..Default::default()
    };
    let files_facts = load_files(pool, &files_scope)
        .await
        .map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    let can_upload_map: HashMap<i64, bool> = flags
        .settle(&env, |f| {
            let p = Policy::new(&files_facts, f, now);
            let mut m = HashMap::with_capacity(folder_ids.len());
            for &fid in &folder_ids {
                let allowed = files_facts
                    .files
                    .folders
                    .get(&fid)
                    .is_some_and(|fr| p.grants(fr, Some(UserId(req.user_id)), "manage_contents"));
                m.insert(fid, allowed);
            }
            m
        })
        .await
        .map_err(db_err)?;

    let mut nodes = Vec::with_capacity(page.edges.len());
    for (_, f) in page.edges {
        let mut n = Map::new();
        n.insert("_id".into(), Value::String(f.id.to_string()));
        n.insert(
            "canUpload".into(),
            Value::Bool(*can_upload_map.get(&f.id).unwrap_or(&false)),
        );
        n.insert("fullName".into(), Value::String(f.full_name.clone()));
        n.insert("id".into(), Value::String(encode_relay_id("Folder", f.id)));
        n.insert("name".into(), Value::String(f.name.clone()));
        nodes.push(Value::Object(n));
    }

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));

    let mut node = Map::new();
    node.insert(
        "id".into(),
        Value::String(encode_relay_id("Course", course.id)),
    );
    node.insert(
        "name".into(),
        Value::String(course.name.unwrap_or_default()),
    );
    node.insert("foldersConnection".into(), Value::Object(conn));

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 4. GetAssignmentGroupsQuery
// ============================================================================

async fn get_assignment_groups(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return required_variable(req, "courseId");
    };
    let course_id = match super::helpers::root_id_arg(req, &raw_id, "Course", "course").await {
        Ok(id) => id,
        Err(response) => return response,
    };
    let Some((course, _facts)) = load_readable_course(req, course_id).await? else {
        return null_legacy_node(req, "course");
    };

    let pool = req.call.ctx.app.db.default_pool();
    let groups = gdb::available_assignment_groups(pool, course.id)
        .await
        .map_err(db_err)?;
    let page = paginate_connection(
        &groups,
        Some(100),
        None,
        None,
        None,
        DEFAULT_MAX_PAGE_SIZE,
    );

    let mut edges = Vec::with_capacity(page.edges.len());
    for (idx, ag) in page.edges {
        let mut n = Map::new();
        n.insert("_id".into(), Value::String(ag.id.to_string()));
        n.insert(
            "id".into(),
            Value::String(encode_relay_id("AssignmentGroup", ag.id)),
        );
        n.insert(
            "name".into(),
            ag.name.clone().map(Value::String).unwrap_or(Value::Null),
        );
        n.insert("state".into(), Value::String(ag.workflow_state.clone()));

        let mut e = Map::new();
        e.insert("cursor".into(), Value::String(encode_cursor(idx)));
        e.insert("node".into(), Value::Object(n));
        edges.push(Value::Object(e));
    }

    let mut conn = Map::new();
    conn.insert("edges".into(), Value::Array(edges));

    let mut node = Map::new();
    node.insert("assignmentGroupsConnection".into(), Value::Object(conn));

    let mut data = Map::new();
    data.insert("course".into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 5. GetPagesQuery
// ============================================================================

/// `pages_scope` for a signed-in viewer: `course.wiki.wiki_pages.not_deleted`
/// through `WikiPages::ScopedToUser`, by id.
pub(super) async fn course_pages(
    req: &GqlRequest,
    course: &gdb::CourseRow,
    facts: &canvas_policy::facts::Facts,
    search_like: Option<&str>,
) -> Result<Vec<gdb::PageRow>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let wiki_id = match course.wiki_id {
        Some(wid) => wid,
        None => {
            let now = req.call.ctx.clock.now_naive();
            let wiki = canvas_db::pages_store::ensure_wiki_for_context(
                pool,
                "Course",
                course.id,
                course.name.as_deref().unwrap_or(""),
                course.root_account_id,
                now,
            )
            .await
            .map_err(db_err)?;
            wiki.id
        }
    };
    let can_view_unpub = course_has_any_right(
        req,
        facts,
        course.id,
        &["read_as_admin", "view_unpublished_items", "manage_wiki_update"],
    )
    .await?;

    let pages = gdb::course_wiki_pages(pool, wiki_id, can_view_unpub, search_like)
        .await
        .map_err(db_err)?;
    // `WikiPages::ScopedToUser`: `DifferentiableAssignment.scope_filter`
    let pages = match da_filter_user_ids(req, facts, course.id).await? {
        Some(ids) => {
            let visible: HashSet<i64> = canvas_db::pages_store::visible_wiki_page_ids_for_students(pool, course.id, &ids)
                .await
                .map_err(db_err)?
                .into_iter()
                .collect();
            pages.into_iter().filter(|p| visible.contains(&p.id)).collect()
        }
        None => pages,
    };

    Ok(pages)
}

async fn get_pages(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return required_variable(req, "courseId");
    };
    let course_id = match super::helpers::root_id_arg(req, &raw_id, "Course", "course").await {
        Ok(id) => id,
        Err(response) => return response,
    };
    let Some((course, facts)) = load_readable_course(req, course_id).await? else {
        return null_legacy_node(req, "course");
    };
    let search_like = var_str(&req.variables, "searchTerm")
        .filter(|s| !s.is_empty())
        .map(gdb::wildcard_like);
    let after = var_str(&req.variables, "after");
    let pages = course_pages(req, &course, &facts, search_like.as_deref()).await?;

    let page = paginate_connection(
        &pages,
        Some(25),
        after,
        None,
        None,
        DEFAULT_MAX_PAGE_SIZE,
    );
    let mut nodes = Vec::with_capacity(page.edges.len());
    for (_, p) in page.edges {
        let mut n = Map::new();
        n.insert("_id".into(), Value::String(p.id.to_string()));
        n.insert("id".into(), Value::String(encode_relay_id("Page", p.id)));
        n.insert(
            "title".into(),
            p.title.clone().map(Value::String).unwrap_or(Value::Null),
        );
        n.insert("published".into(), Value::Bool(p.workflow_state == "active"));
        nodes.push(Value::Object(n));
    }

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    conn.insert(
        "pageInfo".into(),
        build_page_info_full(
            page.has_next_page,
            page.has_previous_page,
            page.end_cursor,
            page.start_cursor,
        ),
    );

    let mut node = Map::new();
    node.insert("pagesConnection".into(), Value::Object(conn));
    let mut data = Map::new();
    data.insert("course".into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 6. GetDiscussionsQuery
// ============================================================================

/// `discussions_scope` for a signed-in viewer: `course.discussion_topics.active`
/// through `DiscussionTopic::ScopedToUser`, by id.
pub(super) async fn course_topics(
    req: &GqlRequest,
    course: &gdb::CourseRow,
    facts: &canvas_policy::facts::Facts,
    search_like: Option<&str>,
) -> Result<Vec<gdb::DiscussionRow>, Fallback> {

    let can_admin = course_has_any_right(req, facts, course.id, &["read_as_admin"]).await?;

    let pool = req.call.ctx.app.db.default_pool();
    // `course.discussion_topics.active`, then `DiscussionTopic::ScopedToUser`'s
    // `DifferentiableAssignment.scope_filter` (which drops unpublished topics)
    let topics = gdb::course_discussions(pool, course.id, true, search_like)
        .await
        .map_err(db_err)?;
    let da_users = if can_admin { None } else { da_filter_user_ids(req, facts, course.id).await? };
    let topics = match da_users {
        Some(ids) => {
            // `DiscussionTopic.visible_to_students_in_course_with_da`: graded
            // topics by assignment visibility, union ungraded visibility of
            // topics without an assignment
            let ungraded: HashSet<i64> = canvas_db::discussions_store::ungraded_discussion_topics_visible(pool, &ids, &[course.id])
                .await
                .map_err(db_err)?
                .into_iter()
                .collect();
            let assignments = canvas_db::modules_rows::visible_assignment_ids_for_students(pool, course.id, &ids)
                .await
                .map_err(db_err)?;
            topics
                .into_iter()
                .filter(|t| match t.assignment_id {
                    Some(a) => assignments.contains(&a),
                    None => ungraded.contains(&t.id),
                })
                .collect()
        }
        None => topics,
    };

    Ok(topics)
}

async fn get_discussions(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return required_variable(req, "courseId");
    };
    let course_id = match super::helpers::root_id_arg(req, &raw_id, "Course", "course").await {
        Ok(id) => id,
        Err(response) => return response,
    };
    let Some((course, facts)) = load_readable_course(req, course_id).await? else {
        return null_legacy_node(req, "course");
    };
    let search_like = var_str(&req.variables, "searchTerm")
        .filter(|s| !s.is_empty())
        .map(gdb::wildcard_like);
    let after = var_str(&req.variables, "after");
    let topics = course_topics(req, &course, &facts, search_like.as_deref()).await?;

    let page = paginate_connection(
        &topics,
        Some(25),
        after,
        None,
        None,
        DEFAULT_MAX_PAGE_SIZE,
    );
    let mut nodes = Vec::with_capacity(page.edges.len());
    for (_, t) in page.edges {
        let published = t.workflow_state != "unpublished"
            && !(t.workflow_state == "post_delayed"
                && t.topic_type.as_deref() == Some("Announcement"));
        let mut n = Map::new();
        n.insert("_id".into(), Value::String(t.id.to_string()));
        n.insert(
            "id".into(),
            Value::String(encode_relay_id("Discussion", t.id)),
        );
        n.insert(
            "title".into(),
            t.title.clone().map(Value::String).unwrap_or(Value::Null),
        );
        n.insert("published".into(), Value::Bool(published));
        nodes.push(Value::Object(n));
    }

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    conn.insert(
        "pageInfo".into(),
        build_page_info_full(
            page.has_next_page,
            page.has_previous_page,
            page.end_cursor,
            page.start_cursor,
        ),
    );

    let mut node = Map::new();
    node.insert("discussionsConnection".into(), Value::Object(conn));
    let mut data = Map::new();
    data.insert("course".into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 7. GetFilesQuery
// ============================================================================

/// Matches `ActiveSupport::NumberHelper.number_to_human_size(size)` (en locale).
pub(crate) fn number_to_human_size(size: i64) -> String {
    if size <= 0 {
        return "0 Bytes".to_string();
    }
    if size == 1 {
        return "1 Byte".to_string();
    }
    if size < 1024 {
        return format!("{size} Bytes");
    }
    const UNITS: &[&str] = &["Bytes", "KB", "MB", "GB", "TB", "PB", "EB"];
    let mut val = size as f64;
    let mut unit_idx = 0usize;
    while val >= 1024.0 && unit_idx + 1 < UNITS.len() {
        val /= 1024.0;
        unit_idx += 1;
    }
    // Rails default precision=3 significant digits, strip_insignificant_zeros=true
    let formatted = format_sig_figs(val, 3);
    format!("{formatted} {}", UNITS[unit_idx])
}

fn format_sig_figs(val: f64, sig: usize) -> String {
    if val == 0.0 {
        return "0".to_string();
    }
    let digits_before = if val.abs() >= 1.0 {
        (val.abs().log10().floor() as usize) + 1
    } else {
        0
    };
    let decimals = sig.saturating_sub(digits_before);
    let mut s = format!("{val:.decimals$}");
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    s
}

async fn get_files(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return required_variable(req, "courseId");
    };
    let course_id = match super::helpers::root_id_arg(req, &raw_id, "Course", "course").await {
        Ok(id) => id,
        Err(response) => return response,
    };
    let Some((course, facts)) = load_readable_course(req, course_id).await? else {
        return null_legacy_node(req, "course");
    };

    let can_admin = course_has_any_right(req, &facts, course.id, &["read_as_admin"]).await?;
    let search_like = var_str(&req.variables, "searchTerm")
        .filter(|s| !s.is_empty())
        .map(gdb::wildcard_like);
    let after = var_str(&req.variables, "after");

    let pool = req.call.ctx.app.db.default_pool();
    let files = gdb::course_files(pool, course.id, search_like.as_deref(), (!can_admin).then_some(req.user_id))
        .await
        .map_err(db_err)?;

    let page = paginate_connection(
        &files,
        Some(25),
        after,
        None,
        None,
        DEFAULT_MAX_PAGE_SIZE,
    );
    let mut nodes = Vec::with_capacity(page.edges.len());
    for (_, f) in page.edges {
        let mut n = Map::new();
        n.insert("_id".into(), Value::String(f.id.to_string()));
        n.insert("id".into(), Value::String(encode_relay_id("File", f.id)));
        n.insert(
            "displayName".into(),
            f.display_name
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        n.insert(
            "contentType".into(),
            f.content_type
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        n.insert(
            "size".into(),
            f.size
                .map(|sz| Value::String(number_to_human_size(sz)))
                .unwrap_or(Value::Null),
        );
        // `Attachment#published?` is `!locked?`.
        n.insert("published".into(), Value::Bool(!f.locked));
        let folder_val = match f.folder_id {
            Some(fid) => {
                let mut fm = Map::new();
                fm.insert("_id".into(), Value::String(fid.to_string()));
                fm.insert(
                    "name".into(),
                    Value::String(f.folder_name.clone().unwrap_or_default()),
                );
                fm.insert(
                    "fullName".into(),
                    Value::String(f.folder_full_name.clone().unwrap_or_default()),
                );
                Value::Object(fm)
            }
            None => Value::Null,
        };
        n.insert("folder".into(), folder_val);
        nodes.push(Value::Object(n));
    }

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    conn.insert(
        "pageInfo".into(),
        build_page_info_full(
            page.has_next_page,
            page.has_previous_page,
            page.end_cursor,
            page.start_cursor,
        ),
    );

    let mut node = Map::new();
    node.insert("filesConnection".into(), Value::Object(conn));
    let mut data = Map::new();
    data.insert("course".into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 8. GetQuizzesQuery
// ============================================================================

/// One quiz or new-quizzes assignment of [`course_quiz_items`].
pub(super) struct QuizItem {
    pub id: i64,
    pub title: Option<String>,
    pub points_possible: Option<f64>,
    pub published: bool,
    pub quiz_type: &'static str,
}

/// `quizzes_scope` for a signed-in viewer: classic quizzes, then new quizzes
/// when enabled, by id.
pub(super) async fn course_quiz_items(
    req: &GqlRequest,
    course: &gdb::CourseRow,
    facts: &canvas_policy::facts::Facts,
    search_like: Option<&str>,
) -> Result<Vec<QuizItem>, Fallback> {

    let pool = req.call.ctx.app.db.default_pool();
    let can_admin = course_has_any_right(req, facts, course.id, &["read_as_admin"]).await?;

    let all_quizzes = gdb::course_quizzes(pool, course.id, search_like)
        .await
        .map_err(db_err)?;
    // `DifferentiableAssignment.scope_filter` for a user without `read_as_admin`
    let da_users = if can_admin { None } else { da_filter_user_ids(req, facts, course.id).await? };
    let visible_quizzes = match &da_users {
        Some(ids) => Some(mdb::visible_quiz_ids_for_students(pool, course.id, ids).await.map_err(db_err)?),
        None => None,
    };

    let env = flag_env(&req.call).await?;
    let nq_enabled = {
        let course_target = Target::existing(&env, canvas_db::feature_flags::ContextRef::Course(course.id)).await.map_err(db_err)?;
        if env
            .feature_enabled(&course_target, "quizzes_next")
            .await
            .unwrap_or(false)
        {
            let acct_ids: Vec<i64> = canvas_db::lti_rows::account_chain(pool, course.account_id)
                .await
                .map_err(db_err)?
                .into_iter()
                .map(|a| a.id)
                .collect();
            canvas_db::lti_rows::has_quiz_lti_tool(pool, course.id, &acct_ids)
                .await
                .map_err(db_err)?
        } else {
            false
        }
    };


    let mut merged: Vec<QuizItem> = all_quizzes
        .into_iter()
        .filter(|q| visible_quizzes.as_ref().is_none_or(|v| v.contains(&q.id)))
        .map(|q| QuizItem {
            id: q.id,
            title: q.title,
            points_possible: q.points_possible,
            published: q.workflow_state == "available",
            quiz_type: "quiz",
        })
        .collect();

    if nq_enabled {
        let lti_quizzes = gmdb::course_lti_quizzes(pool, course.id, search_like)
            .await
            .map_err(db_err)?;
        let visible = match &da_users {
            Some(ids) => Some(mdb::visible_assignment_ids_for_students(pool, course.id, ids).await.map_err(db_err)?),
            None => None,
        };
        for a in lti_quizzes {
            if visible.as_ref().is_some_and(|v| !v.contains(&a.id)) {
                continue;
            }
            merged.push(QuizItem {
                id: a.id,
                title: a.title,
                points_possible: a.points_possible,
                published: a.workflow_state == "published",
                quiz_type: "assignment",
            });
        }
        merged.sort_by_key(|q| q.id);
    }

    Ok(merged)
}

async fn get_quizzes(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return required_variable(req, "courseId");
    };
    let course_id = match super::helpers::root_id_arg(req, &raw_id, "Course", "course").await {
        Ok(id) => id,
        Err(response) => return response,
    };
    let Some((course, facts)) = load_readable_course(req, course_id).await? else {
        return null_legacy_node(req, "course");
    };
    let search_like = var_str(&req.variables, "searchTerm")
        .filter(|s| !s.is_empty())
        .map(gdb::wildcard_like);
    let after = var_str(&req.variables, "after");
    let merged = course_quiz_items(req, &course, &facts, search_like.as_deref()).await?;

    let page = paginate_connection(
        &merged,
        Some(25),
        after,
        None,
        None,
        DEFAULT_MAX_PAGE_SIZE,
    );
    let mut nodes = Vec::with_capacity(page.edges.len());
    for (_, q) in page.edges {
        let mut n = Map::new();
        n.insert("_id".into(), Value::String(q.id.to_string()));
        n.insert("id".into(), Value::String(encode_relay_id("Quiz", q.id)));
        n.insert(
            "title".into(),
            q.title.clone().map(Value::String).unwrap_or(Value::Null),
        );
        n.insert(
            "pointsPossible".into(),
            q.points_possible
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .unwrap_or(Value::Null),
        );
        n.insert("published".into(), Value::Bool(q.published));
        n.insert("quizType".into(), Value::String(q.quiz_type.into()));
        nodes.push(Value::Object(n));
    }

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    conn.insert(
        "pageInfo".into(),
        build_page_info_full(
            page.has_next_page,
            page.has_previous_page,
            page.end_cursor,
            page.start_cursor,
        ),
    );

    let mut node = Map::new();
    node.insert("quizzesConnection".into(), Value::Object(conn));
    let mut data = Map::new();
    data.insert("course".into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 9. GetAssignmentsQuery
// ============================================================================

const ALLOWED_SUBMISSION_TYPES: &[&str] = &[
    "ams",
    "attendance",
    "basic_lti_launch",
    "discussion_topic",
    "external_tool",
    "media_recording",
    "none",
    "not_graded",
    "on_paper",
    "online_quiz",
    "online_text_entry",
    "online_upload",
    "online_url",
    "peer_review",
    "student_annotation",
    "wiki_page",
];

/// `assignments_connection` for a signed-in viewer looking at their own
/// assignments: `Assignments::ScopedToUser`, then the current grading period.
pub(super) async fn course_assignment_rows(
    req: &GqlRequest,
    course: &gdb::CourseRow,
    facts: &mut canvas_policy::facts::Facts,
    search_like: Option<&str>,
) -> Result<Vec<gdb::AssignmentListRow>, Fallback> {

    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let gps = canvas_db::graphql_grading::course_grading_periods(pool, course.id)
        .await
        .map_err(db_err)?;
    let has_grading_periods = !gps.is_empty();
    let current_gp_id = gps
        .iter()
        .find(|gp| {
            gp.start_date.is_some_and(|s| s < now) && gp.end_date.is_some_and(|e| now <= e)
        })
        .map(|gp| gp.id);

    let can_view_unpub = course_has_any_right(
        req,
        facts,
        course.id,
        &[
            "read_as_admin",
            "manage_assignments_add",
            "manage_assignments_edit",
            "manage_assignments_delete",
        ],
    )
    .await?;

    let env = flag_env(&req.call).await?;
    let exclude_hidden = match env.site_admin_id {
        Some(sa_id) => {
            let sa = Target::account(&env, sa_id)
                .await
                .map_err(crate::api::raised::db_err)?;
            env.feature_enabled(&sa, "hide_zero_point_quizzes_option")
                .await
                .unwrap_or(false)
        }
        None => false,
    };


    let mut assignments = gdb::course_assignments(
        pool,
        course.id,
        can_view_unpub,
        exclude_hidden,
        search_like,
    )
    .await
    .map_err(db_err)?;

    if !can_view_unpub && assignments.iter().any(|a| a.only_visible_to_overrides) {
        if let Some(uids) = da_filter_user_ids(req, facts, course.id).await? {
            let vis_asgns = mdb::visible_assignment_ids_for_students(pool, course.id, &uids)
                .await
                .map_err(db_err)?;
            assignments.retain(|a| vis_asgns.contains(&a.id));
        } else {
            assignments.retain(|a| !a.only_visible_to_overrides);
        }
    }

    if let Some(gp_id) = current_gp_id {
        let aids: Vec<i64> = assignments.iter().map(|a| a.id).collect();
        let in_gp: HashSet<i64> = gdb::assignment_ids_in_grading_period(pool, &aids, gp_id)
            .await
            .map_err(db_err)?
            .into_iter()
            .collect();
        assignments.retain(|a| in_gp.contains(&a.id));
    } else if has_grading_periods {
        assignments.clear();
    }

    Ok(assignments)
}

async fn get_assignments(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return required_variable(req, "courseId");
    };
    let course_id = match super::helpers::root_id_arg(req, &raw_id, "Course", "course").await {
        Ok(id) => id,
        Err(response) => return response,
    };
    let Some((course, mut facts)) = load_readable_course(req, course_id).await? else {
        return null_legacy_node(req, "course");
    };
    let search_like = var_str(&req.variables, "searchTerm")
        .filter(|s| !s.is_empty())
        .map(gdb::wildcard_like);
    let after = var_str(&req.variables, "after");
    let assignments = course_assignment_rows(req, &course, &mut facts, search_like.as_deref()).await?;
    let pool = req.call.ctx.app.db.default_pool();
    let env = flag_env(&req.call).await?;

    let page = paginate_connection(
        &assignments,
        Some(25),
        after,
        None,
        None,
        DEFAULT_MAX_PAGE_SIZE,
    );

    let page_ids: Vec<i64> = page.edges.iter().map(|(_, a)| a.id).collect();
    let overridden_due: HashMap<i64, Option<crate::time_parse::WideTime>> = if gdb::assignments_have_active_overrides(pool, &page_ids)
        .await
        .map_err(db_err)?
    {
        let cw_scope = CourseworkScope {
            assignments: page_ids.clone(),
            ..Default::default()
        };
        coursework_facts::load(pool, &mut facts, &cw_scope)
            .await
            .map_err(db_err)?;
        let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
        let now = req.call.ctx.clock.now_naive();
        let u = req.viewer_id().map(UserId);
        flags
            .settle(&env, |f| {
                let p = Policy::new(&facts, f, now);
                page_ids
                    .iter()
                    .filter_map(|&id| {
                        facts
                            .coursework
                            .assignments
                            .get(&id)
                            .map(|af| (id, p.assignment_overridden_dates(af, u).2))
                    })
                    .collect()
            })
            .await
            .map_err(db_err)?
    } else {
        HashMap::new()
    };

    let mut nodes = Vec::with_capacity(page.edges.len());
    for (_, a) in page.edges {
        let raw_types: HashSet<&str> = a
            .submission_types
            .as_deref()
            .unwrap_or("")
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        // Matches `(SUBMISSION_TYPES & assignment.submission_types_array).to_a` (Set intersection order)
        let sub_types: Vec<Value> = ALLOWED_SUBMISSION_TYPES
            .iter()
            .filter(|t| raw_types.contains(**t))
            .map(|t| Value::String((*t).to_string()))
            .collect();

        let mut n = Map::new();
        n.insert("_id".into(), Value::String(a.id.to_string()));
        n.insert(
            "id".into(),
            Value::String(encode_relay_id("Assignment", a.id)),
        );
        n.insert(
            "name".into(),
            a.title.clone().map(Value::String).unwrap_or(Value::Null),
        );
        n.insert(
            "pointsPossible".into(),
            a.points_possible
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .unwrap_or(Value::Null),
        );
        n.insert("submissionTypes".into(), Value::Array(sub_types));
        let eff_due_at = overridden_due.get(&a.id).copied().unwrap_or(a.due_at.map(Into::into));
        n.insert("dueAt".into(), opt_iso8601(eff_due_at));
        n.insert(
            "published".into(),
            Value::Bool(a.workflow_state == "published"),
        );
        let ag_val = match a.assignment_group_id {
            Some(ag_id) => {
                let mut agm = Map::new();
                agm.insert("_id".into(), Value::String(ag_id.to_string()));
                agm.insert(
                    "name".into(),
                    a.assignment_group_name
                        .clone()
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                );
                Value::Object(agm)
            }
            None => Value::Null,
        };
        n.insert("assignmentGroup".into(), ag_val);
        nodes.push(Value::Object(n));
    }

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    conn.insert(
        "pageInfo".into(),
        build_page_info_full(
            page.has_next_page,
            page.has_previous_page,
            page.end_cursor,
            page.start_cursor,
        ),
    );

    let mut node = Map::new();
    node.insert("assignmentsConnection".into(), Value::Object(conn));
    let mut data = Map::new();
    data.insert("course".into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 10. GetModulesQuery
// ============================================================================

/// The two module item documents select the same File fields. Access
/// to the containing module does not grant access to download a file.
pub(super) async fn module_file_content(
    req: &GqlRequest,
    files: &HashMap<i64, gmdb::ModuleItemFileRow>,
) -> Result<HashMap<i64, Map<String, Value>>, Fallback> {
    file_content(req, files, false).await
}

/// `FileType`'s fields; `lock_exempt` skips `locked_for?` (a submission's
/// `:read` grant under `peer_reviewer_locked_file_access`).
pub(super) async fn file_content(
    req: &GqlRequest,
    files: &HashMap<i64, gmdb::ModuleItemFileRow>,
    lock_exempt: bool,
) -> Result<HashMap<i64, Map<String, Value>>, Fallback> {
    let mut out = HashMap::new();
    if files.is_empty() {
        return Ok(out);
    }
    let env = flag_env(&req.call).await?;
    let origin = &req.call.origin;
    let root = Target::account(&env, req.call.ctx.domain_root_account.id).await.map_err(db_err)?;
    let file_association = env.feature_enabled(&root, "file_association_access").await.unwrap_or(false);
    let in_app = req
        .call
        .ctx
        .login
        .as_ref()
        .is_some_and(|l| matches!(l.source, crate::Source::Session));
    let disable_uuid_verifier = if in_app {
        env.feature_enabled(&root, "disable_adding_uuid_verifier_in_api")
            .await
            .unwrap_or(false)
    } else {
        false
    };
    for f in files.values() {
        let blocked = !lock_exempt
            && super::ops_discussions::attachment_locked_for_user(req, f.id, req.call.ctx.clock.now_naive()).await?;
        let mut dl_url = format!("{origin}/files/{}/download?download_frd=1", f.id);
        if in_app && !disable_uuid_verifier {
            if let Some(ref uuid) = f.uuid {
                if !uuid.is_empty() {
                    dl_url.push_str("&verifier=");
                    dl_url.push_str(uuid);
                }
            }
        }
        let mut m = Map::new();
        m.insert("_id".into(), Value::String(f.id.to_string()));
        m.insert("id".into(), Value::String(encode_relay_id("File", f.id)));
        m.insert(
            "title".into(),
            f.display_name
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        m.insert("type".into(), Value::String("File".into()));
        m.insert(
            "contentType".into(),
            f.content_type
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        m.insert(
            "size".into(),
            f.size
                .map(|sz| Value::String(number_to_human_size(sz)))
                .unwrap_or(Value::Null),
        );
        let thumbnail = if blocked {
            Value::Null
        } else if let Some(uuid) = f.instfs_uuid.as_deref()
            && canvas_serializers::attachment::is_thumbnailable(f.content_type.as_deref())
        {
            let pool = req.call.ctx.app.db.default_pool();
            match canvas_db::files_store::attachment_by_id(pool, f.id).await.map_err(db_err)? {
                Some(att) => Value::String(
                    crate::routes::files::instfs_thumbnail_url(&req.call, &att, uuid, &req.fullpath).await?,
                ),
                None => Value::Null,
            }
        } else if let Some(id) = f.thumb_id {
            let host = crate::routes::modules::default_host(&req.call.ctx).unwrap_or_default();
            let mut url = format!("{}://{host}/images/thumbnails/show/{id}", crate::routes::context_pages::protocol(req.call.ctx.app.test_mode));
            if !file_association {
                url.push('/');
                url.push_str(f.thumb_uuid.as_deref().unwrap_or_default());
            }
            Value::String(url)
        } else if let Some(media_id) = f.media_id.as_deref() {
            Value::String(kaltura_thumbnail_url(req, media_id).await?)
        } else {
            Value::Null
        };
        m.insert("thumbnailUrl".into(), thumbnail);
        m.insert("url".into(), if blocked { Value::Null } else { Value::String(dl_url) });
        out.insert(f.id, m);
    }
    Ok(out)
}

/// `CanvasKaltura::ClientV3.new.thumbnail_url(media_id, width: 140,
/// height: 100, vid_sec: 5)`: `new` reads `config["domain"]` off a nil
/// config when Kaltura isn't configured.
async fn kaltura_thumbnail_url(req: &GqlRequest, media_id: &str) -> Result<String, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(config) = crate::routes::files::kaltura_config(pool).await? else {
        return Err(Fallback::raised("NoMethodError", "undefined method '[]' for nil".into()));
    };
    let entry: String = media_id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
    Ok(format!(
        "https://{}/p/{}/thumbnail/entry_id/{entry}/width/140/height/100/bgcolor/ffffff/type/2/vid_sec/5",
        config.interp("resource_domain")?,
        config.interp("partner_id")?,
    ))
}

/// ModuleItemType#content returns the tag itself for nil/zero IDs. Only
/// external links, external tools and subheaders resolve that way. Other
/// tags must name a polymorphic association for the association loader.
pub(super) async fn module_content_error(req: &GqlRequest, tag: &mdb::ContentTagRow) -> Fallback {
    let kind = tag.content_type.as_deref().unwrap_or_default();
    if tag.content_id.is_some_and(|id| id != 0) {
        return Fallback::raised("NameError", format!("uninitialized constant {kind}"));
    }
    let pool = req.call.ctx.app.db.default_pool();
    let raw = match gmdb::module_tag_attributes(pool, tag.id).await {
        Ok(raw) => raw,
        Err(e) => return db_err(e),
    };
    let attrs = match serde_json::from_str::<Map<String, Value>>(&raw) {
        Ok(attrs) => attrs,
        Err(e) => return db_err(e),
    };
    let fields = attrs.iter().map(|(key, value)| {
        let inspected = match value {
            Value::Null => "nil".to_owned(),
            Value::String(_) if key == "created_at" || key == "updated_at" => {
                let time = if key == "created_at" { tag.created_at } else { tag.updated_at };
                format!("\"{} +0000\"", time.format("%Y-%m-%d %H:%M:%S%.9f"))
            }
            Value::String(text) => crate::api::raised::ruby_inspect_str(text),
            _ => value.to_string(),
        };
        format!("{key}: {inspected}")
    }).collect::<Vec<_>>().join(", ");
    Fallback::raised("Interfaces::ModuleItemInterface::UnresolvedTypeError", format!(
        "The value from \"content\" on \"ModuleItem\" could not be resolved to \"ModuleItemInterface\". \
         (Received: `nil`, Expected: [File, ExternalTool, Discussion, Quiz, Page, PeerReviewSubAssignment, Assignment, ExternalUrl, ModuleExternalTool, SubHeader]) \
         Make sure you have defined a `resolve_type` proc on your schema and that value `#<ContentTag {fields}>` \
         gets resolved to a valid type. You may need to add your type to `orphan_types` if it implements an \
         interface but isn't a return type of any other field."
    ))
}

pub(super) struct ModuleCheckpoint {
    pub row: canvas_db::graphql_grading::CheckpointRow,
    due_at: Option<crate::time_parse::WideTime>,
}

/// Both module item documents request the ordered checkpoint list with
/// applyOverrides: true, including for instructors. Only the teacher
/// document additionally selects assignedToDates.
pub(super) async fn module_checkpoints(
    req: &GqlRequest,
    facts: &mut canvas_policy::facts::Facts,
    parent_ids: &[i64],
) -> Result<Vec<ModuleCheckpoint>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let rows = canvas_db::graphql_grading::checkpoints_for_assignments(pool, parent_ids)
        .await.map_err(db_err)?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let scope = CourseworkScope {
        assignments: rows.iter().map(|cp| cp.id).collect(),
        ..Default::default()
    };
    coursework_facts::load(pool, facts, &scope).await.map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let dates = flags.settle(&env, |f| {
        let p = Policy::new(facts, f, now);
        rows.iter().map(|row| {
            facts.coursework.assignments.get(&row.id)
                .map_or(row.due_at.map(Into::into), |a| p.assignment_overridden_dates(a, req.viewer_id().map(UserId)).2)
        }).collect::<Vec<_>>()
    }).await.map_err(db_err)?;
    Ok(rows.into_iter().zip(dates).map(|(row, due_at)| ModuleCheckpoint { row, due_at }).collect())
}

pub(super) fn checkpoint_fields(cp: &ModuleCheckpoint) -> Value {
    json!({"dueAt": opt_iso8601(cp.due_at), "name": cp.row.title, "tag": cp.row.sub_assignment_tag})
}

/// ModuleItemsVisibleLoader calls ContextModule#content_tags_visible_to
/// before pagination and before filtering completion requirements.
pub(super) async fn visible_module_tags(
    req: &GqlRequest,
    facts: &canvas_policy::facts::Facts,
    course_id: i64,
    module_ids: &[i64],
    is_admin: bool,
) -> Result<Vec<mdb::ContentTagRow>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let mut tags = mdb::context_module_tags_for_modules(pool, module_ids, is_admin)
        .await.map_err(db_err)?;
    if !is_admin && req.viewer_id().is_some()
        && let Some(users) = da_filter_user_ids(req, facts, course_id).await?
    {
        crate::routes::modules::progression::filter_tags_for_da(pool, course_id, &users, &mut tags, false).await?;
    }
    Ok(tags)
}

pub(super) async fn observed_module_student(req: &GqlRequest, course_id: i64) -> Result<Option<i64>, Fallback> {
    let Some(viewer) = req.viewer_id() else { return Ok(None) };
    let students = canvas_db::graphql_dashboard::observed_students_in_courses(
        req.call.ctx.app.db.default_pool(), viewer, &[course_id],
    ).await.map_err(db_err)?;
    let ids: Vec<i64> = students.into_iter().map(|(_, id)| id).collect();
    Ok(super::helpers::selected_observed_student(req.cookie_header.as_deref(), viewer, &ids))
}

// ============================================================================
// 11. GetModuleItemTitlesQuery
// ============================================================================

pub(super) async fn readable_module(
    req: &GqlRequest,
    mod_id: i64,
) -> Result<Option<(gdb::ModuleRow, canvas_policy::facts::Facts, bool)>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(cm) = gdb::find_module(pool, mod_id)
        .await
        .map_err(db_err)?
    else {
        return Err(super::helpers::missing_module());
    };
    if cm.context_type != "Course" || cm.workflow_state == "deleted" {
        return Ok(None);
    }

    // Authorize `ContextModule#grants_right?(user, :read)` via `canvas_policy::modules_facts`.
    let viewer_uid = req.viewer_id().map(UserId);
    let scope = GroupScope {
        users: viewer_uid.into_iter().collect(),
        courses: vec![CourseId(cm.context_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(db_err)?;
    modules_facts::load_into(pool, &mut facts, &[cm.id], &[])
        .await
        .map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let (can_read, is_admin) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let r = facts
                .modules
                .context_modules
                .get(&cm.id)
                .is_some_and(|m| p.grants(m, viewer_uid, "read"));
            let a = facts
                .courses
                .get(&CourseId(cm.context_id))
                .is_some_and(|c| p.grants(c, viewer_uid, "read_as_admin"));
            (r, a)
        })
        .await
        .map_err(db_err)?;
    Ok(can_read.then_some((cm, facts, is_admin)))
}

async fn get_module_item_titles(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "moduleId") else {
        return required_variable(req, "moduleId");
    };
    let mod_id = super::helpers::node_row_id(req, &raw_id, "Module", super::helpers::missing_module).await?;
    let pool = req.call.ctx.app.db.default_pool();
    let Some((cm, facts, is_admin)) = readable_module(req, mod_id).await? else {
        return null_legacy_node(req, "legacyNode");
    };
    let tags = visible_module_tags(req, &facts, cm.context_id, &[cm.id], is_admin).await?;
    // `first: 1000` is capped at `DEFAULT_MAX_PAGE_SIZE` (100) by `CanvasSchema`.
    let page = paginate_connection(&tags, Some(1000), None, None, None, DEFAULT_MAX_PAGE_SIZE);

    let assignment_ids: Vec<i64> = page
        .edges
        .iter()
        .filter_map(|(_, t)| {
            (t.content_type.as_deref() == Some("Assignment"))
                .then_some(t.content_id)
                .flatten()
        })
        .collect();
    let new_quiz_map: HashMap<i64, bool> = gdb::assignment_new_quiz_flags(pool, &assignment_ids)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|r| {
            let is_new_quiz =
                r.quiz_lti && r.submission_types.as_deref() == Some("external_tool");
            (r.id, is_new_quiz)
        })
        .collect();

    let mut edges = Vec::with_capacity(page.edges.len());
    for (_, t) in page.edges {
        let content_val = match t.content_type.as_deref() {
            Some("Assignment") => {
                let mut cm_obj = Map::new();
                cm_obj.insert("type".into(), Value::String("Assignment".into()));
                let is_nq = t
                    .content_id
                    .and_then(|cid| new_quiz_map.get(&cid).copied())
                    .unwrap_or(false);
                cm_obj.insert("isNewQuiz".into(), Value::Bool(is_nq));
                Value::Object(cm_obj)
            }
            Some("DiscussionTopic") => json!({"type": "Discussion"}),
            Some("Attachment") => json!({"type": "File"}),
            Some("WikiPage") => json!({"type": "Page"}),
            Some("Quizzes::Quiz") => json!({"type": "Quiz"}),
            Some("ContextModuleSubHeader") => json!({"type": "SubHeader"}),
            Some("ExternalUrl") => json!({"type": "ExternalUrl"}),
            Some("ContextExternalTool") => {
                if t.content_id.unwrap_or(0) == 0 {
                    json!({"type": "ModuleExternalTool"})
                } else {
                    json!({"type": "ExternalTool"})
                }
            }
            _ => Value::Null,
        };

        let mut n = Map::new();
        n.insert("_id".into(), Value::String(t.id.to_string()));
        n.insert(
            "id".into(),
            Value::String(encode_relay_id("ModuleItem", t.id)),
        );
        n.insert(
            "title".into(),
            t.title.clone().map(Value::String).unwrap_or(Value::Null),
        );
        n.insert("content".into(), content_val);

        let mut e = Map::new();
        e.insert("node".into(), Value::Object(n));
        edges.push(Value::Object(e));
    }

    let mut conn = Map::new();
    conn.insert("edges".into(), Value::Array(edges));
    let mut node = Map::new();
    node.insert("moduleItemsConnection".into(), Value::Object(conn));
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 12. ReorderModuleItems mutation
// ============================================================================

async fn reorder_module_items(req: &GqlRequest) -> Outcome {
    let Some(Value::Object(input)) = req.variables.get("input") else {
        return required_variable(req, "input");
    };
    // `courseId: ID!`, `moduleId: ID!`, `itemIds: [ID!]!`, already coerced
    let (Some(raw_course_id), Some(raw_module_id)) = (var_id(input, "courseId"), var_id(input, "moduleId")) else {
        return required_variable(req, "input");
    };
    let raw_item_ids = super::helpers::list_items(input.get("itemIds"));
    let raw_old_module_id = var_id(input, "oldModuleId");
    let target_position = var_i64(input, "targetPosition").map(|n| n as i32);

    let course_id = match parse_relay_or_legacy_id(&raw_course_id, "Course") {
        Ok(id) => id,
        Err(msg) => return Ok(reorder_exec_error(req, &msg)),
    };
    let module_id = match parse_relay_or_legacy_id(&raw_module_id, "ContextModule") {
        Ok(id) => id,
        Err(msg) => return Ok(reorder_exec_error(req, &msg)),
    };
    let old_module_id = match raw_old_module_id {
        Some(ref s) if !s.is_empty() => match parse_relay_or_legacy_id(s, "ContextModule") {
            Ok(id) => Some(id),
            Err(msg) => return Ok(reorder_exec_error(req, &msg)),
        },
        _ => None,
    };
    let mut item_ids = Vec::with_capacity(raw_item_ids.len());
    for v in raw_item_ids {
        let s = super::helpers::id_text(v);
        match parse_relay_or_legacy_id(&s, "ContentTag") {
            Ok(id) => item_ids.push(id),
            Err(msg) => return Ok(reorder_exec_error(req, &msg)),
        }
    }

    let pool = req.call.ctx.app.db.default_pool();
    let Some(course) = gdb::find_course(pool, course_id)
        .await
        .map_err(db_err)?
    else {
        return Ok(reorder_exec_error(req, "not found"));
    };
    let Some(target_mod) = gdb::find_module(pool, module_id)
        .await
        .map_err(db_err)?
        .filter(|m| m.context_type == "Course" && m.context_id == course.id)
    else {
        return Ok(reorder_exec_error(req, "not found"));
    };
    let source_mod = match old_module_id {
        Some(oid) if oid != target_mod.id => {
            let Some(m) = gdb::find_module(pool, oid)
                .await
                .map_err(db_err)?
                .filter(|m| m.context_type == "Course" && m.context_id == course.id)
            else {
                return Ok(reorder_exec_error(req, "not found"));
            };
            m
        }
        _ => target_mod.clone(),
    };

    // Authorization: `verify_authorized_action!(target_module, :update)` and source_module
    let mut mod_ids = vec![target_mod.id];
    if source_mod.id != target_mod.id {
        mod_ids.push(source_mod.id);
    }
    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(db_err)?;
    modules_facts::load_into(pool, &mut facts, &mod_ids, &[])
        .await
        .map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let authorized = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            mod_ids.iter().all(|&mid| {
                facts
                    .modules
                    .context_modules
                    .get(&mid)
                    .is_some_and(|m| p.grants(m, Some(UserId(req.user_id)), "update"))
            })
        })
        .await
        .map_err(db_err)?;
    if !authorized {
        return Ok(reorder_exec_error(req, "not found"));
    }

    let mut tx = pool
        .begin()
        .await
        .map_err(db_err)?;
    let items = gdb::tags_by_ids_in_course(&mut tx, course.id, &item_ids)
        .await
        .map_err(db_err)?;
    if items.len() != item_ids.len() {
        let _ = tx.rollback().await;
        return Ok(reorder_validation_error(req, "One or more items not found"));
    }
    if items
        .iter()
        .any(|t| t.context_module_id != Some(source_mod.id))
    {
        let _ = tx.rollback().await;
        return Ok(reorder_validation_error(
            req,
            "Items do not belong to source module",
        ));
    }

    let by_id: HashMap<i64, gdb::ModuleTagRow> = items.into_iter().map(|t| (t.id, t)).collect();
    let mut touched_ids = vec![target_mod.id];
    for (index, &iid) in item_ids.iter().enumerate() {
        let item = &by_id[&iid];
        let old_mid = item.context_module_id.unwrap_or(source_mod.id);
        let item_pos = item.position.unwrap_or(0);
        let mut position = if target_position == Some(1) && index == 0 {
            0
        } else if let Some(tp) = target_position {
            tp + (index as i32)
        } else {
            (index as i32) + 1
        };

        let should_bump = if source_mod.id == target_mod.id {
            item_pos > position || target_position.is_some_and(|tp| item_pos < tp)
        } else {
            true
        };
        if should_bump {
            gdb::bump_module_tag_positions(&mut tx, target_mod.id, position)
                .await
                .map_err(db_err)?;
        } else if let Some(tp) = target_position {
            if item_pos < tp {
                let max_pos = gdb::max_active_module_tag_position(&mut tx, target_mod.id)
                    .await
                    .map_err(db_err)?;
                if tp < max_pos {
                    position -= 1;
                }
            }
        }
        // `item.update!` writes only the attributes that differ from the
        // row as loaded, before any bump above
        if item.context_module_id != Some(target_mod.id) || item.position != Some(position) {
            gdb::update_tag_module_and_position(&mut tx, item.id, target_mod.id, position, now)
                .await
                .map_err(crate::api::Fallback::after_write)?;
        }
        if old_mid != target_mod.id && !touched_ids.contains(&old_mid) {
            touched_ids.push(old_mid);
        }
    }

    for &mid in &touched_ids {
        gdb::reindex_module_tags(&mut tx, mid, now)
            .await
            .map_err(crate::api::Fallback::after_write)?;
    }
    // skip_touch suppresses the per-item callback. Rails runs it once
    // for every affected asset, including moves within the same module.
    let mut assets = std::collections::BTreeMap::<_, Vec<i64>>::new();
    for item in by_id.values() {
        if let (Some(kind), Some(id)) = (item.content_type.as_deref(), item.content_id)
            && let Some(table) = crate::routes::modules::asset_table(kind)
        {
            assets.entry(table).or_default().push(id);
        }
    }
    for (table, mut ids) in assets {
        ids.sort_unstable();
        ids.dedup();
        for batch in ids.chunks(1000) {
            mdb::mark_could_be_locked_conn(&mut tx, table, batch)
                .await.map_err(Fallback::after_write)?;
        }
    }
    gdb::touch_context_modules(&mut tx, &touched_ids, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    gdb::touch_course(&mut tx, course.id, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    tx.commit()
        .await
        .map_err(crate::api::Fallback::after_write)?;

    let target_tags = gdb::module_content_tags(pool, &[target_mod.id])
        .await
        .map_err(crate::api::Fallback::after_write)?;
    let target_val = serialize_reorder_module(&target_mod, &target_tags);
    let old_val = if source_mod.id == target_mod.id {
        Value::Null
    } else {
        let old_tags = gdb::module_content_tags(pool, &[source_mod.id])
            .await
            .map_err(crate::api::Fallback::after_write)?;
        serialize_reorder_module(&source_mod, &old_tags)
    };

    let mut payload = Map::new();
    payload.insert("module".into(), target_val);
    payload.insert("oldModule".into(), old_val);
    payload.insert("errors".into(), Value::Null);

    let mut data = Map::new();
    data.insert("reorderModuleItems".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

fn serialize_reorder_module(m: &gdb::ModuleRow, tags: &[gdb::ModuleTagRow]) -> Value {
    let items: Vec<Value> = tags
        .iter()
        .map(|t| {
            let mut tm = Map::new();
            tm.insert(
                "id".into(),
                Value::String(encode_relay_id("ModuleItem", t.id)),
            );
            tm.insert(
                "title".into(),
                t.title.clone().map(Value::String).unwrap_or(Value::Null),
            );
            tm.insert(
                "position".into(),
                t.position
                    .map(|p| Value::Number(p.into()))
                    .unwrap_or(Value::Null),
            );
            Value::Object(tm)
        })
        .collect();
    let mut mm = Map::new();
    mm.insert("id".into(), Value::String(encode_relay_id("Module", m.id)));
    mm.insert(
        "name".into(),
        m.name.clone().map(Value::String).unwrap_or(Value::Null),
    );
    mm.insert("moduleItems".into(), Value::Array(items));
    Value::Object(mm)
}

fn field_location(query: &str, needle: &str) -> (usize, usize) {
    if let Some(byte_idx) = query.find(needle) {
        let prefix = &query[..byte_idx];
        let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
        let col = match prefix.rfind('\n') {
            Some(nl) => prefix[nl + 1..].chars().count() + 1,
            None => prefix.chars().count() + 1,
        };
        (line, col)
    } else {
        (2, 5)
    }
}

fn reorder_exec_error(req: &GqlRequest, msg: &str) -> axum::response::Response {
    let mut data = Map::new();
    data.insert("reorderModuleItems".into(), Value::Null);
    let (line, col) = field_location(&req.raw_query, "reorderModuleItems");
    req.call.json(execution_error_response(
        msg,
        line,
        col,
        &["reorderModuleItems"],
        data,
    ))
}

fn reorder_validation_error(req: &GqlRequest, msg: &str) -> axum::response::Response {
    let mut err = Map::new();
    err.insert("attribute".into(), Value::String("message".into()));
    err.insert("message".into(), Value::String(msg.to_string()));
    let mut payload = Map::new();
    payload.insert("module".into(), Value::Null);
    payload.insert("oldModule".into(), Value::Null);
    payload.insert("errors".into(), Value::Array(vec![Value::Object(err)]));
    let mut data = Map::new();
    data.insert("reorderModuleItems".into(), Value::Object(payload));
    req.call.json(data_response(data))
}

// ============================================================================
// 13. GetModuleItemsQuery (teacher module items — full Wave 5 port)
// ============================================================================

fn parse_restrictions_map(raw: Option<&str>) -> HashMap<String, bool> {
    let mut out = HashMap::new();
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return out;
    };
    let Ok(doc) = yaml::decode(s) else {
        return out;
    };
    let entries = match &doc {
        YVal::Hash(e) | YVal::HashWithIndifferentAccess(e) => e.as_slice(),
        _ => return out,
    };
    for (k, v) in entries {
        let key = match k {
            YVal::Symbol(s) | YVal::Str(s) => s.clone(),
            _ => continue,
        };
        if let YVal::Bool(b) = v {
            out.insert(key, *b);
        }
    }
    out
}

pub(super) fn restrictions_has_any_lock(raw: Option<&str>) -> bool {
    parse_restrictions_map(raw).values().any(|&v| v)
}

pub(super) fn serialize_restrictions_json(raw: Option<&str>) -> Value {
    let map = parse_restrictions_map(raw);
    let mut obj = Map::new();
    let get = |k: &str| map.get(k).copied().map(Value::Bool).unwrap_or(Value::Null);
    obj.insert("content".into(), get("content"));
    obj.insert("points".into(), get("points"));
    obj.insert("availabilityDates".into(), get("availability_dates"));
    obj.insert("settings".into(), get("settings"));
    obj.insert("dueDates".into(), get("due_dates"));
    obj.insert("all".into(), get("all"));
    Value::Object(obj)
}

fn teacher_sub_is_missing(s: &gmdb::TeacherModuleSubmissionRow, now: NaiveDateTime) -> bool {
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
    let types: Vec<&str> = st
        .split(',')
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .collect();
    !types.is_empty()
        && !types
            .iter()
            .all(|x| matches!(*x, "none" | "not_graded" | "on_paper"))
}

fn build_teacher_subs_conn(
    subs: Option<&Vec<gmdb::TeacherModuleSubmissionRow>>,
    now: NaiveDateTime,
) -> Value {
    let slice: &[gmdb::TeacherModuleSubmissionRow] = subs.map(Vec::as_slice).unwrap_or(&[]);
    let page = paginate_connection(slice, None, None, None, None, DEFAULT_MAX_PAGE_SIZE);
    let nodes: Vec<Value> = page
        .edges
        .into_iter()
        .map(|(_, s)| {
            let mut m = Map::new();
            m.insert("_id".into(), Value::String(s.id.to_string()));
            m.insert("cachedDueDate".into(), opt_iso8601(s.cached_due_date));
            m.insert("missing".into(), Value::Bool(teacher_sub_is_missing(s, now)));
            Value::Object(m)
        })
        .collect();
    let mut sc = Map::new();
    sc.insert("nodes".into(), Value::Array(nodes));
    Value::Object(sc)
}

/// Filter active overrides for a learning object matching
/// `AssignmentOverrideApplicator.overrides_for_assignment_and_user` for a full-visibility admin.
fn admin_overrides_for_object<'a>(
    direct: &[&'a gmdb::ActiveOverrideRow],
    module_ids: &[i64],
    module_overrides: &HashMap<i64, Vec<&'a gmdb::ActiveOverrideRow>>,
    visible_adhoc_students: &HashMap<i64, Vec<i64>>,
    has_conditional_release: bool,
) -> Vec<&'a gmdb::ActiveOverrideRow> {
    let mut non_adhoc = Vec::new();
    let mut adhoc = Vec::new();
    let mut seen_ids = HashSet::new();

    let mut push_ov = |ov: &'a gmdb::ActiveOverrideRow| {
        if !seen_ids.insert(ov.id) {
            return;
        }
        if !has_conditional_release && ov.set_type.as_deref() == Some("Noop") {
            return;
        }
        if ov.set_type.as_deref() == Some("ADHOC") {
            if visible_adhoc_students
                .get(&ov.id)
                .is_some_and(|v| !v.is_empty())
            {
                adhoc.push(ov);
            }
        } else {
            non_adhoc.push(ov);
        }
    };

    for &ov in direct {
        push_ov(ov);
    }
    for mid in module_ids {
        if let Some(ovs) = module_overrides.get(mid) {
            for &ov in ovs {
                push_ov(ov);
            }
        }
    }

    non_adhoc.extend(adhoc);
    non_adhoc
}

fn build_assignment_overrides_conn(
    projected: bool,
    overrides: &[&gmdb::ActiveOverrideRow],
    all_adhoc_students: &HashMap<i64, Vec<i64>>,
) -> Value {
    let page = paginate_connection(
        overrides,
        Some(100),
        None,
        None,
        None,
        DEFAULT_MAX_PAGE_SIZE,
    );
    let edges: Vec<Value> = page
        .edges
        .into_iter()
        .map(|(idx, ov)| {
            let set_val = match ov.set_type.as_deref() {
                Some("ADHOC") => {
                    let students: Vec<Value> = all_adhoc_students
                        .get(&ov.id)
                        .map(|ids| {
                            ids.iter()
                                .map(|&uid| {
                                    let mut um = Map::new();
                                    um.insert(
                                        "id".into(),
                                        Value::String(encode_relay_id("User", uid)),
                                    );
                                    Value::Object(um)
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let mut sm = Map::new();
                    sm.insert("students".into(), Value::Array(students));
                    Value::Object(sm)
                }
                Some("Course") => match ov.set_id {
                    Some(cid) => {
                        let mut sm = Map::new();
                        sm.insert(
                            "courseId".into(),
                            Value::String(encode_relay_id("Course", cid)),
                        );
                        Value::Object(sm)
                    }
                    None => Value::Null,
                },
                Some("Group") => match ov.set_id {
                    Some(gid) => {
                        let mut sm = Map::new();
                        sm.insert(
                            "groupId".into(),
                            Value::String(encode_relay_id("Group", gid)),
                        );
                        Value::Object(sm)
                    }
                    None => Value::Null,
                },
                Some("CourseSection") => match ov.set_id {
                    Some(sid) => {
                        let mut sm = Map::new();
                        sm.insert(
                            "sectionId".into(),
                            Value::String(encode_relay_id("Section", sid)),
                        );
                        Value::Object(sm)
                    }
                    None => Value::Null,
                },
                Some("Noop") if projected => json!({"__typename":"Noop"}),
                Some("Noop") => Value::Object(Map::new()),
                _ => Value::Null,
            };

            let mut node = Map::new();
            node.insert("_id".into(), Value::String(ov.id.to_string()));
            node.insert("dueAt".into(), opt_iso8601(ov.due_at));
            node.insert("lockAt".into(), opt_iso8601(ov.lock_at));
            node.insert("unlockAt".into(), opt_iso8601(ov.unlock_at));
            node.insert("set".into(), set_val);

            let mut edge = Map::new();
            edge.insert("cursor".into(), Value::String(encode_cursor(idx)));
            edge.insert("node".into(), Value::Object(node));
            Value::Object(edge)
        })
        .collect();
    let mut conn = Map::new();
    conn.insert("edges".into(), Value::Array(edges));
    Value::Object(conn)
}

#[derive(Clone)]
struct DateEntry {
    id: Option<i64>,
    due_at: Option<NaiveDateTime>,
    unlock_at: Option<NaiveDateTime>,
    lock_at: Option<NaiveDateTime>,
    title: Option<String>,
    base: Option<bool>,
    set_type: Option<String>,
    set_id: Option<i64>,
    context_module_id: Option<i64>,
    unassign_item: bool,
}

/// Exact port of `DatesOverridable#dates_hash_visible_to` for a full-visibility admin.
#[allow(clippy::too_many_arguments)]
fn build_assigned_to_dates(
    direct_overrides: &[&gmdb::ActiveOverrideRow],
    filtered_overrides: &[&gmdb::ActiveOverrideRow],
    module_ids: &[i64],
    modules_with_overrides: &HashSet<i64>,
    only_visible_to_overrides: bool,
    base_due_at: Option<NaiveDateTime>,
    base_unlock_at: Option<NaiveDateTime>,
    base_lock_at: Option<NaiveDateTime>,
    visible_adhoc_students: &HashMap<i64, Vec<i64>>,
    active_sections_count: i64,
) -> Value {
    let has_course_override = direct_overrides
        .iter()
        .any(|ov| ov.set_type.as_deref() == Some("Course"));
    let modules_without_overrides = module_ids
        .iter()
        .any(|mid| !modules_with_overrides.contains(mid));
    let visible_to_everyone = has_course_override
        || (!only_visible_to_overrides && (module_ids.is_empty() || modules_without_overrides));

    let mut all_dates: Vec<DateEntry> = filtered_overrides
        .iter()
        .map(|ov| DateEntry {
            id: Some(ov.id),
            due_at: ov.due_at,
            unlock_at: ov.unlock_at,
            lock_at: ov.lock_at,
            title: Some(ov.title.clone()),
            base: None,
            set_type: ov.set_type.clone(),
            set_id: ov.set_id,
            context_module_id: ov.context_module_id,
            unassign_item: ov.unassign_item,
        })
        .collect();

    if visible_to_everyone {
        all_dates.push(DateEntry {
            id: None,
            due_at: base_due_at,
            unlock_at: base_unlock_at,
            lock_at: base_lock_at,
            title: None,
            base: Some(true),
            set_type: None,
            set_id: None,
            context_module_id: None,
            unassign_item: false,
        });
    }

    // `get_overridden_assignees` when any override is a module override
    let has_mod_override = filtered_overrides
        .iter()
        .any(|ov| ov.context_module_id.is_some());
    let mut dup_sections = HashSet::new();
    let mut dup_groups = HashSet::new();
    let mut dup_students = HashSet::new();
    if has_mod_override {
        let mut sec_counts: HashMap<i64, usize> = HashMap::new();
        let mut grp_counts: HashMap<i64, usize> = HashMap::new();
        let mut stu_counts: HashMap<i64, usize> = HashMap::new();
        for ov in filtered_overrides {
            match ov.set_type.as_deref() {
                Some("CourseSection") => {
                    if let Some(sid) = ov.set_id {
                        *sec_counts.entry(sid).or_insert(0) += 1;
                    }
                }
                Some("Group") => {
                    if let Some(gid) = ov.set_id {
                        *grp_counts.entry(gid).or_insert(0) += 1;
                    }
                }
                Some("ADHOC") => {
                    if let Some(sids) = visible_adhoc_students.get(&ov.id) {
                        for &uid in sids {
                            *stu_counts.entry(uid).or_insert(0) += 1;
                        }
                    }
                }
                _ => {}
            }
        }
        dup_sections = sec_counts
            .into_iter()
            .filter(|(_, c)| *c > 1)
            .map(|(id, _)| id)
            .collect();
        dup_groups = grp_counts
            .into_iter()
            .filter(|(_, c)| *c > 1)
            .map(|(id, _)| id)
            .collect();
        dup_students = stu_counts
            .into_iter()
            .filter(|(_, c)| *c > 1)
            .map(|(id, _)| id)
            .collect();
    }

    let mut everyone_overrides: Vec<DateEntry> = Vec::new();
    let mut section_override_ids: Vec<Option<i64>> = Vec::new();
    let mut result: Vec<DateEntry> = Vec::new();

    for mut o in all_dates {
        if o.unassign_item {
            continue;
        }
        if o.context_module_id.is_some() {
            match o.set_type.as_deref() {
                Some("CourseSection") => {
                    if o.set_id.is_some_and(|sid| dup_sections.contains(&sid)) {
                        continue;
                    }
                }
                Some("Group") => {
                    if o.set_id.is_some_and(|gid| dup_groups.contains(&gid)) {
                        continue;
                    }
                }
                Some("ADHOC") => {
                    if let Some(ov_id) = o.id {
                        let mut sids: Vec<i64> = visible_adhoc_students
                            .get(&ov_id)
                            .cloned()
                            .unwrap_or_default();
                        if !dup_students.is_empty() {
                            sids.retain(|uid| !dup_students.contains(uid));
                            if sids.is_empty() {
                                continue;
                            }
                        }
                        if !sids.is_empty() {
                            o.title = Some(format!("{} students", sids.len()));
                        }
                    }
                }
                _ => {}
            }
        }

        if o.set_type.as_deref() == Some("CourseSection") {
            section_override_ids.push(o.set_id);
        }

        if o.set_type.as_deref() == Some("Course") || o.base == Some(true) {
            everyone_overrides.push(o);
            continue;
        }

        result.push(o);
    }

    let include_everyone = if active_sections_count > 0 {
        !everyone_overrides.is_empty()
            && (section_override_ids.len() as i64) != active_sections_count
    } else {
        !everyone_overrides.is_empty()
    };

    if include_everyone {
        if everyone_overrides.len() > 1 {
            everyone_overrides.retain(|o| o.base != Some(true));
        }
        if let Some(mut ev) = everyone_overrides.into_iter().next() {
            ev.title = Some(if result.is_empty() {
                "Everyone".to_string()
            } else {
                "Everyone else".to_string()
            });
            result.push(ev);
        }
    }

    result.sort_by(|a, b| match (a.due_at, b.due_at) {
        (Some(da), Some(db)) => da.cmp(&db),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });

    Value::Array(
        result
            .into_iter()
            .map(|d| {
                let mut m = Map::new();
                m.insert(
                    "id".into(),
                    d.id.map(|id| Value::String(id.to_string()))
                        .unwrap_or(Value::Null),
                );
                m.insert("dueAt".into(), opt_iso8601(d.due_at));
                m.insert("unlockAt".into(), opt_iso8601(d.unlock_at));
                m.insert("lockAt".into(), opt_iso8601(d.lock_at));
                m.insert(
                    "title".into(),
                    d.title.map(Value::String).unwrap_or(Value::Null),
                );
                m.insert("base".into(), d.base.map(Value::Bool).unwrap_or(Value::Null));
                let set_val = if d.set_id.is_some() || d.set_type.is_some() {
                    let mut sm = Map::new();
                    sm.insert(
                        "id".into(),
                        d.set_id
                            .map(|id| Value::String(id.to_string()))
                            .unwrap_or(Value::Null),
                    );
                    sm.insert(
                        "type".into(),
                        d.set_type.map(Value::String).unwrap_or(Value::Null),
                    );
                    Value::Object(sm)
                } else {
                    Value::Null
                };
                m.insert("set".into(), set_val);
                Value::Object(m)
            })
            .collect(),
    )
}

async fn get_module_items(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "moduleId") else {
        return required_variable(req, "moduleId");
    };
    let mod_id = super::helpers::node_row_id(req, &raw_id, "Module", super::helpers::missing_module).await?;
    let pool = req.call.ctx.app.db.default_pool();
    let Some(cm) = gdb::find_module(pool, mod_id)
        .await
        .map_err(db_err)?
    else {
        return Err(super::helpers::missing_module());
    };
    if cm.context_type != "Course" || cm.workflow_state == "deleted" {
        return null_legacy_node(req, "legacyNode");
    }
    let Some(course) = gdb::find_course(pool, cm.context_id)
        .await
        .map_err(db_err)?
    else {
        return null_legacy_node(req, "legacyNode");
    };

    let viewer_uid = req.viewer_id().map(UserId);
    let scope = GroupScope {
        users: viewer_uid.into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(db_err)?;
    modules_facts::load_into(pool, &mut facts, &[cm.id], &[])
        .await
        .map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let (
        can_read,
        is_admin,
        can_manage_assignments_edit,
        can_manage_wiki_update,
        can_moderate_forum,
        can_manage_or_view_grades,
        can_read_roster,
        can_read_grades,
    ) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let r = facts
                .modules
                .context_modules
                .get(&cm.id)
                .is_some_and(|m| p.grants(m, viewer_uid, "read"));
            let c = facts.courses.get(&CourseId(course.id));
            let a = c.is_some_and(|c| p.grants(c, viewer_uid, "read_as_admin"));
            let mae = c.is_some_and(|c| p.grants(c, viewer_uid, "manage_assignments_edit"));
            let mwu = c.is_some_and(|c| p.grants(c, viewer_uid, "manage_wiki_update"));
            let mf = c.is_some_and(|c| p.grants(c, viewer_uid, "moderate_forum"));
            let mg = c.is_some_and(|c| {
                p.grants(c, viewer_uid, "manage_grades")
                    || p.grants(c, viewer_uid, "view_all_grades")
            });
            let rr = c.is_some_and(|c| p.grants(c, viewer_uid, "read_roster"));
            let rg = c.is_some_and(|c| p.grants(c, viewer_uid, "read_grades"));
            (r, a, mae, mwu, mf, mg, rr, rg)
        })
        .await
        .map_err(db_err)?;
    if !can_read {
        return null_legacy_node(req, "legacyNode");
    }
    let tags = visible_module_tags(req, &facts, cm.context_id, &[cm.id], is_admin).await?;
    let first = var_i64(&req.variables, "first");
    let cursor = var_str(&req.variables, "cursor");
    let page = paginate_connection(&tags, first, cursor, None, None, DEFAULT_MAX_PAGE_SIZE);

    let mut asgn_ids = vec![];
    let mut page_ids = vec![];
    let mut disc_ids = vec![];
    let mut quiz_ids = vec![];
    let mut file_ids = vec![];
    let mut ext_tool_ids = vec![];
    let mut bp_valid_tag_ids = vec![];
    for (_, t) in &page.edges {
        match t.content_type.as_deref() {
            Some("Assignment") => {
                bp_valid_tag_ids.push(t.id);
                if let Some(cid) = t.content_id {
                    asgn_ids.push(cid);
                }
            }
            Some("WikiPage") => {
                bp_valid_tag_ids.push(t.id);
                if let Some(cid) = t.content_id {
                    page_ids.push(cid);
                }
            }
            Some("DiscussionTopic") => {
                bp_valid_tag_ids.push(t.id);
                if let Some(cid) = t.content_id {
                    disc_ids.push(cid);
                }
            }
            Some("Quizzes::Quiz") => {
                bp_valid_tag_ids.push(t.id);
                if let Some(cid) = t.content_id {
                    quiz_ids.push(cid);
                }
            }
            Some("Attachment") => {
                bp_valid_tag_ids.push(t.id);
                if let Some(cid) = t.content_id {
                    file_ids.push(cid);
                }
            }
            Some("ContextExternalTool") => {
                if let Some(cid) = t.content_id {
                    if cid != 0 {
                        ext_tool_ids.push(cid);
                    }
                }
            }
            Some("ContextModuleSubHeader") | Some("ExternalUrl") => {}
            _ => return Err(module_content_error(req, t).await),
        }
    }

    // Load items in batches
    let wpages: HashMap<i64, gmdb::RichModuleItemPageRow> =
        gmdb::rich_module_item_pages(pool, &page_ids)
            .await
            .map_err(db_err)?
            .into_iter()
            .map(|r| (r.id, r))
            .collect();
    let discs: HashMap<i64, gmdb::RichModuleItemDiscussionRow> =
        gmdb::rich_module_item_discussions(pool, &disc_ids)
            .await
            .map_err(db_err)?
            .into_iter()
            .map(|r| (r.id, r))
            .collect();
    let quizzes: HashMap<i64, gmdb::RichModuleItemQuizRow> =
        gmdb::rich_module_item_quizzes(pool, &quiz_ids)
            .await
            .map_err(db_err)?
            .into_iter()
            .map(|r| (r.id, r))
            .collect();
    let files: HashMap<i64, gmdb::ModuleItemFileRow> = gmdb::module_item_files(pool, &file_ids)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|r| (r.id, r))
        .collect();
    let existing_ext_tools: HashSet<i64> = gmdb::existing_external_tool_ids(pool, &ext_tool_ids)
        .await
        .map_err(db_err)?
        .into_iter()
        .collect();

    // Also load linked assignments for graded discussions so we can render
    // `discussion.assignment`, `discussion.assignedToDates`, `discussion.submissionsConnection`.
    let mut all_asgn_ids = asgn_ids.clone();
    for d in discs.values() {
        if let Some(aid) = d.assignment_id {
            if !all_asgn_ids.contains(&aid) {
                all_asgn_ids.push(aid);
            }
        }
    }
    let asgns: HashMap<i64, gmdb::RichModuleItemAssignmentRow> =
        gmdb::rich_module_item_assignments(pool, &all_asgn_ids)
            .await
            .map_err(db_err)?
            .into_iter()
            .map(|r| (r.id, r))
            .collect();

    let checkpoint_parents: Vec<_> = discs.values().filter_map(|d| d.assignment_id)
        .filter(|id| asgns.get(id).is_some_and(|a| a.has_sub_assignments)).collect();
    let checkpoint_rows = module_checkpoints(req, &mut facts, &checkpoint_parents).await?;

    // Collect all assignment IDs whose submissionsConnection is queried
    let mut sub_asgn_ids: Vec<i64> = all_asgn_ids.clone();
    for q in quizzes.values() {
        if let Some(aid) = q.assignment_id {
            if !sub_asgn_ids.contains(&aid) {
                sub_asgn_ids.push(aid);
            }
        }
    }

    let need_overrides_or_subs = !sub_asgn_ids.is_empty() || !quiz_ids.is_empty();
    let mut subs_by_asgn: HashMap<i64, Vec<gmdb::TeacherModuleSubmissionRow>> = HashMap::new();
    let mut all_overrides: Vec<gmdb::ActiveOverrideRow> = Vec::new();
    let mut obj_module_ids: HashMap<(String, i64), Vec<i64>> = HashMap::new();
    let mut visible_adhoc_students: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut all_adhoc_students: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut active_sections_count: i64 = 0;
    let mut has_conditional_release = false;

    if need_overrides_or_subs {
        let vis = super::helpers::EnrollmentVisibility::load(
            pool,
            course.id,
            req.user_id,
            can_read_roster,
            true,
        )
        .await?;
        if !sub_asgn_ids.is_empty() {
            let sub_rows = if can_manage_or_view_grades {
                gmdb::teacher_submissions_for_assignments(
                    pool,
                    course.id,
                    &sub_asgn_ids,
                    vis.student_sections(),
                    None,
                )
                .await
                .map_err(db_err)?
            } else {
                let users = if canvas_db::graphql_grading::is_participating_observer(pool, course.id, req.user_id)
                    .await.map_err(db_err)?
                {
                    mdb::observed_student_ids(pool, course.id, req.user_id).await.map_err(db_err)?
                } else if can_read_grades {
                    vec![req.user_id]
                } else {
                    Vec::new()
                };
                gmdb::teacher_submissions_for_assignments(pool, course.id, &sub_asgn_ids, None, Some(&users))
                    .await.map_err(db_err)?
            };
            for s in sub_rows {
                subs_by_asgn.entry(s.assignment_id).or_default().push(s);
            }
        }

        // Map each learning object to all context_module_ids containing it in this course
        let links = gmdb::course_content_module_links(pool, course.id)
            .await
            .map_err(db_err)?;
        let mut all_mod_ids_set: HashSet<i64> = HashSet::new();
        all_mod_ids_set.insert(cm.id);
        for (ctype, cid, mid) in links {
            all_mod_ids_set.insert(mid);
            obj_module_ids.entry((ctype, cid)).or_default().push(mid);
        }
        let all_mod_ids: Vec<i64> = all_mod_ids_set.into_iter().collect();

        let mut override_targets = sub_asgn_ids.clone();
        override_targets.extend(checkpoint_rows.iter().map(|cp| cp.row.id));
        all_overrides = gmdb::active_overrides_for_targets(
            pool,
            &override_targets,
            &quiz_ids,
            &disc_ids,
            &all_mod_ids,
        )
        .await
        .map_err(db_err)?;

        let adhoc_ids: Vec<i64> = all_overrides
            .iter()
            .filter(|ov| ov.set_type.as_deref() == Some("ADHOC"))
            .map(|ov| ov.id)
            .collect();
        if !adhoc_ids.is_empty() {
            for (ov_id, uid) in gmdb::visible_adhoc_override_students(
                pool,
                course.id,
                &adhoc_ids,
                vis.student_sections(),
            )
            .await
            .map_err(db_err)?
            {
                visible_adhoc_students.entry(ov_id).or_default().push(uid);
            }
            for (ov_id, uid) in gmdb::all_adhoc_override_students(pool, &adhoc_ids)
                .await
                .map_err(db_err)?
            {
                all_adhoc_students.entry(ov_id).or_default().push(uid);
            }
        }

        active_sections_count = gmdb::active_course_sections_count(pool, course.id)
            .await
            .map_err(db_err)?;
        if all_overrides
            .iter()
            .any(|ov| ov.set_type.as_deref() == Some("Noop"))
        {
            has_conditional_release = gdb::course_has_conditional_release_rules(pool, course.id)
                .await
                .map_err(db_err)?;
        }
    }

    // Index overrides by FK
    let mut ovs_by_asgn: HashMap<i64, Vec<&gmdb::ActiveOverrideRow>> = HashMap::new();
    let mut ovs_by_quiz: HashMap<i64, Vec<&gmdb::ActiveOverrideRow>> = HashMap::new();
    let mut ovs_by_mod: HashMap<i64, Vec<&gmdb::ActiveOverrideRow>> = HashMap::new();
    let mut modules_with_overrides: HashSet<i64> = HashSet::new();
    for ov in &all_overrides {
        if let Some(aid) = ov.assignment_id {
            ovs_by_asgn.entry(aid).or_default().push(ov);
        }
        if let Some(qid) = ov.quiz_id {
            ovs_by_quiz.entry(qid).or_default().push(ov);
        }
        if let Some(mid) = ov.context_module_id {
            modules_with_overrides.insert(mid);
            ovs_by_mod.entry(mid).or_default().push(ov);
        }
    }

    // Blueprint / Master Course state & restrictions
    let bp = gmdb::course_blueprint_state(pool, course.id)
        .await
        .map_err(db_err)?;
    let mut tag_restrictions: HashMap<i64, Option<String>> = HashMap::new();
    let mut master_locked_by_content: HashSet<(String, i64)> = HashSet::new();
    let mut child_locked_by_migration: HashSet<String> = HashSet::new();
    if bp.is_child_course {
        for (tid, r) in gmdb::child_module_item_restrictions(pool, &bp_valid_tag_ids)
            .await
            .map_err(db_err)?
        {
            tag_restrictions.insert(tid, r);
        }
        if let Some(mt_id) = bp.child_master_template_id {
            let mut mids: Vec<String> = Vec::new();
            for a in asgns.values() {
                if let Some(ref m) = a.migration_id {
                    if !m.is_empty() {
                        mids.push(m.clone());
                    }
                }
            }
            for wp in wpages.values() {
                if let Some(ref m) = wp.migration_id {
                    if !m.is_empty() {
                        mids.push(m.clone());
                    }
                }
            }
            for d in discs.values() {
                if let Some(ref m) = d.migration_id {
                    if !m.is_empty() {
                        mids.push(m.clone());
                    }
                }
            }
            for q in quizzes.values() {
                if let Some(ref m) = q.migration_id {
                    if !m.is_empty() {
                        mids.push(m.clone());
                    }
                }
            }
            for f in files.values() {
                if let Some(ref m) = f.migration_id {
                    if !m.is_empty() {
                        mids.push(m.clone());
                    }
                }
            }
            for (mid, r) in gmdb::master_content_tag_restrictions_by_migration(pool, mt_id, &mids)
                .await
                .map_err(db_err)?
            {
                if restrictions_has_any_lock(r.as_deref()) {
                    child_locked_by_migration.insert(mid);
                }
            }
        }
    } else if bp.is_master_course {
        for (tid, r) in gmdb::master_module_item_restrictions(pool, &bp_valid_tag_ids)
            .await
            .map_err(db_err)?
        {
            tag_restrictions.insert(tid, r);
        }
        if let Some(mt_id) = bp.full_master_template_id {
            for (ct, cid, r) in gmdb::master_content_tag_restrictions_by_template(pool, mt_id)
                .await
                .map_err(db_err)?
            {
                if restrictions_has_any_lock(r.as_deref()) {
                    master_locked_by_content.insert((ct, cid));
                }
            }
        }
    }

    let is_locked_by_mc = |ctype: &str, cid: i64, mig_id: Option<&str>| -> bool {
        if bp.is_master_course {
            master_locked_by_content.contains(&(ctype.to_string(), cid))
        } else if bp.is_child_course {
            mig_id
                .filter(|s| !s.is_empty())
                .is_some_and(|m| child_locked_by_migration.contains(m))
        } else {
            false
        }
    };

    let file_content = module_file_content(req, &files).await?;
    let discussion_checkpoints_enabled = if !disc_ids.is_empty() {
        let acct_target = Target::account(&env, course.account_id)
            .await
            .map_err(db_err)?;
        env.feature_enabled(&acct_target, "discussion_checkpoints")
            .await
            .unwrap_or(false)
    } else {
        false
    };

    let origin = &req.call.origin;
    let empty_ovs: Vec<&gmdb::ActiveOverrideRow> = Vec::new();
    let empty_mids: Vec<i64> = Vec::new();
    let mut edges = Vec::with_capacity(page.edges.len());

    for (idx, t) in page.edges {
        // with no content_id Rails answers the tag itself as the content
        if t.content_id.is_none_or(|c| c == 0)
            && matches!(
                t.content_type.as_deref(),
                Some("Attachment" | "WikiPage" | "Assignment" | "DiscussionTopic" | "Quizzes::Quiz")
            )
        {
            return Err(module_content_error(req, t).await);
        }
        let content_val = match t.content_type.as_deref() {
            Some("ContextModuleSubHeader") => {
                let mut m = Map::new();
                m.insert(
                    "title".into(),
                    t.title.clone().map(Value::String).unwrap_or(Value::Null),
                );
                m.insert("type".into(), Value::String("SubHeader".into()));
                Value::Object(m)
            }
            Some("ExternalUrl") => {
                let mut m = Map::new();
                m.insert(
                    "title".into(),
                    t.title.clone().map(Value::String).unwrap_or(Value::Null),
                );
                m.insert("type".into(), Value::String("ExternalUrl".into()));
                m.insert("canUnpublish".into(), Value::Bool(true));
                m.insert(
                    "newTab".into(),
                    t.new_tab.map(Value::Bool).unwrap_or(Value::Null),
                );
                m.insert("graded".into(), Value::Bool(false));
                Value::Object(m)
            }
            Some("ContextExternalTool") => {
                if t.content_id.unwrap_or(0) == 0 {
                    let mut m = Map::new();
                    m.insert(
                        "title".into(),
                        t.title.clone().map(Value::String).unwrap_or(Value::Null),
                    );
                    m.insert("type".into(), Value::String("ModuleExternalTool".into()));
                    m.insert("canUnpublish".into(), Value::Bool(true));
                    m.insert("graded".into(), Value::Bool(false));
                    Value::Object(m)
                } else if t
                    .content_id
                    .is_some_and(|cid| existing_ext_tools.contains(&cid))
                {
                    let mut m = Map::new();
                    m.insert("type".into(), Value::String("ExternalTool".into()));
                    m.insert("canUnpublish".into(), Value::Bool(true));
                    m.insert("graded".into(), Value::Bool(false));
                    Value::Object(m)
                } else {
                    Value::Null
                }
            }
            Some("Attachment") => 'content: {
                let Some(f) = t.content_id.and_then(|cid| files.get(&cid)) else {
                    // a row deleted outright: the association loads nil
                    break 'content Value::Null;
                };
                let can_unpub = !f.locked
                    && f.file_state.as_deref() == Some("available")
                    && f.lock_at.is_none()
                    && f.unlock_at.is_none()
                    && (f.visibility_level.is_empty() || f.visibility_level == "inherit");
                let mut m = file_content.get(&f.id).cloned().unwrap_or_default();
                m.insert("canUnpublish".into(), Value::Bool(can_unpub));
                m.insert(
                    "isLockedByMasterCourse".into(),
                    Value::Bool(is_locked_by_mc("Attachment", f.id, f.migration_id.as_deref())),
                );
                m.insert("canDuplicate".into(), Value::Bool(false));
                m.insert(
                    "fileState".into(),
                    f.file_state
                        .clone()
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                );
                m.insert("locked".into(), Value::Bool(f.locked));
                m.insert("lockAt".into(), opt_iso8601(f.lock_at));
                m.insert("unlockAt".into(), opt_iso8601(f.unlock_at));
                m.insert("graded".into(), Value::Bool(false));
                Value::Object(m)
            }
            Some("WikiPage") => 'content: {
                let Some(wp) = t.content_id.and_then(|cid| wpages.get(&cid)) else {
                    // a row deleted outright: the association loads nil
                    break 'content Value::Null;
                };
                let mut m = Map::new();
                m.insert("_id".into(), Value::String(wp.id.to_string()));
                m.insert("id".into(), Value::String(encode_relay_id("Page", wp.id)));
                m.insert(
                    "title".into(),
                    wp.title.clone().map(Value::String).unwrap_or(Value::Null),
                );
                m.insert("canUnpublish".into(), Value::Bool(!wp.front_page));
                m.insert("type".into(), Value::String("Page".into()));
                m.insert(
                    "isLockedByMasterCourse".into(),
                    Value::Bool(is_locked_by_mc(
                        "WikiPage",
                        wp.id,
                        wp.migration_id.as_deref(),
                    )),
                );
                m.insert("canDuplicate".into(), Value::Bool(true));
                m.insert(
                    "canManageAssignTo".into(),
                    Value::Bool(can_manage_wiki_update),
                );
                m.insert("graded".into(), Value::Bool(false));
                Value::Object(m)
            }
            Some("Assignment") => 'content: {
                let Some(a) = t.content_id.and_then(|cid| asgns.get(&cid)) else {
                    // a row deleted outright: the association loads nil
                    break 'content Value::Null;
                };
                let is_new_quiz =
                    a.quiz_lti && a.submission_types.as_deref() == Some("external_tool");
                let graded = a.grading_type.as_deref() != Some("not_graded");
                let can_unpub =
                    !a.has_submitted_submissions && !a.has_sub_assignment_submitted_submissions;
                let can_dup = a.submission_types.as_deref() != Some("online_quiz")
                    && !(a.has_external_tool_tag
                        && a.submission_types
                            .as_deref()
                            .unwrap_or("")
                            .contains("external_tool")
                        && !a.quiz_lti);
                let can_manage_at_asgn = can_manage_assignments_edit
                    && (a.submission_types.as_deref() != Some("discussion_topic")
                        || can_moderate_forum);

                let direct = ovs_by_asgn.get(&a.id).unwrap_or(&empty_ovs);
                let lo_mids = obj_module_ids
                    .get(&("Assignment".to_string(), a.id))
                    .unwrap_or(&empty_mids);
                let filtered = admin_overrides_for_object(
                    direct,
                    lo_mids,
                    &ovs_by_mod,
                    &visible_adhoc_students,
                    has_conditional_release,
                );
                let overrides_conn =
                    build_assignment_overrides_conn(req.projected_fields.is_some(), &filtered, &all_adhoc_students);
                let assigned_dates = build_assigned_to_dates(
                    direct,
                    &filtered,
                    lo_mids,
                    &modules_with_overrides,
                    a.only_visible_to_overrides,
                    a.due_at,
                    a.unlock_at,
                    a.lock_at,
                    &visible_adhoc_students,
                    active_sections_count,
                );
                let subs_conn = build_teacher_subs_conn(subs_by_asgn.get(&a.id), now);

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
                    a.points_possible
                        .and_then(serde_json::Number::from_f64)
                        .map(Value::Number)
                        .unwrap_or(Value::Null),
                );
                m.insert("graded".into(), Value::Bool(graded));
                m.insert("dueAt".into(), opt_iso8601(a.due_at));
                m.insert("lockAt".into(), opt_iso8601(a.lock_at));
                m.insert("unlockAt".into(), opt_iso8601(a.unlock_at));
                m.insert("isNewQuiz".into(), Value::Bool(is_new_quiz));
                m.insert("canUnpublish".into(), Value::Bool(can_unpub));
                m.insert(
                    "isLockedByMasterCourse".into(),
                    Value::Bool(is_locked_by_mc(
                        "Assignment",
                        a.id,
                        a.migration_id.as_deref(),
                    )),
                );
                m.insert("canDuplicate".into(), Value::Bool(can_dup));
                m.insert(
                    "canManageAssignTo".into(),
                    Value::Bool(can_manage_at_asgn),
                );
                m.insert("assignmentOverrides".into(), overrides_conn);
                m.insert("assignedToDates".into(), assigned_dates);
                m.insert("submissionsConnection".into(), subs_conn);
                Value::Object(m)
            }
            Some("DiscussionTopic") => 'content: {
                let Some(d) = t.content_id.and_then(|cid| discs.get(&cid)) else {
                    // a row deleted outright: the association loads nil
                    break 'content Value::Null;
                };
                let linked_a = d.assignment_id.and_then(|aid| asgns.get(&aid));
                let graded = linked_a.is_some();
                let can_unpub = match linked_a {
                    Some(a) => {
                        !a.has_submitted_submissions && !a.has_sub_assignment_submitted_submissions
                    }
                    None if d.group_category_id.is_some() => {
                        canvas_db::discussions_store::topic_can_unpublish(pool, course.id, d.id, None, true)
                            .await.map_err(db_err)?
                    }
                    None => !d.has_student_entries,
                };
                let can_manage_at = if graded {
                    can_moderate_forum && can_manage_assignments_edit
                } else {
                    can_moderate_forum && d.group_category_id.is_none()
                };

                let (subs_val, asgn_val, dates_val) = match linked_a {
                    Some(a) => {
                        let direct = ovs_by_asgn.get(&a.id).unwrap_or(&empty_ovs);
                        // For graded discussion's assignment, `assignment_context_modules` uses
                        // `discussion_topic.context_module_tags`!
                        let lo_mids = obj_module_ids
                            .get(&("DiscussionTopic".to_string(), d.id))
                            .unwrap_or(&empty_mids);
                        let filtered = admin_overrides_for_object(
                            direct,
                            lo_mids,
                            &ovs_by_mod,
                            &visible_adhoc_students,
                            has_conditional_release,
                        );
                        let overrides_conn =
                            build_assignment_overrides_conn(req.projected_fields.is_some(), &filtered, &all_adhoc_students);
                        let dates = build_assigned_to_dates(
                            direct,
                            &filtered,
                            lo_mids,
                            &modules_with_overrides,
                            a.only_visible_to_overrides,
                            a.due_at,
                            a.unlock_at,
                            a.lock_at,
                            &visible_adhoc_students,
                            active_sections_count,
                        );
                        let subs = build_teacher_subs_conn(subs_by_asgn.get(&a.id), now);
                        let mut am = Map::new();
                        am.insert("_id".into(), Value::String(a.id.to_string()));
                        am.insert("dueAt".into(), opt_iso8601(a.due_at));
                        am.insert("assignmentOverrides".into(), overrides_conn);
                        (subs, Value::Object(am), dates)
                    }
                    None => (Value::Null, Value::Null, Value::Null),
                };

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
                m.insert("lockAt".into(), opt_iso8601(d.lock_at));
                m.insert("todoDate".into(), opt_iso8601(d.todo_date));
                m.insert(
                    "discussionType".into(),
                    d.discussion_type
                        .clone()
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                );
                m.insert("canUnpublish".into(), Value::Bool(can_unpub));
                m.insert(
                    "isLockedByMasterCourse".into(),
                    Value::Bool(is_locked_by_mc(
                        "DiscussionTopic",
                        d.id,
                        d.migration_id.as_deref(),
                    )),
                );
                m.insert("canDuplicate".into(), Value::Bool(true));
                m.insert("canManageAssignTo".into(), Value::Bool(can_manage_at));
                m.insert("graded".into(), Value::Bool(graded));
                m.insert(
                    "replyToEntryRequiredCount".into(),
                    d.reply_to_entry_required_count
                        .map(|n| Value::Number(n.into()))
                        .unwrap_or(Value::Null),
                );
                m.insert("submissionsConnection".into(), subs_val);
                m.insert(
                    "checkpoints".into(),
                    if let Some(a) = linked_a.filter(|_| discussion_checkpoints_enabled) {
                        let mut values = Vec::new();
                        for checkpoint in checkpoint_rows.iter().filter(|cp| cp.row.parent_assignment_id == a.id) {
                            let cp = &checkpoint.row;
                            let direct = ovs_by_asgn.get(&cp.id).unwrap_or(&empty_ovs);
                            let filtered = admin_overrides_for_object(
                                direct, &empty_mids, &ovs_by_mod, &visible_adhoc_students, has_conditional_release,
                            );
                            let mut fields = checkpoint_fields(checkpoint);
                            fields["assignedToDates"] = build_assigned_to_dates(
                                direct, &filtered, &empty_mids, &modules_with_overrides,
                                cp.only_visible_to_overrides, cp.due_at, cp.unlock_at, cp.lock_at,
                                &visible_adhoc_students, active_sections_count,
                            );
                            values.push(fields);
                        }
                        Value::Array(values)
                    } else {
                        Value::Null
                    },
                );
                m.insert("assignment".into(), asgn_val);
                m.insert("assignedToDates".into(), dates_val);
                Value::Object(m)
            }
            Some("Quizzes::Quiz") => 'content: {
                let Some(q) = t.content_id.and_then(|cid| quizzes.get(&cid)) else {
                    // a row deleted outright: the association loads nil
                    break 'content Value::Null;
                };
                let graded = matches!(
                    q.quiz_type.as_deref(),
                    Some("assignment" | "graded_survey")
                );
                let can_unpub =
                    !q.has_quiz_submissions && !q.has_assignment_submitted_submissions;

                // Quiz overrides can match `quiz_id = q.id` (linked overrides also set `quiz_id`).
                let mut direct: Vec<&gmdb::ActiveOverrideRow> =
                    ovs_by_quiz.get(&q.id).cloned().unwrap_or_default();
                if let Some(aid) = q.assignment_id {
                    if let Some(a_ovs) = ovs_by_asgn.get(&aid) {
                        for &ov in a_ovs {
                            if !direct.iter().any(|x| x.id == ov.id) {
                                direct.push(ov);
                            }
                        }
                    }
                }
                let lo_mids = obj_module_ids
                    .get(&("Quizzes::Quiz".to_string(), q.id))
                    .unwrap_or(&empty_mids);
                let filtered = admin_overrides_for_object(
                    &direct,
                    lo_mids,
                    &ovs_by_mod,
                    &visible_adhoc_students,
                    has_conditional_release,
                );
                let assigned_dates = build_assigned_to_dates(
                    &direct,
                    &filtered,
                    lo_mids,
                    &modules_with_overrides,
                    q.only_visible_to_overrides,
                    q.due_at,
                    q.unlock_at,
                    q.lock_at,
                    &visible_adhoc_students,
                    active_sections_count,
                );
                let subs_val = match q.assignment_id {
                    Some(aid) => build_teacher_subs_conn(subs_by_asgn.get(&aid), now),
                    None => Value::Null,
                };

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
                    q.points_possible
                        .and_then(serde_json::Number::from_f64)
                        .map(Value::Number)
                        .unwrap_or(Value::Null),
                );
                m.insert("canUnpublish".into(), Value::Bool(can_unpub));
                m.insert(
                    "isLockedByMasterCourse".into(),
                    Value::Bool(is_locked_by_mc(
                        "Quizzes::Quiz",
                        q.id,
                        q.migration_id.as_deref(),
                    )),
                );
                m.insert("canDuplicate".into(), Value::Bool(false));
                m.insert(
                    "canManageAssignTo".into(),
                    Value::Bool(can_manage_assignments_edit),
                );
                m.insert("graded".into(), Value::Bool(graded));
                m.insert("assignedToDates".into(), assigned_dates);
                m.insert("submissionsConnection".into(), subs_val);
                Value::Object(m)
            }
            _ => unreachable!(),
        };

        let mc_restrictions_val = if !bp.is_child_course && !bp.is_master_course {
            Value::Null
        } else {
            let valid_type = matches!(
                t.content_type.as_deref(),
                Some("Assignment" | "Attachment" | "DiscussionTopic" | "Quizzes::Quiz" | "WikiPage")
            );
            if !valid_type {
                Value::Null
            } else if bp.is_child_course {
                match tag_restrictions.get(&t.id) {
                    Some(raw) => serialize_restrictions_json(raw.as_deref()),
                    None => Value::Null,
                }
            } else {
                // Master course populates `{}` for valid items without a MasterContentTag yet.
                let raw = tag_restrictions.get(&t.id).and_then(|o| o.as_deref());
                serialize_restrictions_json(raw)
            }
        };

        let redirect_url = format!("{origin}/courses/{}/modules/items/{}", course.id, t.id);
        let mut n = Map::new();
        n.insert("_id".into(), Value::String(t.id.to_string()));
        n.insert(
            "id".into(),
            Value::String(encode_relay_id("ModuleItem", t.id)),
        );
        n.insert("url".into(), Value::String(redirect_url));
        n.insert(
            "moduleItemUrl".into(),
            t.url.clone().map(Value::String).unwrap_or(Value::Null),
        );
        n.insert(
            "title".into(),
            t.title.clone().map(Value::String).unwrap_or(Value::Null),
        );
        n.insert("published".into(), Value::Bool(t.workflow_state == "active"));
        n.insert(
            "indent".into(),
            t.indent
                .map(|i| Value::Number(i.into()))
                .unwrap_or(Value::Null),
        );
        n.insert(
            "newTab".into(),
            t.new_tab.map(Value::Bool).unwrap_or(Value::Null),
        );
        n.insert(
            "position".into(),
            t.position
                .map(|p| Value::Number(p.into()))
                .unwrap_or(Value::Null),
        );
        n.insert("masterCourseRestrictions".into(), mc_restrictions_val);
        n.insert("content".into(), content_val);

        let mut e = Map::new();
        e.insert("cursor".into(), Value::String(encode_cursor(idx)));
        e.insert("node".into(), Value::Object(n));
        edges.push(Value::Object(e));
    }

    let mut conn = Map::new();
    conn.insert("edges".into(), Value::Array(edges));
    conn.insert(
        "pageInfo".into(),
        build_page_info_next(page.has_next_page, page.end_cursor),
    );
    let mut mod_obj = Map::new();
    mod_obj.insert("moduleItemsConnection".into(), Value::Object(conn));
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(mod_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 14. GetCourseModulesForPeerReviews
// ============================================================================

pub(super) fn content_type_name(other: Option<&str>, id: Option<i64>) -> &'static str {
    match other {
        Some("Assignment") => "Assignment",
        Some("DiscussionTopic") => "Discussion",
        Some("Attachment") => "File",
        Some("WikiPage") => "Page",
        Some("Quizzes::Quiz" | "Quiz") => "Quiz",
        Some("ContextModuleSubHeader") => "SubHeader",
        Some("ExternalUrl") => "ExternalUrl",
        Some("ContextExternalTool") => {
            if id.unwrap_or(0) == 0 {
                "ModuleExternalTool"
            } else {
                "ExternalTool"
            }
        }
        _ => "",
    }
}

async fn get_course_modules_for_peer_reviews(req: &GqlRequest, include_typename: bool) -> Outcome {
    let include_typename = include_typename || req.projected_fields.is_some();
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return required_variable(req, "courseId");
    };
    let course_id = match super::helpers::root_id_arg(req, &raw_id, "Course", "course").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };
    let Some((course, mut facts)) = load_readable_course(req, course_id).await? else {
        return null_legacy_node(req, "course");
    };

    let can_view_unpub =
        course_has_any_right(req, &facts, course.id, &["view_unpublished_items"]).await?;
    let is_admin = course_has_any_right(req, &facts, course.id, &["read_as_admin"]).await?;

    let pool = req.call.ctx.app.db.default_pool();
    let mut modules = gdb::course_modules(pool, course.id, can_view_unpub)
        .await
        .map_err(db_err)?;

    let env = flag_env(&req.call).await?;
    let mut da_users: Option<Vec<i64>> = None;
    if !can_view_unpub || !is_admin {
        let has_da_admin_perm = is_admin
            || course_has_any_right(
                req,
                &facts,
                course.id,
                &[
                    "manage_grades",
                    "manage_assignments_add",
                    "manage_assignments_edit",
                    "manage_assignments_delete",
                    "manage_course_content_add",
                    "manage_course_content_edit",
                    "manage_course_content_delete",
                ],
            )
            .await?;
        if !has_da_admin_perm
            && mdb::course_includes_user(pool, course.id, req.user_id)
                .await
                .map_err(db_err)?
        {
            let is_observer = mdb::course_user_has_been_observer(pool, course.id, req.user_id)
                .await
                .map_err(db_err)?;
            if !is_observer {
                da_users = Some(vec![req.user_id]);
            } else {
                let observed = mdb::observed_student_ids(pool, course.id, req.user_id)
                    .await
                    .map_err(db_err)?;
                if !observed.is_empty() {
                    let mut ids = vec![req.user_id];
                    ids.extend(observed);
                    da_users = Some(ids);
                }
            }
        }
    }

    if !can_view_unpub {
        if let Some(ref users) = da_users {
            let mod_ids_all: Vec<i64> = modules.iter().map(|m| m.id).collect();
            let mods_with_ov = gdb::modules_with_active_overrides(pool, &mod_ids_all)
                .await
                .map_err(db_err)?;
            if !mods_with_ov.is_empty() {
                let vis_mods = mdb::visible_module_ids_for_students(pool, course.id, users)
                    .await
                    .map_err(db_err)?;
                modules.retain(|m| vis_mods.contains(&m.id));
            }
        }
        if !is_admin {
            let acct_target = Target::account(&env, course.account_id)
                .await
                .map_err(db_err)?;
            if env
                .feature_enabled(&acct_target, "modules_student_module_selection")
                .await
                .unwrap_or(false)
            {
                let only_id =
                    yaml_setting_id_str(course.settings.as_deref(), "show_student_only_module_id");
                if let Value::String(ref s) = only_id {
                    if !s.is_empty() && s != "0" {
                        if let Ok(target_mid) = s.parse::<i64>() {
                            modules.retain(|m| m.id == target_mid);
                        }
                    }
                }
            }
        }
    }

    let cursor = var_str(&req.variables, "cursor");
    let page = paginate_connection(
        &modules,
        Some(100),
        cursor,
        None,
        None,
        DEFAULT_MAX_PAGE_SIZE,
    );
    let page_mod_ids: Vec<i64> = page.edges.iter().map(|(_, m)| m.id).collect();
    let all_tags = gdb::module_content_tags(pool, &page_mod_ids)
        .await
        .map_err(db_err)?;

    let mut visible_tags: Vec<gdb::ModuleTagRow> = if is_admin {
        all_tags
    } else {
        all_tags
            .into_iter()
            .filter(|t| t.workflow_state == "active")
            .collect()
    };

    // Mirror `ContextModule#content_tags_visible_to` -> `filter_tags_for_da`.
    if !is_admin && !visible_tags.is_empty() {
        if let Some(ref users) = da_users {
            if mdb::course_has_selective_release_overrides(pool, course.id)
                .await
                .map_err(db_err)?
            {
                let has_asg = visible_tags
                    .iter()
                    .any(|t| t.content_type.as_deref() == Some("Assignment"));
                let has_wp = visible_tags
                    .iter()
                    .any(|t| t.content_type.as_deref() == Some("WikiPage"));
                let has_quiz = visible_tags
                    .iter()
                    .any(|t| matches!(t.content_type.as_deref(), Some("Quizzes::Quiz" | "Quiz")));
                let has_disc = visible_tags
                    .iter()
                    .any(|t| t.content_type.as_deref() == Some("DiscussionTopic"));

                let vis_asgs = if has_asg || has_disc || has_wp {
                    mdb::visible_assignment_ids_for_students(pool, course.id, users)
                        .await
                        .map_err(db_err)?
                } else {
                    HashSet::new()
                };
                let (vis_wps, wp_meta) = if has_wp {
                    let mut wp_ids: Vec<i64> = visible_tags
                        .iter()
                        .filter(|t| t.content_type.as_deref() == Some("WikiPage"))
                        .filter_map(|t| t.content_id)
                        .collect();
                    wp_ids.sort_unstable();
                    wp_ids.dedup();
                    let vis = mdb::visible_wiki_page_ids_for_students(pool, course.id, users)
                        .await
                        .map_err(db_err)?;
                    let meta = mdb::wiki_pages_meta(pool, &wp_ids)
                        .await
                        .map_err(db_err)?;
                    (vis, meta)
                } else {
                    (HashSet::new(), HashMap::new())
                };
                let vis_quizzes = if has_quiz {
                    mdb::visible_quiz_ids_for_students(pool, course.id, users)
                        .await
                        .map_err(db_err)?
                } else {
                    HashSet::new()
                };
                let vis_discs = if has_disc {
                    mdb::visible_discussion_ids_for_students(pool, course.id, users, &vis_asgs)
                        .await
                        .map_err(db_err)?
                } else {
                    HashSet::new()
                };

                visible_tags.retain(|t| match t.content_type.as_deref() {
                    Some("Assignment") => t.content_id.is_some_and(|id| vis_asgs.contains(&id)),
                    Some("WikiPage") => t.content_id.is_some_and(|id| {
                        match wp_meta.get(&id).and_then(|w| w.assignment_id) {
                            Some(aid) => vis_asgs.contains(&aid),
                            None => vis_wps.contains(&id),
                        }
                    }),
                    Some("Quizzes::Quiz" | "Quiz") => {
                        t.content_id.is_some_and(|id| vis_quizzes.contains(&id))
                    }
                    Some("DiscussionTopic") => {
                        t.content_id.is_some_and(|id| vis_discs.contains(&id))
                    }
                    _ => true,
                });
            }
        }
    }

    let asgn_ids: Vec<i64> = visible_tags
        .iter()
        .filter_map(|t| match (t.content_type.as_deref(), t.content_id) {
            (Some("Assignment"), Some(cid)) if cid > 0 => Some(cid),
            _ => None,
        })
        .collect();

    let assignments: HashMap<i64, gmdb::PeerReviewAssignmentRow> =
        gmdb::peer_review_assignments(pool, &asgn_ids)
            .await
            .map_err(db_err)?
            .into_iter()
            .map(|r| (r.id, r))
            .collect();

    let pr_alloc_enabled = if !asgn_ids.is_empty() {
        let course_target = Target::existing(&env, canvas_db::feature_flags::ContextRef::Course(course.id)).await.map_err(db_err)?;
        env.feature_enabled(&course_target, "peer_review_allocation_and_grading")
            .await
            .unwrap_or(false)
    } else {
        false
    };

    let mut pr_subs_by_parent: HashMap<i64, gmdb::PeerReviewSubAssignmentRow> = HashMap::new();
    let mut pr_sub_override_ids: Vec<i64> = Vec::new();
    if pr_alloc_enabled {
        let pr_asgn_ids: Vec<i64> = assignments
            .values()
            .filter(|a| a.peer_reviews.unwrap_or(false))
            .map(|a| a.id)
            .collect();
        for sub in gmdb::peer_review_sub_assignments(pool, &pr_asgn_ids)
            .await
            .map_err(db_err)?
        {
            if sub.has_overrides {
                pr_sub_override_ids.push(sub.id);
            }
            pr_subs_by_parent.entry(sub.parent_assignment_id).or_insert(sub);
        }
    }
    let pr_sub_overridden_due: HashMap<i64, Option<crate::time_parse::WideTime>> = if !pr_sub_override_ids.is_empty() {
        let cw_scope = CourseworkScope {
            assignments: pr_sub_override_ids.clone(),
            ..Default::default()
        };
        coursework_facts::load(pool, &mut facts, &cw_scope)
            .await
            .map_err(db_err)?;
        let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
        let now = req.call.ctx.clock.now_naive();
        let u = Some(UserId(req.user_id));
        flags
            .settle(&env, |f| {
                let p = Policy::new(&facts, f, now);
                pr_sub_override_ids
                    .iter()
                    .filter_map(|&id| {
                        facts
                            .coursework
                            .assignments
                            .get(&id)
                            .map(|af| (id, p.assignment_overridden_dates(af, u).2))
                    })
                    .collect()
            })
            .await
            .map_err(db_err)?
    } else {
        HashMap::new()
    };

    let mut reqs_by_asgn: HashMap<i64, Vec<gmdb::AssessmentRequestRow>> = HashMap::new();
    for ar in gmdb::assessment_requests_for_assessor(pool, course.id, req.user_id, &asgn_ids)
        .await
        .map_err(db_err)?
    {
        reqs_by_asgn.entry(ar.assignment_id).or_default().push(ar);
    }

    let mut tags_by_mod: HashMap<i64, Vec<&gdb::ModuleTagRow>> = HashMap::new();
    for t in &visible_tags {
        if let Some(mid) = t.context_module_id {
            tags_by_mod.entry(mid).or_default().push(t);
        }
    }

    let mut module_nodes = Vec::with_capacity(page.edges.len());
    for (_, m) in page.edges {
        let mod_tags = tags_by_mod.get(&m.id).map(Vec::as_slice).unwrap_or(&[]);
        let mut items_arr = Vec::with_capacity(mod_tags.len());
        for t in mod_tags {
            let content_val = match t.content_type.as_deref() {
                Some("Assignment") => match t.content_id.and_then(|cid| assignments.get(&cid)) {
                    Some(a) => {
                        let pr_enabled = a.peer_reviews.unwrap_or(false);
                        let sub_row = if pr_alloc_enabled && pr_enabled {
                            pr_subs_by_parent.get(&a.id)
                        } else {
                            None
                        };

                        let mut pr_obj = Map::new();
                        pr_obj.insert(
                            "anonymousReviews".into(),
                            a.anonymous_peer_reviews
                                .map(Value::Bool)
                                .unwrap_or(Value::Null),
                        );
                        pr_obj.insert(
                            "count".into(),
                            a.peer_review_count
                                .map(|c| Value::Number(c.into()))
                                .unwrap_or(Value::Null),
                        );
                        pr_obj.insert(
                            "pointsPossible".into(),
                            sub_row
                                .and_then(|s| s.points_possible)
                                .and_then(serde_json::Number::from_f64)
                                .map(Value::Number)
                                .unwrap_or(Value::Null),
                        );
                        if include_typename {
                            pr_obj.insert("__typename".into(), Value::String("PeerReviews".into()));
                        }

                        let pr_sub_val = match sub_row {
                            Some(s) => {
                                let eff_due = pr_sub_overridden_due.get(&s.id).copied().unwrap_or(s.due_at.map(Into::into));
                                let mut sm = Map::new();
                                sm.insert("dueAt".into(), opt_iso8601(eff_due));
                                if include_typename {
                                    sm.insert(
                                        "__typename".into(),
                                        Value::String("PeerReviewSubAssignment".into()),
                                    );
                                }
                                Value::Object(sm)
                            }
                            None => Value::Null,
                        };

                        let non_digital = matches!(
                            a.submission_types.as_deref().unwrap_or("").trim(),
                            "on_paper" | "none" | "not_graded" | ""
                        );
                        let anon_pr = a.anonymous_peer_reviews.unwrap_or(false);
                        let ar_list: Vec<Value> = reqs_by_asgn
                            .get(&a.id)
                            .map(|rows| {
                                rows.iter()
                                    .map(|ar| {
                                        let asset_submitted =
                                            non_digital || ar.asset_submission_type.is_some();
                                        let available = if !asset_submitted {
                                            false
                                        } else if pr_alloc_enabled
                                            && !a.peer_review_submission_required.unwrap_or(false)
                                        {
                                            true
                                        } else {
                                            ar.assessor_asset_exists
                                                && (non_digital
                                                    || ar.assessor_asset_submission_type.is_some())
                                        };
                                        let mut user_obj = Map::new();
                                        user_obj.insert("id".into(), Value::String(ar.user_id.to_string()));
                                        user_obj.insert(
                                            "name".into(),
                                            ar.user_name
                                                .clone()
                                                .map(Value::String)
                                                .unwrap_or(Value::Null),
                                        );
                                        if include_typename {
                                            user_obj.insert(
                                                "__typename".into(),
                                                Value::String("User".into()),
                                            );
                                        }
                                        let anon_user_val = if anon_pr {
                                            Value::Null
                                        } else {
                                            Value::Object(user_obj.clone())
                                        };

                                        let mut arm = Map::new();
                                        arm.insert("id".into(), Value::String(ar.id.to_string()));
                                        arm.insert(
                                            "anonymousId".into(),
                                            if anon_pr {
                                                ar.asset_anonymous_id
                                                    .clone()
                                                    .map(Value::String)
                                                    .unwrap_or(Value::Null)
                                            } else {
                                                Value::Null
                                            },
                                        );
                                        arm.insert("available".into(), Value::Bool(available));
                                        arm.insert(
                                            "createdAt".into(),
                                            Value::String(iso8601(ar.created_at)),
                                        );
                                        arm.insert(
                                            "workflowState".into(),
                                            Value::String(ar.workflow_state.clone()),
                                        );
                                        arm.insert("user".into(), Value::Object(user_obj));
                                        arm.insert("anonymizedUser".into(), anon_user_val);
                                        if include_typename {
                                            arm.insert(
                                                "__typename".into(),
                                                Value::String("AssessmentRequest".into()),
                                            );
                                        }
                                        Value::Object(arm)
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();

                        let mut cm = Map::new();
                        cm.insert(
                            "name".into(),
                            a.title.clone().map(Value::String).unwrap_or(Value::Null),
                        );
                        cm.insert("_id".into(), Value::String(a.id.to_string()));
                        cm.insert("peerReviews".into(), Value::Object(pr_obj));
                        cm.insert("peerReviewSubAssignment".into(), pr_sub_val);
                        cm.insert(
                            "assessmentRequestsForCurrentUser".into(),
                            Value::Array(ar_list),
                        );
                        if include_typename {
                            cm.insert("__typename".into(), Value::String("Assignment".into()));
                        }
                        Value::Object(cm)
                    }
                    None => Value::Null,
                },
                other => {
                    let type_name = content_type_name(other, t.content_id);
                    if type_name.is_empty() {
                        Value::Null
                    } else {
                        let mut cm = Map::new();
                        if include_typename {
                            cm.insert("__typename".into(), Value::String(type_name.into()));
                        }
                        Value::Object(cm)
                    }
                }
            };

            let mut mi = Map::new();
            mi.insert("content".into(), content_val);
            if include_typename {
                mi.insert("__typename".into(), Value::String("ModuleItem".into()));
            }
            items_arr.push(Value::Object(mi));
        }

        let mut mn = Map::new();
        mn.insert("id".into(), Value::String(m.id.to_string()));
        mn.insert("moduleItems".into(), Value::Array(items_arr));
        if include_typename {
            mn.insert("__typename".into(), Value::String("Module".into()));
        }
        module_nodes.push(Value::Object(mn));
    }

    let mut pi = Map::new();
    pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    pi.insert(
        "endCursor".into(),
        page.end_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    if include_typename {
        pi.insert("__typename".into(), Value::String("PageInfo".into()));
    }

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(module_nodes));
    conn.insert("pageInfo".into(), Value::Object(pi));
    if include_typename {
        conn.insert("__typename".into(), Value::String("ModuleConnection".into()));
    }

    let mut course_obj = Map::new();
    course_obj.insert("modulesConnection".into(), Value::Object(conn));
    if include_typename {
        course_obj.insert("__typename".into(), Value::String("Course".into()));
    }

    let mut data = Map::new();
    data.insert("course".into(), Value::Object(course_obj));
    Ok(req.call.json(data_response(data)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_size_matches_active_support() {
        assert_eq!(number_to_human_size(0), "0 Bytes");
        assert_eq!(number_to_human_size(1), "1 Byte");
        assert_eq!(number_to_human_size(2), "2 Bytes");
        assert_eq!(number_to_human_size(512), "512 Bytes");
        assert_eq!(number_to_human_size(1023), "1023 Bytes");
        assert_eq!(number_to_human_size(1024), "1 KB");
        assert_eq!(number_to_human_size(1536), "1.5 KB");
        assert_eq!(number_to_human_size(10240), "10 KB");
        assert_eq!(number_to_human_size(1048576), "1 MB");
        assert_eq!(number_to_human_size(1572864), "1.5 MB");
        assert_eq!(number_to_human_size(1073741824), "1 GB");
    }
}
