//! GraphQL operations owned by `modules`, `courses`, `assignments`, `files`,
//! `pages`, `discussions`, and `quizzes` (starting with the highest-volume
//! `context_modules_v2` operations).
//!
//! Each operation verifies BOTH `operationName` AND the SHA-256 of its
//! normalized document before executing. Unrecognized query shapes fall back
//! to Rails untouched (`Fallback("graphql: unrecognized query document")`).

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use canvas_db::graphql_rows as gdb;
use canvas_db::modules_rows as mdb;
use canvas_flags::Target;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::files_facts::{FilesScope, load_files};
use canvas_policy::ids::{CourseId, UserId};
use canvas_policy::modules_facts;
use canvas_policy::Policy;
use serde_json::{Map, Value, json};

use super::doc::doc_hash;
use super::helpers::{
    DEFAULT_MAX_PAGE_SIZE, DEFAULT_PAGE_SIZE, data_response, encode_cursor, encode_relay_id,
    execution_error_response, opt_iso8601_utc, paginate_connection, parse_relay_or_legacy_id,
    var_i64, var_id, var_str,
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
    })
}

pub(crate) async fn dispatch(req: &GqlRequest) -> Option<Outcome> {
    let h = hashes();
    match req.op_name.as_str() {
        "GetCourseTeacherQuery" => Some(if req.doc_hash == h.get_course_teacher {
            get_course_teacher(req).await
        } else {
            Err(Fallback("graphql: unrecognized query document"))
        }),
        "GetCourseName" => Some(if req.doc_hash == h.get_course_name {
            get_course_name(req).await
        } else {
            Err(Fallback("graphql: unrecognized query document"))
        }),
        "GetCourseFolders" => Some(if req.doc_hash == h.get_course_folders {
            get_course_folders(req).await
        } else {
            Err(Fallback("graphql: unrecognized query document"))
        }),
        "GetAssignmentGroupsQuery" => Some(if req.doc_hash == h.get_assignment_groups {
            get_assignment_groups(req).await
        } else {
            Err(Fallback("graphql: unrecognized query document"))
        }),
        "GetPagesQuery" => Some(if req.doc_hash == h.get_pages {
            get_pages(req).await
        } else {
            Err(Fallback("graphql: unrecognized query document"))
        }),
        "GetDiscussionsQuery" => Some(if req.doc_hash == h.get_discussions {
            get_discussions(req).await
        } else {
            Err(Fallback("graphql: unrecognized query document"))
        }),
        "GetFilesQuery" => Some(if req.doc_hash == h.get_files {
            get_files(req).await
        } else {
            Err(Fallback("graphql: unrecognized query document"))
        }),
        "GetQuizzesQuery" => Some(if req.doc_hash == h.get_quizzes {
            get_quizzes(req).await
        } else {
            Err(Fallback("graphql: unrecognized query document"))
        }),
        "GetAssignmentsQuery" => Some(if req.doc_hash == h.get_assignments {
            get_assignments(req).await
        } else {
            Err(Fallback("graphql: unrecognized query document"))
        }),
        "GetModulesQuery" => Some(if req.doc_hash == h.get_modules {
            get_modules(req).await
        } else {
            Err(Fallback("graphql: unrecognized query document"))
        }),
        "GetModuleItemTitlesQuery" => Some(if req.doc_hash == h.get_module_item_titles {
            get_module_item_titles(req).await
        } else {
            Err(Fallback("graphql: unrecognized query document"))
        }),
        "ReorderModuleItems" => Some(if req.doc_hash == h.reorder_module_items {
            reorder_module_items(req).await
        } else {
            Err(Fallback("graphql: unrecognized query document"))
        }),
        _ => None,
    }
}

// ============================================================================
// Policy / course helpers
// ============================================================================

fn parse_legacy_id(raw: &str) -> Option<i64> {
    if !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()) {
        raw.parse::<i64>().ok()
    } else {
        None
    }
}

async fn load_readable_course(
    req: &GqlRequest,
    course_id: i64,
) -> Result<Option<(gdb::CourseRow, canvas_policy::facts::Facts)>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(course) = gdb::find_course(pool, course_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    else {
        return Ok(None);
    };
    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(|_| Fallback("graphql: policy load error"))?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let can_read = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            facts
                .courses
                .get(&CourseId(course.id))
                .is_some_and(|c| p.grants(c, Some(UserId(req.user_id)), "read"))
        })
        .await
        .map_err(|_| Fallback("graphql: policy eval error"))?;
    if !can_read {
        return Ok(None);
    }
    Ok(Some((course, facts)))
}

