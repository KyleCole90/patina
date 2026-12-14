//! The columns the API serializers read (`lib/api/v1/{user,section}.rb`),
//! loaded by id in one query per table. Callers batch: a page of users is
//! one call to each function, never one per row.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct User {
    pub id: i64,
    pub name: Option<String>,
    pub sortable_name: Option<String>,
    pub short_name: Option<String>,
    pub created_at: NaiveDateTime,
    pub workflow_state: String,
    pub merged_into_user_id: Option<i64>,
    pub pronouns: Option<String>,
    pub avatar_image_url: Option<String>,
    pub avatar_image_source: Option<String>,
    pub avatar_state: Option<String>,
    pub locale: Option<String>,
    /// `serialize :preferences`: Psych YAML with symbol keys.
    pub preferences: Option<String>,
    pub uuid: Option<String>,
    /// Whether any `user_past_lti_ids` row exists (`past_uuid` may differ).
    pub has_past_lti_ids: bool,
}

/// `User#fake_student?`'s `enrollments.where(type: "StudentViewEnrollment").exists?`
/// for each id (any workflow state).
pub async fn student_view_users(pool: &PgPool, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments WHERE type = 'StudentViewEnrollment' AND user_id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn users(pool: &PgPool, ids: &[i64]) -> Result<Vec<User>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, sortable_name, short_name, created_at, workflow_state, merged_into_user_id,
                pronouns, avatar_image_url, avatar_image_source, avatar_state, locale, preferences, uuid,
                EXISTS (SELECT 1 FROM public.user_past_lti_ids x WHERE x.user_id = users.id) AS has_past_lti_ids
         FROM public.users WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct Pseudonym {
    pub id: i64,
    pub user_id: i64,
    pub account_id: i64,
    pub unique_id: String,
    pub sis_user_id: Option<String>,
    pub integration_id: Option<String>,
    pub sis_batch_id: Option<i64>,
    pub workflow_state: String,
    pub position: Option<i32>,
}

/// Every login of `user_ids`, deleted ones included, in `position` order
/// (`has_many :pseudonyms, -> { ordered }`).
pub async fn pseudonyms(pool: &PgPool, user_ids: &[i64]) -> Result<Vec<Pseudonym>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, account_id, unique_id, sis_user_id, integration_id, sis_batch_id,
                workflow_state, position
         FROM public.pseudonyms WHERE user_id = ANY($1) ORDER BY position, id",
    )
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

pub async fn pseudonyms_by_id(pool: &PgPool, ids: &[i64]) -> Result<Vec<Pseudonym>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, account_id, unique_id, sis_user_id, integration_id, sis_batch_id,
                workflow_state, position
         FROM public.pseudonyms WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `User#email_channel`: the first unretired email channel by position.
pub async fn emails(pool: &PgPool, user_ids: &[i64]) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT ON (user_id) user_id, path FROM public.communication_channels
         WHERE user_id = ANY($1) AND path_type = 'email' AND workflow_state <> 'retired'
         ORDER BY user_id, position, id",
    )
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct Profile {
    pub user_id: i64,
    pub bio: Option<String>,
    pub title: Option<String>,
    pub pronunciation: Option<String>,
}

