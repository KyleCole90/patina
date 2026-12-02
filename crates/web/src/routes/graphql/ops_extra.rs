//! Additional high-volume GraphQL operations across `courses`, `discussions`,
//! `gradebook`, `groups-collab`, `enrollments`, and `modules`:
//! - `GetCourseStudentQuery`
//! - `GetPreferredLanguage` (plain + Apollo `addTypename`)
//! - `GradebookSectionsQuery`
//! - `GradebookAssignmentGroupsQuery`
//! - `Selective_Release_GetStudentsQuery`
//! - `GetGroupQuery` (plain + Apollo `addTypename`)
//! - `GetModuleItemsQuery` (teacher module items)

use std::collections::HashMap;
use std::sync::OnceLock;

use canvas_db::graphql_rows as gdb;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::modules_facts;
use canvas_policy::Policy;
use chrono::TimeDelta;
use serde_json::{Map, Value, json};

use super::doc::doc_hash;
use super::helpers::{
    DEFAULT_MAX_PAGE_SIZE, data_response, encode_cursor, encode_relay_id, opt_iso8601_utc,
    paginate_connection, parse_relay_or_legacy_id, var_i64, var_id, var_str,
};
use super::{GqlRequest, Outcome, flag_env};
use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;

// ============================================================================
// Known normalized documents
// ============================================================================

const DOC_GET_COURSE_STUDENT: &str = r#"
  query GetCourseStudentQuery($courseId: ID!) {
    legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        name
        submissionStatistics {
          missingSubmissionsCount
          submissionsDueThisWeekCount
        }
        settings {
          showStudentOnlyModuleId
        }
      }
    }
  }
"#;

const DOC_GET_PREFERRED_LANG_PLAIN: &str = r#"
  query GetPreferredLanguage($discussionTopicId: ID!) {
    legacyNode(_id: $discussionTopicId, type: Discussion) {
      ... on Discussion {
        id
        _id
        participant {
          id
          preferredLanguage
        }
      }
    }
    __type(name: "PreferredLanguageType") {
      name
      enumValues {
        name
        description
      }
    }
  }
"#;

const DOC_GET_PREFERRED_LANG_APOLLO: &str = r#"
  query GetPreferredLanguage($discussionTopicId: ID!) {
    legacyNode(_id: $discussionTopicId, type: Discussion) {
      ... on Discussion {
        id
        _id
        participant {
          id
          preferredLanguage
          __typename
        }
        __typename
      }
      __typename
    }
    __type(name: "PreferredLanguageType") {
      name
      enumValues {
        name
        description
        __typename
      }
      __typename
    }
  }
"#;

const DOC_GRADEBOOK_SECTIONS: &str = r#"
  query GradebookSectionsQuery($courseId: ID!, $cursor: String) {
    course(id: $courseId) {
      sectionsConnection(first: 100, after: $cursor) {
        nodes {
          id: _id
          name
        }
        pageInfo {
          hasNextPage
          endCursor
        }
      }
    }
  }
"#;

const DOC_GRADEBOOK_ASSIGNMENT_GROUPS: &str = r#"
  query GradebookAssignmentGroupsQuery($courseId: ID!, $cursor: String) {
    course(id: $courseId) {
      assignmentGroupsConnection(after: $cursor, first: 100) {
        nodes {
          id: _id
          name
          groupWeight
          rules {
            dropHighest
            dropLowest
          }
          sisId
          state
          position
        }
        pageInfo {
          hasNextPage
          endCursor
        }
      }
    }
  }
"#;

const DOC_SELECTIVE_RELEASE_STUDENTS: &str = r#"
  query Selective_Release_GetStudentsQuery($courseId: ID!, $cursor: String) {
    __typename
    legacyNode(_id: $courseId, type: Course) {
      ... on Course {
        id
        name
        enrollmentsConnection(
          filter: {types: StudentEnrollment, states: [invited, active]}
          first: 100
          after: $cursor
        ) {
          edges {
            cursor
            node {
              user {
                id: _id
                name
                sisId
              }
            }
          }
        }
      }
    }
  }
"#;

const DOC_GET_GROUP_PLAIN: &str = r#"
  query GetGroupQuery($groupId: ID!) {
    legacyNode(_id: $groupId, type: Group) {
      ...EditV2Group
    }
  }
  fragment EditV2Group on Group {
    _id
    id
    name
  }
"#;

const DOC_GET_GROUP_APOLLO: &str = r#"
  query GetGroupQuery($groupId: ID!) {
    legacyNode(_id: $groupId, type: Group) {
      ...EditV2Group
      __typename
    }
  }
  fragment EditV2Group on Group {
    _id
    id
    name
    __typename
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

struct ExtraHashes {
    get_course_student: String,
    get_preferred_lang_plain: String,
    get_preferred_lang_apollo: String,
    gradebook_sections: String,
    gradebook_assignment_groups: String,
    selective_release_students: String,
    get_group_plain: String,
    get_group_apollo: String,
    get_module_items: String,
}

fn hashes() -> &'static ExtraHashes {
    static H: OnceLock<ExtraHashes> = OnceLock::new();
    H.get_or_init(|| ExtraHashes {
        get_course_student: doc_hash(DOC_GET_COURSE_STUDENT),
        get_preferred_lang_plain: doc_hash(DOC_GET_PREFERRED_LANG_PLAIN),
        get_preferred_lang_apollo: doc_hash(DOC_GET_PREFERRED_LANG_APOLLO),
        gradebook_sections: doc_hash(DOC_GRADEBOOK_SECTIONS),
        gradebook_assignment_groups: doc_hash(DOC_GRADEBOOK_ASSIGNMENT_GROUPS),
        selective_release_students: doc_hash(DOC_SELECTIVE_RELEASE_STUDENTS),
        get_group_plain: doc_hash(DOC_GET_GROUP_PLAIN),
        get_group_apollo: doc_hash(DOC_GET_GROUP_APOLLO),
        get_module_items: doc_hash(DOC_GET_MODULE_ITEMS),
    })
}

