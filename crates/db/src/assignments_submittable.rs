//! Rows for `AbstractAssignment#update_submittable`: the quiz or discussion
//! topic an assignment save also saves, and the assignment's `settings`.

use chrono::NaiveDateTime;
use sqlx::PgPool;

/// `assignments.settings` as jsonb text.
pub async fn assignment_settings(pool: &PgPool, assignment_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT settings::text FROM assignments WHERE id = $1")
        .bind(assignment_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// `Quizzes::Quiz.where(assignment_id: self).first`, any state.
pub async fn quiz_for_assignment(pool: &PgPool, assignment_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM quizzes WHERE assignment_id = $1 ORDER BY id LIMIT 1")
        .bind(assignment_id)
        .fetch_optional(pool)
        .await
}

/// `assignment.discussion_topic`: the root topic, oldest first, any state.
pub async fn topic_for_assignment(pool: &PgPool, assignment_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM discussion_topics WHERE assignment_id = $1 AND root_topic_id IS NULL \
         ORDER BY created_at LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// Anything besides `quiz_id` an assignment save would also have to save or
/// cascade through: other quizzes, topics, pages, tool tags, child assignments.
pub async fn links_besides_quiz(pool: &PgPool, assignment_id: i64, quiz_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT ( \
           EXISTS(SELECT 1 FROM quizzes WHERE assignment_id = $1 AND id <> $2 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM discussion_topics WHERE assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM wiki_pages WHERE assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM content_tags WHERE context_type = 'Assignment' AND context_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM assignments WHERE parent_assignment_id = $1 AND type <> 'PeerReviewSubAssignment' AND workflow_state <> 'deleted') \
         )",
    )
    .bind(assignment_id)
    .bind(quiz_id)
    .fetch_one(pool)
    .await
}

/// The columns `update_submittable` assigns on a quiz.
pub struct QuizFromAssignment<'a> {
    pub quiz_id: i64,
    pub title: &'a str,
    pub description: Option<&'a str>,
    pub due_at: Option<crate::civil_date::WideTime>,
    pub unlock_at: Option<crate::civil_date::WideTime>,
    pub lock_at: Option<crate::civil_date::WideTime>,
    pub points_possible: Option<f64>,
    pub assignment_group_id: Option<i64>,
    pub question_count: i32,
    pub now: NaiveDateTime,
}

/// The quiz's save, `set_defaults`' question count included.
pub async fn update_quiz_from_assignment(pool: &PgPool, q: &QuizFromAssignment<'_>) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, q.quiz_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE quizzes SET title = $2, description = $3, due_at = $4, unlock_at = $5, lock_at = $6, \
           points_possible = $7, assignment_group_id = $8, question_count = $9, updated_at = $10 \
         WHERE id = $1",
    )
    .bind(scope.stored(q.quiz_id)?)
    .bind(q.title)
    .bind(q.description)
    .bind(q.due_at)
    .bind(q.unlock_at)
    .bind(q.lock_at)
    .bind(q.points_possible)
    .bind(scope.stored_opt(q.assignment_group_id)?)
    .bind(q.question_count)
    .bind(q.now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Quiz#generate_quiz_data_on_publish runs only on a transition to
/// available. Unpublishing preserves the previous snapshot and timestamp.
pub async fn set_quiz_publication(
    pool: &PgPool, quiz_id: i64, data: Option<&str>, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE quizzes SET workflow_state = CASE WHEN $2::text IS NULL THEN 'unpublished' ELSE 'available' END,
           quiz_data = COALESCE($2, quiz_data),
           published_at = CASE WHEN $2 IS NULL THEN published_at ELSE $3 END
         WHERE id = $1",
    )
    .bind(scope.stored(quiz_id)?)
    .bind(data)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `set_unpublished_question_count`'s `update_all`.
pub async fn set_unpublished_question_count(pool: &PgPool, quiz_id: i64, count: i32) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, quiz_id).await?;
    let __res = {
    sqlx::query("UPDATE quizzes SET unpublished_question_count = $2 WHERE id = $1")
        .bind(scope.stored(quiz_id)?)
        .bind(count)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `save_submittable(topic)`: title, message, `updated_at`, and `edited_at`
/// when the title or message changed (`set_edited_at`).
pub async fn update_topic_from_assignment(
    pool: &PgPool,
    topic_id: i64,
    title: &str,
    message: Option<&str>,
    edited: bool,
    workflow_state: &str,
    discussion_type: &str,
    lock_at: Option<NaiveDateTime>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, topic_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE discussion_topics SET title = $2, message = $3, updated_at = $4, \
           edited_at = CASE WHEN $5 THEN $4 ELSE edited_at END,
           workflow_state = $6, discussion_type = $7, lock_at = $8 \
         WHERE id = $1",
    )
    .bind(scope.stored(topic_id)?)
    .bind(title)
    .bind(message)
    .bind(now)
    .bind(edited)
    .bind(workflow_state)
    .bind(discussion_type)
    .bind(lock_at)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `course.participating_admins`: active instructor enrollments, any date.
pub async fn course_participating_admin_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments \
         WHERE course_id = $1 AND workflow_state = 'active' \
           AND type IN ('TaEnrollment', 'TeacherEnrollment', 'DesignerEnrollment')",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `submittable.assignment = @assignment` saved: the page points at its new
/// assignment (`old_assignment_id` follows, `WikiPage#default_submission_values`).
pub async fn link_page_assignment(pool: &PgPool, page_id: i64, assignment_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    link_page_assignment_in(&mut *pool.acquire().await?, page_id, assignment_id, now).await
}

/// Link before versioning when the caller already has the wiki page transaction.
pub async fn link_page_assignment_in(
    conn: &mut sqlx::PgConnection, page_id: i64, assignment_id: i64, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE wiki_pages SET assignment_id = $2, old_assignment_id = $2, updated_at = $3 WHERE id = $1")
        .bind(page_id)
        .bind(assignment_id)
        .bind(now)
        .execute(conn)
        .await
        .map(drop)
}

/// The Assignment a Mastery Paths page's sync save inserts: the columns Rails
/// writes, the rest left to their defaults.
pub async fn insert_wiki_page_assignment(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    title: &str,
    lti_context_id: &str,
    state: &str,
    group: Option<i64>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let position = match group {
        Some(id) => Some(crate::assignments_store::next_assignment_position(pool, id).await?),
        None => None,
    };
    { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __raw = sqlx::query_scalar(
        "INSERT INTO assignments (title, grading_type, submission_types, context_id, context_type, created_at, updated_at,
           muted, lti_context_id, root_account_id, workflow_state, assignment_group_id, position)
         VALUES ($1, 'not_graded', 'wiki_page', $2, 'Course', $3, $3, TRUE, $4, $5, $6, $7, $8) RETURNING id",
    )
    .bind(title)
    .bind(scope.stored(course_id)?)
    .bind(now)
    .bind(lti_context_id)
    .bind(scope.stored(root_account_id)?)
    .bind(state)
    .bind(scope.stored_opt(group)?)
    .bind(position)
    .fetch_one(&mut *scope.tx)
    .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; Ok(__r) }
}

/// Submittable#restore_old_assignment only reuses a deleted assignment.
pub async fn restore_page_assignment(pool: &PgPool, id: i64, course: i64, now: NaiveDateTime) -> Result<bool, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course).await?;
    let result = sqlx::query(
        "UPDATE assignments SET workflow_state = 'published', updated_at = $3
         WHERE id = $1 AND context_type = 'Course' AND context_id = $2 AND workflow_state = 'deleted'",
    ).bind(scope.stored(id)?).bind(scope.stored(course)?).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(result.rows_affected() > 0)
}

