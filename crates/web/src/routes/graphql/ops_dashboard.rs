//! Wave 5 GraphQL operations owned by the `graphql-dashboard` worker:
//! 1. `GetDashboardNotifications` (173 reqs)
//! 2. `GetUserCourseWork` (150 reqs)
//! 3. `GetUserCourses` (148 reqs)
//! 4. `GetUserAnnouncements` (145 reqs)
//! 5. `GetCourseInstructorsPaginated` (139 reqs)
//! 6. `GetUserCourseStatistics` (115 reqs)
//! 7. `UpdateWidgetDashboardConfig` (63 reqs)

use super::helpers::Prepared;
use super::variables::required_variable;
use super::raised::db_err;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use canvas_core::yaml::{self, Value as YVal};
use canvas_db::accounts_ext_rows::{self as edb, AccountNotificationRow, NotificationRoleRow};
use canvas_db::accounts_rows as adb;
use canvas_db::dashboard_rows as ddb;
use canvas_db::graphql_dashboard as gdb_dash;
use canvas_flags::Target;
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::{DateTime, NaiveDateTime, TimeDelta};
use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::routes::enrollments::current_state::{BasedOnDate, Stored, state_based_on_date};
use crate::policy_flags::PolicyFlags;
use crate::routes::dashboard;

use super::doc::doc_hash;
use super::helpers::{
    DEFAULT_MAX_PAGE_SIZE, DEFAULT_PAGE_SIZE, data_response, decode_cursor, encode_cursor,
    encode_relay_id, iso8601, opt_iso8601, paginate_connection,
    var_bool, var_i64, var_id, var_str,
};
use super::{GqlRequest, Outcome, flag_env};

// ============================================================================
// Canonical query documents
// ============================================================================

const DOC_DASHBOARD_NOTIFICATIONS_PLAIN: &str = r#"
  query GetDashboardNotifications {
    accountNotifications {
      id
      _id
      subject
      message
      startAt
      endAt
      accountName
      siteAdmin
      notificationType
    }
    enrollmentInvitations {
      id
      uuid
      course {
        id
        name
      }
      role {
        name
      }
      roleLabel
    }
  }
"#;

const DOC_DASHBOARD_NOTIFICATIONS_APOLLO: &str = r#"
  query GetDashboardNotifications {
    accountNotifications {
      id
      _id
      subject
      message
      startAt
      endAt
      accountName
      siteAdmin
      notificationType
      __typename
    }
    enrollmentInvitations {
      id
      uuid
      course {
        id
        name
        __typename
      }
      role {
        name
        __typename
      }
      roleLabel
      __typename
    }
  }
"#;

const DOC_USER_COURSE_WORK_PLAIN: &str = r#"
  query GetUserCourseWork($userId: ID!, $first: Int, $after: String, $last: Int, $before: String, $courseFilter: String, $startDate: ISO8601DateTime, $endDate: ISO8601DateTime, $includeOverdue: Boolean, $includeNoDueDate: Boolean, $onlySubmitted: Boolean, $observedUserId: ID) {
    legacyNode(_id: $userId, type: User) {
      ... on User {
        _id
        courseWorkSubmissionsConnection(
          first: $first
          after: $after
          last: $last
          before: $before
          courseFilter: $courseFilter
          startDate: $startDate
          endDate: $endDate
          includeOverdue: $includeOverdue
          includeNoDueDate: $includeNoDueDate
          onlySubmitted: $onlySubmitted
          observedUserId: $observedUserId
        ) {
          nodes {
            _id
            cachedDueDate
            submittedAt
            late
            missing
            excused
            state
            assignment {
              _id
              name
              dueAt
              pointsPossible
              htmlUrl
              submissionTypes
              state
              published
              quiz {
                _id
                title
              }
              discussion {
                _id
                title
              }
              course {
                _id
                name
              }
            }
          }
          pageInfo {
            hasNextPage
            hasPreviousPage
            endCursor
            startCursor
            totalCount
          }
        }
      }
    }
  }
"#;

const DOC_USER_COURSE_WORK_APOLLO: &str = r#"
  query GetUserCourseWork($userId: ID!, $first: Int, $after: String, $last: Int, $before: String, $courseFilter: String, $startDate: ISO8601DateTime, $endDate: ISO8601DateTime, $includeOverdue: Boolean, $includeNoDueDate: Boolean, $onlySubmitted: Boolean, $observedUserId: ID) {
    legacyNode(_id: $userId, type: User) {
      ... on User {
        _id
        courseWorkSubmissionsConnection(
          first: $first
          after: $after
          last: $last
          before: $before
          courseFilter: $courseFilter
          startDate: $startDate
          endDate: $endDate
          includeOverdue: $includeOverdue
          includeNoDueDate: $includeNoDueDate
          onlySubmitted: $onlySubmitted
          observedUserId: $observedUserId
        ) {
          nodes {
            _id
            cachedDueDate
            submittedAt
            late
            missing
            excused
            state
            assignment {
              _id
              name
              dueAt
              pointsPossible
              htmlUrl
              submissionTypes
              state
              published
              quiz {
                _id
                title
                __typename
              }
              discussion {
                _id
                title
                __typename
              }
              course {
                _id
                name
                __typename
              }
              __typename
            }
            __typename
          }
          pageInfo {
            hasNextPage
            hasPreviousPage
            endCursor
            startCursor
            totalCount
            __typename
          }
          __typename
        }
        __typename
      }
      __typename
    }
  }
"#;

const DOC_USER_COURSES_PLAIN: &str = r#"
  query GetUserCourses($userID: ID!, $horizonCourses: Boolean) {
    legacyNode(_id: $userID, type: User) {
      ... on User {
        id
        email
        favoriteGroupsConnection {
          nodes {
            ...InboxGroup
          }
        }
        favoriteCoursesConnection {
          nodes {
            ...InboxCourse
          }
        }
        enrollments(horizonCourses: $horizonCourses) {
          ...InboxEnrollment
        }
      }
    }
  }
  fragment InboxEnrollment on Enrollment {
    type
    course {
      ...InboxCourse
    }
    concluded
  }
  fragment InboxCourse on Course {
    _id
    courseNickname
    contextName: name
    assetString
  }
  fragment InboxGroup on Group {
    _id
    contextName: name
    assetString
    canMessage
  }
"#;

const DOC_USER_COURSES_APOLLO: &str = r#"
  query GetUserCourses($userID: ID!, $horizonCourses: Boolean) {
    legacyNode(_id: $userID, type: User) {
      ... on User {
        id
        email
        favoriteGroupsConnection {
          nodes {
            ...InboxGroup
            __typename
          }
          __typename
        }
        favoriteCoursesConnection {
          nodes {
            ...InboxCourse
            __typename
          }
          __typename
        }
        enrollments(horizonCourses: $horizonCourses) {
          ...InboxEnrollment
          __typename
        }
        __typename
      }
      __typename
    }
  }
  fragment InboxEnrollment on Enrollment {
    type
    course {
      ...InboxCourse
      __typename
    }
    concluded
    __typename
  }
  fragment InboxCourse on Course {
    _id
    courseNickname
    contextName: name
    assetString
    __typename
  }
  fragment InboxGroup on Group {
    _id
    contextName: name
    assetString
    canMessage
    __typename
  }
"#;

const DOC_USER_ANNOUNCEMENTS_PLAIN: &str = r#"
  query GetUserAnnouncements($userId: ID!, $first: Int!, $after: String, $readState: String, $observedUserId: ID) {
    legacyNode(_id: $userId, type: User) {
      ... on User {
        _id
        discussionParticipantsConnection(first: $first, after: $after, filter: { isAnnouncement: true, readState: $readState }, observedUserId: $observedUserId) {
          nodes {
            id
            read
            discussionTopic {
              _id
              title
              message
              createdAt
              contextName
              contextId
              isAnnouncement
              author {
                _id
                name
                avatarUrl
              }
            }
          }
          pageInfo {
            hasNextPage
            hasPreviousPage
            startCursor
            endCursor
            totalCount
          }
        }
      }
    }
  }
"#;

const DOC_USER_ANNOUNCEMENTS_APOLLO: &str = r#"
  query GetUserAnnouncements($userId: ID!, $first: Int!, $after: String, $readState: String, $observedUserId: ID) {
    legacyNode(_id: $userId, type: User) {
      ... on User {
        _id
        discussionParticipantsConnection(first: $first, after: $after, filter: { isAnnouncement: true, readState: $readState }, observedUserId: $observedUserId) {
          nodes {
            id
            read
            discussionTopic {
              _id
              title
              message
              createdAt
              contextName
              contextId
              isAnnouncement
              author {
                _id
                name
                avatarUrl
                __typename
              }
              __typename
            }
            __typename
          }
          pageInfo {
            hasNextPage
            hasPreviousPage
            startCursor
            endCursor
            totalCount
            __typename
          }
          __typename
        }
        __typename
      }
      __typename
    }
  }
"#;

const DOC_COURSE_INSTRUCTORS_PLAIN: &str = r#"
  query GetCourseInstructorsPaginated($courseIds: [ID!]!, $first: Int, $after: String, $observedUserId: ID, $enrollmentTypes: [String!]) {
    courseInstructorsConnection(courseIds: $courseIds, first: $first, after: $after, observedUserId: $observedUserId, enrollmentTypes: $enrollmentTypes) {
      nodes {
        user {
          _id
          name
          sortableName
          shortName
          avatarUrl
          email
        }
        enrollments {
          course {
            _id
            name
            courseCode
          }
          type
          role {
            _id
            name
          }
          enrollmentState
        }
      }
      pageInfo {
        hasNextPage
        hasPreviousPage
        startCursor
        endCursor
        totalCount
      }
    }
  }
"#;

const DOC_COURSE_INSTRUCTORS_APOLLO: &str = r#"
  query GetCourseInstructorsPaginated($courseIds: [ID!]!, $first: Int, $after: String, $observedUserId: ID, $enrollmentTypes: [String!]) {
    courseInstructorsConnection(courseIds: $courseIds, first: $first, after: $after, observedUserId: $observedUserId, enrollmentTypes: $enrollmentTypes) {
      nodes {
        user {
          _id
          name
          sortableName
          shortName
          avatarUrl
          email
          __typename
        }
        enrollments {
          course {
            _id
            name
            courseCode
            __typename
          }
          type
          role {
            _id
            name
            __typename
          }
          enrollmentState
          __typename
        }
        __typename
      }
      pageInfo {
        hasNextPage
        hasPreviousPage
        startCursor
        endCursor
        totalCount
        __typename
      }
      __typename
    }
  }
"#;

const DOC_USER_COURSE_STATISTICS_PLAIN: &str = r#"
  query GetUserCourseStatistics($userId: ID!, $startDate: ISO8601DateTime!, $endDate: ISO8601DateTime!, $observedUserId: ID) {
    legacyNode(_id: $userId, type: User) {
      ... on User {
        _id
        enrollments(currentOnly: true) {
          course {
            _id
            name
            submissionStatistics(observedUserId: $observedUserId) {
              submissionsDueCount(startDate: $startDate, endDate: $endDate)
              missingSubmissionsCount
              submissionsSubmittedCount
            }
          }
        }
      }
    }
  }
"#;