pub(crate) async fn dispatch(req: &GqlRequest) -> Option<Outcome> {
    let h = hashes();
    match req.op_name.as_str() {
        "GetCourseStudentQuery" => Some(if req.doc_hash == h.get_course_student {
            get_course_student(req).await
        } else {
            Err(Fallback("graphql: unrecognized query document"))
        }),
        "GetPreferredLanguage" => Some(if req.doc_hash == h.get_preferred_lang_plain {
            get_preferred_language(req, false).await
        } else if req.doc_hash == h.get_preferred_lang_apollo {
            get_preferred_language(req, true).await
        } else {
            Err(Fallback("graphql: unrecognized query document"))
        }),
        "GradebookSectionsQuery" => Some(if req.doc_hash == h.gradebook_sections {
            gradebook_sections(req).await
        } else {
            Err(Fallback("graphql: unrecognized query document"))
        }),
        "GradebookAssignmentGroupsQuery" => Some(if req.doc_hash == h.gradebook_assignment_groups {
            gradebook_assignment_groups(req).await
        } else {
            Err(Fallback("graphql: unrecognized query document"))
        }),
        "Selective_Release_GetStudentsQuery" => {
            Some(if req.doc_hash == h.selective_release_students {
                selective_release_students(req).await
            } else {
                Err(Fallback("graphql: unrecognized query document"))
            })
        }
        "GetGroupQuery" => Some(if req.doc_hash == h.get_group_plain {
            get_group_query(req, false).await
        } else if req.doc_hash == h.get_group_apollo {
            get_group_query(req, true).await
        } else {
            Err(Fallback("graphql: unrecognized query document"))
        }),
        "GetModuleItemsQuery" => Some(if req.doc_hash == h.get_module_items {
            get_module_items(req).await
        } else {
            Err(Fallback("graphql: unrecognized query document"))
        }),
        _ => None,
    }
}

fn parse_legacy_id(raw: &str) -> Option<i64> {
    if !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()) {
        raw.parse::<i64>().ok()
    } else {
        None
    }
}