pub async fn sync_page_assignment(pool: &PgPool, id: i64, title: &str, state: &str, now: NaiveDateTime) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE assignments SET title = $2, workflow_state = $3, submission_types = 'wiki_page', updated_at = $4
         WHERE id = $1 AND (title IS DISTINCT FROM $2 OR workflow_state <> $3 OR submission_types <> 'wiki_page')",
    ).bind(id).bind(title).bind(state).bind(now).execute(pool).await?;
    Ok(result.rows_affected() > 0)
}

/// The quiz `update_submittable` builds for a new `online_quiz` assignment.
pub struct NewQuiz<'a> {
    pub published: bool,
    pub course_id: i64,
    pub root_account_id: i64,
    pub assignment_id: i64,
    pub title: &'a str,
    pub description: Option<&'a str>,
    pub due_at: Option<crate::civil_date::WideTime>,
    pub unlock_at: Option<crate::civil_date::WideTime>,
    pub lock_at: Option<crate::civil_date::WideTime>,
    pub points_possible: Option<f64>,
    pub assignment_group_id: Option<i64>,
    pub now: NaiveDateTime,
}

/// `context.quizzes.build` saved (`set_defaults`: one attempt,
/// `keep_highest`, no questions), then `set_unpublished_question_count`.
pub async fn insert_quiz_for_assignment(pool: &PgPool, q: &NewQuiz<'_>) -> Result<i64, sqlx::Error> {
    let id: i64 = { let mut scope = crate::shards::WriteScope::for_parent(pool, q.course_id).await?; let __raw = sqlx::query_scalar(
        "INSERT INTO quizzes (title, description, points_possible, context_id, context_type, assignment_id, workflow_state, \
           allowed_attempts, scoring_policy, quiz_type, due_at, unlock_at, lock_at, created_at, updated_at, question_count, \
           assignment_group_id, root_account_id) \
         VALUES ($1, $2, $3, $4, 'Course', $5, 'unpublished', 1, 'keep_highest', 'assignment', $6, $7, $8, $9, $9, 0, $10, $11) \
         RETURNING id",
    )
    .bind(q.title)
    .bind(q.description)
    // generate_quiz_data counts the empty set of questions on first publish.
    .bind(if q.published { Some(0.0) } else { q.points_possible })
    .bind(scope.stored(q.course_id)?)
    .bind(scope.stored(q.assignment_id)?)
    .bind(q.due_at)
    .bind(q.unlock_at)
    .bind(q.lock_at)
    .bind(q.now)
    .bind(scope.stored_opt(q.assignment_group_id)?)
    .bind(scope.stored(q.root_account_id)?)
    .fetch_one(&mut *scope.tx)
    .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; __r };
    if q.published {
        let data = canvas_core::yaml::encode(&canvas_core::yaml::Value::Array(Vec::new()));
        set_quiz_publication(pool, id, Some(&data), q.now).await?;
    }
    set_unpublished_question_count(pool, id, 0).await?;
    Ok(id)
}