pub async fn profiles(pool: &PgPool, user_ids: &[i64]) -> Result<Vec<Profile>, sqlx::Error> {
    sqlx::query_as(
        "SELECT user_id, bio, title, pronunciation FROM public.user_profiles WHERE user_id = ANY($1)",
    )
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct Enrollment {
    pub id: i64,
    pub root_account_id: i64,
    pub user_id: i64,
    pub course_id: i64,
    pub course_section_id: i64,
    pub associated_user_id: Option<i64>,
    pub temporary_enrollment_source_user_id: Option<i64>,
    pub temporary_enrollment_pairing_id: Option<i64>,
    pub limit_privileges_to_course_section: bool,
    pub workflow_state: String,
    pub updated_at: NaiveDateTime,
    pub created_at: NaiveDateTime,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub role_id: i64,
    pub last_activity_at: Option<NaiveDateTime>,
    pub last_attended_at: Option<NaiveDateTime>,
    pub total_activity_time: Option<i32>,
    pub sis_batch_id: Option<i64>,
    pub sis_pseudonym_id: Option<i64>,
}

const ENROLLMENT_COLUMNS: &str = "e.id, e.root_account_id, e.user_id, e.course_id, e.course_section_id,
    e.associated_user_id, e.temporary_enrollment_source_user_id, e.temporary_enrollment_pairing_id,
    e.limit_privileges_to_course_section, e.workflow_state, e.updated_at, e.created_at, e.start_at,
    e.end_at, e.type, e.role_id, e.last_activity_at, e.last_attended_at, e.total_activity_time,
    e.sis_batch_id, e.sis_pseudonym_id";

pub async fn enrollments(pool: &PgPool, ids: &[i64]) -> Result<Vec<Enrollment>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {ENROLLMENT_COLUMNS} FROM public.enrollments e WHERE e.id = ANY($1)"))
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// Which of a course's enrollments `CoursesController#users` passes to
/// `user_json` (`enrollment_scope`).
pub enum EnrollmentFilter<'a> {
    /// `where(workflow_state: params[:enrollment_state])`
    States(&'a [String]),
    /// `all_active_or_pending`: inactive included.
    AllActiveOrPending,
    /// `active_or_pending`
    ActiveOrPending,
}

/// `@context.enrollments.where(user_id:).joins(:course_section)
/// .order("course_sections.name")`, filtered, optionally to `types`.
pub async fn course_enrollments_for_users(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
    filter: EnrollmentFilter<'_>,
    types: Option<&[String]>,
) -> Result<Vec<Enrollment>, sqlx::Error> {
    let (states, fixed) = match filter {
        EnrollmentFilter::States(s) => (Some(s), "TRUE"),
        EnrollmentFilter::AllActiveOrPending => (None, "e.workflow_state NOT IN ('rejected', 'completed', 'deleted')"),
        EnrollmentFilter::ActiveOrPending => {
            (None, "e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')")
        }
    };
    sqlx::query_as(&format!(
        "SELECT {ENROLLMENT_COLUMNS} FROM public.enrollments e
         INNER JOIN public.course_sections s ON s.id = e.course_section_id
         WHERE e.course_id = $1 AND e.workflow_state <> 'deleted' AND e.user_id = ANY($2)
           AND ($3::text[] IS NULL OR e.workflow_state = ANY($3)) AND {fixed}
           AND ($4::text[] IS NULL OR e.type = ANY($4))
         ORDER BY s.name"
    ))
    .bind(course_id)
    .bind(user_ids)
    .bind(states)
    .bind(types)
    .fetch_all(pool)
    .await
}

/// `user.not_ended_enrollments.all_student.where(course_id:)` for each
/// user: an observer's observed student's enrollments.
pub async fn not_ended_student_enrollments(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<Enrollment>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {ENROLLMENT_COLUMNS} FROM public.enrollments e
         JOIN public.courses c ON c.id = e.course_id AND c.workflow_state <> 'deleted'
         WHERE e.course_id = $1 AND e.user_id = ANY($2)
           AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
           AND ((e.type = 'StudentEnrollment' AND e.workflow_state IN ('invited', 'active', 'completed'))
             OR (e.type = 'StudentViewEnrollment' AND e.workflow_state = 'active'))
         ORDER BY e.id"
    ))
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// `SisPseudonym.preload_enrollment_data`: per user, the course's first
/// enrollment (by id) that names a SIS pseudonym.
pub async fn enrollment_sis_pseudonyms(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT ON (user_id) user_id, sis_pseudonym_id FROM public.enrollments
         WHERE course_id = $1 AND workflow_state <> 'deleted' AND user_id = ANY($2)
           AND sis_pseudonym_id IS NOT NULL
         ORDER BY user_id, id",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct Section {
    pub id: i64,
    pub name: String,
    pub course_id: i64,
    pub nonxlist_course_id: Option<i64>,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub restrict_enrollments_to_section_dates: Option<bool>,
    pub created_at: NaiveDateTime,
    pub sis_source_id: Option<String>,
    pub integration_id: Option<String>,
    pub sis_batch_id: Option<i64>,
    pub workflow_state: String,
}

