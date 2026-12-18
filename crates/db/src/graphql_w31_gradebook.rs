//! Postgres queries for the wave 31 gradebook and dashboard GraphQL
//! resolvers (`web-graphql` `routes/graphql/ops_w31_gradebook`).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

/// An enrollment of `User#enrollments_connection(currentOnly: true)` and
/// the course columns its nodes read.
#[derive(Clone, Debug, FromRow)]
pub struct CurrentEnrollment {
    pub id: i64,
    pub user_id: i64,
    pub updated_at: NaiveDateTime,
    pub course_id: i64,
    pub course_name: Option<String>,
    pub course_code: Option<String>,
    pub course_account_id: i64,
    pub course_state: String,
    pub course_settings: Option<String>,
}

/// `user.enrollments.joins(:course)` with `currentOnly: true`, by id;
/// `root_account_id` and `course_ids` narrow it for another viewer.
pub async fn current_enrollments(
    pool: &PgPool,
    user_id: i64,
    root_account_id: Option<i64>,
    course_ids: Option<&[i64]>,
) -> Result<Vec<CurrentEnrollment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.user_id, e.updated_at, e.course_id, c.name AS course_name, c.course_code,
                c.account_id AS course_account_id, c.workflow_state AS course_state, c.settings AS course_settings
         FROM enrollments e
         JOIN courses c ON c.id = e.course_id
         WHERE e.user_id = $1
           AND ($2::bigint IS NULL OR e.root_account_id = $2)
           AND ($3::bigint[] IS NULL OR e.course_id = ANY($3))
           AND e.workflow_state = 'active'
           AND c.workflow_state = 'available'
         ORDER BY e.id",
    )
    .bind(user_id)
    .bind(root_account_id)
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// The courses another user's enrollments are narrowed to: `viewer`'s
/// enrollments in available or completed courses, and their active
/// observer enrollments for `target`.
pub async fn permitted_course_ids(pool: &PgPool, viewer: i64, target: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.course_id FROM enrollments e JOIN courses c ON c.id = e.course_id
         WHERE e.user_id = $1 AND c.workflow_state IN ('available', 'completed')
         UNION
         SELECT DISTINCT e.course_id FROM enrollments e
         WHERE e.user_id = $1 AND e.type = 'ObserverEnrollment' AND e.workflow_state = 'active'
           AND e.associated_user_id = $2",
    )
    .bind(viewer)
    .bind(target)
    .fetch_all(pool)
    .await
}

/// An active course or grading period score (`enrollment.scores`).
#[derive(Clone, Debug, FromRow)]
pub struct EnrollmentScore {
    pub enrollment_id: i64,
    pub grading_period_id: Option<i64>,
    pub course_score: bool,
    pub current_score: Option<f64>,
    pub final_score: Option<f64>,
    pub unposted_current_score: Option<f64>,
    pub unposted_final_score: Option<f64>,
    pub override_score: Option<f64>,
}

/// The active course and grading period scores of `enrollment_ids`.
pub async fn enrollment_scores(pool: &PgPool, enrollment_ids: &[i64]) -> Result<Vec<EnrollmentScore>, sqlx::Error> {
    if enrollment_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT enrollment_id, grading_period_id, course_score,
                current_score::float8 AS current_score, final_score::float8 AS final_score,
                unposted_current_score::float8 AS unposted_current_score,
                unposted_final_score::float8 AS unposted_final_score,
                override_score::float8 AS override_score
         FROM scores
         WHERE enrollment_id = ANY($1) AND workflow_state = 'active' AND assignment_group_id IS NULL
         ORDER BY id",
    )
    .bind(enrollment_ids)
    .fetch_all(pool)
    .await
}