/// `ContextModule.where(id: ContentTag.where(content: assignment).not_deleted.select(:context_module_id))`:
/// Rails' statement, no `ORDER BY`.
pub async fn modules_tagging_assignment(pool: &PgPool, assignment_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM context_modules WHERE id IN (SELECT context_module_id FROM content_tags \
           WHERE content_id = $1 AND content_type = 'Assignment' AND workflow_state <> 'deleted')",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

/// `relock_progressions`' `update_all`: unlocked progressions (of `student_ids`,
/// when given) lock and go stale.
pub async fn lock_module_progressions(pool: &PgPool, module_id: i64, student_ids: Option<&[i64]>) -> Result<u64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, module_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE context_module_progressions SET workflow_state = 'locked', lock_version = lock_version + 1, current = FALSE \
         WHERE context_module_id = $1 AND workflow_state <> 'locked' AND ($2::bigint[] IS NULL OR user_id = ANY($2))",
    )
    .bind(scope.stored(module_id)?)
    .bind(student_ids)
    .execute(&mut *scope.tx)
    .await
    .map(|r| r.rows_affected())

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `acts_as_list scope: :assignment_group`'s `bottom_position` on the base class:
/// the group's highest position over every row, any type or state.
pub async fn acts_as_list_bottom(pool: &PgPool, assignment_group_id: i64) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar::<_, Option<i32>>("SELECT MAX(position) FROM assignments WHERE assignment_group_id = $1")
        .bind(assignment_group_id)
        .fetch_one(pool)
        .await
        .map(|p| p.unwrap_or(0))
}