async fn course_has_any_right(
    req: &GqlRequest,
    facts: &canvas_policy::facts::Facts,
    course_id: i64,
    rights: &[&str],
) -> Result<bool, Fallback> {
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    flags
        .settle(&env, |f| {
            let p = Policy::new(facts, f, now);
            let Some(c) = facts.courses.get(&CourseId(course_id)) else {
                return false;
            };
            rights
                .iter()
                .any(|r| p.grants(c, Some(UserId(req.user_id)), r))
        })
        .await
        .map_err(|_| Fallback("graphql: policy eval error"))
}

async fn check_utc_timezone(req: &GqlRequest, course: &gdb::CourseRow) -> Result<(), Fallback> {
    let is_utc = |tz: Option<&str>| matches!(tz, None | Some("") | Some("UTC") | Some("Etc/UTC"));
    if !is_utc(course.time_zone.as_deref()) {
        return Err(Fallback("graphql: non-UTC course time zone"));
    }
    let pool = req.call.ctx.app.db.default_pool();
    let user_tz = gdb::user_time_zone(pool, req.user_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    if !is_utc(user_tz.as_deref()) {
        return Err(Fallback("graphql: non-UTC user time zone"));
    }
    Ok(())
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
        return Err(Fallback("graphql: missing courseId variable"));
    };
    let Some(course_id) = parse_legacy_id(&raw_id) else {
        return null_legacy_node(req, "legacyNode");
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
        return Err(Fallback("graphql: missing courseId variable"));
    };
    let Some(course_id) = parse_legacy_id(&raw_id) else {
        return null_legacy_node(req, "legacyNode");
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
        return Err(Fallback("graphql: missing courseId variable"));
    };
    let Some(course_id) = parse_legacy_id(&raw_id) else {
        return null_legacy_node(req, "legacyNode");
    };
    let Some((course, _facts)) = load_readable_course(req, course_id).await? else {
        return null_legacy_node(req, "legacyNode");
    };

    let pool = req.call.ctx.app.db.default_pool();
    let folders = gdb::active_course_folders(pool, course.id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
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
        .map_err(|_| Fallback("graphql: folder policy load error"))?;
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
        .map_err(|_| Fallback("graphql: folder policy eval error"))?;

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
        return Err(Fallback("graphql: missing courseId variable"));
    };
    let Some(course_id) = parse_legacy_id(&raw_id) else {
        return null_legacy_node(req, "course");
    };
    let Some((course, _facts)) = load_readable_course(req, course_id).await? else {
        return null_legacy_node(req, "course");
    };

    let pool = req.call.ctx.app.db.default_pool();
    let groups = gdb::available_assignment_groups(pool, course.id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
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

async fn get_pages(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return Err(Fallback("graphql: missing courseId variable"));
    };
    let Some(course_id) = parse_legacy_id(&raw_id) else {
        return null_legacy_node(req, "course");
    };
    let Some((course, facts)) = load_readable_course(req, course_id).await? else {
        return null_legacy_node(req, "course");
    };

    let Some(wiki_id) = course.wiki_id else {
        // Course without wiki yet: `course.wiki` lazily creates one in Rails.
        return Err(Fallback("graphql: course without wiki"));
    };
    let can_view_unpub = course_has_any_right(
        req,
        &facts,
        course.id,
        &["read_as_admin", "view_unpublished_items", "manage_wiki_update"],
    )
    .await?;
    let search_like = var_str(&req.variables, "searchTerm")
        .filter(|s| !s.is_empty())
        .map(gdb::wildcard_like);
    let after = var_str(&req.variables, "after");

    let pool = req.call.ctx.app.db.default_pool();
    let pages = gdb::course_wiki_pages(pool, wiki_id, can_view_unpub, search_like.as_deref())
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    if !can_view_unpub && pages.iter().any(|p| p.only_visible_to_overrides) {
        return Err(Fallback("graphql: page DA overrides for student"));
    }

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

async fn get_discussions(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return Err(Fallback("graphql: missing courseId variable"));
    };
    let Some(course_id) = parse_legacy_id(&raw_id) else {
        return null_legacy_node(req, "course");
    };
    let Some((course, facts)) = load_readable_course(req, course_id).await? else {
        return null_legacy_node(req, "course");
    };

    let can_admin = course_has_any_right(
        req,
        &facts,
        course.id,
        &["read_as_admin", "manage_forum"],
    )
    .await?;
    let search_like = var_str(&req.variables, "searchTerm")
        .filter(|s| !s.is_empty())
        .map(gdb::wildcard_like);
    let after = var_str(&req.variables, "after");

    let pool = req.call.ctx.app.db.default_pool();
    let topics = gdb::course_discussions(pool, course.id, can_admin, search_like.as_deref())
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    if !can_admin
        && topics
            .iter()
            .any(|t| t.only_visible_to_overrides || t.is_section_specific || t.assignment_id.is_some())
    {
        return Err(Fallback("graphql: discussion student DA/section scoping"));
    }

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
        return Err(Fallback("graphql: missing courseId variable"));
    };
    let Some(course_id) = parse_legacy_id(&raw_id) else {
        return null_legacy_node(req, "course");
    };
    let Some((course, facts)) = load_readable_course(req, course_id).await? else {
        return null_legacy_node(req, "course");
    };

    let can_admin = course_has_any_right(req, &facts, course.id, &["read_as_admin"]).await?;
    if !can_admin {
        return Err(Fallback("graphql: GetFilesQuery non-admin visibility"));
    }
    let search_like = var_str(&req.variables, "searchTerm")
        .filter(|s| !s.is_empty())
        .map(gdb::wildcard_like);
    let after = var_str(&req.variables, "after");

    let pool = req.call.ctx.app.db.default_pool();
    let files = gdb::course_files(pool, course.id, search_like.as_deref())
        .await
        .map_err(|_| Fallback("graphql: db error"))?;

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

async fn get_quizzes(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return Err(Fallback("graphql: missing courseId variable"));
    };
    let Some(course_id) = parse_legacy_id(&raw_id) else {
        return null_legacy_node(req, "course");
    };
    let Some((course, facts)) = load_readable_course(req, course_id).await? else {
        return null_legacy_node(req, "course");
    };

    let pool = req.call.ctx.app.db.default_pool();
    if gdb::course_has_lti_quizzes(pool, course.id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    {
        return Err(Fallback("graphql: course has New Quizzes LTI assignments"));
    }

    let can_admin = course_has_any_right(req, &facts, course.id, &["read_as_admin"]).await?;
    let search_like = var_str(&req.variables, "searchTerm")
        .filter(|s| !s.is_empty())
        .map(gdb::wildcard_like);
    let after = var_str(&req.variables, "after");

    let all_quizzes = gdb::course_quizzes(pool, course.id, search_like.as_deref())
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    if !can_admin
        && all_quizzes
            .iter()
            .any(|q| q.only_visible_to_overrides || q.workflow_state == "created")
    {
        return Err(Fallback("graphql: quiz student DA scoping"));
    }
    let quizzes: Vec<gdb::QuizRow> = if can_admin {
        all_quizzes
    } else {
        all_quizzes
            .into_iter()
            .filter(|q| q.workflow_state == "available")
            .collect()
    };

    let page = paginate_connection(
        &quizzes,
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
        n.insert(
            "published".into(),
            Value::Bool(q.workflow_state == "available"),
        );
        n.insert("quizType".into(), Value::String("quiz".into()));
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

async fn get_assignments(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return Err(Fallback("graphql: missing courseId variable"));
    };
    let Some(course_id) = parse_legacy_id(&raw_id) else {
        return null_legacy_node(req, "course");
    };
    let Some((course, facts)) = load_readable_course(req, course_id).await? else {
        return null_legacy_node(req, "course");
    };
    check_utc_timezone(req, &course).await?;

    let pool = req.call.ctx.app.db.default_pool();
    if gdb::course_has_grading_periods(pool, course.id, course.root_account_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    {
        return Err(Fallback("graphql: course has grading periods"));
    }

    let can_view_unpub = course_has_any_right(
        req,
        &facts,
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
                .map_err(|_| Fallback("graphql: site_admin flag target"))?;
            env.feature_enabled(&sa, "hide_zero_point_quizzes_option")
                .await
                .unwrap_or(false)
        }
        None => false,
    };

    let search_like = var_str(&req.variables, "searchTerm")
        .filter(|s| !s.is_empty())
        .map(gdb::wildcard_like);
    let after = var_str(&req.variables, "after");

    let assignments = gdb::course_assignments(
        pool,
        course.id,
        can_view_unpub,
        exclude_hidden,
        search_like.as_deref(),
    )
    .await
    .map_err(|_| Fallback("graphql: db error"))?;

    if !can_view_unpub && assignments.iter().any(|a| a.only_visible_to_overrides) {
        return Err(Fallback("graphql: assignment student DA scoping"));
    }

    let page = paginate_connection(
        &assignments,
        Some(25),
        after,
        None,
        None,
        DEFAULT_MAX_PAGE_SIZE,
    );

    let page_ids: Vec<i64> = page.edges.iter().map(|(_, a)| a.id).collect();
    if gdb::assignments_have_active_overrides(pool, &page_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    {
        return Err(Fallback("graphql: assignment dueAt with overrides"));
    }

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
        n.insert("dueAt".into(), opt_iso8601_utc(a.due_at));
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

async fn get_modules(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return Err(Fallback("graphql: missing courseId variable"));
    };
    let Some(course_id) = parse_legacy_id(&raw_id) else {
        return null_legacy_node(req, "legacyNode");
    };
    let Some((course, facts)) = load_readable_course(req, course_id).await? else {
        return null_legacy_node(req, "legacyNode");
    };
    check_utc_timezone(req, &course).await?;

    let pool = req.call.ctx.app.db.default_pool();
    // Teachers/admins do not trigger `ModuleProgressionLoader#evaluate!` writes
    // and see all non-deleted module items (`view_unpublished_items` + `read_as_admin`).
    let is_teacher_admin =
        course_has_any_right(req, &facts, course.id, &["read_as_admin"]).await?;
    let is_student =
        course_has_any_right(req, &facts, course.id, &["participate_as_student"]).await?;
    if is_student || !is_teacher_admin {
        return Err(Fallback("graphql: GetModulesQuery non-admin student/observer path"));
    }
    if gdb::has_observer_enrollments(pool, course.id, req.user_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    {
        return Err(Fallback("graphql: GetModulesQuery observer path"));
    }

    let modules = gdb::course_modules(pool, course.id, true)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let cursor = var_str(&req.variables, "cursor");
    let page = paginate_connection(
        &modules,
        Some(100),
        cursor,
        None,
        None,
        DEFAULT_MAX_PAGE_SIZE,
    );

    let mod_ids: Vec<i64> = page.edges.iter().map(|(_, m)| m.id).collect();
    let override_ids: HashSet<i64> = gdb::modules_with_active_overrides(pool, &mod_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
        .into_iter()
        .collect();
    let progs: HashMap<i64, gdb::ModuleProgressionRow> =
        gdb::module_progressions_for_user(pool, &mod_ids, req.user_id)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
            .into_iter()
            .map(|p| (p.context_module_id, p))
            .collect();
    let tags = gdb::module_content_tags(pool, &mod_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;

    let mut tag_ids_by_mod: HashMap<i64, HashSet<i64>> = HashMap::new();
    let mut tag_count_by_mod: HashMap<i64, usize> = HashMap::new();
    for t in &tags {
        if let Some(mid) = t.context_module_id {
            tag_ids_by_mod.entry(mid).or_default().insert(t.id);
            *tag_count_by_mod.entry(mid).or_insert(0) += 1;
        }
    }

    let mut edges = Vec::with_capacity(page.edges.len());
    for (idx, m) in page.edges {
        let prereqs = mdb::parse_prerequisites(m.prerequisites.as_deref())
            .map_err(|_| Fallback("graphql: prerequisites yaml"))?;
        let prereq_vals: Vec<Value> = prereqs
            .into_iter()
            .map(|p| {
                let mut pm = Map::new();
                pm.insert("id".into(), Value::String(p.id.to_string()));
                pm.insert("name".into(), Value::String(p.name.unwrap_or_default()));
                pm.insert("type".into(), Value::String(p.kind));
                Value::Object(pm)
            })
            .collect();

        let reqs = mdb::parse_completion_requirements(m.completion_requirements.as_deref())
            .map_err(|_| Fallback("graphql: completion_requirements yaml"))?;
        let visible_set = tag_ids_by_mod.get(&m.id);
        let req_vals: Vec<Value> = reqs
            .into_iter()
            .filter(|r| visible_set.is_some_and(|s| s.contains(&r.id)))
            .map(|r| {
                let mut rm = Map::new();
                rm.insert("id".into(), Value::String(r.id.to_string()));
                rm.insert("type".into(), Value::String(r.kind));
                rm.insert(
                    "minScore".into(),
                    r.min_score
                        .and_then(serde_json::Number::from_f64)
                        .map(Value::Number)
                        .unwrap_or(Value::Null),
                );
                rm.insert(
                    "minPercentage".into(),
                    r.min_percentage
                        .and_then(serde_json::Number::from_f64)
                        .map(Value::Number)
                        .unwrap_or(Value::Null),
                );
                Value::Object(rm)
            })
            .collect();

        let prog_val = match progs.get(&m.id) {
            Some(p) => {
                let mut pm = Map::new();
                pm.insert(
                    "id".into(),
                    Value::String(encode_relay_id("ModuleProgression", p.id)),
                );
                pm.insert("_id".into(), Value::String(p.id.to_string()));
                pm.insert(
                    "collapsed".into(),
                    p.collapsed.map(Value::Bool).unwrap_or(Value::Null),
                );
                Value::Object(pm)
            }
            None => Value::Null,
        };

        let items_count = *tag_count_by_mod.get(&m.id).unwrap_or(&0) as i64;
        // Exact selection order of GetModulesQuery.graphql:
        let mut n = Map::new();
        n.insert("id".into(), Value::String(encode_relay_id("Module", m.id)));
        n.insert("_id".into(), Value::String(m.id.to_string()));
        n.insert(
            "name".into(),
            m.name.clone().map(Value::String).unwrap_or(Value::Null),
        );
        n.insert(
            "moduleItemsTotalCount".into(),
            Value::Number(items_count.into()),
        );
        n.insert(
            "position".into(),
            m.position
                .map(|p| Value::Number(p.into()))
                .unwrap_or(Value::Null),
        );
        n.insert("published".into(), Value::Bool(m.workflow_state == "active"));
        n.insert("unlockAt".into(), opt_iso8601_utc(m.unlock_at));
        n.insert(
            "requirementCount".into(),
            m.requirement_count
                .map(|c| Value::Number(c.into()))
                .unwrap_or(Value::Null),
        );
        n.insert(
            "requireSequentialProgress".into(),
            m.require_sequential_progress
                .map(Value::Bool)
                .unwrap_or(Value::Null),
        );
        n.insert(
            "hasActiveOverrides".into(),
            Value::Bool(override_ids.contains(&m.id)),
        );
        n.insert("prerequisites".into(), Value::Array(prereq_vals));
        n.insert("completionRequirements".into(), Value::Array(req_vals));
        n.insert("progression".into(), prog_val);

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

    let mut node = Map::new();
    node.insert("modulesConnection".into(), Value::Object(conn));
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 11. GetModuleItemTitlesQuery
// ============================================================================

async fn get_module_item_titles(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "moduleId") else {
        return Err(Fallback("graphql: missing moduleId variable"));
    };
    let Some(mod_id) = parse_legacy_id(&raw_id) else {
        return null_legacy_node(req, "legacyNode");
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(cm) = gdb::find_module(pool, mod_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    else {
        return Err(Fallback("graphql: missing module"));
    };
    if cm.context_type != "Course" || cm.workflow_state == "deleted" {
        return null_legacy_node(req, "legacyNode");
    }

    // Authorize `ContextModule#grants_right?(user, :read)` via `canvas_policy::modules_facts`.
    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(cm.context_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(|_| Fallback("graphql: policy load error"))?;
    modules_facts::load_into(pool, &mut facts, &[cm.id], &[])
        .await
        .map_err(|_| Fallback("graphql: module policy load error"))?;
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
                .is_some_and(|m| p.grants(m, Some(UserId(req.user_id)), "read"));
            let a = facts
                .courses
                .get(&CourseId(cm.context_id))
                .is_some_and(|c| p.grants(c, Some(UserId(req.user_id)), "read_as_admin"));
            (r, a)
        })
        .await
        .map_err(|_| Fallback("graphql: policy eval error"))?;
    if !can_read {
        return null_legacy_node(req, "legacyNode");
    }
    if !is_admin {
        return Err(Fallback("graphql: GetModuleItemTitlesQuery non-admin visibility"));
    }

    let tags = gdb::module_content_tags(pool, &[cm.id])
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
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
        .map_err(|_| Fallback("graphql: db error"))?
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
        return Err(Fallback("graphql: ReorderModuleItems missing input"));
    };
    let Some(raw_course_id) = var_id(input, "courseId") else {
        return Err(Fallback("graphql: ReorderModuleItems missing courseId"));
    };
    let Some(raw_module_id) = var_id(input, "moduleId") else {
        return Err(Fallback("graphql: ReorderModuleItems missing moduleId"));
    };
    let Some(Value::Array(raw_item_ids)) = input.get("itemIds") else {
        return Err(Fallback("graphql: ReorderModuleItems missing itemIds"));
    };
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
        let s = match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => return Err(Fallback("graphql: ReorderModuleItems bad itemId")),
        };
        match parse_relay_or_legacy_id(&s, "ContentTag") {
            Ok(id) => item_ids.push(id),
            Err(msg) => return Ok(reorder_exec_error(req, &msg)),
        }
    }

    let pool = req.call.ctx.app.db.default_pool();
    let Some(course) = gdb::find_course(pool, course_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    else {
        return Ok(reorder_exec_error(req, "not found"));
    };
    let Some(target_mod) = gdb::find_module(pool, module_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
        .filter(|m| m.context_type == "Course" && m.context_id == course.id)
    else {
        return Ok(reorder_exec_error(req, "not found"));
    };
    let source_mod = match old_module_id {
        Some(oid) if oid != target_mod.id => {
            let Some(m) = gdb::find_module(pool, oid)
                .await
                .map_err(|_| Fallback("graphql: db error"))?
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
        .map_err(|_| Fallback("graphql: policy load error"))?;
    modules_facts::load_into(pool, &mut facts, &mod_ids, &[])
        .await
        .map_err(|_| Fallback("graphql: module policy load error"))?;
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
        .map_err(|_| Fallback("graphql: policy eval error"))?;
    if !authorized {
        return Ok(reorder_exec_error(req, "not found"));
    }

    // Check `update_could_be_locked` complexity: if moving between modules where
    // unlock_at/prerequisites exist, fall back to Rails so `could_be_locked` updates match.
    let mut tx = pool
        .begin()
        .await
        .map_err(|_| Fallback("graphql: tx begin error"))?;
    if source_mod.id != target_mod.id
        && gdb::module_tags_with_could_be_locked(&mut tx, &item_ids)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
    {
        let _ = tx.rollback().await;
        return Err(Fallback("graphql: ReorderModuleItems could_be_locked"));
    }

    let items = gdb::tags_by_ids_in_course(&mut tx, course.id, &item_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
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
                .map_err(|_| Fallback("graphql: db error"))?;
        } else if let Some(tp) = target_position {
            if item_pos < tp {
                let max_pos = gdb::max_active_module_tag_position(&mut tx, target_mod.id)
                    .await
                    .map_err(|_| Fallback("graphql: db error"))?;
                if tp < max_pos {
                    position -= 1;
                }
            }
        }
        gdb::update_tag_module_and_position(&mut tx, item.id, target_mod.id, position, now)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
        if old_mid != target_mod.id && !touched_ids.contains(&old_mid) {
            touched_ids.push(old_mid);
        }
    }

    for &mid in &touched_ids {
        gdb::reindex_module_tags(&mut tx, mid, now)
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
    }
    gdb::touch_context_modules(&mut tx, &touched_ids, now)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    gdb::touch_course(&mut tx, course.id, now)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    tx.commit()
        .await
        .map_err(|_| Fallback("graphql: tx commit error"))?;

    let target_tags = gdb::module_content_tags(pool, &[target_mod.id])
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let target_val = serialize_reorder_module(&target_mod, &target_tags);
    let old_val = if source_mod.id == target_mod.id {
        Value::Null
    } else {
        let old_tags = gdb::module_content_tags(pool, &[source_mod.id])
            .await
            .map_err(|_| Fallback("graphql: db error"))?;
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