/// The assignment columns the gradebook's `AssignmentType` fields read.
#[derive(Clone, Debug, FromRow)]
pub struct GbAssignment {
    pub id: i64,
    pub parent_assignment_id: Option<i64>,
    pub assignment_group_id: Option<i64>,
    pub grading_type: Option<String>,
    pub title: Option<String>,
    pub omit_from_final_grade: bool,
    pub points_possible: Option<f64>,
    pub position: Option<i32>,
    pub submission_types: Option<String>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub group_category_id: Option<i64>,
    pub grade_group_students_individually: bool,
    pub allowed_attempts: Option<i32>,
    pub allowed_extensions: Option<String>,
    pub anonymous_grading: bool,
    pub anonymous_instructor_annotations: bool,
    pub context_id: i64,
    pub grades_published_at: Option<NaiveDateTime>,
    pub moderated_grading: bool,
    pub workflow_state: String,
    pub only_visible_to_overrides: bool,
    pub has_sub_assignments: bool,
    pub peer_reviews: bool,
    pub anonymous_peer_reviews: bool,
    pub automatic_peer_reviews: bool,
    pub intra_group_peer_reviews: bool,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub grading_standard_id: Option<i64>,
    pub important_dates: bool,
    pub muted: Option<bool>,
    pub post_to_sis: Option<bool>,
    pub settings: Option<String>,
}

const GB_COLS: &str = "a.id, a.parent_assignment_id, a.assignment_group_id, a.grading_type, a.title,
    COALESCE(a.omit_from_final_grade, false) AS omit_from_final_grade, a.points_possible, a.position,
    a.submission_types, a.due_at, a.unlock_at, a.lock_at, a.group_category_id,
    COALESCE(a.grade_group_students_individually, false) AS grade_group_students_individually,
    a.allowed_attempts, a.allowed_extensions, COALESCE(a.anonymous_grading, false) AS anonymous_grading,
    COALESCE(a.anonymous_instructor_annotations, false) AS anonymous_instructor_annotations,
    a.context_id, a.grades_published_at, COALESCE(a.moderated_grading, false) AS moderated_grading,
    a.workflow_state, COALESCE(a.only_visible_to_overrides, false) AS only_visible_to_overrides,
    COALESCE(a.has_sub_assignments, false) AS has_sub_assignments, COALESCE(a.peer_reviews, false) AS peer_reviews,
    COALESCE(a.anonymous_peer_reviews, false) AS anonymous_peer_reviews,
    COALESCE(a.automatic_peer_reviews, false) AS automatic_peer_reviews,
    COALESCE(a.intra_group_peer_reviews, false) AS intra_group_peer_reviews,
    a.created_at, a.updated_at, a.grading_standard_id, COALESCE(a.important_dates, false) AS important_dates,
    a.muted, a.post_to_sis, a.settings::text AS settings";

/// `assignment_group.assignments` as `Assignments::ScopedToUser` lists them
/// (`published_only` for a viewer who can't see unpublished work), by
/// `position, id`.
pub async fn group_assignments(
    pool: &PgPool,
    course_id: i64,
    group_id: i64,
    published_only: bool,
    hide_in_gradebook: bool,
) -> Result<Vec<GbAssignment>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {GB_COLS} FROM assignments a
         WHERE a.context_type = 'Course' AND a.context_id = $1 AND a.assignment_group_id = $2
           AND a.type = 'Assignment' AND a.workflow_state <> 'deleted'
           AND (NOT $3 OR a.workflow_state = 'published')
           AND (NOT $4 OR COALESCE(a.hide_in_gradebook, false) = false)
         ORDER BY a.position ASC NULLS LAST, a.id ASC"
    ))
    .bind(course_id)
    .bind(group_id)
    .bind(published_only)
    .bind(hide_in_gradebook)
    .fetch_all(pool)
    .await
}

/// The `PeerReviewSubAssignment` of each parent.
pub async fn peer_review_subs(pool: &PgPool, parent_ids: &[i64]) -> Result<Vec<GbAssignment>, sqlx::Error> {
    if parent_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(&format!(
        "SELECT {GB_COLS} FROM assignments a
         WHERE a.parent_assignment_id = ANY($1) AND a.type = 'PeerReviewSubAssignment' AND a.workflow_state <> 'deleted'
         ORDER BY a.id"
    ))
    .bind(parent_ids)
    .fetch_all(pool)
    .await
}

/// The assignments with a submission in grading period `gp`
/// (`assignments.joins(:submissions).where(submissions: {grading_period_id:})`).
pub async fn assignment_ids_in_grading_period(pool: &PgPool, ids: &[i64], gp: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT assignment_id FROM submissions
         WHERE assignment_id = ANY($1) AND grading_period_id = $2 AND workflow_state <> 'deleted'",
    )
    .bind(ids)
    .bind(gp)
    .fetch_all(pool)
    .await
}