fn null_field(req: &GqlRequest, key: &str) -> Outcome {
    let mut data = Map::new();
    data.insert(key.into(), Value::Null);
    Ok(req.call.json(data_response(data)))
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
        accounts: vec![AccountId(req.call.ctx.domain_root_account.id)],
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

// ============================================================================
// 13. GetCourseStudentQuery
// ============================================================================

fn sub_is_excused(s: &gdb::StudentSubmissionStatRow) -> bool {
    s.excused.unwrap_or(false)
}

fn sub_is_graded(s: &gdb::StudentSubmissionStatRow) -> bool {
    sub_is_excused(s) || (s.score.is_some() && s.workflow_state == "graded")
}

fn sub_is_submitted(s: &gdb::StudentSubmissionStatRow) -> bool {
    s.submitted_at.is_some()
        || matches!(s.workflow_state.as_str(), "submitted" | "pending_review")
}

fn sub_expects_submission(s: &gdb::StudentSubmissionStatRow) -> bool {
    if s.assignment_quiz_lti {
        return true;
    }
    let st = s.assignment_submission_types.as_deref().unwrap_or("");
    if st.is_empty() {
        return false;
    }
    !st.split(',').all(|t| matches!(t.trim(), "none" | "not_graded" | "on_paper" | "wiki_page"))
}

fn sub_is_missing(s: &gdb::StudentSubmissionStatRow, now: chrono::NaiveDateTime) -> bool {
    if sub_is_excused(s) {
        return false;
    }
    if s.custom_grade_status_id.is_some() {
        return false;
    }
    if s.grader_id.is_some() && s.late_policy_status.is_none() {
        return false;
    }
    if let Some(lps) = s.late_policy_status.as_deref().filter(|v| !v.is_empty()) {
        return lps == "missing";
    }
    if s.submitted_at.is_some() {
        return false;
    }
    let past_due = s.cached_due_date.is_some_and(|d| d < now);
    if !past_due {
        return false;
    }
    sub_expects_submission(s)
}

async fn get_course_student(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return Err(Fallback("graphql: missing courseId variable"));
    };
    let Some(course_id) = parse_legacy_id(&raw_id) else {
        return null_field(req, "legacyNode");
    };
    let Some((course, _facts)) = load_readable_course(req, course_id).await? else {
        return null_field(req, "legacyNode");
    };

    let pool = req.call.ctx.app.db.default_pool();
    if gdb::has_observer_enrollments(pool, course.id, req.user_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    {
        return Err(Fallback("graphql: GetCourseStudentQuery observer path"));
    }
    if gdb::course_has_grading_periods(pool, course.id, course.root_account_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    {
        return Err(Fallback("graphql: GetCourseStudentQuery grading periods"));
    }

    let subs = gdb::student_course_submissions_for_stats(pool, course.id, req.user_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let now = req.call.ctx.clock.now_naive();
    let end_date = now + TimeDelta::days(7);

    let mut missing_count: i64 = 0;
    let mut due_this_week_count: i64 = 0;
    for s in &subs {
        let missing = sub_is_missing(s, now);
        if missing {
            missing_count += 1;
        }
        if let Some(due) = s.cached_due_date {
            if due >= now
                && due <= end_date
                && !sub_is_submitted(s)
                && !sub_is_graded(s)
                && !sub_is_excused(s)
                && !missing
            {
                due_this_week_count += 1;
            }
        }
    }

    let mut stats = Map::new();
    stats.insert(
        "missingSubmissionsCount".into(),
        Value::Number(missing_count.into()),
    );
    stats.insert(
        "submissionsDueThisWeekCount".into(),
        Value::Number(due_this_week_count.into()),
    );

    let mut settings = Map::new();
    settings.insert(
        "showStudentOnlyModuleId".into(),
        yaml_setting_id_str(course.settings.as_deref(), "show_student_only_module_id"),
    );

    let mut node = Map::new();
    node.insert(
        "name".into(),
        Value::String(course.name.unwrap_or_default()),
    );
    node.insert("submissionStatistics".into(), Value::Object(stats));
    node.insert("settings".into(), Value::Object(settings));

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 14. GetPreferredLanguage (plain + Apollo __typename)
// ============================================================================

/// Exact `Translation.languages` table from Rails (`Types::PreferredLanguageType`).
const PREFERRED_LANGUAGES: &[(&str, &str, &str)] = &[
    ("ca", "CA", "Catalan"),
    ("zh-Hans", "ZH_HANS", "Chinese (Simplified)"),
    ("nl", "NL", "Dutch"),
    ("en", "EN", "English"),
    ("fr", "FR", "French"),
    ("de", "DE", "German"),
    ("pt-BR", "PT_BR", "Portuguese (Brazil)"),
    ("ru", "RU", "Russian"),
    ("es", "ES", "Spanish"),
    ("sv", "SV", "Swedish"),
];

async fn get_preferred_language(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "discussionTopicId") else {
        return Err(Fallback("graphql: missing discussionTopicId variable"));
    };
    let pool = req.call.ctx.app.db.default_pool();

    let legacy_node = match parse_legacy_id(&raw_id) {
        None => Value::Null,
        Some(topic_id) => {
            let topic = gdb::find_discussion_topic_for_node(pool, topic_id)
                .await
                .map_err(|_| Fallback("graphql: db error"))?;
            match topic {
                None => Value::Null,
                Some((id, ctx_type, ctx_id, ws))
                    if ws != "deleted" && (ctx_type == "Course" || ctx_type == "Group") =>
                {
                    let scope = if ctx_type == "Course" {
                        GroupScope {
                            users: vec![UserId(req.user_id)],
                            courses: vec![CourseId(ctx_id)],
                            ..Default::default()
                        }
                    } else {
                        let Some(grp) = gdb::find_group(pool, ctx_id)
                            .await
                            .map_err(|_| Fallback("graphql: db error"))?
                        else {
                            return Ok(req.call.json({
                                let mut ty_obj = Map::new();
                                ty_obj.insert("name".into(), Value::String("PreferredLanguageType".into()));
                                let enum_vals: Vec<Value> = PREFERRED_LANGUAGES
                                    .iter()
                                    .map(|(_, name, desc)| {
                                        let mut ev = Map::new();
                                        ev.insert("name".into(), Value::String((*name).to_string()));
                                        ev.insert("description".into(), Value::String((*desc).to_string()));
                                        if with_typename {
                                            ev.insert("__typename".into(), Value::String("__EnumValue".into()));
                                        }
                                        Value::Object(ev)
                                    })
                                    .collect();
                                ty_obj.insert("enumValues".into(), Value::Array(enum_vals));
                                if with_typename {
                                    ty_obj.insert("__typename".into(), Value::String("__Type".into()));
                                }
                                let mut data = Map::new();
                                data.insert("legacyNode".into(), Value::Null);
                                data.insert("__type".into(), Value::Object(ty_obj));
                                data_response(data)
                            }));
                        };
                        let mut courses = Vec::new();
                        if grp.context_type.as_deref() == Some("Course") {
                            if let Some(cid) = grp.context_id {
                                courses.push(CourseId(cid));
                            }
                        }
                        GroupScope {
                            users: vec![UserId(req.user_id)],
                            courses,
                            groups: vec![grp.id],
                            ..Default::default()
                        }
                    };
                    let mut facts = load_groups(pool, &scope)
                        .await
                        .map_err(|_| Fallback("graphql: policy load error"))?;
                    let cw_scope = CourseworkScope {
                        discussion_topics: vec![id],
                        ..Default::default()
                    };
                    coursework_facts::load(pool, &mut facts, &cw_scope)
                        .await
                        .map_err(|_| Fallback("graphql: coursework policy load error"))?;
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
                        .map_err(|_| Fallback("graphql: policy eval error"))?;
                    if !can_read {
                        Value::Null
                    } else {
                        // `DiscussionType#participant` creates a participant row if absent;
                        // only serve from Rust when the row already exists.
                        let Some(part) =
                            gdb::find_discussion_participant(pool, id, req.user_id)
                                .await
                                .map_err(|_| Fallback("graphql: db error"))?
                        else {
                            return Err(Fallback(
                                "graphql: GetPreferredLanguage create participant",
                            ));
                        };
                        let lang_enum = part.preferred_language.as_deref().and_then(|raw| {
                            PREFERRED_LANGUAGES
                                .iter()
                                .find(|(code, _, _)| *code == raw)
                                .map(|(_, gql_name, _)| Value::String((*gql_name).to_string()))
                        });
                        let mut pm = Map::new();
                        pm.insert(
                            "id".into(),
                            Value::String(encode_relay_id("DiscussionParticipant", part.id)),
                        );
                        pm.insert(
                            "preferredLanguage".into(),
                            lang_enum.unwrap_or(Value::Null),
                        );
                        if with_typename {
                            pm.insert(
                                "__typename".into(),
                                Value::String("DiscussionParticipant".into()),
                            );
                        }

                        let mut dm = Map::new();
                        dm.insert(
                            "id".into(),
                            Value::String(encode_relay_id("Discussion", id)),
                        );
                        dm.insert("_id".into(), Value::String(id.to_string()));
                        dm.insert("participant".into(), Value::Object(pm));
                        if with_typename {
                            dm.insert("__typename".into(), Value::String("Discussion".into()));
                        }
                        Value::Object(dm)
                    }
                }
                Some((_, ctx_type, _, ws)) if ws != "deleted" && ctx_type != "Course" => {
                    return Err(Fallback("graphql: GetPreferredLanguage non-course topic"));
                }
                _ => Value::Null,
            }
        }
    };

    let enum_vals: Vec<Value> = PREFERRED_LANGUAGES
        .iter()
        .map(|(_, name, desc)| {
            let mut ev = Map::new();
            ev.insert("name".into(), Value::String((*name).to_string()));
            ev.insert("description".into(), Value::String((*desc).to_string()));
            if with_typename {
                ev.insert("__typename".into(), Value::String("__EnumValue".into()));
            }
            Value::Object(ev)
        })
        .collect();
    let mut ty_obj = Map::new();
    ty_obj.insert("name".into(), Value::String("PreferredLanguageType".into()));
    ty_obj.insert("enumValues".into(), Value::Array(enum_vals));
    if with_typename {
        ty_obj.insert("__typename".into(), Value::String("__Type".into()));
    }

    let mut data = Map::new();
    data.insert("legacyNode".into(), legacy_node);
    data.insert("__type".into(), Value::Object(ty_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 15. GradebookSectionsQuery
// ============================================================================

async fn gradebook_sections(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return Err(Fallback("graphql: missing courseId variable"));
    };
    let Ok(course_id) = parse_relay_or_legacy_id(&raw_id, "Course") else {
        return Err(Fallback("graphql: invalid courseId"));
    };
    let Some((course, _facts)) = load_readable_course(req, course_id).await? else {
        return null_field(req, "course");
    };

    let pool = req.call.ctx.app.db.default_pool();
    let sections = gdb::active_course_sections(pool, course.id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let cursor = var_str(&req.variables, "cursor");
    let page = paginate_connection(
        &sections,
        Some(100),
        cursor,
        None,
        None,
        DEFAULT_MAX_PAGE_SIZE,
    );

    let nodes: Vec<Value> = page
        .edges
        .into_iter()
        .map(|(_, s)| {
            let mut m = Map::new();
            m.insert("id".into(), Value::String(s.id.to_string()));
            m.insert("name".into(), Value::String(s.name.clone()));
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

    let mut cobj = Map::new();
    cobj.insert("sectionsConnection".into(), Value::Object(conn));
    let mut data = Map::new();
    data.insert("course".into(), Value::Object(cobj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 16. GradebookAssignmentGroupsQuery
// ============================================================================

fn parse_ag_rules(raw: Option<&str>) -> Result<(Option<i64>, Option<i64>), Fallback> {
    let Some(text) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok((None, None));
    };
    // Matches `AssignmentGroup#rules_hash`: newline-separated `key:val` pairs
    // (e.g. `drop_lowest:1\ndrop_highest:2\nnever_drop:12`).
    let mut drop_highest = None;
    let mut drop_lowest = None;
    for line in text.split('\n') {
        if let Some((key, val)) = line.split_once(':') {
            let k = key.trim();
            let v = val.trim();
            if k == "drop_highest" {
                drop_highest = v.parse::<i64>().ok();
            } else if k == "drop_lowest" {
                drop_lowest = v.parse::<i64>().ok();
            }
        }
    }
    Ok((drop_highest, drop_lowest))
}

async fn gradebook_assignment_groups(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return Err(Fallback("graphql: missing courseId variable"));
    };
    let Ok(course_id) = parse_relay_or_legacy_id(&raw_id, "Course") else {
        return Err(Fallback("graphql: invalid courseId"));
    };
    let Some((course, facts)) = load_readable_course(req, course_id).await? else {
        return null_field(req, "course");
    };

    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let can_read_sis = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            facts.courses.get(&CourseId(course.id)).is_some_and(|c| {
                p.grants(c, Some(UserId(req.user_id)), "read_sis")
                    || p.grants(c, Some(UserId(req.user_id)), "manage_sis")
            })
        })
        .await
        .map_err(|_| Fallback("graphql: policy eval error"))?;

    let pool = req.call.ctx.app.db.default_pool();
    let groups = gdb::gradebook_assignment_groups(pool, course.id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let cursor = var_str(&req.variables, "cursor");
    let page = paginate_connection(
        &groups,
        Some(100),
        cursor,
        None,
        None,
        DEFAULT_MAX_PAGE_SIZE,
    );

    let mut nodes = Vec::with_capacity(page.edges.len());
    for (_, ag) in page.edges {
        let (drop_highest, drop_lowest) = parse_ag_rules(ag.rules.as_deref())?;
        let mut rules_obj = Map::new();
        rules_obj.insert(
            "dropHighest".into(),
            drop_highest
                .map(|n| Value::Number(n.into()))
                .unwrap_or(Value::Null),
        );
        rules_obj.insert(
            "dropLowest".into(),
            drop_lowest
                .map(|n| Value::Number(n.into()))
                .unwrap_or(Value::Null),
        );

        let mut n = Map::new();
        n.insert("id".into(), Value::String(ag.id.to_string()));
        n.insert(
            "name".into(),
            ag.name.clone().map(Value::String).unwrap_or(Value::Null),
        );
        n.insert(
            "groupWeight".into(),
            ag.group_weight
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .unwrap_or(Value::Null),
        );
        n.insert("rules".into(), Value::Object(rules_obj));
        n.insert(
            "sisId".into(),
            if can_read_sis {
                ag.sis_source_id
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null)
            } else {
                Value::Null
            },
        );
        n.insert("state".into(), Value::String(ag.workflow_state.clone()));
        n.insert(
            "position".into(),
            ag.position
                .map(|p| Value::Number(p.into()))
                .unwrap_or(Value::Null),
        );
        nodes.push(Value::Object(n));
    }

    let mut pi = Map::new();
    pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    pi.insert(
        "endCursor".into(),
        page.end_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    conn.insert("pageInfo".into(), Value::Object(pi));

    let mut cobj = Map::new();
    cobj.insert("assignmentGroupsConnection".into(), Value::Object(conn));
    let mut data = Map::new();
    data.insert("course".into(), Value::Object(cobj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 17. Selective_Release_GetStudentsQuery
// ============================================================================

async fn selective_release_students(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return Err(Fallback("graphql: missing courseId variable"));
    };
    let legacy_val = match parse_legacy_id(&raw_id) {
        None => Value::Null,
        Some(course_id) => match load_readable_course(req, course_id).await? {
            None => Value::Null,
            Some((course, facts)) => {
                let pool = req.call.ctx.app.db.default_pool();
                let visible_enrollments = super::ops_reads::section_visible_enrollment_ids(req, course.id).await?;

                let env = flag_env(&req.call).await?;
                let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
                let now = req.call.ctx.clock.now_naive();
                let (can_roster, can_sis) = flags
                    .settle(&env, |f| {
                        let p = Policy::new(&facts, f, now);
                        let c = facts.courses.get(&CourseId(course.id));
                        let roster = c.is_some_and(|c| {
                            p.grants(c, Some(UserId(req.user_id)), "read_roster")
                                || p.grants(c, Some(UserId(req.user_id)), "view_all_grades")
                                || p.grants(c, Some(UserId(req.user_id)), "manage_grades")
                        });
                        let acct_sis = facts
                            .accounts
                            .get(&AccountId(req.call.ctx.domain_root_account.id))
                            .is_some_and(|a| {
                                p.grants(a, Some(UserId(req.user_id)), "read_sis")
                                    || p.grants(a, Some(UserId(req.user_id)), "manage_sis")
                            });
                        let course_sis = c.is_some_and(|c| {
                            p.grants(c, Some(UserId(req.user_id)), "read_sis")
                                || p.grants(c, Some(UserId(req.user_id)), "manage_sis")
                        });
                        (roster, acct_sis || course_sis)
                    })
                    .await
                    .map_err(|_| Fallback("graphql: policy eval error"))?;

                let enrollments_conn = if !can_roster {
                    Value::Null
                } else {
                    let rows = gdb::course_student_enrollments(pool, course.id)
                        .await
                        .map_err(|_| Fallback("graphql: db error"))?;
                    let rows: Vec<_> = rows
                        .into_iter()
                        .filter(|r| visible_enrollments.as_ref().is_none_or(|v| v.contains(&r.enrollment_id)))
                        .collect();
                    let cursor = var_str(&req.variables, "cursor");
                    let page = paginate_connection(
                        &rows,
                        Some(100),
                        cursor,
                        None,
                        None,
                        DEFAULT_MAX_PAGE_SIZE,
                    );
                    let sis_map: HashMap<i64, Option<String>> = if can_sis {
                        let uids: Vec<i64> = page.edges.iter().map(|(_, r)| r.user_id).collect();
                        gdb::users_sis_ids(pool, req.call.ctx.domain_root_account.id, &uids)
                            .await
                            .map_err(|_| Fallback("graphql: db error"))?
                            .into_iter()
                            .collect()
                    } else {
                        HashMap::new()
                    };

                    let mut edges = Vec::with_capacity(page.edges.len());
                    for (idx, r) in page.edges {
                        let mut u = Map::new();
                        u.insert("id".into(), Value::String(r.user_id.to_string()));
                        u.insert(
                            "name".into(),
                            r.user_name
                                .clone()
                                .map(Value::String)
                                .unwrap_or(Value::Null),
                        );
                        u.insert(
                            "sisId".into(),
                            sis_map
                                .get(&r.user_id)
                                .and_then(|s| s.clone())
                                .map(Value::String)
                                .unwrap_or(Value::Null),
                        );
                        let mut n = Map::new();
                        n.insert("user".into(), Value::Object(u));
                        let mut e = Map::new();
                        e.insert("cursor".into(), Value::String(encode_cursor(idx)));
                        e.insert("node".into(), Value::Object(n));
                        edges.push(Value::Object(e));
                    }
                    let mut conn = Map::new();
                    conn.insert("edges".into(), Value::Array(edges));
                    Value::Object(conn)
                };

                let mut cobj = Map::new();
                cobj.insert(
                    "id".into(),
                    Value::String(encode_relay_id("Course", course.id)),
                );
                cobj.insert(
                    "name".into(),
                    Value::String(course.name.unwrap_or_default()),
                );
                cobj.insert("enrollmentsConnection".into(), enrollments_conn);
                Value::Object(cobj)
            }
        },
    };

    let mut data = Map::new();
    data.insert("__typename".into(), Value::String("Query".into()));
    data.insert("legacyNode".into(), legacy_val);
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 18. GetGroupQuery (plain + Apollo __typename)
// ============================================================================

async fn get_group_query(req: &GqlRequest, with_typename: bool) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "groupId") else {
        return Err(Fallback("graphql: missing groupId variable"));
    };
    let Some(group_id) = parse_legacy_id(&raw_id) else {
        return null_field(req, "legacyNode");
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(grp) = gdb::find_group(pool, group_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    else {
        return null_field(req, "legacyNode");
    };
    let mut courses = vec![];
    if grp.context_type.as_deref() == Some("Course") {
        if let Some(cid) = grp.context_id {
            courses.push(CourseId(cid));
        }
    }
    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses,
        groups: vec![grp.id],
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
                .group_facts
                .groups
                .get(&grp.id)
                .is_some_and(|g| p.grants(g, Some(UserId(req.user_id)), "read"))
        })
        .await
        .map_err(|_| Fallback("graphql: policy eval error"))?;
    if !can_read {
        return null_field(req, "legacyNode");
    }

    let mut node = Map::new();
    node.insert("_id".into(), Value::String(grp.id.to_string()));
    node.insert("id".into(), Value::String(encode_relay_id("Group", grp.id)));
    node.insert(
        "name".into(),
        grp.name.map(Value::String).unwrap_or(Value::Null),
    );
    if with_typename {
        node.insert("__typename".into(), Value::String("Group".into()));
    }
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 19. GetModuleItemsQuery (teacher module items)
// ============================================================================

async fn get_module_items(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "moduleId") else {
        return Err(Fallback("graphql: missing moduleId variable"));
    };
    let Some(mod_id) = parse_legacy_id(&raw_id) else {
        return null_field(req, "legacyNode");
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(cm) = gdb::find_module(pool, mod_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    else {
        return Err(Fallback("graphql: missing module"));
    };
    if cm.context_type != "Course" || cm.workflow_state == "deleted" {
        return null_field(req, "legacyNode");
    }
    let Some(course) = gdb::find_course(pool, cm.context_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
    else {
        return null_field(req, "legacyNode");
    };

    let is_utc = |tz: Option<&str>| matches!(tz, None | Some("") | Some("UTC") | Some("Etc/UTC"));
    if !is_utc(course.time_zone.as_deref()) {
        return Err(Fallback("graphql: GetModuleItemsQuery non-UTC course tz"));
    }
    let user_tz = gdb::user_time_zone(pool, req.user_id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    if !is_utc(user_tz.as_deref()) {
        return Err(Fallback("graphql: GetModuleItemsQuery non-UTC user tz"));
    }

    let bp_status = canvas_db::master_courses::course_blueprint_status(pool, course.id)
        .await
        .map_err(|_| Fallback("graphql: db error"))?;

    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(course.id)],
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
    let (can_read, is_admin, can_manage_assign_to_course) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let r = facts
                .modules
                .context_modules
                .get(&cm.id)
                .is_some_and(|m| p.grants(m, Some(UserId(req.user_id)), "read"));
            let c = facts.courses.get(&CourseId(course.id));
            let a = c.is_some_and(|c| p.grants(c, Some(UserId(req.user_id)), "read_as_admin"));
            let mat = c.is_some_and(|c| {
                p.grants(c, Some(UserId(req.user_id)), "manage_assignments_edit")
            });
            (r, a, mat)
        })
        .await
        .map_err(|_| Fallback("graphql: policy eval error"))?;
    if !can_read {
        return null_field(req, "legacyNode");
    }
    if !is_admin {
        return Err(Fallback("graphql: GetModuleItemsQuery non-admin visibility"));
    }

    let tags = gdb::module_content_tags(pool, &[cm.id])
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    let first = var_i64(&req.variables, "first");
    let cursor = var_str(&req.variables, "cursor");
    let page = paginate_connection(&tags, first, cursor, None, None, DEFAULT_MAX_PAGE_SIZE);

    let mut asgn_ids = vec![];
    let mut page_ids = vec![];
    let mut disc_ids = vec![];
    let mut quiz_ids = vec![];
    for (_, t) in &page.edges {
        match t.content_type.as_deref() {
            Some("Assignment") => {
                if let Some(cid) = t.content_id {
                    asgn_ids.push(cid);
                }
            }
            Some("WikiPage") => {
                if let Some(cid) = t.content_id {
                    page_ids.push(cid);
                }
            }
            Some("DiscussionTopic") => {
                if let Some(cid) = t.content_id {
                    disc_ids.push(cid);
                }
            }
            Some("Quizzes::Quiz") => {
                if let Some(cid) = t.content_id {
                    quiz_ids.push(cid);
                }
            }
            Some("Attachment") => {
                return Err(Fallback("graphql: GetModuleItemsQuery File item"));
            }
            Some("ContextExternalTool") => {
                if t.content_id.unwrap_or(0) != 0 {
                    return Err(Fallback("graphql: GetModuleItemsQuery ExternalTool item"));
                }
            }
            Some("ContextModuleSubHeader") | Some("ExternalUrl") => {}
            _ => return Err(Fallback("graphql: GetModuleItemsQuery unknown item type")),
        }
    }

    let asgns: HashMap<i64, gdb::ModuleItemAssignmentRow> =
        gdb::module_item_assignments(pool, &asgn_ids)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
            .into_iter()
            .map(|r| (r.id, r))
            .collect();
    let wpages: HashMap<i64, gdb::ModuleItemPageRow> = gdb::module_item_pages(pool, &page_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
        .into_iter()
        .map(|r| (r.id, r))
        .collect();
    let discs: HashMap<i64, gdb::ModuleItemDiscussionRow> =
        gdb::module_item_discussions(pool, &disc_ids)
            .await
            .map_err(|_| Fallback("graphql: db error"))?
            .into_iter()
            .map(|r| (r.id, r))
            .collect();
    let quizzes: HashMap<i64, gdb::ModuleItemQuizRow> = gdb::module_item_quizzes(pool, &quiz_ids)
        .await
        .map_err(|_| Fallback("graphql: db error"))?
        .into_iter()
        .map(|r| (r.id, r))
        .collect();

    // Check module-level overrides too: if module itself has active overrides,
    // `assignedToDates` merges module overrides onto items -> fall back to Rails.
    let mod_overrides = gdb::modules_with_active_overrides(pool, &[cm.id])
        .await
        .map_err(|_| Fallback("graphql: db error"))?;
    if !mod_overrides.is_empty() && (!asgn_ids.is_empty() || !disc_ids.is_empty() || !quiz_ids.is_empty()) {
        return Err(Fallback("graphql: GetModuleItemsQuery module overrides"));
    }

    // Load `canManageAssignTo` policy for assignments/discussions/pages via coursework/wiki policy
    // only when needed, or fall back if any item has complex overrides/submissions/checkpoints.
    for a in asgns.values() {
        if a.has_overrides
            || a.has_submissions
            || a.has_sub_assignments
            || a.only_visible_to_overrides
            || (a.is_external_tool_tag && !a.quiz_lti)
        {
            return Err(Fallback("graphql: GetModuleItemsQuery complex assignment item"));
        }
    }
    for d in discs.values() {
        if d.assignment_id.is_some() || d.has_overrides || d.has_entries || d.only_visible_to_overrides {
            return Err(Fallback("graphql: GetModuleItemsQuery complex discussion item"));
        }
    }
    for q in quizzes.values() {
        if q.has_overrides || q.has_quiz_submissions || q.only_visible_to_overrides || q.assignment_id.is_some() {
            return Err(Fallback("graphql: GetModuleItemsQuery complex quiz item"));
        }
    }
    for wp in wpages.values() {
        if wp.only_visible_to_overrides || wp.front_page {
            return Err(Fallback("graphql: GetModuleItemsQuery complex page item"));
        }
    }

    let mc_restrictions_map: std::collections::HashMap<i64, canvas_db::master_courses::Restrictions> =
        if !matches!(bp_status, canvas_db::master_courses::BlueprintStatus::None) {
            let valid_tag_ids: Vec<i64> = page
                .edges
                .iter()
                .filter(|(_, t)| {
                    matches!(
                        t.content_type.as_deref(),
                        Some("Assignment" | "Attachment" | "DiscussionTopic" | "Quizzes::Quiz" | "WikiPage")
                    )
                })
                .map(|(_, t)| t.id)
                .collect();
            if valid_tag_ids.is_empty() {
                std::collections::HashMap::new()
            } else {
                let rows = match bp_status {
                    canvas_db::master_courses::BlueprintStatus::Master => {
                        canvas_db::modules_rows::fetch_module_item_restrictions_for_master(
                            pool,
                            &valid_tag_ids,
                        )
                        .await
                        .map_err(|_| Fallback("graphql: db error"))?
                    }
                    canvas_db::master_courses::BlueprintStatus::Child => {
                        canvas_db::modules_rows::fetch_module_item_restrictions_for_child(
                            pool,
                            &valid_tag_ids,
                        )
                        .await
                        .map_err(|_| Fallback("graphql: db error"))?
                    }
                    canvas_db::master_courses::BlueprintStatus::None => Vec::new(),
                };
                rows.into_iter()
                    .map(|(tid, raw)| {
                        (
                            tid,
                            canvas_db::master_courses::Restrictions::parse_or_empty(raw.as_deref()),
                        )
                    })
                    .collect()
            }
        } else {
            std::collections::HashMap::new()
        };

    let origin = &req.call.origin;
    let mut edges = Vec::with_capacity(page.edges.len());
    for (idx, t) in page.edges {
        let item_mc_r = mc_restrictions_map.get(&t.id);
        let item_locked = item_mc_r.is_some_and(|r| r.any_truthy());
        let item_mc_json = match item_mc_r {
            Some(r) => {
                let opt_b = |k: &str| {
                    r.get(k)
                        .map(|v| Value::Bool(v.is_truthy()))
                        .unwrap_or(Value::Null)
                };
                let mut rm = Map::new();
                rm.insert("content".into(), opt_b("content"));
                rm.insert("points".into(), opt_b("points"));
                rm.insert("availabilityDates".into(), opt_b("availability_dates"));
                rm.insert("settings".into(), opt_b("settings"));
                rm.insert("dueDates".into(), opt_b("due_dates"));
                rm.insert("all".into(), opt_b("all"));
                Value::Object(rm)
            }
            None => Value::Null,
        };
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
                let mut m = Map::new();
                m.insert(
                    "title".into(),
                    t.title.clone().map(Value::String).unwrap_or(Value::Null),
                );
                m.insert("type".into(), Value::String("ModuleExternalTool".into()));
                m.insert("canUnpublish".into(), Value::Bool(true));
                m.insert("graded".into(), Value::Bool(false));
                Value::Object(m)
            }
            Some("WikiPage") => {
                let Some(wp) = t.content_id.and_then(|cid| wpages.get(&cid)) else {
                    return Err(Fallback("graphql: GetModuleItemsQuery missing page"));
                };
                let mut m = Map::new();
                m.insert("_id".into(), Value::String(wp.id.to_string()));
                m.insert("id".into(), Value::String(encode_relay_id("Page", wp.id)));
                m.insert(
                    "title".into(),
                    wp.title.clone().map(Value::String).unwrap_or(Value::Null),
                );
                m.insert("canUnpublish".into(), Value::Bool(true));
                m.insert("type".into(), Value::String("Page".into()));
                m.insert("isLockedByMasterCourse".into(), Value::Bool(item_locked));
                m.insert("canDuplicate".into(), Value::Bool(true));
                m.insert(
                    "canManageAssignTo".into(),
                    Value::Bool(can_manage_assign_to_course),
                );
                m.insert("graded".into(), Value::Bool(false));
                Value::Object(m)
            }
            Some("Assignment") => {
                let Some(a) = t.content_id.and_then(|cid| asgns.get(&cid)) else {
                    return Err(Fallback("graphql: GetModuleItemsQuery missing assignment"));
                };
                let is_new_quiz =
                    a.quiz_lti && a.submission_types.as_deref() == Some("external_tool");
                let graded = a.grading_type.as_deref() != Some("not_graded");
                let base_date = base_assigned_to_date(a.due_at, a.unlock_at, a.lock_at);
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
                m.insert("dueAt".into(), opt_iso8601_utc(a.due_at));
                m.insert("lockAt".into(), opt_iso8601_utc(a.lock_at));
                m.insert("unlockAt".into(), opt_iso8601_utc(a.unlock_at));
                m.insert("isNewQuiz".into(), Value::Bool(is_new_quiz));
                m.insert("canUnpublish".into(), Value::Bool(true));
                m.insert("isLockedByMasterCourse".into(), Value::Bool(item_locked));
                m.insert(
                    "canDuplicate".into(),
                    Value::Bool(a.submission_types.as_deref() != Some("online_quiz")),
                );
                m.insert(
                    "canManageAssignTo".into(),
                    Value::Bool(can_manage_assign_to_course),
                );
                m.insert("assignmentOverrides".into(), json!({"edges": []}));
                m.insert("assignedToDates".into(), Value::Array(vec![base_date]));
                m.insert("submissionsConnection".into(), json!({"nodes": []}));
                Value::Object(m)
            }
            Some("DiscussionTopic") => {
                let Some(d) = t.content_id.and_then(|cid| discs.get(&cid)) else {
                    return Err(Fallback("graphql: GetModuleItemsQuery missing discussion"));
                };
                let can_manage_at = can_manage_assign_to_course && d.group_category_id.is_none();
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
                m.insert("lockAt".into(), opt_iso8601_utc(d.lock_at));
                m.insert("todoDate".into(), opt_iso8601_utc(d.todo_date));
                m.insert(
                    "discussionType".into(),
                    d.discussion_type
                        .clone()
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                );
                m.insert("canUnpublish".into(), Value::Bool(true));
                m.insert("isLockedByMasterCourse".into(), Value::Bool(item_locked));
                m.insert("canDuplicate".into(), Value::Bool(true));
                m.insert("canManageAssignTo".into(), Value::Bool(can_manage_at));
                m.insert("graded".into(), Value::Bool(false));
                m.insert(
                    "replyToEntryRequiredCount".into(),
                    d.reply_to_entry_required_count
                        .map(|n| Value::Number(n.into()))
                        .unwrap_or(Value::Null),
                );
                m.insert("submissionsConnection".into(), Value::Null);
                m.insert("checkpoints".into(), Value::Array(vec![]));
                m.insert("assignment".into(), Value::Null);
                m.insert("assignedToDates".into(), Value::Null);
                Value::Object(m)
            }
            Some("Quizzes::Quiz") => {
                let Some(q) = t.content_id.and_then(|cid| quizzes.get(&cid)) else {
                    return Err(Fallback("graphql: GetModuleItemsQuery missing quiz"));
                };
                let graded = matches!(
                    q.quiz_type.as_deref(),
                    Some("assignment" | "graded_survey")
                );
                let base_date = base_assigned_to_date(q.due_at, q.unlock_at, q.lock_at);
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
                m.insert("canUnpublish".into(), Value::Bool(true));
                m.insert("isLockedByMasterCourse".into(), Value::Bool(item_locked));
                m.insert("canDuplicate".into(), Value::Bool(false));
                m.insert(
                    "canManageAssignTo".into(),
                    Value::Bool(can_manage_assign_to_course),
                );
                m.insert("graded".into(), Value::Bool(graded));
                m.insert("assignedToDates".into(), Value::Array(vec![base_date]));
                m.insert("submissionsConnection".into(), Value::Null);
                Value::Object(m)
            }
            _ => unreachable!(),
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
        n.insert("masterCourseRestrictions".into(), item_mc_json);
        n.insert("content".into(), content_val);

        let mut e = Map::new();
        e.insert("cursor".into(), Value::String(encode_cursor(idx)));
        e.insert("node".into(), Value::Object(n));
        edges.push(Value::Object(e));
    }

    let mut pi = Map::new();
    pi.insert("hasNextPage".into(), Value::Bool(page.has_next_page));
    pi.insert(
        "endCursor".into(),
        page.end_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    let mut conn = Map::new();
    conn.insert("edges".into(), Value::Array(edges));
    conn.insert("pageInfo".into(), Value::Object(pi));

    let mut mobj = Map::new();
    mobj.insert("moduleItemsConnection".into(), Value::Object(conn));
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(mobj));
    Ok(req.call.json(data_response(data)))
}

fn base_assigned_to_date(
    due_at: Option<chrono::NaiveDateTime>,
    unlock_at: Option<chrono::NaiveDateTime>,
    lock_at: Option<chrono::NaiveDateTime>,
) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), Value::Null);
    m.insert("dueAt".into(), opt_iso8601_utc(due_at));
    m.insert("unlockAt".into(), opt_iso8601_utc(unlock_at));
    m.insert("lockAt".into(), opt_iso8601_utc(lock_at));
    m.insert("title".into(), Value::Null);
    m.insert("base".into(), Value::Null);
    m.insert("set".into(), Value::Null);
    Value::Object(m)
}
