//! Read queries for the `audit` route group:
//! `auditor_authentication_records`, `auditor_course_records`,
//! `auditor_grade_change_records`, plus the read-only lookups their controllers
//! and compound JSON serializers perform (`pseudonyms`, `page_views`,
//! `assignments`, `submissions`, `scores`, `enrollments`, `accounts`, `users`,
//! `courses`).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool, Postgres, QueryBuilder, Row};

use crate::serializer_rows::Visibility;

/// Cursor from `EventStream::IndexStrategy::ActiveRecord`.
#[derive(Clone, Copy, Debug)]
pub enum BookmarkCursor {
    /// New `[timestamp, id]` format. `include` is true only for `MergeProxy`
    /// subcollections after the bookmark's source index.
    TimeAndId {
        created_at: crate::civil_date::WideTime,
        id: i64,
        include: bool,
    },
    /// Legacy timestamp-only string format.
    TimeOnly { created_at: crate::civil_date::WideTime },
}

fn push_time_and_cursor(
    qb: &mut QueryBuilder<'_, Postgres>,
    oldest: Option<crate::civil_date::WideTime>,
    newest: Option<crate::civil_date::WideTime>,
    cursor: Option<BookmarkCursor>,
) {
    if let Some(t) = oldest {
        qb.push(" AND created_at >= ").push_bind(t.pg_literal()).push("::text::timestamp");
    }
    if let Some(t) = newest {
        qb.push(" AND created_at <= ").push_bind(t.pg_literal()).push("::text::timestamp");
    }
    if let Some(c) = cursor {
        match c {
            BookmarkCursor::TimeAndId { created_at, id, include } => {
                let op = if include { "<=" } else { "<" };
                qb.push(" AND (created_at < ")
                    .push_bind(created_at.pg_literal()).push("::text::timestamp")
                    .push(" OR (created_at = ")
                    .push_bind(created_at.pg_literal()).push("::text::timestamp")
                    .push(" AND id ")
                    .push(op)
                    .push(" ")
                    .push_bind(id)
                    .push("))");
            }
            BookmarkCursor::TimeOnly { created_at } => {
                qb.push(" AND created_at < ").push_bind(created_at.pg_literal()).push("::text::timestamp");
            }
        }
    }
}

/// `PageView.pv4?`: `enable_page_views == 'pv4'` or `read_from_pv4 == 'true'`.
pub async fn page_views_pv4(pool: &PgPool) -> Result<bool, sqlx::Error> {
    let method = crate::settings::get(pool, "enable_page_views").await?;
    if method.as_deref() == Some("pv4") {
        return Ok(true);
    }
    let read_pv4 = crate::settings::get(pool, "read_from_pv4").await?;
    Ok(read_pv4.as_deref() == Some("true"))
}

// --- Auditor rows ---

#[derive(Clone, Debug, FromRow)]
pub struct AuthEventRow {
    pub id: i64,
    pub uuid: String,
    pub account_id: i64,
    pub event_type: String,
    pub pseudonym_id: i64,
    pub request_id: String,
    pub user_id: i64,
    pub created_at: NaiveDateTime,
}

#[derive(Clone, Copy, Debug)]
pub enum AuthFilter {
    Pseudonym(i64),
    Account(i64),
    User(i64),
}

pub async fn auth_events(
    pool: &PgPool,
    filter: AuthFilter,
    oldest: Option<crate::civil_date::WideTime>,
    newest: Option<crate::civil_date::WideTime>,
    cursor: Option<BookmarkCursor>,
    limit: i64,
) -> Result<Vec<AuthEventRow>, sqlx::Error> {
    let mut qb = QueryBuilder::<Postgres>::new(
        "SELECT id, uuid, account_id, event_type, pseudonym_id, request_id, user_id, created_at
         FROM auditor_authentication_records WHERE ",
    );
    match filter {
        AuthFilter::Pseudonym(id) => {
            qb.push("pseudonym_id = ").push_bind(id);
        }
        AuthFilter::Account(id) => {
            qb.push("account_id = ").push_bind(id);
        }
        AuthFilter::User(id) => {
            qb.push("user_id = ").push_bind(id);
        }
    }
    push_time_and_cursor(&mut qb, oldest, newest, cursor);
    qb.push(" ORDER BY created_at DESC, id DESC LIMIT ").push_bind(limit);
    qb.build_query_as().fetch_all(pool).await
}