const SECTION_COLUMNS: &str = "id, name, course_id, nonxlist_course_id, start_at, end_at,
    restrict_enrollments_to_section_dates, created_at, sis_source_id, integration_id, sis_batch_id,
    workflow_state";

pub async fn sections(pool: &PgPool, ids: &[i64]) -> Result<Vec<Section>, sqlx::Error> {
    sqlx::query_as(&format!("SELECT {SECTION_COLUMNS} FROM public.course_sections WHERE id = ANY($1)"))
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// `course.active_course_sections.order(best_unicode_collation_key("name"), :id)`.
/// English picks the root ICU collation (`Canvas::ICU.choose_pg12_collation`).
pub async fn active_sections(pool: &PgPool, course_id: i64) -> Result<Vec<Section>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {SECTION_COLUMNS} FROM public.course_sections
         WHERE course_id = $1 AND workflow_state = 'active'
         ORDER BY (name COLLATE public.\"und-u-kn-true\"), id"
    ))
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Per section: `section.students.not_fake_student.count` (`total_students`)
/// and `enrollments.not_fake.active_or_pending_by_date_ignoring_access.count`
/// (`user_count`).
pub async fn section_counts(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id,
           (SELECT COUNT(*) FROM public.enrollments e JOIN public.users u ON u.id = e.user_id
             WHERE e.course_section_id = s.id AND e.type = 'StudentEnrollment'
               AND e.workflow_state NOT IN ('deleted', 'completed', 'rejected', 'inactive')),
           (SELECT COUNT(*) FROM public.enrollments e JOIN public.enrollment_states st ON st.enrollment_id = e.id
             WHERE e.course_section_id = s.id AND e.workflow_state <> 'deleted'
               AND e.type <> 'StudentViewEnrollment'
               AND st.state IN ('active', 'invited', 'pending_invited', 'pending_active'))
         FROM public.course_sections s WHERE s.id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct Course {
    pub id: i64,
    pub account_id: i64,
    pub root_account_id: i64,
    pub sis_source_id: Option<String>,
    pub integration_id: Option<String>,
    pub workflow_state: String,
    pub grading_standard_id: Option<i64>,
    pub settings: Option<String>,
    pub locale: Option<String>,
}

pub async fn courses(pool: &PgPool, ids: &[i64]) -> Result<Vec<Course>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, account_id, root_account_id, sis_source_id, integration_id, workflow_state,
                grading_standard_id, settings, locale
         FROM public.courses WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct Account {
    pub id: i64,
    pub parent_account_id: Option<i64>,
    pub sis_source_id: Option<String>,
    pub allowed_services: Option<String>,
    pub grading_standard_id: Option<i64>,
    pub settings: Option<String>,
    pub default_locale: Option<String>,
    pub uuid: Option<String>,
}

/// The accounts and every ancestor.
pub async fn accounts_with_chain(pool: &PgPool, ids: &[i64]) -> Result<Vec<Account>, sqlx::Error> {
    sqlx::query_as(
        "WITH RECURSIVE chain AS (
           SELECT * FROM public.accounts WHERE id = ANY($1)
           UNION SELECT a.* FROM public.accounts a JOIN chain c ON a.id = c.parent_account_id)
         SELECT id, parent_account_id, sis_source_id, allowed_services, grading_standard_id, settings, default_locale, uuid
         FROM chain",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn role_names(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as("SELECT id, name FROM public.roles WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

#[derive(Clone, Debug, FromRow)]
pub struct Score {
    pub enrollment_id: i64,
    pub current_score: Option<f64>,
    pub final_score: Option<f64>,
    pub unposted_current_score: Option<f64>,
    pub unposted_final_score: Option<f64>,
    pub override_score: Option<f64>,
    pub current_points: Option<f64>,
    pub unposted_current_points: Option<f64>,
}

/// The course scores (`Score.params_for_course`) of the enrollments.
pub async fn course_scores(pool: &PgPool, enrollment_ids: &[i64]) -> Result<Vec<Score>, sqlx::Error> {
    sqlx::query_as(
        "SELECT enrollment_id, current_score::float8, final_score::float8, unposted_current_score::float8,
                unposted_final_score::float8, override_score::float8, current_points::float8,
                unposted_current_points::float8
         FROM public.scores
         WHERE enrollment_id = ANY($1) AND course_score AND workflow_state <> 'deleted'",
    )
    .bind(enrollment_ids)
    .fetch_all(pool)
    .await
}

/// `GroupMembership.active_for_context_and_users(course, users)`:
/// `(user_id, group_id)` in membership id order. Like Rails, it matches
/// `groups.context_id` without the context type.
pub async fn course_group_memberships(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT gm.user_id, gm.group_id FROM public.group_memberships gm
         JOIN public.groups g ON g.id = gm.group_id
         WHERE g.context_id = $1 AND g.workflow_state = 'available'
           AND gm.workflow_state <> 'deleted' AND gm.user_id = ANY($2)
         ORDER BY gm.id",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// `CoursesController#users`' `user_ids_with_diff_tags`: users with an
/// accepted membership in a live non-collaborative group of the course.
pub async fn users_with_differentiation_tags(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT gm.user_id FROM public.group_memberships gm
         JOIN public.groups g ON g.id = gm.group_id
         WHERE g.context_type = 'Course' AND g.context_id = $1 AND g.non_collaborative
           AND gm.workflow_state = 'accepted' AND g.workflow_state <> 'deleted' AND gm.user_id = ANY($2)",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// Which course users `Course#users_visible_to` keeps, by the viewer's
/// enrollment visibility level.
#[derive(Clone, Debug)]
pub enum Visibility {
    Full,
    Sections(Vec<i64>),
    SectionsLimited(Vec<i64>),
    Limited,
    /// Only these users (the viewer and whom they observe).
    Restricted(Vec<i64>),
}

/// Which enrollments make a user part of the roster.
#[derive(Clone, Copy, Debug)]
pub enum Roster {
    /// `users`: every live enrollment (`include_priors`).
    All,
    /// `all_current_users`: inactive included.
    AllCurrent,
    /// `current_users`
    Current,
}

pub struct RosterQuery<'a> {
    pub course_id: i64,
    pub roster: Roster,
    pub visibility: &'a Visibility,
    /// `enrollment_state` param.
    pub states: Option<&'a [String]>,
    /// Validated `enrollment_type` param.
    pub types: Option<&'a [String]>,
    pub user_ids: Option<&'a [i64]>,
    pub limit: i64,
    pub offset: i64,
}

/// `UserSearch.scope_for(course, searcher, params)` with the default sort,
/// paginated: user ids in `order_by_sortable_name` order.
pub async fn roster_page(pool: &PgPool, q: &RosterQuery<'_>) -> Result<Vec<i64>, sqlx::Error> {
    let roster = match q.roster {
        Roster::All => "TRUE",
        Roster::AllCurrent => "e.workflow_state NOT IN ('rejected', 'completed', 'deleted')",
        Roster::Current => "e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')",
    };
    const LIMITED: &str = "e.type IN ('StudentEnrollment', 'TeacherEnrollment', 'TaEnrollment', 'StudentViewEnrollment')";
    let (vis, ids): (String, Vec<i64>) = match q.visibility {
        Visibility::Full => ("TRUE".into(), vec![]),
        Visibility::Sections(s) => ("e.course_section_id = ANY($5)".into(), s.clone()),
        Visibility::SectionsLimited(s) => (format!("e.course_section_id = ANY($5) AND {LIMITED}"), s.clone()),
        Visibility::Limited => (LIMITED.into(), vec![]),
        Visibility::Restricted(u) => ("e.user_id = ANY($5)".into(), u.clone()),
    };
    sqlx::query_scalar(&format!(
        "SELECT u.id FROM public.users u
         WHERE u.id IN (
           SELECT e.user_id FROM public.enrollments e
           WHERE e.course_id = $1 AND e.workflow_state <> 'deleted' AND {roster}
             AND ($2::text[] IS NULL OR e.workflow_state = ANY($2))
             AND ($3::text[] IS NULL OR e.type = ANY($3))
             AND ($5::int8[] IS NOT NULL) AND {vis})
           AND ($4::int8[] IS NULL OR u.id = ANY($4))
         ORDER BY (u.sortable_name COLLATE public.\"und-u-kn-true\"), u.id
         LIMIT $6 OFFSET $7"
    ))
    .bind(q.course_id)
    .bind(q.states)
    .bind(q.types)
    .bind(q.user_ids)
    .bind(&ids)
    .bind(q.limit)
    .bind(q.offset)
    .fetch_all(pool)
    .await
}

/// The viewer's enrollments in the course that `section_visibilities_for`
/// reads: `(section, limit_privileges, type, associated_user, temporary,
/// date state)`, workflow not deleted, rejected or inactive.
pub async fn visibilities(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<(i64, bool, String, Option<i64>, bool, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.course_section_id, e.limit_privileges_to_course_section, e.type, e.associated_user_id,
                e.temporary_enrollment_source_user_id IS NOT NULL, st.state
         FROM public.enrollments e LEFT JOIN public.enrollment_states st ON st.enrollment_id = e.id
         WHERE e.course_id = $1 AND e.user_id = $2 AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive')",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `@context.enrollments.where.not(workflow_state: %w[invited creation_pending
/// rejected]).where(user_id:).distinct.pluck(:user_id)`
pub async fn confirmed_user_ids(pool: &PgPool, course_id: i64, user_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM public.enrollments
         WHERE course_id = $1 AND workflow_state <> 'deleted' AND user_id = ANY($2)
           AND workflow_state NOT IN ('invited', 'creation_pending', 'rejected')",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// Whether any live tool could add a roster custom link
/// (`CustomSidebarLinksHelper::TOOL_IDS`).
pub async fn any_admin_analytics_tool(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.context_external_tools
                        WHERE tool_id = 'admin-analytics' AND workflow_state <> 'deleted')",
    )
    .fetch_one(pool)
    .await
}

/// The active grading period scores of the enrollments in the periods,
/// as `(grading_period_id, score)`.
pub async fn grading_period_scores(
    pool: &PgPool,
    enrollment_ids: &[i64],
    period_ids: &[i64],
) -> Result<Vec<(i64, Score)>, sqlx::Error> {
    let rows: Vec<(i64, i64, Option<f64>, Option<f64>, Option<f64>, Option<f64>, Option<f64>, Option<f64>, Option<f64>)> =
        sqlx::query_as(
            "SELECT grading_period_id, enrollment_id, current_score::float8, final_score::float8,
                    unposted_current_score::float8, unposted_final_score::float8, override_score::float8,
                    current_points::float8, unposted_current_points::float8
             FROM public.scores
             WHERE enrollment_id = ANY($1) AND grading_period_id = ANY($2) AND workflow_state <> 'deleted'",
        )
        .bind(enrollment_ids)
        .bind(period_ids)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            (
                r.0,
                Score {
                    enrollment_id: r.1,
                    current_score: r.2,
                    final_score: r.3,
                    unposted_current_score: r.4,
                    unposted_final_score: r.5,
                    override_score: r.6,
                    current_points: r.7,
                    unposted_current_points: r.8,
                },
            )
        })
        .collect())
}
