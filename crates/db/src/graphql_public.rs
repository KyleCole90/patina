//! What `Types::CourseType` reads below a `course` root for a viewer
//! outside the course (w32 graphql-public).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

/// The course columns its plain fields read.
#[derive(Clone, Debug, FromRow)]
pub struct CourseFields {
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub syllabus_body: Option<String>,
    pub group_weighting_scheme: Option<String>,
    pub horizon_course: Option<bool>,
    pub career_learning_library_only: Option<bool>,
    pub sis_source_id: Option<String>,
    pub grading_standard_id: Option<i64>,
    pub enrollment_term_id: Option<i64>,
}

pub async fn course_fields(pool: &PgPool, course_id: i64) -> Result<Option<CourseFields>, sqlx::Error> {
    sqlx::query_as(
        "SELECT created_at, updated_at, syllabus_body, group_weighting_scheme, horizon_course,
                career_learning_library_only, sis_source_id, grading_standard_id, enrollment_term_id
         FROM courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// `active_course_sections.order(best_unicode_collation_key("name"))`.
pub async fn active_sections(pool: &PgPool, course_id: i64) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT id, name FROM course_sections
           WHERE course_id = $1 AND workflow_state <> 'deleted'
           ORDER BY name COLLATE public."und-u-kn-true", id"#,
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `active_folders`: nondeleted course folders by `folders.name`.
pub async fn active_folder_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM folders
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state <> 'deleted'
         ORDER BY name, id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn grading_standard_title(pool: &PgPool, id: i64) -> Result<Option<Option<String>>, sqlx::Error> {
    sqlx::query_scalar("SELECT title FROM grading_standards WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `CourseModuleProgressionDataLoader`: the workflow states of the user's
/// current or evaluated progressions on the course's modules.
pub async fn module_progression_states(pool: &PgPool, user_id: i64, course_id: i64) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT p.workflow_state FROM context_module_progressions p
         JOIN context_modules m ON m.id = p.context_module_id
         WHERE p.user_id = $1 AND m.context_type = 'Course' AND m.context_id = $2
           AND (p.current = true OR p.evaluated_at IS NOT NULL)",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Whether the user has any stream item instance in the course, the rows
/// `ActivityStreamSummaryLoader` counts from.
pub async fn has_course_stream_items(pool: &PgPool, user_id: i64, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM stream_item_instances
                        WHERE user_id = $1 AND context_type = 'Course' AND context_id = $2)",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_one(pool)
    .await
}

// w32 graphql-course-fields: what the fields read for viewers who hold
// the right each checks. Queries without `ORDER BY` mirror a Rails scope
// without one, so Postgres returns both servers the same row order.

/// `default_post_policy` (`id`, `post_manually`).
pub async fn default_post_policy(pool: &PgPool, course_id: i64) -> Result<Option<(i64, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(post_manually, false) FROM post_policies
         WHERE course_id = $1 AND assignment_id IS NULL LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// `assignment_post_policies` (`id`, `post_manually`).
pub async fn assignment_post_policies(pool: &PgPool, course_id: i64) -> Result<Vec<(i64, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(post_manually, false) FROM post_policies
         WHERE course_id = $1 AND assignment_id IS NOT NULL",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct EnrollmentRow {
    pub id: i64,
    pub user_id: i64,
    pub course_section_id: i64,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub workflow_state: String,
    pub limit_privileges_to_course_section: bool,
    pub associated_user_id: Option<i64>,
}

/// `all_enrollments`, deleted ones too.
pub async fn all_enrollments(pool: &PgPool, course_id: i64) -> Result<Vec<EnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, course_section_id, type, workflow_state,
                COALESCE(limit_privileges_to_course_section, false) AS limit_privileges_to_course_section,
                associated_user_id
         FROM enrollments WHERE course_id = $1",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `participating_instructors.distinct`: users with an active teacher or
/// TA enrollment (`id`, `name`).
pub async fn participating_instructors(pool: &PgPool, course_id: i64) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT users.id, users.name FROM users
         INNER JOIN enrollments ON users.id = enrollments.user_id
         WHERE enrollments.course_id = $1 AND enrollments.type IN ('TaEnrollment', 'TeacherEnrollment')
           AND enrollments.workflow_state = 'active'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Active groups, optionally including differentiation tags, by group set then group,
/// each by `best_unicode_collation_key(name), id` (`id`, `name`).
pub async fn active_groups(pool: &PgPool, course_id: i64, include_tags: bool) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT g.id, g.name FROM groups g
           LEFT OUTER JOIN group_categories gc ON gc.id = g.group_category_id
           WHERE g.context_type = 'Course' AND g.context_id = $1
             AND g.workflow_state <> 'deleted' AND ($2 OR g.non_collaborative = false)
           ORDER BY gc.name COLLATE public."und-u-kn-true", gc.id, g.name COLLATE public."und-u-kn-true", g.id"#,
    )
    .bind(course_id)
    .bind(include_tags)
    .fetch_all(pool)
    .await
}

/// `GroupCategory.where(context: course, role: nil).active`, collaborative
/// or not (`id`, `name`).
pub async fn group_sets(pool: &PgPool, course_id: i64, non_collaborative: Option<bool>) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name FROM group_categories
         WHERE context_type = 'Course' AND context_id = $1 AND role IS NULL AND deleted_at IS NULL
           AND ($2::bool IS NULL OR non_collaborative = $2)",
    )
    .bind(course_id)
    .bind(non_collaborative)
    .fetch_all(pool)
    .await
}