const DOC_USER_COURSE_STATISTICS_APOLLO: &str = r#"
  query GetUserCourseStatistics($userId: ID!, $startDate: ISO8601DateTime!, $endDate: ISO8601DateTime!, $observedUserId: ID) {
    legacyNode(_id: $userId, type: User) {
      ... on User {
        _id
        enrollments(currentOnly: true) {
          course {
            _id
            name
            submissionStatistics(observedUserId: $observedUserId) {
              submissionsDueCount(startDate: $startDate, endDate: $endDate)
              missingSubmissionsCount
              submissionsSubmittedCount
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
  }
"#;

const DOC_UPDATE_WIDGET_DASHBOARD_CONFIG_PLAIN: &str = r#"
  mutation UpdateWidgetDashboardConfig($widgetId: String!, $filters: JSON) {
    updateWidgetDashboardConfig(input: {widgetId: $widgetId, filters: $filters}) {
      widgetId
      filters
      errors {
        message
      }
    }
  }
"#;

const DOC_UPDATE_WIDGET_DASHBOARD_CONFIG_APOLLO: &str = r#"
  mutation UpdateWidgetDashboardConfig($widgetId: String!, $filters: JSON) {
    updateWidgetDashboardConfig(input: {widgetId: $widgetId, filters: $filters}) {
      widgetId
      filters
      errors {
        message
        __typename
      }
      __typename
    }
  }
"#;

struct DocHashes {
    dashboard_notifications_plain: String,
    dashboard_notifications_apollo: String,
    user_course_work_plain: String,
    user_course_work_apollo: String,
    user_courses_plain: String,
    user_courses_apollo: String,
    user_announcements_plain: String,
    user_announcements_apollo: String,
    course_instructors_plain: String,
    course_instructors_apollo: String,
    user_course_stats_plain: String,
    user_course_stats_apollo: String,
    update_widget_config_plain: String,
    update_widget_config_apollo: String,
}

/// Registers this module's documents with `doc::doc_hash`.
pub(super) fn warm() {
    hashes();
}

fn hashes() -> &'static DocHashes {
    static HASHES: OnceLock<DocHashes> = OnceLock::new();
    HASHES.get_or_init(|| DocHashes {
        dashboard_notifications_plain: doc_hash(DOC_DASHBOARD_NOTIFICATIONS_PLAIN),
        dashboard_notifications_apollo: doc_hash(DOC_DASHBOARD_NOTIFICATIONS_APOLLO),
        user_course_work_plain: doc_hash(DOC_USER_COURSE_WORK_PLAIN),
        user_course_work_apollo: doc_hash(DOC_USER_COURSE_WORK_APOLLO),
        user_courses_plain: doc_hash(DOC_USER_COURSES_PLAIN),
        user_courses_apollo: doc_hash(DOC_USER_COURSES_APOLLO),
        user_announcements_plain: doc_hash(DOC_USER_ANNOUNCEMENTS_PLAIN),
        user_announcements_apollo: doc_hash(DOC_USER_ANNOUNCEMENTS_APOLLO),
        course_instructors_plain: doc_hash(DOC_COURSE_INSTRUCTORS_PLAIN),
        course_instructors_apollo: doc_hash(DOC_COURSE_INSTRUCTORS_APOLLO),
        user_course_stats_plain: doc_hash(DOC_USER_COURSE_STATISTICS_PLAIN),
        user_course_stats_apollo: doc_hash(DOC_USER_COURSE_STATISTICS_APOLLO),
        update_widget_config_plain: doc_hash(DOC_UPDATE_WIDGET_DASHBOARD_CONFIG_PLAIN),
        update_widget_config_apollo: doc_hash(DOC_UPDATE_WIDGET_DASHBOARD_CONFIG_APOLLO),
    })
}

pub async fn dispatch(req: &GqlRequest) -> Option<Outcome> {
    let h = hashes();
    match req.op_name.as_str() {
        "GetDashboardNotifications" => {
            if req.doc_hash == h.dashboard_notifications_plain {
                Some(handle_get_dashboard_notifications(req, false).await)
            } else if req.doc_hash == h.dashboard_notifications_apollo {
                Some(handle_get_dashboard_notifications(req, true).await)
            } else {
                None
            }
        }
        "GetUserCourseWork" => {
            if req.doc_hash == h.user_course_work_plain {
                Some(handle_get_user_course_work(req, false).await)
            } else if req.doc_hash == h.user_course_work_apollo {
                Some(handle_get_user_course_work(req, true).await)
            } else {
                None
            }
        }
        "GetUserCourses" => {
            if req.doc_hash == h.user_courses_plain {
                Some(handle_get_user_courses(req, false).await)
            } else if req.doc_hash == h.user_courses_apollo {
                Some(handle_get_user_courses(req, true).await)
            } else {
                None
            }
        }
        "GetUserAnnouncements" => {
            if req.doc_hash == h.user_announcements_plain {
                Some(handle_get_user_announcements(req, false).await)
            } else if req.doc_hash == h.user_announcements_apollo {
                Some(handle_get_user_announcements(req, true).await)
            } else {
                None
            }
        }
        "GetCourseInstructorsPaginated" => {
            if req.doc_hash == h.course_instructors_plain {
                Some(handle_get_course_instructors(req, false).await)
            } else if req.doc_hash == h.course_instructors_apollo {
                Some(handle_get_course_instructors(req, true).await)
            } else {
                None
            }
        }
        "GetUserCourseStatistics" => {
            if req.doc_hash == h.user_course_stats_plain {
                Some(handle_get_user_course_statistics(req, false).await)
            } else if req.doc_hash == h.user_course_stats_apollo {
                Some(handle_get_user_course_statistics(req, true).await)
            } else {
                None
            }
        }
        "UpdateWidgetDashboardConfig" => {
            if req.doc_hash == h.update_widget_config_plain {
                Some(handle_update_widget_dashboard_config(req, false).await)
            } else if req.doc_hash == h.update_widget_config_apollo {
                Some(handle_update_widget_dashboard_config(req, true).await)
            } else {
                None
            }
        }
        _ => None,
    }
}

// ============================================================================
// Shared helpers
// ============================================================================

/// `GraphQLNodeLoader.load("User")` of another user's id: the row exists
/// and the viewer may see it.
async fn other_user_loads(req: &GqlRequest, user_id: i64) -> Result<bool, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    Ok(canvas_db::graphql_grading::user_exists(pool, user_id).await.map_err(db_err)?
        && super::helpers::user_node_visible(req, user_id).await?)
}

fn null_legacy_node(req: &GqlRequest) -> Outcome {
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Null);
    Ok(req.call.json(data_response(data)))
}

/// `legacyNode(_id:, type: User) { ... on User { _id <field> } }` for
/// another user, whose `<field>` resolves to `value`.
async fn other_user_node(req: &GqlRequest, user_id: i64, include_typename: bool, field: &str, value: Value) -> Outcome {
    if !other_user_loads(req, user_id).await? {
        return null_legacy_node(req);
    }
    let mut node = Map::new();
    node.insert("_id".into(), Value::String(user_id.to_string()));
    node.insert(field.into(), value);
    if include_typename {
        node.insert("__typename".into(), json!("User"));
    }
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}

/// `observed_user_id.present?`, then `User.find_by(id: observed_user_id)`:
/// an id no row has when the cast finds none.
fn observed_user_find_by(vars: &Map<String, Value>) -> Option<i64> {
    var_id(vars, "observedUserId")
        .filter(|s| !s.trim().is_empty())
        .map(|s| crate::api::find::where_id(&s).unwrap_or(crate::api::find::NO_ROW))
}

fn parse_iso8601_utc(raw: &str) -> Option<NaiveDateTime> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return Some(dt.naive_utc());
    }
    crate::time_parse::zone_parse(
        &crate::routes::calendar::tz::CalTz::utc(),
        raw,
        chrono::Utc::now().naive_utc(),
    )
    .ok()
    .flatten()
}

fn parse_ruby_to_i(raw: &str) -> i64 {
    let s = raw.trim_start();
    let mut end = 0;
    let bytes = s.as_bytes();
    if end < bytes.len() && (bytes[end] == b'+' || bytes[end] == b'-') {
        end += 1;
    }
    let digits_start = end;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    if end == digits_start {
        return 0;
    }
    s[..end].parse::<i64>().unwrap_or(0)
}

fn request_origin(req: &GqlRequest) -> &str {
    req.call.origin.as_str()
}

/// `Enrollment#state_based_on_date`, recalculating a stale state first.
async fn enrollment_state_based_on_date(
    req: &GqlRequest,
    enrollment_id: i64,
    wf_state: &str,
    es_state: Option<&str>,
    es_restricted: Option<bool>,
    es_state_is_current: Option<bool>,
    es_access_is_current: Option<bool>,
    es_state_valid_until: Option<NaiveDateTime>,
    now: NaiveDateTime,
) -> Result<BasedOnDate, Fallback> {
    let stored = Stored {
        state: es_state,
        restricted_access: es_restricted,
        state_is_current: es_state_is_current,
        access_is_current: es_access_is_current,
        state_valid_until: es_state_valid_until,
    };
    state_based_on_date(req.call.ctx.app.db.default_pool(), enrollment_id, wf_state, stored, now).await
}

/// `User#current_course_ids_for_dashboard(domain_root_account:)`
async fn current_course_ids_for_dashboard(
    req: &GqlRequest,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<Vec<i64>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let rows = gdb_dash::dashboard_enrollments_for_user(pool, user_id)
        .await
        .map_err(db_err)?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }

    let root_id = req.call.ctx.domain_root_account.id;
    let student_only = !gdb_dash::user_has_non_student_role_in_root(pool, user_id, root_id)
        .await
        .map_err(db_err)?;

    let mut course_ids = Vec::new();
    let mut seen = HashSet::new();
    // before any row's state is recalculated (saved)
    if student_only && rows.iter().any(|r| r.course_horizon != Some(true) && r.course_homeroom == Some(true)) {
        return Err(Fallback("graphql: dashboard homeroom course"));
    }
    for r in &rows {
        if student_only && r.course_horizon == Some(true) {
            continue;
        }
        let based = enrollment_state_based_on_date(
            req,
            r.enrollment_id,
            &r.enrollment_workflow_state,
            r.es_state.as_deref(),
            r.es_restricted_access,
            r.es_state_is_current,
            r.es_access_is_current,
            r.es_state_valid_until,
            now,
        ).await?;
let state = based.effective.as_str();
        if r.course_workflow_state != "available" {
            continue;
        }
        // Course#concluded? = completed? || soft_concluded?
        let course_concluded = if r.course_workflow_state == "completed" {
            true
        } else if r.course_restrict_to_dates == Some(true) && r.course_conclude_at.is_some() {
            r.course_conclude_at.unwrap() < now
        } else if let Some(term_end) = r.term_end_at {
            term_end < now
        } else {
            false
        };
        if course_concluded {
            continue;
        }
        if matches!(state, "completed" | "rejected") {
            continue;
        }
        let es_pending = matches!(
            based.state.as_deref(),
            Some("pending_active" | "pending_invited" | "creation_pending")
        );
        if r.enrollment_workflow_state == "invited" || es_pending || state == "creation_pending" {
            continue;
        }
        let section_or_course_past = if let Some(sec_end) = r.section_end_at {
            sec_end < now
        } else if let Some(c_end) = r.course_conclude_at {
            c_end < now
        } else {
            false
        };
        if state == "active" && section_or_course_past {
            continue;
        }
        if r.enrollment_workflow_state == "inactive" || state == "inactive" {
            continue;
        }
        if seen.insert(r.course_id) {
            course_ids.push(r.course_id);
        }
    }
    Ok(course_ids)
}

/// `AvatarHelper.avatar_url_for_user(user, request, root_account:, use_fallback: false)`
async fn avatar_url_no_fallback(
    req: &GqlRequest,
    user_id: i64,
    avatar_image_url: Option<&str>,
    avatar_image_source: Option<&str>,
    avatar_state: Option<&str>,
) -> Result<Option<String>, Fallback> {
    super::helpers::resolve_avatar_url(
        req,
        user_id,
        avatar_image_url,
        avatar_image_source,
        avatar_state,
        false,
    )
    .await
}

/// `Submission::Tardiness#seconds_late`, `#late?`, `#missing?`, `#graded?`
pub(super) fn submission_seconds_late(
    cached_due_date: Option<NaiveDateTime>,
    submitted_at: Option<NaiveDateTime>,
    late_policy_status: Option<&str>,
    seconds_late_override: Option<i64>,
    submission_type: Option<&str>,
    cached_quiz_lti: bool,
    assignment_kind: Option<&str>,
    sub_assignment_tag: Option<&str>,
    now: NaiveDateTime,
) -> Result<i64, Fallback> {
    if late_policy_status == Some("late") {
        return Ok(seconds_late_override.unwrap_or(0));
    }
    let Some(due) = cached_due_date else {
        return Ok(0);
    };
    if submission_type == Some("discussion_topic")
        && assignment_kind == Some("SubAssignment")
        && sub_assignment_tag == Some("reply_to_entry")
    {
        return Err(Fallback("graphql: discussion checkpoint seconds_late"));
    }
    let mut t = submitted_at.unwrap_or(now);
    if submission_type == Some("online_quiz") || cached_quiz_lti {
        t -= TimeDelta::seconds(60);
    }
    if t <= due {
        Ok(0)
    } else {
        Ok((t - due).num_seconds())
    }
}

fn submission_is_late(
    excused: Option<bool>,
    custom_grade_status_id: Option<i64>,
    late_policy_status: Option<&str>,
    submitted_at: Option<NaiveDateTime>,
    seconds_late: i64,
) -> bool {
    if excused == Some(true) || custom_grade_status_id.is_some() {
        return false;
    }
    if let Some(status) = late_policy_status.filter(|s| !s.is_empty()) {
        return status == "late";
    }
    submitted_at.is_some() && seconds_late > 0
}

