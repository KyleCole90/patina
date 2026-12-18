//! Writes for small GraphQL mutations (wave 12, graphql-writes): `SetOverrideScore`.

use chrono::NaiveDateTime;
use sqlx::{Error, FromRow, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct EnrollmentBrief {
    pub id: i64,
    pub enrollment_type: String,
    pub course_id: i64,
    pub user_id: i64,
}

/// `Enrollment.active.find(id)`.
pub async fn active_enrollment(pool: &PgPool, id: i64) -> Result<Option<EnrollmentBrief>, Error> {
    sqlx::query_as(
        "SELECT id, type AS enrollment_type, course_id, user_id FROM enrollments \
         WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `StudentEnrollment.active.where(course:, user:)` ids.
pub async fn active_student_enrollment_ids(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT id FROM enrollments WHERE type = 'StudentEnrollment' \
         AND workflow_state <> 'deleted' AND course_id = $1 AND user_id = $2 ORDER BY id",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ScoreRow {
    pub id: i64,
    pub override_score: Option<f64>,
    pub custom_grade_status_id: Option<i64>,
    pub grading_period_id: Option<i64>,
    pub root_account_id: Option<i64>,
}

/// `enrollment.find_score(grading_period_id:)` or the course score.
pub async fn find_score(
    pool: &PgPool,
    enrollment_id: i64,
    grading_period_id: Option<i64>,
) -> Result<Option<ScoreRow>, Error> {
    let cols = "id, override_score::float8 AS override_score, custom_grade_status_id, \
                grading_period_id, root_account_id";
    match grading_period_id {
        Some(gp) => {
            let sql = format!(
                "SELECT {cols} FROM scores WHERE enrollment_id = $1 AND workflow_state = 'active' \
                 AND grading_period_id = $2 ORDER BY id LIMIT 1"
            );
            sqlx::query_as(&sql).bind(enrollment_id).bind(gp).fetch_optional(pool).await
        }
        None => {
            let sql = format!(
                "SELECT {cols} FROM scores WHERE enrollment_id = $1 AND workflow_state = 'active' \
                 AND course_score ORDER BY id LIMIT 1"
            );
            sqlx::query_as(&sql).bind(enrollment_id).fetch_optional(pool).await
        }
    }
}

pub async fn set_override_score(
    pool: &PgPool,
    score_id: i64,
    override_score: Option<f64>,
    now: NaiveDateTime,
) -> Result<(), Error> {
    sqlx::query("UPDATE scores SET override_score = $2, updated_at = $3 WHERE id = $1")
        .bind(score_id)
        .bind(override_score)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

/// Grading-scheme facts `Course#score_to_grade` reads.
pub async fn course_grading_facts(pool: &PgPool, course_id: i64) -> Result<Option<(i64, i64, Option<i64>)>, Error> {
    sqlx::query_as("SELECT account_id, root_account_id, grading_standard_id FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
}

/// Effective grading standard for a course (`Course#grading_standard`):
/// explicit `grading_standard_id` if positive, else closest account in chain.
/// Returns `Ok(Some((data, version)))` when a custom standard applies, `Ok(None)`
/// when none (or built-in default id 0).
pub async fn effective_grading_standard(
    pool: &PgPool,
    account_id: i64,
    course_grading_standard_id: Option<i64>,
) -> Result<Option<(Option<String>, Option<i32>, bool, f64)>, Error> {
    let gs_id: Option<i64> = match course_grading_standard_id {
        Some(0) => return Ok(None),
        Some(id) if id > 0 => Some(id),
        _ => {
            sqlx::query_scalar(
                "WITH RECURSIVE chain(id, parent_account_id, grading_standard_id, depth) AS ( \
                   SELECT id, parent_account_id, grading_standard_id, 0 FROM accounts WHERE id = $1 \
                   UNION ALL \
                   SELECT a.id, a.parent_account_id, a.grading_standard_id, c.depth + 1 \
                   FROM accounts a JOIN chain c ON a.id = c.parent_account_id WHERE c.depth < 50) \
                 SELECT grading_standard_id FROM chain \
                 WHERE grading_standard_id IS NOT NULL ORDER BY depth LIMIT 1",
            )
            .bind(account_id)
            .fetch_optional(pool)
            .await?
            .flatten()
        }
    };
    let Some(id) = gs_id.filter(|&id| id > 0) else {
        return Ok(None);
    };
    sqlx::query_as(
        "SELECT data, version, COALESCE(points_based, false), COALESCE(scaling_factor::float8, 1.0) \
         FROM grading_standards WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// True when an account in the course account's chain has a grading standard
/// (`Account#default_grading_standard`).
pub async fn account_chain_has_grading_standard(pool: &PgPool, account_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE chain(id, parent_account_id, grading_standard_id, depth) AS ( \
           SELECT id, parent_account_id, grading_standard_id, 0 FROM accounts WHERE id = $1 \
           UNION ALL \
           SELECT a.id, a.parent_account_id, a.grading_standard_id, c.depth + 1 \
           FROM accounts a JOIN chain c ON a.id = c.parent_account_id WHERE c.depth < 50) \
         SELECT EXISTS(SELECT 1 FROM chain WHERE grading_standard_id IS NOT NULL)",
    )
    .bind(account_id)
    .fetch_one(pool)
    .await
}

/// `Auditors::GradeChange.record(override_grade_change:)` (ActiveRecord stream).
#[allow(clippy::too_many_arguments)]
pub async fn insert_override_grade_change(
    pool: &PgPool,
    account_id: i64,
    root_account_id: i64,
    course_id: i64,
    student_id: i64,
    grader_id: i64,
    score_before: Option<f64>,
    score_after: Option<f64>,
    grading_period_id: Option<i64>,
    created_at: NaiveDateTime,
    grade_after: Option<&str>,
    grade_before: Option<&str>,
) -> Result<(), Error> {
    // the monthly partition Canvas' partman writes to, with the request's id
    let mut conn = pool.acquire().await?;
    let table = crate::auditors::ensure_grade_change_partition(&mut conn, created_at).await?;
    sqlx::query(&format!(
        "INSERT INTO {table} ( \
           uuid, account_id, root_account_id, assignment_id, context_id, context_type, \
           event_type, excused_after, excused_before, grade_after, grade_before, \
           graded_anonymously, grader_id, points_possible_after, points_possible_before, \
           request_id, score_after, score_before, student_id, submission_id, \
           submission_version_number, created_at, grading_period_id \
         ) VALUES (gen_random_uuid()::text, $1, $2, NULL, $3, 'Course', 'grade_change', false, false, \
           $10, $11, false, $4, NULL, NULL, gen_random_uuid()::text, $5, $6, $7, NULL, 0, $8, $9)",
    ))
    .bind(account_id)
    .bind(root_account_id)
    .bind(course_id)
    .bind(grader_id)
    .bind(score_after)
    .bind(score_before)
    .bind(student_id)
    .bind(created_at)
    .bind(grading_period_id)
    .bind(grade_after)
    .bind(grade_before)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

// ---- PostAssignmentGrades / CreateAllocationRule ----

#[derive(Clone, Debug, FromRow)]
pub struct AssignmentBrief {
    pub id: i64,
    pub assignment_type: String,
    pub sub_assignment_tag: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub workflow_state: String,
    pub moderated_grading: Option<bool>,
    pub grades_published_at: Option<NaiveDateTime>,
    pub anonymous_grading: Option<bool>,
    pub only_visible_to_overrides: Option<bool>,
    pub root_account_id: Option<i64>,
}

pub async fn assignment_brief(pool: &PgPool, id: i64) -> Result<Option<AssignmentBrief>, Error> {
    sqlx::query_as(
        "SELECT id, type AS assignment_type, sub_assignment_tag, context_id, context_type, workflow_state, \
         moderated_grading, grades_published_at, anonymous_grading, only_visible_to_overrides, root_account_id \
         FROM assignments WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// The user has an active, not section-limited teacher or TA enrollment
/// (`enrollment_visibility_level_for` is `:full`).
pub async fn full_visibility_instructor(pool: &PgPool, course_id: i64, user_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM enrollments WHERE course_id = $1 AND user_id = $2 \
         AND type IN ('TeacherEnrollment', 'TaEnrollment') AND workflow_state = 'active' \
         AND NOT limit_privileges_to_course_section)",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `assignment.submissions[.postable].joins(user: :enrollments).merge(visible_enrollments).pluck(:id)`.
pub async fn postable_submission_ids_filtered(
    pool: &PgPool,
    assignment_id: i64,
    course_id: i64,
    graded_only: bool,
    sections: Option<&[i64]>,
) -> Result<Vec<i64>, Error> {
    posting_submission_ids(pool, assignment_id, course_id, graded_only, sections, None, None).await
}

/// Restrict the student enrollments before queuing a grade visibility change.
pub async fn posting_submission_ids(
    pool: &PgPool,
    assignment_id: i64,
    course_id: i64,
    graded_only: bool,
    sections: Option<&[i64]>,
    only: Option<&[i64]>,
    skip: Option<&[i64]>,
) -> Result<Vec<i64>, Error> {
    let mut sql = String::from(
        "SELECT submissions.id FROM submissions \
         INNER JOIN users ON users.id = submissions.user_id \
         INNER JOIN enrollments ON enrollments.user_id = users.id \
         WHERE submissions.assignment_id = $1 AND submissions.workflow_state <> 'deleted' \
         AND enrollments.course_id = $2 \
         AND enrollments.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
         AND enrollments.type IN ('StudentEnrollment', 'StudentViewEnrollment')",
    );
    if graded_only {
        sql.push_str(
            " AND ((submissions.score IS NOT NULL AND submissions.workflow_state = 'graded') \
              OR submissions.excused = true \
              OR submissions.sticker IS NOT NULL \
              OR EXISTS(SELECT 1 FROM submission_comments sc \
                        WHERE sc.submission_id = submissions.id AND sc.hidden = true AND sc.draft = false))",
        );
    }
    sql.push_str(
        " AND ($3::bigint[] IS NULL OR enrollments.course_section_id = ANY($3))
          AND ($4::bigint[] IS NULL OR enrollments.user_id = ANY($4))
          AND ($5::bigint[] IS NULL OR enrollments.user_id <> ALL($5))",
    );
    sqlx::query_scalar(&sql)
        .bind(assignment_id)
        .bind(course_id)
        .bind(sections)
        .bind(only)
        .bind(skip)
        .fetch_all(pool)
        .await
}

/// Active StudentEnrollment in `course_id` (`course.student_enrollments.active`).
pub async fn student_has_active_enrollment(pool: &PgPool, course_id: i64, user_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM enrollments \
         WHERE course_id = $1 AND user_id = $2 AND type = 'StudentEnrollment' \
         AND workflow_state = 'active')",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// True when `user_id` is in `assignment.students_with_visibility(participating_students_by_date.not_fake_student)`.
pub async fn student_eligible_for_allocation(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    only_visible_to_overrides: bool,
    user_id: i64,
) -> Result<bool, Error> {
    if !participating_student(pool, course_id, user_id).await? {
        return Ok(false);
    }
    if !only_visible_to_overrides {
        return Ok(true);
    }
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM assignment_overrides ao \
           JOIN assignment_override_students aos ON aos.assignment_override_id = ao.id \
           WHERE ao.assignment_id = $1 AND ao.workflow_state = 'active' \
             AND aos.workflow_state = 'active' AND aos.user_id = $2 \
         ) OR EXISTS( \
           SELECT 1 FROM assignment_overrides ao \
           JOIN enrollments e ON e.course_section_id = ao.set_id AND ao.set_type = 'CourseSection' \
           WHERE ao.assignment_id = $1 AND ao.workflow_state = 'active' \
             AND e.course_id = $3 AND e.user_id = $2 AND e.type = 'StudentEnrollment' \
             AND e.workflow_state = 'active' \
         ) OR EXISTS( \
           SELECT 1 FROM assignment_overrides ao \
           JOIN group_memberships gm ON gm.group_id = ao.set_id AND ao.set_type = 'Group' \
           WHERE ao.assignment_id = $1 AND ao.workflow_state = 'active' \
             AND gm.user_id = $2 AND gm.workflow_state = 'accepted' \
         )",
    )
    .bind(assignment_id)
    .bind(user_id)
    .bind(course_id)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct ExistingAllocationRule {
    pub id: i64,
    pub must_review: bool,
    pub review_permitted: bool,
    pub applies_to_assessor: bool,
}

/// `AllocationRule.active.find_by(assignment:, assessor_id:, assessee_id:, must_review:, review_permitted:)`.
pub async fn find_matching_allocation_rule(
    pool: &PgPool,
    assignment_id: i64,
    assessor_id: i64,
    assessee_id: i64,
    must_review: bool,
    review_permitted: bool,
) -> Result<Option<ExistingAllocationRule>, Error> {
    sqlx::query_as(
        "SELECT id, must_review, review_permitted, applies_to_assessor FROM allocation_rules \
         WHERE assignment_id = $1 AND workflow_state <> 'deleted' \
           AND assessor_id = $2 AND assessee_id = $3 \
           AND must_review = $4 AND review_permitted = $5 \
         ORDER BY id LIMIT 1",
    )
    .bind(assignment_id)
    .bind(assessor_id)
    .bind(assessee_id)
    .bind(must_review)
    .bind(review_permitted)
    .fetch_optional(pool)
    .await
}

/// `assignment.allocation_rules.active.where(assessor_id:, assessee_id:)[.where.not(id:)].first`.
pub async fn find_conflicting_allocation_rule(
    pool: &PgPool,
    assignment_id: i64,
    assessor_id: i64,
    assessee_id: i64,
    exclude_id: Option<i64>,
) -> Result<Option<ExistingAllocationRule>, Error> {
    sqlx::query_as(
        "SELECT id, must_review, review_permitted, applies_to_assessor FROM allocation_rules \
         WHERE assignment_id = $1 AND workflow_state <> 'deleted' \
           AND assessor_id = $2 AND assessee_id = $3 \
           AND ($4::bigint IS NULL OR id <> $4) \
         ORDER BY id LIMIT 1",
    )
    .bind(assignment_id)
    .bind(assessor_id)
    .bind(assessee_id)
    .bind(exclude_id)
    .fetch_optional(pool)
    .await
}

#[derive(FromRow)]
pub struct ActiveRule {
    pub assignment_id: i64,
    pub assessor_id: i64,
    pub assessee_id: i64,
    pub must_review: bool,
    pub review_permitted: bool,
    pub applies_to_assessor: bool,
}

pub async fn active_allocation_rule(pool: &PgPool, id: i64) -> Result<Option<ActiveRule>, Error> {
    sqlx::query_as(
        "SELECT assignment_id, assessor_id, assessee_id, must_review, review_permitted, applies_to_assessor
         FROM allocation_rules WHERE id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn delete_allocation_rule(pool: &PgPool, id: i64, now: NaiveDateTime) -> Result<(), Error> {
    sqlx::query("UPDATE allocation_rules SET workflow_state = 'deleted', updated_at = $2 WHERE id = $1")
        .bind(id)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

/// True when `assessor_id` has a completed `AssessmentRequest` on `assessee_id`'s submission for `assignment_id`.
pub async fn has_completed_peer_review(
    pool: &PgPool,
    assignment_id: i64,
    assessor_id: i64,
    assessee_id: i64,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM assessment_requests ar \
         JOIN submissions s ON s.id = ar.asset_id AND ar.asset_type = 'Submission' \
         WHERE ar.assessor_id = $1 AND ar.workflow_state = 'completed' \
           AND s.assignment_id = $2 AND s.user_id = $3)",
    )
    .bind(assessor_id)
    .bind(assignment_id)
    .bind(assessee_id)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct SubmissionReadRow {
    pub id: i64,
    pub assignment_id: i64,
    pub user_id: i64,
    pub course_id: i64,
    pub assignment_root_account_id: Option<i64>,
    pub posted_at: Option<NaiveDateTime>,
    pub post_manually: bool,
}

/// Load submissions by id for `UpdateSubmissionsReadState` (`Submission.where(id:)`).
pub async fn submissions_for_read_state(pool: &PgPool, ids: &[i64]) -> Result<Vec<SubmissionReadRow>, Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT s.id, s.assignment_id, s.user_id, a.context_id AS course_id, \
           a.root_account_id AS assignment_root_account_id, s.posted_at, \
           COALESCE( \
             (SELECT pp.post_manually FROM post_policies pp WHERE pp.assignment_id = a.id LIMIT 1), \
             (SELECT pp.post_manually FROM post_policies pp WHERE pp.course_id = a.context_id AND pp.assignment_id IS NULL LIMIT 1), \
             false \
           ) AS post_manually \
         FROM submissions s \
         JOIN assignments a ON a.id = s.assignment_id \
         WHERE s.id = ANY($1) AND a.context_type = 'Course'",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `assignment.submissions.joins(user: :enrollments).merge(course.student_enrollments).pluck(:id)`,
/// the query Rails runs (no ORDER BY, duplicates kept).
pub async fn postable_submission_ids(pool: &PgPool, assignment_id: i64, course_id: i64) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT submissions.id FROM submissions \
         INNER JOIN users ON users.id = submissions.user_id \
         INNER JOIN enrollments ON enrollments.user_id = users.id \
         WHERE submissions.assignment_id = $1 AND submissions.workflow_state <> 'deleted' \
         AND enrollments.course_id = $2 \
         AND enrollments.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
         AND enrollments.type IN ('StudentEnrollment', 'StudentViewEnrollment')",
    )
    .bind(assignment_id)
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Active StudentEnrollment whose enrollment state is `active`.
pub async fn participating_student(pool: &PgPool, course_id: i64, user_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM enrollments e JOIN enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 AND e.user_id = $2 AND e.type = 'StudentEnrollment' \
         AND e.workflow_state = 'active' AND es.state = 'active')",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Any rule (active) for the pair, or completed reviews by the assessor.
pub async fn allocation_conflict(pool: &PgPool, assignment_id: i64, assessor_id: i64, assessee_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM allocation_rules WHERE assignment_id = $1 \
           AND workflow_state <> 'deleted' AND assessor_id = $2 AND assessee_id = $3)",
    )
    .bind(assignment_id)
    .bind(assessor_id)
    .bind(assessee_id)
    .fetch_one(pool)
    .await
}

#[derive(FromRow)]
pub struct SavedRule {
    pub id: i64,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

pub struct AllocationChange {
    pub id: Option<i64>,
    pub assessor: i64,
    pub assessee: i64,
    pub must_review: bool,
    pub review_permitted: bool,
    pub applies_to_assessor: bool,
}

/// Each mutation runs inside a single transaction. Active Record skips timestamp
/// changes for matching rules whose relationship and wording did not change.
pub async fn save_allocation_rules(
    pool: &PgPool,
    root_account_id: i64,
    course_id: i64,
    assignment_id: i64,
    changes: &[AllocationChange],
    now: NaiveDateTime,
) -> Result<Vec<SavedRule>, Error> {
    let mut tx = pool.begin().await?;
    let mut rows = Vec::with_capacity(changes.len());
    for change in changes {
        let query = if let Some(id) = change.id {
            sqlx::query_as::<_, SavedRule>(
                "UPDATE allocation_rules SET assessor_id = $1, assessee_id = $2,
                 must_review = $3, review_permitted = $4, applies_to_assessor = $5,
                 updated_at = CASE WHEN (assessor_id, assessee_id, must_review, review_permitted, applies_to_assessor)
                   IS DISTINCT FROM ($1,$2,$3,$4,$5) THEN $6 ELSE updated_at END
                 WHERE id = $7 RETURNING id, created_at, updated_at",
            )
            .bind(change.assessor).bind(change.assessee).bind(change.must_review)
            .bind(change.review_permitted).bind(change.applies_to_assessor).bind(now).bind(id)
        } else {
            sqlx::query_as::<_, SavedRule>(
                "INSERT INTO allocation_rules (root_account_id, course_id, assignment_id, assessor_id, assessee_id,
                 must_review, review_permitted, applies_to_assessor, workflow_state, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'active', $9, $9)
                 RETURNING id, created_at, updated_at",
            )
            .bind(root_account_id).bind(course_id).bind(assignment_id)
            .bind(change.assessor).bind(change.assessee).bind(change.must_review)
            .bind(change.review_permitted).bind(change.applies_to_assessor).bind(now)
        };
        rows.push(query.fetch_one(&mut *tx).await?);
    }
    tx.commit().await?;
    Ok(rows)
}

pub async fn user_name(pool: &PgPool, id: i64) -> Result<Option<String>, Error> {
    let r: Option<(Option<String>,)> = sqlx::query_as("SELECT name FROM users WHERE id = $1").bind(id).fetch_optional(pool).await?;
    Ok(r.and_then(|(n,)| n))
}

/// `content_participations.workflow_state` rows of a submission for a user.
pub async fn submission_participation_states(pool: &PgPool, submission_id: i64, user_id: i64) -> Result<Vec<String>, Error> {
    sqlx::query_scalar(
        "SELECT workflow_state FROM content_participations WHERE content_type = 'Submission' \
         AND content_id = $1 AND user_id = $2",
    )
    .bind(submission_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

// ---- UpdateDiscussionTopic ----

/// Topic facts the plain update path refuses: an (old) assignment, module or
/// other content tags, blueprint sync, threaded replies.
#[derive(Clone, Debug, FromRow)]
pub struct TopicUpdateGuards {
    pub old_assignment_id: Option<i64>,
    pub has_content_tags: bool,
    pub blueprint: bool,
    pub has_threaded_entries: bool,
    pub has_child_topics: bool,
}

pub async fn topic_update_guards(pool: &PgPool, topic_id: i64) -> Result<TopicUpdateGuards, Error> {
    sqlx::query_as(
        "SELECT t.old_assignment_id, \
           EXISTS(SELECT 1 FROM content_tags WHERE content_type = 'DiscussionTopic' AND content_id = t.id \
             AND workflow_state <> 'deleted') AS has_content_tags, \
           (EXISTS(SELECT 1 FROM master_courses_child_content_tags WHERE content_type = 'DiscussionTopic' AND content_id = t.id) \
            OR EXISTS(SELECT 1 FROM master_courses_master_content_tags WHERE content_type = 'DiscussionTopic' AND content_id = t.id)) AS blueprint, \
           EXISTS(SELECT 1 FROM discussion_entries WHERE discussion_topic_id = t.id AND parent_id IS NOT NULL \
             AND workflow_state <> 'deleted') AS has_threaded_entries, \
           EXISTS(SELECT 1 FROM discussion_topics WHERE root_topic_id = t.id) AS has_child_topics \
         FROM discussion_topics t WHERE t.id = $1",
    )
    .bind(topic_id)
    .fetch_one(pool)
    .await
}

pub struct TopicUpdate<'a> {
    pub sections: Option<&'a [i64]>,
    pub id: i64,
    pub title: &'a str,
    pub message: Option<&'a str>,
    pub discussion_type: &'a str,
    pub anonymous_state: Option<&'a str>,
    pub only_visible_to_overrides: bool,
    pub require_initial_post: bool,
    pub allow_rating: bool,
    pub only_graders_can_rate: bool,
    pub podcast_enabled: bool,
    pub podcast_has_student_posts: bool,
    pub expanded: bool,
    pub expanded_locked: bool,
    pub sort_order: &'a str,
    pub sort_order_locked: bool,
    pub todo_date: Option<NaiveDateTime>,
    pub delayed_post_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub locked: bool,
    pub workflow_state: &'a str,
    pub last_reply_at: Option<NaiveDateTime>,
    /// `publish` stamps it; otherwise the stored value
    pub posted_at: Option<NaiveDateTime>,
    pub edited_at: Option<NaiveDateTime>,
    pub editor_id: Option<i64>,
    pub now: NaiveDateTime,
}

/// The `discussion_topic.save!` row write of `Mutations::UpdateDiscussionTopic`,
/// plus `touch_context` (a `Course` or `Group`).
pub async fn update_topic(pool: &PgPool, u: &TopicUpdate<'_>, context_type: &str, context_id: i64) -> Result<(), Error> {
    let mut tx = crate::shards::begin_translated(pool, u.id).await?;
    sqlx::query(
        "UPDATE discussion_topics SET title = $2, message = $3, discussion_type = $4, \
           require_initial_post = $5, allow_rating = $6, only_graders_can_rate = $7, \
           podcast_enabled = $8, podcast_has_student_posts = $9, expanded = $10, expanded_locked = $11, \
           sort_order = $12, sort_order_locked = $13, todo_date = $14, delayed_post_at = $15, \
           lock_at = $16, locked = $17, workflow_state = $18, last_reply_at = $19, edited_at = $20, \
           editor_id = $21, updated_at = $22, unlock_at = $23, anonymous_state = $24, only_visible_to_overrides = $25, \
           posted_at = $26, is_section_specific = COALESCE($27, is_section_specific) \
         WHERE id = $1",
    )
    .bind(u.id)
    .bind(u.title)
    .bind(u.message)
    .bind(u.discussion_type)
    .bind(u.require_initial_post)
    .bind(u.allow_rating)
    .bind(u.only_graders_can_rate)
    .bind(u.podcast_enabled)
    .bind(u.podcast_has_student_posts)
    .bind(u.expanded)
    .bind(u.expanded_locked)
    .bind(u.sort_order)
    .bind(u.sort_order_locked)
    .bind(u.todo_date)
    .bind(u.delayed_post_at)
    .bind(u.lock_at)
    .bind(u.locked)
    .bind(u.workflow_state)
    .bind(u.last_reply_at)
    .bind(u.edited_at)
    .bind(u.editor_id)
    .bind(u.now)
    .bind(u.unlock_at)
    .bind(u.anonymous_state)
    .bind(u.only_visible_to_overrides)
    .bind(u.posted_at)
    .bind(u.sections.map(|ids| !ids.is_empty()))
    .execute(&mut *tx)
    .await?;
    if let Some(ids) = u.sections {
        crate::discussions_store::replace_topic_sections(&mut tx, u.id, ids, u.now).await?;
    }
    let touch = if context_type == "Group" {
        "UPDATE groups SET updated_at = $2 WHERE id = $1"
    } else {
        "UPDATE courses SET updated_at = $2 WHERE id = $1"
    };
    sqlx::query(touch).bind(context_id).bind(u.now).execute(&mut *tx).await?;
    tx.commit().await
}

/// `can_unpublish?` for a course group's topic: an active entry by one of
/// `Group#all_real_student_enrollments` (the course's student enrollments of
/// the group's non-deleted members).
pub async fn group_topic_has_student_entries(
    pool: &PgPool,
    topic_id: i64,
    course_id: i64,
    group_id: i64,
) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM discussion_entries de \
           INNER JOIN enrollments e ON e.user_id = de.user_id AND e.course_id = $2 \
             AND e.type = 'StudentEnrollment' AND e.workflow_state <> 'deleted' \
           WHERE de.discussion_topic_id = $1 AND de.workflow_state <> 'deleted' \
             AND de.user_id IN (SELECT user_id FROM group_memberships \
               WHERE group_id = $3 AND workflow_state <> 'deleted'))",
    )
    .bind(topic_id)
    .bind(course_id)
    .bind(group_id)
    .fetch_one(pool)
    .await
}

/// `Course#short_name` (`course_code`).
pub async fn course_short_name(pool: &PgPool, course_id: i64) -> Result<Option<String>, Error> {
    let r: Option<(Option<String>,)> = sqlx::query_as("SELECT course_code FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await?;
    Ok(r.and_then(|(c,)| c))
}

// ---- CreateDiscussionEntry graded first submission ----

/// `assignment.due_at` and the post policy (`post_manually?`).
pub async fn assignment_due_and_post_manually(pool: &PgPool, assignment_id: i64) -> Result<Option<(Option<NaiveDateTime>, bool)>, Error> {
    sqlx::query_as(
        "SELECT a.due_at, COALESCE( \
           (SELECT p.post_manually FROM post_policies p WHERE p.assignment_id = a.id LIMIT 1), \
           (SELECT p.post_manually FROM post_policies p WHERE p.course_id = a.context_id AND p.assignment_id IS NULL LIMIT 1), \
           FALSE) \
         FROM assignments a WHERE a.id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// `topic.discussion_entries.all_for_user(user)`: earliest `created_at` and
/// whether any of them has an attachment.
pub async fn user_entry_stats(pool: &PgPool, topic_id: i64, user_id: i64) -> Result<(Option<NaiveDateTime>, bool), Error> {
    sqlx::query_as(
        "SELECT MIN(created_at), COALESCE(BOOL_OR(attachment_id IS NOT NULL), FALSE) FROM discussion_entries \
         WHERE discussion_topic_id = $1 AND user_id = $2 AND workflow_state = 'active'",
    )
    .bind(topic_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

// ---- CreateStudentSubmissionComment peer review submission ----

#[derive(Clone, Debug, FromRow)]
pub struct PeerReviewServiceFacts {
    pub parent_active: bool,
    pub parent_peer_reviews: bool,
    pub parent_has_rubric: bool,
    pub pr_active: bool,
    pub peer_review_count: i32,
    pub pr_due_at: Option<NaiveDateTime>,
    pub assessor_active: bool,
    pub pr_unsubmitted: bool,
}

/// The facts `PeerReview::SubmissionCreatorService#call` reads.
pub async fn peer_review_service_facts(
    pool: &PgPool,
    parent_id: i64,
    pr_sub_id: i64,
    assessor_id: i64,
) -> Result<Option<PeerReviewServiceFacts>, Error> {
    sqlx::query_as(
        "SELECT p.workflow_state <> 'deleted' AS parent_active, p.peer_reviews AS parent_peer_reviews, \
           EXISTS(SELECT 1 FROM rubric_associations ra WHERE ra.association_type = 'Assignment' \
             AND ra.association_id = p.id AND ra.purpose = 'grading' AND ra.workflow_state = 'active') AS parent_has_rubric, \
           pr.workflow_state <> 'deleted' AS pr_active, COALESCE(pr.peer_review_count, 0) AS peer_review_count, \
           pr.due_at AS pr_due_at, \
           (SELECT u.workflow_state <> 'deleted' FROM users u WHERE u.id = $3) AS assessor_active, \
           NOT EXISTS(SELECT 1 FROM submissions s WHERE s.assignment_id = pr.id AND s.user_id = $3 \
             AND s.workflow_state <> 'deleted' AND s.workflow_state <> 'unsubmitted') AS pr_unsubmitted \
         FROM assignments p JOIN assignments pr ON pr.id = $2 WHERE p.id = $1",
    )
    .bind(parent_id)
    .bind(pr_sub_id)
    .bind(assessor_id)
    .fetch_optional(pool)
    .await
}

/// Per completed assessment request of the assessor on the parent assignment,
/// its earliest published comment time, ascending (`peer_reviews_submitted_at`).
pub async fn completed_review_comment_times(
    pool: &PgPool,
    parent_id: i64,
    assessor_id: i64,
) -> Result<(i64, Vec<NaiveDateTime>), Error> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM assessment_requests ar JOIN submissions s ON s.id = ar.asset_id \
         WHERE ar.workflow_state = 'completed' AND ar.assessor_id = $1 AND s.assignment_id = $2",
    )
    .bind(assessor_id)
    .bind(parent_id)
    .fetch_one(pool)
    .await?;
    let times: Vec<NaiveDateTime> = sqlx::query_scalar(
        "SELECT MIN(sc.created_at) FROM assessment_requests ar JOIN submissions s ON s.id = ar.asset_id \
         JOIN submission_comments sc ON sc.assessment_request_id = ar.id AND NOT COALESCE(sc.draft, FALSE) \
         WHERE ar.workflow_state = 'completed' AND ar.assessor_id = $1 AND s.assignment_id = $2 \
         GROUP BY ar.id ORDER BY MIN(sc.created_at) ASC",
    )
    .bind(assessor_id)
    .bind(parent_id)
    .fetch_all(pool)
    .await?;
    Ok((count, times))
}

// ---- UpdateSubmissionScore ----

#[derive(Clone, Debug, FromRow)]
pub struct ScoreTarget {
    pub user_id: i64,
    pub user_name: Option<String>,
    pub sub_state: String,
    pub grading_period_id: Option<i64>,
    pub assignment_id: i64,
    pub asg_state: String,
    pub asg_type: String,
    pub parent_assignment_id: Option<i64>,
    pub moderated_grading: bool,
    pub grades_published_at: Option<NaiveDateTime>,
    pub context_type: String,
    pub course_id: i64,
    pub account_id: i64,
}

/// What `Submission#can_grade_symbolic_status` reads, plus the payload's user.
pub async fn score_target(pool: &PgPool, submission_id: i64) -> Result<Option<ScoreTarget>, Error> {
    sqlx::query_as(
        "SELECT s.user_id, u.name AS user_name, s.workflow_state AS sub_state, s.grading_period_id, \
           a.id AS assignment_id, a.workflow_state AS asg_state, COALESCE(a.type, 'Assignment') AS asg_type, \
           a.parent_assignment_id, COALESCE(a.moderated_grading, FALSE) AS moderated_grading, \
           a.grades_published_at, a.context_type, c.id AS course_id, c.account_id \
         FROM submissions s JOIN assignments a ON a.id = s.assignment_id \
         JOIN courses c ON c.id = a.context_id AND a.context_type = 'Course' \
         JOIN users u ON u.id = s.user_id WHERE s.id = $1",
    )
    .bind(submission_id)
    .fetch_optional(pool)
    .await
}

/// `(id, grade, score)` of a submission, by id or by `(assignment, user)`.
pub async fn submission_grade_score(
    pool: &PgPool,
    id: Option<i64>,
    assignment_user: Option<(i64, i64)>,
) -> Result<Option<(i64, Option<String>, Option<f64>)>, Error> {
    let (a, u) = assignment_user.unwrap_or((0, 0));
    sqlx::query_as(
        "SELECT id, grade, score FROM submissions \
         WHERE ($1::int8 IS NOT NULL AND id = $1) OR ($1::int8 IS NULL AND assignment_id = $2 AND user_id = $3) \
         ORDER BY id LIMIT 1",
    )
    .bind(id)
    .bind(a)
    .bind(u)
    .fetch_optional(pool)
    .await
}

// ---- UpdateDiscussionTopic with an assignment ----

#[derive(Clone, Debug, FromRow)]
pub struct TopicAssignment {
    pub due_at: Option<NaiveDateTime>,
    pub id: i64,
    pub context_id: i64,
    pub title: Option<String>,
    pub workflow_state: String,
    pub points_possible: Option<f64>,
    pub grading_type: Option<String>,
    pub important_dates: bool,
    pub assignment_group_id: Option<i64>,
    pub grading_standard_id: Option<i64>,
    pub group_category_id: Option<i64>,
    pub sis_source_id: Option<String>,
    pub suppress_assignment: bool,
    pub peer_reviews: bool,
    pub automatic_peer_reviews: bool,
    pub peer_review_count: Option<i32>,
    pub peer_reviews_due_at: Option<NaiveDateTime>,
    pub has_sub_assignments: bool,
    pub description: Option<String>,
    pub has_submitted_submissions: bool,
}

pub async fn topic_assignment(pool: &PgPool, assignment_id: i64) -> Result<Option<TopicAssignment>, Error> {
    sqlx::query_as(
        "SELECT a.id, a.due_at, a.context_id, a.title, a.workflow_state, a.points_possible, a.grading_type, \
           COALESCE(a.important_dates, FALSE) AS important_dates, a.assignment_group_id, a.grading_standard_id, a.group_category_id, \
           a.sis_source_id, COALESCE(a.suppress_assignment, FALSE) AS suppress_assignment, \
           COALESCE(a.peer_reviews, FALSE) AS peer_reviews, COALESCE(a.automatic_peer_reviews, FALSE) AS automatic_peer_reviews, \
           a.peer_review_count, a.peer_reviews_due_at, COALESCE(a.has_sub_assignments, FALSE) AS has_sub_assignments, \
           a.description, \
           EXISTS(SELECT 1 FROM submissions s WHERE s.assignment_id = a.id AND s.submission_type IS NOT NULL \
                  AND s.workflow_state <> 'deleted') AS has_submitted_submissions \
         FROM assignments a WHERE a.id = $1 AND a.context_type = 'Course' AND COALESCE(a.type, 'Assignment') = 'Assignment'",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}




/// `update_assignment`'s sync save on a topic losing its assignment: title and
/// description, and the group's `touch`.
pub async fn sync_removed_topic_assignment(
    pool: &PgPool,
    assignment_id: i64,
    title: &str,
    description: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE assignments SET title = $2, description = $3, updated_at = $4 WHERE id = $1")
        .bind(assignment_id)
        .bind(title)
        .bind(description)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE assignment_groups SET updated_at = $2 WHERE id = (SELECT assignment_group_id FROM assignments WHERE id = $1)")
        .bind(assignment_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// The topic's final save after `assignment.destroy`: `assignment_id` cleared
/// (`old_assignment_id` keeps it).
pub async fn unlink_topic_assignment(pool: &PgPool, topic_id: i64) -> Result<(), Error> {
    sqlx::query("UPDATE discussion_topics SET assignment_id = NULL WHERE id = $1")
        .bind(topic_id)
        .execute(pool)
        .await
        .map(drop)
}

/// `Course#participating_admins`: the stream recipients of a topic only
/// admins can see (`visible_to_admins_only?`, e.g. its lock date has passed).
pub async fn active_course_admin_ids(pool: &PgPool, course_id: i64, now: NaiveDateTime) -> Result<Vec<i64>, Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.user_id FROM enrollments e \
         INNER JOIN users u ON u.id = e.user_id \
         WHERE e.course_id = $1 AND e.workflow_state = 'active' \
           AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment') \
           AND (e.start_at IS NULL OR e.start_at <= $2) AND (e.end_at IS NULL OR e.end_at >= $2) \
           AND u.workflow_state <> 'deleted' ORDER BY e.user_id",
    )
    .bind(course_id)
    .bind(now)
    .fetch_all(pool)
    .await
}

/// `discussion_topic.attachment = attachment`, then `sync_attachment_with_publish_state`
/// (`update_attribute(:locked, ...)` writes only a change).
/// `remove_attachment`: the topic drops its file; the file itself is untouched.
pub async fn detach_topic_file(pool: &PgPool, topic_id: i64) -> Result<(), Error> {
    sqlx::query("UPDATE discussion_topics SET attachment_id = NULL WHERE id = $1")
        .bind(topic_id)
        .execute(pool)
        .await
        .map(drop)
}

pub async fn attach_topic_file(pool: &PgPool, topic_id: i64, attachment_id: i64, locked: bool, now: NaiveDateTime) -> Result<(), Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE discussion_topics SET attachment_id = $2 WHERE id = $1")
        .bind(topic_id)
        .bind(attachment_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE attachments SET locked = $2, updated_at = $3 \
         WHERE id = $1 AND file_state <> 'hidden' AND locked IS DISTINCT FROM $2",
    )
    .bind(attachment_id)
    .bind(locked)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// `ordered_sub_assignments`: a checkpointed assignment's active checkpoints,
/// reply_to_topic first.
#[derive(Clone, Debug, FromRow)]
pub struct CheckpointBrief {
    pub id: i64,
    pub title: Option<String>,
    pub sub_assignment_tag: Option<String>,
    pub due_at: Option<NaiveDateTime>,
    pub points_possible: Option<f64>,
    pub only_visible_to_overrides: bool,
}

pub async fn ordered_checkpoints(pool: &PgPool, parent_id: i64) -> Result<Vec<CheckpointBrief>, Error> {
    sqlx::query_as(
        "SELECT id, title, sub_assignment_tag, due_at, points_possible, COALESCE(only_visible_to_overrides, FALSE) AS only_visible_to_overrides \
         FROM assignments WHERE parent_assignment_id = $1 AND workflow_state <> 'deleted' AND type = 'SubAssignment' \
         ORDER BY sub_assignment_tag DESC",
    )
    .bind(parent_id)
    .fetch_all(pool)
    .await
}

/// A checkpoint's active overrides with an overridden due date, as an admin
/// sees them (ADHOC ones only with students): (adhoc, due_at, unassign_item).
pub async fn checkpoint_due_overrides(pool: &PgPool, checkpoint_id: i64) -> Result<Vec<(bool, Option<NaiveDateTime>, bool)>, Error> {
    sqlx::query_as(
        "SELECT o.set_type = 'ADHOC', o.due_at, COALESCE(o.unassign_item, FALSE) FROM assignment_overrides o \
         WHERE o.assignment_id = $1 AND o.workflow_state = 'active' AND o.due_at_overridden \
           AND (o.set_type <> 'ADHOC' OR EXISTS(SELECT 1 FROM assignment_override_students s \
             WHERE s.assignment_override_id = o.id AND s.workflow_state = 'active')) \
         ORDER BY o.id",
    )
    .bind(checkpoint_id)
    .fetch_all(pool)
    .await
}

/// A course's `restrict_quantitative_data` setting (checkpoints can't be created with it).
pub async fn course_restricts_quantitative_data(pool: &PgPool, course_id: i64) -> Result<bool, Error> {
    let settings: Option<String> = sqlx::query_scalar("SELECT settings FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_one(pool)
        .await?;
    Ok(settings.is_some_and(|s| s.contains("restrict_quantitative_data: true")))
}

/// An invalid association rejects the topic save and rolls back the
/// nested assignment. Resolve the actual FK name before either write.
pub async fn missing_topic_group_constraint(pool: &PgPool, category_id: i64) -> Result<Option<String>, Error> {
    sqlx::query_scalar(
        "SELECT conname::text FROM pg_constraint
         WHERE conrelid = 'discussion_topics'::regclass
           AND confrelid = 'group_categories'::regclass AND contype = 'f'
           AND NOT EXISTS (SELECT FROM group_categories WHERE id = $1)",
    )
    .bind(category_id)
    .fetch_optional(pool)
    .await
}

/// DiscussionTopic#refresh_subtopics follows belongs_to :group_category
/// directly, including soft-deleted categories. Only the groups are scoped.
pub async fn topic_category_groups(pool: &PgPool, category_id: i64) -> Result<Vec<(i64, String)>, Error> {
    let groups = sqlx::query_as(
        "SELECT id, COALESCE(name, '') FROM groups WHERE group_category_id = $1 AND workflow_state <> 'deleted' ORDER BY id",
    )
    .bind(category_id)
    .fetch_all(pool)
    .await?;
    Ok(groups)
}

/// The topic's `group_category_id` (with `subtopics_refreshed_at ||= Jan 1 2000`).
pub async fn set_topic_group_category(pool: &PgPool, topic_id: i64, category_id: Option<i64>) -> Result<(), Error> {
    sqlx::query(
        "UPDATE discussion_topics SET group_category_id = $2, \
           subtopics_refreshed_at = CASE WHEN $2::int8 IS NOT NULL THEN COALESCE(subtopics_refreshed_at, TIMESTAMP '2000-01-01 00:00:00') ELSE subtopics_refreshed_at END \
         WHERE id = $1",
    )
    .bind(topic_id)
    .bind(category_id)
    .execute(pool)
    .await
    .map(drop)
}

/// The values `ensure_child_topic_for` copies from the root topic.
pub struct ChildTopicSync<'a> {
    pub title: &'a str,
    pub message: Option<&'a str>,
    pub reply_to_entry_required_count: i32,
    pub assignment_id: Option<i64>,
    pub attachment_id: Option<i64>,
    pub group_category_id: i64,
    pub user_id: Option<i64>,
    pub discussion_type: &'a str,
    pub workflow_state: &'a str,
    pub allow_rating: bool,
    pub only_graders_can_rate: bool,
    pub sort_by_rating: bool,
    pub sort_order: &'a str,
    pub sort_order_locked: bool,
    pub expanded: bool,
    pub expanded_locked: bool,
}

/// An existing child topic's sync: `topic.save if topic.changed?`.
pub async fn sync_child_topic(pool: &PgPool, child_id: i64, c: &ChildTopicSync<'_>, now: NaiveDateTime) -> Result<(), Error> {
    sqlx::query(
        "UPDATE discussion_topics SET title = $2, message = $3, reply_to_entry_required_count = $4, assignment_id = $5, \
           attachment_id = $6, group_category_id = $7, user_id = $8, discussion_type = $9, workflow_state = $10, \
           allow_rating = $11, only_graders_can_rate = $12, sort_by_rating = $13, sort_order = $14, sort_order_locked = $15, \
           expanded = $16, expanded_locked = $17, updated_at = $18 \
         WHERE id = $1 AND (title, message, reply_to_entry_required_count, assignment_id, attachment_id, group_category_id, \
           user_id, discussion_type, workflow_state, allow_rating, only_graders_can_rate, sort_by_rating, sort_order, \
           sort_order_locked, expanded, expanded_locked) IS DISTINCT FROM ($2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17)",
    )
    .bind(child_id)
    .bind(c.title)
    .bind(c.message)
    .bind(c.reply_to_entry_required_count)
    .bind(c.assignment_id)
    .bind(c.attachment_id)
    .bind(c.group_category_id)
    .bind(c.user_id)
    .bind(c.discussion_type)
    .bind(c.workflow_state)
    .bind(c.allow_rating)
    .bind(c.only_graders_can_rate)
    .bind(c.sort_by_rating)
    .bind(c.sort_order)
    .bind(c.sort_order_locked)
    .bind(c.expanded)
    .bind(c.expanded_locked)
    .bind(now)
    .execute(pool)
    .await
    .map(drop)
}

/// A group's child topic of `root_topic_id`, if any.
pub async fn child_topic_id(pool: &PgPool, root_topic_id: i64, group_id: i64) -> Result<Option<i64>, Error> {
    sqlx::query_scalar(
        "SELECT id FROM discussion_topics WHERE root_topic_id = $1 AND context_type = 'Group' AND context_id = $2 ORDER BY id LIMIT 1",
    )
    .bind(root_topic_id)
    .bind(group_id)
    .fetch_optional(pool)
    .await
}

/// `DiscussionTopic.where(root_topic_id:).where.not(id: kept).update_all(workflow_state: "deleted")`.
pub async fn delete_other_child_topics(pool: &PgPool, root_topic_id: i64, kept: &[i64]) -> Result<(), Error> {
    sqlx::query("UPDATE discussion_topics SET workflow_state = 'deleted' WHERE root_topic_id = $1 AND NOT (id = ANY($2))")
        .bind(root_topic_id)
        .bind(kept)
        .execute(pool)
        .await
        .map(drop)
}

/// Whether a topic has any entries (`can_group?` is false once it has).
pub async fn topic_has_entries(pool: &PgPool, topic_id: i64) -> Result<bool, Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM discussion_entries WHERE discussion_topic_id = $1 AND workflow_state <> 'deleted')")
        .bind(topic_id)
        .fetch_one(pool)
        .await
}

/// `discussion_topic.assignment = ...` saved: the topic links to its new
/// assignment (`old_assignment_id` follows it).
pub async fn link_topic_assignment(pool: &PgPool, topic_id: i64, assignment_id: i64) -> Result<(), Error> {
    sqlx::query("UPDATE discussion_topics SET assignment_id = $2, old_assignment_id = $2 WHERE id = $1")
        .bind(topic_id)
        .bind(assignment_id)
        .execute(pool)
        .await
        .map(drop)
}

/// `AttachmentAssociation.copy_associations(root, sub_topics)`: the children's
/// associations are replaced by copies of the root's.
pub async fn copy_topic_attachment_associations(pool: &PgPool, root_id: i64, child_ids: &[i64], now: NaiveDateTime) -> Result<(), Error> {
    if child_ids.is_empty() {
        return Ok(());
    }
    sqlx::query("DELETE FROM attachment_associations WHERE context_type = 'DiscussionTopic' AND context_id = ANY($1) AND context_concern IS NULL")
        .bind(child_ids)
        .execute(pool)
        .await?;
    sqlx::query(
        "INSERT INTO attachment_associations (context_type, context_id, attachment_id, user_id, context_concern, root_account_id, created_at, updated_at) \
         SELECT 'DiscussionTopic', c.id, a.attachment_id, a.user_id, NULL, c.root_account_id, $3, $3 \
         FROM attachment_associations a CROSS JOIN discussion_topics c \
         WHERE a.context_type = 'DiscussionTopic' AND a.context_id = $1 AND a.context_concern IS NULL AND c.id = ANY($2) \
         ORDER BY a.id, array_position($2, c.id)",
    )
    .bind(root_id)
    .bind(child_ids)
    .bind(now)
    .execute(pool)
    .await
    .map(drop)
}

/// AccessibilityResourceScan.for_resource(topic).destroy_all, including dependent issues.
pub async fn clear_topic_scans(pool: &PgPool, id: i64, announcement: bool) -> Result<(), Error> {
    let mut tx = pool.begin().await?;
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM accessibility_resource_scans
         WHERE CASE WHEN $2 THEN announcement_id ELSE discussion_topic_id END = $1 FOR UPDATE",
    ).bind(id).bind(announcement).fetch_all(&mut *tx).await?;
    sqlx::query("DELETE FROM accessibility_issues WHERE accessibility_resource_scan_id = ANY($1)")
        .bind(&ids).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM accessibility_resource_scans WHERE id = ANY($1)")
        .bind(&ids).execute(&mut *tx).await?;
    tx.commit().await
}

/// UpdateAssignment saves the changes even after unlinking and destroying
/// the assignment. The version written afterwards sees the new attributes.
pub async fn removed_assignment_grading(
    pool: &PgPool, id: i64, points: Option<f64>, grading: Option<&str>,
    important: Option<bool>, sis: Option<bool>, suppress: Option<bool>,
) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query(
        "UPDATE assignments SET points_possible = COALESCE($2, points_possible),
         grading_type = COALESCE($3, grading_type), important_dates = COALESCE($4, important_dates),
         post_to_sis = COALESCE($5, post_to_sis), suppress_assignment = COALESCE($6, suppress_assignment)
         WHERE id = $1 AND workflow_state = 'deleted'",
    )
    .bind(scope.stored(id)?).bind(points).bind(grading).bind(important).bind(sis).bind(suppress)
    .execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Rails' deleted asset callback drops the parent item after regenerating
/// the recipients. The instance cleanup is separate from that callback.
pub async fn discard_deleted_topic_stream(pool: &PgPool, topic_id: i64) -> Result<(), Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, topic_id).await?;
    sqlx::query("DELETE FROM stream_items WHERE asset_type = 'DiscussionTopic' AND asset_id = $1")
        .bind(scope.stored(topic_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// UpdateAssignment still applies the supplied options after the unlink.
/// Missing keys preserve the original values, explicit null clears a date or standard.
pub async fn removed_assignment_options(
    pool: &PgPool, id: i64, params: &str, review_at: Option<NaiveDateTime>,
) -> Result<(), Error> {
    sqlx::query(
        "UPDATE assignments SET
         assignment_group_id = COALESCE((opts->>'assignment_group_id')::bigint, assignment_group_id),
         grading_standard_id = CASE WHEN opts ? 'grading_standard_id' THEN (opts->>'grading_standard_id')::bigint ELSE grading_standard_id END,
         peer_reviews = CASE WHEN opts ? 'peer_reviews' THEN COALESCE((opts->>'peer_reviews')::boolean, false) ELSE peer_reviews END,
         peer_review_count = COALESCE((opts->>'peer_review_count')::integer, peer_review_count),
         automatic_peer_reviews = COALESCE((opts->>'automatic_peer_reviews')::boolean, automatic_peer_reviews),
         anonymous_peer_reviews = COALESCE((opts->>'anonymous_peer_reviews')::boolean, anonymous_peer_reviews),
         intra_group_peer_reviews = COALESCE((opts->>'intra_group_peer_reviews')::boolean, intra_group_peer_reviews),
         peer_review_submission_required = COALESCE((opts->>'peer_review_submission_required')::boolean, peer_review_submission_required),
         peer_review_across_sections = COALESCE((opts->>'peer_review_across_sections')::boolean, peer_review_across_sections),
         peer_reviews_due_at = CASE WHEN opts ? 'peer_reviews_assign_at' THEN $3 ELSE peer_reviews_due_at END
         FROM (SELECT $2::text::jsonb AS opts) AS input
         WHERE id = $1 AND workflow_state = 'deleted'",
    ).bind(id).bind(params).bind(review_at).execute(pool).await?;
    Ok(())
}