#[derive(Clone, Debug, FromRow)]
pub struct CourseEventRow {
    pub id: i64,
    pub uuid: String,
    pub account_id: i64,
    pub course_id: i64,
    pub data: Option<String>,
    pub event_source: String,
    pub event_type: String,
    pub request_id: String,
    pub sis_batch_id: Option<i64>,
    pub user_id: Option<i64>,
    pub created_at: NaiveDateTime,
}

#[derive(Clone, Copy, Debug)]
pub enum CourseAuditFilter {
    Course(i64),
    Account(i64),
}

pub async fn course_events(
    pool: &PgPool,
    filter: CourseAuditFilter,
    oldest: Option<crate::civil_date::WideTime>,
    newest: Option<crate::civil_date::WideTime>,
    cursor: Option<BookmarkCursor>,
    limit: i64,
) -> Result<Vec<CourseEventRow>, sqlx::Error> {
    let mut qb = QueryBuilder::<Postgres>::new(
        "SELECT id, uuid, account_id, course_id, data, event_source, event_type,
                request_id, sis_batch_id, user_id, created_at
         FROM auditor_course_records WHERE ",
    );
    match filter {
        CourseAuditFilter::Course(id) => {
            qb.push("course_id = ").push_bind(id);
        }
        CourseAuditFilter::Account(id) => {
            qb.push("account_id = ").push_bind(id);
        }
    }
    push_time_and_cursor(&mut qb, oldest, newest, cursor);
    qb.push(" ORDER BY created_at DESC, id DESC LIMIT ").push_bind(limit);
    qb.build_query_as().fetch_all(pool).await
}

#[derive(Clone, Debug, FromRow)]
pub struct GradeChangeEventRow {
    pub id: i64,
    pub uuid: String,
    pub account_id: i64,
    pub root_account_id: i64,
    pub assignment_id: Option<i64>,
    pub context_id: i64,
    pub context_type: String,
    pub event_type: String,
    pub excused_after: bool,
    pub excused_before: bool,
    pub grade_after: Option<String>,
    pub grade_before: Option<String>,
    pub graded_anonymously: Option<bool>,
    pub grader_id: Option<i64>,
    pub points_possible_after: Option<f64>,
    pub points_possible_before: Option<f64>,
    pub request_id: String,
    pub score_after: Option<f64>,
    pub score_before: Option<f64>,
    pub student_id: i64,
    pub submission_id: Option<i64>,
    pub submission_version_number: Option<i32>,
    pub created_at: NaiveDateTime,
    pub grading_period_id: Option<i64>,
}

#[derive(Clone, Debug, Default)]
pub enum AssignmentCond {
    #[default]
    Any,
    OverrideNull,
    Ids(Vec<i64>),
}

#[derive(Clone, Debug, Default)]
pub struct GradeChangeFilter {
    pub course_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub assignment: AssignmentCond,
    pub student_id: Option<i64>,
    pub grader_id: Option<i64>,
}