fn assignment_expects_submission(submission_types: Option<&str>) -> bool {
    let Some(st) = submission_types.filter(|s| !s.is_empty()) else {
        return false;
    };
    !matches!(
        st,
        "on_paper" | "external_tool" | "none" | "not_graded" | "wiki_page"
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn submission_is_missing(
    excused: Option<bool>,
    custom_grade_status_id: Option<i64>,
    grader_id: Option<i64>,
    late_policy_status: Option<&str>,
    submitted_at: Option<NaiveDateTime>,
    seconds_late: i64,
    cached_quiz_lti: bool,
    is_quiz_lti_tag: bool,
    submission_types: Option<&str>,
) -> bool {
    if excused == Some(true) || custom_grade_status_id.is_some() {
        return false;
    }
    if grader_id.is_some() && late_policy_status.is_none() {
        return false;
    }
    if let Some(status) = late_policy_status.filter(|s| !s.is_empty()) {
        return status == "missing";
    }
    if submitted_at.is_some() || seconds_late <= 0 {
        return false;
    }
    cached_quiz_lti || is_quiz_lti_tag || assignment_expects_submission(submission_types)
}

/// SQL `Submission.missing` scope check (used by `GetUserCourseWork` for `only_submitted` and `include_overdue`).
fn submission_matches_missing_scope(
    r: &gdb_dash::CourseWorkSubmissionRow,
    now: NaiveDateTime,
) -> bool {
    if r.excused == Some(true)
        || r.custom_grade_status_id.is_some()
        || r.late_policy_status.as_deref() == Some("extended")
    {
        return false;
    }
    if r.late_policy_status.as_deref() == Some("missing") {
        return true;
    }
    let Some(due) = r.cached_due_date else {
        return false;
    };
    let grace = if r.submission_types.as_deref() == Some("online_quiz") {
        TimeDelta::minutes(1)
    } else {
        TimeDelta::zero()
    };
    if now < due + grace {
        return false;
    }
    if r.submission_type.is_some() {
        return false;
    }
    let Some(st) = r.submission_types.as_deref() else {
        return false;
    };
    if !r.cached_quiz_lti
        && matches!(
            st,
            "" | "none" | "not_graded" | "on_paper" | "wiki_page" | "external_tool" | "ams"
        )
    {
        return false;
    }
    if r.late_policy_status.is_none() && r.grader_id.is_some() {
        return false;
    }
    true
}

pub(super) fn submission_is_graded(excused: Option<bool>, score: Option<f64>, workflow_state: &str) -> bool {
    excused == Some(true) || (score.is_some() && workflow_state == "graded")
}

// ============================================================================
// 1. GetDashboardNotifications
// ============================================================================

async fn handle_get_dashboard_notifications(req: &GqlRequest, include_typename: bool) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();

    let Some(root_account) = adb::find_account(pool, req.call.ctx.domain_root_account.id)
        .await
        .map_err(db_err)?
    else {
        return Err(Fallback("graphql: missing domain root account"));
    };

    let site_admin_id = canvas_db::accounts::special(pool, "site_admin")
        .await
        .map_err(db_err)?
        .map(|s| s.id);

    let notifications =
        load_notifications_for_user_and_account(req, &root_account, site_admin_id).await?;

    let notif_account_ids: Vec<i64> = {
        let mut ids: Vec<i64> = notifications.iter().map(|n| n.account_id).collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    };
    let account_names: HashMap<i64, Option<String>> =
        gdb_dash::account_names_by_ids(pool, &notif_account_ids)
            .await
            .map_err(db_err)?
            .into_iter()
            .map(|r| (r.id, r.name))
            .collect();

    if gdb_dash::has_temporary_invitations(pool, req.user_id)
        .await
        .map_err(db_err)?
    {
        return Err(Fallback(
            "graphql: GetDashboardNotifications temporary invitations",
        ));
    }

    let invitations = gdb_dash::invited_enrollments_for_user(pool, req.user_id)
        .await
        .map_err(db_err)?;

    let mut notif_json = Vec::with_capacity(notifications.len());
    for n in &notifications {
        let is_site_admin = site_admin_id == Some(n.account_id);
        let account_name = if is_site_admin {
            Value::Null
        } else {
            account_names
                .get(&n.account_id)
                .and_then(|opt| opt.as_deref())
                .map(|s| Value::String(s.to_string()))
                .unwrap_or(Value::Null)
        };
        let notif_type = match n.icon.as_deref() {
            Some("calendar") => "calendar",
            Some("error") => "error",
            Some("question") => "question",
            Some("warning") => "warning",
            _ => "info",
        };
        let mut obj = Map::new();
        obj.insert(
            "id".into(),
            Value::String(encode_relay_id("AccountNotification", n.id)),
        );
        obj.insert("_id".into(), Value::String(n.id.to_string()));
        obj.insert(
            "subject".into(),
            Value::String(n.subject.clone().unwrap_or_default()),
        );
        obj.insert(
            "message".into(),
            Value::String(n.message.clone().unwrap_or_default()),
        );
        obj.insert("startAt".into(), Value::String(iso8601(n.start_at)));
        obj.insert("endAt".into(), Value::String(iso8601(n.end_at)));
        obj.insert("accountName".into(), account_name);
        obj.insert("siteAdmin".into(), Value::Bool(is_site_admin));
        obj.insert(
            "notificationType".into(),
            Value::String(notif_type.to_string()),
        );
        if include_typename {
            obj.insert(
                "__typename".into(),
                Value::String("AccountNotification".into()),
            );
        }
        notif_json.push(Value::Object(obj));
    }

    let mut inv_json = Vec::with_capacity(invitations.len());
    for inv in &invitations {
        let role_label = compute_role_label(inv)?;
        let mut course_obj = Map::new();
        course_obj.insert(
            "id".into(),
            Value::String(encode_relay_id("Course", inv.course_id)),
        );
        course_obj.insert(
            "name".into(),
            inv.course_name
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        if include_typename {
            course_obj.insert("__typename".into(), Value::String("Course".into()));
        }

        let mut role_obj = Map::new();
        role_obj.insert("name".into(), Value::String(inv.role_name.clone()));
        if include_typename {
            role_obj.insert(
                "__typename".into(),
                Value::String("EnrollmentRole".into()),
            );
        }

        let mut obj = Map::new();
        obj.insert(
            "id".into(),
            Value::String(encode_relay_id("Enrollment", inv.id)),
        );
        obj.insert(
            "uuid".into(),
            inv.uuid.clone().map(Value::String).unwrap_or(Value::Null),
        );
        obj.insert("course".into(), Value::Object(course_obj));
        obj.insert("role".into(), Value::Object(role_obj));
        obj.insert("roleLabel".into(), Value::String(role_label));
        if include_typename {
            obj.insert("__typename".into(), Value::String("Enrollment".into()));
        }
        inv_json.push(Value::Object(obj));
    }

    let mut data = Map::new();
    data.insert("accountNotifications".into(), Value::Array(notif_json));
    data.insert("enrollmentInvitations".into(), Value::Array(inv_json));
    Ok(req.call.json(data_response(data)))
}

fn compute_role_label(inv: &gdb_dash::InvitedEnrollmentRow) -> Result<String, Fallback> {
    if inv.role_workflow_state != "built_in" {
        return Ok(inv.role_name.clone());
    }
    let has_horizon = |settings: Option<&str>| -> bool {
        settings.is_some_and(|s| s.contains("horizon_account"))
    };
    if has_horizon(inv.role_account_settings.as_deref())
        || has_horizon(inv.role_root_account_settings.as_deref())
    {
        return Err(Fallback(
            "graphql: GetDashboardNotifications horizon role label",
        ));
    }
    let label = match inv.role_name.as_str() {
        "StudentEnrollment" => "Student",
        "TeacherEnrollment" => "Teacher",
        "TaEnrollment" => "TA",
        "DesignerEnrollment" => "Designer",
        "ObserverEnrollment" => "Observer",
        "AccountAdmin" => "Account Admin",
        other => other,
    };
    Ok(label.to_string())
}

async fn load_notifications_for_user_and_account(
    req: &GqlRequest,
    root_account: &adb::AccountRow,
    site_admin_id: Option<i64>,
) -> Result<Vec<AccountNotificationRow>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let user_id = req.user_id;
    let is_site_admin = site_admin_id == Some(root_account.id);

    let enrollments = edb::user_active_or_pending_enrollment_contexts(pool, user_id)
        .await
        .map_err(db_err)?;
    let account_users = edb::user_active_account_roles(pool, user_id)
        .await
        .map_err(db_err)?;

    let mut account_ids: Vec<i64> = adb::account_chain(pool, root_account.id)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|a| a.id)
        .collect();
    if let Some(sa) = site_admin_id {
        if !account_ids.contains(&sa) {
            account_ids.push(sa);
        }
    }
    if !is_site_admin {
        let mut seed_ids: Vec<i64> = Vec::new();
        for e in &enrollments {
            if !seed_ids.contains(&e.course_account_id) {
                seed_ids.push(e.course_account_id);
            }
            if !seed_ids.contains(&e.course_root_account_id) {
                seed_ids.push(e.course_root_account_id);
            }
        }
        for au in &account_users {
            if !seed_ids.contains(&au.account_id) {
                seed_ids.push(au.account_id);
            }
        }
        for sid in seed_ids {
            for a in adb::account_chain(pool, sid)
                .await
                .map_err(db_err)?
            {
                if !account_ids.contains(&a.id) {
                    account_ids.push(a.id);
                }
            }
        }
    }

    let now = req.call.ctx.clock.now_naive();
    let start_at_max = now.date().and_hms_opt(23, 59, 59).unwrap();
    let end_at_min = now.date().and_hms_opt(0, 0, 0).unwrap();

    let mut current = edb::load_notifications_for_accounts(
        pool,
        &account_ids,
        root_account.resolved_root_account_id(),
        false,
        start_at_max,
        end_at_min,
    )
    .await
    .map_err(db_err)?;

    let allowed_services = parse_allowed_services(root_account.allowed_services.as_deref());
    current.retain(|n| match &n.required_account_service {
        None => true,
        Some(svc) => allowed_services.contains(svc),
    });
    current.retain(|n| now >= n.start_at && now <= n.end_at);

    if current.is_empty() {
        return Ok(current);
    }

    let notif_ids: Vec<i64> = current.iter().map(|n| n.id).collect();
    let role_rows = edb::load_notification_roles(pool, &notif_ids)
        .await
        .map_err(db_err)?;
    let mut roles_by_notif: HashMap<i64, Vec<NotificationRoleRow>> = HashMap::new();
    for r in role_rows {
        roles_by_notif
            .entry(r.account_notification_id)
            .or_default()
            .push(r);
    }

    let mut all_role_ids: Vec<i64> = enrollments.iter().map(|e| e.role_id).collect();
    all_role_ids.extend(account_users.iter().map(|au| au.role_id));
    all_role_ids.sort_unstable();
    all_role_ids.dedup();
    let role_map: HashMap<i64, edb::SimpleRoleRow> =
        edb::find_simple_roles_by_ids(pool, &all_role_ids)
            .await
            .map_err(db_err)?
            .into_iter()
            .map(|r| (r.id, r))
            .collect();

    let mut sub_account_cache: HashMap<i64, HashSet<i64>> = HashMap::new();
    let mut filtered = Vec::with_capacity(current.len());
    for ann in current {
        if ann.months_in_display_cycle.is_some() {
            return Err(Fallback(
                "graphql: GetDashboardNotifications display cycle",
            ));
        }
        let ann_roles = roles_by_notif
            .get(&ann.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if !ann_roles.is_empty() {
            let ann_is_site_admin = site_admin_id == Some(ann.account_id);
            let ann_is_root = ann.account_root_account_id.is_none_or(|id| id == 0);
            let ann_root = match ann.account_root_account_id {
                Some(r) if r != 0 => r,
                _ => ann.account_id,
            };

            let sub_set = if !ann_is_root {
                if let Some(s) = sub_account_cache.get(&ann.account_id) {
                    Some(s.clone())
                } else {
                    let mut subs = adb::all_sub_accounts_recursive_ids(pool, ann.account_id)
                        .await
                        .map_err(db_err)?;
                    subs.push(ann.account_id);
                    let set: HashSet<i64> = subs.into_iter().collect();
                    sub_account_cache.insert(ann.account_id, set.clone());
                    Some(set)
                }
            } else {
                None
            };

            let mut user_match_keys: HashSet<Option<String>> = HashSet::new();
            let mut has_any_enrollment = false;
            for e in &enrollments {
                let in_scope = if ann_is_site_admin {
                    true
                } else if ann_is_root {
                    e.course_root_account_id == ann_root
                } else {
                    e.course_root_account_id == ann_root
                        && sub_set
                            .as_ref()
                            .is_some_and(|s| s.contains(&e.course_account_id))
                };
                if in_scope {
                    has_any_enrollment = true;
                    if let Some(r) = role_map.get(&e.role_id) {
                        user_match_keys.insert(Some(simple_role_match_key(r)));
                    }
                }
            }
            if !has_any_enrollment {
                user_match_keys.insert(None);
            }
            for au in &account_users {
                if ann_is_site_admin || au.root_account_id == ann_root {
                    if let Some(r) = role_map.get(&au.role_id) {
                        user_match_keys.insert(Some(simple_role_match_key(r)));
                    }
                }
            }

            let matched = ann_roles.iter().any(|ar| {
                let key = match (ar.role_id, &ar.role_name) {
                    (None, _) => None,
                    (Some(_), Some(name)) if is_built_in_role_name(name) => {
                        Some(format!("builtin:{name}"))
                    }
                    (Some(rid), _) => Some(format!("id:{rid}")),
                };
                user_match_keys.contains(&key)
            });
            if !matched {
                continue;
            }
        }
        filtered.push(ann);
    }
    current = filtered;

    let closed = load_closed_notification_ids(pool, user_id).await?;
    if !closed.is_empty() {
        let current_ids: HashSet<i64> = current.iter().map(|n| n.id).collect();
        if closed.iter().any(|id| !current_ids.contains(id)) {
            let kept: Vec<i64> = closed
                .iter()
                .copied()
                .filter(|id| current_ids.contains(id))
                .collect();
            save_closed_notification_ids(pool, user_id, &kept, now).await?;
        }
        let closed_set: HashSet<i64> = closed.into_iter().collect();
        current.retain(|n| !closed_set.contains(&n.id));
    }

    if current
        .iter()
        .any(|a| a.required_account_service.as_deref() == Some("account_survey_notifications"))
    {
        let include_students = root_account
            .settings
            .as_deref()
            .and_then(|s| yaml::decode(s).ok())
            .and_then(|v| {
                v.get("include_students_in_global_survey")
                    .and_then(|inner| inner.get("value"))
                    .and_then(YVal::as_bool)
            })
            .unwrap_or(false);
        if !include_students {
            let mut types: Vec<&str> = enrollments
                .iter()
                .map(|e| e.enrollment_type.as_str())
                .collect();
            types.sort_unstable();
            types.dedup();
            if types == ["StudentEnrollment"] {
                current.retain(|a| {
                    a.required_account_service.as_deref() != Some("account_survey_notifications")
                });
            }
        }
    }

    current.sort_by(|a, b| a.end_at.cmp(&b.end_at));
    current.reverse();
    Ok(current)
}

fn simple_role_match_key(r: &edb::SimpleRoleRow) -> String {
    if r.workflow_state == "built_in" {
        format!("builtin:{}", r.name)
    } else {
        format!("id:{}", r.id)
    }
}

fn is_built_in_role_name(name: &str) -> bool {
    matches!(
        name,
        "AccountAdmin"
            | "StudentEnrollment"
            | "TeacherEnrollment"
            | "TaEnrollment"
            | "ObserverEnrollment"
            | "DesignerEnrollment"
            | "StudentViewEnrollment"
            | "RootAccountAdmin"
    )
}

fn parse_allowed_services(raw: Option<&str>) -> HashSet<String> {
    let mut out = HashSet::new();
    let Some(s) = raw else { return out };
    for part in s.split(',') {
        let trimmed = part.trim().trim_start_matches('+').trim_start_matches('-');
        if !trimmed.is_empty() && !part.trim().starts_with('-') {
            out.insert(trimmed.to_string());
        }
    }
    out
}

async fn load_closed_notification_ids(
    pool: &canvas_db::PgPool,
    user_id: i64,
) -> Result<Vec<i64>, Fallback> {
    let Some(raw) = edb::user_preferences_yaml(pool, user_id)
        .await
        .map_err(db_err)?
    else {
        return Ok(Vec::new());
    };
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let parsed = crate::api::raised::yaml(&raw)?;
    let Some(val) = parsed.get("closed_notifications") else {
        return Ok(Vec::new());
    };
    if matches!(val, YVal::Symbol(s) | YVal::Str(s) if s == "external") {
        let Some(ext_raw) = edb::get_user_preference_value(pool, user_id, "closed_notifications")
            .await
            .map_err(db_err)?
        else {
            return Ok(Vec::new());
        };
        let ext_val =
            crate::api::raised::yaml(&ext_raw)?;
        let Some(items) = ext_val.as_array() else {
            return Ok(Vec::new());
        };
        return Ok(items.iter().filter_map(YVal::as_i64).collect());
    }
    let Some(items) = val.as_array() else {
        return Ok(Vec::new());
    };
    Ok(items.iter().filter_map(YVal::as_i64).collect())
}

// write-safety: drops ids of expired notifications; Rails' rerun finds them dropped
async fn save_closed_notification_ids(
    pool: &canvas_db::PgPool,
    user_id: i64,
    ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let raw = edb::user_preferences_yaml(pool, user_id)
        .await
        .map_err(db_err)?;
    let mut pairs: Vec<(YVal, YVal)> = crate::routes::dashboard::decode_prefs_hash(raw.as_deref())?;
    let seq = YVal::Array(ids.iter().map(|&id| YVal::Int(id)).collect());
    let pref_val = if ids.is_empty() {
        seq
    } else {
        let ext_yaml = yaml::encode(&seq);
        edb::upsert_user_preference_value(pool, user_id, "closed_notifications", &ext_yaml)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        YVal::Symbol("external".into())
    };
    set_yaml_pref_key(&mut pairs, "closed_notifications", pref_val);
    let dumped = yaml::encode(&YVal::Hash(pairs));
    edb::update_user_preferences_yaml(pool, user_id, &dumped, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    Ok(())
}

// ============================================================================
// 2. GetUserCourseWork
// ============================================================================

const VALID_SUBMISSION_TYPES: &[&str] = &[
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

async fn handle_get_user_course_work(req: &GqlRequest, include_typename: bool) -> Outcome {
    let Some(raw_uid) = var_id(&req.variables, "userId") else {
        return required_variable(req, "userId");
    };
    let target_uid = match super::helpers::legacy_node_id(req, &raw_uid) {
        Ok(id) => id,
        Err(out) => return out,
    };
    if target_uid != req.user_id {
        // `course_work_submissions_connection`: `[] unless object == current_user`
        let mut pi = Map::new();
        pi.insert("hasNextPage".into(), Value::Bool(false));
        pi.insert("hasPreviousPage".into(), Value::Bool(false));
        pi.insert("endCursor".into(), Value::Null);
        pi.insert("startCursor".into(), Value::Null);
        pi.insert("totalCount".into(), json!(0));
        if include_typename {
            pi.insert("__typename".into(), json!("TotalCountPageInfo"));
        }
        let mut conn = Map::new();
        conn.insert("nodes".into(), json!([]));
        conn.insert("pageInfo".into(), Value::Object(pi));
        if include_typename {
            conn.insert("__typename".into(), json!("SubmissionConnection"));
        }
        return other_user_node(req, target_uid, include_typename, "courseWorkSubmissionsConnection", Value::Object(conn)).await;
    }


    let first = var_i64(&req.variables, "first");
    let after = var_str(&req.variables, "after");
    let last = var_i64(&req.variables, "last");
    let before = var_str(&req.variables, "before");
    let course_filter = var_str(&req.variables, "courseFilter").filter(|s| !s.is_empty());
    let include_overdue = var_bool(&req.variables, "includeOverdue").unwrap_or(false);
    let include_no_due_date = var_bool(&req.variables, "includeNoDueDate").unwrap_or(false);
    let only_submitted = var_bool(&req.variables, "onlySubmitted").unwrap_or(false);

    // an `ISO8601DateTime` already: only forms other than RFC 3339 go to Rails
    let start_date = match var_str(&req.variables, "startDate") {
        None => None,
        Some(s) => Some(parse_iso8601_utc(s).ok_or(Fallback("graphql: GetUserCourseWork startDate form"))?),
    };
    // an `ISO8601DateTime` already: only forms other than RFC 3339 go to Rails
    let end_date = match var_str(&req.variables, "endDate") {
        None => None,
        Some(s) => Some(parse_iso8601_utc(s).ok_or(Fallback("graphql: GetUserCourseWork endDate form"))?),
    };

    let observed_uid = observed_user_find_by(&req.variables);

    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();

    let (user_for_submissions, mut active_course_ids) = if let Some(obs_id) = observed_uid {
        if !gdb_dash::user_exists(pool, obs_id)
            .await
            .map_err(db_err)?
        {
            return ok_empty_course_work(req, target_uid, include_typename);
        }
        let obs_courses: HashSet<i64> =
            gdb_dash::observer_course_ids_for_student(pool, req.user_id, obs_id)
                .await
                .map_err(db_err)?
                .into_iter()
                .collect();
        let student_courses = current_course_ids_for_dashboard(req, obs_id, now).await?;
        let inter: Vec<i64> = student_courses
            .into_iter()
            .filter(|cid| obs_courses.contains(cid))
            .collect();
        (obs_id, inter)
    } else {
        (
            req.user_id,
            current_course_ids_for_dashboard(req, req.user_id, now).await?,
        )
    };

    if let Some(cf) = course_filter {
        let cf_id = parse_ruby_to_i(cf);
        active_course_ids.retain(|&cid| cid == cf_id);
    }

    if active_course_ids.is_empty() {
        return ok_empty_course_work(req, target_uid, include_typename);
    }

    let current_gps: HashMap<i64, Option<i64>> = if include_overdue && !only_submitted {
        ddb::current_grading_period_ids_for_courses(pool, &active_course_ids, now)
            .await
            .map_err(db_err)?
    } else {
        HashMap::new()
    };

    let all_rows = gdb_dash::course_work_submissions(pool, user_for_submissions, &active_course_ids)
        .await
        .map_err(db_err)?;

    let filtered: Vec<gdb_dash::CourseWorkSubmissionRow> = all_rows
        .into_iter()
        .filter(|r| {
            // Status filter
            if only_submitted {
                let is_sub = r.excused == Some(true)
                    || matches!(r.workflow_state.as_str(), "submitted" | "pending_review")
                    || (r.score.is_some() && r.workflow_state == "graded");
                if !is_sub || submission_matches_missing_scope(r, now) {
                    return false;
                }
                return true;
            } else if include_overdue {
                if r.excused == Some(true) {
                    return false;
                }
                if !submission_matches_missing_scope(r, now) {
                    return false;
                }
                if let Some(gp_id) = current_gps.get(&r.course_id).copied().flatten() {
                    if r.grading_period_id != Some(gp_id) {
                        return false;
                    }
                }
            } else {
                // Default actionable items: unsubmitted, non-excused, non-graded
                if r.submitted_at.is_some() {
                    return false;
                }
                if r.excused == Some(true) {
                    return false;
                }
                if r.score.is_some() && r.workflow_state == "graded" {
                    return false;
                }
            }

            // Date range / no-due-date OR conditions
            let has_date_cond = start_date.is_some() || end_date.is_some() || include_no_due_date;
            if !has_date_cond {
                return true;
            }
            let effective_due = r.cached_due_date.or(r.assignment_due_at);
            let mut matched = false;
            match (start_date, end_date) {
                (Some(s), Some(e)) => {
                    if effective_due.is_some_and(|d| d >= s && d <= e) {
                        matched = true;
                    }
                }
                (Some(s), None) => {
                    if effective_due.is_some_and(|d| d >= s) {
                        matched = true;
                    }
                }
                (None, Some(e)) => {
                    if effective_due.is_some_and(|d| d <= e) {
                        matched = true;
                    }
                }
                (None, None) => {}
            }
            if include_no_due_date && r.cached_due_date.is_none() && r.assignment_due_at.is_none() {
                matched = true;
            }
            matched
        })
        .collect();

    let total_count = filtered.len();
    let slice = paginate_connection(
        &filtered,
        first,
        after,
        last,
        before,
        DEFAULT_MAX_PAGE_SIZE,
    );

    // Resolve overridden `assignment.dueAt` for rows on this page that have active overrides.
    let page_override_asgn_ids: Vec<i64> = slice
        .edges
        .iter()
        .filter(|(_, r)| r.has_active_overrides)
        .map(|(_, r)| r.assignment_id)
        .collect();
    let overridden_due_map = if page_override_asgn_ids.is_empty() {
        HashMap::new()
    } else {
        resolve_assignment_due_overrides(
            req,
            &slice.edges,
            &page_override_asgn_ids,
        )
        .await?
    };

    let origin = request_origin(req);

    let mut nodes_json = Vec::with_capacity(slice.edges.len());
    for (_, r) in &slice.edges {
        let secs_late = submission_seconds_late(
            r.cached_due_date,
            r.submitted_at,
            r.late_policy_status.as_deref(),
            r.seconds_late_override,
            r.submission_type.as_deref(),
            r.cached_quiz_lti,
            r.assignment_kind.as_deref(),
            r.sub_assignment_tag.as_deref(),
            now,
        )?;
        let is_late = submission_is_late(
            r.excused,
            r.custom_grade_status_id,
            r.late_policy_status.as_deref(),
            r.submitted_at,
            secs_late,
        );
        let is_missing = submission_is_missing(
            r.excused,
            r.custom_grade_status_id,
            r.grader_id,
            r.late_policy_status.as_deref(),
            r.submitted_at,
            secs_late,
            r.cached_quiz_lti,
            r.is_quiz_lti_tag,
            r.submission_types.as_deref(),
        );

        let url_asgn_id = if r.assignment_kind.as_deref() == Some("SubAssignment") {
            return Err(Fallback("graphql: GetUserCourseWork SubAssignment"));
        } else {
            r.assignment_id
        };
        let html_url = format!("{origin}/courses/{}/assignments/{url_asgn_id}", r.course_id);

        let sub_types: Vec<Value> = {
            let raw_parts: Vec<&str> = r
                .submission_types
                .as_deref()
                .unwrap_or("")
                .split(',')
                .filter(|s| !s.is_empty())
                .collect();
            // Ruby: `(SUBMISSION_TYPES & assignment.submission_types_array).to_a`
            // Preserves `SUBMISSION_TYPES` order!
            VALID_SUBMISSION_TYPES
                .iter()
                .filter(|t| raw_parts.contains(*t))
                .map(|t| Value::String((*t).to_string()))
                .collect()
        };

        let due_at = if r.has_active_overrides {
            overridden_due_map
                .get(&r.assignment_id)
                .copied()
                .unwrap_or(r.assignment_due_at)
        } else {
            r.assignment_due_at
        };

        let quiz_val = if let Some(qid) = r.quiz_id {
            let mut q = Map::new();
            q.insert("_id".into(), Value::String(qid.to_string()));
            q.insert(
                "title".into(),
                r.quiz_title.clone().map(Value::String).unwrap_or(Value::Null),
            );
            if include_typename {
                q.insert("__typename".into(), Value::String("Quiz".into()));
            }
            Value::Object(q)
        } else {
            Value::Null
        };

        let disc_val = if let Some(did) = r.discussion_id {
            let mut d = Map::new();
            d.insert("_id".into(), Value::String(did.to_string()));
            d.insert(
                "title".into(),
                r.discussion_title
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            if include_typename {
                d.insert("__typename".into(), Value::String("Discussion".into()));
            }
            Value::Object(d)
        } else {
            Value::Null
        };

        let mut course_obj = Map::new();
        course_obj.insert("_id".into(), Value::String(r.course_id.to_string()));
        course_obj.insert(
            "name".into(),
            r.course_name
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        if include_typename {
            course_obj.insert("__typename".into(), Value::String("Course".into()));
        }

        let mut asgn_obj = Map::new();
        asgn_obj.insert("_id".into(), Value::String(r.assignment_id.to_string()));
        asgn_obj.insert(
            "name".into(),
            r.assignment_name
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        asgn_obj.insert("dueAt".into(), opt_iso8601(due_at));
        asgn_obj.insert(
            "pointsPossible".into(),
            r.points_possible
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .unwrap_or(Value::Null),
        );
        asgn_obj.insert("htmlUrl".into(), Value::String(html_url));
        asgn_obj.insert("submissionTypes".into(), Value::Array(sub_types));
        asgn_obj.insert(
            "state".into(),
            Value::String(r.assignment_workflow_state.clone()),
        );
        asgn_obj.insert(
            "published".into(),
            Value::Bool(r.assignment_workflow_state == "published"),
        );
        asgn_obj.insert("quiz".into(), quiz_val);
        asgn_obj.insert("discussion".into(), disc_val);
        asgn_obj.insert("course".into(), Value::Object(course_obj));
        if include_typename {
            asgn_obj.insert("__typename".into(), Value::String("Assignment".into()));
        }

        let mut sub_obj = Map::new();
        sub_obj.insert("_id".into(), Value::String(r.id.to_string()));
        sub_obj.insert("cachedDueDate".into(), opt_iso8601(r.cached_due_date));
        sub_obj.insert("submittedAt".into(), opt_iso8601(r.submitted_at));
        sub_obj.insert("late".into(), Value::Bool(is_late));
        sub_obj.insert("missing".into(), Value::Bool(is_missing));
        sub_obj.insert("excused".into(), Value::Bool(r.excused == Some(true)));
        sub_obj.insert("state".into(), Value::String(r.workflow_state.clone()));
        sub_obj.insert("assignment".into(), Value::Object(asgn_obj));
        if include_typename {
            sub_obj.insert("__typename".into(), Value::String("Submission".into()));
        }
        nodes_json.push(Value::Object(sub_obj));
    }

    let mut page_info = Map::new();
    page_info.insert("hasNextPage".into(), Value::Bool(slice.has_next_page));
    page_info.insert(
        "hasPreviousPage".into(),
        Value::Bool(slice.has_previous_page),
    );
    page_info.insert(
        "endCursor".into(),
        slice.end_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    page_info.insert(
        "startCursor".into(),
        slice.start_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    page_info.insert("totalCount".into(), Value::Number((total_count as i64).into()));
    if include_typename {
        page_info.insert(
            "__typename".into(),
            Value::String("TotalCountPageInfo".into()),
        );
    }

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes_json));
    conn.insert("pageInfo".into(), Value::Object(page_info));
    if include_typename {
        conn.insert(
            "__typename".into(),
            Value::String("SubmissionConnection".into()),
        );
    }

    let mut user_obj = Map::new();
    user_obj.insert("_id".into(), Value::String(target_uid.to_string()));
    user_obj.insert(
        "courseWorkSubmissionsConnection".into(),
        Value::Object(conn),
    );
    if include_typename {
        user_obj.insert("__typename".into(), Value::String("User".into()));
    }

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(user_obj));
    Ok(req.call.json(data_response(data)))
}

fn ok_empty_course_work(req: &GqlRequest, user_id: i64, include_typename: bool) -> Outcome {
    let mut page_info = Map::new();
    page_info.insert("hasNextPage".into(), Value::Bool(false));
    page_info.insert("hasPreviousPage".into(), Value::Bool(false));
    page_info.insert("endCursor".into(), Value::Null);
    page_info.insert("startCursor".into(), Value::Null);
    page_info.insert("totalCount".into(), Value::Number(0.into()));
    if include_typename {
        page_info.insert(
            "__typename".into(),
            Value::String("TotalCountPageInfo".into()),
        );
    }
    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(Vec::new()));
    conn.insert("pageInfo".into(), Value::Object(page_info));
    if include_typename {
        conn.insert(
            "__typename".into(),
            Value::String("SubmissionConnection".into()),
        );
    }
    let mut user_obj = Map::new();
    user_obj.insert("_id".into(), Value::String(user_id.to_string()));
    user_obj.insert(
        "courseWorkSubmissionsConnection".into(),
        Value::Object(conn),
    );
    if include_typename {
        user_obj.insert("__typename".into(), Value::String("User".into()));
    }
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(user_obj));
    Ok(req.call.json(data_response(data)))
}

async fn resolve_assignment_due_overrides(
    req: &GqlRequest,
    edges: &[(usize, &gdb_dash::CourseWorkSubmissionRow)],
    asgn_ids: &[i64],
) -> Result<HashMap<i64, Option<NaiveDateTime>>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let course_ids: Vec<CourseId> = {
        let mut c: Vec<i64> = edges.iter().map(|(_, r)| r.course_id).collect();
        c.sort_unstable();
        c.dedup();
        c.into_iter().map(CourseId).collect()
    };
    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: course_ids,
        ..Default::default()
    };
    let mut facts = load_groups(pool, &scope)
        .await
        .map_err(db_err)?;
    let cw_scope = CourseworkScope {
        assignments: asgn_ids.to_vec(),
        ..Default::default()
    };
    coursework_facts::load(pool, &mut facts, &cw_scope)
        .await
        .map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let result = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let mut map = HashMap::new();
            for &aid in asgn_ids {
                if let Some(a) = facts.coursework.assignments.get(&aid) {
                    let (_, _, due_at) = p.assignment_overridden_dates(a, Some(UserId(req.user_id)));
                    map.insert(aid, due_at);
                }
            }
            map
        })
        .await
        .map_err(db_err)?;
    Ok(result)
}

