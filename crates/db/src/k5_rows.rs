//! Database queries for K-5 (Canvas for Elementary) pages and subject courses.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

/// `Course#active_groups.exists?`: active collaborative groups on a course.
pub async fn course_has_active_groups(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.groups
            WHERE context_type = 'Course'
              AND context_id = $1
              AND workflow_state != 'deleted'
              AND NOT non_collaborative
        )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `Course#wiki_pages.not_deleted.exists?`.
pub async fn course_has_wiki_pages(pool: &PgPool, wiki_id: Option<i64>) -> Result<bool, sqlx::Error> {
    let Some(wid) = wiki_id else {
        return Ok(false);
    };
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.wiki_pages
            WHERE wiki_id = $1
              AND workflow_state != 'deleted'
        )",
    )
    .bind(wid)
    .fetch_one(pool)
    .await
}

/// `courses.self_enrollment_code`.
pub async fn course_self_enrollment_code(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT self_enrollment_code FROM public.courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// Enrollment details for `@context_enrollment` in `CoursesController#show`.
#[derive(Clone, Debug, FromRow)]
pub struct CourseEnrollmentDetail {
    pub id: i64,
    pub r#type: String,
    pub workflow_state: String,
    pub uuid: String,
    pub self_enrolled: Option<bool>,
    pub associated_user_id: Option<i64>,
}

/// `@context.enrollments.where(user_id: user_id)[.where(associated_user_id: obs_id)].first`.
pub async fn first_course_enrollment_detail(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
    associated_user_id: Option<i64>,
) -> Result<Option<CourseEnrollmentDetail>, sqlx::Error> {
    if let Some(obs_id) = associated_user_id {
        sqlx::query_as(
            "SELECT id, type, workflow_state, COALESCE(uuid, '') AS uuid,
                    self_enrolled, associated_user_id
             FROM public.enrollments
             WHERE course_id = $1 AND user_id = $2 AND associated_user_id = $3
             ORDER BY id ASC
             LIMIT 1",
        )
        .bind(course_id)
        .bind(user_id)
        .bind(obs_id)
        .fetch_optional(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT id, type, workflow_state, COALESCE(uuid, '') AS uuid,
                    self_enrolled, associated_user_id
             FROM public.enrollments
             WHERE course_id = $1 AND user_id = $2
             ORDER BY id ASC
             LIMIT 1",
        )
        .bind(course_id)
        .bind(user_id)
        .fetch_optional(pool)
        .await
    }
}

/// `Course#user_is_student?(user, include_fake_student: true)`:
/// active_by_date `StudentEnrollment` or `StudentViewEnrollment` in an available course.
pub async fn user_is_student_or_fake_student(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1
            FROM public.enrollments e
            JOIN public.enrollment_states es ON es.enrollment_id = e.id
            WHERE e.course_id = $1
              AND e.user_id = $2
              AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
              AND es.state = 'active'
        )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `User#has_student_enrollment?`.
pub async fn user_has_student_enrollment(
    pool: &PgPool,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.enrollments
            WHERE user_id = $1
              AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
              AND workflow_state NOT IN ('rejected', 'inactive', 'deleted')
        )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `GradingStandard` row for `Course#grading_standard_or_default`.
#[derive(Clone, Debug, FromRow)]
pub struct GradingStandardDetail {
    pub id: i64,
    pub data: Option<String>,
    pub version: Option<i32>,
    pub points_based: bool,
    pub scaling_factor: f64,
}

pub async fn grading_standard_by_id(
    pool: &PgPool,
    id: i64,
) -> Result<Option<GradingStandardDetail>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, data, version, points_based, scaling_factor::double precision AS scaling_factor
         FROM public.grading_standards
         WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `OutcomeProficiencyRating` row for `OutcomeProficiency#as_json`.
#[derive(Clone, Debug, FromRow)]
pub struct OutcomeProficiencyRatingRow {
    pub description: String,
    pub points: f64,
    pub mastery: bool,
    pub color: String,
}

/// Active `OutcomeProficiency` id for `(context_type, context_id)`.
pub async fn active_outcome_proficiency_id(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.outcome_proficiencies
         WHERE context_type = $1 AND context_id = $2 AND workflow_state = 'active'
         LIMIT 1",
    )
    .bind(context_type)
    .bind(context_id)
    .fetch_optional(pool)
    .await
}