pub async fn grade_change_events(
    pool: &PgPool,
    filter: &GradeChangeFilter,
    oldest: Option<crate::civil_date::WideTime>,
    newest: Option<crate::civil_date::WideTime>,
    cursor: Option<BookmarkCursor>,
    limit: i64,
) -> Result<Vec<GradeChangeEventRow>, sqlx::Error> {
    let mut qb = QueryBuilder::<Postgres>::new(
        "SELECT id, uuid, account_id, root_account_id, assignment_id, context_id, context_type,
                event_type, excused_after, excused_before, grade_after, grade_before,
                graded_anonymously, grader_id, points_possible_after, points_possible_before,
                request_id, score_after, score_before, student_id, submission_id,
                submission_version_number, created_at, grading_period_id
         FROM auditor_grade_change_records WHERE 1=1",
    );
    if let Some(cid) = filter.course_id {
        qb.push(" AND context_id = ")
            .push_bind(cid)
            .push(" AND context_type = 'Course'");
    }
    if let Some(raid) = filter.root_account_id {
        qb.push(" AND root_account_id = ").push_bind(raid);
    }
    match &filter.assignment {
        AssignmentCond::Any => {}
        AssignmentCond::OverrideNull => {
            qb.push(" AND assignment_id IS NULL");
        }
        AssignmentCond::Ids(ids) => {
            qb.push(" AND assignment_id = ANY(").push_bind(ids.clone()).push(")");
        }
    }
    if let Some(sid) = filter.student_id {
        qb.push(" AND student_id = ").push_bind(sid);
    }
    if let Some(gid) = filter.grader_id {
        qb.push(" AND grader_id = ").push_bind(gid);
    }
    push_time_and_cursor(&mut qb, oldest, newest, cursor);
    qb.push(" ORDER BY created_at DESC, id DESC LIMIT ").push_bind(limit);
    qb.build_query_as().fetch_all(pool).await
}

// --- Entity lookups for controllers ---

#[derive(Clone, Debug, FromRow)]
pub struct ActivePseudonym {
    pub id: i64,
    pub account_id: i64,
    pub user_id: i64,
}

pub async fn find_active_pseudonym(
    pool: &PgPool,
    id: i64,
) -> Result<Option<ActivePseudonym>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, account_id, user_id FROM pseudonyms
         WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_account_by_id(
    pool: &PgPool,
    id: i64,
    root_only: bool,
    active_only: bool,
) -> Result<Option<i64>, sqlx::Error> {
    let mut qb = QueryBuilder::<Postgres>::new("SELECT id FROM accounts WHERE id = ");
    qb.push_bind(id);
    if root_only {
        qb.push(" AND root_account_id = 0 AND id != 0");
    }
    if active_only {
        qb.push(" AND workflow_state <> 'deleted'");
    }
    qb.push(" LIMIT 1");
    qb.build_query_scalar().fetch_optional(pool).await
}

pub async fn find_account_by_sis(
    pool: &PgPool,
    col: &str,
    val: &str,
    scoped_root_id: Option<i64>,
    root_only: bool,
    active_only: bool,
) -> Result<Option<i64>, sqlx::Error> {
    let col = match col {
        "sis_source_id" | "integration_id" | "lti_context_id" | "uuid" => col,
        _ => return Ok(None),
    };
    let mut qb = QueryBuilder::<Postgres>::new("SELECT id FROM accounts WHERE ");
    qb.push(col).push(" = ").push_bind(val);
    if let Some(root) = scoped_root_id {
        qb.push(" AND root_account_id = ").push_bind(root);
    }
    if root_only {
        qb.push(" AND root_account_id = 0 AND id != 0");
    }
    if active_only {
        qb.push(" AND workflow_state <> 'deleted'");
    }
    qb.push(" LIMIT 1");
    qb.build_query_scalar().fetch_optional(pool).await
}