// ============================================================================
// 3. GetUserCourses (Inbox)
// ============================================================================

async fn handle_get_user_courses(req: &GqlRequest, include_typename: bool) -> Outcome {
    let Some(raw_uid) = var_id(&req.variables, "userID") else {
        return required_variable(req, "userID");
    };
    let target_uid = match super::helpers::legacy_node_id(req, &raw_uid) {
        Ok(id) => id,
        Err(out) => return out,
    };
    let is_self = target_uid == req.user_id;
    if !is_self && !other_user_loads(req, target_uid).await? {
        return null_legacy_node(req);
    }

    let horizon_courses = var_bool(&req.variables, "horizonCourses");

    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();

    // 1. User email (`UserType#email`: requires `read_email_addresses` on domain root or target user)
    let can_read_email = if is_self {
        true
    } else {
        let shared = canvas_db::graphql_rows::shared_enrollment_course_ids(pool, target_uid, req.user_id)
            .await
            .map_err(db_err)?;
        let scope = GroupScope {
            users: vec![UserId(req.user_id), UserId(target_uid)],
            courses: shared.into_iter().map(CourseId).collect(),
            accounts: vec![AccountId(req.call.ctx.domain_root_account.id)],
            ..Default::default()
        };
        let facts = load_groups(pool, &scope).await.map_err(db_err)?;
        let env = flag_env(&req.call).await?;
        let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
        flags
            .settle(&env, |f| {
                let p = Policy::new(&facts, f, now);
                let me = Some(UserId(req.user_id));
                let root_ok = facts
                    .accounts
                    .get(&AccountId(req.call.ctx.domain_root_account.id))
                    .is_some_and(|a| p.grants(a, me, "read_email_addresses"));
                root_ok
                    || facts
                        .users
                        .get(&UserId(target_uid))
                        .is_some_and(|u| p.grants(u, me, "read_email_addresses"))
            })
            .await
            .map_err(db_err)?
    };
    let email = if can_read_email {
        gdb_dash::user_default_email(pool, target_uid)
            .await
            .map_err(db_err)?
    } else {
        None
    };

    // 2. Course nicknames (`CourseType#course_nickname` always reads `current_user`'s nicknames)
    let user_prefs_row = ddb::user_prefs(pool, req.user_id)
        .await
        .map_err(db_err)?;
    let prefs_pairs = dashboard::decode_prefs_hash(
        user_prefs_row.as_ref().and_then(|u| u.preferences.as_deref()),
    )?;
    let nicknames = dashboard::read_all_nicknames(pool, req.user_id, &prefs_pairs).await?;

    // 3 & 4. `favoriteGroupsConnection` and `favoriteCoursesConnection` return nil unless `object == current_user`.
    let (fav_groups_val, fav_courses_val) = if !is_self {
        (Value::Null, Value::Null)
    } else {
        let all_groups = gdb_dash::user_active_collaborative_groups(pool, req.user_id)
            .await
            .map_err(db_err)?;
        let fav_group_ids: HashSet<i64> = ddb::favorite_context_ids(pool, req.user_id, "Group")
            .await
            .map_err(db_err)?
            .into_iter()
            .collect();
        let fav_groups: Vec<&gdb_dash::UserGroupRow> = all_groups
            .iter()
            .filter(|g| fav_group_ids.contains(&g.id))
            .collect();
        let chosen_groups: Vec<&gdb_dash::UserGroupRow> = if !fav_groups.is_empty() {
            fav_groups
        } else {
            all_groups.iter().collect()
        };
        let groups_page = paginate_connection(
            &chosen_groups,
            None,
            None,
            None,
            None,
            DEFAULT_PAGE_SIZE,
        );

        // Check `group.grants_right?(current_user, :send_messages)` via canvas_policy
        let mut group_can_msg: HashMap<i64, bool> = HashMap::new();
        if !groups_page.edges.is_empty() {
            let group_ids: Vec<i64> = groups_page.edges.iter().map(|(_, g)| g.id).collect();
            let group_course_ids: Vec<CourseId> = groups_page
                .edges
                .iter()
                .filter(|(_, g)| g.context_type.as_deref() == Some("Course"))
                .filter_map(|(_, g)| g.context_id.map(CourseId))
                .collect();
            let scope = GroupScope {
                users: vec![UserId(req.user_id)],
                groups: group_ids.clone(),
                courses: group_course_ids,
                ..Default::default()
            };
            let facts = load_groups(pool, &scope)
                .await
                .map_err(db_err)?;
            let env = flag_env(&req.call).await?;
            let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
            group_can_msg = flags
                .settle(&env, |f| {
                    let p = Policy::new(&facts, f, now);
                    let mut m = HashMap::new();
                    for &gid in &group_ids {
                        let allowed = facts
                            .group_facts
                            .groups
                            .get(&gid)
                            .is_some_and(|g| p.grants(g, Some(UserId(req.user_id)), "send_messages"));
                        m.insert(gid, allowed);
                    }
                    m
                })
                .await
                .map_err(db_err)?;
        }

        let mut group_nodes = Vec::with_capacity(groups_page.edges.len());
        for (_, g) in &groups_page.edges {
            let mut obj = Map::new();
            obj.insert("_id".into(), Value::String(g.id.to_string()));
            obj.insert(
                "contextName".into(),
                g.name.clone().map(Value::String).unwrap_or(Value::Null),
            );
            obj.insert("assetString".into(), Value::String(format!("group_{}", g.id)));
            obj.insert(
                "canMessage".into(),
                Value::Bool(*group_can_msg.get(&g.id).unwrap_or(&false)),
            );
            if include_typename {
                obj.insert("__typename".into(), Value::String("Group".into()));
            }
            group_nodes.push(Value::Object(obj));
        }

        // 4. Favorite courses (`UserType#favorite_courses_connection` -> `User#menu_courses`)
        let menu_courses = load_menu_courses_for_user(req, req.user_id, now).await?;
        let courses_page = paginate_connection(
            &menu_courses,
            None,
            None,
            None,
            None,
            DEFAULT_PAGE_SIZE,
        );
        let mut fav_course_nodes = Vec::with_capacity(courses_page.edges.len());
        for (_, c) in &courses_page.edges {
            fav_course_nodes.push(inbox_course_json(
                c.id,
                c.name.as_deref(),
                nicknames.get(&c.id).map(String::as_str),
                include_typename,
            ));
        }

        let mut fav_groups_conn = Map::new();
        fav_groups_conn.insert("nodes".into(), Value::Array(group_nodes));
        if include_typename {
            fav_groups_conn.insert("__typename".into(), Value::String("GroupConnection".into()));
        }
        let mut fav_courses_conn = Map::new();
        fav_courses_conn.insert("nodes".into(), Value::Array(fav_course_nodes));
        if include_typename {
            fav_courses_conn.insert(
                "__typename".into(),
                Value::String("CourseConnection".into()),
            );
        }
        (Value::Object(fav_groups_conn), Value::Object(fav_courses_conn))
    };

    // 5. Enrollments (`UserType#enrollments(horizonCourses:)`)
    let mut enrollments = gdb_dash::inbox_user_enrollments(pool, target_uid, horizon_courses)
        .await
        .map_err(db_err)?;
    if !is_self && !enrollments.is_empty() {
        let cids: Vec<i64> = {
            let mut v: Vec<i64> = enrollments.iter().map(|e| e.course_id).collect();
            v.sort_unstable();
            v.dedup();
            v
        };
        let readable = readable_enrollment_course_ids(req, target_uid, &cids, now).await?;
        enrollments.retain(|e| readable.contains(&e.course_id));
    }
    let mut enrollment_nodes = Vec::with_capacity(enrollments.len());
    for e in &enrollments {
        let concluded = if is_self {
            let v = if e.section_restrict_to_dates == Some(true) && e.section_end_at.is_some() {
                e.section_end_at.unwrap() < now
            } else if e.course_restrict_to_dates == Some(true) && e.course_conclude_at.is_some() {
                e.course_conclude_at.unwrap() < now
            } else {
                let based = enrollment_state_based_on_date(
                    req,
                    e.id,
                    &e.workflow_state,
                    e.es_state.as_deref(),
                    e.es_restricted_access,
                    e.es_state_is_current,
                    e.es_access_is_current,
                    e.es_state_valid_until,
                    now,
                )
                .await?;
                based.effective.as_str() != "active"
            };
            Value::Bool(v)
        } else {
            Value::Null
        };

        let mut e_obj = Map::new();
        e_obj.insert("type".into(), Value::String(e.enrollment_type.clone()));
        e_obj.insert(
            "course".into(),
            inbox_course_json(
                e.course_id,
                e.course_name.as_deref(),
                nicknames.get(&e.course_id).map(String::as_str),
                include_typename,
            ),
        );
        e_obj.insert("concluded".into(), concluded);
        if include_typename {
            e_obj.insert("__typename".into(), Value::String("Enrollment".into()));
        }
        enrollment_nodes.push(Value::Object(e_obj));
    }

    let mut user_obj = Map::new();
    user_obj.insert(
        "id".into(),
        Value::String(encode_relay_id("User", target_uid)),
    );
    user_obj.insert(
        "email".into(),
        email.map(Value::String).unwrap_or(Value::Null),
    );
    user_obj.insert("favoriteGroupsConnection".into(), fav_groups_val);
    user_obj.insert("favoriteCoursesConnection".into(), fav_courses_val);
    user_obj.insert("enrollments".into(), Value::Array(enrollment_nodes));
    if include_typename {
        user_obj.insert("__typename".into(), Value::String("User".into()));
    }

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(user_obj));
    Ok(req.call.json(data_response(data)))
}