/// `GradedSubmissionsExistLoader`: gradeable active assignments with a
/// graded (or excused) submission, or a scored provisional grade when moderated.
pub async fn graded_submissions_exist(pool: &PgPool, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT a.id FROM assignments a
         WHERE a.id = ANY($1) AND a.workflow_state <> 'deleted'
           AND COALESCE(a.submission_types, '') NOT IN ('not_graded', 'wiki_page')
           AND (EXISTS (SELECT 1 FROM submissions s WHERE s.assignment_id = a.id AND s.workflow_state = 'graded'
                          AND ((s.score IS NOT NULL AND s.workflow_state = 'graded') OR s.excused = true))
                OR (COALESCE(a.moderated_grading, false) AND EXISTS (
                     SELECT 1 FROM moderated_grading_provisional_grades pg JOIN submissions s ON s.id = pg.submission_id
                     WHERE s.assignment_id = a.id AND s.submission_type IS NOT NULL AND pg.score IS NOT NULL)))",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `HasRubricLoader`: assignments with an active rubric association.
pub async fn with_active_rubric(pool: &PgPool, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar(
        "SELECT DISTINCT association_id FROM rubric_associations
         WHERE association_type = 'Assignment' AND association_id = ANY($1) AND workflow_state = 'active'",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// A module item of an assignment, its quiz or its discussion topic
/// (`context_module_tags`): `(assignment id, position, module id)`.
pub async fn module_items(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, Option<i32>, i64)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT x.assignment_id, ct.position, ct.context_module_id
         FROM (SELECT a.id AS assignment_id,
                      CASE a.submission_types WHEN 'online_quiz' THEN 'Quizzes::Quiz'
                        WHEN 'discussion_topic' THEN 'DiscussionTopic' ELSE 'Assignment' END AS content_type,
                      CASE a.submission_types
                        WHEN 'online_quiz' THEN (SELECT q.id FROM quizzes q WHERE q.assignment_id = a.id ORDER BY q.id LIMIT 1)
                        WHEN 'discussion_topic' THEN (SELECT d.id FROM discussion_topics d WHERE d.assignment_id = a.id ORDER BY d.id LIMIT 1)
                        ELSE a.id END AS content_id
               FROM assignments a WHERE a.id = ANY($1)) x
         JOIN content_tags ct ON ct.content_type = x.content_type AND ct.content_id = x.content_id
         WHERE ct.tag_type = 'context_module' AND ct.workflow_state <> 'deleted'
         ORDER BY ct.id",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// A course's student and test student user ids (the visibility query's candidates).
pub async fn course_student_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments
         WHERE course_id = $1 AND type IN ('StudentEnrollment', 'StudentViewEnrollment')",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Ids among `ids` that exist (`IDLoader.for(Assignment)`).
pub async fn existing_assignment_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM assignments WHERE id = ANY($1)").bind(ids).fetch_all(pool).await
}

/// An assignment group row (`assignmentGroup(id:)`).
#[derive(Clone, Debug, FromRow)]
pub struct GroupRow {
    pub id: i64,
    pub context_type: String,
    pub context_id: i64,
}

pub async fn find_group(pool: &PgPool, id: i64) -> Result<Option<GroupRow>, sqlx::Error> {
    sqlx::query_as("SELECT id, context_type, context_id FROM assignment_groups WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// A gradebook roster enrollment (`Course#enrollmentsConnection` and the
/// users behind `Course#usersConnection`) with its role and section.
#[derive(Clone, Debug, FromRow)]
pub struct RosterEnrollment {
    pub id: i64,
    pub user_id: i64,
    pub associated_user_id: Option<i64>,
    pub course_section_id: i64,
    pub section_state: Option<String>,
    pub kind: String,
    pub workflow_state: String,
    pub limit_privileges_to_course_section: bool,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub last_activity_at: Option<NaiveDateTime>,
    pub role_id: i64,
    pub role_name: Option<String>,
}

/// `course.all_enrollments` of `types` in `states` (and of `user_ids` when
/// given) in heap order: Rails reads them unordered (a seq scan).
pub async fn roster_enrollments(
    pool: &PgPool,
    course_id: i64,
    types: &[&str],
    states: &[&str],
    user_ids: Option<&[i64]>,
) -> Result<Vec<RosterEnrollment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.user_id, e.associated_user_id, e.course_section_id, cs.workflow_state AS section_state,
                e.type AS kind, e.workflow_state, COALESCE(e.limit_privileges_to_course_section, false) AS limit_privileges_to_course_section,
                e.created_at, e.updated_at, e.start_at, e.end_at, e.last_activity_at, e.role_id, r.name AS role_name
         FROM enrollments e
         LEFT JOIN course_sections cs ON cs.id = e.course_section_id
         LEFT JOIN roles r ON r.id = e.role_id
         WHERE e.course_id = $1 AND e.type = ANY($2) AND e.workflow_state = ANY($3)
           AND ($4::int8[] IS NULL OR e.user_id = ANY($4))
         ORDER BY e.ctid",
    )
    .bind(course_id)
    .bind(types)
    .bind(states)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// The `UserType` columns the gradebook reads.
#[derive(Clone, Debug, FromRow)]
pub struct RosterUser {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub sortable_name: Option<String>,
    pub created_at: NaiveDateTime,
    pub avatar_image_url: Option<String>,
    pub avatar_image_source: Option<String>,
    pub avatar_state: Option<String>,
}

/// `ids` in `order_by_sortable_name` order.
pub async fn roster_users(pool: &PgPool, ids: &[i64]) -> Result<Vec<RosterUser>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT id, name, short_name, sortable_name, created_at, avatar_image_url, avatar_image_source, avatar_state
           FROM users WHERE id = ANY($1)
           ORDER BY sortable_name COLLATE "public"."und-u-kn-true" ASC, id ASC"#,
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `SisPseudonym.for(user, account, type: :implicit, require_sis: false)`.
#[derive(Clone, Debug, FromRow)]
pub struct ImplicitPseudonym {
    pub user_id: i64,
    pub unique_id: String,
    pub sis_user_id: Option<String>,
    pub integration_id: Option<String>,
}

pub async fn implicit_pseudonyms(pool: &PgPool, account_id: i64, user_ids: &[i64]) -> Result<Vec<ImplicitPseudonym>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT DISTINCT ON (p.user_id) p.user_id, p.unique_id, p.sis_user_id, p.integration_id
           FROM pseudonyms p
           WHERE p.user_id = ANY($1) AND p.account_id = $2 AND p.workflow_state <> 'deleted'
           ORDER BY p.user_id, p.workflow_state,
                    CASE WHEN p.sis_user_id IS NOT NULL THEN 0 ELSE 1 END,
                    p.unique_id COLLATE "public"."und-u-kn-true", p.position"#,
    )
    .bind(user_ids)
    .bind(account_id)
    .fetch_all(pool)
    .await
}

/// `GroupMembershipsLoader`'s rows: `(user_id, group_id, non_collaborative)`
/// for memberships in `states` of groups in `group_states` whose
/// `context_id` is in `course_ids`, by membership id.
pub async fn group_memberships(
    pool: &PgPool,
    user_ids: &[i64],
    states: &[&str],
    group_states: &[&str],
    course_ids: &[i64],
) -> Result<Vec<(i64, i64, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT gm.user_id, g.id, g.non_collaborative
         FROM group_memberships gm
         INNER JOIN groups g ON g.id = gm.group_id
         WHERE gm.user_id = ANY($1) AND gm.workflow_state = ANY($2)
           AND g.workflow_state = ANY($3) AND g.context_id = ANY($4)
         ORDER BY gm.id",
    )
    .bind(user_ids)
    .bind(states)
    .bind(group_states)
    .bind(course_ids)
    .fetch_all(pool)
    .await
}