/// Active ratings for an `OutcomeProficiency`, ordered `points DESC, id ASC`.
pub async fn outcome_proficiency_ratings(
    pool: &PgPool,
    proficiency_id: i64,
) -> Result<Vec<OutcomeProficiencyRatingRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT description, points, mastery, color
         FROM public.outcome_proficiency_ratings
         WHERE outcome_proficiency_id = $1 AND workflow_state = 'active'
         ORDER BY points DESC, id ASC",
    )
    .bind(proficiency_id)
    .fetch_all(pool)
    .await
}

/// Candidate announcement row for `CoursesController#show` (`k5_dashboard` latest announcement).
#[derive(Clone, Debug, FromRow)]
pub struct K5AnnouncementCandidate {
    pub id: i64,
    pub is_section_specific: bool,
    pub effective_date: NaiveDateTime,
}

/// `Announcement.where(context_type: "Course", context_id:, workflow_state: "active").ordered_between(start_date, end_date)`
/// with optional student/observer visibility filtering.
/// `.limit(1)` as Rails asks for it: a tie on the timestamp has no
/// tiebreaker, so the same `LIMIT 1` lets Postgres pick the same row.
pub async fn k5_latest_announcement_candidates(
    pool: &PgPool,
    course_id: i64,
    start_date: NaiveDateTime,
    end_date: NaiveDateTime,
    skip_visibility_filter: bool,
    visible_ungraded_topic_ids: &[i64],
    user_and_observed_ids: &[i64],
) -> Result<Vec<K5AnnouncementCandidate>, sqlx::Error> {
    if skip_visibility_filter {
        sqlx::query_as(
            "SELECT id, COALESCE(is_section_specific, false) AS is_section_specific,
                    COALESCE(unlock_at, delayed_post_at, posted_at, created_at) AS effective_date
             FROM public.discussion_topics
             WHERE type = 'Announcement'
               AND context_type = 'Course'
               AND context_id = $1
               AND workflow_state = 'active'
               AND COALESCE(unlock_at, delayed_post_at, posted_at, created_at) BETWEEN $2 AND $3
             ORDER BY COALESCE(unlock_at, delayed_post_at, posted_at, created_at) DESC
             LIMIT 1",
        )
        .bind(course_id)
        .bind(start_date)
        .bind(end_date)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT dt.id, COALESCE(dt.is_section_specific, false) AS is_section_specific,
                    COALESCE(dt.unlock_at, dt.delayed_post_at, dt.posted_at, dt.created_at) AS effective_date
             FROM public.discussion_topics dt
             WHERE dt.type = 'Announcement'
               AND dt.context_type = 'Course'
               AND dt.context_id = $1
               AND dt.workflow_state = 'active'
               AND COALESCE(dt.unlock_at, dt.delayed_post_at, dt.posted_at, dt.created_at) BETWEEN $2 AND $3
               AND (
                 (COALESCE(dt.is_section_specific, false) = false AND dt.id = ANY($4))
                 OR (
                   COALESCE(dt.is_section_specific, false) = true
                   AND EXISTS (
                     SELECT 1
                     FROM public.discussion_topic_section_visibilities dtsv
                     JOIN public.enrollments e ON e.course_section_id = dtsv.course_section_id
                     WHERE dtsv.discussion_topic_id = dt.id
                       AND dtsv.workflow_state = 'active'
                       AND e.user_id = ANY($5)
                       AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive')
                   )
                 )
               )
             ORDER BY COALESCE(dt.unlock_at, dt.delayed_post_at, dt.posted_at, dt.created_at) DESC
             LIMIT 1",
        )
        .bind(course_id)
        .bind(start_date)
        .bind(end_date)
        .bind(visible_ungraded_topic_ids)
        .bind(user_and_observed_ids)
        .fetch_all(pool)
        .await
    }
}

/// `User.observing_full_course(course).where(id: user_id).exists?`.
pub async fn user_observing_full_course(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.enrollments
            WHERE course_id = $1
              AND user_id = $2
              AND type = 'ObserverEnrollment'
              AND associated_user_id IS NULL
              AND workflow_state = 'active'
        )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `ObserverEnrollmentsHelper#observed_users(user, session, course_id)`:
