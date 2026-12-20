//! Additional high-volume GraphQL operations across `courses`,
//! `gradebook`, `groups-collab`, and `enrollments`:
//! - `GetCourseStudentQuery`
//! - `GradebookSectionsQuery`
//! - `GradebookAssignmentGroupsQuery`
//! - `Selective_Release_GetStudentsQuery`
//! - `GetGroupQuery` (plain + Apollo `addTypename`)

use std::collections::HashMap;
use std::sync::OnceLock;

use canvas_db::graphql_rows as gdb;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::Policy;
use chrono::TimeDelta;
use serde_json::{Map, Value};

use super::doc::doc_hash;
use super::helpers::{
    DEFAULT_MAX_PAGE_SIZE, data_response, encode_cursor, encode_relay_id, paginate_connection,
    var_id, var_str,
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

struct ExtraHashes {
    get_course_student: String,
    gradebook_sections: String,
    gradebook_assignment_groups: String,
    selective_release_students: String,
    get_group_plain: String,
    get_group_apollo: String,
}

/// Registers this module's documents with `doc::doc_hash`.
pub(super) fn warm() {
    hashes();
}

fn hashes() -> &'static ExtraHashes {
    static H: OnceLock<ExtraHashes> = OnceLock::new();
    H.get_or_init(|| ExtraHashes {
        get_course_student: doc_hash(DOC_GET_COURSE_STUDENT),
        gradebook_sections: doc_hash(DOC_GRADEBOOK_SECTIONS),
        gradebook_assignment_groups: doc_hash(DOC_GRADEBOOK_ASSIGNMENT_GROUPS),
        selective_release_students: doc_hash(DOC_SELECTIVE_RELEASE_STUDENTS),
        get_group_plain: doc_hash(DOC_GET_GROUP_PLAIN),
        get_group_apollo: doc_hash(DOC_GET_GROUP_APOLLO),
    })
}