#[derive(Default)]
pub struct SubmissionFilter {
    pub peer_reviews: bool,
    pub submitted_since: Option<chrono::NaiveDateTime>,
    pub graded_since: Option<chrono::NaiveDateTime>,
    pub updated_since: Option<chrono::NaiveDateTime>,
    pub due_start: Option<chrono::NaiveDateTime>,
    pub due_end: Option<chrono::NaiveDateTime>,
    pub order: Vec<(SubmissionOrder, bool)>,
}

pub enum SubmissionOrder {
    Id,
    GradedAt,
}

/// `CourseType#submissions_connection`: active submissions of `users` to
/// the course's published assignments in `states`. Rails plucks the
/// assignment ids first and inlines them, so this does too.
pub async fn course_submissions(
    pool: &PgPool,
    course_id: i64,
    users: &[i64],
    states: &[&str],
    filter: &SubmissionFilter,
) -> Result<Vec<i64>, sqlx::Error> {
    let kind = if filter.peer_reviews {
        "type IN ('Assignment', 'PeerReviewSubAssignment')"
    } else {
        "type = 'Assignment'"
    };
    let assignments: Vec<i64> = sqlx::query_scalar(&format!(
        "SELECT id FROM assignments WHERE {kind} AND context_type = 'Course'
           AND context_id = $1 AND workflow_state = 'published'"
    ))
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    if users.is_empty() || assignments.is_empty() {
        return Ok(Vec::new());
    }
    // the statement Rails sends, literals inlined (states are enum values)
    let list = |ids: &[i64]| ids.iter().map(i64::to_string).collect::<Vec<_>>().join(", ");
    let users = match users {
        [one] => format!("= {one}"),
        many => format!("IN ({})", list(many)),
    };
    let states: Vec<String> = states
        .iter()
        .filter(|s| s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
        .map(|s| format!("'{s}'"))
        .collect();
    let states = match states.as_slice() {
        [] => "IS NULL".to_owned(),
        [one] => format!("= {one}"),
        many => format!("IN ({})", many.join(", ")),
    };
    let sql = format!(
        r#"SELECT "submissions".* FROM "public"."submissions" INNER JOIN "public"."assignments" ON "assignments"."id" = "submissions"."assignment_id" WHERE (submissions.workflow_state <> 'deleted') AND "submissions"."user_id" {users} AND "submissions"."assignment_id" IN ({}) AND "submissions"."workflow_state" {states}"#,
        list(&assignments)
    );
    use sqlx::Row;
    let mut query = sqlx::QueryBuilder::new(sql);
    for (predicate, date) in [
        ("submitted_at >", filter.submitted_since),
        ("graded_at >", filter.graded_since),
        ("updated_at >", filter.updated_since),
        ("cached_due_date >=", filter.due_start),
        ("cached_due_date <=", filter.due_end),
    ] {
        if let Some(date) = date {
            query.push(" AND submissions.").push(predicate).push(" ").push_bind(date);
        }
    }
    for (i, (order, descending)) in filter.order.iter().enumerate() {
        query.push(if i == 0 { " ORDER BY " } else { ", " });
        query.push(match order {
            SubmissionOrder::Id => "submissions.id",
            SubmissionOrder::GradedAt => "submissions.graded_at",
        });
        if *descending {
            query.push(" DESC NULLS LAST");
        }
    }
    Ok(query.build().fetch_all(pool).await?.iter().map(|r| r.get::<i64, _>("id")).collect())
}

/// `course.attachments.not_deleted.reorder(id: :asc)` (`id`, `display_name`).
pub async fn course_attachments(pool: &PgPool, course_id: i64, search: Option<&str>) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, display_name FROM attachments
         WHERE context_type = 'Course' AND context_id = $1 AND file_state <> 'deleted'
           AND ($2::text IS NULL OR strpos(lower(display_name),lower($2)) > 0)
         ORDER BY id",
    )
    .bind(course_id)
    .bind(search)
    .fetch_all(pool)
    .await
}

/// Whether the user favorited the course.
pub async fn course_favorited(pool: &PgPool, user_id: i64, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM favorites
                        WHERE user_id = $1 AND context_type = 'Course' AND context_id = $2)",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_one(pool)
    .await
}