/// `ids` as ActiveRecord inlines `where(col => ids)`.
fn ar_in(col: &str, ids: &[i64]) -> String {
    match ids {
        [one] => format!("\"{col}\" = {one}"),
        _ => format!("\"{col}\" IN ({})", ids.iter().map(i64::to_string).collect::<Vec<_>>().join(", ")),
    }
}

fn ar_strs(items: &[&str]) -> String {
    items.iter().map(|s| format!("'{s}'")).collect::<Vec<_>>().join(", ")
}

/// `(id, user_id, course_section_id, workflow_state)` of a
/// `Course#enrollmentsConnection` page, read with Rails' own SQL text (no
/// ORDER BY) so the planner returns Rails' order.
#[allow(clippy::too_many_arguments)]
pub async fn rails_enrollment_page(
    pool: &PgPool,
    course_id: i64,
    hide_student_view: bool,
    states: &[&str],
    user_ids: Option<&[i64]>,
    types: &[&str],
    limit: usize,
    offset: usize,
) -> Result<Vec<(i64, i64, i64, String)>, sqlx::Error> {
    use sqlx::Row;
    let mut sql = format!("SELECT \"enrollments\".* FROM \"public\".\"enrollments\" WHERE \"enrollments\".\"course_id\" = {course_id}");
    if hide_student_view {
        sql.push_str(" AND (enrollments.type<>'StudentViewEnrollment')");
    }
    sql.push_str(&format!(" AND \"enrollments\".\"workflow_state\" IN ({})", ar_strs(states)));
    if let Some(ids) = user_ids {
        sql.push_str(&format!(" AND \"enrollments\".{}", ar_in("user_id", ids)));
    }
    sql.push_str(&format!(" AND \"enrollments\".\"type\" IN ({}) LIMIT {limit} OFFSET {offset}", ar_strs(types)));
    sqlx::query(&sql)
        .fetch_all(pool)
        .await?
        .iter()
        .map(|r| Ok((r.try_get("id")?, r.try_get("user_id")?, r.try_get("course_section_id")?, r.try_get("workflow_state")?)))
        .collect()
}