pub(super) fn lookup(req: super::Operation) -> Option<super::Resolver> {
    let h = hashes();
    match req.op_name {
        "GetCourseStudentQuery" => Some(if req.doc_hash == h.get_course_student {
            resolver!(get_course_student)
        } else {
            return None
        }),
        "GradebookSectionsQuery" => Some(if req.doc_hash == h.gradebook_sections {
            resolver!(gradebook_sections)
        } else {
            return None
        }),
        "GradebookAssignmentGroupsQuery" => Some(if req.doc_hash == h.gradebook_assignment_groups {
            resolver!(gradebook_assignment_groups)
        } else {
            return None
        }),
        "Selective_Release_GetStudentsQuery" => {
            Some(if req.doc_hash == h.selective_release_students {
                resolver!(selective_release_students)
            } else {
                return None
            })
        }
        "GetGroupQuery" => Some(if req.doc_hash == h.get_group_plain {
            resolver!(get_group_query, false)
        } else if req.doc_hash == h.get_group_apollo {
            resolver!(get_group_query, true)
        } else {
            return None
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
        .map_err(super::raised::db_err)?
    else {
        return Ok(None);
    };
    let viewer = req.viewer_id().map(UserId);
    let scope = GroupScope {
        users: viewer.into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(req.call.ctx.domain_root_account.id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(super::raised::db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let can_read = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            facts
                .courses
                .get(&CourseId(course.id))
                .is_some_and(|c| p.grants(c, viewer, "read"))
        })
        .await
        .map_err(super::raised::db_err)?;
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
    s.workflow_state == "submitted"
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

#[derive(Default)]
pub(super) struct SubmissionStatistics {
    submissions: Vec<gdb::StudentSubmissionStatRow>,
    current_period: Option<i64>,
}

impl SubmissionStatistics {
    pub(super) fn count(
        &self, name: &str, now: chrono::NaiveDateTime, only_current: bool,
        range: Option<(chrono::NaiveDateTime, chrono::NaiveDateTime)>,
    ) -> usize {
        self.submissions.iter().filter(|s| {
            let due = s.cached_due_date;
            if let Some((start, end)) = range
                && !due.is_some_and(|d| (start..=end).contains(&d))
            {
                return false;
            }
            let missing = sub_is_missing(s, now);
            let graded = sub_is_graded(s);
            let submitted = sub_is_submitted(s);
            let outstanding = !submitted && !graded && !missing;
            match name {
                "missingSubmissionsCount" => missing && (!only_current || self.current_period.is_none_or(|p| Some(p) == s.grading_period_id)),
                "submissionsDueThisWeekCount" => outstanding && due.is_some_and(|d| d >= now && d <= now + TimeDelta::days(7)),
                "submissionsDueCount" => outstanding && due.is_some_and(|d| d > now),
                "submissionsOverdueCount" => outstanding && due.is_some_and(|d| d < now),
                "submittedSubmissionsCount" | "submissionsSubmittedCount" => !missing && (submitted || graded),
                "submittedAndGradedCount" => graded,
                "submittedNotGradedCount" => !graded && (submitted || s.workflow_state == "pending_review"),
                _ => unreachable!("validated submission statistic"),
            }
        }).count()
    }
}

/// Load once for all counts. An explicit student must be observed by this viewer.
pub(super) async fn course_submission_stats(
    req: &GqlRequest, course_id: i64, root_account_id: i64, observed_id: Option<&str>,
) -> Result<Option<SubmissionStatistics>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    Ok(match req.viewer_id() {
        None => observed_id.is_none().then(SubmissionStatistics::default),
        Some(viewer_id) => {
            // Prefer an explicit observed student, then the cookie selection.
            let observed = canvas_db::graphql_dashboard::observed_students_in_courses(
                pool,
                viewer_id,
                &[course_id],
            )
            .await
            .map_err(super::raised::db_err)?;
            let obs_ids: Vec<i64> = observed.into_iter().map(|(_, uid)| uid).collect();
            let target_uid = if let Some(id) = observed_id {
                let Some(uid) = obs_ids.iter().find(|uid| uid.to_string() == id) else {
                    return Ok(None);
                };
                Some(*uid)
            } else if !obs_ids.is_empty() {
                super::helpers::selected_observed_student(
                    req.cookie_header.as_deref(),
                    viewer_id,
                    &obs_ids,
                )
            } else {
                Some(viewer_id)
            };
            let subs = match target_uid {
                Some(uid) => gdb::student_course_submissions_for_stats(pool, course_id, uid)
                    .await
                    .map_err(super::raised::db_err)?,
                None => Vec::new(),
            };
            let current_period: Option<i64> =
                if gdb::course_has_grading_periods(pool, course_id, root_account_id)
                    .await
                    .map_err(super::raised::db_err)?
                {
                    canvas_db::dashboard_rows::current_grading_period_ids_for_courses(
                        pool,
                        &[course_id],
                        now,
                    )
                    .await
                    .map_err(super::raised::db_err)?
                    .get(&course_id)
                    .copied()
                    .flatten()
                } else {
                    None
                };

            Some(SubmissionStatistics { submissions: subs, current_period })
        }
    })
}

async fn get_course_student(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return super::variables::required_variable(req, "courseId");
    };
    let Some(course_id) = parse_legacy_id(&raw_id) else {
        return null_field(req, "legacyNode");
    };
    let Some((course, _facts)) = load_readable_course(req, course_id).await? else {
        return null_field(req, "legacyNode");
    };

    let stats = course_submission_stats(req, course.id, course.root_account_id, None).await?.unwrap_or_default();
    let now = req.call.ctx.clock.now_naive();
    let missing_count = stats.count("missingSubmissionsCount", now, true, None);
    let due_this_week_count = stats.count("submissionsDueThisWeekCount", now, true, None);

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
// 15. GradebookSectionsQuery
// ============================================================================

pub(super) async fn gradebook_sections(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return super::variables::required_variable(req, "courseId");
    };
    let course_id = match super::helpers::root_id_arg(req, &raw_id, "Course", "course").await {
        Ok(id) => id,
        Err(answer) => return answer,
    };
    let Some((course, _facts)) = load_readable_course(req, course_id).await? else {
        return null_field(req, "course");
    };

    let pool = req.call.ctx.app.db.default_pool();
    let sections = gdb::active_course_sections(pool, course.id)
        .await
        .map_err(super::raised::db_err)?;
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

pub(super) async fn gradebook_assignment_groups(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "courseId") else {
        return super::variables::required_variable(req, "courseId");
    };
    let course_id = match super::helpers::root_id_arg(req, &raw_id, "Course", "course").await {
        Ok(id) => id,
        Err(answer) => return answer,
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
        .map_err(super::raised::db_err)?;

    let pool = req.call.ctx.app.db.default_pool();
    let groups = gdb::gradebook_assignment_groups(pool, course.id)
        .await
        .map_err(super::raised::db_err)?;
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
        return super::variables::required_variable(req, "courseId");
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
                    .map_err(super::raised::db_err)?;

                let enrollments_conn = if !can_roster {
                    Value::Null
                } else {
                    let rows = gdb::course_student_enrollments(pool, course.id)
                        .await
                        .map_err(super::raised::db_err)?;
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
                            .map_err(super::raised::db_err)?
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
        return super::variables::required_variable(req, "groupId");
    };
    let Some(group_id) = parse_legacy_id(&raw_id) else {
        return null_field(req, "legacyNode");
    };
    let pool = req.call.ctx.app.db.default_pool();
    let Some(grp) = gdb::find_group(pool, group_id)
        .await
        .map_err(super::raised::db_err)?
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
        .map_err(super::raised::db_err)?;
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
        .map_err(super::raised::db_err)?;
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