/// Courses where `enrollment.grants_right?(current_user, session, :read)` holds
/// for an enrollment belonging to `target_uid` (non-self).
async fn readable_enrollment_course_ids(
    req: &GqlRequest,
    target_uid: i64,
    course_ids: &[i64],
    now: NaiveDateTime,
) -> Result<HashSet<i64>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let scope = GroupScope {
        users: vec![UserId(req.user_id), UserId(target_uid)],
        courses: course_ids.iter().copied().map(CourseId).collect(),
        ..Default::default()
    };
    let facts = load_groups(pool, &scope).await.map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let me = Some(UserId(req.user_id));
    let rights: Vec<(i64, bool, bool, bool)> = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            course_ids
                .iter()
                .filter_map(|&cid| {
                    let c = facts.courses.get(&CourseId(cid))?;
                    let direct = p.grants(c, me, "manage_students")
                        || p.grants(c, me, "allow_course_admin_actions")
                        || p.grants(c, me, "read_roster");
                    let grades = p.grants(c, me, "manage_grades") || p.grants(c, me, "view_all_grades");
                    let admin = direct || grades || p.grants(c, me, "read_as_admin");
                    Some((cid, direct, grades, admin))
                })
                .collect()
        })
        .await
        .map_err(db_err)?;

    let mut out = HashSet::new();
    let obs_pairs = gdb_dash::observed_students_in_courses(pool, req.user_id, course_ids)
        .await
        .map_err(db_err)?;
    for (cid, sid) in obs_pairs {
        if sid == target_uid {
            out.insert(cid);
        }
    }
    for (cid, direct, grades, admin) in rights {
        if direct {
            out.insert(cid);
            continue;
        }
        if grades {
            let vis = super::helpers::EnrollmentVisibility::load(pool, cid, req.user_id, false, admin).await?;
            let enrs = canvas_db::graphql_rows::user_course_enrollment_sections(pool, cid, target_uid)
                .await
                .map_err(db_err)?;
            if enrs.iter().any(|(sec, ty)| {
                matches!(ty.as_str(), "StudentEnrollment" | "StudentViewEnrollment")
                    && vis.internal_admits(*sec, ty, target_uid)
            }) {
                out.insert(cid);
            }
        }
    }
    Ok(out)
}

fn inbox_course_json(
    id: i64,
    name: Option<&str>,
    nickname: Option<&str>,
    include_typename: bool,
) -> Value {
    let mut obj = Map::new();
    obj.insert("_id".into(), Value::String(id.to_string()));
    obj.insert(
        "courseNickname".into(),
        nickname
            .map(|s| Value::String(s.to_string()))
            .unwrap_or(Value::Null),
    );
    obj.insert(
        "contextName".into(),
        name.map(|s| Value::String(s.to_string()))
            .unwrap_or(Value::Null),
    );
    obj.insert("assetString".into(), Value::String(format!("course_{id}")));
    if include_typename {
        obj.insert("__typename".into(), Value::String("Course".into()));
    }
    Value::Object(obj)
}