/// returns `(has_own_enrollments, vec_of_(associated_user_id, sortable_name))`
/// scoped to `course_id`.
pub async fn observed_users_for_course(
    pool: &PgPool,
    user_id: i64,
    course_id: i64,
) -> Result<(bool, Vec<(i64, Option<String>)>), sqlx::Error> {
    let has_own: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.enrollments e
            JOIN public.enrollment_states es ON es.enrollment_id = e.id
            WHERE e.user_id = $1
              AND e.course_id = $2
              AND es.restricted_access = false
              AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active')
              AND (e.type != 'ObserverEnrollment' OR e.associated_user_id IS NULL)
        )",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_one(pool)
    .await?;

    let observed: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT u.id, u.sortable_name
         FROM public.users u
         WHERE u.id IN (
            SELECT DISTINCT e.associated_user_id
            FROM public.enrollments e
            JOIN public.enrollment_states es ON es.enrollment_id = e.id
            WHERE e.user_id = $1
              AND e.course_id = $2
              AND e.type = 'ObserverEnrollment'
              AND e.associated_user_id IS NOT NULL
              AND es.restricted_access = false
              AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active')
            LIMIT 1000
         )
         ORDER BY u.id ASC",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_all(pool)
    .await?;

    Ok((has_own, observed))
}

/// Whether a wiki page is restricted by a MasterCourses blueprint child tag for `:content`.
/// `WikiPage#editing_restricted?(:content)`: whether the wiki page is a
/// blueprint child whose effective restrictions lock `:content`.
pub async fn wiki_page_content_restricted(
    pool: &PgPool,
    wiki_page_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1
            FROM public.master_courses_child_content_tags cct
            JOIN public.master_courses_child_subscriptions cs
              ON cs.id = cct.child_subscription_id
            JOIN public.master_courses_master_templates mt
              ON mt.id = cs.master_template_id
            LEFT JOIN public.master_courses_master_content_tags mct
              ON mct.master_template_id = cs.master_template_id
             AND mct.migration_id = cct.migration_id
             AND mct.content_type = cct.content_type
            WHERE cct.content_type = 'WikiPage'
              AND cct.content_id = $1
              AND COALESCE(mct.restrictions, mt.default_restrictions) LIKE '%content: true%'
        )",
    )
    .bind(wiki_page_id)
    .fetch_one(pool)
    .await
}

/// Course IDs where `observer_id` observes `observed_user_id` (`User#cached_course_ids_for_observed_user`).
pub async fn observer_course_ids_for_user(
    pool: &PgPool,
    observer_id: i64,
    observed_user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.course_id
         FROM public.enrollments e
         JOIN public.enrollment_states es ON es.enrollment_id = e.id
         WHERE e.user_id = $1
           AND e.type = 'ObserverEnrollment'
           AND e.associated_user_id = $2
           AND es.restricted_access = false
           AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active')
         ORDER BY e.course_id ASC",
    )
    .bind(observer_id)
    .bind(observed_user_id)
    .fetch_all(pool)
    .await
}

/// Active homeroom courses directly under `account_id` (`@context.account.courses.active.homeroom`).
pub async fn account_active_homeroom_courses(
    pool: &PgPool,
    account_id: i64,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(name, '') AS name
         FROM public.courses
         WHERE account_id = $1
           AND workflow_state <> 'deleted'
           AND homeroom_course = true
         ORDER BY id ASC",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
}

/// Active homeroom courses where `user_id` has a `TeacherEnrollment`
/// (`@current_user.courses_for_enrollments(@current_user.teacher_enrollments).homeroom`).
pub async fn teacher_homeroom_courses(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT c.id, COALESCE(c.name, '') AS name
         FROM public.courses c
         JOIN public.enrollments e ON e.course_id = c.id
         WHERE e.user_id = $1
           AND e.type = 'TeacherEnrollment'
           AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive')
           AND c.workflow_state <> 'deleted'
           AND c.homeroom_course = true
         ORDER BY c.id ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Subjects syncing from `homeroom_course_id` (`Course.where(homeroom_course_id:).syncing_subjects.limit(100)`).
pub async fn homeroom_synced_subjects(
    pool: &PgPool,
    homeroom_course_id: i64,
) -> Result<Vec<(i64, String, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(name, '') AS name, account_id
         FROM public.courses
         WHERE homeroom_course_id = $1
           AND sync_enrollments_from_homeroom = true
           AND homeroom_course = false
           AND workflow_state NOT IN ('deleted', 'completed')
         ORDER BY id ASC
         LIMIT 100",
    )
    .bind(homeroom_course_id)
    .fetch_all(pool)
    .await
}

/// Latest `sync_homeroom_enrollments` progress row for a course.
pub async fn latest_sync_homeroom_progress(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<(i64, String, NaiveDateTime)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, workflow_state, updated_at
         FROM public.progresses
         WHERE context_type = 'Course'
           AND context_id = $1
           AND tag = 'sync_homeroom_enrollments'
         ORDER BY id DESC
         LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}