/// Whether `user_id` is one of `course.participating_instructors`.
pub async fn is_participating_instructor(pool: &PgPool, course_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM enrollments WHERE course_id = $1 AND user_id = $2 \
           AND type IN ('TeacherEnrollment', 'TaEnrollment') AND workflow_state = 'active')",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `AbstractAssignment#graded_submissions_exist?` when changing moderation.
pub async fn moderation_grades_exist(pool: &PgPool, assignment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM submissions s WHERE s.assignment_id = $1
         AND ((s.workflow_state = 'graded' AND (s.score IS NOT NULL OR s.excused))
         OR (s.workflow_state <> 'deleted' AND s.submission_type IS NOT NULL AND EXISTS (
             SELECT 1 FROM moderated_grading_provisional_grades p
             WHERE p.submission_id = s.id AND p.score IS NOT NULL))))",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

/// `clear_moderated_grading_attributes`. Disabling does not unmute or change the posting policy.
pub async fn clear_moderation(pool: &PgPool, assignment_id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    let __res = {
    sqlx::query("UPDATE assignments SET moderated_grading = FALSE, grader_count = 0, final_grader_id = NULL,
                 graders_anonymous_to_graders = FALSE, grader_comments_visible_to_graders = TRUE,
                 grader_names_visible_to_final_grader = TRUE WHERE id = $1")
        .bind(scope.stored(assignment_id)?)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// The moderation columns a save turning moderated grading on writes.
pub async fn enable_moderated_grading(
    pool: &PgPool,
    assignment_id: i64,
    grader_count: i32,
    final_grader_id: Option<i64>,
    graders_anonymous_to_graders: bool,
    grader_comments_visible_to_graders: bool,
    grader_names_visible_to_final_grader: bool,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE assignments SET moderated_grading = TRUE, muted = CASE WHEN moderated_grading THEN muted ELSE TRUE END, grader_count = $2, final_grader_id = $3, \
           graders_anonymous_to_graders = $4, grader_comments_visible_to_graders = $5, grader_names_visible_to_final_grader = $6 \
         WHERE id = $1",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(grader_count)
    .bind(scope.stored_opt(final_grader_id)?)
    .bind(graders_anonymous_to_graders)
    .bind(grader_comments_visible_to_graders)
    .bind(grader_names_visible_to_final_grader)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `AbstractAssignment::AUDITABLE_ATTRIBUTES` of a row as a JSON object.
pub async fn auditable_attributes_json(pool: &PgPool, assignment_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT json_build_object('muted', muted, 'due_at', due_at, 'points_possible', points_possible, \
           'anonymous_grading', anonymous_grading, 'moderated_grading', moderated_grading, 'final_grader_id', final_grader_id, \
           'grader_count', grader_count, 'omit_from_final_grade', omit_from_final_grade, 'hide_in_gradebook', hide_in_gradebook, \
           'grader_names_visible_to_final_grader', grader_names_visible_to_final_grader, \
           'grader_comments_visible_to_graders', grader_comments_visible_to_graders, \
           'graders_anonymous_to_graders', graders_anonymous_to_graders, \
           'anonymous_instructor_annotations', anonymous_instructor_annotations)::text \
         FROM assignments WHERE id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// `create_audit_event!(event_type: :assignment_updated, payload:)`.
pub async fn insert_assignment_updated_event(
    pool: &PgPool,
    assignment_id: i64,
    user_id: Option<i64>,
    payload_json: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    let __res = {
    sqlx::query(
        "INSERT INTO anonymous_or_moderation_events (assignment_id, user_id, event_type, payload, created_at, updated_at) \
         VALUES ($1, $2, 'assignment_updated', $3::jsonb, $4, $4)",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(scope.stored_opt(user_id)?)
    .bind(payload_json)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `create_moderation_selections_for_assignment`: a selection for each student
/// with a live submission who has none.
pub async fn create_moderation_selections(pool: &PgPool, assignment_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    let __res = {
    sqlx::query(
        "INSERT INTO moderated_grading_selections (assignment_id, student_id, created_at, updated_at) \
         SELECT $1, s.user_id, $2, $2 FROM submissions s \
         WHERE s.assignment_id = $1 AND s.workflow_state <> 'deleted' \
           AND NOT EXISTS (SELECT 1 FROM moderated_grading_selections m WHERE m.assignment_id = $1 AND m.student_id = s.user_id) \
         ORDER BY s.user_id",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// One submission `assign_peer_reviews` pairs.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct PeerSubmission {
    pub id: i64,
    pub user_id: i64,
    pub group_id: Option<i64>,
    pub cached_due_date: Option<NaiveDateTime>,
}

/// `submissions.having_submission.for_user(students_with_visibility(context.students.not_fake_student))`
/// before the visibility and due-date filters.
pub async fn peer_review_submissions(pool: &PgPool, assignment_id: i64, course_id: i64) -> Result<Vec<PeerSubmission>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id, s.user_id, s.group_id, s.cached_due_date FROM submissions s \
         WHERE s.assignment_id = $1 AND s.workflow_state <> 'deleted' AND s.submission_type IS NOT NULL \
           AND s.user_id IN (SELECT e.user_id FROM enrollments e WHERE e.course_id = $2 AND e.type = 'StudentEnrollment' \
             AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')) \
         ORDER BY s.id",
    )
    .bind(assignment_id)
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// DiscussionTopic#child_topic_for and the active authors on each student’s
/// group topic. A child with no entries has no eligible candidates.
pub async fn peer_discussion_members(pool: &PgPool, assignment: i64) -> Result<Vec<(i64, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT m.user_id, e.user_id
         FROM discussion_topics t
         JOIN discussion_topics child ON child.root_topic_id = t.id AND child.context_type = 'Group'
         JOIN group_memberships m ON m.group_id = child.context_id AND m.workflow_state = 'accepted'
         LEFT JOIN discussion_entries e ON e.discussion_topic_id = child.id AND e.workflow_state = 'active'
         WHERE t.assignment_id = $1 AND t.root_topic_id IS NULL AND t.group_category_id IS NOT NULL",
    ).bind(assignment).fetch_all(pool).await
}

/// Existing requests among `submission_ids`: `(asset_id, assessor_asset_id)`.
pub async fn peer_review_pairs(pool: &PgPool, submission_ids: &[i64]) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT asset_id, assessor_asset_id FROM assessment_requests \
         WHERE asset_type = 'Submission' AND assessor_asset_type = 'Submission' \
           AND (asset_id = ANY($1) OR assessor_asset_id = ANY($1)) ORDER BY id",
    )
    .bind(submission_ids)
    .fetch_all(pool)
    .await
}

/// `user.short_name` for each id.
pub async fn user_short_names(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT id, short_name FROM users WHERE id = ANY($1)").bind(ids).fetch_all(pool).await
}

/// `AssessmentRequest`'s stream item (`on_create_send_to_streams { assessor }`):
/// the item and its assessor's instance (`workflow_state` nil), then the user touch.
pub async fn insert_assessment_request_stream_item(
    pool: &PgPool,
    request_id: i64,
    course_id: i64,
    assessor_id: i64,
    data_yaml: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let __res = {
    let item: i64 = sqlx::query_scalar(
        "INSERT INTO stream_items (data, created_at, updated_at, context_type, context_id, asset_type, asset_id) \
         VALUES ($1, $2, $2, 'Course', $3, 'AssessmentRequest', $4) RETURNING id",
    )
    .bind(data_yaml)
    .bind(now)
    .bind(scope.stored(course_id)?)
    .bind(scope.stored(request_id)?)
    .fetch_one(&mut *scope.tx)
    .await?;
    sqlx::query(
        "INSERT INTO stream_item_instances (stream_item_id, user_id, hidden, workflow_state, context_type, context_id) \
         VALUES ($1, $2, FALSE, NULL, 'Course', $3) ON CONFLICT DO NOTHING",
    )
    .bind(item)
    .bind(scope.stored(assessor_id)?)
    .bind(scope.stored(course_id)?)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query("UPDATE users SET updated_at = $2 WHERE id = $1")
        .bind(scope.stored(assessor_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `assign_peer_reviews`' closing `save`: the count and `peer_reviews_assigned`.
pub async fn mark_peer_reviews_assigned(pool: &PgPool, assignment_id: i64, count: i32, intra_group: bool, assigned: bool, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE assignments SET peer_review_count = $2, intra_group_peer_reviews = $3, peer_reviews_assigned = $5, updated_at = $4 \
         WHERE id = $1",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(count)
    .bind(intra_group)
    .bind(now)
    .bind(assigned)
    .execute(&mut *scope.tx)
    .await?;
    // `touch_assignment_group`, `touch_context`
    sqlx::query("UPDATE assignment_groups SET updated_at = $2 WHERE id = (SELECT assignment_group_id FROM assignments WHERE id = $1)")
        .bind(scope.stored(assignment_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    sqlx::query("UPDATE courses SET updated_at = $2 WHERE id = (SELECT context_id FROM assignments WHERE id = $1)")
        .bind(scope.stored(assignment_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// A checkpointed topic's parent assignment whose destroy cascades only through
/// its topic and `SubAssignment`s: `(topic_id, sub_ids)`, the subs in Rails'
/// `sub_assignments.destroy_all` order (no `ORDER BY`).
pub async fn checkpointed_topic_destroy_plan(pool: &PgPool, assignment_id: i64) -> Result<Option<(i64, Vec<i64>)>, sqlx::Error> {
    let topics: Vec<(i64, Option<String>, Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT id, type, root_topic_id, attachment_id FROM discussion_topics WHERE assignment_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await?;
    let [(topic_id, kind, root, att)] = topics.as_slice() else {
        return Ok(None);
    };
    if kind.as_deref().is_some_and(|k| k != "DiscussionTopic") || root.is_some() || att.is_some() {
        return Ok(None);
    }
    let subs: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM assignments WHERE parent_assignment_id = $1 AND workflow_state <> 'deleted' AND type = 'SubAssignment'",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await?;
    let others: bool = sqlx::query_scalar(
        "SELECT ( \
           EXISTS(SELECT 1 FROM quizzes WHERE assignment_id = ANY($1) AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM wiki_pages WHERE assignment_id = ANY($1) AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM content_tags WHERE content_type IN ('Assignment', 'SubAssignment') AND content_id = ANY($1) AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM content_tags WHERE context_type IN ('Assignment', 'SubAssignment') AND context_id = ANY($1) AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM content_tags WHERE content_type = 'DiscussionTopic' AND content_id = $2 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM assignments WHERE parent_assignment_id = $3 AND workflow_state <> 'deleted' AND type <> 'SubAssignment') \
           OR EXISTS(SELECT 1 FROM discussion_topics WHERE root_topic_id = $2 AND workflow_state <> 'deleted') \
         )",
    )
    .bind(subs.iter().copied().chain([assignment_id]).collect::<Vec<_>>())
    .bind(topic_id)
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    Ok((!others && !subs.is_empty()).then_some((*topic_id, subs)))
}

/// `parent_assignment.update!(has_sub_assignments: false)`.
pub async fn clear_has_sub_assignments(pool: &PgPool, assignment_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    let __res = {
    sqlx::query("UPDATE assignments SET has_sub_assignments = FALSE, updated_at = $2 WHERE id = $1")
        .bind(scope.stored(assignment_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    sqlx::query("UPDATE assignment_groups SET updated_at = $2 WHERE id = (SELECT assignment_group_id FROM assignments WHERE id = $1)")
        .bind(scope.stored(assignment_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `AbstractAssignment#destroy`'s smart alert cleanup.
pub async fn delete_destroyed_assignment_alerts(pool: &PgPool, assignment_id: i64) -> Result<(), sqlx::Error> {
    // Rails `ScheduledSmartAlert.where(...)` runs on `Shard.default` without `.shard(self)`.
    let ov_ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM assignment_overrides WHERE assignment_id = $1")
        .bind(assignment_id)
        .fetch_all(pool)
        .await?;
    let mut scope = crate::shards::WriteScope::for_shard(pool, 0).await?;
    sqlx::query(
        "DELETE FROM scheduled_smart_alerts WHERE (context_type = 'Assignment' AND context_id = $1) \
           OR (context_type = 'AssignmentOverride' AND context_id = ANY($2))",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(scope.stored_slice(&ov_ids)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `AbstractAssignment#destroy`'s save: `workflow_state` deleted and the group
/// touched (`touch_assignment_group`); overrides are left alone.
/// `points_possible` alone, for a save that writes the rest of the row next.
pub async fn set_points_possible_column(pool: &PgPool, assignment_id: i64, points: f64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query("UPDATE assignments SET points_possible = $1 WHERE id = $2")
        .bind(points)
        .bind(scope.stored(assignment_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn soft_delete_assignment_row(pool: &PgPool, assignment_id: i64, assignment_group_id: Option<i64>, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query("UPDATE assignments SET workflow_state = 'deleted', updated_at = $1 WHERE id = $2")
        .bind(now)
        .bind(scope.stored(assignment_id)?)
        .execute(&mut *scope.tx)
        .await?;
    if let Some(gid) = assignment_group_id {
        sqlx::query("UPDATE assignment_groups SET updated_at = $1 WHERE id = $2")
            .bind(now)
            .bind(gid)
            .execute(&mut *scope.tx)
            .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

/// AbstractAssignment stores the normalized settings of both providers in the same column.
pub async fn set_plagiarism(
    pool: &PgPool, id: i64, turnitin: Option<bool>, vericite: Option<bool>, settings: Option<&str>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE assignments SET turnitin_enabled = COALESCE($2, turnitin_enabled),
                 vericite_enabled = COALESCE($3, vericite_enabled), turnitin_settings = COALESCE($4, turnitin_settings)
                 WHERE id = $1")
        .bind(scope.stored(id)?).bind(turnitin).bind(vericite).bind(settings)
        .execute(&mut *scope.tx).await?;
    scope.tx.commit().await
}

/// AssignmentsApiController#duplicate reuses the failed blueprint copy's
/// migration IDs and child subscriptions. The failed assignment remains
/// available as history, with its migration ID cleared.
pub async fn retry_blueprint_copy(
    pool: &PgPool, failed: i64, copy: i64, migration: &str, now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE assignments SET migration_id = CASE WHEN id = $1 THEN NULL ELSE $3 END,
                 updated_at = $4 WHERE id IN ($1, $2)")
        .bind(failed).bind(copy).bind(migration).bind(now).execute(&mut *tx).await?;
    let tag = |id| sqlx::query_scalar::<_, i64>(
        "SELECT id FROM content_tags WHERE context_type = 'Assignment' AND context_id = $1 ORDER BY id LIMIT 1"
    ).bind(id);
    let old = tag(failed).fetch_optional(&mut *tx).await?;
    let new = tag(copy).fetch_optional(&mut *tx).await?;
    if let Some(id) = old {
        sqlx::query("UPDATE content_tags SET migration_id = NULL, updated_at = $2 WHERE id = $1 AND migration_id IS NOT NULL")
            .bind(id).bind(now).execute(&mut *tx).await?;
    }
    if let Some(id) = new {
        sqlx::query("UPDATE content_tags SET migration_id = $2, workflow_state = 'active', updated_at = $3 WHERE id = $1")
            .bind(id).bind(migration).bind(now).execute(&mut *tx).await?;
    }
    for (kind, src, dst) in [("ContentTag", old, new), ("Assignment", Some(failed), Some(copy))] {
        if let (Some(src), Some(dst)) = (src, dst) {
            sqlx::query(
                "INSERT INTO master_courses_child_content_tags
                 (child_subscription_id, content_type, content_id, downstream_changes, migration_id, root_account_id, created_at, updated_at)
                 SELECT child_subscription_id, content_type, $3, downstream_changes, migration_id, root_account_id, $4, $4
                 FROM master_courses_child_content_tags WHERE content_type = $1 AND content_id = $2 ORDER BY id LIMIT 1"
            ).bind(kind).bind(src).bind(dst).bind(now).execute(&mut *tx).await?;
        }
    }
    let moved = sqlx::query(
        "UPDATE content_tags t SET content_id = c.id, updated_at = $3,
           workflow_state = CASE WHEN src.workflow_state = 'published' THEN 'active' ELSE 'unpublished' END
         FROM assignments f JOIN assignments src ON src.id = f.duplicate_of_id
         JOIN assignments c ON c.duplicate_of_id = src.id
         WHERE f.id = $1 AND c.id = $2 AND t.context_type = 'Course' AND t.context_id = f.context_id
           AND t.content_type = 'Assignment' AND t.content_id = f.id AND t.tag_type = 'context_module'"
    ).bind(failed).bind(copy).bind(now).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(moved.rows_affected() > 0)
}

/// An early save for an asset processor or graded peer review put the copy
/// last. The controller moves it after the target before saving it again.
pub async fn position_assignment_copy(
    pool: &PgPool, id: i64, position: i32, course: i64, group: Option<i64>,
) -> Result<(), sqlx::Error> {
    if let Some(group) = group {
        sqlx::query("UPDATE assignments SET position = position + 1 WHERE assignment_group_id = $1 AND position >= $2 AND id <> $3")
            .bind(group).bind(position).bind(id).execute(pool).await?;
    }
    sqlx::query("UPDATE assignments SET position = $2, context_id = $3, assignment_group_id = $4 WHERE id = $1")
        .bind(id).bind(position).bind(course).bind(group).execute(pool).await?;
    Ok(())
}

/// WikiPage retains old_assignment_id for restores.
pub async fn unlink_page_assignment(
    conn: &mut sqlx::PgConnection, id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE wiki_pages SET assignment_id = NULL WHERE id = $1")
        .bind(id).execute(conn).await?;
    Ok(())
}

pub async fn remove_module_links(
    conn: &mut sqlx::PgConnection, kind: &str, id: i64, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let modules = crate::modules_rows::sync_content_tags_workflow_state_conn(conn, kind, id, 0, "deleted", now).await?;
    crate::modules_rows::touch_context_modules_conn(conn, &modules, now).await
}

/// DiscussionTopic#unlink! visits group copies too. Topics with entries survive.
pub async fn unlink_topics(
    pool: &PgPool, root_id: i64, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_id).await?;
    let topics: Vec<(i64, bool)> = sqlx::query_as(
        "SELECT t.id, EXISTS (SELECT 1 FROM discussion_entries e WHERE e.discussion_topic_id = t.id)
         FROM discussion_topics t WHERE t.id = $1 OR t.root_topic_id = $1 FOR UPDATE"
    ).bind(scope.stored(root_id)?).fetch_all(&mut *scope.tx).await?;
    for &(id, keep) in &topics {
        sqlx::query(
            "UPDATE discussion_topics SET assignment_id = NULL, updated_at = $2,
             workflow_state = CASE WHEN $3 THEN workflow_state ELSE 'deleted' END,
             deleted_at = CASE WHEN $3 THEN deleted_at ELSE $2 END WHERE id = $1"
        ).bind(id).bind(now).bind(keep).execute(&mut *scope.tx).await?;
        if !keep {
            remove_module_links(&mut scope.tx, "DiscussionTopic", id, now).await?;
        }
    }
    scope.tx.commit().await?;
    for (id, keep) in topics {
        if !keep {
            crate::discussions_store::delete_topic_stream_items(pool, id).await?;
        }
    }
    Ok(())
}

/// Quizzes::Quiz#unlink! discards only empty drafts.
pub async fn unlink_quiz(
    pool: &PgPool, id: i64, destroy: bool, draft_points: Option<f64>, count: i32, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query(
        "UPDATE quizzes SET assignment_id = NULL, updated_at = $2,
         workflow_state = CASE WHEN $3 THEN 'deleted' ELSE workflow_state END,
         deleted_at = CASE WHEN $3 THEN $2 ELSE deleted_at END,
         points_possible = COALESCE($4, points_possible), unpublished_question_count = $5 WHERE id = $1"
    ).bind(scope.stored(id)?).bind(now).bind(destroy).bind(draft_points).bind(count).execute(&mut *scope.tx).await?;
    if destroy {
        remove_module_links(&mut scope.tx, "Quizzes::Quiz", id, now).await?;
    }
    scope.tx.commit().await?;
    Ok(())
}