/// Computes `User#menu_courses` (matching `app/models/user.rb:3384`).
async fn load_menu_courses_for_user(
    req: &GqlRequest,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<Vec<ddb::MenuCourseRow>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    if gdb_dash::has_temporary_invitations(pool, user_id)
        .await
        .map_err(db_err)?
    {
        return Err(Fallback("graphql: GetUserCourses temporary invitations"));
    }
    let limit: usize = canvas_db::settings::get(pool, "menu_course_limit")
        .await
        .map_err(db_err)?
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(20);
    let fav_ids = ddb::favorite_context_ids(pool, user_id, "Course")
        .await
        .map_err(db_err)?;
    let mut courses = ddb::courses_with_primary_enrollment(pool, user_id, None, None)
        .await
        .map_err(db_err)?;
    let favorites = if fav_ids.is_empty() {
        Vec::new()
    } else {
        ddb::courses_with_primary_enrollment(pool, user_id, Some(&fav_ids), None)
            .await
            .map_err(db_err)?
    };

    courses.sort_by(|a, b| {
        a.primary_enrollment_rank
            .cmp(&b.primary_enrollment_rank)
            .then_with(|| {
                let da = now - a.primary_enrollment_date.unwrap_or(now);
                let db_ = now - b.primary_enrollment_date.unwrap_or(now);
                da.cmp(&db_)
            })
    });
    courses.truncate(limit);
    crate::routes::calendar::collate_by(
        &mut courses,
        |c| c.name.as_deref().unwrap_or(""),
        |_, _| std::cmp::Ordering::Equal,
        false,
        "graphql: GetUserCourses ICU sort key",
    )?;
    courses.sort_by_key(|c| c.primary_enrollment_rank);

    let all_cids: Vec<i64> = courses
        .iter()
        .chain(favorites.iter())
        .map(|c| c.id)
        .collect();
    if all_cids.is_empty() {
        return Ok(Vec::new());
    }
    let scope = GroupScope {
        users: vec![UserId(user_id)],
        courses: all_cids.iter().copied().map(CourseId).collect(),
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let (any_k5, horizon_admin): (bool, HashMap<i64, bool>) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let mut k5 = false;
            let mut hadmin = HashMap::new();
            for c in courses.iter().chain(favorites.iter()) {
                if p.inherited_setting(AccountId(c.account_id), "enable_as_k5_account", false)
                    .0
                {
                    k5 = true;
                }
                if c.horizon_course {
                    let is_admin = facts
                        .courses
                        .get(&CourseId(c.id))
                        .is_some_and(|fc| p.grants(fc, Some(UserId(user_id)), "read_as_admin"));
                    hadmin.insert(c.id, is_admin);
                }
            }
            (k5, hadmin)
        })
        .await
        .map_err(db_err)?;

    if any_k5 {
        return Err(Fallback("graphql: GetUserCourses K5 menu_courses"));
    }

    let mut menu = if favorites.is_empty() {
        courses
    } else {
        favorites
    };
    menu.retain(|c| !c.horizon_course || *horizon_admin.get(&c.id).unwrap_or(&false));
    Ok(menu)
}

// ============================================================================
// 4. GetUserAnnouncements
// ============================================================================

fn is_plain_text_safe(s: &str) -> bool {
    !s.contains(['<', '>', '&', '\r', '\0'])
}

/// Escapes bare `&` in plain text (no `<`, `>`, `\r`, `\0`) to match
/// `Nokogiri::HTML5.fragment(s).to_html` / `api_user_content`.
/// If an existing `&` starts an entity (`&...;`), falls back unless it is `&amp;`.
fn rewrite_plain_text_amp(s: &str) -> Option<String> {
    if s.contains(['<', '>', '\r', '\0']) {
        return None;
    }
    if !s.contains('&') {
        return Some(s.to_string());
    }
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + 16);
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if s[i..].starts_with("&amp;") {
                out.push_str("&amp;");
                i += 5;
            } else if i + 1 < bytes.len() && bytes[i + 1].is_ascii_whitespace() {
                out.push_str("&amp;");
                i += 1;
            } else {
                return None;
            }
        } else {
            let ch = s[i..].chars().next()?;
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    Some(out)
}

async fn safe_announcement_message(
    req: &GqlRequest,
    raw: Option<&str>,
    context_id: i64,
    topic_id: i64,
) -> Result<Value, Fallback> {
    let Some(s) = raw else {
        return Ok(Value::Null);
    };
    if s.trim().is_empty() || is_plain_text_safe(s) {
        return Ok(Value::String(s.to_string()));
    }
    if let Some(rewritten) = rewrite_plain_text_amp(s) {
        return Ok(Value::String(rewritten));
    }
    if let Some(inner) = s.strip_prefix("<p>").and_then(|x| x.strip_suffix("</p>")) {
        if let Some(rewritten) = rewrite_plain_text_amp(inner) {
            return Ok(Value::String(format!("<p>{rewritten}</p>")));
        }
    }
    let loc = format!("discussion_topic_{topic_id}");
    let html = crate::routes::calendar::rewrite_api_user_content(
        &req.call,
        s,
        "Course",
        context_id,
        None,
        Some(&loc),
        Some(req.user_id),
        false,
    )
    .await?;
    Ok(Value::String(html))
}