/// `course.all_student_enrollments.pluck(:user_id)` in Rails' read order
/// (a user with two enrollments twice).
pub async fn rails_student_user_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(&format!(
        "SELECT \"enrollments\".\"user_id\" FROM \"public\".\"enrollments\" WHERE \"enrollments\".\"course_id\" = {course_id} \
         AND (enrollments.workflow_state<>'deleted' AND enrollments.type IN ('StudentEnrollment', 'StudentViewEnrollment'))"
    ))
    .fetch_all(pool)
    .await
}

/// The submission ids of a `CourseType#submissions_connection` page in
/// Rails' order: its own SQL, with `user_ids` as the loader plucked them
/// (duplicates kept) and the assignment ids as `pluck(:id)` reads them.
pub async fn rails_submission_page(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
    include_peer_review: bool,
    limit: usize,
) -> Result<Vec<i64>, sqlx::Error> {
    use sqlx::Row;
    let types = if include_peer_review { "IN ('Assignment', 'PeerReviewSubAssignment')" } else { "= 'Assignment'" };
    let aids: Vec<i64> = sqlx::query_scalar(&format!(
        "SELECT \"assignments\".\"id\" FROM \"public\".\"assignments\" WHERE \"assignments\".\"type\" {types} \
         AND \"assignments\".\"context_id\" = {course_id} AND \"assignments\".\"context_type\" = 'Course' \
         AND \"assignments\".\"workflow_state\" = 'published'"
    ))
    .fetch_all(pool)
    .await?;
    if user_ids.is_empty() || aids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "SELECT \"submissions\".* FROM \"public\".\"submissions\" INNER JOIN \"public\".\"assignments\" \
         ON \"assignments\".\"id\" = \"submissions\".\"assignment_id\" WHERE (submissions.workflow_state <> 'deleted') \
         AND \"submissions\".{} AND \"submissions\".{} AND \"submissions\".\"workflow_state\" IN \
         ('graded', 'pending_review', 'submitted', 'ungraded', 'unsubmitted') LIMIT {limit} OFFSET 0",
        ar_in("user_id", user_ids),
        ar_in("assignment_id", &aids)
    );
    sqlx::query(&sql).fetch_all(pool).await?.iter().map(|r| r.try_get("id")).collect()
}