pub async fn find_active_user_by_id(pool: &PgPool, id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM users WHERE id = $1 AND workflow_state <> 'deleted'")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn user_pseudonym_account_ids(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT a.id
         FROM accounts a
         INNER JOIN pseudonyms p ON p.account_id = a.id
         WHERE p.user_id = $1 AND p.workflow_state <> 'deleted'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn user_active_pseudonym_ids_in_accounts(
    pool: &PgPool,
    user_id: i64,
    account_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if account_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT id FROM pseudonyms
         WHERE user_id = $1 AND account_id = ANY($2) AND workflow_state <> 'deleted'
         ORDER BY id",
    )
    .bind(user_id)
    .bind(account_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AuditCourse {
    pub id: i64,
    pub account_id: i64,
    pub root_account_id: i64,
    pub locale: Option<String>,
    pub settings: Option<String>,
    pub grading_standard_id: Option<i64>,
}

pub async fn find_course_by_id(
    pool: &PgPool,
    id: i64,
    root_account_id: Option<i64>,
) -> Result<Option<AuditCourse>, sqlx::Error> {
    let mut qb = QueryBuilder::<Postgres>::new(
        "SELECT id, account_id, root_account_id, locale, settings, grading_standard_id
         FROM courses WHERE id = ",
    );
    qb.push_bind(id);
    if let Some(root) = root_account_id {
        qb.push(" AND root_account_id = ").push_bind(root);
    }
    qb.push(" LIMIT 1");
    qb.build_query_as().fetch_optional(pool).await
}

pub async fn find_course_by_sis(
    pool: &PgPool,
    col: &str,
    val: &str,
    scoped_root_id: Option<i64>,
) -> Result<Option<AuditCourse>, sqlx::Error> {
    let col = match col {
        "sis_source_id" | "integration_id" | "lti_context_id" | "uuid" => col,
        _ => return Ok(None),
    };
    let mut qb = QueryBuilder::<Postgres>::new(
        "SELECT id, account_id, root_account_id, locale, settings, grading_standard_id
         FROM courses WHERE ",
    );
    qb.push(col).push(" = ").push_bind(val);
    if let Some(root) = scoped_root_id {
        qb.push(" AND root_account_id = ").push_bind(root);
    }
    qb.push(" LIMIT 1");
    qb.build_query_as().fetch_optional(pool).await
}

#[derive(Clone, Debug, FromRow)]
pub struct AuditAssignment {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub has_sub_assignments: bool,
    pub anonymous_grading: bool,
    pub muted: bool,
}

pub async fn find_assignment_by_id(
    pool: &PgPool,
    id: i64,
    course_id: Option<i64>,
    active_only: bool,
) -> Result<Option<AuditAssignment>, sqlx::Error> {
    let mut qb = QueryBuilder::<Postgres>::new(
        "SELECT id, context_id, context_type, has_sub_assignments,
                COALESCE(anonymous_grading, false) AS anonymous_grading,
                COALESCE(muted, false) AS muted
         FROM assignments WHERE type = 'Assignment' AND id = ",
    );
    qb.push_bind(id);
    if let Some(cid) = course_id {
        qb.push(" AND context_type = 'Course' AND context_id = ").push_bind(cid);
    }
    if active_only {
        qb.push(" AND workflow_state <> 'deleted'");
    }
    qb.push(" LIMIT 1");
    qb.build_query_as().fetch_optional(pool).await
}

pub async fn sub_assignment_ids(
    pool: &PgPool,
    parent_assignment_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM assignments
         WHERE parent_assignment_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(parent_assignment_id)
    .fetch_all(pool)
    .await
}

pub async fn course_has_user(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM users u
            INNER JOIN enrollments e ON e.user_id = u.id
            WHERE e.course_id = $1 AND u.id = $2
        )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn account_has_associated_user(
    pool: &PgPool,
    account_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM user_account_associations
            WHERE account_id = $1 AND user_id = $2
        )",
    )
    .bind(account_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `course.students_visible_to(user, include: :priors_and_deleted)` user IDs.
pub async fn visible_student_ids(
    pool: &PgPool,
    course_id: i64,
    visibility: &Visibility,
    can_see_student_view: bool,
) -> Result<Vec<i64>, sqlx::Error> {
    let mut qb = QueryBuilder::<Postgres>::new(
        "SELECT DISTINCT e.user_id FROM enrollments e
         WHERE e.course_id = ",
    );
    qb.push_bind(course_id);
    if can_see_student_view {
        qb.push(" AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')");
    } else {
        qb.push(" AND e.type = 'StudentEnrollment'");
    }
    match visibility {
        Visibility::Full | Visibility::Limited => {}
        Visibility::Sections(secs) | Visibility::SectionsLimited(secs) => {
            if secs.is_empty() {
                return Ok(vec![]);
            }
            qb.push(" AND e.course_section_id = ANY(").push_bind(secs.clone()).push(")");
        }
        Visibility::Restricted(ids) => {
            if ids.is_empty() {
                return Ok(vec![]);
            }
            qb.push(" AND e.user_id = ANY(").push_bind(ids.clone()).push(")");
        }
    }
    qb.build_query_scalar().fetch_all(pool).await
}

pub async fn assignments_anon_muted(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<(i64, bool, bool)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, COALESCE(anonymous_grading, false), COALESCE(muted, false)
         FROM assignments
         WHERE type = 'Assignment' AND id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn submission_grades(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, grade FROM submissions WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

#[derive(Clone, Debug, FromRow)]
pub struct OverrideScoreRow {
    pub course_id: i64,
    pub user_id: i64,
    pub grading_period_id: Option<i64>,
    pub override_score: Option<f64>,
}

pub async fn override_scores(
    pool: &PgPool,
    course_user_pairs: &[(i64, i64)],
    gp_triples: &[(i64, i64, i64)],
) -> Result<Vec<OverrideScoreRow>, sqlx::Error> {
    let mut out = Vec::new();
    if !course_user_pairs.is_empty() {
        let mut qb = QueryBuilder::<Postgres>::new(
            "SELECT e.course_id, e.user_id, s.grading_period_id, s.override_score
             FROM scores s
             INNER JOIN enrollments e ON e.id = s.enrollment_id
             WHERE s.workflow_state = 'active' AND s.course_score = true AND (",
        );
        for (i, (c, u)) in course_user_pairs.iter().enumerate() {
            if i > 0 {
                qb.push(" OR ");
            }
            qb.push("(e.course_id = ").push_bind(*c).push(" AND e.user_id = ").push_bind(*u).push(")");
        }
        qb.push(")");
        out.extend(qb.build_query_as::<OverrideScoreRow>().fetch_all(pool).await?);
    }
    if !gp_triples.is_empty() {
        let mut qb = QueryBuilder::<Postgres>::new(
            "SELECT e.course_id, e.user_id, s.grading_period_id, s.override_score
             FROM scores s
             INNER JOIN enrollments e ON e.id = s.enrollment_id
             WHERE s.workflow_state = 'active' AND (",
        );
        for (i, (c, u, gp)) in gp_triples.iter().enumerate() {
            if i > 0 {
                qb.push(" OR ");
            }
            qb.push("(e.course_id = ")
                .push_bind(*c)
                .push(" AND e.user_id = ")
                .push_bind(*u)
                .push(" AND s.grading_period_id = ")
                .push_bind(*gp)
                .push(")");
        }
        qb.push(")");
        out.extend(qb.build_query_as::<OverrideScoreRow>().fetch_all(pool).await?);
    }
    Ok(out)
}

// --- Linked collection rows ---

#[derive(Clone, Debug, FromRow)]
pub struct AuditPseudonym {
    pub id: i64,
    pub user_id: i64,
    pub account_id: i64,
    pub unique_id: String,
    pub sis_user_id: Option<String>,
    pub integration_id: Option<String>,
    pub authentication_provider_id: Option<i64>,
    pub authentication_provider_type: Option<String>,
    pub created_at: NaiveDateTime,
    pub workflow_state: String,
    pub declared_user_type: Option<String>,
}

pub async fn pseudonyms_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<AuditPseudonym>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT p.id, p.user_id, p.account_id, p.unique_id, p.sis_user_id, p.integration_id,
                p.authentication_provider_id, ap.auth_type AS authentication_provider_type,
                p.created_at, p.workflow_state, p.declared_user_type
         FROM pseudonyms p
         LEFT JOIN authentication_providers ap ON ap.id = p.authentication_provider_id
         WHERE p.id = ANY($1)
         ORDER BY p.id",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AuditPageView {
    pub request_id: String,
    pub session_id: Option<String>,
    pub user_id: i64,
    pub url: Option<String>,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub asset_id: Option<i64>,
    pub asset_type: Option<String>,
    pub controller: Option<String>,
    pub action: Option<String>,
    pub interaction_seconds: Option<f64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub developer_key_id: Option<i64>,
    pub user_request: Option<bool>,
    pub render_time: Option<f64>,
    pub user_agent: Option<String>,
    pub asset_user_access_id: Option<i64>,
    pub participated: Option<bool>,
    pub summarized: Option<bool>,
    pub account_id: Option<i64>,
    pub real_user_id: Option<i64>,
    pub http_method: Option<String>,
    pub remote_ip: Option<String>,
    pub developer_key_name: Option<String>,
}

pub async fn page_views_by_request_ids(
    pool: &PgPool,
    request_ids: &[String],
) -> Result<Vec<AuditPageView>, sqlx::Error> {
    if request_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT pv.request_id, pv.session_id, pv.user_id, pv.url, pv.context_id, pv.context_type,
                pv.asset_id, pv.asset_type, pv.controller, pv.action, pv.interaction_seconds,
                pv.created_at, pv.updated_at, pv.developer_key_id, pv.user_request, pv.render_time,
                pv.user_agent, pv.asset_user_access_id, pv.participated, pv.summarized,
                pv.account_id, pv.real_user_id, pv.http_method, pv.remote_ip,
                dk.name AS developer_key_name
         FROM page_views pv
         LEFT JOIN developer_keys dk ON dk.id = pv.developer_key_id
         WHERE pv.request_id = ANY($1)
         ORDER BY pv.request_id",
    )
    .bind(request_ids)
    .fetch_all(pool)
    .await
}

/// `Course.where(id: ids)` has no ORDER BY: rows come in heap order.
pub async fn existing_course_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar("SELECT id FROM courses WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// `Model.where(id: ids).to_a` with no ORDER BY. The order is whatever plan
/// Postgres picks, so this sends Rails' exact statement (`"t".*`, the ids
/// inlined in the caller's order, unprepared): the same SQL on the same
/// table gets the same plan. Switchman queries each shard in first-seen
/// order.
pub async fn heap_ordered_ids(pool: &PgPool, table: &'static str, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = |schema: &str, ids: &[i64]| {
        let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(", ");
        format!("SELECT \"{table}\".* FROM {schema}\"{table}\" WHERE \"{table}\".\"id\" IN ({list})")
    };
    let ids_of = |rows: Vec<sqlx::postgres::PgRow>| -> Result<Vec<i64>, sqlx::Error> {
        rows.iter().map(|r| r.try_get::<i64, _>("id")).collect()
    };
    let login = crate::shards::default_shard_id(pool).await?;
    if login == 0 {
        let rows = sqlx::query(&sql("\"public\".", ids)).persistent(false).fetch_all(pool).await?;
        return ids_of(rows);
    }
    let mut out = Vec::new();
    for (shard, group) in crate::shards::group_by_shard(ids) {
        // the shard's own table, not the cross-shard view, keeps its heap order
        if shard == 0 || shard == login {
            let mut tx = crate::shards::read_on(pool, Some(login)).await?;
            out.extend(ids_of(sqlx::query(&sql("", &group)).persistent(false).fetch_all(&mut *tx).await?)?);
            continue;
        }
        let locals: Vec<i64> = group.iter().map(|&id| canvas_core::id::GlobalId(id).local()).collect();
        let mut tx = crate::shards::read_on(pool, Some(shard)).await?;
        let found = ids_of(sqlx::query(&sql("", &locals)).persistent(false).fetch_all(&mut *tx).await?)?;
        out.extend(found.into_iter().map(|id| crate::shards::global_id(shard, id)));
    }
    Ok(out)
}

/// `User.where(id: ids)` has no ORDER BY: rows come in heap order.
pub async fn existing_user_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar("SELECT id FROM users WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// `Account.where(id: ids)` has no ORDER BY: rows come in heap order.
pub async fn existing_account_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar("SELECT id FROM accounts WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}