async fn handle_get_user_announcements(req: &GqlRequest, include_typename: bool) -> Outcome {
    let Some(raw_uid) = var_id(&req.variables, "userId") else {
        return required_variable(req, "userId");
    };
    let target_uid = match super::helpers::legacy_node_id(req, &raw_uid) {
        Ok(id) => id,
        Err(out) => return out,
    };
    if target_uid != req.user_id {
        // `discussion_participants_connection` is nil for another user
        return other_user_node(req, target_uid, include_typename, "discussionParticipantsConnection", Value::Null).await;
    }

    let Some(first) = var_i64(&req.variables, "first") else {
        return required_variable(req, "first");
    };
    let after = var_str(&req.variables, "after");
    let read_state = var_str(&req.variables, "readState");
    let observed_uid = observed_user_find_by(&req.variables);


    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();

    let (user_for_participants, active_course_ids) = if let Some(obs_id) = observed_uid {
        if !gdb_dash::user_exists(pool, obs_id)
            .await
            .map_err(db_err)?
        {
            return ok_empty_announcements(req, target_uid, include_typename);
        }
        let obs_courses: HashSet<i64> =
            gdb_dash::observer_course_ids_for_student(pool, req.user_id, obs_id)
                .await
                .map_err(db_err)?
                .into_iter()
                .collect();
        let student_courses = current_course_ids_for_dashboard(req, obs_id, now).await?;
        let inter: Vec<i64> = student_courses
            .into_iter()
            .filter(|cid| obs_courses.contains(cid))
            .collect();
        (obs_id, inter)
    } else {
        (
            req.user_id,
            current_course_ids_for_dashboard(req, req.user_id, now).await?,
        )
    };

    if active_course_ids.is_empty() {
        return ok_empty_announcements(req, target_uid, include_typename);
    }

    let rows = gdb_dash::user_announcements(
        pool,
        user_for_participants,
        &active_course_ids,
        read_state,
        now,
    )
    .await
    .map_err(db_err)?;

    let total_count = rows.len();
    let slice = paginate_connection(
        &rows,
        Some(first),
        after,
        None,
        None,
        DEFAULT_MAX_PAGE_SIZE,
    );

    let mut nodes_json = Vec::with_capacity(slice.edges.len());
    for (_, r) in &slice.edges {
        // `DiscussionTopic#low_level_locked_for?`: `locked == true` sets `can_view: true`,
        // so the announcement message is still shown.
        let msg_val = safe_announcement_message(req, r.message.as_deref(), r.context_id, r.topic_id).await?;

        // `DiscussionType#author`: if `anonymous_state` is non-nil, only show author if
        // they hold Teacher/TA/Designer enrollment in the course.
        let show_author = match (r.anonymous_state.as_deref(), r.author_id) {
            (Some(_), Some(aid)) => {
                let roles = canvas_db::graphql_discussions::course_roles_for_users(
                    pool,
                    r.context_id,
                    &[aid],
                    false,
                )
                .await
                .map_err(db_err)?;
                roles.get(&aid).is_some_and(|rs| {
                    rs.iter().any(|t| {
                        matches!(
                            t.as_str(),
                            "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
                        )
                    })
                })
            }
            (Some(_), None) => false,
            (None, _) => true,
        };

        let author_val = if show_author && let Some(aid) = r.author_id {
            let avatar_url = avatar_url_no_fallback(
                req,
                aid,
                r.author_avatar_image_url.as_deref(),
                r.author_avatar_image_source.as_deref(),
                r.author_avatar_state.as_deref(),
            )
            .await?;
            let mut a = Map::new();
            a.insert("_id".into(), Value::String(aid.to_string()));
            a.insert(
                "name".into(),
                r.author_name
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            a.insert(
                "avatarUrl".into(),
                avatar_url.map(Value::String).unwrap_or(Value::Null),
            );
            if include_typename {
                a.insert("__typename".into(), Value::String("User".into()));
            }
            Value::Object(a)
        } else {
            Value::Null
        };

        let mut topic_obj = Map::new();
        topic_obj.insert("_id".into(), Value::String(r.topic_id.to_string()));
        topic_obj.insert(
            "title".into(),
            r.title.clone().map(Value::String).unwrap_or(Value::Null),
        );
        topic_obj.insert("message".into(), msg_val);
        topic_obj.insert("createdAt".into(), Value::String(iso8601(r.created_at)));
        topic_obj.insert(
            "contextName".into(),
            r.course_name
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        topic_obj.insert("contextId".into(), Value::String(r.context_id.to_string()));
        topic_obj.insert("isAnnouncement".into(), Value::Bool(true));
        topic_obj.insert("author".into(), author_val);
        if include_typename {
            topic_obj.insert("__typename".into(), Value::String("Discussion".into()));
        }

        let mut part_obj = Map::new();
        part_obj.insert(
            "id".into(),
            Value::String(encode_relay_id("DiscussionParticipant", r.participant_id)),
        );
        part_obj.insert(
            "read".into(),
            Value::Bool(r.participant_workflow_state == "read"),
        );
        part_obj.insert("discussionTopic".into(), Value::Object(topic_obj));
        if include_typename {
            part_obj.insert(
                "__typename".into(),
                Value::String("DiscussionParticipant".into()),
            );
        }
        nodes_json.push(Value::Object(part_obj));
    }

    let mut page_info = Map::new();
    page_info.insert("hasNextPage".into(), Value::Bool(slice.has_next_page));
    page_info.insert(
        "hasPreviousPage".into(),
        Value::Bool(slice.has_previous_page),
    );
    page_info.insert(
        "startCursor".into(),
        slice.start_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    page_info.insert(
        "endCursor".into(),
        slice.end_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    page_info.insert("totalCount".into(), Value::Number((total_count as i64).into()));
    if include_typename {
        page_info.insert(
            "__typename".into(),
            Value::String("TotalCountPageInfo".into()),
        );
    }

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes_json));
    conn.insert("pageInfo".into(), Value::Object(page_info));
    if include_typename {
        conn.insert(
            "__typename".into(),
            Value::String("DiscussionParticipantConnection".into()),
        );
    }

    let mut user_obj = Map::new();
    user_obj.insert("_id".into(), Value::String(target_uid.to_string()));
    user_obj.insert(
        "discussionParticipantsConnection".into(),
        Value::Object(conn),
    );
    if include_typename {
        user_obj.insert("__typename".into(), Value::String("User".into()));
    }

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(user_obj));
    Ok(req.call.json(data_response(data)))
}

fn ok_empty_announcements(req: &GqlRequest, user_id: i64, include_typename: bool) -> Outcome {
    let mut page_info = Map::new();
    page_info.insert("hasNextPage".into(), Value::Bool(false));
    page_info.insert("hasPreviousPage".into(), Value::Bool(false));
    page_info.insert("startCursor".into(), Value::Null);
    page_info.insert("endCursor".into(), Value::Null);
    page_info.insert("totalCount".into(), Value::Number(0.into()));
    if include_typename {
        page_info.insert(
            "__typename".into(),
            Value::String("TotalCountPageInfo".into()),
        );
    }
    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(Vec::new()));
    conn.insert("pageInfo".into(), Value::Object(page_info));
    if include_typename {
        conn.insert(
            "__typename".into(),
            Value::String("DiscussionParticipantConnection".into()),
        );
    }
    let mut user_obj = Map::new();
    user_obj.insert("_id".into(), Value::String(user_id.to_string()));
    user_obj.insert(
        "discussionParticipantsConnection".into(),
        Value::Object(conn),
    );
    if include_typename {
        user_obj.insert("__typename".into(), Value::String("User".into()));
    }
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(user_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 5. GetCourseInstructorsPaginated
// ============================================================================

async fn handle_get_course_instructors(req: &GqlRequest, include_typename: bool) -> Outcome {
    // `[ID!]!` through `relay_or_legacy_ids_prepare_func("Course")`, then
    // `course_ids & user_course_ids.map(&:to_s)`: only canonical digits match.
    let raw_cids = super::helpers::list_items(req.variables.get("courseIds"));
    let mut req_course_ids = Vec::with_capacity(raw_cids.len());
    for item in raw_cids {
        let raw = super::helpers::id_text(item);
        match super::helpers::prepare_relay_or_legacy_id(&raw, "Course") {
            Prepared::Id(s) => req_course_ids.extend(s.parse::<i64>().ok().filter(|id| id.to_string() == s)),
            Prepared::InvalidInput => {
                return super::helpers::field_invalid_input(&req.raw_query, "courseInstructorsConnection", &raw)
                    .map(|b| req.call.json(b))
                    .ok_or(Fallback("graphql: GetCourseInstructorsPaginated id argument position"));
            }
            Prepared::WrongType => return Err(super::helpers::prepared_list_error()),
        }
    }
    let requested = !raw_cids.is_empty();

    let first = var_i64(&req.variables, "first");
    let after = var_str(&req.variables, "after");
    let observed_uid = observed_user_find_by(&req.variables);

    let mut types_to_filter: Vec<&str> = Vec::new();
    if let Some(arr) = req
        .variables
        .get("enrollmentTypes")
        .and_then(Value::as_array)
    {
        for v in arr {
            if let Some(s) = v.as_str() {
                if matches!(s, "TeacherEnrollment" | "TaEnrollment") && !types_to_filter.contains(&s)
                {
                    types_to_filter.push(s);
                }
            }
        }
    }
    if types_to_filter.is_empty() {
        types_to_filter = vec!["TeacherEnrollment", "TaEnrollment"];
    }

    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();

    let user_course_ids: Vec<i64> = if let Some(obs_id) = observed_uid {
        if !gdb_dash::user_exists(pool, obs_id)
            .await
            .map_err(db_err)?
        {
            return ok_empty_instructors(req, include_typename);
        }
        gdb_dash::observer_course_ids_for_student(pool, req.user_id, obs_id)
            .await
            .map_err(db_err)?
    } else {
        gdb_dash::participating_course_ids(pool, req.user_id)
            .await
            .map_err(db_err)?
    };

    let course_ids: Vec<i64> = if !requested {
        user_course_ids
    } else {
        let allowed: HashSet<i64> = user_course_ids.into_iter().collect();
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for cid in req_course_ids {
            if allowed.contains(&cid) && seen.insert(cid) {
                out.push(cid);
            }
        }
        out
    };

    if course_ids.is_empty() {
        return ok_empty_instructors(req, include_typename);
    }

    let flat_rows = gdb_dash::course_instructors(pool, &course_ids, &types_to_filter, now)
        .await
        .map_err(db_err)?;

    // Group rows by instructor user_id preserving `users.sortable_name ASC` order.
    struct InstructorGroup<'a> {
        first: &'a gdb_dash::CourseInstructorEnrollmentRow,
        enrollments: Vec<&'a gdb_dash::CourseInstructorEnrollmentRow>,
    }
    let mut groups: Vec<InstructorGroup<'_>> = Vec::new();
    let mut group_idx: HashMap<i64, usize> = HashMap::new();
    for r in &flat_rows {
        if let Some(&idx) = group_idx.get(&r.user_id) {
            groups[idx].enrollments.push(r);
        } else {
            let idx = groups.len();
            group_idx.insert(r.user_id, idx);
            groups.push(InstructorGroup {
                first: r,
                enrollments: vec![r],
            });
        }
    }

    // Match `InstructorConnection` pagination semantics.
    let total_count = groups.len();
    let page_size = (first.unwrap_or(5).max(0) as usize).min(DEFAULT_MAX_PAGE_SIZE);
    let offset = after
        .filter(|s| !s.is_empty())
        .and_then(decode_cursor)
        .unwrap_or(0);
    let start = offset.min(total_count);
    let end = (start + page_size).min(total_count);
    let has_next_page = end < total_count;
    let has_previous_page = offset > 0;
    let page_groups = &groups[start..end];
    let start_cursor = if page_groups.is_empty() {
        None
    } else {
        Some(encode_cursor(offset + 1))
    };
    let end_cursor = if page_groups.is_empty() {
        None
    } else {
        Some(encode_cursor(offset + page_groups.len()))
    };

    let mut nodes_json = Vec::with_capacity(page_groups.len());
    for g in page_groups {
        let u = g.first;
        let avatar_url = avatar_url_no_fallback(
            req,
            u.user_id,
            u.avatar_image_url.as_deref(),
            u.avatar_image_source.as_deref(),
            u.avatar_state.as_deref(),
        )
        .await?;

        let mut user_obj = Map::new();
        user_obj.insert("_id".into(), Value::String(u.user_id.to_string()));
        user_obj.insert(
            "name".into(),
            Value::String(u.user_name.clone().unwrap_or_default()),
        );
        user_obj.insert(
            "sortableName".into(),
            u.sortable_name
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        user_obj.insert(
            "shortName".into(),
            u.short_name
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        user_obj.insert(
            "avatarUrl".into(),
            avatar_url.map(Value::String).unwrap_or(Value::Null),
        );
        // `InstructorUserInfoType#email`: `object.email_cached? ? object.email : nil`
        user_obj.insert("email".into(), Value::Null);
        if include_typename {
            user_obj.insert(
                "__typename".into(),
                Value::String("InstructorUserInfo".into()),
            );
        }

        let mut enr_json = Vec::with_capacity(g.enrollments.len());
        for e in &g.enrollments {
            let mut c_obj = Map::new();
            c_obj.insert("_id".into(), Value::String(e.course_id.to_string()));
            c_obj.insert(
                "name".into(),
                Value::String(e.course_name.clone().unwrap_or_default()),
            );
            c_obj.insert(
                "courseCode".into(),
                e.course_code
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            if include_typename {
                c_obj.insert(
                    "__typename".into(),
                    Value::String("InstructorCourseInfo".into()),
                );
            }

            let mut r_obj = Map::new();
            r_obj.insert("_id".into(), Value::String(e.role_id.to_string()));
            r_obj.insert("name".into(), Value::String(e.role_name.clone()));
            if include_typename {
                r_obj.insert(
                    "__typename".into(),
                    Value::String("EnrollmentRole".into()),
                );
            }

            let mut e_obj = Map::new();
            e_obj.insert("course".into(), Value::Object(c_obj));
            e_obj.insert("type".into(), Value::String(e.enrollment_type.clone()));
            e_obj.insert("role".into(), Value::Object(r_obj));
            e_obj.insert(
                "enrollmentState".into(),
                Value::String(e.enrollment_state.clone()),
            );
            if include_typename {
                e_obj.insert(
                    "__typename".into(),
                    Value::String("InstructorEnrollmentInfo".into()),
                );
            }
            enr_json.push(Value::Object(e_obj));
        }

        let mut node_obj = Map::new();
        node_obj.insert("user".into(), Value::Object(user_obj));
        node_obj.insert("enrollments".into(), Value::Array(enr_json));
        if include_typename {
            node_obj.insert(
                "__typename".into(),
                Value::String("InstructorWithEnrollments".into()),
            );
        }
        nodes_json.push(Value::Object(node_obj));
    }

    let mut page_info = Map::new();
    page_info.insert("hasNextPage".into(), Value::Bool(has_next_page));
    page_info.insert("hasPreviousPage".into(), Value::Bool(has_previous_page));
    page_info.insert(
        "startCursor".into(),
        start_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    page_info.insert(
        "endCursor".into(),
        end_cursor.map(Value::String).unwrap_or(Value::Null),
    );
    page_info.insert("totalCount".into(), Value::Number((total_count as i64).into()));
    if include_typename {
        page_info.insert(
            "__typename".into(),
            Value::String("TotalCountPageInfo".into()),
        );
    }

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes_json));
    conn.insert("pageInfo".into(), Value::Object(page_info));
    if include_typename {
        conn.insert(
            "__typename".into(),
            Value::String("InstructorWithEnrollmentsConnection".into()),
        );
    }

    let mut data = Map::new();
    data.insert("courseInstructorsConnection".into(), Value::Object(conn));
    Ok(req.call.json(data_response(data)))
}

fn ok_empty_instructors(req: &GqlRequest, include_typename: bool) -> Outcome {
    let mut page_info = Map::new();
    page_info.insert("hasNextPage".into(), Value::Bool(false));
    page_info.insert("hasPreviousPage".into(), Value::Bool(false));
    page_info.insert("startCursor".into(), Value::Null);
    page_info.insert("endCursor".into(), Value::Null);
    page_info.insert("totalCount".into(), Value::Number(0.into()));
    if include_typename {
        page_info.insert(
            "__typename".into(),
            Value::String("TotalCountPageInfo".into()),
        );
    }
    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(Vec::new()));
    conn.insert("pageInfo".into(), Value::Object(page_info));
    if include_typename {
        conn.insert(
            "__typename".into(),
            Value::String("InstructorWithEnrollmentsConnection".into()),
        );
    }
    let mut data = Map::new();
    data.insert("courseInstructorsConnection".into(), Value::Object(conn));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 6. GetUserCourseStatistics
// ============================================================================

async fn handle_get_user_course_statistics(req: &GqlRequest, include_typename: bool) -> Outcome {
    let Some(raw_uid) = var_id(&req.variables, "userId") else {
        return required_variable(req, "userId");
    };
    let Some(start_str) = var_str(&req.variables, "startDate") else {
        return required_variable(req, "startDate");
    };
    let Some(end_str) = var_str(&req.variables, "endDate") else {
        return required_variable(req, "endDate");
    };
    // `ISO8601DateTime`s already: only forms other than RFC 3339 go to Rails
    let (Some(start_date), Some(end_date)) = (parse_iso8601_utc(start_str), parse_iso8601_utc(end_str)) else {
        return Err(Fallback("graphql: GetUserCourseStatistics date form"));
    };
    // variables are coerced before `legacyNode` resolves
    let target_uid = match super::helpers::legacy_node_id(req, &raw_uid) {
        Ok(id) => id,
        Err(out) => return out,
    };
    let is_self = target_uid == req.user_id;
    if !is_self && !other_user_loads(req, target_uid).await? {
        return null_legacy_node(req);
    }

    // `observed_user_id.present?`, then `student.id.to_s == observed_user_id.to_s`:
    // only the canonical digits match (an id no row has otherwise). A blank
    // id filters nothing, but isn't nil.
    let observed_raw = var_id(&req.variables, "observedUserId");
    let observed_given = observed_raw.is_some();
    let observed_uid = observed_raw.filter(|s| !s.trim().is_empty()).map(|s| {
        s.parse::<i64>().ok().filter(|id| id.to_string() == s).unwrap_or(crate::api::find::NO_ROW)
    });

    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();

    let mut enrollments = gdb_dash::current_course_enrollments(pool, target_uid)
        .await
        .map_err(db_err)?;
    if !is_self && !enrollments.is_empty() {
        let cids: Vec<i64> = {
            let mut v: Vec<i64> = enrollments.iter().map(|e| e.course_id).collect();
            v.sort_unstable();
            v.dedup();
            v
        };
        let readable = readable_enrollment_course_ids(req, target_uid, &cids, now).await?;
        enrollments.retain(|e| readable.contains(&e.course_id));
    }

    if enrollments.is_empty() {
        let mut user_obj = Map::new();
        user_obj.insert("_id".into(), Value::String(target_uid.to_string()));
        user_obj.insert("enrollments".into(), Value::Array(Vec::new()));
        if include_typename {
            user_obj.insert("__typename".into(), Value::String("User".into()));
        }
        let mut data = Map::new();
        data.insert("legacyNode".into(), Value::Object(user_obj));
        return Ok(req.call.json(data_response(data)));
    }

    let unique_course_ids: Vec<i64> = {
        let mut ids: Vec<i64> = enrollments.iter().map(|e| e.course_id).collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    };

    // Check `course.grants_right?(current_user, :read)` for every course.
    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: unique_course_ids.iter().copied().map(CourseId).collect(),
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let can_read_course: HashMap<i64, bool> = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let mut m = HashMap::new();
            for &cid in &unique_course_ids {
                let ok = facts
                    .courses
                    .get(&CourseId(cid))
                    .is_some_and(|c| p.grants(c, Some(UserId(req.user_id)), "read"));
                m.insert(cid, ok);
            }
            m
        })
        .await
        .map_err(db_err)?;

    // Determine observed students per course.
    let obs_pairs = gdb_dash::observed_students_in_courses(pool, req.user_id, &unique_course_ids)
        .await
        .map_err(db_err)?;
    let mut obs_by_course: HashMap<i64, Vec<i64>> = HashMap::new();
    for (cid, sid) in obs_pairs {
        let list = obs_by_course.entry(cid).or_default();
        if !list.contains(&sid) {
            list.push(sid);
        }
    }

    // Map each readable course -> `Option<user_id_for_submissions>` (`None` means `submissionStatistics: null`).
    let mut target_user_by_course: HashMap<i64, Option<i64>> = HashMap::new();
    let mut courses_by_target_user: HashMap<i64, Vec<i64>> = HashMap::new();

    for &cid in &unique_course_ids {
        if !*can_read_course.get(&cid).unwrap_or(&false) {
            target_user_by_course.insert(cid, None);
            continue;
        }
        let mut observed_students = obs_by_course.get(&cid).cloned().unwrap_or_default();
        if let Some(obs_id) = observed_uid {
            observed_students.retain(|&s| s == obs_id);
        }
        if !observed_students.is_empty() {
            // `ObserverCourseSubmissionDataLoader`: non-nil `observed_user_id`
            // (including blank `""`) matches `s.id.to_s == @observed_user_id.to_s`
            // (empty submissions when blank); nil falls back to observer cookie.
            let selected = if observed_given {
                observed_uid.and_then(|obs_id| observed_students.into_iter().find(|&s| s == obs_id))
            } else {
                super::helpers::selected_observed_student(
                    req.cookie_header.as_deref(),
                    req.user_id,
                    &observed_students,
                )
            };
            // `submissionStatistics` is still non-null (0 counts) when selected is None.
            target_user_by_course.insert(cid, Some(selected.unwrap_or(crate::api::find::NO_ROW)));
            if let Some(uid) = selected {
                courses_by_target_user.entry(uid).or_default().push(cid);
            }
        } else if !observed_given {
            target_user_by_course.insert(cid, Some(req.user_id));
            courses_by_target_user
                .entry(req.user_id)
                .or_default()
                .push(cid);
        } else {
            target_user_by_course.insert(cid, None);
        }
    }

    let current_gps: HashMap<i64, Option<i64>> =
        ddb::current_grading_period_ids_for_courses(pool, &unique_course_ids, now)
            .await
            .map_err(db_err)?;

    // Load submissions grouped by `(target_user_id, course_id)`.
    let mut subs_by_course: HashMap<i64, Vec<gdb_dash::StatSubmissionRow>> = HashMap::new();
    for (uid, cids) in courses_by_target_user {
        let rows = gdb_dash::stat_submissions_for_user_courses(pool, uid, &cids)
            .await
            .map_err(db_err)?;
        for r in rows {
            subs_by_course.entry(r.course_id).or_default().push(r);
        }
    }

    // Compute stats per course once.
    let mut stats_by_course: HashMap<i64, Value> = HashMap::new();
    for &cid in &unique_course_ids {
        if target_user_by_course.get(&cid).copied().flatten().is_none() {
            stats_by_course.insert(cid, Value::Null);
            continue;
        }
        let subs = subs_by_course.get(&cid).map(Vec::as_slice).unwrap_or(&[]);
        let current_gp = current_gps.get(&cid).copied().flatten();
        let mut due_count: i64 = 0;
        let mut missing_count: i64 = 0;
        let mut submitted_count: i64 = 0;

        for s in subs {
            let secs_late = submission_seconds_late(
                s.cached_due_date,
                s.submitted_at,
                s.late_policy_status.as_deref(),
                s.seconds_late_override,
                s.submission_type.as_deref(),
                s.cached_quiz_lti,
                s.assignment_kind.as_deref(),
                s.sub_assignment_tag.as_deref(),
                now,
            )?;
            let is_missing = submission_is_missing(
                s.excused,
                s.custom_grade_status_id,
                s.grader_id,
                s.late_policy_status.as_deref(),
                s.submitted_at,
                secs_late,
                s.cached_quiz_lti,
                s.is_quiz_lti_tag,
                s.submission_types.as_deref(),
            );
            let is_submitted = s.workflow_state == "submitted";
            let is_graded = submission_is_graded(s.excused, s.score, &s.workflow_state);
            let is_excused = s.excused == Some(true);

            // `submissions_due_count(start_date:, end_date:)`
            if let Some(due) = s.cached_due_date {
                if due >= start_date
                    && due <= end_date
                    && due > now
                    && !is_submitted
                    && !is_graded
                    && !is_excused
                    && !is_missing
                {
                    due_count += 1;
                }
            }
            // `missing_submissions_count(only_current_grading_period: true)`
            if is_missing {
                let in_gp = match current_gp {
                    Some(gp_id) => s.grading_period_id == Some(gp_id),
                    None => true,
                };
                if in_gp {
                    missing_count += 1;
                }
            }
            // `submissions_submitted_count` (no start/end args in this query)
            if !is_missing && (is_submitted || is_graded || is_excused) {
                submitted_count += 1;
            }
        }

        let mut st_obj = Map::new();
        st_obj.insert("submissionsDueCount".into(), Value::Number(due_count.into()));
        st_obj.insert(
            "missingSubmissionsCount".into(),
            Value::Number(missing_count.into()),
        );
        st_obj.insert(
            "submissionsSubmittedCount".into(),
            Value::Number(submitted_count.into()),
        );
        if include_typename {
            st_obj.insert(
                "__typename".into(),
                Value::String("SubmissionStatistics".into()),
            );
        }
        stats_by_course.insert(cid, Value::Object(st_obj));
    }

    let mut enr_json = Vec::with_capacity(enrollments.len());
    for e in &enrollments {
        let mut c_obj = Map::new();
        c_obj.insert("_id".into(), Value::String(e.course_id.to_string()));
        c_obj.insert(
            "name".into(),
            e.course_name
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        c_obj.insert(
            "submissionStatistics".into(),
            stats_by_course
                .get(&e.course_id)
                .cloned()
                .unwrap_or(Value::Null),
        );
        if include_typename {
            c_obj.insert("__typename".into(), Value::String("Course".into()));
        }

        let mut e_obj = Map::new();
        e_obj.insert("course".into(), Value::Object(c_obj));
        if include_typename {
            e_obj.insert("__typename".into(), Value::String("Enrollment".into()));
        }
        enr_json.push(Value::Object(e_obj));
    }

    let mut user_obj = Map::new();
    user_obj.insert("_id".into(), Value::String(target_uid.to_string()));
    user_obj.insert("enrollments".into(), Value::Array(enr_json));
    if include_typename {
        user_obj.insert("__typename".into(), Value::String("User".into()));
    }

    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(user_obj));
    Ok(req.call.json(data_response(data)))
}

// ============================================================================
// 7. UpdateWidgetDashboardConfig
// ============================================================================

async fn handle_update_widget_dashboard_config(req: &GqlRequest, include_typename: bool) -> Outcome {
    let Some(widget_id) = req.variables.get("widgetId").and_then(Value::as_str) else {
        return required_variable(req, "widgetId");
    };
    let filters_val = req.variables.get("filters");

    let filters_obj: Option<&Map<String, Value>> = match filters_val {
        None | Some(Value::Null) => None,
        Some(Value::Bool(false)) => None,
        Some(Value::Object(map)) => {
            if let Err(msg) = validate_widget_filters_err(widget_id, map) {
                return super::helpers::root_field_error(req, "updateWidgetDashboardConfig", &msg);
            }
            Some(map)
        }
        Some(_) => {
            return super::helpers::root_field_error(
                req,
                "updateWidgetDashboardConfig",
                "filters must be an object",
            );
        }
    };

    let pool = req.call.ctx.app.db.default_pool();
    let env = flag_env(&req.call).await?;
    let root_target = Target::account(&env, req.call.ctx.domain_root_account.id)
        .await
        .map_err(db_err)?;
    let is_educator = env
        .feature_enabled(&root_target, "educator_dashboard")
        .await
        .unwrap_or(false)
        && gdb_dash::is_educator_dashboard_user(pool, req.user_id)
            .await
            .map_err(db_err)?;
    let pref_key = if is_educator {
        "educator_dashboard_config"
    } else {
        "widget_dashboard_config"
    };

    let user_prefs_raw = ddb::user_prefs(pool, req.user_id)
        .await
        .map_err(db_err)?
        .and_then(|u| u.preferences);

    let mut prefs_pairs: Vec<(YVal, YVal)> = crate::routes::dashboard::decode_prefs_hash(user_prefs_raw.as_deref())?;

    let existing_val = get_pref_from_pairs(pool, req.user_id, &prefs_pairs, pref_key).await?;
    let mut config_pairs: Vec<(YVal, YVal)> = match existing_val {
        None | Some(YVal::Nil) => Vec::new(),
        Some(YVal::Hash(h)) | Some(YVal::HashWithIndifferentAccess(h)) => h,
        Some(_) => return Err(Fallback("graphql: non-hash widget_dashboard_config")),
    };

    if let Some(fmap) = filters_obj {
        let new_filter_yaml = json_object_to_yaml(fmap)?;
        let filters_pos = config_pairs
            .iter()
            .position(|(k, _)| matches!(k, YVal::Str(s) if s == "filters"));
        match filters_pos {
            Some(pos) => match &mut config_pairs[pos].1 {
                YVal::Hash(inner) | YVal::HashWithIndifferentAccess(inner) => {
                    set_yaml_str_key(inner, widget_id, new_filter_yaml);
                }
                YVal::Nil => {
                    config_pairs[pos].1 =
                        YVal::Hash(vec![(YVal::Str(widget_id.to_string()), new_filter_yaml)]);
                }
                _ => {
                    return Err(Fallback(
                        "graphql: non-hash filters in widget_dashboard_config",
                    ));
                }
            },
            None => {
                config_pairs.push((
                    YVal::Str("filters".into()),
                    YVal::Hash(vec![(YVal::Str(widget_id.to_string()), new_filter_yaml)]),
                ));
            }
        }
    }

    let now = req.call.ctx.clock.now_naive();
    if config_pairs.is_empty() {
        let already_empty = matches!(
            get_pref_raw_entry(&prefs_pairs, pref_key),
            Some(YVal::Hash(h)) if h.is_empty()
        );
        if !already_empty {
            set_yaml_pref_key(&mut prefs_pairs, pref_key, YVal::Hash(Vec::new()));
            let dumped = yaml::encode(&YVal::Hash(prefs_pairs));
            ddb::update_user_preferences(pool, req.user_id, &dumped, now)
                .await
                .map_err(crate::api::Fallback::after_write)?;
        }
    } else {
        let encoded = yaml::encode(&YVal::Hash(config_pairs));
        ddb::upsert_pref_value(pool, req.user_id, pref_key, None, &encoded)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        let already_ext = matches!(
            get_pref_raw_entry(&prefs_pairs, pref_key),
            Some(YVal::Symbol(s)) if s == "external"
        );
        if !already_ext {
            set_yaml_pref_key(&mut prefs_pairs, pref_key, YVal::Symbol("external".into()));
            let dumped = yaml::encode(&YVal::Hash(prefs_pairs));
            ddb::update_user_preferences(pool, req.user_id, &dumped, now)
                .await
                .map_err(crate::api::Fallback::after_write)?;
        }
    }

    let mut payload = Map::new();
    payload.insert("widgetId".into(), Value::String(widget_id.to_string()));
    payload.insert(
        "filters".into(),
        filters_val.cloned().unwrap_or(Value::Null),
    );
    payload.insert("errors".into(), Value::Null);
    if include_typename {
        payload.insert(
            "__typename".into(),
            Value::String("UpdateWidgetDashboardConfigPayload".into()),
        );
    }

    let mut data = Map::new();
    data.insert("updateWidgetDashboardConfig".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

#[cfg(test)]
fn validate_widget_filters(widget_id: &str, filters: &Map<String, Value>) -> bool {
    validate_widget_filters_err(widget_id, filters).is_ok()
}

fn validate_widget_filters_err(widget_id: &str, filters: &Map<String, Value>) -> Result<(), String> {
    if filters.keys().any(|k| k.is_empty()) {
        return Err("filter keys must be non-empty strings".into());
    }
    match widget_id {
        "announcements-widget" => {
            if let Some(v) = filters.get("filter")
                && !matches!(v.as_str(), Some("unread" | "read" | "all"))
            {
                return Err("filter must be one of: unread, read, all".into());
            }
            let invalid: Vec<&str> = filters
                .keys()
                .map(String::as_str)
                .filter(|k| *k != "filter")
                .collect();
            if !invalid.is_empty() {
                return Err(format!(
                    "invalid filter keys for announcements widget: {}",
                    invalid.join(", ")
                ));
            }
            Ok(())
        }
        "todo-list-widget" => {
            if let Some(v) = filters.get("filter")
                && !matches!(
                    v.as_str(),
                    Some("incomplete_items" | "complete_items" | "all")
                )
            {
                return Err("filter must be one of: incomplete_items, complete_items, all".into());
            }
            let invalid: Vec<&str> = filters
                .keys()
                .map(String::as_str)
                .filter(|k| *k != "filter")
                .collect();
            if !invalid.is_empty() {
                return Err(format!(
                    "invalid filter keys for todo list widget: {}",
                    invalid.join(", ")
                ));
            }
            Ok(())
        }
        "course-work-widget" | "course-work-combined-widget" | "course-work-summary-widget" => {
            if let Some(v) = filters.get("selectedCourse") {
                let ok = v.as_str().is_some_and(|s| {
                    s == "all"
                        || s.strip_prefix("course_").is_some_and(|rest| {
                            !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
                        })
                });
                if !ok {
                    return Err("selectedCourse must be 'all' or 'course_{id}'".into());
                }
            }
            if let Some(v) = filters.get("selectedDateFilter")
                && !matches!(v.as_str(), Some("not_submitted" | "missing" | "submitted"))
            {
                return Err(
                    "selectedDateFilter must be one of: not_submitted, missing, submitted".into(),
                );
            }
            let invalid: Vec<&str> = filters
                .keys()
                .map(String::as_str)
                .filter(|k| !matches!(*k, "selectedCourse" | "selectedDateFilter"))
                .collect();
            if !invalid.is_empty() {
                return Err(format!(
                    "invalid filter keys for course work widget: {}",
                    invalid.join(", ")
                ));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn get_pref_raw_entry<'a>(pairs: &'a [(YVal, YVal)], key: &str) -> Option<&'a YVal> {
    pairs
        .iter()
        .find(|(k, _)| matches!(k, YVal::Symbol(s) | YVal::Str(s) if s == key))
        .map(|(_, v)| v)
}

async fn get_pref_from_pairs(
    pool: &canvas_db::PgPool,
    user_id: i64,
    pairs: &[(YVal, YVal)],
    key: &str,
) -> Result<Option<YVal>, Fallback> {
    match get_pref_raw_entry(pairs, key) {
        None | Some(YVal::Nil) => Ok(None),
        Some(YVal::Symbol(s)) if s == "external" => {
            let Some(row) = ddb::get_pref_value(pool, user_id, key, None)
                .await
                .map_err(db_err)?
            else {
                return Ok(None);
            };
            let Some(raw) = row.value else {
                return Ok(None);
            };
            if raw.trim().is_empty() {
                return Ok(None);
            }
            let parsed =
                crate::api::raised::yaml(&raw)?;
            Ok(Some(parsed))
        }
        Some(other) => Ok(Some(other.clone())),
    }
}

fn set_yaml_pref_key(pairs: &mut Vec<(YVal, YVal)>, key: &str, val: YVal) {
    if let Some(pos) = pairs
        .iter()
        .position(|(k, _)| matches!(k, YVal::Symbol(s) | YVal::Str(s) if s == key))
    {
        pairs[pos].1 = val;
    } else {
        pairs.push((YVal::Symbol(key.to_string()), val));
    }
}

fn set_yaml_str_key(pairs: &mut Vec<(YVal, YVal)>, key: &str, val: YVal) {
    if let Some(pos) = pairs
        .iter()
        .position(|(k, _)| matches!(k, YVal::Str(s) if s == key))
    {
        pairs[pos].1 = val;
    } else {
        pairs.push((YVal::Str(key.to_string()), val));
    }
}

fn json_to_yaml(v: &Value) -> Result<YVal, Fallback> {
    match v {
        Value::Null => Ok(YVal::Nil),
        Value::Bool(b) => Ok(YVal::Bool(*b)),
        // no crate enables serde_json's `arbitrary_precision`, so `as_f64`
        // is `Some` for every number
        Value::Number(n) => Ok(match n.as_i64() {
            Some(i) => YVal::Int(i),
            None => YVal::Float(n.as_f64().unwrap_or(f64::NAN)),
        }),
        Value::String(s) => Ok(YVal::Str(s.clone())),
        Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(json_to_yaml(item)?);
            }
            Ok(YVal::Array(out))
        }
        Value::Object(map) => json_object_to_yaml(map),
    }
}

fn json_object_to_yaml(map: &Map<String, Value>) -> Result<YVal, Fallback> {
    let mut pairs = Vec::with_capacity(map.len());
    for (k, v) in map {
        pairs.push((YVal::Str(k.clone()), json_to_yaml(v)?));
    }
    Ok(YVal::HashWithIndifferentAccess(pairs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_are_distinct_and_nonempty() {
        let h = hashes();
        let all = [
            &h.dashboard_notifications_plain,
            &h.dashboard_notifications_apollo,
            &h.user_course_work_plain,
            &h.user_course_work_apollo,
            &h.user_courses_plain,
            &h.user_courses_apollo,
            &h.user_announcements_plain,
            &h.user_announcements_apollo,
            &h.course_instructors_plain,
            &h.course_instructors_apollo,
            &h.user_course_stats_plain,
            &h.user_course_stats_apollo,
            &h.update_widget_config_plain,
            &h.update_widget_config_apollo,
        ];
        let set: HashSet<&str> = all.iter().map(|s| s.as_str()).collect();
        assert_eq!(set.len(), all.len());
        for s in all {
            assert_eq!(s.len(), 64);
        }
    }

    #[test]
    fn validates_widget_filters() {
        let ok_ann: Map<String, Value> =
            serde_json::from_str(r#"{"filter":"unread"}"#).unwrap();
        assert!(validate_widget_filters("announcements-widget", &ok_ann));
        let bad_ann: Map<String, Value> =
            serde_json::from_str(r#"{"filter":"bogus"}"#).unwrap();
        assert!(!validate_widget_filters("announcements-widget", &bad_ann));

        let ok_cw: Map<String, Value> = serde_json::from_str(
            r#"{"selectedCourse":"course_42","selectedDateFilter":"missing"}"#,
        )
        .unwrap();
        assert!(validate_widget_filters(
            "course-work-combined-widget",
            &ok_cw
        ));
        let bad_cw: Map<String, Value> =
            serde_json::from_str(r#"{"selectedCourse":"course_abc"}"#).unwrap();
        assert!(!validate_widget_filters(
            "course-work-combined-widget",
            &bad_cw
        ));
    }

    #[test]
    fn parses_ruby_to_i() {
        assert_eq!(parse_ruby_to_i("42"), 42);
        assert_eq!(parse_ruby_to_i("  123abc"), 123);
        assert_eq!(parse_ruby_to_i("course_42"), 0);
    }
}
