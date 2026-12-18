//! Database queries and writes for the `assignments` route group:
//! assignment groups, assignments CRUD, assignment overrides, assignment
//! extensions, and learning object dates (`date_details`).

use chrono::{NaiveDate, NaiveDateTime};
use sqlx::{FromRow, PgPool};

use crate::serializer_assignment_rows::{AssignmentGroup, AssignmentOverride};

fn returned_group(
    scope: &crate::shards::WriteScope,
    mut g: AssignmentGroup,
) -> Result<AssignmentGroup, sqlx::Error> {
    g.id = scope.returned(g.id)?;
    g.context_id = scope.returned(g.context_id)?;
    Ok(g)
}

fn returned_override(
    scope: &crate::shards::WriteScope,
    mut ov: AssignmentOverride,
) -> Result<AssignmentOverride, sqlx::Error> {
    ov.id = scope.returned(ov.id)?;
    ov.assignment_id = scope.returned_opt(ov.assignment_id)?;
    ov.quiz_id = scope.returned_opt(ov.quiz_id)?;
    ov.context_module_id = scope.returned_opt(ov.context_module_id)?;
    ov.discussion_topic_id = scope.returned_opt(ov.discussion_topic_id)?;
    ov.wiki_page_id = scope.returned_opt(ov.wiki_page_id)?;
    ov.attachment_id = scope.returned_opt(ov.attachment_id)?;
    ov.parent_override_id = scope.returned_opt(ov.parent_override_id)?;
    ov.set_id = scope.returned_opt(ov.set_id)?;
    Ok(ov)
}

/// Extra course columns (`time_zone`, `enrollment_term_id`) not on `serializer_rows::Course`.
#[derive(Debug, Clone, FromRow)]
pub struct CourseWriteMeta {
    pub time_zone: Option<String>,
    pub enrollment_term_id: Option<i64>,
    pub workflow_state: String,
}

/// `BroadcastPolicies::AssignmentPolicy#should_dispatch_assignment_created?` on a create:
/// a published assignment in an available course, when the notification exists (a
/// concluded course sends nothing either; callers treat that as possible).
pub async fn assignment_created_may_dispatch(
    pool: &PgPool,
    course: &CourseWriteMeta,
    published: bool,
) -> Result<bool, sqlx::Error> {
    if !published || course.workflow_state != "available" {
        return Ok(false);
    }
    crate::groups_collab_store::notification_exists(pool, "Assignment Created").await
}

pub async fn course_write_meta(
    pool: &PgPool,
    course_id: i64,
) -> Result<CourseWriteMeta, sqlx::Error> {
    sqlx::query_as("SELECT time_zone, enrollment_term_id, workflow_state FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_one(pool)
        .await
}

/// Look up an active assignment group in a course.
pub async fn find_active_assignment_group(
    pool: &PgPool,
    course_id: i64,
    group_id: i64,
) -> Result<Option<AssignmentGroup>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, position, group_weight, sis_source_id, integration_data, rules, \
                context_id, context_type, workflow_state \
         FROM assignment_groups \
         WHERE id = $1 AND context_id = $2 AND context_type = 'Course' AND workflow_state <> 'deleted'",
    )
    .bind(group_id)
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// Look up any (even deleted) assignment group in a course (for web controller / fallback checks).
pub async fn group_active_assignment_count(
    pool: &PgPool,
    course_id: i64,
    group_id: i64,
) -> Result<i64, sqlx::Error> {
    let (count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM assignments \
         WHERE context_id = $1 AND context_type = 'Course' AND type = 'Assignment' \
           AND assignment_group_id = $2 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(group_id)
    .fetch_one(pool)
    .await?;
    Ok(count)
}

/// Whether the course has any student enrollment that `recompute_student_scores` would touch.
pub async fn course_has_student_enrollments(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM enrollments \
           WHERE course_id = $1 \
             AND type IN ('StudentEnrollment', 'StudentViewEnrollment') \
             AND workflow_state NOT IN ('deleted', 'rejected') \
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Whether the course has any grading periods configured (course-level or term-level).
pub async fn course_has_grading_periods(
    pool: &PgPool,
    course_id: i64,
    enrollment_term_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM grading_periods gp \
           JOIN grading_period_groups gpg ON gpg.id = gp.grading_period_group_id \
           WHERE gp.workflow_state <> 'deleted' AND gpg.workflow_state <> 'deleted' \
             AND (gpg.course_id = $1 OR ( \
               $2::bigint IS NOT NULL AND gpg.id = ( \
                 SELECT grading_period_group_id FROM enrollment_terms WHERE id = $2 \
               ) \
             )) \
         )",
    )
    .bind(course_id)
    .bind(enrollment_term_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Whether an object is child content of a blueprint/master course.
pub async fn is_master_course_child_content(
    pool: &PgPool,
    content_type: &str,
    content_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM master_courses_child_content_tags \
           WHERE content_type = $1 AND content_id = $2 \
         )",
    )
    .bind(content_type)
    .bind(content_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Master course restrictions YAML looked up by `migration_id`, matching
/// `MasterCourses::Restrictor#find_child_content_restrictions`:
/// `MasterCourses::MasterContentTag.where(migration_id:).pick(:restrictions)`.
pub async fn master_course_restrictions_by_migration_id(
    pool: &PgPool,
    migration_id: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT restrictions FROM master_courses_master_content_tags \
         WHERE migration_id = $1 LIMIT 1",
    )
    .bind(migration_id)
    .fetch_optional(pool)
    .await
    .map(Option::flatten)
}

/// Master course child content tag restrictions YAML (if child content).
/// Joins through `master_courses_child_subscriptions` to `master_courses_master_content_tags`.
pub async fn master_course_child_restrictions_raw(
    pool: &PgPool,
    content_type: &str,
    content_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT COALESCE(mct.restrictions, mt.default_restrictions) \
         FROM master_courses_child_content_tags cct \
         JOIN master_courses_child_subscriptions cs ON cs.id = cct.child_subscription_id \
         JOIN master_courses_master_templates mt ON mt.id = cs.master_template_id \
         LEFT JOIN master_courses_master_content_tags mct \
           ON mct.master_template_id = cs.master_template_id \
          AND mct.migration_id = cct.migration_id \
          AND mct.content_type = cct.content_type \
         WHERE cct.content_type = $1 AND cct.content_id = $2 LIMIT 1",
    )
    .bind(content_type)
    .bind(content_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(|(r,)| r))
}

/// Next `position` for a new assignment group in a course (`acts_as_list` bottom).
pub async fn next_assignment_group_position(
    pool: &PgPool,
    course_id: i64,
) -> Result<i32, sqlx::Error> {
    let (max_pos,): (Option<i32>,) = sqlx::query_as(
        "SELECT MAX(position) FROM assignment_groups \
         WHERE context_id = $1 AND context_type = 'Course' AND workflow_state = 'available'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    Ok(max_pos.unwrap_or(0) + 1)
}

pub struct NewAssignmentGroup<'a> {
    pub course_id: i64,
    pub root_account_id: Option<i64>,
    pub name: &'a str,
    pub default_assignment_name: &'a str,
    pub position: i32,
    pub group_weight: f64,
    pub rules: Option<&'a str>,
    pub sis_source_id: Option<&'a str>,
    pub integration_data: Option<&'a str>,
    pub now: NaiveDateTime,
}

/// Insert a new active assignment group and touch `courses.updated_at`.
pub async fn create_assignment_group(
    pool: &PgPool,
    input: &NewAssignmentGroup<'_>,
) -> Result<AssignmentGroup, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, input.course_id).await?;
    let local_course = scope.stored(input.course_id)?;
    let context_code = format!("course_{local_course}");
    let group: AssignmentGroup = sqlx::query_as(
        "INSERT INTO assignment_groups ( \
           name, default_assignment_name, position, group_weight, rules, \
           sis_source_id, integration_data, context_id, context_type, context_code, \
           root_account_id, workflow_state, created_at, updated_at \
         ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'Course', $9, $10, 'available', $11, $11) \
         RETURNING id, name, position, group_weight, sis_source_id, integration_data, rules, \
                   context_id, context_type, workflow_state",
    )
    .bind(input.name)
    .bind(input.default_assignment_name)
    .bind(input.position)
    .bind(input.group_weight)
    .bind(input.rules)
    .bind(input.sis_source_id)
    .bind(input.integration_data)
    .bind(local_course)
    .bind(&context_code)
    .bind(scope.stored_opt(input.root_account_id)?)
    .bind(input.now)
    .fetch_one(&mut *scope.tx)
    .await?;

    sqlx::query("UPDATE courses SET updated_at = $1 WHERE id = $2")
        .bind(input.now)
        .bind(local_course)
        .execute(&mut *scope.tx)
        .await?;

    let group = returned_group(&scope, group)?;
    scope.tx.commit().await?;
    Ok(group)
}

pub struct UpdateAssignmentGroup<'a> {
    pub id: i64,
    pub course_id: i64,
    pub name: &'a str,
    pub default_assignment_name: &'a str,
    pub position: Option<i32>,
    pub group_weight: f64,
    pub rules: Option<&'a str>,
    pub sis_source_id: Option<&'a str>,
    pub integration_data: Option<&'a str>,
    pub now: NaiveDateTime,
}

/// Update an existing assignment group and touch `courses.updated_at`.
pub async fn update_assignment_group(
    pool: &PgPool,
    input: &UpdateAssignmentGroup<'_>,
) -> Result<AssignmentGroup, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, input.course_id).await?;
    let group: AssignmentGroup = sqlx::query_as(
        "UPDATE assignment_groups SET \
           name = $1, default_assignment_name = $2, position = $3, group_weight = $4, \
           rules = $5, sis_source_id = $6, integration_data = $7, updated_at = $8 \
         WHERE id = $9 \
         RETURNING id, name, position, group_weight, sis_source_id, integration_data, rules, \
                   context_id, context_type, workflow_state",
    )
    .bind(input.name)
    .bind(input.default_assignment_name)
    .bind(input.position)
    .bind(input.group_weight)
    .bind(input.rules)
    .bind(input.sis_source_id)
    .bind(input.integration_data)
    .bind(input.now)
    .bind(scope.stored(input.id)?)
    .fetch_one(&mut *scope.tx)
    .await?;

    sqlx::query("UPDATE courses SET updated_at = $1 WHERE id = $2")
        .bind(input.now)
        .bind(scope.stored(input.course_id)?)
        .execute(&mut *scope.tx)
        .await?;

    let group = returned_group(&scope, group)?;
    scope.tx.commit().await?;
    Ok(group)
}

/// `AssignmentGroup#move_assignments_to`: the group's active assignments go
/// to the end of the target group, which is touched.
pub async fn move_group_assignments(
    pool: &PgPool,
    course_id: i64,
    from_group_id: i64,
    target_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let local_course = scope.stored(course_id)?;
    let local_from = scope.stored(from_group_id)?;
    let local_target = scope.stored(target_id)?;
    let mut order: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM assignments \
         WHERE context_id = $1 AND context_type = 'Course' AND type = 'Assignment' \
           AND assignment_group_id = $2 AND workflow_state <> 'deleted' \
         ORDER BY position NULLS LAST, due_at NULLS LAST, title NULLS LAST, id",
    )
    .bind(local_course)
    .bind(local_target)
    .fetch_all(&mut *scope.tx)
    .await?;

    let moved: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM assignments \
         WHERE context_id = $1 AND context_type = 'Course' AND type = 'Assignment' \
           AND assignment_group_id = $2 AND workflow_state <> 'deleted' \
         ORDER BY position NULLS LAST, due_at NULLS LAST, title NULLS LAST, id",
    )
    .bind(local_course)
    .bind(local_from)
    .fetch_all(&mut *scope.tx)
    .await?;

    if scope.active_shard() != 0 {
        // Rails runs this under the login shard: `update_all` and
        // `update_order` get login-relative ids, which Switchman writes raw.
        if !moved.is_empty() {
            sqlx::query("UPDATE assignments SET assignment_group_id = $1, updated_at = $2 WHERE id = ANY($3)")
                .bind(target_id)
                .bind(now)
                .bind(&moved)
                .execute(&mut *scope.tx)
                .await?;
            order.extend(moved);
        }
        remote_update_order(&mut scope.tx, &order).await?;
        sqlx::query("UPDATE assignment_groups SET updated_at = $1 WHERE id = $2")
            .bind(now)
            .bind(local_target)
            .execute(&mut *scope.tx)
            .await?;
        scope.tx.commit().await?;
        return Ok(());
    }

    if !moved.is_empty() {
        sqlx::query(
            "UPDATE assignments SET assignment_group_id = $1, updated_at = $2 \
             WHERE id = ANY($3)",
        )
        .bind(local_target)
        .bind(now)
        .bind(&moved)
        .execute(&mut *scope.tx)
        .await?;
        order.extend(moved);
    }

    for (idx, aid) in order.iter().enumerate() {
        sqlx::query("UPDATE assignments SET position = $1 WHERE id = $2")
            .bind((idx + 1) as i32)
            .bind(*aid)
            .execute(&mut *scope.tx)
            .await?;
    }

    sqlx::query("UPDATE assignment_groups SET updated_at = $1 WHERE id = $2")
        .bind(now)
        .bind(local_target)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// acts_as_list `update_order(ids)` on a remote shard with login-relative
/// ids: no `WHEN id=` arm matches a stored id, so only the shift arms for
/// the list rows' positions apply. The list is the first record's group.
async fn remote_update_order(tx: &mut sqlx::Transaction<'static, sqlx::Postgres>, local_ids: &[i64]) -> Result<(), sqlx::Error> {
    let Some(&first) = local_ids.iter().min() else { return Ok(()) };
    let group: Option<i64> = sqlx::query_scalar("SELECT assignment_group_id FROM assignments WHERE id = $1")
        .bind(first)
        .fetch_one(&mut **tx)
        .await?;
    let positions: Vec<Option<i32>> = sqlx::query_scalar(
        "SELECT position FROM assignments WHERE assignment_group_id IS NOT DISTINCT FROM $1 AND id = ANY($2) \
         ORDER BY position ASC, id ASC",
    )
    .bind(group)
    .bind(local_ids)
    .fetch_all(&mut **tx)
    .await?;
    let n = positions.len();
    let arms: Vec<String> = positions
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.map(|p| format!("WHEN position<={p} THEN position+{}", n - i)))
        .collect();
    if arms.is_empty() {
        return Ok(());
    }
    sqlx::query(&format!(
        "UPDATE assignments SET position = CASE {} ELSE position END WHERE assignment_group_id IS NOT DISTINCT FROM $1",
        arms.join(" ")
    ))
    .bind(group)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// `AssignmentGroup#destroy`: soft-deletes the group and its scores, closes the
/// position gap, and `touch_context` touches the course.
pub async fn destroy_assignment_group(
    pool: &PgPool,
    course_id: i64,
    from_group_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    // Rails' `destroy_scores` and the position shift query the login shard
    // with the group's login-relative ids: on a remote shard they match nothing.
    let remote = scope.active_shard() != 0;
    // Soft-delete active scores for this assignment group (matches `AssignmentGroup#destroy_scores`).
    if !remote {
        sqlx::query(
            "UPDATE scores SET workflow_state = 'deleted', updated_at = $1 \
             WHERE assignment_group_id = $2 AND workflow_state = 'active' \
               AND enrollment_id IN ( \
                 SELECT id FROM enrollments \
                 WHERE course_id = $3 \
                   AND type IN ('StudentEnrollment', 'StudentViewEnrollment') \
                   AND workflow_state <> 'completed' \
               )",
        )
        .bind(now)
        .bind(scope.stored(from_group_id)?)
        .bind(scope.stored(course_id)?)
        .execute(&mut *scope.tx)
        .await?;
    }

    let deleted_pos: Option<i32> = sqlx::query_scalar(
        "UPDATE assignment_groups SET workflow_state = 'deleted', updated_at = $1 \
         WHERE id = $2 RETURNING position",
    )
    .bind(now)
    .bind(scope.stored(from_group_id)?)
    .fetch_optional(&mut *scope.tx)
    .await?
    .flatten()
    .filter(|_| !remote);

    if let Some(pos) = deleted_pos {
        sqlx::query(
            "UPDATE assignment_groups SET position = position - 1 \
             WHERE context_id = $1 AND context_type = 'Course' \
               AND workflow_state = 'available' AND position > $2",
        )
        .bind(scope.stored(course_id)?)
        .bind(pos)
        .execute(&mut *scope.tx)
        .await?;
    }

    sqlx::query("UPDATE courses SET updated_at = $1 WHERE id = $2")
        .bind(now)
        .bind(scope.stored(course_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Reorder assignment groups in a course matching `acts_as_list#update_order(ids)`
/// (scope: `context: course, workflow_state: "available"`), then return all group IDs
/// ordered by `(position, id)` like `@context.assignment_groups.pluck(:id)`.
pub async fn reorder_assignment_groups(
    pool: &PgPool,
    course_id: i64,
    order: &[i64],
    _now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let local_course = scope.stored(course_id)?;
    let mut done_ids: Vec<i64> = Vec::new();
    for &id in order {
        if id > 0 {
            let lid = scope.stored(id)?;
            if !done_ids.contains(&lid) {
                done_ids.push(lid);
            }
        }
    }
    if !done_ids.is_empty() {
        let rows: Vec<(i64, Option<i32>)> = sqlx::query_as(
            "SELECT id, position FROM assignment_groups \
             WHERE context_id = $1 AND context_type = 'Course' AND workflow_state = 'available' \
             ORDER BY position NULLS LAST, id",
        )
        .bind(local_course)
        .fetch_all(&mut *scope.tx)
        .await?;

        let moving_positions: Vec<Option<i32>> = rows
            .iter()
            .filter(|(id, _)| done_ids.contains(id))
            .map(|(_, pos)| *pos)
            .collect();

        for (id, cur_pos) in &rows {
            let new_pos = if let Some(idx) = done_ids.iter().position(|&d| d == *id) {
                Some((idx + 1) as i32)
            } else if let Some(p) = *cur_pos {
                let mut shifted = p;
                for (i, mp) in moving_positions.iter().enumerate() {
                    if let Some(mpos) = *mp {
                        if p <= mpos {
                            shifted = p + (moving_positions.len() - i) as i32;
                            break;
                        }
                    }
                }
                Some(shifted)
            } else {
                None
            };
            if new_pos != *cur_pos {
                sqlx::query("UPDATE assignment_groups SET position = $1 WHERE id = $2")
                    .bind(new_pos)
                    .bind(*id)
                    .execute(&mut *scope.tx)
                    .await?;
            }
        }
    }
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM assignment_groups \
         WHERE context_id = $1 AND context_type = 'Course' \
         ORDER BY position",
    )
    .bind(local_course)
    .fetch_all(&mut *scope.tx)
    .await?;
    let ids = scope.returned_slice(ids)?;
    scope.tx.commit().await?;
    Ok(ids)
}

// ---------------------------------------------------------------------------
// Assignments CRUD + helpers
// ---------------------------------------------------------------------------

/// Find an active assignment's ID in a course (`@context.active_assignments.find`).
pub async fn find_active_assignment_id(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM assignments \
         WHERE id = $1 AND context_id = $2 AND context_type = 'Course' \
           AND type = 'Assignment' AND workflow_state <> 'deleted'",
    )
    .bind(assignment_id)
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// Active assignment summary for write validation & lifecycle checks.
#[derive(Debug, Clone, FromRow)]
pub struct AssignmentWriteMeta {
    pub id: i64,
    pub context_id: i64,
    pub root_account_id: Option<i64>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub assignment_group_id: Option<i64>,
    pub points_possible: Option<f64>,
    pub grading_type: Option<String>,
    pub grading_standard_id: Option<i64>,
    pub submission_types: Option<String>,
    pub workflow_state: String,
    pub position: Option<i32>,
    pub due_at: Option<crate::civil_date::WideTime>,
    pub unlock_at: Option<crate::civil_date::WideTime>,
    pub lock_at: Option<crate::civil_date::WideTime>,
    pub all_day: bool,
    pub all_day_date: Option<crate::civil_date::CivilDate>,
    pub only_visible_to_overrides: bool,
    pub omit_from_final_grade: bool,
    pub hide_in_gradebook: bool,
    pub post_to_sis: bool,
    pub peer_reviews: bool,
    pub automatic_peer_reviews: bool,
    pub peer_review_count: Option<i32>,
    pub peer_reviews_due_at: Option<crate::civil_date::WideTime>,
    pub peer_reviews_assigned: bool,
    pub intra_group_peer_reviews: bool,
    pub anonymous_peer_reviews: bool,
    pub peer_review_submission_required: bool,
    pub peer_review_across_sections: bool,
    pub group_category_id: Option<i64>,
    pub grade_group_students_individually: bool,
    pub moderated_grading: bool,
    pub anonymous_grading: bool,
    pub grader_count: Option<i32>,
    pub final_grader_id: Option<i64>,
    pub grader_section_id: Option<i64>,
    pub grader_comments_visible_to_graders: bool,
    pub graders_anonymous_to_graders: bool,
    pub grader_names_visible_to_final_grader: bool,
    pub allowed_attempts: Option<i32>,
    pub allowed_extensions: Option<String>,
    pub important_dates: bool,
    pub sis_source_id: Option<String>,
    pub integration_id: Option<String>,
    pub integration_data: Option<String>,
    pub annotatable_attachment_id: Option<i64>,
    pub has_sub_assignments: bool,
    pub version_number: Option<i32>,
    pub muted: bool,
    pub created_at: Option<NaiveDateTime>,
    pub migration_id: Option<String>,
}

pub async fn find_active_assignment_meta(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
) -> Result<Option<AssignmentWriteMeta>, sqlx::Error> {
    assignment_meta(pool, course_id, assignment_id, false).await
}

/// An AGS line item's belongs_to association can still point at a deleted assignment.
pub async fn assignment_meta(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    include_deleted: bool,
) -> Result<Option<AssignmentWriteMeta>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, root_account_id, title, description, assignment_group_id, \
           points_possible, grading_type, grading_standard_id, submission_types, workflow_state, \
           position, due_at, unlock_at, lock_at, all_day, all_day_date, \
           only_visible_to_overrides, omit_from_final_grade, hide_in_gradebook, post_to_sis, \
           peer_reviews, automatic_peer_reviews, peer_review_count, peer_reviews_due_at, \
           peer_reviews_assigned, intra_group_peer_reviews, anonymous_peer_reviews, \
           peer_review_submission_required, peer_review_across_sections, group_category_id, \
           grade_group_students_individually, moderated_grading, anonymous_grading, \
           grader_count, final_grader_id, grader_section_id, grader_comments_visible_to_graders, \
           graders_anonymous_to_graders, grader_names_visible_to_final_grader, \
           allowed_attempts, allowed_extensions, important_dates, sis_source_id, \
           integration_id, integration_data, annotatable_attachment_id, has_sub_assignments, \
           (SELECT COALESCE(MAX(number), 0)::int FROM versions \
            WHERE versionable_type = 'Assignment' AND versionable_id = assignments.id) AS version_number, \
           muted, created_at, migration_id \
         FROM assignments \
         WHERE id = $1 AND context_id = $2 AND context_type = 'Course' \
           AND type = 'Assignment' AND ($3 OR workflow_state <> 'deleted')",
    )
    .bind(assignment_id)
    .bind(course_id)
    .bind(include_deleted)
    .fetch_optional(pool)
    .await
}

/// Whether the assignment belongs to any active context module (relevant for `context_module_action(:read)`).
pub async fn assignment_in_any_context_module(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM content_tags \
           WHERE content_type = 'Assignment' AND content_id = $1 \
             AND tag_type = 'context_module' AND workflow_state <> 'deleted' \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// `DatesOverridable#visible_to_everyone` for an assignment: a Course
/// override, or not `only_visible_to_overrides` and some module of
/// `assignment_context_modules` (its quiz's, topic's or page's when it has
/// one) without an active override, or no module at all.
pub async fn assignment_visible_to_everyone(pool: &PgPool, assignment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "WITH a AS (SELECT id, only_visible_to_overrides FROM assignments WHERE id = $1), \
         owner AS ( \
           SELECT ctype, cid FROM ( \
             (SELECT 1 AS pri, 'Quizzes::Quiz'::text AS ctype, q.id AS cid FROM quizzes q WHERE q.assignment_id = $1 ORDER BY q.id LIMIT 1) \
             UNION ALL (SELECT 2, 'DiscussionTopic', t.id FROM discussion_topics t \
               WHERE t.assignment_id = $1 AND t.root_topic_id IS NULL ORDER BY t.created_at, t.id LIMIT 1) \
             UNION ALL (SELECT 3, 'WikiPage', w.id FROM wiki_pages w WHERE w.assignment_id = $1 ORDER BY w.id LIMIT 1) \
             UNION ALL SELECT 4, 'Assignment', $1::bigint \
           ) o ORDER BY pri LIMIT 1 \
         ), \
         mods AS ( \
           SELECT DISTINCT cm.id FROM content_tags ct \
           JOIN context_modules cm ON cm.id = ct.context_module_id AND cm.workflow_state <> 'deleted' \
           CROSS JOIN owner \
           WHERE ct.tag_type = 'context_module' AND ct.workflow_state <> 'deleted' \
             AND ct.content_type = owner.ctype AND ct.content_id = owner.cid \
         ) \
         SELECT EXISTS (SELECT 1 FROM assignment_overrides ao \
                        WHERE ao.assignment_id = $1 AND ao.workflow_state = 'active' AND ao.set_type = 'Course') \
           OR (NOT (SELECT only_visible_to_overrides FROM a) \
               AND (NOT EXISTS (SELECT 1 FROM mods) \
                    OR EXISTS (SELECT 1 FROM mods WHERE NOT EXISTS ( \
                      SELECT 1 FROM assignment_overrides ao \
                      WHERE ao.context_module_id = mods.id AND ao.workflow_state = 'active'))))",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

/// Whether the assignment has any graded submissions (`@assignment.submissions.graded.exists?`).
pub async fn assignment_has_graded_submissions(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM submissions \
           WHERE assignment_id = $1 AND workflow_state = 'graded' \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// `submissions.graded` (`submissions` is the active ones), in `find_each`'s id order.
pub async fn assignment_graded_submission_ids(pool: &PgPool, assignment_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM submissions \
         WHERE assignment_id = $1 AND workflow_state <> 'deleted' \
           AND ((score IS NOT NULL AND workflow_state = 'graded') OR excused = true) \
         ORDER BY id",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

/// Whether the assignment has any active submissions at all.
pub async fn assignment_has_any_submissions(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM submissions \
           WHERE assignment_id = $1 AND workflow_state <> 'deleted' \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Whether the assignment has any linked quiz, discussion_topic, wiki_page, or external_tool_tag.
pub async fn assignment_has_submittables_or_tags(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT ( \
           EXISTS(SELECT 1 FROM quizzes WHERE assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM discussion_topics WHERE assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM wiki_pages WHERE assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM content_tags WHERE content_type = 'Assignment' AND content_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM content_tags WHERE context_type = 'Assignment' AND context_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM assignments WHERE parent_assignment_id = $1 AND workflow_state <> 'deleted') \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// `assignment_has_submittables_or_tags` with its own quiz left out: what a
/// quiz's `assignment.destroy` would also have to cascade through.
pub async fn assignment_has_links_besides_quiz(
    pool: &PgPool,
    assignment_id: i64,
    quiz_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT ( \
           EXISTS(SELECT 1 FROM quizzes WHERE assignment_id = $1 AND id <> $2 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM discussion_topics WHERE assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM wiki_pages WHERE assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM content_tags WHERE content_type = 'Assignment' AND content_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM content_tags WHERE context_type = 'Assignment' AND context_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM assignments WHERE parent_assignment_id = $1 AND workflow_state <> 'deleted') \
         )",
    )
    .bind(assignment_id)
    .bind(quiz_id)
    .fetch_one(pool)
    .await
}

/// Whether `notifications` table has any broadcast notifications enabled that might fire.
pub async fn any_notifications_exist(pool: &PgPool) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as("SELECT EXISTS(SELECT 1 FROM notifications)")
        .fetch_one(pool)
        .await?;
    Ok(exists)
}

/// Find the first active assignment group for a course, or create the default `"Assignments"` group.
// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn ensure_default_assignment_group(
    pool: &PgPool,
    course_id: i64,
    root_account_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<AssignmentGroup, sqlx::Error> {
    ensure_default_assignment_group_named(pool, course_id, root_account_id, now, "Assignments", "Assignment").await
}

/// [`ensure_default_assignment_group`] with the group's translated name and
/// `default_assignment_name` (the name itself outside English).
// write-safety: a lazy find-or-create; Rails' rerun finds the row
pub async fn ensure_default_assignment_group_named(
    pool: &PgPool,
    course_id: i64,
    root_account_id: Option<i64>,
    now: NaiveDateTime,
    name: &str,
    default_assignment_name: &str,
) -> Result<AssignmentGroup, sqlx::Error> {
    let existing: Option<AssignmentGroup> = sqlx::query_as(
        "SELECT id, name, position, group_weight, sis_source_id, integration_data, rules, \
                context_id, context_type, workflow_state \
         FROM assignment_groups \
         WHERE context_id = $1 AND context_type = 'Course' AND workflow_state <> 'deleted' \
         ORDER BY position NULLS LAST, id LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    if let Some(g) = existing {
        return Ok(g);
    }
    create_assignment_group(
        pool,
        &NewAssignmentGroup {
            course_id,
            root_account_id,
            name,
            default_assignment_name,
            position: 1,
            group_weight: 0.0,
            rules: None,
            sis_source_id: None,
            integration_data: None,
            now,
        },
    )
    .await
}

pub async fn next_assignment_position(
    pool: &PgPool,
    assignment_group_id: i64,
) -> Result<i32, sqlx::Error> {
    let (max_pos,): (Option<i32>,) = sqlx::query_as(
        "SELECT MAX(position) FROM assignments \
         WHERE assignment_group_id = $1 AND type = 'Assignment' AND workflow_state <> 'deleted'",
    )
    .bind(assignment_group_id)
    .fetch_one(pool)
    .await?;
    Ok(max_pos.unwrap_or(0) + 1)
}

/// Whether a `group_category_id` belongs to this course and is not deleted.
pub async fn course_group_category_exists(
    pool: &PgPool,
    course_id: i64,
    group_category_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM group_categories \
           WHERE id = $1 AND context_type = 'Course' AND context_id = $2 AND deleted_at IS NULL \
         )",
    )
    .bind(group_category_id)
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Whether a `grading_standard_id` is available to the course (course or its account chain).
pub async fn find_grading_standard_for_course(
    pool: &PgPool,
    course_id: i64,
    account_chain_ids: &[i64],
    standard_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM grading_standards \
           WHERE id = $1 AND workflow_state <> 'deleted' \
             AND ((context_type = 'Course' AND context_id = $2) \
                  OR (context_type = 'Account' AND context_id = ANY($3))) \
         )",
    )
    .bind(standard_id)
    .bind(course_id)
    .bind(account_chain_ids)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

pub struct NewAssignmentRow<'a, G = i64, P = i32> {
    pub course_id: i64,
    pub root_account_id: Option<i64>,
    pub assignment_group_id: G,
    pub title: &'a str,
    pub description: Option<&'a str>,
    pub position: P,
    pub points_possible: Option<f64>,
    pub grading_type: &'a str,
    pub grading_standard_id: Option<i64>,
    pub submission_types: &'a str,
    pub workflow_state: &'a str,
    pub due_at: Option<crate::civil_date::WideTime>,
    pub unlock_at: Option<crate::civil_date::WideTime>,
    pub lock_at: Option<crate::civil_date::WideTime>,
    pub all_day: bool,
    pub all_day_date: Option<crate::civil_date::CivilDate>,
    pub only_visible_to_overrides: bool,
    pub omit_from_final_grade: bool,
    pub hide_in_gradebook: bool,
    pub post_to_sis: bool,
    pub peer_reviews: bool,
    pub automatic_peer_reviews: bool,
    pub peer_review_count: i32,
    pub peer_reviews_due_at: Option<crate::civil_date::WideTime>,
    pub intra_group_peer_reviews: bool,
    pub anonymous_peer_reviews: bool,
    pub group_category_id: Option<i64>,
    pub grade_group_students_individually: bool,
    pub allowed_attempts: Option<i32>,
    pub allowed_extensions: Option<&'a str>,
    pub important_dates: bool,
    pub sis_source_id: Option<&'a str>,
    pub integration_id: Option<&'a str>,
    pub integration_data: Option<&'a str>,
    pub lti_context_id: &'a str,
    pub time_zone_edited: Option<&'a str>,
    pub muted: bool,
    pub now: NaiveDateTime,
}

/// Insert a new assignment (simple case, no submittables/external_tool/moderated/student_annotation).
pub async fn create_assignment<G: Into<Option<i64>> + Copy, P: Into<Option<i32>> + Copy>(
    pool: &PgPool,
    input: &NewAssignmentRow<'_, G, P>,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, input.course_id).await?;
    let local_input = NewAssignmentRow {
        course_id: scope.stored(input.course_id)?,
        root_account_id: scope.stored_opt(input.root_account_id)?,
        assignment_group_id: scope.stored_opt(Into::<Option<i64>>::into(input.assignment_group_id))?,
        title: input.title,
        description: input.description,
        position: Into::<Option<i32>>::into(input.position),
        points_possible: input.points_possible,
        grading_type: input.grading_type,
        grading_standard_id: scope.stored_opt(input.grading_standard_id)?,
        submission_types: input.submission_types,
        workflow_state: input.workflow_state,
        due_at: input.due_at,
        unlock_at: input.unlock_at,
        lock_at: input.lock_at,
        all_day: input.all_day,
        all_day_date: input.all_day_date,
        only_visible_to_overrides: input.only_visible_to_overrides,
        omit_from_final_grade: input.omit_from_final_grade,
        hide_in_gradebook: input.hide_in_gradebook,
        post_to_sis: input.post_to_sis,
        peer_reviews: input.peer_reviews,
        automatic_peer_reviews: input.automatic_peer_reviews,
        peer_review_count: input.peer_review_count,
        peer_reviews_due_at: input.peer_reviews_due_at,
        intra_group_peer_reviews: input.intra_group_peer_reviews,
        anonymous_peer_reviews: input.anonymous_peer_reviews,
        group_category_id: scope.stored_opt(input.group_category_id)?,
        grade_group_students_individually: input.grade_group_students_individually,
        allowed_attempts: input.allowed_attempts,
        allowed_extensions: input.allowed_extensions,
        important_dates: input.important_dates,
        sis_source_id: input.sis_source_id,
        integration_id: input.integration_id,
        integration_data: input.integration_data,
        lti_context_id: input.lti_context_id,
        time_zone_edited: input.time_zone_edited,
        muted: input.muted,
        now: input.now,
    };
    let raw_id = create_assignment_in(&mut scope.tx, &local_input).await?;
    let id = scope.returned(raw_id)?;
    scope.tx.commit().await?;
    Ok(id)
}

/// Keep the assignment and its associated records in one transaction.
pub async fn create_assignment_in<G: Into<Option<i64>> + Copy, P: Into<Option<i32>> + Copy>(
    tx: &mut sqlx::PgConnection,
    input: &NewAssignmentRow<'_, G, P>,
) -> Result<i64, sqlx::Error> {
    let (id,): (i64,) = sqlx::query_as(
        "INSERT INTO assignments ( \
           context_id, context_type, root_account_id, assignment_group_id, type, \
           title, description, position, points_possible, grading_type, grading_standard_id, \
           submission_types, workflow_state, due_at, unlock_at, lock_at, all_day, all_day_date, \
           only_visible_to_overrides, omit_from_final_grade, hide_in_gradebook, post_to_sis, \
           peer_reviews, automatic_peer_reviews, peer_review_count, peer_reviews_due_at, \
           intra_group_peer_reviews, anonymous_peer_reviews, group_category_id, \
           grade_group_students_individually, allowed_attempts, allowed_extensions, \
           important_dates, sis_source_id, integration_id, integration_data, \
           lti_context_id, time_zone_edited, muted, could_be_locked, \
           created_at, updated_at \
         ) VALUES ( \
           $1, 'Course', $2, $3, 'Assignment', \
           $4, $5, $6, $7, $8, $9, \
           $10, $11, $12, $13, $14, $15, $16, \
           $17, $18, $19, $20, \
           $21, $22, $23, $24, \
           $25, $26, $27, \
           $28, $29, $30, \
           $31, $32, $33, $34, \
           $35, $36, $37, false, \
           $38, $38 \
         ) RETURNING id",
    )
    .bind(input.course_id)
    .bind(input.root_account_id)
    .bind(Into::<Option<i64>>::into(input.assignment_group_id))
    .bind(input.title)
    .bind(input.description)
    .bind(Into::<Option<i32>>::into(input.position))
    .bind(input.points_possible)
    .bind(input.grading_type)
    .bind(input.grading_standard_id)
    .bind(input.submission_types)
    .bind(input.workflow_state)
    .bind(input.due_at)
    .bind(input.unlock_at)
    .bind(input.lock_at)
    .bind(input.all_day)
    .bind(input.all_day_date)
    .bind(input.only_visible_to_overrides)
    .bind(input.omit_from_final_grade)
    .bind(input.hide_in_gradebook)
    .bind(input.post_to_sis)
    .bind(input.peer_reviews)
    .bind(input.automatic_peer_reviews)
    .bind(input.peer_review_count)
    .bind(input.peer_reviews_due_at)
    .bind(input.intra_group_peer_reviews)
    .bind(input.anonymous_peer_reviews)
    .bind(input.group_category_id)
    .bind(input.grade_group_students_individually)
    .bind(input.allowed_attempts)
    .bind(input.allowed_extensions)
    .bind(input.important_dates)
    .bind(input.sis_source_id)
    .bind(input.integration_id)
    .bind(input.integration_data)
    .bind(input.lti_context_id)
    .bind(input.time_zone_edited)
    .bind(input.muted)
    .bind(input.now)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query("UPDATE assignment_groups SET updated_at = $1 WHERE id = $2")
        .bind(input.now)
        .bind(Into::<Option<i64>>::into(input.assignment_group_id))
        .execute(&mut *tx)
        .await?;

    Ok(id)
}

pub struct UpdateAssignmentRow<'a> {
    pub id: i64,
    pub old_assignment_group_id: Option<i64>,
    pub assignment_group_id: Option<i64>,
    pub title: &'a str,
    pub description: Option<&'a str>,
    pub position: Option<i32>,
    pub points_possible: Option<f64>,
    pub grading_type: &'a str,
    pub grading_standard_id: Option<i64>,
    pub submission_types: &'a str,
    pub annotatable_attachment_id: Option<i64>,
    pub workflow_state: &'a str,
    pub due_at: Option<crate::civil_date::WideTime>,
    pub unlock_at: Option<crate::civil_date::WideTime>,
    pub lock_at: Option<crate::civil_date::WideTime>,
    pub all_day: bool,
    pub all_day_date: Option<crate::civil_date::CivilDate>,
    pub only_visible_to_overrides: bool,
    pub omit_from_final_grade: bool,
    pub hide_in_gradebook: bool,
    pub post_to_sis: bool,
    pub peer_reviews: bool,
    pub automatic_peer_reviews: bool,
    pub peer_review_count: Option<i32>,
    pub peer_reviews_due_at: Option<crate::civil_date::WideTime>,
    pub intra_group_peer_reviews: bool,
    pub anonymous_peer_reviews: bool,
    pub group_category_id: Option<i64>,
    pub grade_group_students_individually: bool,
    pub allowed_attempts: Option<i32>,
    pub allowed_extensions: Option<&'a str>,
    pub important_dates: bool,
    pub sis_source_id: Option<&'a str>,
    pub integration_id: Option<&'a str>,
    pub integration_data: Option<&'a str>,
    pub time_zone_edited: Option<&'a str>,
    pub now: NaiveDateTime,
}

/// Update an existing assignment row (simple case, no submissions/submittables/overrides).
/// Like `save`, an update that changes no column leaves `updated_at` alone.
pub async fn update_assignment(
    pool: &PgPool,
    input: &UpdateAssignmentRow<'_>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, input.id).await?;
    let local_group_id = scope.stored_opt(input.assignment_group_id)?;
    let local_old_group_id = scope.stored_opt(input.old_assignment_group_id)?;
    sqlx::query(
        "UPDATE assignments SET \
           assignment_group_id = $1, title = $2, description = $3, position = $4, \
           points_possible = $5, grading_type = $6, grading_standard_id = $7, \
           submission_types = $8, workflow_state = $9, due_at = $10, unlock_at = $11, \
           lock_at = $12, all_day = $13, all_day_date = $14, only_visible_to_overrides = $15, \
           omit_from_final_grade = $16, hide_in_gradebook = $17, post_to_sis = $18, \
           peer_reviews = $19, automatic_peer_reviews = $20, peer_review_count = $21, \
           peer_reviews_due_at = $22, intra_group_peer_reviews = $23, \
           anonymous_peer_reviews = $24, group_category_id = $25, \
           grade_group_students_individually = $26, allowed_attempts = $27, \
           allowed_extensions = $28, important_dates = $29, sis_source_id = $30, \
           integration_id = $31, integration_data = $32, \
           time_zone_edited = COALESCE($33, time_zone_edited), annotatable_attachment_id = $36, \
           updated_at = CASE WHEN (assignment_group_id, title, description, position, points_possible, \
             grading_type, grading_standard_id, submission_types, workflow_state, due_at, unlock_at, \
             lock_at, all_day, all_day_date, only_visible_to_overrides, omit_from_final_grade, \
             hide_in_gradebook, post_to_sis, peer_reviews, automatic_peer_reviews, peer_review_count, \
             peer_reviews_due_at, intra_group_peer_reviews, anonymous_peer_reviews, group_category_id, \
             grade_group_students_individually, allowed_attempts, allowed_extensions, important_dates, \
             sis_source_id, integration_id, integration_data, time_zone_edited, annotatable_attachment_id) \
             IS DISTINCT FROM ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, \
             $17, $18, $19, $20, $21, $22, $23, $24, $25, $26, $27, $28, $29, $30, $31, $32, \
             COALESCE($33, time_zone_edited), $36) \
             THEN $34 ELSE updated_at END \
         WHERE id = $35",
    )
    .bind(local_group_id)
    .bind(input.title)
    .bind(input.description)
    .bind(input.position)
    .bind(input.points_possible)
    .bind(input.grading_type)
    .bind(scope.stored_opt(input.grading_standard_id)?)
    .bind(input.submission_types)
    .bind(input.workflow_state)
    .bind(input.due_at)
    .bind(input.unlock_at)
    .bind(input.lock_at)
    .bind(input.all_day)
    .bind(input.all_day_date)
    .bind(input.only_visible_to_overrides)
    .bind(input.omit_from_final_grade)
    .bind(input.hide_in_gradebook)
    .bind(input.post_to_sis)
    .bind(input.peer_reviews)
    .bind(input.automatic_peer_reviews)
    .bind(input.peer_review_count)
    .bind(input.peer_reviews_due_at)
    .bind(input.intra_group_peer_reviews)
    .bind(input.anonymous_peer_reviews)
    .bind(scope.stored_opt(input.group_category_id)?)
    .bind(input.grade_group_students_individually)
    .bind(input.allowed_attempts)
    .bind(input.allowed_extensions)
    .bind(input.important_dates)
    .bind(input.sis_source_id)
    .bind(input.integration_id)
    .bind(input.integration_data)
    .bind(input.time_zone_edited)
    .bind(input.now)
    .bind(scope.stored(input.id)?)
    .bind(scope.stored_opt(input.annotatable_attachment_id)?)
    .execute(&mut *scope.tx)
    .await?;

    if let Some(old_gid) = local_old_group_id {
        if local_group_id != Some(old_gid) {
            sqlx::query("UPDATE assignment_groups SET updated_at = $1 WHERE id = $2")
                .bind(input.now)
                .bind(old_gid)
                .execute(&mut *scope.tx)
                .await?;
        }
    }
    if let Some(new_gid) = local_group_id {
        sqlx::query("UPDATE assignment_groups SET updated_at = $1 WHERE id = $2")
            .bind(input.now)
            .bind(new_gid)
            .execute(&mut *scope.tx)
            .await?;
    }

    scope.tx.commit().await?;
    Ok(())
}

/// Soft-delete a standalone assignment with no submissions/submittables/module tags.
pub async fn soft_delete_assignment(
    pool: &PgPool,
    assignment_id: i64,
    assignment_group_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    let local_asg = scope.stored(assignment_id)?;
    sqlx::query(
        "UPDATE assignment_override_students SET workflow_state = 'deleted', updated_at = $1 \
         WHERE assignment_id = $2 AND workflow_state = 'active'",
    )
    .bind(now)
    .bind(local_asg)
    .execute(&mut *scope.tx)
    .await?;

    sqlx::query(
        "UPDATE assignment_overrides SET workflow_state = 'deleted', updated_at = $1 \
         WHERE assignment_id = $2 AND workflow_state = 'active'",
    )
    .bind(now)
    .bind(local_asg)
    .execute(&mut *scope.tx)
    .await?;

    sqlx::query(
        "UPDATE assignments SET workflow_state = 'deleted', updated_at = $1 WHERE id = $2",
    )
    .bind(now)
    .bind(local_asg)
    .execute(&mut *scope.tx)
    .await?;

    if let Some(gid) = scope.stored_opt(assignment_group_id)? {
        sqlx::query("UPDATE assignment_groups SET updated_at = $1 WHERE id = $2")
            .bind(now)
            .bind(gid)
            .execute(&mut *scope.tx)
            .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

/// Check if an account's `settings` YAML has `sis_default_grade_export` or `default_post_to_sis` or `allow_assign_to_differentiation_tags`.
pub async fn course_post_policy_manual(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    let row: Option<(bool,)> = sqlx::query_as(
        "SELECT post_manually FROM post_policies \
         WHERE course_id = $1 AND assignment_id IS NULL LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.is_some_and(|(m,)| m))
}

// ---------------------------------------------------------------------------
// Assignment Extensions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, FromRow)]
pub struct ExtensionSubmission {
    pub id: i64,
    pub user_id: i64,
    pub extra_attempts: Option<i32>,
}

/// Load submissions for `AssignmentExtensionsController#create` (matching `@context.submissions.where(user_id:, assignment_id:)`).
pub async fn submissions_for_extensions(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    user_ids: &[i64],
) -> Result<Vec<ExtensionSubmission>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, user_id, extra_attempts FROM submissions \
         WHERE course_id = $1 AND assignment_id = $2 AND user_id = ANY($3) \
           AND workflow_state <> 'deleted' \
         ORDER BY id",
    )
    .bind(course_id)
    .bind(assignment_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// Batch update `extra_attempts` on submissions in a transaction.
pub async fn update_submissions_extra_attempts(
    pool: &PgPool,
    updates: &[(i64, Option<i32>)],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if updates.is_empty() {
        return Ok(());
    }
    let mut scope = crate::shards::WriteScope::for_parent(pool, updates[0].0).await?;
    for &(sub_id, extra) in updates {
        sqlx::query("UPDATE submissions SET extra_attempts = $1, updated_at = $2 WHERE id = $3")
            .bind(extra)
            .bind(now)
            .bind(scope.stored(sub_id)?)
            .execute(&mut *scope.tx)
            .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Assignment Overrides
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, FromRow)]
pub struct GroupLookup {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub group_category_id: Option<i64>,
    pub name: Option<String>,
    pub non_collaborative: bool,
    pub workflow_state: String,
}

/// Find an active group by id (for `group_alias` and override create/update).
pub async fn find_active_group_for_course(
    pool: &PgPool,
    group_id: i64,
    course_id: Option<i64>,
) -> Result<Option<GroupLookup>, sqlx::Error> {
    if let Some(cid) = course_id {
        sqlx::query_as(
            "SELECT id, context_id, context_type, group_category_id, name, non_collaborative, workflow_state \
             FROM groups \
             WHERE id = $1 AND context_type = 'Course' AND context_id = $2 \
               AND workflow_state <> 'deleted'",
        )
        .bind(group_id)
        .bind(cid)
        .fetch_optional(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT id, context_id, context_type, group_category_id, name, non_collaborative, workflow_state \
             FROM groups \
             WHERE id = $1 AND context_type = 'Course' AND group_category_id IS NOT NULL \
               AND workflow_state <> 'deleted'",
        )
        .bind(group_id)
        .fetch_optional(pool)
        .await
    }
}

#[derive(Debug, Clone, FromRow)]
pub struct SectionLookup {
    pub id: i64,
    pub course_id: i64,
    pub name: String,
    pub nonxlist_course_id: Option<i64>,
}

/// Find an active course section by id (optionally scoped to a course).
pub async fn find_active_section(
    pool: &PgPool,
    section_id: i64,
    course_id: Option<i64>,
) -> Result<Option<SectionLookup>, sqlx::Error> {
    if let Some(cid) = course_id {
        sqlx::query_as(
            "SELECT id, course_id, name, nonxlist_course_id FROM course_sections \
             WHERE id = $1 AND course_id = $2 AND workflow_state <> 'deleted'",
        )
        .bind(section_id)
        .bind(cid)
        .fetch_optional(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT id, course_id, name, nonxlist_course_id FROM course_sections \
             WHERE id = $1 AND workflow_state <> 'deleted'",
        )
        .bind(section_id)
        .fetch_optional(pool)
        .await
    }
}

/// All users who are (or have been) students in a course (`@course.all_students`).
/// Matches `StudentEnrollment` + `StudentViewEnrollment` where `workflow_state <> 'deleted'`.
#[derive(Debug, Clone, FromRow)]
pub struct CourseStudentRef {
    pub user_id: i64,
}

pub async fn course_all_student_ids(
    pool: &PgPool,
    course_id: i64,
    candidate_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if candidate_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments \
         WHERE course_id = $1 \
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment') \
           AND workflow_state NOT IN ('deleted', 'rejected') \
           AND user_id = ANY($2)",
    )
    .bind(course_id)
    .bind(candidate_ids)
    .fetch_all(pool)
    .await
}

/// Check if an active override already exists for `(assignment_id, set_type, set_id)` excluding `exclude_id`.
pub async fn active_override_exists_for_set(
    pool: &PgPool,
    assignment_id: i64,
    set_type: &str,
    set_id: i64,
    exclude_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM assignment_overrides \
           WHERE assignment_id = $1 AND set_type = $2 AND set_id = $3 \
             AND workflow_state = 'active' AND ($4::bigint IS NULL OR id <> $4) \
         )",
    )
    .bind(assignment_id)
    .bind(set_type)
    .bind(set_id)
    .bind(exclude_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Check if any of `user_ids` already have an active `assignment_override_students` row for this assignment
/// on a different override (`exclude_override_id`).
pub async fn active_override_student_conflict(
    pool: &PgPool,
    assignment_id: i64,
    user_ids: &[i64],
    exclude_override_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(false);
    }
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM assignment_override_students \
           WHERE assignment_id = $1 AND user_id = ANY($2) AND workflow_state = 'active' \
             AND ($3::bigint IS NULL OR assignment_override_id <> $3) \
         )",
    )
    .bind(assignment_id)
    .bind(user_ids)
    .bind(exclude_override_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Load a single active override by ID.
pub async fn find_override_by_id(
    pool: &PgPool,
    override_id: i64,
) -> Result<Option<AssignmentOverride>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, assignment_id, quiz_id, context_module_id, discussion_topic_id, \
           wiki_page_id, attachment_id, parent_override_id, set_type, set_id, title, \
           workflow_state, due_at_overridden, due_at, all_day, all_day_date, \
           unlock_at_overridden, unlock_at, lock_at_overridden, lock_at, unassign_item \
         FROM assignment_overrides WHERE id = $1",
    )
    .bind(override_id)
    .fetch_optional(pool)
    .await
}

/// Active overrides for a quiz, discussion_topic, or wiki_page (plus any context_module overrides for it).
/// Non-deleted `context_modules` linked to `(content_type, content_id)` via non-deleted
/// `content_tags` (`tag_type = 'context_module'`), matching `DatesOverridable#assignment_context_modules`.
pub async fn context_module_ids_for_content(
    pool: &PgPool,
    content_type: &str,
    content_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT cm.id \
         FROM context_modules cm \
         WHERE cm.workflow_state <> 'deleted' \
           AND cm.id IN ( \
             SELECT ct.context_module_id FROM content_tags ct \
             WHERE ct.content_type = $1 AND ct.content_id = $2 \
               AND ct.tag_type = 'context_module' AND ct.workflow_state <> 'deleted' \
               AND ct.context_module_id IS NOT NULL \
           ) \
         ORDER BY cm.id",
    )
    .bind(content_type)
    .bind(content_id)
    .fetch_all(pool)
    .await
}

/// Non-deleted `context_modules` for an `Assignment`, following `DatesOverridable#assignment_context_modules`:
/// if the assignment backs a `Quizzes::Quiz`, `DiscussionTopic`, or `WikiPage`, tags live on that object.
pub async fn assignment_context_module_ids(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    if let Some(qid) = sqlx::query_scalar::<_, i64>(
        "SELECT id FROM quizzes WHERE assignment_id = $1 LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await?
    {
        return context_module_ids_for_content(pool, "Quizzes::Quiz", qid).await;
    }
    if let Some(dtid) = sqlx::query_scalar::<_, i64>(
        "SELECT id FROM discussion_topics \
         WHERE assignment_id = $1 AND root_topic_id IS NULL \
         ORDER BY created_at LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await?
    {
        return context_module_ids_for_content(pool, "DiscussionTopic", dtid).await;
    }
    if let Some(wpid) = sqlx::query_scalar::<_, i64>(
        "SELECT id FROM wiki_pages WHERE assignment_id = $1 LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await?
    {
        return context_module_ids_for_content(pool, "WikiPage", wpid).await;
    }
    context_module_ids_for_content(pool, "Assignment", assignment_id).await
}

/// Load active overrides for a learning object given its precomputed non-deleted `module_ids`.
pub async fn active_overrides_for_object_with_modules(
    pool: &PgPool,
    col: &str,
    object_id: i64,
    module_ids: &[i64],
) -> Result<Vec<AssignmentOverride>, sqlx::Error> {
    // Only allow known column names to prevent any SQL injection.
    let filter = match col {
        "assignment_id" => "assignment_id = $1",
        "quiz_id" => "quiz_id = $1",
        "discussion_topic_id" => "discussion_topic_id = $1",
        "wiki_page_id" => "wiki_page_id = $1",
        "attachment_id" => "attachment_id = $1",
        "context_module_id" => "context_module_id = $1",
        _ => return Ok(vec![]),
    };
    let sql = format!(
        "SELECT id, assignment_id, quiz_id, context_module_id, discussion_topic_id, \
           wiki_page_id, attachment_id, parent_override_id, set_type, set_id, title, \
           workflow_state, due_at_overridden, due_at, all_day, all_day_date, \
           unlock_at_overridden, unlock_at, lock_at_overridden, lock_at, unassign_item \
         FROM assignment_overrides \
         WHERE workflow_state = 'active' \
           AND ({filter} OR context_module_id = ANY($2)) \
         ORDER BY id"
    );
    sqlx::query_as(&sql)
        .bind(object_id)
        .bind(module_ids)
        .fetch_all(pool)
        .await
}

/// Load active overrides for a learning object (direct + non-deleted `context_module_id` overrides).
pub async fn active_overrides_for_object(
    pool: &PgPool,
    col: &str,
    object_id: i64,
    content_type: &str,
) -> Result<Vec<AssignmentOverride>, sqlx::Error> {
    let module_ids = context_module_ids_for_content(pool, content_type, object_id).await?;
    active_overrides_for_object_with_modules(pool, col, object_id, &module_ids).await
}

/// Active overrides on an assignment (direct + module overrides resolved through any associated
/// quiz/discussion_topic/wiki_page `context_module_tags`).
pub async fn all_active_overrides_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Vec<AssignmentOverride>, sqlx::Error> {
    let module_ids = assignment_context_module_ids(pool, assignment_id).await?;
    active_overrides_for_object_with_modules(pool, "assignment_id", assignment_id, &module_ids).await
}

pub struct OverrideWrite<'a> {
    pub assignment_id: i64,
    pub assignment_version: i32,
    pub quiz_id: Option<i64>,
    pub quiz_version: Option<i32>,
    pub root_account_id: Option<i64>,
    pub set_type: &'a str,
    pub set_id: Option<i64>,
    pub title: &'a str,
    pub due_at_overridden: bool,
    pub due_at: Option<NaiveDateTime>,
    pub all_day: Option<bool>,
    pub all_day_date: Option<NaiveDate>,
    pub unlock_at_overridden: bool,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at_overridden: bool,
    pub lock_at: Option<NaiveDateTime>,
    pub unassign_item: bool,
    pub student_ids: Option<&'a [i64]>,
    pub now: NaiveDateTime,
}

/// Create a new `assignment_overrides` row (and optional `assignment_override_students`) and touch assignment.
pub async fn create_assignment_override(
    pool: &PgPool,
    input: &OverrideWrite<'_>,
) -> Result<AssignmentOverride, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, input.assignment_id).await?;
    let local_asg = scope.stored(input.assignment_id)?;
    let local_quiz = scope.stored_opt(input.quiz_id)?;
    let local_root = scope.stored_opt(input.root_account_id)?;
    let ov: AssignmentOverride = sqlx::query_as(
        "INSERT INTO assignment_overrides ( \
           assignment_id, assignment_version, quiz_id, quiz_version, root_account_id, \
           set_type, set_id, title, workflow_state, \
           due_at_overridden, due_at, all_day, all_day_date, \
           unlock_at_overridden, unlock_at, lock_at_overridden, lock_at, \
           unassign_item, created_at, updated_at \
         ) VALUES ( \
           $1, $2, $3, $4, $5, \
           $6, $7, $8, 'active', \
           $9, $10, $11, $12, \
           $13, $14, $15, $16, \
           $17, $18, $18 \
         ) RETURNING id, assignment_id, quiz_id, context_module_id, discussion_topic_id, \
           wiki_page_id, attachment_id, parent_override_id, set_type, set_id, title, \
           workflow_state, due_at_overridden, due_at, all_day, all_day_date, \
           unlock_at_overridden, unlock_at, lock_at_overridden, lock_at, unassign_item",
    )
    .bind(local_asg)
    .bind(input.assignment_version)
    .bind(local_quiz)
    .bind(input.quiz_version)
    .bind(local_root)
    .bind(input.set_type)
    .bind(scope.stored_opt(input.set_id)?)
    .bind(input.title)
    .bind(input.due_at_overridden)
    .bind(input.due_at)
    .bind(input.all_day)
    .bind(input.all_day_date)
    .bind(input.unlock_at_overridden)
    .bind(input.unlock_at)
    .bind(input.lock_at_overridden)
    .bind(input.lock_at)
    .bind(input.unassign_item)
    .bind(input.now)
    .fetch_one(&mut *scope.tx)
    .await?;

    if let Some(sids) = input.student_ids {
        for &uid in sids {
            sqlx::query(
                "INSERT INTO assignment_override_students ( \
                   assignment_id, assignment_override_id, user_id, quiz_id, \
                   workflow_state, root_account_id, created_at, updated_at \
                 ) VALUES ($1, $2, $3, $4, 'active', $5, $6, $6)",
            )
            .bind(local_asg)
            .bind(ov.id)
            .bind(scope.stored(uid)?)
            .bind(local_quiz)
            .bind(local_root)
            .bind(input.now)
            .execute(&mut *scope.tx)
            .await?;
        }
    }

    sqlx::query("UPDATE assignments SET updated_at = $1 WHERE id = $2")
        .bind(input.now)
        .bind(local_asg)
        .execute(&mut *scope.tx)
        .await?;

    let ov = returned_override(&scope, ov)?;
    scope.tx.commit().await?;
    Ok(ov)
}

/// Update an existing `assignment_overrides` row (and sync `assignment_override_students` if provided).
pub async fn update_assignment_override(
    pool: &PgPool,
    override_id: i64,
    input: &OverrideWrite<'_>,
) -> Result<AssignmentOverride, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, override_id).await?;
    let local_ov = scope.stored(override_id)?;
    let local_asg = scope.stored(input.assignment_id)?;
    let local_quiz = scope.stored_opt(input.quiz_id)?;
    let local_root = scope.stored_opt(input.root_account_id)?;
    let ov: AssignmentOverride = sqlx::query_as(
        "UPDATE assignment_overrides SET \
           title = $1, due_at_overridden = $2, due_at = $3, all_day = $4, all_day_date = $5, \
           unlock_at_overridden = $6, unlock_at = $7, lock_at_overridden = $8, lock_at = $9, \
           unassign_item = $10, updated_at = $11 \
         WHERE id = $12 \
         RETURNING id, assignment_id, quiz_id, context_module_id, discussion_topic_id, \
           wiki_page_id, attachment_id, parent_override_id, set_type, set_id, title, \
           workflow_state, due_at_overridden, due_at, all_day, all_day_date, \
           unlock_at_overridden, unlock_at, lock_at_overridden, lock_at, unassign_item",
    )
    .bind(input.title)
    .bind(input.due_at_overridden)
    .bind(input.due_at)
    .bind(input.all_day)
    .bind(input.all_day_date)
    .bind(input.unlock_at_overridden)
    .bind(input.unlock_at)
    .bind(input.lock_at_overridden)
    .bind(input.lock_at)
    .bind(input.unassign_item)
    .bind(input.now)
    .bind(local_ov)
    .fetch_one(&mut *scope.tx)
    .await?;

    if let Some(sids) = input.student_ids {
        let local_sids = scope.stored_slice(sids)?;
        let existing: Vec<i64> = sqlx::query_scalar(
            "SELECT user_id FROM assignment_override_students \
             WHERE assignment_override_id = $1 AND workflow_state = 'active'",
        )
        .bind(local_ov)
        .fetch_all(&mut *scope.tx)
        .await?;

        let to_delete: Vec<i64> = existing
            .iter()
            .copied()
            .filter(|uid| !local_sids.contains(uid))
            .collect();
        if !to_delete.is_empty() {
            sqlx::query(
                "DELETE FROM assignment_override_students \
                 WHERE assignment_override_id = $1 AND user_id = ANY($2)",
            )
            .bind(local_ov)
            .bind(&to_delete)
            .execute(&mut *scope.tx)
            .await?;
        }
        for &uid in &local_sids {
            if !existing.contains(&uid) {
                sqlx::query(
                    "INSERT INTO assignment_override_students ( \
                       assignment_id, assignment_override_id, user_id, quiz_id, \
                       workflow_state, root_account_id, created_at, updated_at \
                     ) VALUES ($1, $2, $3, $4, 'active', $5, $6, $6)",
                )
                .bind(local_asg)
                .bind(local_ov)
                .bind(uid)
                .bind(local_quiz)
                .bind(local_root)
                .bind(input.now)
                .execute(&mut *scope.tx)
                .await?;
            }
        }
    }

    sqlx::query("UPDATE assignments SET updated_at = $1 WHERE id = $2")
        .bind(input.now)
        .bind(local_asg)
        .execute(&mut *scope.tx)
        .await?;

    let ov = returned_override(&scope, ov)?;
    scope.tx.commit().await?;
    Ok(ov)
}

/// Soft-delete an override and its `assignment_override_students` rows, touching the assignment.
pub async fn destroy_assignment_override(
    pool: &PgPool,
    override_id: i64,
    assignment_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, override_id).await?;
    let local_ov = scope.stored(override_id)?;
    let local_asg = scope.stored(assignment_id)?;
    sqlx::query(
        "UPDATE assignment_override_students SET workflow_state = 'deleted', updated_at = $1 \
         WHERE assignment_override_id = $2 AND workflow_state = 'active'",
    )
    .bind(now)
    .bind(local_ov)
    .execute(&mut *scope.tx)
    .await?;

    sqlx::query(
        "UPDATE assignment_overrides SET workflow_state = 'deleted', updated_at = $1 WHERE id = $2",
    )
    .bind(now)
    .bind(local_ov)
    .execute(&mut *scope.tx)
    .await?;

    sqlx::query("UPDATE assignments SET updated_at = $1 WHERE id = $2")
        .bind(now)
        .bind(local_asg)
        .execute(&mut *scope.tx)
        .await?;

    scope.tx.commit().await?;
    Ok(())
}

/// Direct active overrides on an assignment (without context_module overrides), matching
/// `assignment.assignment_overrides.select(&:active?)` used by `Checkpoint#overrides`.
pub async fn direct_active_overrides_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Vec<AssignmentOverride>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, assignment_id, quiz_id, context_module_id, discussion_topic_id, \
           wiki_page_id, attachment_id, parent_override_id, set_type, set_id, title, \
           workflow_state, due_at_overridden, due_at, all_day, all_day_date, \
           unlock_at_overridden, unlock_at, lock_at_overridden, lock_at, unassign_item \
         FROM assignment_overrides \
         WHERE assignment_id = $1 AND workflow_state = 'active' \
         ORDER BY id",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

/// Active course section IDs for loading into `GroupScope.course_sections`.
pub async fn active_course_section_ids(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM course_sections WHERE course_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Target learning object for generalized `assignment_overrides` writes.
#[derive(Debug, Clone, Copy)]
pub enum OverrideObjectTarget {
    Assignment {
        id: i64,
        version: i32,
        quiz_id: Option<i64>,
        quiz_version: Option<i32>,
    },
    Quiz {
        id: i64,
        version: i32,
        assignment_id: Option<i64>,
        assignment_version: Option<i32>,
    },
    WikiPage {
        id: i64,
    },
    DiscussionTopic {
        id: i64,
    },
    Attachment {
        id: i64,
    },
}

impl OverrideObjectTarget {
    pub fn fk_cols(self) -> (Option<i64>, Option<i32>, Option<i64>, Option<i32>, Option<i64>, Option<i64>) {
        match self {
            Self::Assignment { id, version, quiz_id, quiz_version } => {
                (Some(id), Some(version), quiz_id, quiz_version, None, None)
            }
            Self::Quiz { id, version, assignment_id, assignment_version } => {
                (assignment_id, assignment_version, Some(id), Some(version), None, None)
            }
            Self::WikiPage { id } => (None, None, None, None, Some(id), None),
            Self::DiscussionTopic { id } => (None, None, None, None, None, Some(id)),
            Self::Attachment { .. } => (None, None, None, None, None, None),
        }
    }

    pub fn attachment_id(self) -> Option<i64> {
        match self {
            Self::Attachment { id } => Some(id),
            _ => None,
        }
    }
}

pub struct ObjectOverrideWrite<'a> {
    pub target: OverrideObjectTarget,
    pub root_account_id: Option<i64>,
    pub set_type: &'a str,
    pub set_id: Option<i64>,
    pub title: &'a str,
    pub due_at_overridden: bool,
    pub due_at: Option<NaiveDateTime>,
    pub all_day: Option<bool>,
    pub all_day_date: Option<NaiveDate>,
    pub unlock_at_overridden: bool,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at_overridden: bool,
    pub lock_at: Option<NaiveDateTime>,
    pub unassign_item: bool,
    pub student_ids: Option<&'a [i64]>,
    pub now: NaiveDateTime,
}

/// Create a new `assignment_overrides` row for any learning object (`Assignment`, `Quiz`, `WikiPage`, `DiscussionTopic`).
pub async fn create_object_override(
    pool: &PgPool,
    input: &ObjectOverrideWrite<'_>,
) -> Result<AssignmentOverride, sqlx::Error> {
    let (asg_id, asg_ver, quiz_id, quiz_ver, wp_id, dt_id) = input.target.fk_cols();
    let att_id = input.target.attachment_id();
    let parent = asg_id
        .or(quiz_id)
        .or(wp_id)
        .or(dt_id)
        .or(att_id)
        .or(input.root_account_id)
        .unwrap_or(0);
    let mut scope = crate::shards::WriteScope::for_parent(pool, parent).await?;
    let ov: AssignmentOverride = sqlx::query_as(
        "INSERT INTO assignment_overrides ( \
           assignment_id, assignment_version, quiz_id, quiz_version, \
           wiki_page_id, discussion_topic_id, attachment_id, root_account_id, \
           set_type, set_id, title, workflow_state, \
           due_at_overridden, due_at, all_day, all_day_date, \
           unlock_at_overridden, unlock_at, lock_at_overridden, lock_at, \
           unassign_item, created_at, updated_at \
         ) VALUES ( \
           $1, $2, $3, $4, \
           $5, $6, $7, $8, \
           $9, $10, $11, 'active', \
           $12, $13, $14, $15, \
           $16, $17, $18, $19, \
           $20, $21, $21 \
         ) RETURNING id, assignment_id, quiz_id, context_module_id, discussion_topic_id, \
           wiki_page_id, attachment_id, parent_override_id, set_type, set_id, title, \
           workflow_state, due_at_overridden, due_at, all_day, all_day_date, \
           unlock_at_overridden, unlock_at, lock_at_overridden, lock_at, unassign_item",
    )
    .bind(scope.stored_opt(asg_id)?)
    .bind(asg_ver)
    .bind(scope.stored_opt(quiz_id)?)
    .bind(quiz_ver)
    .bind(scope.stored_opt(wp_id)?)
    .bind(scope.stored_opt(dt_id)?)
    .bind(scope.stored_opt(att_id)?)
    .bind(scope.stored_opt(input.root_account_id)?)
    .bind(input.set_type)
    .bind(scope.stored_opt(input.set_id)?)
    .bind(input.title)
    .bind(input.due_at_overridden)
    .bind(input.due_at)
    .bind(input.all_day)
    .bind(input.all_day_date)
    .bind(input.unlock_at_overridden)
    .bind(input.unlock_at)
    .bind(input.lock_at_overridden)
    .bind(input.lock_at)
    .bind(input.unassign_item)
    .bind(input.now)
    .fetch_one(&mut *scope.tx)
    .await?;

    if let Some(sids) = input.student_ids {
        for &uid in sids {
            sqlx::query(
                "INSERT INTO assignment_override_students ( \
                   assignment_id, assignment_override_id, user_id, quiz_id, \
                   wiki_page_id, discussion_topic_id, attachment_id, \
                   workflow_state, root_account_id, created_at, updated_at \
                 ) VALUES ($1, $2, $3, $4, $5, $6, $7, 'active', $8, $9, $9)",
            )
            .bind(scope.stored_opt(asg_id)?)
            .bind(ov.id)
            .bind(scope.stored(uid)?)
            .bind(scope.stored_opt(quiz_id)?)
            .bind(scope.stored_opt(wp_id)?)
            .bind(scope.stored_opt(dt_id)?)
            .bind(scope.stored_opt(att_id)?)
            .bind(scope.stored_opt(input.root_account_id)?)
            .bind(input.now)
            .execute(&mut *scope.tx)
            .await?;
        }
    }

    let ov = returned_override(&scope, ov)?;
    scope.tx.commit().await?;
    Ok(ov)
}

/// Update an existing `assignment_overrides` row for any learning object.
pub async fn update_object_override(
    pool: &PgPool,
    override_id: i64,
    input: &ObjectOverrideWrite<'_>,
) -> Result<AssignmentOverride, sqlx::Error> {
    let (asg_id, _, quiz_id, _, wp_id, dt_id) = input.target.fk_cols();
    let att_id = input.target.attachment_id();
    let mut scope = crate::shards::WriteScope::for_parent(pool, override_id).await?;
    let stored_ov = scope.stored(override_id)?;
    let ov: AssignmentOverride = sqlx::query_as(
        "UPDATE assignment_overrides SET \
           title = $1, due_at_overridden = $2, due_at = $3, all_day = $4, all_day_date = $5, \
           unlock_at_overridden = $6, unlock_at = $7, lock_at_overridden = $8, lock_at = $9, \
           unassign_item = $10, updated_at = $11 \
         WHERE id = $12 \
         RETURNING id, assignment_id, quiz_id, context_module_id, discussion_topic_id, \
           wiki_page_id, attachment_id, parent_override_id, set_type, set_id, title, \
           workflow_state, due_at_overridden, due_at, all_day, all_day_date, \
           unlock_at_overridden, unlock_at, lock_at_overridden, lock_at, unassign_item",
    )
    .bind(input.title)
    .bind(input.due_at_overridden)
    .bind(input.due_at)
    .bind(input.all_day)
    .bind(input.all_day_date)
    .bind(input.unlock_at_overridden)
    .bind(input.unlock_at)
    .bind(input.lock_at_overridden)
    .bind(input.lock_at)
    .bind(input.unassign_item)
    .bind(input.now)
    .bind(stored_ov)
    .fetch_one(&mut *scope.tx)
    .await?;

    if let Some(sids) = input.student_ids {
        let existing: Vec<i64> = sqlx::query_scalar(
            "SELECT user_id FROM assignment_override_students \
             WHERE assignment_override_id = $1 AND workflow_state = 'active'",
        )
        .bind(stored_ov)
        .fetch_all(&mut *scope.tx)
        .await?;
        let existing = scope.returned_slice(existing)?;

        let to_delete: Vec<i64> = existing
            .iter()
            .copied()
            .filter(|uid| !sids.contains(uid))
            .collect();
        if !to_delete.is_empty() {
            sqlx::query(
                "DELETE FROM assignment_override_students \
                 WHERE assignment_override_id = $1 AND user_id = ANY($2)",
            )
            .bind(stored_ov)
            .bind(scope.stored_slice(&to_delete)?)
            .execute(&mut *scope.tx)
            .await?;
        }
        for &uid in sids {
            if !existing.contains(&uid) {
                sqlx::query(
                    "INSERT INTO assignment_override_students ( \
                       assignment_id, assignment_override_id, user_id, quiz_id, \
                       wiki_page_id, discussion_topic_id, attachment_id, \
                       workflow_state, root_account_id, created_at, updated_at \
                     ) VALUES ($1, $2, $3, $4, $5, $6, $7, 'active', $8, $9, $9)",
                )
                .bind(scope.stored_opt(asg_id)?)
                .bind(stored_ov)
                .bind(scope.stored(uid)?)
                .bind(scope.stored_opt(quiz_id)?)
                .bind(scope.stored_opt(wp_id)?)
                .bind(scope.stored_opt(dt_id)?)
                .bind(scope.stored_opt(att_id)?)
                .bind(scope.stored_opt(input.root_account_id)?)
                .bind(input.now)
                .execute(&mut *scope.tx)
                .await?;
            }
        }
    }

    let ov = returned_override(&scope, ov)?;
    scope.tx.commit().await?;
    Ok(ov)
}

/// Soft-delete an override and its `assignment_override_students` rows (without touching a specific parent).
pub async fn destroy_object_override(
    pool: &PgPool,
    override_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, override_id).await?;
    let stored_ov = scope.stored(override_id)?;
    sqlx::query(
        "UPDATE assignment_override_students SET workflow_state = 'deleted', updated_at = $1 \
         WHERE assignment_override_id = $2 AND workflow_state = 'active'",
    )
    .bind(now)
    .bind(stored_ov)
    .execute(&mut *scope.tx)
    .await?;

    sqlx::query(
        "UPDATE assignment_overrides SET workflow_state = 'deleted', updated_at = $1 WHERE id = $2",
    )
    .bind(now)
    .bind(stored_ov)
    .execute(&mut *scope.tx)
    .await?;

    scope.tx.commit().await?;
    Ok(())
}

/// Touch `updated_at` on the override target learning object.
pub async fn touch_override_object(
    pool: &PgPool,
    target: OverrideObjectTarget,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    match target {
        OverrideObjectTarget::Assignment { id, .. } => {
            let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
            sqlx::query("UPDATE assignments SET updated_at = $1 WHERE id = $2")
                .bind(now)
                .bind(scope.stored(id)?)
                .execute(&mut *scope.tx)
                .await?;
            scope.tx.commit().await?;
        }
        OverrideObjectTarget::Quiz { id, assignment_id, .. } => {
            let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
            sqlx::query("UPDATE quizzes SET updated_at = $1 WHERE id = $2")
                .bind(now)
                .bind(scope.stored(id)?)
                .execute(&mut *scope.tx)
                .await?;
            if let Some(aid) = assignment_id {
                sqlx::query("UPDATE assignments SET updated_at = $1 WHERE id = $2")
                    .bind(now)
                    .bind(scope.stored(aid)?)
                    .execute(&mut *scope.tx)
                    .await?;
            }
            scope.tx.commit().await?;
        }
        OverrideObjectTarget::WikiPage { id } => {
            let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
            sqlx::query("UPDATE wiki_pages SET updated_at = $1 WHERE id = $2")
                .bind(now)
                .bind(scope.stored(id)?)
                .execute(&mut *scope.tx)
                .await?;
            scope.tx.commit().await?;
        }
        OverrideObjectTarget::DiscussionTopic { id } => {
            let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
            sqlx::query("UPDATE discussion_topics SET updated_at = $1 WHERE id = $2")
                .bind(now)
                .bind(scope.stored(id)?)
                .execute(&mut *scope.tx)
                .await?;
            scope.tx.commit().await?;
        }
        OverrideObjectTarget::Attachment { id } => {
            let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
            sqlx::query("UPDATE attachments SET updated_at = $1 WHERE id = $2")
                .bind(now)
                .bind(scope.stored(id)?)
                .execute(&mut *scope.tx)
                .await?;
            scope.tx.commit().await?;
        }
    }
    Ok(())
}

/// Soft-delete `discussion_topic_section_visibilities` and clear `is_section_specific` on a topic.
pub async fn clear_discussion_section_visibilities(
    pool: &PgPool,
    topic_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, topic_id).await?;
    let stored_topic = scope.stored(topic_id)?;
    sqlx::query(
        "UPDATE discussion_topic_section_visibilities SET workflow_state = 'deleted', updated_at = $1 \
         WHERE discussion_topic_id = $2 AND workflow_state = 'active'",
    )
    .bind(now)
    .bind(stored_topic)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query(
        "UPDATE discussion_topics SET is_section_specific = false, updated_at = $1 WHERE id = $2",
    )
    .bind(now)
    .bind(stored_topic)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Match `LearningObjectDatesController#prefer_assignment_availability_dates`.
pub async fn prefer_assignment_availability_dates_on_discussion(
    pool: &PgPool,
    topic_id: i64,
    clear_unlock: bool,
    clear_lock: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if !clear_unlock && !clear_lock {
        return Ok(());
    }
    let mut scope = crate::shards::WriteScope::for_parent(pool, topic_id).await?;
    let stored_topic = scope.stored(topic_id)?;
    if clear_unlock && clear_lock {
        sqlx::query(
            "UPDATE discussion_topics SET delayed_post_at = NULL, unlock_at = NULL, lock_at = NULL, \
               updated_at = $1 WHERE id = $2 AND (delayed_post_at IS NOT NULL OR unlock_at IS NOT NULL OR lock_at IS NOT NULL)",
        )
        .bind(now)
        .bind(stored_topic)
        .execute(&mut *scope.tx)
        .await?;
    } else if clear_unlock {
        sqlx::query(
            "UPDATE discussion_topics SET delayed_post_at = NULL, unlock_at = NULL, \
               updated_at = $1 WHERE id = $2 AND (delayed_post_at IS NOT NULL OR unlock_at IS NOT NULL)",
        )
        .bind(now)
        .bind(stored_topic)
        .execute(&mut *scope.tx)
        .await?;
    } else {
        sqlx::query(
            "UPDATE discussion_topics SET lock_at = NULL, \
               updated_at = $1 WHERE id = $2 AND lock_at IS NOT NULL",
        )
        .bind(now)
        .bind(stored_topic)
        .execute(&mut *scope.tx)
        .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

/// Check if an assignment has an associated active quiz (`(quiz_id, version_number)`).
pub async fn find_quiz_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<(i64, i32)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, \
           (SELECT COALESCE(MAX(number), 0)::int FROM versions \
            WHERE versionable_type = 'Quizzes::Quiz' AND versionable_id = quizzes.id) \
         FROM quizzes WHERE assignment_id = $1 AND workflow_state <> 'deleted' LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// Check if an override has active child overrides (e.g. checkpoints or peer review).
pub async fn override_has_children(pool: &PgPool, override_id: i64) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM assignment_overrides \
           WHERE parent_override_id = $1 AND workflow_state = 'active' \
         )",
    )
    .bind(override_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

// ---------------------------------------------------------------------------
// Learning Object Dates (`date_details`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, FromRow)]
pub struct WikiPageDatesRow {
    pub id: i64,
    pub wiki_id: i64,
    pub context_id: i64,
    pub assignment_id: Option<i64>,
    pub unlock_at: Option<crate::civil_date::WideTime>,
    pub lock_at: Option<crate::civil_date::WideTime>,
    pub only_visible_to_overrides: bool,
    pub workflow_state: String,
    pub url: Option<String>,
    pub migration_id: Option<String>,
}

/// Find an active wiki page in a course by `url_or_id` (matching `Wiki#find_page`).
pub async fn find_course_wiki_page(
    pool: &PgPool,
    course_id: i64,
    url_or_id: &str,
) -> Result<Option<WikiPageDatesRow>, sqlx::Error> {
    let wiki_id: Option<i64> = sqlx::query_scalar(
        "SELECT wiki_id FROM courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?
    .flatten();
    let Some(wiki_id) = wiki_id else {
        return Ok(None);
    };

    if let Some(id_str) = url_or_id.strip_prefix("page_id:") {
        if let Ok(pid) = id_str.parse::<i64>() {
            return sqlx::query_as(
                "SELECT id, wiki_id, context_id, assignment_id, unlock_at, lock_at, \
                   only_visible_to_overrides, workflow_state, url, migration_id \
                 FROM wiki_pages \
                 WHERE wiki_id = $1 AND id = $2 AND workflow_state <> 'deleted'",
            )
            .bind(wiki_id)
            .bind(pid)
            .fetch_optional(pool)
            .await;
        }
    }

    // First look up by `url` (case-insensitive / lowercased slug).
    let by_url: Option<WikiPageDatesRow> = sqlx::query_as(
        "SELECT id, wiki_id, context_id, assignment_id, unlock_at, lock_at, \
           only_visible_to_overrides, workflow_state, url, migration_id \
         FROM wiki_pages \
         WHERE wiki_id = $1 AND url = $2 AND workflow_state <> 'deleted' LIMIT 1",
    )
    .bind(wiki_id)
    .bind(url_or_id)
    .fetch_optional(pool)
    .await?;
    if by_url.is_some() {
        return Ok(by_url);
    }

    // If numeric, fall back to `id` lookup (matches `Wiki#find_page`).
    if let Ok(pid) = url_or_id.parse::<i64>() {
        return sqlx::query_as(
            "SELECT id, wiki_id, context_id, assignment_id, unlock_at, lock_at, \
               only_visible_to_overrides, workflow_state, url, migration_id \
             FROM wiki_pages \
             WHERE wiki_id = $1 AND id = $2 AND workflow_state <> 'deleted' LIMIT 1",
        )
        .bind(wiki_id)
        .bind(pid)
        .fetch_optional(pool)
        .await;
    }

    Ok(None)
}

#[derive(Debug, Clone, FromRow)]
pub struct DiscussionTopicDatesRow {
    pub id: i64,
    pub context_id: i64,
    pub assignment_id: Option<i64>,
    pub group_category_id: Option<i64>,
    pub unlock_at: Option<crate::civil_date::WideTime>,
    pub delayed_post_at: Option<crate::civil_date::WideTime>,
    pub lock_at: Option<crate::civil_date::WideTime>,
    pub only_visible_to_overrides: bool,
    pub is_section_specific: bool,
    pub workflow_state: String,
    pub migration_id: Option<String>,
}

/// Find a discussion topic in a course (`@context.discussion_topics.find`).
pub async fn find_course_discussion_topic(
    pool: &PgPool,
    course_id: i64,
    topic_id: i64,
) -> Result<Option<DiscussionTopicDatesRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, assignment_id, group_category_id, unlock_at, delayed_post_at, \
           lock_at, only_visible_to_overrides, is_section_specific, workflow_state, migration_id \
         FROM discussion_topics \
         WHERE id = $1 AND context_id = $2 AND context_type = 'Course'",
    )
    .bind(topic_id)
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct DiscussionSectionVisibility {
    pub id: i64,
    pub discussion_topic_id: i64,
    pub course_section_id: i64,
}

/// Active `discussion_topic_section_visibilities` not already covered by a `CourseSection` override.
pub async fn discussion_section_visibilities(
    pool: &PgPool,
    topic_id: i64,
    covered_section_ids: &[i64],
) -> Result<Vec<DiscussionSectionVisibility>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, discussion_topic_id, course_section_id \
         FROM discussion_topic_section_visibilities \
         WHERE discussion_topic_id = $1 AND workflow_state = 'active' \
           AND NOT (course_section_id = ANY($2)) \
         ORDER BY id",
    )
    .bind(topic_id)
    .bind(covered_section_ids)
    .fetch_all(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct QuizDatesRow {
    pub id: i64,
    pub context_id: i64,
    pub assignment_id: Option<i64>,
    pub due_at: Option<crate::civil_date::WideTime>,
    pub unlock_at: Option<crate::civil_date::WideTime>,
    pub lock_at: Option<crate::civil_date::WideTime>,
    pub only_visible_to_overrides: bool,
    pub workflow_state: String,
    pub migration_id: Option<String>,
    pub version_number: Option<i32>,
}

/// Find an active quiz in a course (`@context.active_quizzes.find`).
pub async fn find_course_quiz(
    pool: &PgPool,
    course_id: i64,
    quiz_id: i64,
) -> Result<Option<QuizDatesRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, assignment_id, due_at, unlock_at, lock_at, \
           only_visible_to_overrides, workflow_state, migration_id, \
           (SELECT COALESCE(MAX(number), 0)::int FROM versions \
            WHERE versionable_type = 'Quizzes::Quiz' AND versionable_id = quizzes.id) AS version_number \
         FROM quizzes \
         WHERE id = $1 AND context_id = $2 AND context_type = 'Course' \
           AND workflow_state <> 'deleted'",
    )
    .bind(quiz_id)
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// Load `(user_id, name)` for adhoc override student name decoration (`include_names: true`).
pub async fn user_names_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, name FROM users WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// Load `(context_module_id, name)` for override `context_module_name` decoration.
pub async fn context_module_names_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, name FROM context_modules WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// Load child overrides (for checkpoint `sub_assignment_due_dates` or `peer_review_dates`).
#[derive(Debug, Clone, FromRow)]
pub struct ChildOverrideInfo {
    pub id: i64,
    pub parent_override_id: i64,
    pub assignment_id: Option<i64>,
    pub sub_assignment_tag: Option<String>,
    pub assignment_type: Option<String>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
}

pub async fn child_overrides_for_parents(
    pool: &PgPool,
    parent_override_ids: &[i64],
) -> Result<Vec<ChildOverrideInfo>, sqlx::Error> {
    if parent_override_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT ao.id, ao.parent_override_id, ao.assignment_id, \
           a.sub_assignment_tag, a.type AS assignment_type, \
           ao.due_at, ao.unlock_at, ao.lock_at \
         FROM assignment_overrides ao \
         LEFT JOIN assignments a ON a.id = ao.assignment_id \
         WHERE ao.parent_override_id = ANY($1) AND ao.workflow_state = 'active' \
         ORDER BY ao.id",
    )
    .bind(parent_override_ids)
    .fetch_all(pool)
    .await
}

/// Load active `SubAssignment` rows for a parent assignment (for `checkpoints` in `date_details`).
#[derive(Debug, Clone, FromRow)]
pub struct SubAssignmentDatesRow {
    pub id: i64,
    pub title: Option<String>,
    pub sub_assignment_tag: Option<String>,
    pub points_possible: Option<f64>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub only_visible_to_overrides: bool,
}

pub async fn sub_assignments_for_parent(
    pool: &PgPool,
    parent_assignment_id: i64,
) -> Result<Vec<SubAssignmentDatesRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, sub_assignment_tag, points_possible, due_at, unlock_at, lock_at, only_visible_to_overrides \
         FROM assignments \
         WHERE parent_assignment_id = $1 AND type = 'SubAssignment' AND workflow_state <> 'deleted' \
         ORDER BY id",
    )
    .bind(parent_assignment_id)
    .fetch_all(pool)
    .await
}

/// Load active `PeerReviewSubAssignment` row for a parent assignment.
#[derive(Debug, Clone, FromRow)]
pub struct PeerReviewSubDatesRow {
    pub id: i64,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub only_visible_to_overrides: bool,
}

pub async fn peer_review_sub_for_parent(
    pool: &PgPool,
    parent_assignment_id: i64,
) -> Result<Option<PeerReviewSubDatesRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, due_at, unlock_at, lock_at, only_visible_to_overrides \
         FROM assignments \
         WHERE parent_assignment_id = $1 AND type = 'PeerReviewSubAssignment' \
           AND workflow_state <> 'deleted' \
         LIMIT 1",
    )
    .bind(parent_assignment_id)
    .fetch_optional(pool)
    .await
}

/// Load `CourseSection` names by IDs (for overrides on non-assignment objects).
pub async fn section_names_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, name FROM course_sections WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// Load groups by IDs for override rendering.
pub async fn groups_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<GroupLookup>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, context_id, context_type, group_category_id, name, non_collaborative, workflow_state \
         FROM groups WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// Update `unlock_at`, `lock_at`, `only_visible_to_overrides` on an ungraded wiki page.
pub async fn update_wiki_page_dates(
    pool: &PgPool,
    page_id: i64,
    unlock_at: Option<crate::civil_date::WideTime>,
    lock_at: Option<crate::civil_date::WideTime>,
    only_visible_to_overrides: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE wiki_pages SET unlock_at = $1, lock_at = $2, \
           only_visible_to_overrides = $3, updated_at = $4 \
         WHERE id = $5",
    )
    .bind(unlock_at)
    .bind(lock_at)
    .bind(only_visible_to_overrides)
    .bind(now)
    .bind(page_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Update `unlock_at`/`delayed_post_at`, `lock_at`, `only_visible_to_overrides` on an ungraded discussion topic.
pub async fn update_discussion_topic_dates(
    pool: &PgPool,
    topic_id: i64,
    unlock_at: Option<crate::civil_date::WideTime>,
    lock_at: Option<crate::civil_date::WideTime>,
    only_visible_to_overrides: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE discussion_topics SET unlock_at = $1, delayed_post_at = $1, lock_at = $2, \
           only_visible_to_overrides = $3, updated_at = $4 \
         WHERE id = $5",
    )
    .bind(unlock_at)
    .bind(lock_at)
    .bind(only_visible_to_overrides)
    .bind(now)
    .bind(topic_id)
    .execute(pool)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// AssignmentGroupsController#reorder_assignments & AssignmentsController#index
// ---------------------------------------------------------------------------

/// Return `(id, assignment_group_id)` for active assignments in `course_id` matching `ids`.
pub async fn active_assignment_groups_for_ids(
    pool: &PgPool,
    course_id: i64,
    ids: &[i64],
) -> Result<Vec<(i64, Option<i64>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, assignment_group_id FROM assignments \
         WHERE context_id = $1 AND context_type = 'Course' AND type = 'Assignment' \
           AND workflow_state <> 'deleted' AND id = ANY($2)",
    )
    .bind(course_id)
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// Whether any assignment or quiz in `ids` has a `master_courses_child_content_tags` row.
pub async fn any_blueprint_child_for_assignments(
    pool: &PgPool,
    ids: &[i64],
) -> Result<bool, sqlx::Error> {
    if ids.is_empty() {
        return Ok(false);
    }
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM master_courses_child_content_tags \
           WHERE (content_type = 'Assignment' AND content_id = ANY($1)) \
              OR (content_type = 'Quizzes::Quiz' AND content_id IN ( \
                    SELECT id FROM quizzes WHERE assignment_id = ANY($1) AND workflow_state <> 'deleted' \
                 )) \
         )",
    )
    .bind(ids)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Move assignments/quizzes in `order` into `target_group_id`, apply `acts_as_list#update_order`,
/// touch affected groups, and return active assignment IDs in `target_group_id` ordered by
/// `(position, due_at, title)`.
pub async fn reorder_group_assignments(
    pool: &PgPool,
    course_id: i64,
    target_group_id: i64,
    order: &[i64],
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    let mut tx = crate::shards::begin_translated(pool, course_id).await?;
    let mut done_ids: Vec<i64> = Vec::new();
    for &id in order {
        if id > 0 && !done_ids.contains(&id) {
            done_ids.push(id);
        }
    }

    let mut group_ids: Vec<i64> = vec![target_group_id];
    if !done_ids.is_empty() {
        let src_groups: Vec<Option<i64>> = sqlx::query_scalar(
            "SELECT DISTINCT assignment_group_id FROM assignments \
             WHERE context_id = $1 AND context_type = 'Course' AND type = 'Assignment' \
               AND id = ANY($2)",
        )
        .bind(course_id)
        .bind(&done_ids)
        .fetch_all(&mut *tx)
        .await?;
        for gid in src_groups.into_iter().flatten() {
            if !group_ids.contains(&gid) {
                group_ids.push(gid);
            }
        }

        // Move active assignments whose group differs.
        sqlx::query(
            "UPDATE assignments SET assignment_group_id = $1, updated_at = $2 \
             WHERE context_id = $3 AND context_type = 'Course' AND type = 'Assignment' \
               AND workflow_state <> 'deleted' AND id = ANY($4) \
               AND (assignment_group_id IS NULL OR assignment_group_id <> $1)",
        )
        .bind(target_group_id)
        .bind(now)
        .bind(course_id)
        .bind(&done_ids)
        .execute(&mut *tx)
        .await?;

        // Move active quizzes whose group differs.
        sqlx::query(
            "UPDATE quizzes SET assignment_group_id = $1, updated_at = $2 \
             WHERE context_id = $3 AND context_type = 'Course' \
               AND workflow_state <> 'deleted' AND assignment_id = ANY($4) \
               AND (assignment_group_id IS NULL OR assignment_group_id <> $1)",
        )
        .bind(target_group_id)
        .bind(now)
        .bind(course_id)
        .bind(&done_ids)
        .execute(&mut *tx)
        .await?;

        // `acts_as_list#update_order(order)` scoped to `assignment_group_id = target_group_id`.
        let rows: Vec<(i64, Option<i32>)> = sqlx::query_as(
            "SELECT id, position FROM assignments \
             WHERE assignment_group_id = $1 AND type = 'Assignment' \
             ORDER BY position NULLS LAST, due_at NULLS LAST, title NULLS LAST, id",
        )
        .bind(target_group_id)
        .fetch_all(&mut *tx)
        .await?;

        let moving_positions: Vec<Option<i32>> = rows
            .iter()
            .filter(|(id, _)| done_ids.contains(id))
            .map(|(_, pos)| *pos)
            .collect();

        for (id, cur_pos) in &rows {
            let new_pos = if let Some(idx) = done_ids.iter().position(|&d| d == *id) {
                Some((idx + 1) as i32)
            } else if let Some(p) = *cur_pos {
                let mut shifted = p;
                for (i, mp) in moving_positions.iter().enumerate() {
                    if let Some(mpos) = *mp {
                        if p <= mpos {
                            shifted = p + (moving_positions.len() - i) as i32;
                            break;
                        }
                    }
                }
                Some(shifted)
            } else {
                None
            };
            if new_pos != *cur_pos {
                sqlx::query("UPDATE assignments SET position = $1 WHERE id = $2")
                    .bind(new_pos)
                    .bind(*id)
                    .execute(&mut *tx)
                    .await?;
            }
        }
    }

    sqlx::query("UPDATE assignment_groups SET updated_at = $1 WHERE id = ANY($2)")
        .bind(now)
        .bind(&group_ids)
        .execute(&mut *tx)
        .await?;

    let active_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM assignments \
         WHERE assignment_group_id = $1 AND type = 'Assignment' AND workflow_state <> 'deleted' \
         ORDER BY position, due_at, title",
    )
    .bind(target_group_id)
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(active_ids)
}

/// Course fields needed by `assignments#index` HTML beyond `page_env_store::CourseEnvRow`.
#[derive(Debug, Clone, FromRow)]
pub struct CourseIndexMeta {
    pub group_weighting_scheme: Option<String>,
    pub grading_standard_id: Option<i64>,
    pub enrollment_term_id: Option<i64>,
}

pub async fn course_index_meta(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<CourseIndexMeta>, sqlx::Error> {
    sqlx::query_as(
        "SELECT group_weighting_scheme, grading_standard_id, enrollment_term_id \
         FROM courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// All `Assignment` IDs in a course (matching `@context.assignments` in `set_js_assignment_data`).
pub async fn course_all_assignment_ids(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM assignments \
         WHERE context_id = $1 AND context_type = 'Course' AND type = 'Assignment' \
         ORDER BY id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn active_assignment_count(
    pool: &PgPool,
    course_id: i64,
) -> Result<i64, sqlx::Error> {
    let (count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM assignments \
         WHERE context_id = $1 AND context_type = 'Course' AND type = 'Assignment' \
           AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    Ok(count)
}

pub async fn active_assignment_group_count(
    pool: &PgPool,
    course_id: i64,
) -> Result<i64, sqlx::Error> {
    let (count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM assignment_groups \
         WHERE context_id = $1 AND context_type = 'Course' AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    Ok(count)
}

pub async fn observer_info(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<(bool, Vec<i64>), sqlx::Error> {
    let has_been: bool = sqlx::query_scalar(
        "SELECT EXISTS ( \
           SELECT 1 FROM enrollments \
           WHERE course_id = $1 AND user_id = $2 \
             AND type = 'ObserverEnrollment' AND workflow_state <> 'deleted' \
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    let observed: Vec<i64> = sqlx::query_scalar(
        "SELECT associated_user_id FROM enrollments \
         WHERE course_id = $1 AND user_id = $2 \
           AND type = 'ObserverEnrollment' \
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
           AND associated_user_id IS NOT NULL",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok((has_been, observed))
}

/// Whether any active `post_grades` LTI tool is installed for the course or account chain.
pub async fn has_post_grades_lti_tool(
    pool: &PgPool,
    course_id: i64,
    account_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM context_external_tools \
           WHERE workflow_state <> 'deleted' \
             AND ((context_type = 'Course' AND context_id = $1) \
                  OR (context_type = 'Account' AND context_id = ANY($2))) \
             AND settings LIKE '%post_grades%' \
         )",
    )
    .bind(course_id)
    .bind(account_ids)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Whether any non-void `quiz_lti` external tool exists for the course or account chain.
pub async fn has_quiz_lti_tool(
    pool: &PgPool,
    course_id: i64,
    account_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM context_external_tools \
           WHERE workflow_state <> 'deleted' \
             AND ((context_type = 'Course' AND context_id = $1) \
                  OR (context_type = 'Account' AND context_id = ANY($2))) \
             AND (tool_id = 'Quizzes 2' OR settings LIKE '%quiz_lti%') \
             AND COALESCE(url, '') <> 'http://void.url.inseng.net' \
         )",
    )
    .bind(course_id)
    .bind(account_ids)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Whether any account in the chain has a `default_grading_standard_id` configured.
pub async fn account_chain_has_default_grading_standard(
    pool: &PgPool,
    account_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    if account_ids.is_empty() {
        return Ok(false);
    }
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM accounts \
           WHERE id = ANY($1) AND grading_standard_id IS NOT NULL \
         )",
    )
    .bind(account_ids)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Whether `course_id` has an active (non-deleted) blueprint child subscription.
pub async fn course_is_blueprint_child(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM master_courses_child_subscriptions \
           WHERE child_course_id = $1 AND workflow_state <> 'deleted' \
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Whether `course_id` has any graded or excused submission whose enrollment score
/// might be asserted synchronously in test mode after an override or assignment write.
pub async fn course_has_graded_submissions(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM submissions s \
           JOIN assignments a ON a.id = s.assignment_id \
           WHERE a.context_id = $1 AND a.context_type = 'Course' \
             AND a.workflow_state <> 'deleted' \
             AND s.workflow_state <> 'deleted' \
             AND (s.score IS NOT NULL OR s.grade IS NOT NULL OR COALESCE(s.excused, false)) \
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

// ---------------------------------------------------------------------------
// HTML pages, web actions, date_details updates & convert_tag_overrides
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, FromRow)]
pub struct AssignmentPageRow {
    pub id: i64,
    pub title: Option<String>,
    pub workflow_state: String,
    pub submission_types: Option<String>,
    pub quiz_id: Option<i64>,
    pub discussion_topic_id: Option<i64>,
    pub moderated_grading: bool,
    pub anonymous_grading: bool,
    pub grades_published_at: Option<NaiveDateTime>,
    pub final_grader_id: Option<i64>,
    pub grader_names_visible_to_final_grader: bool,
    pub grader_comments_visible_to_graders: bool,
    pub graders_anonymous_to_graders: bool,
    pub muted: bool,
    pub peer_reviews: bool,
    pub root_account_id: Option<i64>,
}

pub async fn find_assignment_for_page(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
) -> Result<Option<AssignmentPageRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, a.title, a.workflow_state, a.submission_types, \
                (SELECT q.id FROM quizzes q WHERE q.assignment_id = a.id AND q.workflow_state <> 'deleted' LIMIT 1) AS quiz_id, \
                (SELECT dt.id FROM discussion_topics dt WHERE dt.assignment_id = a.id AND dt.workflow_state <> 'deleted' LIMIT 1) AS discussion_topic_id, \
                COALESCE(a.moderated_grading, false) AS moderated_grading, \
                COALESCE(a.anonymous_grading, false) AS anonymous_grading, \
                a.grades_published_at, a.final_grader_id, \
                COALESCE(a.grader_names_visible_to_final_grader, false) AS grader_names_visible_to_final_grader, \
                COALESCE(a.grader_comments_visible_to_graders, false) AS grader_comments_visible_to_graders, \
                COALESCE(a.graders_anonymous_to_graders, false) AS graders_anonymous_to_graders, \
                COALESCE(a.muted, false) AS muted, \
                COALESCE(a.peer_reviews, false) AS peer_reviews, \
                a.root_account_id \
         FROM assignments a \
         WHERE a.id = $1 AND a.context_id = $2 AND a.context_type = 'Course' \
           AND a.type = 'Assignment'",
    )
    .bind(assignment_id)
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct ModerationGraderRow {
    pub id: i64,
    pub user_id: i64,
    pub anonymous_id: String,
    pub slot_taken: bool,
    pub user_short_name: Option<String>,
}

pub async fn moderation_graders_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Vec<ModerationGraderRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT mg.id, mg.user_id, mg.anonymous_id, mg.slot_taken, \
                COALESCE(u.short_name, u.name) AS user_short_name \
         FROM moderation_graders mg \
         JOIN users u ON u.id = mg.user_id \
         WHERE mg.assignment_id = $1 \
         ORDER BY mg.id ASC",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

pub async fn active_instructor_user_ids(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments \
         WHERE course_id = $1 \
           AND type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment') \
           AND workflow_state NOT IN ('inactive', 'completed', 'deleted', 'invited')",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn user_has_active_student_enrollment(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM enrollments \
           WHERE course_id = $1 AND user_id = $2 \
             AND type IN ('StudentEnrollment', 'StudentViewEnrollment') \
             AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

pub async fn user_is_active_observer(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM enrollments \
           WHERE course_id = $1 AND user_id = $2 \
             AND type = 'ObserverEnrollment' \
             AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

pub async fn course_restrict_quantitative_data(
    pool: &PgPool,
    course_id: i64,
    _account_id: i64,
) -> Result<bool, sqlx::Error> {
    let settings: Option<Option<String>> =
        sqlx::query_scalar("SELECT settings FROM courses WHERE id = $1")
            .bind(course_id)
            .fetch_optional(pool)
            .await?;
    let raw = settings.flatten().unwrap_or_default();
    Ok(raw.contains("restrict_quantitative_data: true"))
}

#[derive(Debug, Clone, FromRow)]
pub struct AssessmentRequestBasic {
    pub id: i64,
    pub workflow_state: String,
    pub peer_review_sub_assignment_id: Option<i64>,
    pub assessor_id: i64,
}

pub async fn find_assessment_request_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
    request_id: i64,
) -> Result<Option<AssessmentRequestBasic>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ar.id, ar.workflow_state, ar.peer_review_sub_assignment_id, ar.assessor_id \
         FROM assessment_requests ar \
         JOIN submissions s ON s.id = ar.asset_id AND ar.asset_type = 'Submission' \
         WHERE ar.id = $1 AND s.assignment_id = $2",
    )
    .bind(request_id)
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

pub async fn delete_assessment_request_by_id(
    pool: &PgPool,
    request_id: i64,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, request_id).await?;
    sqlx::query("DELETE FROM assessment_requests WHERE id = $1")
        .bind(scope.stored(request_id)?)
        .execute(&mut *scope.tx)
        .await?;
    // `send_to_streams`' destroy: the item and its instances on its own shard
    sqlx::query(
        "DELETE FROM stream_item_instances WHERE stream_item_id IN ( \
           SELECT id FROM stream_items WHERE asset_type = 'AssessmentRequest' AND asset_id = $1)",
    )
    .bind(scope.stored(request_id)?)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query("DELETE FROM stream_items WHERE asset_type = 'AssessmentRequest' AND asset_id = $1")
        .bind(scope.stored(request_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
/// `update_params["time_zone_edited"] = Time.zone.name`.
pub async fn set_assignment_time_zone_edited(pool: &PgPool, assignment_id: i64, zone: &str) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query("UPDATE assignments SET time_zone_edited = $1 WHERE id = $2")
        .bind(zone)
        .bind(scope.stored(assignment_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn update_assignment_dates_only(
    pool: &PgPool,
    assignment_id: i64,
    due_at: Option<impl Into<crate::civil_date::WideTime>>,
    unlock_at: Option<impl Into<crate::civil_date::WideTime>>,
    lock_at: Option<impl Into<crate::civil_date::WideTime>>,
    all_day: bool,
    all_day_date: Option<impl Into<crate::civil_date::CivilDate>>,
    only_visible_to_overrides: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query(
        "UPDATE assignments SET \
           due_at = $1, unlock_at = $2, lock_at = $3, \
           all_day = $4, all_day_date = $5, only_visible_to_overrides = $6, \
           updated_at = $7 \
         WHERE id = $8",
    )
    .bind(due_at.map(Into::into))
    .bind(unlock_at.map(Into::into))
    .bind(lock_at.map(Into::into))
    .bind(all_day)
    .bind(all_day_date.map(Into::into))
    .bind(only_visible_to_overrides)
    .bind(now)
    .bind(scope.stored(assignment_id)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn update_quiz_dates_only(
    pool: &PgPool,
    quiz_id: i64,
    assignment_id: Option<i64>,
    due_at: Option<crate::civil_date::WideTime>,
    unlock_at: Option<crate::civil_date::WideTime>,
    lock_at: Option<crate::civil_date::WideTime>,
    only_visible_to_overrides: bool,
    leading: &[&str],
    now: NaiveDateTime,
    in_zone: impl FnOnce(&mut crate::assignment_versions::RowAttrs),
) -> Result<(), sqlx::Error> {
    let before = crate::quiz_versions::snapshot(pool, quiz_id).await?;
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id.unwrap_or(0)).await?;
    sqlx::query(
        "UPDATE quizzes SET \
           due_at = $1, unlock_at = $2, lock_at = $3, \
           only_visible_to_overrides = $4, updated_at = $5 \
         WHERE id = $6",
    )
    .bind(due_at)
    .bind(unlock_at)
    .bind(lock_at)
    .bind(only_visible_to_overrides)
    .bind(now)
    .bind(scope.stored(quiz_id)?)
    .execute(&mut *scope.tx)
    .await?;

    if let Some(aid) = assignment_id {
        sqlx::query(
            "UPDATE assignments SET \
               due_at = $1, unlock_at = $2, lock_at = $3, \
               only_visible_to_overrides = $4, updated_at = $5 \
             WHERE id = $6",
        )
        .bind(due_at)
        .bind(unlock_at)
        .bind(lock_at)
        .bind(only_visible_to_overrides)
        .bind(now)
        .bind(aid)
        .execute(&mut *scope.tx)
        .await?;
    }
    scope.tx.commit().await?;
    // `quiz.update!(params)`: `set_defaults` + `simply_versioned` with Rails' attribute key order
    crate::quiz_versions::after_save_in_zone(pool, Some(&before), quiz_id, now, leading, in_zone).await?;
    Ok(())
}

#[derive(Debug, Clone, FromRow)]
pub struct TagOverrideRow {
    pub id: i64,
    pub set_id: Option<i64>,
    pub assignment_id: Option<i64>,
    pub quiz_id: Option<i64>,
    pub wiki_page_id: Option<i64>,
    pub discussion_topic_id: Option<i64>,
    pub attachment_id: Option<i64>,
    pub context_module_id: Option<i64>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub parent_override_id: Option<i64>,
    pub unassign_item: bool,
}

fn valid_override_col(col_name: &str) -> &'static str {
    match col_name {
        "assignment_id" => "assignment_id",
        "quiz_id" => "quiz_id",
        "wiki_page_id" => "wiki_page_id",
        "discussion_topic_id" => "discussion_topic_id",
        _ => "assignment_id",
    }
}

pub async fn find_tag_overrides_for_object(
    pool: &PgPool,
    col_name: &str,
    object_id: i64,
) -> Result<Vec<TagOverrideRow>, sqlx::Error> {
    let col = valid_override_col(col_name);
    let sql = format!(
        "SELECT ao.id, ao.set_id, ao.assignment_id, ao.quiz_id, ao.wiki_page_id, \
                ao.discussion_topic_id, ao.attachment_id, ao.context_module_id, \
                ao.due_at, ao.unlock_at, ao.lock_at, ao.parent_override_id, \
                COALESCE(ao.unassign_item, false) AS unassign_item \
         FROM assignment_overrides ao \
         JOIN groups g ON g.id = ao.set_id \
         WHERE ao.{col} = $1 AND ao.workflow_state = 'active' \
           AND ao.set_type = 'Group' AND g.non_collaborative = true \
         ORDER BY ao.id ASC"
    );
    sqlx::query_as(&sql).bind(object_id).fetch_all(pool).await
}

pub async fn adhoc_overridden_student_ids(
    pool: &PgPool,
    col_name: &str,
    object_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    let col = valid_override_col(col_name);
    let sql = format!(
        "SELECT DISTINCT aos.user_id \
         FROM assignment_override_students aos \
         JOIN assignment_overrides ao ON ao.id = aos.assignment_override_id \
         WHERE ao.{col} = $1 AND ao.workflow_state = 'active' \
           AND ao.set_type = 'ADHOC' AND aos.workflow_state = 'active'"
    );
    sqlx::query_scalar(&sql).bind(object_id).fetch_all(pool).await
}

pub async fn accepted_group_member_ids(
    pool: &PgPool,
    group_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT user_id FROM group_memberships \
         WHERE group_id = $1 AND workflow_state = 'accepted' \
         ORDER BY id ASC",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await
}

pub async fn convert_tag_overrides_tx(
    pool: &PgPool,
    col_name: &str,
    object_id: i64,
    root_account_id: i64,
    to_create: &[(TagOverrideRow, Vec<i64>)],
    to_delete_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    for (src, student_ids) in to_create {
        let count = student_ids.len();
        let title = if count == 1 {
            "1 student".to_string()
        } else {
            format!("{count} students")
        };
        let (ov_id,): (i64,) = sqlx::query_as(
            "INSERT INTO assignment_overrides ( \
               assignment_id, quiz_id, wiki_page_id, discussion_topic_id, \
               attachment_id, context_module_id, set_type, title, \
               due_at, due_at_overridden, unlock_at, unlock_at_overridden, \
               lock_at, lock_at_overridden, parent_override_id, unassign_item, \
               workflow_state, root_account_id, created_at, updated_at \
             ) VALUES ( \
               $1, $2, $3, $4, $5, $6, 'ADHOC', $7, \
               $8, $9, $10, $11, $12, $13, $14, $15, \
               'active', $16, $17, $17 \
             ) RETURNING id",
        )
        .bind(src.assignment_id)
        .bind(src.quiz_id)
        .bind(src.wiki_page_id)
        .bind(src.discussion_topic_id)
        .bind(src.attachment_id)
        .bind(src.context_module_id)
        .bind(&title)
        .bind(src.due_at)
        .bind(src.due_at.is_some())
        .bind(src.unlock_at)
        .bind(src.unlock_at.is_some())
        .bind(src.lock_at)
        .bind(src.lock_at.is_some())
        .bind(src.parent_override_id)
        .bind(src.unassign_item)
        .bind(scope.stored(root_account_id)?)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await?;

        for &uid in student_ids {
            sqlx::query(
                "INSERT INTO assignment_override_students ( \
                   assignment_override_id, user_id, workflow_state, \
                   assignment_id, quiz_id, wiki_page_id, discussion_topic_id, \
                   attachment_id, context_module_id, root_account_id, created_at, updated_at \
                 ) VALUES ($1, $2, 'active', $3, $4, $5, $6, $7, $8, $9, $10, $10)",
            )
            .bind(ov_id)
            .bind(uid)
            .bind(src.assignment_id)
            .bind(src.quiz_id)
            .bind(src.wiki_page_id)
            .bind(src.discussion_topic_id)
            .bind(src.attachment_id)
            .bind(src.context_module_id)
            .bind(scope.stored(root_account_id)?)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
        }
    }

    if !to_delete_ids.is_empty() {
        sqlx::query(
            "UPDATE assignment_overrides SET workflow_state = 'deleted', updated_at = $2 \
             WHERE id = ANY($1)",
        )
        .bind(scope.stored_slice(to_delete_ids)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }

    let touch_table = match col_name {
        "assignment_id" => Some("assignments"),
        "quiz_id" => Some("quizzes"),
        "wiki_page_id" => Some("wiki_pages"),
        "discussion_topic_id" => Some("discussion_topics"),
        _ => None,
    };
    if let Some(tbl) = touch_table {
        let sql = format!("UPDATE {tbl} SET updated_at = $2 WHERE id = $1");
        sqlx::query(&sql)
            .bind(scope.stored(object_id)?)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}


// ---------------------------------------------------------------------------
// Wave 5: HTML show/new/edit pages & assignment_overrides sync helpers
// ---------------------------------------------------------------------------

/// `Course#participating_instructors.distinct` (`TaEnrollment`, `TeacherEnrollment`,
/// `workflow_state = 'active'`): Rails' `SELECT DISTINCT users.*` with no ORDER BY,
/// so the rows come back in the same order.
pub async fn course_participating_instructors(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(name, '') FROM ( \
           SELECT DISTINCT users.* FROM users \
           INNER JOIN enrollments ON users.id = enrollments.user_id \
           WHERE enrollments.course_id = $1 \
             AND enrollments.type IN ('TaEnrollment', 'TeacherEnrollment') \
             AND enrollments.workflow_state = 'active' \
         ) u",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Active collaborative (non-student-organized, non-differentiation-tag) group categories for a course.
pub async fn course_collaborative_group_categories(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(name, '') FROM group_categories \
         WHERE context_type = 'Course' AND context_id = $1 \
           AND deleted_at IS NULL \
           AND COALESCE(role, '') <> 'student_organized' \
           AND COALESCE(non_collaborative, false) = false \
         ORDER BY id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Whether `assignment_id` has any non-deleted submission with a non-null `submission_type`.
pub async fn assignment_has_submitted_submissions(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM submissions \
           WHERE assignment_id = $1 AND workflow_state <> 'deleted' AND submission_type IS NOT NULL \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Whether any of `account_ids` has Turnitin credentials (a superset of
/// `Account#turnitin_settings` being set somewhere in the chain).
pub async fn accounts_have_turnitin_credentials(
    pool: &PgPool,
    account_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM accounts \
           WHERE id = ANY($1) AND COALESCE(turnitin_account_id, '') <> '' \
             AND turnitin_crypted_secret IS NOT NULL \
         )",
    )
    .bind(account_ids)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Whether `assignment_id` has an active rubric association.
pub async fn assignment_has_active_rubric_association(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM rubric_associations \
           WHERE association_type = 'Assignment' AND association_id = $1 \
             AND workflow_state <> 'deleted' \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Whether `assignment_id` has any active `lti_asset_processors`.
/// An `Lti::AssetProcessor` row as `info_for_display` reads it.
#[derive(Debug, Clone, FromRow)]
pub struct AssetProcessorDisplayRow {
    pub id: i64,
    pub title: Option<String>,
    pub text: Option<String>,
    /// jsonb columns, as text
    pub icon: Option<String>,
    pub window: Option<String>,
    pub iframe: Option<String>,
    pub context_external_tool_id: Option<i64>,
}

/// `assignment.lti_asset_processors.active`, with no ORDER BY as in Rails.
pub async fn assignment_active_asset_processors(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Vec<AssetProcessorDisplayRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, text, icon::text, \"window\"::text AS window, iframe::text, context_external_tool_id \
         FROM lti_asset_processors WHERE assignment_id = $1 AND workflow_state = 'active'",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

pub async fn assignment_has_active_asset_processors(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM lti_asset_processors \
           WHERE assignment_id = $1 AND workflow_state <> 'deleted' \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Whether `assignment_id` has an `assignment_configuration_tool_lookups` row (`tool_settings_tool`).
pub async fn assignment_has_config_tool_lookup(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM assignment_configuration_tool_lookups \
           WHERE assignment_id = $1 \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Whether any active LTI 2.0 `lti_tool_proxies` exist in the course or account chain.
pub async fn course_has_active_lti2_tool_proxy(
    pool: &PgPool,
    course_id: i64,
    account_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM lti_tool_proxies \
           WHERE workflow_state = 'active' \
             AND ((context_type = 'Course' AND context_id = $1) \
                  OR (context_type = 'Account' AND context_id = ANY($2))) \
         )",
    )
    .bind(course_id)
    .bind(account_ids)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Whether `course_id` is a blueprint master course.
pub async fn course_is_blueprint_master(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM master_courses_master_templates \
           WHERE course_id = $1 AND workflow_state <> 'deleted' \
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// If `id` is an active `PeerReviewSubAssignment` in `course_id`, return its `parent_assignment_id`.
pub async fn find_peer_review_sub_parent(
    pool: &PgPool,
    course_id: i64,
    id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT parent_assignment_id FROM assignments \
         WHERE id = $1 AND context_id = $2 AND context_type = 'Course' \
           AND type = 'PeerReviewSubAssignment' AND workflow_state <> 'deleted' \
         LIMIT 1",
    )
    .bind(id)
    .bind(course_id)
    .fetch_optional(pool)
    .await
    .map(Option::flatten)
}

/// Check if an assignment already exists with `lti_context_id`.
pub async fn find_assignment_by_lti_context_id(
    pool: &PgPool,
    lti_context_id: &str,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM assignments WHERE lti_context_id = $1 LIMIT 1",
    )
    .bind(lti_context_id)
    .fetch_optional(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct UserSubmissionPageRow {
    pub id: i64,
    pub submission_type: Option<String>,
    pub workflow_state: String,
    pub grade: Option<String>,
    pub score: Option<f64>,
    pub excused: Option<bool>,
    pub submitted_at: Option<NaiveDateTime>,
    pub graded_at: Option<NaiveDateTime>,
    pub grade_matches_current_submission: Option<bool>,
}

/// Find a user's submission for an assignment (`@assignment.submissions.find_by(user: ...)`).
pub async fn find_user_submission_page(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<Option<UserSubmissionPageRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, submission_type, workflow_state, grade, score, excused, \
                submitted_at, graded_at, grade_matches_current_submission \
         FROM submissions \
         WHERE assignment_id = $1 AND user_id = $2 AND workflow_state <> 'deleted' \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// Non-deleted submissions with `submission_type IS NOT NULL` for sidebar grading counts & download button.
pub async fn assignment_sidebar_submissions(
    pool: &PgPool,
    assignment_id: i64,
    user_ids: &[i64],
) -> Result<Vec<UserSubmissionPageRow>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, submission_type, workflow_state, grade, score, excused, \
                submitted_at, graded_at, grade_matches_current_submission \
         FROM submissions \
         WHERE assignment_id = $1 AND user_id = ANY($2) \
           AND workflow_state <> 'deleted' AND submission_type IS NOT NULL \
         ORDER BY id ASC",
    )
    .bind(assignment_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// All student user IDs in a course (`@context.all_student_enrollments`).
pub async fn course_all_student_user_ids(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments \
         WHERE course_id = $1 \
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment') \
           AND workflow_state NOT IN ('deleted', 'rejected')",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `Course#weighted_grading_periods?` and then `GradingPeriod.for(course)`'s
/// titles and weights, in Rails' unordered SQL: `None` when the course's
/// grading periods aren't weighted (a course has its own active group, or its
/// term's group is inactive or unweighted).
pub async fn weighted_term_grading_periods(
    pool: &PgPool,
    course_id: i64,
    enrollment_term_id: Option<i64>,
) -> Result<Option<Vec<(Option<String>, Option<f64>)>>, sqlx::Error> {
    let course_group: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM grading_period_groups WHERE course_id = $1 AND workflow_state = 'active')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    if course_group {
        return Ok(None);
    }
    let group: Option<(i64, Option<bool>)> = sqlx::query_as(
        "SELECT g.id, g.weighted FROM enrollment_terms t \
         JOIN grading_period_groups g ON g.id = t.grading_period_group_id \
         WHERE t.id = $1 AND g.workflow_state = 'active'",
    )
    .bind(enrollment_term_id)
    .fetch_optional(pool)
    .await?;
    let Some((group_id, Some(true))) = group else {
        return Ok(None);
    };
    let periods = sqlx::query_as(
        "SELECT grading_periods.title, grading_periods.weight FROM grading_periods \
         INNER JOIN grading_period_groups ON grading_periods.grading_period_group_id = grading_period_groups.id \
         WHERE grading_period_groups.id = $1 AND grading_periods.workflow_state = 'active'",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await?;
    Ok(Some(periods))
}

/// `course.apply_enrollment_visibility(course.all_student_enrollments, user)
/// .pluck(:user_id)`, deduplicated: every non-deleted student enrollment the
/// viewer may see.
pub async fn visible_all_student_user_ids(
    pool: &PgPool,
    course_id: i64,
    vis: &crate::gradebook_rows::EnrollmentVisibilityFilter,
) -> Result<Vec<i64>, sqlx::Error> {
    if vis.none {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments \
         WHERE course_id = $1 \
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment') \
           AND workflow_state <> 'deleted' \
           AND ($2 OR type <> 'StudentViewEnrollment') \
           AND ($3::int8[] IS NULL OR course_section_id = ANY($3)) \
           AND ($4::int8[] IS NULL OR user_id = ANY($4))",
    )
    .bind(course_id)
    .bind(vis.allow_student_view)
    .bind(vis.section_ids.as_deref())
    .bind(vis.restricted_user_ids.as_deref())
    .fetch_all(pool)
    .await
}

/// [`visible_all_student_user_ids`] over `@context.student_enrollments`:
/// rejected, completed and inactive enrollments left out too.
pub async fn visible_active_student_user_ids(
    pool: &PgPool,
    course_id: i64,
    vis: &crate::gradebook_rows::EnrollmentVisibilityFilter,
) -> Result<Vec<i64>, sqlx::Error> {
    if vis.none {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments \
         WHERE course_id = $1 \
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment') \
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
           AND ($2 OR type <> 'StudentViewEnrollment') \
           AND ($3::int8[] IS NULL OR course_section_id = ANY($3)) \
           AND ($4::int8[] IS NULL OR user_id = ANY($4))",
    )
    .bind(course_id)
    .bind(vis.allow_student_view)
    .bind(vis.section_ids.as_deref())
    .bind(vis.restricted_user_ids.as_deref())
    .fetch_all(pool)
    .await
}

/// Whether `user_id` has `limit_privileges_to_course_section` on all active enrollments in `course_id`.
pub async fn user_has_limited_section_visibility(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let flags: Vec<bool> = sqlx::query_scalar(
        "SELECT COALESCE(limit_privileges_to_course_section, false) \
         FROM enrollments \
         WHERE course_id = $1 AND user_id = $2 \
           AND workflow_state NOT IN ('deleted', 'rejected', 'inactive', 'completed')",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(!flags.is_empty() && flags.iter().all(|&b| b))
}

/// Whether `assignment_id` has a `submission_reupload` progress row.
pub async fn assignment_has_reupload_progress(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM progresses \
           WHERE context_type = 'Assignment' AND context_id = $1 \
             AND tag = 'submission_reupload' \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// `assignments.submissions_downloads` count.
pub async fn assignment_submissions_downloads(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<i32, sqlx::Error> {
    let count: Option<i32> = sqlx::query_scalar(
        "SELECT COALESCE(submissions_downloads, 0) FROM assignments WHERE id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await?;
    Ok(count.unwrap_or(0))
}

/// Wiki page ID linked to `assignment_id` (if `submission_types == 'wiki_page'`).
pub async fn assignment_wiki_page_id(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM wiki_pages \
         WHERE assignment_id = $1 AND workflow_state <> 'deleted' LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// Count of active course sections in `course_id`.
pub async fn course_active_section_count(
    pool: &PgPool,
    course_id: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM course_sections \
         WHERE course_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `OverrideListPresenter#adhoc_current_override_count_hash`:
/// count of `assignment_override_students` whose user has a current/invited enrollment in `course_id`.
pub async fn adhoc_current_override_counts(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT aos.assignment_override_id, COUNT(*) \
         FROM assignment_override_students aos \
         JOIN assignment_overrides ao ON ao.id = aos.assignment_override_id \
         WHERE ao.assignment_id = $1 AND ao.workflow_state = 'active' \
           AND aos.workflow_state = 'active' \
           AND aos.user_id IN ( \
             SELECT DISTINCT user_id FROM enrollments \
             WHERE course_id = $2 \
               AND workflow_state IN ('active', 'invited', 'creation_pending') \
           ) \
         GROUP BY aos.assignment_override_id",
    )
    .bind(assignment_id)
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Touch `assignments.updated_at = now` after override changes.
pub async fn touch_assignment(
    pool: &PgPool,
    assignment_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query("UPDATE assignments SET updated_at = $2 WHERE id = $1")
        .bind(scope.stored(assignment_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// The `courses` columns `assignments#syllabus` reads.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SyllabusCourse {
    pub name: Option<String>,
    pub syllabus_body: Option<String>,
    pub settings: Option<String>,
    pub group_weighting_scheme: Option<String>,
    pub enrollment_term_id: Option<i64>,
    pub account_id: i64,
    pub root_account_id: i64,
}

pub async fn syllabus_course(pool: &PgPool, course_id: i64) -> Result<SyllabusCourse, sqlx::Error> {
    sqlx::query_as(
        "SELECT name, syllabus_body, settings, group_weighting_scheme, enrollment_term_id, \
                account_id, root_account_id \
         FROM courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `@context.assignment_groups.active.order(:position, name)` for the syllabus sidebar.
pub async fn syllabus_assignment_groups(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<(Option<i32>, Option<String>, Option<f64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT position, name, group_weight FROM assignment_groups \
         WHERE context_id = $1 AND context_type = 'Course' AND workflow_state <> 'deleted' \
         ORDER BY position, name, id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------
// Wave 10: Classic student assignments#show helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, FromRow)]
pub struct StudentSubmissionPageRow {
    pub id: i64,
    pub user_id: i64,
    pub submission_type: Option<String>,
    pub workflow_state: String,
    pub grade: Option<String>,
    pub score: Option<f64>,
    pub excused: Option<bool>,
    pub submitted_at: Option<NaiveDateTime>,
    pub graded_at: Option<NaiveDateTime>,
    pub posted_at: Option<NaiveDateTime>,
    pub posted_comments_at: Option<NaiveDateTime>,
    pub grade_matches_current_submission: Option<bool>,
    pub url: Option<String>,
    pub attempt: Option<i32>,
    pub extra_attempts: Option<i32>,
    pub late_policy_status: Option<String>,
    pub seconds_late_override: Option<i32>,
    pub cached_due_date: Option<NaiveDateTime>,
    pub custom_grade_status_id: Option<i64>,
    pub graded_anonymously: Option<bool>,
    pub proxy_submitter_id: Option<i64>,
    pub attachment_id: Option<i64>,
    pub attachment_ids: Option<String>,
}

pub async fn find_student_submission_for_page(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<Option<StudentSubmissionPageRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, submission_type, workflow_state, grade, score, excused, \
                submitted_at, graded_at, posted_at, posted_comments_at, \
                grade_matches_current_submission, url, attempt, extra_attempts, \
                late_policy_status, seconds_late_override, cached_due_date, \
                custom_grade_status_id, graded_anonymously, proxy_submitter_id, \
                attachment_id, attachment_ids \
         FROM submissions \
         WHERE assignment_id = $1 AND user_id = $2 AND workflow_state <> 'deleted' \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn user_short_name(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COALESCE(NULLIF(short_name, ''), NULLIF(name, ''), '') \
         FROM users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `Assignment#post_manually?` (`post_policy || course.default_post_policy`).
pub async fn assignment_post_manually(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    let asg_pm: Option<bool> = sqlx::query_scalar(
        "SELECT post_manually FROM post_policies \
         WHERE course_id = $1 AND assignment_id = $2 LIMIT 1",
    )
    .bind(course_id)
    .bind(assignment_id)
    .fetch_optional(pool)
    .await?;
    if let Some(pm) = asg_pm {
        return Ok(pm);
    }
    let course_pm: Option<bool> = sqlx::query_scalar(
        "SELECT post_manually FROM post_policies \
         WHERE course_id = $1 AND assignment_id IS NULL LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    Ok(course_pm.unwrap_or(false))
}

pub async fn submission_has_active_rubric_assessment(
    pool: &PgPool,
    submission_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM rubric_assessments ra \
           JOIN rubric_associations ras ON ras.id = ra.rubric_association_id \
           WHERE ra.artifact_type = 'Submission' AND ra.artifact_id = $1 \
             AND ra.assessment_type = 'grading' AND ras.workflow_state = 'active' \
         )",
    )
    .bind(submission_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

#[derive(Debug, Clone, FromRow)]
pub struct SubmissionCommentPageRow {
    pub id: i64,
    pub author_id: Option<i64>,
    pub author_name: Option<String>,
    pub comment: Option<String>,
    pub created_at: NaiveDateTime,
    pub attachment_ids: Option<String>,
    pub anonymous: Option<bool>,
}

pub async fn submission_visible_comments_page(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Vec<SubmissionCommentPageRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, author_id, author_name, comment, created_at, attachment_ids, anonymous \
         FROM submission_comments \
         WHERE submission_id = $1 \
           AND COALESCE(draft, false) = false \
           AND COALESCE(hidden, false) = false \
           AND provisional_grade_id IS NULL \
           AND (workflow_state IS NULL OR workflow_state <> 'deleted') \
         ORDER BY created_at ASC, id ASC",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct SubmissionAttachmentPageRow {
    pub id: i64,
    pub display_name: Option<String>,
    pub content_type: Option<String>,
    pub has_failed_status: bool,
}

pub async fn submission_attachments_page(
    pool: &PgPool,
    attachment_ids: &[i64],
) -> Result<Vec<SubmissionAttachmentPageRow>, sqlx::Error> {
    if attachment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT a.id, a.display_name, a.content_type, \
                EXISTS(SELECT 1 FROM attachment_upload_statuses aus \
                       WHERE aus.attachment_id = a.id) AS has_failed_status \
         FROM attachments a \
         WHERE a.id = ANY($1) AND a.file_state <> 'deleted'",
    )
    .bind(attachment_ids)
    .fetch_all(pool)
    .await
}

pub async fn user_has_active_attachments(
    pool: &PgPool,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM attachments \
           WHERE context_type = 'User' AND context_id = $1 AND file_state = 'available' \
         )",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

pub async fn active_group_category_name(
    pool: &PgPool,
    group_category_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COALESCE(name, '') FROM group_categories \
         WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(group_category_id)
    .fetch_optional(pool)
    .await
}

pub async fn user_group_id_for_category(
    pool: &PgPool,
    group_category_id: i64,
    user_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT g.id FROM groups g \
         JOIN group_memberships gm ON gm.group_id = g.id \
         WHERE g.group_category_id = $1 AND g.workflow_state <> 'deleted' \
           AND gm.user_id = $2 AND gm.workflow_state = 'accepted' \
         ORDER BY g.id ASC LIMIT 1",
    )
    .bind(group_category_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn submission_has_assigned_assessments(
    pool: &PgPool,
    submission_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM assessment_requests \
           WHERE assessor_asset_type = 'Submission' AND assessor_asset_id = $1 \
         )",
    )
    .bind(submission_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

pub async fn user_has_active_student_enrollment_in_account(
    pool: &PgPool,
    account_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM enrollments e \
           JOIN courses c ON c.id = e.course_id \
           WHERE e.user_id = $1 \
             AND e.type = 'StudentEnrollment' \
             AND e.workflow_state = 'active' \
             AND c.account_id = $2 \
         )",
    )
    .bind(user_id)
    .bind(account_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

pub async fn observer_observed_student_count(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<i64, sqlx::Error> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT associated_user_id) FROM enrollments \
         WHERE course_id = $1 AND user_id = $2 AND type = 'ObserverEnrollment' \
           AND workflow_state = 'active' AND associated_user_id IS NOT NULL",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(count)
}

pub async fn course_allows_student_organized_groups(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    let val: Option<bool> = sqlx::query_scalar(
        "SELECT allow_student_organized_groups FROM courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?
    .flatten();
    Ok(val.unwrap_or(true))
}

/// Update `peer_review_submission_required` and/or `peer_review_across_sections`
/// when supplied by `AssignmentsApiController#{create,update}`.
pub async fn update_assignment_peer_review_flags(
    pool: &PgPool,
    assignment_id: i64,
    submission_required: Option<bool>,
    across_sections: Option<bool>,
) -> Result<(), sqlx::Error> {
    if submission_required.is_none() && across_sections.is_none() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE assignments SET \
           peer_review_submission_required = COALESCE($1, peer_review_submission_required), \
           peer_review_across_sections = COALESCE($2, peer_review_across_sections) \
         WHERE id = $3",
    )
    .bind(submission_required)
    .bind(across_sections)
    .bind(assignment_id)
    .execute(pool)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Peer review sub-assignment CRUD & child overrides
// ---------------------------------------------------------------------------

/// Like `assignment_has_submittables_or_tags`, but ignores active `PeerReviewSubAssignment` children.
pub async fn assignment_has_non_peer_review_submittables_or_tags(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT ( \
           EXISTS(SELECT 1 FROM quizzes WHERE assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM discussion_topics WHERE assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM wiki_pages WHERE assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM content_tags WHERE content_type = 'Assignment' AND content_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM content_tags WHERE context_type = 'Assignment' AND context_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM assignments WHERE parent_assignment_id = $1 AND type <> 'PeerReviewSubAssignment' AND workflow_state <> 'deleted') \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Whether completed peer review submissions (`AssessmentRequest.completed_for_assignment`) exist.
pub async fn assignment_has_completed_peer_review_submissions(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM assessment_requests ar \
           JOIN submissions s ON s.id = ar.asset_id \
           WHERE ar.asset_type = 'Submission' \
             AND ar.workflow_state = 'completed' \
             AND s.assignment_id = $1 \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Full active `PeerReviewSubAssignment` row for syncing and updating.
#[derive(Debug, Clone, FromRow)]
pub struct PeerReviewSubFullRow {
    pub id: i64,
    pub context_id: i64,
    pub root_account_id: Option<i64>,
    pub assignment_group_id: Option<i64>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub points_possible: Option<f64>,
    pub grading_type: Option<String>,
    pub workflow_state: String,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub all_day: bool,
    pub all_day_date: Option<NaiveDate>,
    pub only_visible_to_overrides: bool,
    pub omit_from_final_grade: bool,
    pub peer_reviews: bool,
    pub automatic_peer_reviews: bool,
    pub peer_review_count: Option<i32>,
    pub peer_reviews_due_at: Option<crate::civil_date::WideTime>,
    pub peer_reviews_assigned: bool,
    pub intra_group_peer_reviews: bool,
    pub anonymous_peer_reviews: bool,
    pub peer_review_submission_required: bool,
    pub peer_review_across_sections: bool,
    pub group_category_id: Option<i64>,
    pub version_number: Option<i32>,
}

pub async fn find_peer_review_sub_full(
    pool: &PgPool,
    parent_assignment_id: i64,
) -> Result<Option<PeerReviewSubFullRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, root_account_id, assignment_group_id, title, description, \
           points_possible, grading_type, workflow_state, due_at, unlock_at, lock_at, \
           all_day, all_day_date, only_visible_to_overrides, omit_from_final_grade, \
           peer_reviews, automatic_peer_reviews, peer_review_count, peer_reviews_due_at, \
           peer_reviews_assigned, intra_group_peer_reviews, anonymous_peer_reviews, \
           peer_review_submission_required, peer_review_across_sections, group_category_id, \
           (SELECT COALESCE(MAX(number), 0)::int FROM versions \
            WHERE versionable_type = 'Assignment' AND versionable_id = assignments.id) AS version_number \
         FROM assignments \
         WHERE parent_assignment_id = $1 AND type = 'PeerReviewSubAssignment' \
           AND workflow_state <> 'deleted' \
         LIMIT 1",
    )
    .bind(parent_assignment_id)
    .fetch_optional(pool)
    .await
}

pub struct NewPeerReviewSubRow<'a> {
    pub parent_assignment_id: i64,
    pub course_id: i64,
    pub root_account_id: Option<i64>,
    pub assignment_group_id: Option<i64>,
    pub title: &'a str,
    pub description: Option<&'a str>,
    pub points_possible: Option<f64>,
    pub grading_type: &'a str,
    pub workflow_state: &'a str,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub all_day: bool,
    pub all_day_date: Option<NaiveDate>,
    pub omit_from_final_grade: bool,
    pub peer_reviews: bool,
    pub automatic_peer_reviews: bool,
    pub peer_review_count: Option<i32>,
    pub peer_reviews_due_at: Option<crate::civil_date::WideTime>,
    pub peer_reviews_assigned: bool,
    pub intra_group_peer_reviews: bool,
    pub anonymous_peer_reviews: bool,
    pub peer_review_submission_required: bool,
    pub peer_review_across_sections: bool,
    pub group_category_id: Option<i64>,
    pub lti_context_id: &'a str,
    pub now: NaiveDateTime,
}

/// Create a `PeerReviewSubAssignment` row and link existing `assessment_requests`.
pub async fn create_peer_review_sub_assignment(
    pool: &PgPool,
    input: &NewPeerReviewSubRow<'_>,
) -> Result<i64, sqlx::Error> {
    let mut tx = crate::shards::begin_translated(pool, input.course_id).await?;
    let max_pos: Option<i32> = if let Some(gid) = input.assignment_group_id {
        sqlx::query_scalar(
            "SELECT MAX(position) FROM assignments WHERE assignment_group_id = $1",
        )
        .bind(gid)
        .fetch_one(&mut *tx)
        .await?
    } else {
        None
    };
    let position = max_pos.unwrap_or(0) + 1;

    let (id,): (i64,) = sqlx::query_as(
        "INSERT INTO assignments ( \
           context_id, context_type, root_account_id, assignment_group_id, type, \
           parent_assignment_id, has_sub_assignments, title, description, position, \
           points_possible, grading_type, submission_types, workflow_state, \
           due_at, unlock_at, lock_at, all_day, all_day_date, \
           only_visible_to_overrides, omit_from_final_grade, hide_in_gradebook, post_to_sis, \
           peer_reviews, automatic_peer_reviews, peer_review_count, peer_reviews_due_at, \
           peer_reviews_assigned, intra_group_peer_reviews, anonymous_peer_reviews, \
           peer_review_submission_required, peer_review_across_sections, group_category_id, \
           grade_group_students_individually, important_dates, lti_context_id, \
           muted, could_be_locked, created_at, updated_at \
         ) VALUES ( \
           $1, 'Course', $2, $3, 'PeerReviewSubAssignment', \
           $4, false, $5, $6, $7, \
           $8, $9, 'peer_review', $10, \
           $11, $12, $13, $14, $15, \
           false, $16, false, false, \
           $17, $18, $19, $20, \
           $21, $22, $23, \
           $24, $25, $26, \
           false, false, $27, \
           true, false, $28, $28 \
         ) RETURNING id",
    )
    .bind(input.course_id)
    .bind(input.root_account_id)
    .bind(input.assignment_group_id)
    .bind(input.parent_assignment_id)
    .bind(input.title)
    .bind(input.description)
    .bind(position)
    .bind(input.points_possible)
    .bind(input.grading_type)
    .bind(input.workflow_state)
    .bind(input.due_at)
    .bind(input.unlock_at)
    .bind(input.lock_at)
    .bind(input.all_day)
    .bind(input.all_day_date)
    .bind(input.omit_from_final_grade)
    .bind(input.peer_reviews)
    .bind(input.automatic_peer_reviews)
    .bind(input.peer_review_count)
    .bind(input.peer_reviews_due_at)
    .bind(input.peer_reviews_assigned)
    .bind(input.intra_group_peer_reviews)
    .bind(input.anonymous_peer_reviews)
    .bind(input.peer_review_submission_required)
    .bind(input.peer_review_across_sections)
    .bind(input.group_category_id)
    .bind(input.lti_context_id)
    .bind(input.now)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE assessment_requests SET peer_review_sub_assignment_id = $1 \
         WHERE asset_type = 'Submission' \
           AND asset_id IN (SELECT id FROM submissions WHERE assignment_id = $2)",
    )
    .bind(id)
    .bind(input.parent_assignment_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(id)
}

pub struct UpdatePeerReviewSubRow<'a> {
    pub id: i64,
    pub assignment_group_id: Option<i64>,
    pub title: &'a str,
    pub description: Option<&'a str>,
    pub points_possible: Option<f64>,
    pub grading_type: &'a str,
    pub workflow_state: &'a str,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub all_day: bool,
    pub all_day_date: Option<NaiveDate>,
    pub omit_from_final_grade: bool,
    pub peer_reviews: bool,
    pub automatic_peer_reviews: bool,
    pub peer_review_count: Option<i32>,
    pub peer_reviews_due_at: Option<crate::civil_date::WideTime>,
    pub peer_reviews_assigned: bool,
    pub intra_group_peer_reviews: bool,
    pub anonymous_peer_reviews: bool,
    pub peer_review_submission_required: bool,
    pub peer_review_across_sections: bool,
    pub group_category_id: Option<i64>,
    pub now: NaiveDateTime,
}

pub async fn update_peer_review_sub_assignment(
    pool: &PgPool,
    input: &UpdatePeerReviewSubRow<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE assignments SET \
           assignment_group_id = $1, title = $2, description = $3, \
           points_possible = $4, grading_type = $5, workflow_state = $6, \
           due_at = $7, unlock_at = $8, lock_at = $9, all_day = $10, all_day_date = $11, \
           omit_from_final_grade = $12, peer_reviews = $13, automatic_peer_reviews = $14, \
           peer_review_count = $15, peer_reviews_due_at = $16, peer_reviews_assigned = $17, \
           intra_group_peer_reviews = $18, anonymous_peer_reviews = $19, \
           peer_review_submission_required = $20, peer_review_across_sections = $21, \
           group_category_id = $22, updated_at = $23 \
         WHERE id = $24",
    )
    .bind(input.assignment_group_id)
    .bind(input.title)
    .bind(input.description)
    .bind(input.points_possible)
    .bind(input.grading_type)
    .bind(input.workflow_state)
    .bind(input.due_at)
    .bind(input.unlock_at)
    .bind(input.lock_at)
    .bind(input.all_day)
    .bind(input.all_day_date)
    .bind(input.omit_from_final_grade)
    .bind(input.peer_reviews)
    .bind(input.automatic_peer_reviews)
    .bind(input.peer_review_count)
    .bind(input.peer_reviews_due_at)
    .bind(input.peer_reviews_assigned)
    .bind(input.intra_group_peer_reviews)
    .bind(input.anonymous_peer_reviews)
    .bind(input.peer_review_submission_required)
    .bind(input.peer_review_across_sections)
    .bind(input.group_category_id)
    .bind(input.now)
    .bind(input.id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Soft-delete a `PeerReviewSubAssignment`, its overrides, and unlink `assessment_requests`.
pub async fn soft_delete_peer_review_sub_assignment(
    pool: &PgPool,
    pr_sub_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut tx = crate::shards::begin_translated(pool, pr_sub_id).await?;
    sqlx::query(
        "UPDATE assignment_override_students SET workflow_state = 'deleted', updated_at = $1 \
         WHERE assignment_id = $2 AND workflow_state = 'active'",
    )
    .bind(now)
    .bind(pr_sub_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE assignment_overrides SET workflow_state = 'deleted', updated_at = $1 \
         WHERE assignment_id = $2 AND workflow_state = 'active'",
    )
    .bind(now)
    .bind(pr_sub_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE assignments SET workflow_state = 'deleted', updated_at = $1 WHERE id = $2",
    )
    .bind(now)
    .bind(pr_sub_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE assessment_requests SET peer_review_sub_assignment_id = NULL \
         WHERE peer_review_sub_assignment_id = $1",
    )
    .bind(pr_sub_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}

pub async fn soft_delete_allocation_rules(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE allocation_rules SET workflow_state = 'deleted' WHERE assignment_id = $1",
    )
    .bind(assignment_id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn touch_assessment_requests_for_assignment(
    pool: &PgPool,
    assignment_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE assessment_requests SET updated_at = $1 \
         WHERE asset_type = 'Submission' \
           AND asset_id IN (SELECT id FROM submissions WHERE assignment_id = $2)",
    )
    .bind(now)
    .bind(assignment_id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn update_assignment_only_visible_to_overrides(
    pool: &PgPool,
    assignment_id: i64,
    only_visible: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE assignments SET only_visible_to_overrides = $1, updated_at = $2 WHERE id = $3",
    )
    .bind(only_visible)
    .bind(now)
    .bind(assignment_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Whether an override has active child overrides NOT belonging to a `PeerReviewSubAssignment`.
pub async fn override_has_non_peer_review_children(
    pool: &PgPool,
    override_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM assignment_overrides ao \
           LEFT JOIN assignments a ON a.id = ao.assignment_id \
           WHERE ao.parent_override_id = $1 AND ao.workflow_state = 'active' \
             AND COALESCE(a.type, '') <> 'PeerReviewSubAssignment' \
         )",
    )
    .bind(override_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// Soft-delete an override along with any active `PeerReviewSubAssignment` child overrides.
pub async fn destroy_override_and_peer_review_children(
    pool: &PgPool,
    override_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut tx = crate::shards::begin_translated(pool, override_id).await?;
    let child_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT ao.id FROM assignment_overrides ao \
         JOIN assignments a ON a.id = ao.assignment_id \
         WHERE ao.parent_override_id = $1 AND ao.workflow_state = 'active' \
           AND a.type = 'PeerReviewSubAssignment'",
    )
    .bind(override_id)
    .fetch_all(&mut *tx)
    .await?;

    if !child_ids.is_empty() {
        sqlx::query(
            "UPDATE assignment_override_students SET workflow_state = 'deleted', updated_at = $1 \
             WHERE assignment_override_id = ANY($2) AND workflow_state = 'active'",
        )
        .bind(now)
        .bind(&child_ids)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "UPDATE assignment_overrides SET workflow_state = 'deleted', updated_at = $1 \
             WHERE id = ANY($2)",
        )
        .bind(now)
        .bind(&child_ids)
        .execute(&mut *tx)
        .await?;
    }

    sqlx::query(
        "UPDATE assignment_override_students SET workflow_state = 'deleted', updated_at = $1 \
         WHERE assignment_override_id = $2 AND workflow_state = 'active'",
    )
    .bind(now)
    .bind(override_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE assignment_overrides SET workflow_state = 'deleted', updated_at = $1 WHERE id = $2",
    )
    .bind(now)
    .bind(override_id)
    .execute(&mut *tx)
    .await?;
    // `AssignmentOverride#destroy`: `ScheduledSmartAlert.where(context: self).destroy_all`
    sqlx::query("DELETE FROM scheduled_smart_alerts WHERE context_type = 'AssignmentOverride' AND context_id = $1")
        .bind(override_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(())
}

pub struct PeerReviewOverrideWrite<'a> {
    pub pr_sub_id: i64,
    pub pr_sub_version: i32,
    pub root_account_id: Option<i64>,
    pub parent_override_id: i64,
    pub set_type: &'a str,
    pub set_id: Option<i64>,
    pub title: &'a str,
    pub due_at_overridden: bool,
    pub due_at: Option<NaiveDateTime>,
    pub all_day: Option<bool>,
    pub all_day_date: Option<NaiveDate>,
    pub unlock_at_overridden: bool,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at_overridden: bool,
    pub lock_at: Option<NaiveDateTime>,
    pub unassign_item: bool,
    pub student_ids: Option<&'a [i64]>,
    pub now: NaiveDateTime,
}

pub async fn create_peer_review_child_override(
    pool: &PgPool,
    input: &PeerReviewOverrideWrite<'_>,
) -> Result<AssignmentOverride, sqlx::Error> {
    let mut tx = crate::shards::begin_translated(pool, input.pr_sub_id).await?;
    let ov: AssignmentOverride = sqlx::query_as(
        "INSERT INTO assignment_overrides ( \
           assignment_id, assignment_version, root_account_id, parent_override_id, \
           set_type, set_id, title, workflow_state, \
           due_at_overridden, due_at, all_day, all_day_date, \
           unlock_at_overridden, unlock_at, lock_at_overridden, lock_at, \
           unassign_item, created_at, updated_at \
         ) VALUES ( \
           $1, $2, $3, $4, \
           $5, $6, $7, 'active', \
           $8, $9, $10, $11, \
           $12, $13, $14, $15, \
           $16, $17, $17 \
         ) RETURNING id, assignment_id, quiz_id, context_module_id, discussion_topic_id, \
           wiki_page_id, attachment_id, parent_override_id, set_type, set_id, title, \
           workflow_state, due_at_overridden, due_at, all_day, all_day_date, \
           unlock_at_overridden, unlock_at, lock_at_overridden, lock_at, unassign_item",
    )
    .bind(input.pr_sub_id)
    .bind(input.pr_sub_version)
    .bind(input.root_account_id)
    .bind(input.parent_override_id)
    .bind(input.set_type)
    .bind(input.set_id)
    .bind(input.title)
    .bind(input.due_at_overridden)
    .bind(input.due_at)
    .bind(input.all_day)
    .bind(input.all_day_date)
    .bind(input.unlock_at_overridden)
    .bind(input.unlock_at)
    .bind(input.lock_at_overridden)
    .bind(input.lock_at)
    .bind(input.unassign_item)
    .bind(input.now)
    .fetch_one(&mut *tx)
    .await?;

    if let Some(sids) = input.student_ids {
        for &uid in sids {
            sqlx::query(
                "INSERT INTO assignment_override_students ( \
                   assignment_id, assignment_override_id, user_id, \
                   workflow_state, root_account_id, created_at, updated_at \
                 ) VALUES ($1, $2, $3, 'active', $4, $5, $5)",
            )
            .bind(input.pr_sub_id)
            .bind(ov.id)
            .bind(uid)
            .bind(input.root_account_id)
            .bind(input.now)
            .execute(&mut *tx)
            .await?;
        }
    }

    tx.commit().await?;
    Ok(ov)
}

pub async fn update_peer_review_child_override(
    pool: &PgPool,
    override_id: i64,
    input: &PeerReviewOverrideWrite<'_>,
) -> Result<AssignmentOverride, sqlx::Error> {
    let mut tx = crate::shards::begin_translated(pool, override_id).await?;
    let ov: AssignmentOverride = sqlx::query_as(
        "UPDATE assignment_overrides SET \
           parent_override_id = $1, set_id = $2, title = $3, \
           due_at_overridden = $4, due_at = $5, all_day = $6, all_day_date = $7, \
           unlock_at_overridden = $8, unlock_at = $9, lock_at_overridden = $10, lock_at = $11, \
           unassign_item = $12, updated_at = $13 \
         WHERE id = $14 \
         RETURNING id, assignment_id, quiz_id, context_module_id, discussion_topic_id, \
           wiki_page_id, attachment_id, parent_override_id, set_type, set_id, title, \
           workflow_state, due_at_overridden, due_at, all_day, all_day_date, \
           unlock_at_overridden, unlock_at, lock_at_overridden, lock_at, unassign_item",
    )
    .bind(input.parent_override_id)
    .bind(input.set_id)
    .bind(input.title)
    .bind(input.due_at_overridden)
    .bind(input.due_at)
    .bind(input.all_day)
    .bind(input.all_day_date)
    .bind(input.unlock_at_overridden)
    .bind(input.unlock_at)
    .bind(input.lock_at_overridden)
    .bind(input.lock_at)
    .bind(input.unassign_item)
    .bind(input.now)
    .bind(override_id)
    .fetch_one(&mut *tx)
    .await?;

    if let Some(sids) = input.student_ids {
        let existing: Vec<i64> = sqlx::query_scalar(
            "SELECT user_id FROM assignment_override_students \
             WHERE assignment_override_id = $1 AND workflow_state = 'active'",
        )
        .bind(override_id)
        .fetch_all(&mut *tx)
        .await?;

        let to_delete: Vec<i64> = existing
            .iter()
            .copied()
            .filter(|uid| !sids.contains(uid))
            .collect();
        if !to_delete.is_empty() {
            sqlx::query(
                "UPDATE assignment_override_students SET workflow_state = 'deleted', updated_at = $1 \
                 WHERE assignment_override_id = $2 AND user_id = ANY($3) AND workflow_state = 'active'",
            )
            .bind(input.now)
            .bind(override_id)
            .bind(&to_delete)
            .execute(&mut *tx)
            .await?;
        }
        for &uid in sids {
            if !existing.contains(&uid) {
                sqlx::query(
                    "INSERT INTO assignment_override_students ( \
                       assignment_id, assignment_override_id, user_id, \
                       workflow_state, root_account_id, created_at, updated_at \
                     ) VALUES ($1, $2, $3, 'active', $4, $5, $5)",
                )
                .bind(input.pr_sub_id)
                .bind(override_id)
                .bind(uid)
                .bind(input.root_account_id)
                .bind(input.now)
                .execute(&mut *tx)
                .await?;
            }
        }
    }

    tx.commit().await?;
    Ok(ov)
}

/// Filter `student_ids` to those enrolled in `course.all_students`.
pub async fn course_all_student_ids_matching(
    pool: &PgPool,
    course_id: i64,
    student_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if student_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments \
         WHERE course_id = $1 AND user_id = ANY($2) \
           AND workflow_state <> 'deleted' \
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment') \
         ORDER BY user_id",
    )
    .bind(course_id)
    .bind(student_ids)
    .fetch_all(pool)
    .await
}

/// Active child overrides on a `PeerReviewSubAssignment`, keyed by `parent_override_id`.
pub async fn peer_review_child_overrides_for_sub(
    pool: &PgPool,
    pr_sub_id: i64,
) -> Result<Vec<AssignmentOverride>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, assignment_id, quiz_id, context_module_id, discussion_topic_id, \
           wiki_page_id, attachment_id, parent_override_id, set_type, set_id, title, \
           workflow_state, due_at_overridden, due_at, all_day, all_day_date, \
           unlock_at_overridden, unlock_at, lock_at_overridden, lock_at, unassign_item \
         FROM assignment_overrides \
         WHERE assignment_id = $1 AND workflow_state = 'active' AND parent_override_id IS NOT NULL \
         ORDER BY id",
    )
    .bind(pr_sub_id)
    .fetch_all(pool)
    .await
}

/// Course name by ID (for `Course` override titles).
pub async fn course_name_by_id(pool: &PgPool, course_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT name FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

// ---------------------------------------------------------------------------
// Target 3: Rubric show + rubric partial helpers
// ---------------------------------------------------------------------------

/// Matches `Rubric.active.unassessed.where(id: rubric_id).exists?`.
pub async fn rubric_is_unassessed(pool: &PgPool, rubric_id: i64) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM rubrics r \
           LEFT JOIN rubric_associations ra \
             ON r.id = ra.rubric_id AND ra.purpose = 'grading' AND ra.workflow_state = 'active' \
           LEFT JOIN rubric_assessments ras \
             ON ra.id = ras.rubric_association_id \
           WHERE r.id = $1 AND r.workflow_state <> 'deleted' AND ras.id IS NULL \
         )",
    )
    .bind(rubric_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// `RubricAssociation.active.where(rubric_id: rubric_id).count`.
pub async fn rubric_active_association_count(pool: &PgPool, rubric_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM rubric_associations \
         WHERE rubric_id = $1 AND workflow_state = 'active'",
    )
    .bind(rubric_id)
    .fetch_one(pool)
    .await
}

/// `rubric.rubric_associations.for_grading.count`.
pub async fn rubric_for_grading_association_count(
    pool: &PgPool,
    rubric_id: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM rubric_associations \
         WHERE rubric_id = $1 AND workflow_state = 'active' AND purpose = 'grading'",
    )
    .bind(rubric_id)
    .fetch_one(pool)
    .await
}

/// Whether a rubric association has any `self_assessment` rubric assessments.
pub async fn rubric_association_has_self_assessment(
    pool: &PgPool,
    rubric_association_id: i64,
) -> Result<bool, sqlx::Error> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM rubric_assessments \
           WHERE rubric_association_id = $1 AND assessment_type = 'self_assessment' \
         )",
    )
    .bind(rubric_association_id)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// `assignment.submissions.active.minimum(:cached_due_date)`.
pub async fn assignment_earliest_submission_due_date(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<NaiveDateTime>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT MIN(cached_due_date) FROM submissions \
         WHERE assignment_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

/// `assignment.rubric_self_assessment_enabled`.
pub async fn assignment_rubric_self_assessment_enabled(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    let val: Option<bool> = sqlx::query_scalar(
        "SELECT rubric_self_assessment_enabled FROM assignments WHERE id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await?;
    Ok(val.unwrap_or(false))
}

/// Whether any learning outcomes in `outcome_ids` have friendly descriptions.
pub async fn rubric_has_outcome_friendly_descriptions(
    pool: &PgPool,
    outcome_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    if outcome_ids.is_empty() {
        return Ok(false);
    }
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS( \
           SELECT 1 FROM outcome_friendly_descriptions \
           WHERE learning_outcome_id = ANY($1) AND workflow_state <> 'deleted' \
         )",
    )
    .bind(outcome_ids)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// `rubric.learning_outcome_ids_from_results`.
pub async fn rubric_learning_outcome_ids_from_results(
    pool: &PgPool,
    rubric_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT lor.learning_outcome_id \
         FROM learning_outcome_results lor \
         INNER JOIN rubric_assessments ras ON ras.id = lor.associated_asset_id \
           AND lor.associated_asset_type = 'RubricAssessment' \
         WHERE ras.rubric_id = $1 AND lor.learning_outcome_id IS NOT NULL",
    )
    .bind(rubric_id)
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------
// Target 4: Module override metadata helpers for `assignments#edit`
// ---------------------------------------------------------------------------

pub async fn override_student_ids_for_overrides(
    pool: &PgPool,
    override_ids: &[i64],
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    if override_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT assignment_override_id, user_id \
         FROM assignment_override_students \
         WHERE assignment_override_id = ANY($1) AND workflow_state = 'active' \
         ORDER BY id",
    )
    .bind(override_ids)
    .fetch_all(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct GroupOverrideRow {
    pub id: i64,
    pub name: Option<String>,
    pub group_category_id: Option<i64>,
    pub non_collaborative: bool,
}

pub async fn group_override_rows_by_ids(
    pool: &PgPool,
    group_ids: &[i64],
) -> Result<Vec<GroupOverrideRow>, sqlx::Error> {
    if group_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, group_category_id, COALESCE(non_collaborative, false) AS non_collaborative \
         FROM groups WHERE id = ANY($1)",
    )
    .bind(group_ids)
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------
// Target 5: A2 student peer_review + module_item helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, FromRow)]
pub struct A2SubmissionRow {
    pub id: i64,
    pub user_id: i64,
    pub submission_type: Option<String>,
    pub workflow_state: String,
}

pub async fn find_a2_submission_by_user(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> Result<Option<A2SubmissionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, submission_type, workflow_state \
         FROM submissions \
         WHERE assignment_id = $1 AND user_id = $2 AND workflow_state <> 'deleted' \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_a2_submission_by_anonymous_id(
    pool: &PgPool,
    assignment_id: i64,
    anonymous_id: &str,
) -> Result<Option<A2SubmissionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, submission_type, workflow_state \
         FROM submissions \
         WHERE assignment_id = $1 AND anonymous_id = $2 AND workflow_state <> 'deleted' \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(assignment_id)
    .bind(anonymous_id)
    .fetch_optional(pool)
    .await
}

pub async fn user_name_by_id(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT name FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

pub async fn module_item_completion_info(
    pool: &PgPool,
    course_id: i64,
    module_item_id: i64,
) -> Result<Option<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT cm.id, cm.completion_requirements \
         FROM content_tags ct \
         INNER JOIN context_modules cm ON cm.id = ct.context_module_id \
         WHERE ct.id = $1 AND cm.context_id = $2 AND cm.context_type = 'Course' \
           AND ct.workflow_state <> 'deleted' AND cm.workflow_state <> 'deleted' \
         LIMIT 1",
    )
    .bind(module_item_id)
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

pub async fn module_progression_requirements_met(
    pool: &PgPool,
    context_module_id: i64,
    user_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT requirements_met FROM context_module_progressions \
         WHERE context_module_id = $1 AND user_id = $2 \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(context_module_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map(Option::flatten)
}

/// `(migration_id, submission_types)` for `set_master_course_js_env_data`.
pub async fn assignment_blueprint_meta(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<(Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT migration_id, submission_types FROM assignments WHERE id = $1")
        .bind(assignment_id)
        .fetch_optional(pool)
        .await
}

/// Assignment columns `assignments#peer_reviews` (classic) reads.
#[derive(Clone, Debug, FromRow)]
pub struct PeerReviewsPageMeta {
    pub peer_review_count: Option<i32>,
    pub group_category_id: Option<i64>,
    pub intra_group_peer_reviews: bool,
    pub automatic_peer_reviews: bool,
    pub peer_reviews_assign_at: Option<NaiveDateTime>,
    pub only_visible_to_overrides: bool,
}

pub async fn peer_reviews_page_meta(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<PeerReviewsPageMeta>, sqlx::Error> {
    sqlx::query_as(
        "SELECT peer_review_count, \
                (SELECT gc.id FROM group_categories gc WHERE gc.id = a.group_category_id) AS group_category_id, \
                COALESCE(intra_group_peer_reviews, false) AS intra_group_peer_reviews, \
                COALESCE(automatic_peer_reviews, false) AS automatic_peer_reviews, \
                peer_reviews_due_at AS peer_reviews_assign_at, \
                COALESCE(only_visible_to_overrides, false) AS only_visible_to_overrides \
         FROM assignments a WHERE a.id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// `assignment.rubric_association&.active?` (the first `purpose: "grading"` association).
pub async fn assignment_grading_rubric_association_active(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    let state: Option<String> = sqlx::query_scalar(
        "SELECT workflow_state FROM rubric_associations \
         WHERE association_type = 'Assignment' AND association_id = $1 AND purpose = 'grading' \
         ORDER BY created_at, id LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await?;
    Ok(state.as_deref() == Some("active"))
}

#[derive(Clone, Debug, FromRow)]
pub struct PeerReviewStudentRow {
    pub id: i64,
    pub name: String,
    pub sortable_name: Option<String>,
    pub pronouns: Option<String>,
}

/// `course.students_visible_to(user).not_fake_student` joined to the assignment's
/// active submissions, `distinct.order_by_sortable_name`. `section_ids`/`user_ids`
/// narrow it like `apply_enrollment_visibility`.
pub async fn peer_review_students(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    section_ids: Option<&[i64]>,
    user_ids: Option<&[i64]>,
) -> Result<Vec<PeerReviewStudentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, u.name, u.sortable_name, u.pronouns FROM users u \
         WHERE u.id IN ( \
           SELECT e.user_id FROM enrollments e \
           JOIN submissions s ON s.user_id = e.user_id AND s.assignment_id = $2 AND s.workflow_state <> 'deleted' \
           WHERE e.course_id = $1 AND e.type = 'StudentEnrollment' \
             AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
             AND ($3::int8[] IS NULL OR e.course_section_id = ANY($3)) \
             AND ($4::int8[] IS NULL OR e.user_id = ANY($4))) \
         ORDER BY (u.sortable_name COLLATE public.\"und-u-kn-true\"), u.id",
    )
    .bind(course_id)
    .bind(assignment_id)
    .bind(section_ids)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct PeerReviewSubmissionRow {
    pub id: i64,
    pub user_id: i64,
    pub submission_type: Option<String>,
    pub cached_due_date: Option<NaiveDateTime>,
}

/// `assignment.submissions` (active).
pub async fn peer_review_submissions(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Vec<PeerReviewSubmissionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, submission_type, cached_due_date FROM submissions \
         WHERE assignment_id = $1 AND workflow_state <> 'deleted' ORDER BY id",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct AssignedAssessmentRow {
    pub id: i64,
    pub assessor_asset_id: i64,
    pub workflow_state: String,
    pub updated_at: NaiveDateTime,
    pub asset_user_id: Option<i64>,
    pub asset_user_sortable_name: Option<String>,
    pub asset_user_pronouns: Option<String>,
    pub assessor_name: Option<String>,
}

/// `submission.assigned_assessments.for_active_users(course)` for each submission:
/// requests whose reviewee (`user_id`) has a current enrollment in the course.
pub async fn assigned_assessments_for_active_users(
    pool: &PgPool,
    course_id: i64,
    submission_ids: &[i64],
) -> Result<Vec<AssignedAssessmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ar.id, ar.assessor_asset_id, ar.workflow_state, ar.updated_at, \
                s.user_id AS asset_user_id, au.sortable_name AS asset_user_sortable_name, \
                au.pronouns AS asset_user_pronouns, ru.name AS assessor_name \
         FROM assessment_requests ar \
         LEFT JOIN submissions s ON ar.asset_type = 'Submission' AND s.id = ar.asset_id \
         LEFT JOIN users au ON au.id = s.user_id \
         LEFT JOIN users ru ON ru.id = ar.assessor_id \
         WHERE ar.assessor_asset_type = 'Submission' AND ar.assessor_asset_id = ANY($2) \
           AND ar.user_id IN (SELECT e.user_id FROM enrollments e WHERE e.course_id = $1 \
                AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')) \
         ORDER BY ar.id",
    )
    .bind(course_id)
    .bind(submission_ids)
    .fetch_all(pool)
    .await
}

/// `context.students.not_fake_student` user ids.
pub async fn course_student_user_ids_not_fake(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments \
         WHERE course_id = $1 AND type = 'StudentEnrollment' \
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Whether `user_id` has an active `AccountUser` on any of `account_ids`
/// (`Course#account_membership_allows(user)` with no permission).
pub async fn user_has_account_membership(
    pool: &PgPool,
    user_id: i64,
    account_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM account_users \
         WHERE user_id = $1 AND account_id = ANY($2) AND workflow_state = 'active')",
    )
    .bind(user_id)
    .bind(account_ids)
    .fetch_one(pool)
    .await
}

/// `ContentTag.update_for(assignment)` (`HasContentTags`): sync the title and
/// workflow state of the assignment's non-deleted tags and touch their modules.
pub async fn sync_assignment_content_tags(
    pool: &PgPool,
    assignment_id: i64,
    title: &str,
    tag_workflow_state: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sync_content_tags(pool, "Assignment", assignment_id, title, tag_workflow_state, now).await
}

/// `ContentTag.update_for(asset)` for an asset whose tags sync title and
/// workflow state (assignments, discussion topics).
pub async fn sync_content_tags(
    pool: &PgPool,
    content_type: &str,
    content_id: i64,
    title: &str,
    tag_workflow_state: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let tags: Vec<(i64, Option<String>, Option<i64>)> = sqlx::query_as(
        "SELECT id, tag_type, context_module_id FROM content_tags \
         WHERE content_id = $1 AND content_type = $2 AND workflow_state <> 'deleted'",
    )
    .bind(content_id)
    .bind(content_type)
    .fetch_all(pool)
    .await?;
    if tags.is_empty() {
        return Ok(());
    }
    let ids: Vec<i64> = tags.iter().map(|t| t.0).collect();
    let title_ids: Vec<i64> = tags
        .iter()
        .filter(|t| t.1.as_deref() != Some("learning_outcome_association"))
        .map(|t| t.0)
        .collect();
    let mut module_ids: Vec<i64> = tags.iter().filter_map(|t| t.2).collect();
    module_ids.sort_unstable();
    module_ids.dedup();
    if !title_ids.is_empty() {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, content_id).await?; let __r = sqlx::query("UPDATE content_tags SET title = $2, updated_at = $3 WHERE id = ANY($1)")
            .bind(&title_ids)
            .bind(title)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
    }
    { let mut scope = crate::shards::WriteScope::for_parent(pool, content_id).await?; let __r = sqlx::query("UPDATE content_tags SET workflow_state = $2, updated_at = $3 WHERE id = ANY($1)")
        .bind(&ids)
        .bind(tag_workflow_state)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
    if !module_ids.is_empty() {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, content_id).await?; let __r = sqlx::query("UPDATE context_modules SET updated_at = $2 WHERE id = ANY($1)")
            .bind(&module_ids)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
    }
    Ok(())
}

/// `AbstractAssignment#mark_module_progressions_outdated`: the course's current
/// progressions stop being current. (Its `touch_all` re-reads `current: true`
/// after the update, so it touches no users.)
pub async fn mark_course_progressions_outdated(pool: &PgPool, course_id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    sqlx::query(
        // optimistic locking: `update_all` bumps `lock_version` too
        "UPDATE context_module_progressions p SET current = false, lock_version = COALESCE(p.lock_version, 0) + 1 \
         FROM context_modules m \
         WHERE m.id = p.context_module_id AND m.context_type = 'Course' AND m.context_id = $1 \
           AND p.current = true",
    )
    .bind(scope.stored(course_id)?)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Linked quizzes, topics or pages, or an external tool tag (the parts of
/// `assignment_has_non_peer_review_submittables_or_tags` other than module tags).
pub async fn assignment_has_submittables_or_tool_tag(pool: &PgPool, assignment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT ( \
           EXISTS(SELECT 1 FROM quizzes WHERE assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM discussion_topics WHERE assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM wiki_pages WHERE assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM content_tags WHERE context_type = 'Assignment' AND context_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM assignments WHERE parent_assignment_id = $1 AND type <> 'PeerReviewSubAssignment' AND workflow_state <> 'deleted') \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

/// [`assignment_has_submittables_or_tool_tag`] without the tool tag, for a
/// caller that checks the tag itself.
pub async fn assignment_has_submittables(pool: &PgPool, assignment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT ( \
           EXISTS(SELECT 1 FROM quizzes WHERE assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM discussion_topics WHERE assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM wiki_pages WHERE assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM assignments WHERE parent_assignment_id = $1 AND type <> 'PeerReviewSubAssignment' AND workflow_state <> 'deleted') \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

/// [`assignment_has_submittables_or_tool_tag`] when `topic_id` is the
/// assignment's own discussion topic, which the caller saves itself.
pub async fn assignment_has_submittables_besides_topic(pool: &PgPool, assignment_id: i64, topic_id: i64) -> Result<bool, sqlx::Error> {
    assignment_has_submittables_besides(pool, assignment_id, topic_id, false).await
}

/// [`assignment_has_submittables_besides_topic`]; `checkpoints` also allows
/// the topic's own checkpoints (`SubAssignment`s, which the caller updates).
/// The topic's group child topics are the caller's too (`refresh_subtopics`).
pub async fn assignment_has_submittables_besides(
    pool: &PgPool,
    assignment_id: i64,
    topic_id: i64,
    checkpoints: bool,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT ( \
           EXISTS(SELECT 1 FROM quizzes WHERE assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM discussion_topics WHERE assignment_id = $1 AND id <> $2 AND root_topic_id IS DISTINCT FROM $2 \
             AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM wiki_pages WHERE assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM content_tags WHERE context_type = 'Assignment' AND context_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM assignments WHERE parent_assignment_id = $1 AND type <> 'PeerReviewSubAssignment' AND NOT ($3 AND type = 'SubAssignment') AND workflow_state <> 'deleted') \
         )",
    )
    .bind(assignment_id)
    .bind(topic_id)
    .bind(checkpoints)
    .fetch_one(pool)
    .await
}

/// `AbstractAssignment#has_student_submissions?`: `submissions.having_submission.where.not(user_id: nil)`.
pub async fn assignment_has_student_submissions(pool: &PgPool, assignment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM submissions \
         WHERE assignment_id = $1 AND workflow_state <> 'deleted' \
           AND submission_type IS NOT NULL AND user_id IS NOT NULL)",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct QuizLtiToolRow {
    pub id: i64,
    pub name: Option<String>,
    pub url: Option<String>,
    pub lti_version: Option<String>,
}

/// `Course#quiz_lti_tool`: `Lti::ContextToolFinder.ordered_by_context_for(course).quiz_lti.first`,
/// active tools with `tool_id = 'Quizzes 2'` in the course, then its accounts nearest
/// first, then by name and id. `account_ids` is the chain, nearest first.
pub async fn course_quiz_lti_tool(
    pool: &PgPool,
    course_id: i64,
    account_ids: &[i64],
) -> Result<Option<QuizLtiToolRow>, sqlx::Error> {
    available_quiz_lti_tool(pool, course_id, account_ids, None).await
}

/// The editor's ContextToolFinder restricts 1.3 deployments when
/// lti_registrations_next is enabled; 1.1 tools are always available.
pub async fn available_quiz_lti_tool(
    pool: &PgPool,
    course_id: i64,
    account_ids: &[i64],
    deployments: Option<&[i64]>,
) -> Result<Option<QuizLtiToolRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT t.id, t.name, t.url, t.lti_version FROM context_external_tools t \
         WHERE t.tool_id = 'Quizzes 2' AND t.workflow_state NOT IN ('deleted', 'disabled') \
           AND ($3::bigint[] IS NULL OR t.lti_version = '1.1' OR t.id = ANY($3)) \
           AND ((t.context_type = 'Course' AND t.context_id = $1) \
             OR (t.context_type = 'Account' AND t.context_id = ANY($2))) \
         ORDER BY CASE WHEN t.context_type = 'Course' THEN 0 ELSE array_position($2, t.context_id) END, \
                  (t.name COLLATE public.\"und-u-kn-true\"), t.id \
         LIMIT 1",
    )
    .bind(course_id)
    .bind(account_ids)
    .bind(deployments)
    .fetch_optional(pool)
    .await
}

/// `assignment.external_tool_tag_attributes = { content: tool, url: tool.url }` saved:
/// the tag `ContentTag#default_values` and `set_root_account` fill in.
pub async fn insert_assignment_external_tool_tag(
    pool: &PgPool,
    assignment_id: i64,
    tool_id: impl Into<Option<i64>>,
    title: &str,
    url: Option<&str>,
    root_account_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id.unwrap_or(0)).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO content_tags \
           (content_id, content_type, context_id, context_type, title, url, comments, tag_type, \
            context_code, workflow_state, root_account_id, created_at, updated_at) \
         VALUES ($1, 'ContextExternalTool', $2, 'Assignment', $3, $4, '', 'default', \
                 'assignment_' || $2::text, 'active', $5, $6, $6) RETURNING id",
    )
    .bind(tool_id.into())
    .bind(scope.stored(assignment_id)?)
    .bind(title)
    .bind(url)
    .bind(scope.stored_opt(root_account_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// An assignment's `external_tool_tag` (`has_one`: the lowest id), as
/// `(id, content_type, content_id, url, new_tab, workflow_state)`.
pub async fn assignment_tool_tag(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<(i64, Option<String>, Option<i64>, Option<String>, Option<bool>, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, content_type, content_id, url, new_tab, workflow_state FROM content_tags \
         WHERE context_type = 'Assignment' AND context_id = $1 ORDER BY id LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// A new `external_tool_tag` built from `external_tool_tag_attributes`.
#[allow(clippy::too_many_arguments)]
pub async fn insert_assignment_tool_tag(
    pool: &PgPool,
    assignment_id: i64,
    content_id: Option<i64>,
    title: &str,
    url: &str,
    new_tab: Option<bool>,
    root_account_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut conn = pool.acquire().await?;
    insert_assignment_tool_tag_in(&mut conn, assignment_id, content_id, title, url, new_tab, root_account_id, now).await
}

pub async fn insert_assignment_tool_tag_in(
    conn: &mut sqlx::PgConnection,
    assignment_id: i64,
    content_id: Option<i64>,
    title: &str,
    url: &str,
    new_tab: Option<bool>,
    root_account_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO content_tags \
           (content_id, content_type, context_id, context_type, title, url, new_tab, comments, tag_type, \
            context_code, workflow_state, root_account_id, created_at, updated_at) \
         VALUES ($1, 'ContextExternalTool', $2, 'Assignment', $3, $4, $5, '', 'default', \
                 'assignment_' || $2::text, 'active', $6, $7, $7) RETURNING id",
    )
    .bind(content_id)
    .bind(assignment_id)
    .bind(title)
    .bind(url)
    .bind(new_tab)
    .bind(root_account_id)
    .bind(now)
    .fetch_one(conn)
    .await
}

/// `update_only` nested attributes on an existing `external_tool_tag`.
pub async fn update_assignment_tool_tag(
    pool: &PgPool,
    tag_id: i64,
    content_id: Option<i64>,
    url: &str,
    new_tab: Option<bool>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, tag_id).await?;
    sqlx::query("UPDATE content_tags SET content_id = $2, url = $3, new_tab = $4, updated_at = $5 WHERE id = $1")
        .bind(scope.stored(tag_id)?)
        .bind(scope.stored_opt(content_id)?)
        .bind(url)
        .bind(new_tab)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// Whether an assignment has any `Lti::LineItem` (`update_line_items` keeps them in sync).
pub async fn assignment_has_line_items(pool: &PgPool, assignment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM lti_line_items WHERE assignment_id = $1)")
        .bind(assignment_id)
        .fetch_one(pool)
        .await
}

/// `(name, deleted_at IS NOT NULL)` of a group category.
pub async fn group_category_name_deleted(pool: &PgPool, id: i64) -> Result<Option<(Option<String>, bool)>, sqlx::Error> {
    sqlx::query_as("SELECT name, deleted_at IS NOT NULL FROM group_categories WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `(display_name, context_type, context_id)` of an attachment (`ANNOTATED_DOCUMENT`).
pub async fn attachment_display_context(
    pool: &PgPool,
    id: i64,
) -> Result<Option<(Option<String>, Option<String>, Option<i64>)>, sqlx::Error> {
    sqlx::query_as("SELECT display_name, context_type, context_id FROM attachments WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// Whether `AbstractAssignment#destroy` has conditional release rows to destroy
/// (`conditional_release_rules`, `conditional_release_associations`).
pub async fn assignment_has_conditional_release_rows(pool: &PgPool, assignment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM conditional_release_rules WHERE trigger_assignment_id = $1 AND deleted_at IS NULL) \
             OR EXISTS(SELECT 1 FROM conditional_release_assignment_set_associations WHERE assignment_id = $1 AND deleted_at IS NULL)",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

/// `assignment_group.active_assignments` ids.
pub async fn group_active_assignment_ids(pool: &PgPool, course_id: i64, group_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM assignments \
         WHERE context_id = $1 AND context_type = 'Course' AND type = 'Assignment' \
           AND assignment_group_id = $2 AND workflow_state <> 'deleted' ORDER BY id",
    )
    .bind(course_id)
    .bind(group_id)
    .fetch_all(pool)
    .await
}

/// `Assignment.with_latest_due_date`: `GREATEST(a.due_at, MAX(ao.due_at))` over
/// overrides with `due_at_overridden` (any workflow state).
pub async fn latest_due_dates(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, Option<NaiveDateTime>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, GREATEST(a.due_at, MAX(ao.due_at)) FROM assignments a \
         LEFT JOIN assignment_overrides ao ON ao.assignment_id = a.id AND ao.due_at_overridden \
         WHERE a.id = ANY($1) GROUP BY a.id",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `Assignment.with_user_due_date(user)`: the user's non-deleted submissions' `cached_due_date`.
pub async fn user_cached_due_dates(
    pool: &PgPool,
    ids: &[i64],
    user_id: i64,
) -> Result<Vec<(i64, Option<NaiveDateTime>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT assignment_id, cached_due_date FROM submissions \
         WHERE assignment_id = ANY($1) AND user_id = $2 AND workflow_state <> 'deleted'",
    )
    .bind(ids)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `GradingStandard.for(course).where(id:)`: the workflow state of a non-deleted standard
/// on the course or its account chain, so the caller can take `active` ones only.
pub async fn course_grading_standard_state(
    pool: &PgPool,
    course_id: i64,
    account_chain_ids: &[i64],
    standard_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT workflow_state FROM grading_standards \
         WHERE id = $1 AND workflow_state <> 'deleted' \
           AND context_code = ANY(array_append(ARRAY(SELECT 'account_' || x FROM unnest($3::bigint[]) x), 'course_' || $2))",
    )
    .bind(standard_id)
    .bind(course_id)
    .bind(account_chain_ids)
    .fetch_optional(pool)
    .await
}

/// `Assignment#update_grading_standard` (`grading_standard&.save!`): the standard's
/// `before_save :update_usage_count` rewrites `usage_count` and `context_code`, and the
/// row is touched only when either changed.
pub async fn save_grading_standard_usage(pool: &PgPool, standard_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, standard_id).await?;
    sqlx::query(
        "WITH n AS (SELECT g.id, \
             (SELECT COUNT(*) FROM assignments a WHERE a.type = 'Assignment' AND a.grading_standard_id = g.id \
                AND a.workflow_state <> 'deleted')::int AS usage_count, \
             CASE WHEN g.context_type IS NULL THEN NULL ELSE lower(g.context_type) || '_' || g.context_id END AS context_code \
           FROM grading_standards g WHERE g.id = $1) \
         UPDATE grading_standards g SET usage_count = n.usage_count, context_code = n.context_code, updated_at = $2 \
         FROM n WHERE g.id = n.id \
           AND (g.usage_count IS DISTINCT FROM n.usage_count OR g.context_code IS DISTINCT FROM n.context_code)",
    )
    .bind(scope.stored(standard_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `insert_at(1)` on a new assignment group (acts_as_list scoped to the course's
/// available groups): the groups above it move down one, then `update_attribute`
/// saves position 1 and `touch_context` touches the course.
pub async fn move_new_assignment_group_to_top(
    pool: &PgPool,
    course_id: i64,
    group_id: i64,
    current_position: i32,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    if current_position != 1 {
        sqlx::query(
            "UPDATE assignment_groups SET position = position + 1 \
             WHERE context_id = $1 AND context_type = 'Course' AND workflow_state = 'available' \
               AND position BETWEEN 1 AND $2",
        )
        .bind(scope.stored(course_id)?)
        .bind(current_position - 1)
        .execute(&mut *scope.tx)
        .await?;
        sqlx::query("UPDATE assignment_groups SET position = 1, updated_at = $2 WHERE id = $1")
            .bind(scope.stored(group_id)?)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
        sqlx::query("UPDATE courses SET updated_at = $1 WHERE id = $2")
            .bind(now)
            .bind(scope.stored(course_id)?)
            .execute(&mut *scope.tx)
            .await?;
    }
    scope.tx.commit().await
}

/// The `assignment_groups` row as `row_to_json` text, for `ActiveRecord#as_json`.
pub async fn assignment_group_row_json(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT row_to_json(g)::text FROM assignment_groups g WHERE g.id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn course_group_weighting_scheme(pool: &PgPool, course_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT group_weighting_scheme FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_one(pool)
        .await
}

#[derive(Debug, Clone, FromRow)]
pub struct EditGradingStandardRow {
    pub id: i64,
    pub title: Option<String>,
    pub data: Option<String>,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
    pub version: Option<i32>,
}

/// `belongs_to :grading_standard`: the row whatever its workflow state.
pub async fn edit_grading_standard(pool: &PgPool, id: i64) -> Result<Option<EditGradingStandardRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title, data, context_type, context_id, version FROM grading_standards WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `Account#default_grading_standard`: the nearest account in the chain with a
/// `grading_standard_id`. `nearest_first` lists the course's account first.
pub async fn account_chain_default_grading_standard_id(
    pool: &PgPool,
    nearest_first: &[i64],
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT grading_standard_id FROM accounts \
         WHERE id = ANY($1) AND grading_standard_id IS NOT NULL \
         ORDER BY array_position($1, id) LIMIT 1",
    )
    .bind(nearest_first)
    .fetch_optional(pool)
    .await
}

/// `GradingStandard#assessed_assignment?`: an active assignment using it has a graded
/// submission, or (with `archived_grading_schemes`) an active account uses it.
pub async fn grading_standard_assessed(pool: &PgPool, id: i64, archived_flag: bool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM assignments a JOIN submissions s ON s.assignment_id = a.id \
                        WHERE a.grading_standard_id = $1 AND a.type = 'Assignment' AND a.workflow_state <> 'deleted' \
                          AND s.workflow_state = 'graded') \
             OR ($2 AND EXISTS(SELECT 1 FROM accounts WHERE grading_standard_id = $1 AND workflow_state <> 'deleted'))",
    )
    .bind(id)
    .bind(archived_flag)
    .fetch_one(pool)
    .await
}

/// Whether a course could be `concluded?`: completed, or with a course or term end date.
pub async fn course_may_be_concluded(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT c.workflow_state = 'completed' OR c.conclude_at IS NOT NULL OR t.end_at IS NOT NULL \
         FROM courses c LEFT JOIN enrollment_terms t ON t.id = c.enrollment_term_id WHERE c.id = $1",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// The `assessment_requests` row as `row_to_json` text, for `ActiveRecord#as_json`.
pub async fn assessment_request_row_json(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT row_to_json(r)::text FROM assessment_requests r WHERE r.id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn assessment_request_exists(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM assessment_requests WHERE id = $1)")
        .bind(id)
        .fetch_one(pool)
        .await
}

/// The type of `@context_enrollment` (`ApplicationController#get_context`): the user's
/// enrollment ordered by `state_by_date_rank_sql`, then `type_rank_sql`.
pub async fn context_enrollment_type(pool: &PgPool, course_id: i64, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT e.type FROM enrollments e \
         JOIN enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 AND e.user_id = $2 AND e.workflow_state <> 'deleted' \
         ORDER BY CASE WHEN es.restricted_access THEN 3 WHEN es.state = 'active' THEN 0 \
                       WHEN es.state IN ('invited', 'creation_pending', 'pending_active', 'pending_invited') THEN 1 \
                       WHEN es.state = 'completed' THEN 2 WHEN es.state = 'inactive' THEN 3 \
                       WHEN es.state = 'rejected' THEN 4 WHEN es.state = 'deleted' THEN 5 ELSE 6 END, \
                  CASE e.type WHEN 'TeacherEnrollment' THEN 0 WHEN 'TaEnrollment' THEN 1 \
                       WHEN 'DesignerEnrollment' THEN 2 WHEN 'StudentEnrollment' THEN 3 \
                       WHEN 'StudentViewEnrollment' THEN 4 WHEN 'ObserverEnrollment' THEN 5 ELSE 6 END \
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}


/// `submissions.find_each` ids, every row (`update_submissions`).
pub async fn assignment_submission_ids(pool: &PgPool, assignment_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM submissions WHERE assignment_id = $1 AND workflow_state <> 'deleted' ORDER BY id")
        .bind(assignment_id)
        .fetch_all(pool)
        .await
}

/// An override's save records the assignment's current version.
pub async fn set_override_assignment_version(pool: &PgPool, override_id: i64, version: i32) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, override_id).await?;
    sqlx::query("UPDATE assignment_overrides SET assignment_version = $2 WHERE id = $1")
        .bind(scope.stored(override_id)?)
        .bind(version)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await
}

/// `AbstractAssignment#create_default_post_policy`: the course default's
/// `post_manually`, else false.
/// Why `AbstractAssignment#duplicate` can't be served here: it also copies a rubric
/// association, plagiarism tool lookups, asset processors, an external tool tag,
/// peer review or checkpoint sub-assignments, a topic, or an estimated duration.
pub async fn duplicate_unsupported(pool: &PgPool, assignment_id: i64) -> Result<Option<&'static str>, sqlx::Error> {
    duplicate_dependencies(pool, assignment_id, false).await
}

/// A caller copying the grading association must still preflight the
/// remaining dependencies before it creates any records.
pub async fn duplicate_unsupported_except_rubric(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<Option<&'static str>, sqlx::Error> {
    duplicate_dependencies(pool, assignment_id, true).await
}

async fn duplicate_dependencies(
    pool: &PgPool,
    assignment_id: i64,
    copy_rubric: bool,
) -> Result<Option<&'static str>, sqlx::Error> {
    let row: (bool, bool, bool, bool, bool, bool, bool, bool) = sqlx::query_as(
        "SELECT \
           EXISTS(SELECT 1 FROM rubric_associations WHERE association_type = 'Assignment' AND association_id = $1 AND workflow_state = 'active'), \
           EXISTS(SELECT 1 FROM assignment_configuration_tool_lookups WHERE assignment_id = $1), \
           EXISTS(SELECT 1 FROM lti_asset_processors WHERE assignment_id = $1), \
           EXISTS(SELECT 1 FROM content_tags WHERE context_type = 'Assignment' AND context_id = $1 AND workflow_state <> 'deleted'), \
           EXISTS(SELECT 1 FROM assignments WHERE parent_assignment_id = $1 AND workflow_state <> 'deleted'), \
           COALESCE((SELECT has_sub_assignments FROM assignments WHERE id = $1), false), \
           EXISTS(SELECT 1 FROM discussion_topics WHERE assignment_id = $1 AND workflow_state <> 'deleted'), \
           EXISTS(SELECT 1 FROM estimated_durations WHERE assignment_id = $1)",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    let reasons = [
        (row.0 && !copy_rubric, "assignment duplicate rubric"),
        (row.1, "assignment duplicate plagiarism tool"),
        (row.2, "assignment duplicate asset processors"),
        (row.3, "assignment duplicate external tool tag"),
        (row.4, "assignment duplicate sub-assignments"),
        (row.5, "assignment duplicate checkpoints"),
        (row.6, "assignment duplicate discussion topic"),
        (row.7, "assignment duplicate estimated duration"),
    ];
    Ok(reasons.iter().find(|(hit, _)| *hit).map(|(_, why)| *why))
}

/// `AbstractAssignment#duplicate`'s clone: every column copied but the ones it
/// resets (title, unpublished, ids for other systems, peer review state, position
/// at the group's end, `duplicate_of`, a fresh `lti_context_id`), saved at `now`.
pub async fn insert_duplicate_assignment(pool: &PgPool, src_id: i64, title: &str, now: NaiveDateTime) -> Result<i64, sqlx::Error> {
    let cols: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns \
         WHERE table_schema = 'public' AND table_name = 'assignments' ORDER BY ordinal_position",
    )
    .fetch_all(pool)
    .await?;
    let reset = |c: &str| -> Option<&'static str> {
        Some(match c {
            "id" => return None,
            "title" => "$2",
            "workflow_state" => "'unpublished'",
            "created_at" | "updated_at" => "$3",
            "lti_context_id" => "gen_random_uuid()::text",
            "duplicate_of_id" => "a.id",
            "integration_data" | "integration_id" | "migration_id" | "sis_source_id" | "turnitin_id" | "grades_published_at" => "NULL",
            "peer_review_count" => "0",
            "peer_reviews_assigned" => "false",
            "post_to_sis" => "false",
            "position" => "CASE WHEN a.assignment_group_id IS NULL THEN a.position ELSE \
                (SELECT max(o.position) FROM assignments o WHERE o.assignment_group_id = a.assignment_group_id AND o.workflow_state <> 'deleted' AND o.type = 'Assignment') + 1 END",
            _ => "",
        })
    };
    let mut names = Vec::new();
    let mut exprs = Vec::new();
    for c in &cols {
        match reset(c) {
            None => continue,
            Some("") => {
                names.push(format!("\"{c}\""));
                exprs.push(format!("a.\"{c}\""));
            }
            Some(e) => {
                names.push(format!("\"{c}\""));
                exprs.push(e.to_string());
            }
        }
    }
    let sql = format!(
        "INSERT INTO assignments ({}) SELECT {} FROM assignments a WHERE a.id = $1 RETURNING id",
        names.join(", "),
        exprs.join(", ")
    );
    let mut scope = crate::shards::WriteScope::for_parent(pool, src_id).await?;
    let id: i64 = sqlx::query_scalar(&sql).bind(scope.stored(src_id)?).bind(title).bind(now).fetch_one(&mut *scope.tx).await?;
    let id = scope.returned(id)?;
    scope.tx.commit().await?;
    Ok(id)
}

pub async fn create_default_post_policy(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    sqlx::query(
        "INSERT INTO post_policies (course_id, assignment_id, post_manually, root_account_id, created_at, updated_at) \
         SELECT $1, $2, COALESCE((SELECT post_manually FROM post_policies WHERE course_id = $1 AND assignment_id IS NULL LIMIT 1), FALSE), $3, $4, $4 \
         WHERE NOT EXISTS (SELECT 1 FROM post_policies WHERE assignment_id = $2)",
    )
    .bind(scope.stored(course_id)?)
    .bind(scope.stored(assignment_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await
}

/// `has_many :embeddings, dependent: :delete_all`-style cleanup on destroy.
pub async fn delete_assignment_embeddings(pool: &PgPool, assignment_id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    let __res = {
    sqlx::query("DELETE FROM assignment_embeddings WHERE assignment_id = $1")
        .bind(scope.stored(assignment_id)?)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// A checkpointed parent: `has_sub_assignments = true`.
pub async fn set_has_sub_assignments(pool: &PgPool, assignment_id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query("UPDATE assignments SET has_sub_assignments = TRUE WHERE id = $1")
        .bind(scope.stored(assignment_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await
}

/// The assignment group's `touch` after one of its assignments saves.
pub async fn touch_assignment_group_of(pool: &PgPool, assignment_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query("UPDATE assignment_groups SET updated_at = $2 WHERE id = (SELECT assignment_group_id FROM assignments WHERE id = $1)")
        .bind(scope.stored(assignment_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await
}

/// `AssignmentOverride#default_values` on saved overrides: the quiz's and the
/// assignment's current version numbers.
pub async fn stamp_override_versions(
    pool: &PgPool,
    override_ids: &[i64],
    quiz_version: i32,
    assignment_version: Option<i32>,
) -> Result<(), sqlx::Error> {
    if override_ids.is_empty() {
        return Ok(());
    }
    let mut scope = crate::shards::WriteScope::for_parent(pool, override_ids[0]).await?;
    sqlx::query(
        "UPDATE assignment_overrides SET quiz_version = $2, assignment_version = COALESCE($3, assignment_version) \
         WHERE id = ANY($1)",
    )
    .bind(scope.stored_slice(override_ids)?)
    .bind(quiz_version)
    .bind(assignment_version)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await
}

/// An override of the assignment, outside `except_ids` and not deleted, that
/// overrides the due date to blank (`assignment_overrides_due_date_ok?`).
pub async fn assignment_has_blank_due_override(
    pool: &PgPool,
    assignment_id: i64,
    except_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM assignment_overrides WHERE assignment_id = $1 AND NOT (id = ANY($2)) \
           AND due_at_overridden AND due_at IS NULL AND workflow_state <> 'deleted')",
    )
    .bind(assignment_id)
    .bind(except_ids)
    .fetch_one(pool)
    .await
}

/// `course.assignment_groups.find_or_create_by(name:, workflow_state: "available")`:
/// a new group goes to the end of the course's available groups (`acts_as_list`).
pub async fn find_or_create_available_assignment_group(
    pool: &PgPool,
    course_id: i64,
    root_account_id: Option<i64>,
    name: &str,
    default_assignment_name: &str,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let found: Option<(i64,)> = sqlx::query_as(
        "SELECT id FROM assignment_groups \
         WHERE context_id = $1 AND context_type = 'Course' AND name = $2 AND workflow_state = 'available' LIMIT 1",
    )
    .bind(course_id)
    .bind(name)
    .fetch_optional(pool)
    .await?;
    if let Some((id,)) = found {
        return Ok(id);
    }
    let (max_pos,): (Option<i32>,) = sqlx::query_as(
        "SELECT MAX(position) FROM assignment_groups \
         WHERE context_id = $1 AND context_type = 'Course' AND workflow_state = 'available'",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    let group = create_assignment_group(
        pool,
        &NewAssignmentGroup {
            course_id,
            root_account_id,
            name,
            default_assignment_name,
            position: max_pos.unwrap_or(0) + 1,
            group_weight: 0.0,
            rules: None,
            sis_source_id: None,
            integration_data: None,
            now,
        },
    )
    .await?;
    Ok(group.id)
}

/// The columns `Exporters::Quizzes2Exporter#assignment_params` sets beyond
/// what `create_assignment` writes.
pub async fn set_quizzes2_migration_fields(
    pool: &PgPool,
    assignment_id: i64,
    settings_json: &str,
    migrate_from_id: i64,
    duplication_started_at: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query(
        "UPDATE assignments SET settings = $2::jsonb, migrate_from_id = $3, duplication_started_at = $4 WHERE id = $1",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(settings_json)
    .bind(scope.stored(migrate_from_id)?)
    .bind(duplication_started_at)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await
}

/// `Assignment.active.where(assignment_group_id:).pluck(:id, :position)`.
pub async fn active_assignment_positions_in_group(
    pool: &PgPool,
    assignment_group_id: i64,
) -> Result<Vec<(i64, Option<i32>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, position FROM assignments WHERE assignment_group_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(assignment_group_id)
    .fetch_all(pool)
    .await
}

/// `assignment.settings = ...` on a just-created row (the jsonb `settings` column).
pub async fn set_assignment_settings(pool: &PgPool, assignment_id: i64, settings_json: &str) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query("UPDATE assignments SET settings = $2::jsonb WHERE id = $1")
        .bind(scope.stored(assignment_id)?)
        .bind(settings_json)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `update_attribute(:muted, value)`: the column and `updated_at`.
pub async fn set_assignment_muted(pool: &PgPool, assignment_id: i64, muted: bool, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    let __res = {
    sqlx::query("UPDATE assignments SET muted = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(assignment_id)?)
        .bind(muted)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `AbstractAssignment#ensure_post_policy(post_manually:)`: build the policy when
/// missing, then `update!` (a write only when the value changes).
pub async fn ensure_assignment_post_policy(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    post_manually: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let __res = {
    sqlx::query(
        "INSERT INTO post_policies (course_id, assignment_id, post_manually, root_account_id, created_at, updated_at) \
         SELECT $1, $2, $3, c.root_account_id, $4, $4 FROM courses c \
         WHERE c.id = $1 AND NOT EXISTS (SELECT 1 FROM post_policies WHERE assignment_id = $2)",
    )
    .bind(scope.stored(course_id)?)
    .bind(scope.stored(assignment_id)?)
    .bind(post_manually)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query("UPDATE post_policies SET post_manually = $2, updated_at = $3 WHERE assignment_id = $1 AND post_manually IS DISTINCT FROM $2")
        .bind(scope.stored(assignment_id)?)
        .bind(post_manually)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// What `each_submission_type` destroys with an assignment.
pub enum DestroySubmittable {
    None,
    Topic(i64),
    Quiz(i64),
    /// a page, a group topic, a topic with a file, another sub-assignment,
    /// or both a topic and a quiz
    Other,
}

/// `each_submission_type { |s| s.destroy if s && !s.deleted? }` for an
/// assignment's `discussion_topic` (first root topic by `created_at`) and
/// `quiz` (`has_one`, no order). Content tags are destroyed separately.
pub async fn assignment_destroy_submittable(
    pool: &PgPool,
    assignment_id: i64,
    deleting_quiz: Option<i64>,
) -> Result<DestroySubmittable, sqlx::Error> {
    let topic: Option<(i64, String, Option<String>, Option<i64>)> = sqlx::query_as(
        "SELECT id, workflow_state, type, attachment_id FROM discussion_topics \
         WHERE assignment_id = $1 AND root_topic_id IS NULL ORDER BY created_at LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await?;
    let quizzes: Vec<(i64, String)> =
        sqlx::query_as("SELECT id, workflow_state FROM quizzes WHERE assignment_id = $1 AND id IS DISTINCT FROM $2")
            .bind(assignment_id)
            .bind(deleting_quiz)
            .fetch_all(pool)
            .await?;
    let topic = topic.filter(|t| t.1 != "deleted");
    let others: bool = sqlx::query_scalar(
        "SELECT ( \
           EXISTS(SELECT 1 FROM wiki_pages WHERE assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM assignments WHERE parent_assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM discussion_topics c JOIN discussion_topics r ON c.root_topic_id = r.id \
                     WHERE r.assignment_id = $1 AND c.workflow_state <> 'deleted') \
         )",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    if others || quizzes.len() > 1 {
        return Ok(DestroySubmittable::Other);
    }
    let quiz = quizzes.first().filter(|q| q.1 != "deleted").map(|q| q.0);
    Ok(match (topic, quiz) {
        (None, None) => DestroySubmittable::None,
        (Some((id, _, kind, att)), None) if kind.as_deref().is_none_or(|k| k == "DiscussionTopic") && att.is_none() => {
            DestroySubmittable::Topic(id)
        }
        (None, Some(id)) => DestroySubmittable::Quiz(id),
        _ => DestroySubmittable::Other,
    })
}


/// The graded topic `each_submission_type` destroys with its assignment, when it is
/// the only linked item: one active, non-announcement root topic without a file,
/// and no quiz, page, content tag or checkpoint on the assignment.
/// The one active quiz of an assignment linked to nothing else (no module
/// tag on the assignment or the quiz, no other submittable).
pub async fn assignment_sole_quiz(pool: &PgPool, course_id: i64, assignment_id: i64) -> Result<Option<i64>, sqlx::Error> {
    let quizzes: Vec<(i64,)> = sqlx::query_as(
        "SELECT id FROM quizzes WHERE assignment_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await?;
    let [(quiz_id,)] = quizzes.as_slice() else {
        return Ok(None);
    };
    let (linked,): (bool,) = sqlx::query_as(
        "SELECT EXISTS(SELECT 1 FROM content_tags \
           WHERE content_type IN ('Quizzes::Quiz', 'Quiz') AND content_id = $1 AND context_type = 'Course' \
             AND context_id = $2 AND workflow_state <> 'deleted')",
    )
    .bind(quiz_id)
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    if linked || assignment_has_links_besides_quiz(pool, assignment_id, *quiz_id).await? {
        return Ok(None);
    }
    Ok(Some(*quiz_id))
}

pub async fn assignment_sole_graded_topic(pool: &PgPool, assignment_id: i64) -> Result<Option<i64>, sqlx::Error> {
    let topics: Vec<(i64, Option<String>, Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT id, type, root_topic_id, attachment_id FROM discussion_topics \
         WHERE assignment_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await?;
    let [(id, kind, root, att)] = topics.as_slice() else {
        return Ok(None);
    };
    if kind.as_deref().is_some_and(|k| k != "DiscussionTopic") || root.is_some() || att.is_some() {
        return Ok(None);
    }
    let (others,): (bool,) = sqlx::query_as(
        "SELECT ( \
           EXISTS(SELECT 1 FROM quizzes WHERE assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM wiki_pages WHERE assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM content_tags WHERE content_type = 'Assignment' AND content_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM content_tags WHERE context_type = 'Assignment' AND context_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM content_tags WHERE content_type = 'DiscussionTopic' AND content_id = $2 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM assignments WHERE parent_assignment_id = $1 AND workflow_state <> 'deleted') \
           OR EXISTS(SELECT 1 FROM discussion_topics WHERE root_topic_id = $2 AND workflow_state <> 'deleted') \
         )",
    )
    .bind(assignment_id)
    .bind(id)
    .fetch_one(pool)
    .await?;
    Ok((!others).then_some(*id))
}

/// The `type`s of a user's active (not deleted, rejected, completed or inactive)
/// enrollments in a course.
pub async fn user_course_enrollment_types(pool: &PgPool, course_id: i64, user_id: i64) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT type FROM enrollments WHERE course_id = $1 AND user_id = $2 \
         AND workflow_state NOT IN ('deleted', 'rejected', 'completed', 'inactive') ORDER BY type",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// `assignment_overrides.active.where(due_at_overridden: true).where.not(due_at: nil).distinct.pluck(:due_at)`.
pub async fn active_overridden_due_dates(pool: &PgPool, assignment_id: i64) -> Result<Vec<NaiveDateTime>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT due_at FROM assignment_overrides WHERE assignment_id = $1 \
         AND workflow_state = 'active' AND due_at_overridden = TRUE AND due_at IS NOT NULL",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

/// A student's `module_items_visible_to` rows for an assignment, before the
/// differentiated-visibility filter: active tags in active modules.
pub async fn assignment_visible_module_item_ids(pool: &PgPool, assignment_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT ct.id FROM content_tags ct \
         INNER JOIN context_modules cm ON cm.id = ct.context_module_id \
         WHERE ct.tag_type = 'context_module' AND ct.content_type = 'Assignment' AND ct.content_id = $1 \
           AND ct.workflow_state = 'active' AND cm.workflow_state = 'active' ORDER BY ct.id",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

/// `Attachment#copy_to_folder!(folder)` for a student annotation document
/// (`clone_for(course, nil, force_copy: true)` then the copy's first save):
/// record the source's `ClonedItem`, then insert a root-linked copy in `folder_id`.
/// `locked` is the clone's `set_publish_state_for_usage_rights` (the source's own
/// lock wins). Returns the copy's id.
#[allow(clippy::too_many_arguments)]
pub async fn copy_attachment_to_course_folder(
    pool: &PgPool,
    source_id: i64,
    course_id: i64,
    folder_id: i64,
    root_account_id: i64,
    usage_rights_required: bool,
    migration_key: &str,
    uuid: &str,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    copy_attachment_to_folder(
        pool, source_id, "Course", course_id, folder_id, root_account_id,
        usage_rights_required, migration_key, uuid, now,
    )
    .await
}

/// Shared `Attachment#clone_for` insert for annotation and submission folders.
#[allow(clippy::too_many_arguments)]
pub async fn copy_attachment_to_folder(
    pool: &PgPool,
    source_id: i64,
    context_type: &str,
    context_id: i64,
    folder_id: i64,
    root_account_id: i64,
    usage_rights_required: bool,
    migration_key: &str,
    uuid: &str,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let cloned: Option<i64> = sqlx::query_scalar("SELECT cloned_item_id FROM attachments WHERE id = $1")
        .bind(source_id)
        .fetch_one(pool)
        .await?;
    let cloned_item_id = match cloned {
        Some(c) => c,
        None => {
            let c: i64 = { let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?; let __raw = sqlx::query_scalar(
                "INSERT INTO cloned_items (original_item_id, original_item_type, created_at, updated_at) \
                 VALUES ($1, 'Attachment', $2, $2) RETURNING id",
            )
            .bind(scope.stored(source_id)?)
            .bind(now)
            .fetch_one(&mut *scope.tx)
            .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; __r };
            { let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?; let __r = sqlx::query("UPDATE attachments SET cloned_item_id = $1 WHERE id = $2")
                .bind(scope.stored(c)?)
                .bind(scope.stored(source_id)?)
                .execute(&mut *scope.tx)
                .await?; scope.tx.commit().await?; __r };
            c
        }
    };
    { let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?; let __raw = sqlx::query_scalar(
        "INSERT INTO attachments \
           (context_id, context_type, size, folder_id, content_type, filename, uuid, display_name, \
            created_at, updated_at, workflow_state, user_id, locked, file_state, deleted_at, position, \
            lock_at, unlock_at, could_be_locked, root_attachment_id, cloned_item_id, migration_id, \
            namespace, media_entry_id, md5, encoding, need_notify, upload_error_message, \
            replacement_attachment_id, usage_rights_id, modified_at, viewed_at, instfs_uuid, \
            root_account_id, category, word_count, visibility_level, only_visible_to_overrides) \
         SELECT $2, $10, r.size, $3, r.content_type, r.filename, $4, s.display_name, \
            $5, $5, 'processed', NULL, \
            COALESCE(s.locked, FALSE) OR ($6 AND s.usage_rights_id IS NULL), \
            s.file_state, s.deleted_at, s.position, \
            s.lock_at, s.unlock_at, s.could_be_locked, r.id, $7, $8, \
            r.namespace, s.media_entry_id, r.md5, s.encoding, s.need_notify, s.upload_error_message, \
            s.replacement_attachment_id, s.usage_rights_id, COALESCE(s.modified_at, $5), s.viewed_at, s.instfs_uuid, \
            $9, s.category, s.word_count, s.visibility_level, s.only_visible_to_overrides \
         FROM attachments s JOIN attachments r ON r.id = COALESCE(s.root_attachment_id, s.id) \
         WHERE s.id = $1 \
         RETURNING id",
    )
    .bind(scope.stored(source_id)?)
    .bind(scope.stored(context_id)?)
    .bind(scope.stored(folder_id)?)
    .bind(uuid)
    .bind(now)
    .bind(usage_rights_required)
    .bind(scope.stored(cloned_item_id)?)
    .bind(migration_key)
    .bind(scope.stored(root_account_id)?)
    .bind(context_type)
    .fetch_one(&mut *scope.tx)
    .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; Ok(__r) }
}

/// `assignment.annotatable_attachment = copy` before the create's save.
pub async fn set_assignment_annotatable_attachment(
    pool: &PgPool,
    assignment_id: i64,
    attachment_id: i64,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    sqlx::query("UPDATE assignments SET annotatable_attachment_id = $2 WHERE id = $1")
        .bind(scope.stored(assignment_id)?)
        .bind(scope.stored(attachment_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `touch_context` on a course (`update_all(updated_at:)`).
pub async fn touch_course(pool: &PgPool, course_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    sqlx::query("UPDATE courses SET updated_at = $2 WHERE id = $1")
        .bind(scope.stored(course_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `preload_student_ids_for_adhoc_overrides` for one override and a viewer
/// who sees the whole course: Rails' pluck, same SQL, so the same row order
/// (it has no ORDER BY).
pub async fn adhoc_preloaded_student_ids(pool: &PgPool, override_id: i64, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    // Rails plucks on the course's shard (`visible_user_ids.primary_shard`).
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT DISTINCT \"assignment_override_students\".\"assignment_override_id\", \"assignment_override_students\".\"user_id\" \
         FROM \"assignment_override_students\" \
         INNER JOIN \"enrollments\" ON assignment_override_students.user_id=enrollments.user_id \
         WHERE \"assignment_override_students\".\"assignment_override_id\" = $1 \
         AND \"assignment_override_students\".\"workflow_state\" = 'active' \
         AND \"enrollments\".\"course_id\" = $2 \
         AND (enrollments.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive'))",
    )
    .bind(scope.stored(override_id)?)
    .bind(scope.stored(course_id)?)
    .persistent(false)
    .fetch_all(&mut *scope.tx)
    .await?;
    rows.into_iter().map(|r| scope.returned(r.1)).collect()
}

/// An override as `OverrideListPresenter` reads it.
#[derive(Debug, Clone, FromRow)]
pub struct ListedOverride {
    pub id: i64,
    pub title: String,
    pub set_type: Option<String>,
    pub set_id: Option<i64>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub context_module_id: Option<i64>,
    pub unassign_item: bool,
    pub due_at_overridden: bool,
}

/// `overrides_for_assignment_and_user`'s two queries for a viewer with full
/// enrollment visibility (`all_assignment_overrides`, non-ADHOC then ADHOC
/// with a visible student), as Rails writes them: neither has an ORDER BY, so
/// the same SQL gives Rails' row order.
pub async fn override_list_overrides(
    pool: &PgPool,
    assignment_id: i64,
    course_id: i64,
    module_ids: &[i64],
) -> Result<(Vec<ListedOverride>, Vec<ListedOverride>), sqlx::Error> {
    let modules = match module_ids {
        [] => "1=0".to_string(),
        [m] => format!("\"assignment_overrides\".\"context_module_id\" = {m}"),
        ms => format!(
            "\"assignment_overrides\".\"context_module_id\" IN ({})",
            ms.iter().map(i64::to_string).collect::<Vec<_>>().join(", ")
        ),
    };
    let scope = format!(
        "(\"assignment_overrides\".\"assignment_id\" = {assignment_id} OR \"assignment_overrides\".\"workflow_state\" = 'active' AND {modules}) \
         AND \"assignment_overrides\".\"workflow_state\" = 'active'"
    );
    let non_adhoc = sqlx::query_as(&format!(
        "SELECT \"assignment_overrides\".* FROM \"public\".\"assignment_overrides\" WHERE {scope} \
         AND \"assignment_overrides\".\"set_type\" != 'ADHOC'"
    ))
    .persistent(false)
    .fetch_all(pool)
    .await?;
    let adhoc = sqlx::query_as(&format!(
        "SELECT DISTINCT assignment_overrides.* FROM \"public\".\"assignment_overrides\" \
         INNER JOIN \"public\".\"assignment_override_students\" ON \"assignment_override_students\".\"workflow_state\" = 'active' \
         AND \"assignment_override_students\".\"assignment_override_id\" = \"assignment_overrides\".\"id\" \
         INNER JOIN \"public\".\"enrollments\" ON assignment_override_students.user_id=enrollments.user_id \
         WHERE {scope} AND \"enrollments\".\"course_id\" = {course_id} \
         AND (enrollments.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive'))"
    ))
    .persistent(false)
    .fetch_all(pool)
    .await?;
    Ok((non_adhoc, adhoc))
}

/// `preload_student_ids_for_adhoc_overrides` for a viewer with full
/// enrollment visibility: `(override id, user id)` pairs.
pub async fn override_list_adhoc_students(
    pool: &PgPool,
    override_ids: &[i64],
    course_id: i64,
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT aos.assignment_override_id, aos.user_id FROM assignment_override_students aos \
         INNER JOIN enrollments ON aos.user_id = enrollments.user_id \
         WHERE aos.assignment_override_id = ANY($1) AND aos.workflow_state = 'active' \
         AND enrollments.course_id = $2 \
         AND enrollments.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')",
    )
    .bind(override_ids)
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `context_module_overrides.map(&:context_module_id)` and `course_overrides?`
/// for `visible_to_everyone`.
pub async fn override_list_everyone_facts(
    pool: &PgPool,
    assignment_id: i64,
    module_ids: &[i64],
) -> Result<(Vec<i64>, bool), sqlx::Error> {
    let with_overrides: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT context_module_id FROM assignment_overrides \
         WHERE workflow_state = 'active' AND context_module_id = ANY($1)",
    )
    .bind(module_ids)
    .fetch_all(pool)
    .await?;
    let course: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM assignment_overrides \
         WHERE assignment_id = $1 AND workflow_state = 'active' AND set_type = 'Course')",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    Ok((with_overrides, course))
}

/// Whether the viewer's course enrollments all limit them to their sections
/// (`visibility_limited_to_course_sections?`), so enrollment visibility isn't full.
pub async fn viewer_limited_to_sections(pool: &PgPool, course_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COALESCE(bool_or(limit_privileges_to_course_section), false) FROM enrollments \
         WHERE course_id = $1 AND user_id = $2 AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `course.active_course_sections.map(&:id)`.
pub async fn course_active_section_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM course_sections WHERE course_id = $1 AND workflow_state <> 'deleted'")
        .bind(course_id)
        .fetch_all(pool)
        .await
}

// Additive DB helpers for Item 4 (unregistered routes on assignments & assignments_api).
// Append to rust/crates/db/src/assignments_store.rs.

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct BasicUserRow {
    pub id: i64,
    pub name: Option<String>,
}

/// `Course#students.find(user_id)` — matches `student_enrollments` scope.
pub async fn find_course_student_basic(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<BasicUserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, u.name \
         FROM users u \
         INNER JOIN enrollments e ON e.user_id = u.id \
         WHERE e.course_id = $1 AND u.id = $2 \
           AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `AbstractAssignment#group_students(student)`: finds the student's active group
/// in `group_category_id` and returns all members in `admin_visible_student_enrollments`
/// ordered by `users.id`. Returns `None` if the student is not in any group in that category.
pub async fn assignment_group_members_basic(
    pool: &PgPool,
    course_id: i64,
    group_category_id: i64,
    student_id: i64,
) -> Result<Option<Vec<BasicUserRow>>, sqlx::Error> {
    let group_id: Option<i64> = sqlx::query_scalar(
        "SELECT g.id \
         FROM groups g \
         INNER JOIN group_memberships gm ON gm.group_id = g.id \
         WHERE g.group_category_id = $1 \
           AND g.workflow_state <> 'deleted' \
           AND gm.user_id = $2 \
           AND gm.workflow_state = 'accepted' \
         ORDER BY g.id ASC LIMIT 1",
    )
    .bind(group_category_id)
    .bind(student_id)
    .fetch_optional(pool)
    .await?;
    let Some(gid) = group_id else {
        return Ok(None);
    };
    let rows = sqlx::query_as(
        "SELECT DISTINCT u.id, u.name \
         FROM users u \
         INNER JOIN group_memberships gm ON gm.user_id = u.id \
         INNER JOIN enrollments e ON e.user_id = u.id \
         WHERE gm.group_id = $1 AND gm.workflow_state = 'accepted' \
           AND e.course_id = $2 \
           AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted') \
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
         ORDER BY u.id ASC",
    )
    .bind(gid)
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    Ok(Some(rows))
}

/// `Course#students_visible_to(viewer)` without section-limitation check (caller checks
/// `user_has_limited_section_visibility` first): `student_enrollments` + `User.active`.
pub async fn find_active_course_student(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<BasicUserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, u.name \
         FROM users u \
         INNER JOIN enrollments e ON e.user_id = u.id \
         WHERE e.course_id = $1 AND u.id = $2 \
           AND u.workflow_state <> 'deleted' \
           AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `acts_as_list#insert_at` shift for a brand-new duplicate assignment inserted at `pos`
/// (before the new row is inserted with `position = pos`): shifts existing rows in
/// `assignment_group_id` with `position >= pos` up by 1.
pub async fn shift_group_positions_for_insert(
    pool: &PgPool,
    assignment_group_id: i64,
    pos: i32,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_group_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE assignments SET position = position + 1 \
         WHERE assignment_group_id = $1 AND position >= $2",
    )
    .bind(scope.stored(assignment_group_id)?)
    .bind(pos)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Like `insert_duplicate_assignment`, but inserts at an explicit `position`
/// (for `assignments_api#duplicate`'s `insert_at(target_assignment.position + 1)`).
pub async fn insert_duplicate_assignment_at(
    pool: &PgPool,
    src_id: i64,
    title: &str,
    position: Option<i32>,
    course_id: i64,
    group_id: Option<i64>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let cols: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns \
         WHERE table_schema = 'public' AND table_name = 'assignments' ORDER BY ordinal_position",
    )
    .fetch_all(pool)
    .await?;
    let reset = |c: &str| -> Option<&'static str> {
        Some(match c {
            "id" => return None,
            "title" => "$2",
            "workflow_state" => "'unpublished'",
            "created_at" | "updated_at" => "$3",
            "lti_context_id" => "NULL",
            "duplicate_of_id" => "a.id",
            "integration_data" | "integration_id" | "migration_id" | "sis_source_id" | "turnitin_id" | "grades_published_at" => "NULL",
            "peer_review_count" => "0",
            "peer_reviews_assigned" => "false",
            "post_to_sis" => "false",
            "position" => "$4",
            "context_id" => "$5",
            "assignment_group_id" => "$6",
            _ => "",
        })
    };
    let mut names = Vec::new();
    let mut exprs = Vec::new();
    for c in &cols {
        match reset(c) {
            None => continue,
            Some("") => {
                names.push(format!("\"{c}\""));
                exprs.push(format!("a.\"{c}\""));
            }
            Some(e) => {
                names.push(format!("\"{c}\""));
                exprs.push(e.to_string());
            }
        }
    }
    let sql = format!(
        "INSERT INTO assignments ({}) SELECT {} FROM assignments a WHERE a.id = $1 RETURNING id",
        names.join(", "),
        exprs.join(", ")
    );
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let id: i64 = sqlx::query_scalar(&sql)
        .bind(scope.stored(src_id)?)
        .bind(title)
        .bind(now)
        .bind(position)
        .bind(scope.stored(course_id)?)
        .bind(scope.stored_opt(group_id)?)
        .fetch_one(&mut *scope.tx)
        .await?;
    let id = scope.returned(id)?;
    scope.tx.commit().await?;
    Ok(id)
}

/// Populates `lti_context_id` on a freshly duplicated assignment (matching Rails'
/// second save after `insert_at`, which generates v2 with `lti_context_id`).
pub async fn set_assignment_lti_context_id_uuid(
    pool: &PgPool,
    asg_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, asg_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE assignments SET lti_context_id = gen_random_uuid()::text, updated_at = $2 WHERE id = $1",
    )
    .bind(scope.stored(asg_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `Assignment.active.where(assignment_group_id:).pluck(:id, :position)` for `new_positions`.
pub async fn active_group_positions(
    pool: &PgPool,
    assignment_group_id: i64,
) -> Result<Vec<(i64, Option<i32>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, position FROM assignments \
         WHERE assignment_group_id = $1 AND type = 'Assignment' AND workflow_state <> 'deleted' \
         ORDER BY id ASC",
    )
    .bind(assignment_group_id)
    .fetch_all(pool)
    .await
}

/// `retry_alignment_clone`: sets `workflow_state = 'outcome_alignment_cloning'` and `duplication_started_at = now`.
pub async fn set_assignment_outcome_alignment_cloning(
    pool: &PgPool,
    asg_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, asg_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE assignments \
         SET workflow_state = 'outcome_alignment_cloning', duplication_started_at = $2, updated_at = $2 \
         WHERE id = $1",
    )
    .bind(scope.stored(asg_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `Account#settings` raw YAML for a root account (used to check `provision.outcomes`).
pub async fn account_settings_raw(
    pool: &PgPool,
    account_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT settings FROM accounts WHERE id = $1")
        .bind(account_id)
        .fetch_optional(pool)
        .await
        .map(|o| o.flatten())
}

/// `old_assignment.quiz.present?` (for `assignments_api#duplicate` & `publish_quizzes`).
pub async fn assignment_has_quiz(pool: &PgPool, asg_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM quizzes WHERE assignment_id = $1)")
        .bind(asg_id)
        .fetch_one(pool)
        .await
}

/// `assignment.updated_at` (for `AccessibilityResourceScan#resource_updated_at`).
pub async fn assignment_updated_at(
    pool: &PgPool,
    asg_id: i64,
) -> Result<Option<NaiveDateTime>, sqlx::Error> {
    sqlx::query_scalar("SELECT updated_at FROM assignments WHERE id = $1")
        .bind(asg_id)
        .fetch_optional(pool)
        .await
        .map(|o| o.flatten())
}

/// `assignments#publish_quizzes` / `#unpublish_quizzes`: update `workflow_state` and `updated_at`.
pub async fn set_assignment_workflow_state(
    pool: &PgPool,
    asg_id: i64,
    state: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, asg_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE assignments SET workflow_state = $2, updated_at = $3 WHERE id = $1",
    )
    .bind(scope.stored(asg_id)?)
    .bind(state)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Active assignments in `course_id` whose `id` is in `ids`, ordered by id.
pub async fn find_active_assignments_by_ids(
    pool: &PgPool,
    course_id: i64,
    ids: &[i64],
) -> Result<Vec<AssignmentWriteMeta>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let mut out = Vec::new();
    for &id in ids {
        if let Some(m) = find_active_assignment_meta(pool, course_id, id).await? {
            out.push(m);
        }
    }
    Ok(out)
}

// --- Accessibility Resource Scan helpers for Assignment ---

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AssignmentA11yScanRow {
    pub id: i64,
    pub course_id: i64,
    pub assignment_id: Option<i64>,
    pub resource_name: Option<String>,
    pub resource_workflow_state: String,
    pub resource_updated_at: Option<NaiveDateTime>,
    pub workflow_state: String,
    pub error_message: Option<String>,
    pub issue_count: i32,
}

pub async fn find_pending_assignment_a11y_scan(
    conn: &mut sqlx::PgConnection,
    assignment_id: i64,
) -> Result<Option<AssignmentA11yScanRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, assignment_id, resource_name, resource_workflow_state, \
                resource_updated_at, workflow_state, error_message, issue_count \
         FROM accessibility_resource_scans \
         WHERE assignment_id = $1 AND workflow_state IN ('queued', 'in_progress') \
         ORDER BY id ASC LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(conn)
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn upsert_assignment_a11y_scan(
    conn: &mut sqlx::PgConnection,
    course_id: i64,
    root_account_id: i64,
    assignment_id: i64,
    title: Option<&str>,
    published: bool,
    asg_updated_at: Option<NaiveDateTime>,
    workflow_state: &str,
    now: NaiveDateTime,
) -> Result<AssignmentA11yScanRow, sqlx::Error> {
    let res_state = if published { "published" } else { "unpublished" };
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM accessibility_resource_scans \
         WHERE assignment_id = $1 ORDER BY id ASC LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = existing {
        sqlx::query_as(
            "UPDATE accessibility_resource_scans SET \
                course_id = $2, workflow_state = $3, resource_name = $4, \
                resource_workflow_state = $5, resource_updated_at = $6, \
                issue_count = 0, error_message = NULL, updated_at = $7 \
             WHERE id = $1 \
             RETURNING id, course_id, assignment_id, resource_name, resource_workflow_state, \
                       resource_updated_at, workflow_state, error_message, issue_count",
        )
        .bind(id)
        .bind(course_id)
        .bind(workflow_state)
        .bind(title)
        .bind(res_state)
        .bind(asg_updated_at)
        .bind(now)
        .fetch_one(conn)
        .await
    } else {
        sqlx::query_as(
            "INSERT INTO accessibility_resource_scans \
                (course_id, root_account_id, assignment_id, workflow_state, resource_name, \
                 resource_workflow_state, resource_updated_at, issue_count, is_syllabus, \
                 created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, 0, false, $8, $8) \
             RETURNING id, course_id, assignment_id, resource_name, resource_workflow_state, \
                       resource_updated_at, workflow_state, error_message, issue_count",
        )
        .bind(course_id)
        .bind(root_account_id)
        .bind(assignment_id)
        .bind(workflow_state)
        .bind(title)
        .bind(res_state)
        .bind(asg_updated_at)
        .bind(now)
        .fetch_one(conn)
        .await
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_assignment_a11y_issue(
    conn: &mut sqlx::PgConnection,
    scan_id: i64,
    course_id: i64,
    root_account_id: i64,
    assignment_id: i64,
    rule_type: &str,
    node_path: &str,
    metadata_json: &str,
    now: NaiveDateTime,
) -> Result<crate::discussions_store::A11yIssueRow, sqlx::Error> {
    sqlx::query_as(
        "INSERT INTO accessibility_issues \
            (accessibility_resource_scan_id, course_id, root_account_id, assignment_id, \
             rule_type, node_path, metadata, workflow_state, is_syllabus, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7::jsonb, 'active', false, $8, $8) \
         RETURNING id, rule_type, node_path, workflow_state, metadata::text AS metadata",
    )
    .bind(scan_id)
    .bind(course_id)
    .bind(root_account_id)
    .bind(assignment_id)
    .bind(rule_type)
    .bind(node_path)
    .bind(metadata_json)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn finish_assignment_a11y_scan(
    conn: &mut sqlx::PgConnection,
    scan_id: i64,
    workflow_state: &str,
    issue_count: i32,
    error_message: Option<&str>,
    now: NaiveDateTime,
) -> Result<AssignmentA11yScanRow, sqlx::Error> {
    sqlx::query_as(
        "UPDATE accessibility_resource_scans SET \
            workflow_state = $2, issue_count = $3, error_message = $4, \
            closed_at = CASE WHEN $2 = 'completed' THEN NULL ELSE closed_at END, \
            updated_at = $5 \
         WHERE id = $1 \
         RETURNING id, course_id, assignment_id, resource_name, resource_workflow_state, \
                   resource_updated_at, workflow_state, error_message, issue_count",
    )
    .bind(scan_id)
    .bind(workflow_state)
    .bind(issue_count)
    .bind(error_message)
    .bind(now)
    .fetch_one(conn)
    .await
}

/// `assignment.assignment_overrides.exists?`: any override row, deleted ones too
/// (the association has no state scope).
pub async fn any_override_row(pool: &PgPool, assignment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM assignment_overrides WHERE assignment_id = $1)")
        .bind(assignment_id)
        .fetch_one(pool)
        .await
}

/// `assignments.time_zone_edited`, the zone `infer_all_day` reads.
pub async fn assignment_time_zone_edited(pool: &PgPool, assignment_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT time_zone_edited FROM assignments WHERE id = $1")
        .bind(assignment_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// Another assignment in the root account holds `sis_source_id`
/// (`validates :sis_source_id, uniqueness: { scope: :root_account_id }`).
pub async fn assignment_sis_source_id_taken(
    pool: &PgPool,
    root_account_id: i64,
    sis_source_id: &str,
    exclude_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM assignments \
         WHERE root_account_id = $1 AND sis_source_id = $2 AND id <> $3)",
    )
    .bind(root_account_id)
    .bind(sis_source_id)
    .bind(exclude_id)
    .fetch_one(pool)
    .await
}

/// `@context_enrollment` (or an active/pending `ObserverEnrollment`) with its
/// `enrollment_states` fields for `Enrollment#state_based_on_date`.
#[derive(Debug, Clone, FromRow)]
pub struct ContextEnrollmentInfo {
    pub enrollment_type: String,
    pub workflow_state: String,
    pub es_state: String,
    pub restricted_access: bool,
}

impl ContextEnrollmentInfo {
    /// `Enrollment#state_based_on_date` + `EnrollmentState#get_effective_state`.
    pub fn state_based_on_date(&self) -> &str {
        if matches!(self.workflow_state.as_str(), "invited" | "active" | "completed") {
            if self.restricted_access {
                "inactive"
            } else if self.es_state == "pending_invited" {
                "invited"
            } else if self.es_state == "pending_active" {
                "accepted"
            } else {
                self.es_state.as_str()
            }
        } else {
            self.workflow_state.as_str()
        }
    }
}

/// `@context_enrollment` (`ApplicationController#get_context`): the user's
/// highest-ranked non-deleted enrollment in `course_id` with its state.
pub async fn context_enrollment_info(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<ContextEnrollmentInfo>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.type AS enrollment_type, e.workflow_state, \
                es.state AS es_state, COALESCE(es.restricted_access, false) AS restricted_access \
         FROM enrollments e \
         JOIN enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 AND e.user_id = $2 AND e.workflow_state <> 'deleted' \
         ORDER BY CASE WHEN es.restricted_access THEN 3 WHEN es.state = 'active' THEN 0 \
                       WHEN es.state IN ('invited', 'creation_pending', 'pending_active', 'pending_invited') THEN 1 \
                       WHEN es.state = 'completed' THEN 2 WHEN es.state = 'inactive' THEN 3 \
                       WHEN es.state = 'rejected' THEN 4 WHEN es.state = 'deleted' THEN 5 ELSE 6 END, \
                  CASE e.type WHEN 'TeacherEnrollment' THEN 0 WHEN 'TaEnrollment' THEN 1 \
                       WHEN 'DesignerEnrollment' THEN 2 WHEN 'StudentEnrollment' THEN 3 \
                       WHEN 'StudentViewEnrollment' THEN 4 WHEN 'ObserverEnrollment' THEN 5 ELSE 6 END \
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `ObserverEnrollment.active_or_pending.where(course:, user:, associated_user:).first`.
pub async fn active_or_pending_observer_enrollment_for(
    pool: &PgPool,
    course_id: i64,
    observer_id: i64,
    student_id: i64,
) -> Result<Option<ContextEnrollmentInfo>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.type AS enrollment_type, e.workflow_state, \
                es.state AS es_state, COALESCE(es.restricted_access, false) AS restricted_access \
         FROM enrollments e \
         JOIN enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 AND e.user_id = $2 AND e.associated_user_id = $3 \
           AND e.type = 'ObserverEnrollment' \
           AND e.workflow_state IN ('active', 'invited', 'creation_pending') \
         ORDER BY e.id ASC LIMIT 1",
    )
    .bind(course_id)
    .bind(observer_id)
    .bind(student_id)
    .fetch_optional(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct ObservedUserRow {
    pub id: i64,
    pub name: Option<String>,
    pub created_at: NaiveDateTime,
    pub sortable_name: Option<String>,
    pub short_name: Option<String>,
}

/// Users for `ObserverEnrollmentsHelper#observed_users`.
pub async fn observed_user_rows(
    pool: &PgPool,
    user_ids: &[i64],
) -> Result<Vec<ObservedUserRow>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, created_at, sortable_name, short_name \
         FROM users WHERE id = ANY($1)",
    )
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// Active student section IDs for `AbstractAssignment#enrollment_active_for_assignment?`.
pub async fn user_active_student_section_ids(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT course_section_id FROM enrollments \
         WHERE user_id = $1 AND course_id = $2 \
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment') \
           AND workflow_state = 'active'",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Representative user IDs for a group-graded assignment (`AbstractAssignment#representatives`),
/// used by `downloadable_submissions?` on `assignments#show`.
pub async fn assignment_group_representative_ids(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    group_category_id: i64,
    vis: &crate::gradebook_rows::EnrollmentVisibilityFilter,
    visible_assigned_ids: Option<&[i64]>,
) -> Result<Vec<i64>, sqlx::Error> {
    if vis.none {
        return Ok(vec![]);
    }
    // `context.students_visible_to(user, include: [:inactive])`: active, invited, creation_pending, inactive
    let students: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT DISTINCT ON (u.id) u.id, COALESCE(u.sortable_name, ''), e.workflow_state \
         FROM users u \
         JOIN enrollments e ON e.user_id = u.id \
         WHERE e.course_id = $1 \
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
           AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted') \
           AND ($2 OR e.type <> 'StudentViewEnrollment') \
           AND ($3::int8[] IS NULL OR e.course_section_id = ANY($3)) \
           AND ($4::int8[] IS NULL OR e.user_id = ANY($4)) \
         ORDER BY u.id, CASE e.workflow_state WHEN 'active' THEN 1 WHEN 'inactive' THEN 2 ELSE 100 END",
    )
    .bind(course_id)
    .bind(vis.allow_student_view)
    .bind(vis.section_ids.as_deref())
    .bind(vis.restricted_user_ids.as_deref())
    .fetch_all(pool)
    .await?;

    let mut visible_students: std::collections::HashMap<i64, (i32, String)> =
        std::collections::HashMap::new();
    for (uid, sname, ws) in students {
        if let Some(allowed) = visible_assigned_ids {
            if !allowed.contains(&uid) {
                continue;
            }
        }
        let prio = match ws.as_str() {
            "active" => 1,
            "inactive" => 2,
            _ => 100,
        };
        visible_students.insert(uid, (prio, sname));
    }
    if visible_students.is_empty() {
        return Ok(vec![]);
    }

    // Active groups in `group_category_id` and their accepted members
    let memberships: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT g.id, gm.user_id \
         FROM groups g \
         JOIN group_memberships gm ON gm.group_id = g.id \
         WHERE g.group_category_id = $1 \
           AND g.workflow_state <> 'deleted' \
           AND gm.workflow_state = 'accepted'",
    )
    .bind(group_category_id)
    .fetch_all(pool)
    .await?;

    // Submissions for this assignment: (user_id, has_submission, excused)
    let sub_rows: Vec<(i64, bool, bool)> = sqlx::query_as(
        "SELECT user_id, submission_type IS NOT NULL, COALESCE(excused, false) \
         FROM submissions \
         WHERE assignment_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await?;
    let mut has_sub: std::collections::HashSet<i64> = std::collections::HashSet::new();
    let mut not_excused: std::collections::HashSet<i64> = std::collections::HashSet::new();
    for (uid, hs, exc) in sub_rows {
        if hs {
            has_sub.insert(uid);
        }
        if !exc {
            not_excused.insert(uid);
        }
    }

    let mut by_group: std::collections::HashMap<i64, Vec<i64>> = std::collections::HashMap::new();
    let mut in_any_group: std::collections::HashSet<i64> = std::collections::HashSet::new();
    for (gid, uid) in memberships {
        in_any_group.insert(uid);
        if visible_students.contains_key(&uid) {
            by_group.entry(gid).or_default().push(uid);
        }
    }

    let mut reps = Vec::new();
    for (_, mut members) in by_group {
        members.sort_unstable();
        members.dedup();
        let non_excused: Vec<i64> = members.iter().copied().filter(|u| not_excused.contains(u)).collect();
        let mut candidates = if non_excused.is_empty() { members } else { non_excused };
        candidates.sort_by(|a, b| {
            let (pa, sa) = &visible_students[a];
            let (pb, sb) = &visible_students[b];
            pa.cmp(pb).then_with(|| sa.cmp(sb)).then_with(|| a.cmp(b))
        });
        let rep = candidates
            .iter()
            .copied()
            .find(|u| has_sub.contains(u))
            .or_else(|| candidates.first().copied());
        if let Some(r) = rep {
            reps.push(r);
        }
    }
    // Ungrouped visible students are each their own representative
    for &uid in visible_students.keys() {
        if !in_any_group.contains(&uid) {
            reps.push(uid);
        }
    }
    Ok(reps)
}

#[derive(Debug, Clone, FromRow)]
pub struct GradingStandardEnvRow {
    pub data: Option<String>,
    pub version: Option<i32>,
    pub points_based: bool,
    pub scaling_factor: f64,
}

pub async fn grading_standard_env_by_id(
    pool: &PgPool,
    id: i64,
) -> Result<Option<GradingStandardEnvRow>, sqlx::Error> {
    if id <= 0 {
        return Ok(None);
    }
    sqlx::query_as(
        "SELECT data, version, COALESCE(points_based, false) AS points_based, \
                COALESCE(scaling_factor::float8, 1.0) AS scaling_factor \
         FROM grading_standards WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn observer_has_active_observation_link(
    pool: &PgPool,
    observer_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM user_observers \
         WHERE observer_id = $1 AND workflow_state <> 'deleted')",
    )
    .bind(observer_id)
    .fetch_one(pool)
    .await
}

pub async fn user_in_any_group(
    pool: &PgPool,
    group_ids: &[i64],
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    if group_ids.is_empty() {
        return Ok(false);
    }
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM group_memberships \
         WHERE group_id = ANY($1) AND user_id = $2 AND workflow_state = 'accepted')",
    )
    .bind(group_ids)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `update_due_date_smart_alerts` for any `context_type` (`Assignment`, `PeerReviewSubAssignment`, `SubAssignment`).
pub async fn sync_due_date_smart_alert_for_type(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    due_at: Option<impl Into<crate::civil_date::WideTime>>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, context_id).await?;
    match due_at.map(Into::into).filter(|d| *d >= now.into()) {
        None => {
            sqlx::query(
                "DELETE FROM scheduled_smart_alerts WHERE id = (SELECT id FROM scheduled_smart_alerts \
                 WHERE context_type = $1 AND context_id = $2 AND alert_type = 'due_date_reminder' ORDER BY id LIMIT 1)",
            )
            .bind(context_type)
            .bind(scope.stored(context_id)?)
            .execute(&mut *scope.tx)
            .await?;
        }
        Some(due) => {
            let updated = sqlx::query(
                "UPDATE scheduled_smart_alerts s SET due_at = $3, updated_at = CASE WHEN s.due_at = $3 THEN s.updated_at ELSE $4 END \
                 WHERE s.id = (SELECT x.id FROM scheduled_smart_alerts x \
                   WHERE x.context_type = $1 AND x.context_id = $2 AND x.alert_type = 'due_date_reminder' \
                     AND x.root_account_id = $5 ORDER BY x.id LIMIT 1)",
            )
            .bind(context_type)
            .bind(scope.stored(context_id)?)
            .bind(due)
            .bind(now)
            .bind(scope.stored(root_account_id)?)
            .execute(&mut *scope.tx)
            .await?
            .rows_affected();
            if updated == 0 {
                sqlx::query(
                    "INSERT INTO scheduled_smart_alerts (context_type, alert_type, context_id, due_at, root_account_id, created_at, updated_at) \
                     VALUES ($1, 'due_date_reminder', $2, $3, $4, $5, $5)",
                )
                .bind(context_type)
                .bind(scope.stored(context_id)?)
                .bind(due)
                .bind(scope.stored(root_account_id)?)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?;
            }
        }
    }
    scope.tx.commit().await?;
    Ok(())
}

// ============================================================================
// Wave 21 Unified DB Helpers (Batches 3, 4, 5, 6)
// ============================================================================

/// 1. Look up an active course section by SIS column (`sis_source_id` or `integration_id`).
pub async fn find_active_section_by_sis(
    pool: &PgPool,
    course_id: Option<i64>,
    root_account_id: i64,
    col: &str,
    val: &str,
) -> Result<Option<SectionLookup>, sqlx::Error> {
    let col_sql = match col {
        "sis_source_id" => "sis_source_id",
        "integration_id" => "integration_id",
        _ => return Ok(None),
    };
    if let Some(cid) = course_id {
        let q = format!(
            "SELECT id, course_id, name, nonxlist_course_id FROM course_sections \
             WHERE root_account_id = $1 AND course_id = $2 AND {col_sql} = $3 \
               AND workflow_state <> 'deleted' ORDER BY id LIMIT 1"
        );
        sqlx::query_as(&q)
            .bind(root_account_id)
            .bind(cid)
            .bind(val)
            .fetch_optional(pool)
            .await
    } else {
        let q = format!(
            "SELECT id, course_id, name, nonxlist_course_id FROM course_sections \
             WHERE root_account_id = $1 AND {col_sql} = $2 \
               AND workflow_state <> 'deleted' ORDER BY id LIMIT 1"
        );
        sqlx::query_as(&q)
            .bind(root_account_id)
            .bind(val)
            .fetch_optional(pool)
            .await
    }
}

/// 2. `GradingPeriod#assignments_for_student` + `course.user_is_student?(user, include_future: true, include_fake_student: true)`.
pub async fn user_is_course_student_incl_future(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM enrollments e \
         INNER JOIN enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 AND e.user_id = $2 \
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
           AND es.state IN ('active', 'invited', 'pending_invited', 'pending_active'))",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn grading_period_assignments_for_student(
    pool: &PgPool,
    course_id: i64,
    gp_id: i64,
    student_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT s.assignment_id \
         FROM submissions s \
         INNER JOIN assignments a ON a.id = s.assignment_id \
         INNER JOIN enrollments e ON e.user_id = s.user_id \
         WHERE s.workflow_state <> 'deleted' \
           AND s.grading_period_id = $2 \
           AND s.user_id = $3 \
           AND a.context_id = $1 AND a.context_type = 'Course' \
           AND a.workflow_state <> 'deleted' AND a.type = 'Assignment' \
           AND e.course_id = $1 \
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
           AND e.workflow_state NOT IN ('deleted', 'completed', 'inactive')",
    )
    .bind(course_id)
    .bind(gp_id)
    .bind(student_id)
    .fetch_all(pool)
    .await
}

/// 3. `Assignment.type_quiz_lti` in a course (`AssignmentsApiController#index` `new_quizzes`).
pub async fn course_new_quizzes_assignment_ids(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT a.id FROM assignments a \
         WHERE a.context_id = $1 AND a.context_type = 'Course' \
           AND a.workflow_state <> 'deleted' \
           AND EXISTS ( \
             SELECT 1 FROM content_tags ct \
             INNER JOIN context_external_tools cet ON cet.id = ct.content_id \
             WHERE ct.context_type = 'Assignment' AND ct.context_id = a.id \
               AND ct.content_type = 'ContextExternalTool' AND cet.tool_id = 'Quizzes 2' \
           )",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// 4. Submission rows for `SortsAssignments` bucket filtering.
#[derive(Debug, Clone, FromRow)]
pub struct BucketSubmissionRow {
    pub assignment_id: i64,
    pub parent_assignment_id: Option<i64>,
    pub user_id: i64,
    pub cached_due_date: Option<NaiveDateTime>,
    pub submission_types: Option<String>,
    pub submission_type: Option<String>,
    pub workflow_state: String,
    pub score: Option<f64>,
    pub excused: Option<bool>,
    pub grade_matches_current_submission: Option<bool>,
}

pub async fn bucket_student_submissions(
    pool: &PgPool,
    course_id: i64,
    asg_ids: &[i64],
    student_ids: &[i64],
    include_checkpoints: bool,
) -> Result<Vec<BucketSubmissionRow>, sqlx::Error> {
    if asg_ids.is_empty() || student_ids.is_empty() {
        return Ok(Vec::new());
    }
    if include_checkpoints {
        sqlx::query_as(
            "SELECT s.assignment_id, a.parent_assignment_id, s.user_id, s.cached_due_date, \
                    a.submission_types, s.submission_type, s.workflow_state, \
                    s.score::float8 AS score, s.excused, s.grade_matches_current_submission \
             FROM submissions s \
             INNER JOIN assignments a ON a.id = s.assignment_id \
             WHERE a.context_id = $1 AND a.context_type = 'Course' \
               AND a.workflow_state <> 'deleted' \
               AND (a.id = ANY($2) OR (a.type = 'SubAssignment' AND a.parent_assignment_id = ANY($2))) \
               AND s.user_id = ANY($3) \
               AND s.workflow_state <> 'deleted'",
        )
        .bind(course_id)
        .bind(asg_ids)
        .bind(student_ids)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as(
            "SELECT s.assignment_id, a.parent_assignment_id, s.user_id, s.cached_due_date, \
                    a.submission_types, s.submission_type, s.workflow_state, \
                    s.score::float8 AS score, s.excused, s.grade_matches_current_submission \
             FROM submissions s \
             INNER JOIN assignments a ON a.id = s.assignment_id \
             WHERE a.context_id = $1 AND a.context_type = 'Course' \
               AND a.workflow_state <> 'deleted' \
               AND a.id = ANY($2) \
               AND s.user_id = ANY($3) \
               AND s.workflow_state <> 'deleted'",
        )
        .bind(course_id)
        .bind(asg_ids)
        .bind(student_ids)
        .fetch_all(pool)
        .await
    }
}

/// 5. `AbstractAssignment#hide_submissions` + `Mutable#hide_stream_items` for `toggle_mute(true)`.
pub async fn hide_submissions_for_mute(
    pool: &PgPool,
    course_id: i64,
    asg_id: i64,
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    let subs: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT id, user_id FROM submissions \
         WHERE assignment_id = $1 AND workflow_state <> 'deleted' ORDER BY id",
    )
    .bind(asg_id)
    .fetch_all(pool)
    .await?;
    if subs.is_empty() {
        return Ok(Vec::new());
    }
    let sub_ids: Vec<i64> = subs.iter().map(|(id, _)| *id).collect();
    let mut user_ids: Vec<i64> = subs.iter().map(|(_, uid)| *uid).collect();
    user_ids.sort_unstable();
    user_ids.dedup();

    { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __r = sqlx::query(
        "UPDATE submissions SET posted_at = NULL, posted_comments_at = NULL, updated_at = $2 \
         WHERE assignment_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(scope.stored(asg_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };

    hide_submission_stream_items(pool, course_id, &sub_ids, &user_ids, now).await?;
    Ok(user_ids)
}

/// Mutable#hide_stream_items, also called when a quiz reverts to an unposted attempt.
pub(crate) async fn hide_submission_stream_items(
    pool: &PgPool, course_id: i64, sub_ids: &[i64], user_ids: &[i64], now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    sqlx::query(
        "UPDATE stream_item_instances sii SET hidden = TRUE \
         FROM stream_items si \
         WHERE sii.stream_item_id = si.id \
           AND si.asset_type = 'Submission' AND si.asset_id = ANY($1) \
           AND sii.user_id = ANY($2) AND sii.hidden IS NOT TRUE",
    )
    .bind(scope.stored_slice(sub_ids)?)
    .bind(scope.stored_slice(user_ids)?)
    .execute(&mut *scope.tx)
    .await?;

    let instructor_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments \
         WHERE course_id = $1 AND type IN ('TaEnrollment', 'TeacherEnrollment') \
           AND workflow_state <> 'deleted'",
    )
    .bind(scope.stored(course_id)?)
    .fetch_all(&mut *scope.tx)
    .await?;

    if !instructor_ids.is_empty() {
        let affected_subs: Vec<i64> = sqlx::query_scalar(
            "UPDATE submission_comments SET hidden = TRUE, updated_at = $3 \
             WHERE hidden = FALSE AND submission_id = ANY($1) AND author_id = ANY($2) \
             RETURNING submission_id",
        )
        .bind(scope.stored_slice(sub_ids)?)
        .bind(&instructor_ids)
        .bind(now)
        .fetch_all(&mut *scope.tx)
        .await?;
        let mut uniq_subs = affected_subs;
        uniq_subs.sort_unstable();
        uniq_subs.dedup();
        if !uniq_subs.is_empty() {
            sqlx::query(
                "UPDATE submissions s SET submission_comments_count = ( \
                   SELECT COUNT(*)::int FROM submission_comments sc \
                   WHERE sc.submission_id = s.id AND sc.hidden = FALSE \
                     AND sc.draft IS NOT TRUE AND sc.provisional_grade_id IS NULL \
                 ) WHERE s.id = ANY($1)",
            )
            .bind(&uniq_subs)
            .execute(&mut *scope.tx)
            .await?;
        }
    }
    scope.tx.commit().await?;
    Ok(())
}

/// 6. Active `assignment_override_students` on `override_id` NOT in `visible_user_ids`.
pub async fn invisible_adhoc_override_students(
    pool: &PgPool,
    override_id: i64,
    visible_user_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT user_id FROM assignment_override_students \
         WHERE assignment_override_id = $1 AND workflow_state = 'active' \
           AND NOT (user_id = ANY($2)) ORDER BY id",
    )
    .bind(override_id)
    .bind(visible_user_ids)
    .fetch_all(pool)
    .await
}

/// 7. Soft-delete active `rubric_associations` for an assignment.
pub async fn destroy_assignment_rubric_associations(
    pool: &PgPool,
    asg_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, asg_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE rubric_associations SET workflow_state = 'deleted', updated_at = $2 \
         WHERE association_type = 'Assignment' AND association_id = $1 \
           AND workflow_state <> 'deleted'",
    )
    .bind(scope.stored(asg_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// 8. Soft-delete `ConditionalRelease::{Rule,ScoringRange,AssignmentSet,AssignmentSetAssociation}` for an assignment.
pub async fn destroy_assignment_conditional_release(
    pool: &PgPool,
    asg_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, asg_id).await?;
    let __res = {
    let rule_ids: Vec<i64> = sqlx::query_scalar(
        "UPDATE conditional_release_rules SET deleted_at = $2, updated_at = $2 \
         WHERE trigger_assignment_id = $1 AND deleted_at IS NULL RETURNING id",
    )
    .bind(scope.stored(asg_id)?)
    .bind(now)
    .fetch_all(&mut *scope.tx)
    .await?;
    if !rule_ids.is_empty() {
        let range_ids: Vec<i64> = sqlx::query_scalar(
            "UPDATE conditional_release_scoring_ranges SET deleted_at = $2, updated_at = $2 \
             WHERE rule_id = ANY($1) AND deleted_at IS NULL RETURNING id",
        )
        .bind(&rule_ids)
        .bind(now)
        .fetch_all(&mut *scope.tx)
        .await?;
        if !range_ids.is_empty() {
            let set_ids: Vec<i64> = sqlx::query_scalar(
                "UPDATE conditional_release_assignment_sets SET deleted_at = $2, updated_at = $2 \
                 WHERE scoring_range_id = ANY($1) AND deleted_at IS NULL RETURNING id",
            )
            .bind(&range_ids)
            .bind(now)
            .fetch_all(&mut *scope.tx)
            .await?;
            if !set_ids.is_empty() {
                sqlx::query(
                    "UPDATE conditional_release_assignment_set_associations \
                     SET deleted_at = $2, updated_at = $2 \
                     WHERE assignment_set_id = ANY($1) AND deleted_at IS NULL",
                )
                .bind(&set_ids)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?;
            }
        }
    }
    sqlx::query(
        "UPDATE conditional_release_assignment_set_associations \
         SET deleted_at = $2, updated_at = $2 \
         WHERE assignment_id = $1 AND deleted_at IS NULL",
    )
    .bind(scope.stored(asg_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// 9. Extra destroy cascades (`lti_resource_links`, `lti_asset_processors`, `comment_bank_items`, `scheduled_posts`).
pub async fn destroy_assignment_extra_cascades(
    pool: &PgPool,
    asg_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, asg_id).await?;
    sqlx::query(
        "UPDATE lti_resource_links SET workflow_state = 'deleted', updated_at = $2 \
         WHERE context_type = 'Assignment' AND context_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(scope.stored(asg_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query(
        "UPDATE lti_asset_processors SET workflow_state = 'deleted', updated_at = $2 \
         WHERE assignment_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(scope.stored(asg_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query(
        "UPDATE comment_bank_items SET workflow_state = 'deleted', updated_at = $2 \
         WHERE assignment_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(scope.stored(asg_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query("DELETE FROM scheduled_posts WHERE assignment_id = $1")
        .bind(scope.stored(asg_id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    crate::assignments_submittable::delete_destroyed_assignment_alerts(pool, asg_id).await
}

/// 10. Set `ab_guid` array on an assignment.
pub async fn set_assignment_ab_guid(
    pool: &PgPool,
    asg_id: i64,
    guids: &[String],
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, asg_id).await?;
    let __res = {
    sqlx::query("UPDATE assignments SET ab_guid = $2 WHERE id = $1")
        .bind(scope.stored(asg_id)?)
        .bind(guids)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// 11. Set `integration_data` YAML text on an assignment.
pub async fn set_assignment_integration_data(
    pool: &PgPool,
    asg_id: i64,
    yaml: Option<&str>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, asg_id).await?;
    let __res = {
    sqlx::query("UPDATE assignments SET integration_data = $2 WHERE id = $1")
        .bind(scope.stored(asg_id)?)
        .bind(yaml)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// 12. `Assignment#has_student_submissions_for_sub_assignments?`
pub async fn assignment_subs_have_student_submissions(
    pool: &PgPool,
    parent_asg_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM submissions s \
           INNER JOIN assignments a ON a.id = s.assignment_id \
           WHERE a.parent_assignment_id = $1 AND a.workflow_state <> 'deleted' \
             AND s.workflow_state <> 'deleted' AND s.submission_type IS NOT NULL \
             AND s.user_id IS NOT NULL \
         )",
    )
    .bind(parent_asg_id)
    .fetch_one(pool)
    .await
}

/// 13. Update extra boolean flags on an assignment.
#[allow(clippy::too_many_arguments)]
pub async fn set_assignment_extra_flags(
    pool: &PgPool,
    asg_id: i64,
    anonymous_grading: Option<bool>,
    anonymous_instructor_annotations: Option<bool>,
    freeze_on_copy: Option<bool>,
    suppress_assignment: Option<bool>,
    rubric_self_assessment_enabled: Option<bool>,
    peer_review_submission_required: Option<bool>,
    peer_review_across_sections: Option<bool>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, asg_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE assignments SET \
           anonymous_grading = COALESCE($2, anonymous_grading), \
           anonymous_instructor_annotations = COALESCE($3, anonymous_instructor_annotations), \
           freeze_on_copy = COALESCE($4, freeze_on_copy), \
           suppress_assignment = COALESCE($5, suppress_assignment), \
           rubric_self_assessment_enabled = COALESCE($6, rubric_self_assessment_enabled), \
           peer_review_submission_required = COALESCE($7, peer_review_submission_required), \
           peer_review_across_sections = COALESCE($8, peer_review_across_sections) \
         WHERE id = $1",
    )
    .bind(scope.stored(asg_id)?)
    .bind(anonymous_grading)
    .bind(anonymous_instructor_annotations)
    .bind(freeze_on_copy)
    .bind(suppress_assignment)
    .bind(rubric_self_assessment_enabled)
    .bind(peer_review_submission_required)
    .bind(peer_review_across_sections)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// 14. Update `workflow_state` (e.g. `duplicated_successfully` / `migrated_successfully`).
pub async fn set_assignment_workflow_state_and_dup(
    pool: &PgPool,
    asg_id: i64,
    ws: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, asg_id).await?;
    let __res = {
    sqlx::query("UPDATE assignments SET workflow_state = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(asg_id)?)
        .bind(ws)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// 15. Replace active `assignment_override_students` on an override (for checkpoint adhoc updater).
pub async fn replace_override_students(
    pool: &PgPool,
    assignment_id: i64,
    override_id: i64,
    user_ids: &[i64],
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let existing: Vec<i64> = sqlx::query_scalar(
        "SELECT user_id FROM assignment_override_students \
         WHERE assignment_override_id = $1 AND workflow_state = 'active'",
    )
    .bind(scope.stored(override_id)?)
    .fetch_all(&mut *scope.tx)
    .await?;
    let to_remove: Vec<i64> = existing
        .iter()
        .copied()
        .filter(|uid| !user_ids.contains(uid))
        .collect();
    if !to_remove.is_empty() {
        sqlx::query(
            "UPDATE assignment_override_students \
             SET workflow_state = 'deleted', updated_at = $3 \
             WHERE assignment_override_id = $1 AND workflow_state = 'active' AND user_id = ANY($2)",
        )
        .bind(scope.stored(override_id)?)
        .bind(&to_remove)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    }
    for &uid in user_ids {
        if !existing.contains(&uid) {
            sqlx::query(
                "INSERT INTO assignment_override_students \
                   (assignment_id, assignment_override_id, user_id, workflow_state, root_account_id, created_at, updated_at) \
                 VALUES ($1, $2, $3, 'active', $4, $5, $5)",
            )
            .bind(scope.stored(assignment_id)?)
            .bind(scope.stored(override_id)?)
            .bind(uid)
            .bind(scope.stored(root_account_id)?)
            .bind(now)
            .execute(&mut *scope.tx)
            .await?;
        }
    }
    scope.tx.commit().await?;
    Ok(())
}

/// 16. Update `set_id` and `title` on an override (for checkpoint section/group updaters).
pub async fn update_override_set(
    pool: &PgPool,
    override_id: i64,
    set_id: i64,
    title: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, override_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE assignment_overrides SET set_id = $2, title = $3, updated_at = $4 WHERE id = $1",
    )
    .bind(scope.stored(override_id)?)
    .bind(scope.stored(set_id)?)
    .bind(title)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// 17. Attachment metadata for `differentiated_files` in `LearningObjectDatesController`.
#[derive(Debug, Clone, FromRow)]
pub struct AttachmentLodRow {
    pub id: i64,
    pub display_name: Option<String>,
    pub workflow_state: Option<String>,
    pub file_state: Option<String>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub only_visible_to_overrides: bool,
    pub root_account_id: Option<i64>,
}

pub async fn find_active_attachment_for_lod(
    pool: &PgPool,
    course_id: i64,
    att_id: i64,
) -> Result<Option<AttachmentLodRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, display_name, workflow_state, file_state, unlock_at, lock_at, \
                COALESCE(only_visible_to_overrides, false) AS only_visible_to_overrides, root_account_id \
         FROM attachments \
         WHERE id = $1 AND context_type = 'Course' AND context_id = $2 \
           AND file_state <> 'deleted' AND deleted_at IS NULL LIMIT 1",
    )
    .bind(att_id)
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

pub async fn update_attachment_lod_dates(
    pool: &PgPool,
    att_id: i64,
    unlock_at: Option<NaiveDateTime>,
    lock_at: Option<NaiveDateTime>,
    only_visible_to_overrides: bool,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, att_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE attachments \
         SET unlock_at = $2, lock_at = $3, only_visible_to_overrides = $4, updated_at = $5 \
         WHERE id = $1",
    )
    .bind(scope.stored(att_id)?)
    .bind(unlock_at)
    .bind(lock_at)
    .bind(only_visible_to_overrides)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// 18. Active `wiki_page` linked to an assignment (`(id, url, workflow_state)`).
pub async fn find_wiki_page_for_assignment(
    pool: &PgPool,
    asg_id: i64,
) -> Result<Option<(i64, String, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, COALESCE(url, ''), workflow_state FROM wiki_pages \
         WHERE assignment_id = $1 AND workflow_state <> 'deleted' ORDER BY id LIMIT 1",
    )
    .bind(asg_id)
    .fetch_optional(pool)
    .await
}

/// 19. Active assignment titles starting with `prefix` (properly LIKE-escaped).
pub async fn active_assignment_titles_starting_with_escaped(
    pool: &PgPool,
    course_id: i64,
    prefix: &str,
) -> Result<Vec<String>, sqlx::Error> {
    let mut pat = String::with_capacity(prefix.len() + 4);
    for ch in prefix.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            pat.push('\\');
        }
        pat.push(ch);
    }
    pat.push('%');
    sqlx::query_scalar(
        "SELECT title FROM assignments \
         WHERE context_id = $1 AND context_type = 'Course' \
           AND workflow_state <> 'deleted' AND title LIKE $2 ESCAPE '\\'",
    )
    .bind(course_id)
    .bind(&pat)
    .fetch_all(pool)
    .await
}

/// 20. Active `outcome_friendly_descriptions` for rubric criteria.
pub async fn rubric_outcome_friendly_descriptions(
    pool: &PgPool,
    outcome_ids: &[i64],
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    if outcome_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT learning_outcome_id, description FROM outcome_friendly_descriptions \
         WHERE learning_outcome_id = ANY($1) AND workflow_state <> 'deleted' ORDER BY id",
    )
    .bind(outcome_ids)
    .fetch_all(pool)
    .await
}

/// 22. Set `assignment_weighting_scheme` on an assignment group.
pub async fn set_assignment_group_weighting_scheme(
    pool: &PgPool,
    id: i64,
    scheme: Option<&str>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("UPDATE assignment_groups SET assignment_weighting_scheme = $2 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(scheme)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// 23. Update `resource_id` and `tag` on `lti_line_items`.
pub async fn update_line_item_meta(
    pool: &PgPool,
    line_item_id: i64,
    resource_id: Option<Option<&str>>,
    tag: Option<Option<&str>>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, line_item_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE lti_line_items SET \
           resource_id = CASE WHEN $2 THEN $3 ELSE resource_id END, \
           tag = CASE WHEN $4 THEN $5 ELSE tag END, \
           updated_at = $6 \
         WHERE id = $1",
    )
    .bind(scope.stored(line_item_id)?)
    .bind(resource_id.is_some())
    .bind(resource_id.flatten())
    .bind(tag.is_some())
    .bind(tag.flatten())
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// 24. `ContentTag.delete_for(assignment)`: soft-delete content tags referencing the assignment.
pub async fn destroy_assignment_content_tags(
    pool: &PgPool,
    asg_id: i64,
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, asg_id).await?;
    let __res = {
    sqlx::query_scalar(
        "UPDATE content_tags SET workflow_state = 'deleted', updated_at = $2 \
         WHERE workflow_state <> 'deleted' \
           AND ((content_type = 'Assignment' AND content_id = $1) \
             OR (context_type = 'Assignment' AND context_id = $1)) \
         RETURNING context_module_id",
    )
    .bind(scope.stored(asg_id)?)
    .bind(now)
    .fetch_all(&mut *scope.tx)
    .await
    .map(|rows: Vec<Option<i64>>| {
        let mut out: Vec<i64> = rows.into_iter().flatten().collect();
        out.sort_unstable();
        out.dedup();
        out
    })

    }?;
    let __res = scope.returned_slice(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// 25. Set `grader_section_id` on an assignment.
pub async fn set_assignment_grader_section_id(
    pool: &PgPool,
    asg_id: i64,
    grader_section_id: Option<i64>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, asg_id).await?;
    let __res = {
    sqlx::query("UPDATE assignments SET grader_section_id = $2 WHERE id = $1")
        .bind(scope.stored(asg_id)?)
        .bind(scope.stored_opt(grader_section_id)?)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// 26. `Submittable#restore_old_assignment` for a Mastery Paths wiki page.
pub async fn restore_wiki_page_old_assignment(
    pool: &PgPool,
    page_id: i64,
    old_asg_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, page_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE assignments SET workflow_state = 'published', updated_at = $2 \
         WHERE id = $1 AND workflow_state = 'deleted'",
    )
    .bind(scope.stored(old_asg_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query(
        "UPDATE wiki_pages SET assignment_id = $2, updated_at = $3 WHERE id = $1",
    )
    .bind(scope.stored(page_id)?)
    .bind(scope.stored(old_asg_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// 27. Upsert or delete `estimated_durations` for a horizon course assignment.
pub async fn upsert_estimated_duration(
    pool: &PgPool,
    asg_id: i64,
    duration_secs: Option<i64>,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let __res = {
    match duration_secs {
        None => {
            sqlx::query("DELETE FROM estimated_durations WHERE assignment_id = $1")
                .bind(scope.stored(asg_id)?)
                .execute(&mut *scope.tx)
                .await
                .map(drop)
        }
        Some(secs) => {
            let exists: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM estimated_durations WHERE assignment_id = $1 LIMIT 1",
            )
            .bind(scope.stored(asg_id)?)
            .fetch_optional(&mut *scope.tx)
            .await?;
            if let Some(id) = exists {
                sqlx::query(
                    "UPDATE estimated_durations \
                     SET duration = make_interval(secs => $2), updated_at = $3 WHERE id = $1",
                )
                .bind(id)
                .bind(secs as f64)
                .bind(now)
                .execute(&mut *scope.tx)
                .await
                .map(drop)
            } else {
                sqlx::query(
                    "INSERT INTO estimated_durations \
                       (assignment_id, duration, root_account_id, created_at, updated_at) \
                     VALUES ($1, make_interval(secs => $2), $3, $4, $4)",
                )
                .bind(scope.stored(asg_id)?)
                .bind(secs as f64)
                .bind(scope.stored(root_account_id)?)
                .bind(now)
                .execute(&mut *scope.tx)
                .await
                .map(drop)
            }
        }
    }

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// 28. Insert a primary `lti_resource_links` row for LTI 1.3 external tool assignment creation.
#[allow(clippy::too_many_arguments)]
pub async fn insert_lti_resource_link(
    pool: &PgPool,
    tool_id: i64,
    root_account_id: i64,
    asg_id: i64,
    lookup_uuid: &str,
    resource_link_uuid: &str,
    url: Option<&str>,
    title: Option<&str>,
    custom_json: Option<&str>,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, root_account_id).await?;
    let __res = {
    sqlx::query_scalar(
        "INSERT INTO lti_resource_links \
           (context_external_tool_id, workflow_state, root_account_id, context_id, context_type, \
            lookup_uuid, resource_link_uuid, url, title, custom, created_at, updated_at) \
         VALUES ($1, 'active', $2, $3, 'Assignment', $4::uuid, $5::uuid, $6, $7, $8::jsonb, $9, $9) \
         RETURNING id",
    )
    .bind(scope.stored(tool_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(scope.stored(asg_id)?)
    .bind(lookup_uuid)
    .bind(resource_link_uuid)
    .bind(url)
    .bind(title)
    .bind(custom_json)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    let __res = scope.returned(__res)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// 29a. Soft-delete child overrides (and their override students) for `parent_override_id`.
pub async fn destroy_child_overrides(
    pool: &PgPool,
    parent_override_id: i64,
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    let child_ids: Vec<i64> = { let mut scope = crate::shards::WriteScope::for_parent(pool, parent_override_id).await?; let __raw = sqlx::query_scalar(
        "UPDATE assignment_overrides \
         SET workflow_state = 'deleted', updated_at = $2 \
         WHERE parent_override_id = $1 AND workflow_state <> 'deleted' \
         RETURNING id",
    )
    .bind(scope.stored(parent_override_id)?)
    .bind(now)
    .fetch_all(&mut *scope.tx)
    .await?; let __r = scope.returned_slice(__raw)?; scope.tx.commit().await?; __r };
    if !child_ids.is_empty() {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, parent_override_id).await?; let __r = sqlx::query(
            "UPDATE assignment_override_students \
             SET workflow_state = 'deleted', updated_at = $2 \
             WHERE assignment_override_id = ANY($1) AND workflow_state <> 'deleted'",
        )
        .bind(&child_ids)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
        { let mut scope = crate::shards::WriteScope::for_parent(pool, parent_override_id).await?; let __r = sqlx::query(
            "DELETE FROM scheduled_smart_alerts \
             WHERE context_type = 'AssignmentOverride' AND context_id = ANY($1)",
        )
        .bind(&child_ids)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
    }
    Ok(child_ids)
}

/// 29b. Soft-delete child `SubAssignment` / `PeerReviewSubAssignment` rows and their overrides/alerts.
pub async fn destroy_assignment_sub_assignments(
    pool: &PgPool,
    parent_asg_id: i64,
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    let sub_ids: Vec<i64> = { let mut scope = crate::shards::WriteScope::for_parent(pool, parent_asg_id).await?; let __raw = sqlx::query_scalar(
        "UPDATE assignments SET workflow_state = 'deleted', updated_at = $2 \
         WHERE parent_assignment_id = $1 AND workflow_state <> 'deleted' RETURNING id",
    )
    .bind(scope.stored(parent_asg_id)?)
    .bind(now)
    .fetch_all(&mut *scope.tx)
    .await?; let __r = scope.returned_slice(__raw)?; scope.tx.commit().await?; __r };
    if !sub_ids.is_empty() {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, parent_asg_id).await?; let __r = sqlx::query(
            "UPDATE assignment_overrides SET workflow_state = 'deleted', updated_at = $2 \
             WHERE assignment_id = ANY($1) AND workflow_state <> 'deleted'",
        )
        .bind(&sub_ids)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
        { let mut scope = crate::shards::WriteScope::for_parent(pool, parent_asg_id).await?; let __r = sqlx::query(
            "UPDATE assignment_override_students SET workflow_state = 'deleted', updated_at = $2 \
             WHERE assignment_id = ANY($1) AND workflow_state <> 'deleted'",
        )
        .bind(&sub_ids)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
        { let mut scope = crate::shards::WriteScope::for_parent(pool, parent_asg_id).await?; let __r = sqlx::query(
            "DELETE FROM scheduled_smart_alerts \
             WHERE context_type IN ('Assignment', 'SubAssignment', 'PeerReviewSubAssignment') \
               AND context_id = ANY($1)",
        )
        .bind(&sub_ids)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
    }
    Ok(sub_ids)
}

/// 29c. Soft-delete linked submittables (`discussion_topics`, `quizzes`, `wiki_pages`) on assignment destroy.
pub async fn destroy_assignment_linked_submittables(
    pool: &PgPool,
    asg_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, asg_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE discussion_topics SET workflow_state = 'deleted', updated_at = $2 \
         WHERE assignment_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(scope.stored(asg_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query(
        "UPDATE quizzes SET workflow_state = 'deleted', updated_at = $2 \
         WHERE assignment_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(scope.stored(asg_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?;
    sqlx::query(
        "UPDATE wiki_pages SET workflow_state = 'deleted', updated_at = $2 \
         WHERE assignment_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(scope.stored(asg_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// 29d. Soft-delete `lti_line_items` on assignment destroy.
pub async fn soft_delete_assignment_line_items(
    pool: &PgPool,
    asg_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, asg_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE lti_line_items SET workflow_state = 'deleted', updated_at = $2 \
         WHERE assignment_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(scope.stored(asg_id)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// 30. Update `sis_source_id` / `integration_id` on an assignment.
pub async fn set_assignment_sis_source_and_integration(
    pool: &PgPool,
    asg_id: i64,
    sis_source_id: Option<Option<&str>>,
    integration_id: Option<Option<&str>>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, asg_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE assignments SET \
           sis_source_id = CASE WHEN $2 THEN $3 ELSE sis_source_id END, \
           integration_id = CASE WHEN $4 THEN $5 ELSE integration_id END \
         WHERE id = $1",
    )
    .bind(scope.stored(asg_id)?)
    .bind(sis_source_id.is_some())
    .bind(sis_source_id.flatten())
    .bind(integration_id.is_some())
    .bind(integration_id.flatten())
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// 31. `PeerReview::SubmissionUpdaterService#call` after deleting a completed `AssessmentRequest`.
pub async fn update_peer_review_submission_after_ar_destroy(
    pool: &PgPool,
    parent_asg_id: i64,
    sub_asg_id: i64,
    assessor_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let active_assessor: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM users WHERE id = $1 AND workflow_state <> 'deleted')",
    )
    .bind(assessor_id)
    .fetch_one(pool)
    .await?;
    if !active_assessor {
        return Ok(());
    }
    let sub_row: Option<(i64, String, Option<NaiveDateTime>)> = sqlx::query_as(
        "SELECT id, workflow_state, submitted_at FROM submissions \
         WHERE assignment_id = $1 AND user_id = $2 AND workflow_state <> 'deleted' LIMIT 1",
    )
    .bind(sub_asg_id)
    .bind(assessor_id)
    .fetch_optional(pool)
    .await?;
    let Some((sub_id, ws, cur_submitted_at)) = sub_row else {
        return Ok(());
    };
    if ws == "unsubmitted" {
        return Ok(());
    }
    let req_count: i64 = sqlx::query_scalar::<_, Option<i32>>(
        "SELECT peer_review_count FROM assignments WHERE id = $1",
    )
    .bind(sub_asg_id)
    .fetch_optional(pool)
    .await?
    .flatten()
    .unwrap_or(0) as i64;
    let completed_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM assessment_requests ar \
         INNER JOIN submissions s ON s.id = ar.asset_id AND ar.asset_type = 'Submission' \
         WHERE ar.workflow_state = 'completed' AND ar.assessor_id = $1 AND s.assignment_id = $2",
    )
    .bind(assessor_id)
    .bind(parent_asg_id)
    .fetch_one(pool)
    .await?;
    if completed_count < req_count {
        { let mut scope = crate::shards::WriteScope::for_parent(pool, parent_asg_id).await?; let __r = sqlx::query(
            "UPDATE submissions \
             SET workflow_state = 'unsubmitted', submitted_at = NULL, submission_type = NULL, updated_at = $2 \
             WHERE id = $1",
        )
        .bind(sub_id)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
        return Ok(());
    }
    let has_rubric: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM rubric_associations \
         WHERE association_type = 'Assignment' AND association_id = $1 AND workflow_state = 'active')",
    )
    .bind(parent_asg_id)
    .fetch_one(pool)
    .await?;
    let times: Vec<Option<NaiveDateTime>> = if has_rubric {
        sqlx::query_scalar(
            "SELECT ra.created_at FROM assessment_requests ar \
             INNER JOIN submissions s ON s.id = ar.asset_id AND ar.asset_type = 'Submission' \
             INNER JOIN rubric_assessments ra ON ra.id = ar.rubric_assessment_id \
             WHERE ar.workflow_state = 'completed' AND ar.assessor_id = $1 AND s.assignment_id = $2 \
             ORDER BY ra.created_at ASC LIMIT $3",
        )
        .bind(assessor_id)
        .bind(parent_asg_id)
        .bind(req_count.max(0))
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_scalar(
            "SELECT MIN(sc.created_at) FROM assessment_requests ar \
             INNER JOIN submissions s ON s.id = ar.asset_id AND ar.asset_type = 'Submission' \
             INNER JOIN submission_comments sc ON sc.assessment_request_id = ar.id AND sc.draft = FALSE \
             WHERE ar.workflow_state = 'completed' AND ar.assessor_id = $1 AND s.assignment_id = $2 \
             GROUP BY ar.id ORDER BY MIN(sc.created_at) ASC LIMIT $3",
        )
        .bind(assessor_id)
        .bind(parent_asg_id)
        .bind(req_count.max(0))
        .fetch_all(pool)
        .await?
    };
    if let Some(target_ts) = times.into_iter().flatten().max() {
        if cur_submitted_at != Some(target_ts) {
            { let mut scope = crate::shards::WriteScope::for_parent(pool, parent_asg_id).await?; let __r = sqlx::query("UPDATE submissions SET submitted_at = $2, updated_at = $3 WHERE id = $1")
                .bind(sub_id)
                .bind(target_ts)
                .bind(now)
                .execute(&mut *scope.tx)
                .await?; scope.tx.commit().await?; __r };
        }
    }
    Ok(())
}

/// 32. Classic student submission sidebar assigned peer reviews (`student_peer_review_link_for`).
#[derive(Debug, Clone, FromRow)]
pub struct SidebarPeerReviewRow {
    pub id: i64,
    pub workflow_state: String,
    pub asset_user_id: i64,
    pub asset_anonymous_id: Option<String>,
    pub asset_user_name: Option<String>,
    pub asset_user_pronouns: Option<String>,
}

pub async fn student_sidebar_peer_reviews(
    pool: &PgPool,
    course_id: i64,
    submission_id: i64,
) -> Result<Vec<SidebarPeerReviewRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ar.id, ar.workflow_state, s.user_id AS asset_user_id, \
                s.anonymous_id AS asset_anonymous_id, au.name AS asset_user_name, \
                au.pronouns AS asset_user_pronouns \
         FROM assessment_requests ar \
         INNER JOIN submissions s ON ar.asset_type = 'Submission' AND s.id = ar.asset_id \
         LEFT JOIN users au ON au.id = s.user_id \
         WHERE ar.assessor_asset_type = 'Submission' AND ar.assessor_asset_id = $2 \
           AND ar.user_id IN (SELECT e.user_id FROM enrollments e WHERE e.course_id = $1 \
                AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')) \
         ORDER BY ar.id",
    )
    .bind(course_id)
    .bind(submission_id)
    .fetch_all(pool)
    .await
}




/// 37. Resolve a student in `course.all_students` by SIS column (`sis_user_id`, `unique_id`, `integration_id`).
pub async fn find_course_student_by_sis(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    col: &str,
    val: &str,
) -> Result<Option<i64>, sqlx::Error> {
    let where_sql = match col {
        "sis_user_id" => "p.sis_user_id = $3",
        "unique_id" => "LOWER(p.unique_id) = LOWER($3)",
        "integration_id" => "p.integration_id = $3",
        _ => return Ok(None),
    };
    let q = format!(
        "SELECT e.user_id FROM enrollments e \
         JOIN pseudonyms p ON p.user_id = e.user_id \
           AND p.account_id = $2 \
           AND p.workflow_state <> 'deleted' \
         WHERE e.course_id = $1 \
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
           AND e.workflow_state NOT IN ('deleted', 'rejected') \
           AND {where_sql} \
         ORDER BY p.position, p.id LIMIT 1"
    );
    sqlx::query_scalar(&q)
        .bind(course_id)
        .bind(root_account_id)
        .bind(val)
        .fetch_optional(pool)
        .await
}

/// 46. Insert an `anonymous_or_moderation_events` row (`assignment_created`, `assignment_updated`, `grades_posted`).
pub async fn insert_assignment_audit_event(
    pool: &PgPool,
    assignment_id: i64,
    user_id: Option<i64>,
    event_type: &str,
    payload_json: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment_id).await?;
    let __res = {
    sqlx::query(
        "INSERT INTO anonymous_or_moderation_events \
           (assignment_id, user_id, event_type, payload, created_at, updated_at) \
         VALUES ($1, $2, $3, $4::jsonb, $5, $5)",
    )
    .bind(scope.stored(assignment_id)?)
    .bind(scope.stored_opt(user_id)?)
    .bind(event_type)
    .bind(payload_json)
    .bind(now)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// 43. Whether `target_user_id` shares an active course section with `viewer_id` in `course_id` (limited-section visibility).
pub async fn user_shares_active_section_with(
    pool: &PgPool,
    course_id: i64,
    viewer_id: i64,
    target_user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM enrollments ev \
           INNER JOIN enrollments et \
             ON et.course_id = ev.course_id AND et.course_section_id = ev.course_section_id \
           WHERE ev.course_id = $1 AND ev.user_id = $2 \
             AND ev.workflow_state NOT IN ('deleted', 'rejected', 'inactive', 'completed') \
             AND et.user_id = $3 \
             AND et.type IN ('StudentEnrollment', 'StudentViewEnrollment') \
             AND et.workflow_state NOT IN ('deleted', 'rejected', 'inactive', 'completed') \
         )",
    )
    .bind(course_id)
    .bind(viewer_id)
    .bind(target_user_id)
    .fetch_one(pool)
    .await
}

/// 42. Whether a user has an active instructor enrollment in a course section (`moderation` `grader_section_id`).
pub async fn user_enrolled_in_section(
    pool: &PgPool,
    course_id: i64,
    section_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM enrollments \
           WHERE course_id = $1 AND course_section_id = $2 AND user_id = $3 \
             AND type IN ('TeacherEnrollment', 'TaEnrollment') \
             AND workflow_state = 'active' \
         )",
    )
    .bind(course_id)
    .bind(section_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// 41. (Moved to Batch 2: `sync_due_date_smart_alert_for_type` already in `assignments_store.rs`.)


/// 42. `PluginSetting.settings_for_plugin(:assignment_freezer)` raw YAML settings (None if disabled or missing).
pub async fn assignment_freezer_settings(pool: &PgPool) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(Option<String>, Option<bool>)> = sqlx::query_as(
        "SELECT settings, disabled FROM plugin_settings WHERE name = 'assignment_freezer' LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    Ok(match row {
        Some((settings, disabled)) if disabled != Some(true) => Some(settings.unwrap_or_default()),
        _ => None,
    })
}

/// 43. True if any active assignment in `group_id` has `freeze_on_copy = true AND copied = true`.
pub async fn group_has_frozen_assignment(
    pool: &PgPool,
    course_id: i64,
    group_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM assignments \
           WHERE context_id = $1 AND context_type = 'Course' \
             AND assignment_group_id = $2 AND workflow_state <> 'deleted' \
             AND freeze_on_copy = TRUE AND copied = TRUE \
         )",
    )
    .bind(course_id)
    .bind(group_id)
    .fetch_one(pool)
    .await
}

/// 44. `assignment.freeze_on_copy && assignment.copied`.
pub async fn assignment_is_frozen_copy(
    pool: &PgPool,
    assignment_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COALESCE(freeze_on_copy, FALSE) AND COALESCE(copied, FALSE) \
         FROM assignments WHERE id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
    .map(|o| o.unwrap_or(false))
}

/// The `assignments` columns in table order: ActiveRecord's `changes.keys` order.
pub async fn assignment_column_order(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns \
         WHERE table_schema = current_schema() AND table_name = 'assignments' ORDER BY ordinal_position",
    )
    .fetch_all(pool)
    .await
}

/// Nearest non-empty Account pledge and comments, and the Course's own comments.
pub async fn similarity_text(
    pool: &PgPool,
    course_id: i64,
    nearest_first: &[i64],
) -> Result<(Option<String>, Option<String>, Option<String>), sqlx::Error> {
    sqlx::query_as(
        "WITH chain AS (
           SELECT turnitin_pledge, turnitin_comments, array_position($2::bigint[], id) AS rank
           FROM accounts WHERE id = ANY($2)
         )
         SELECT (SELECT turnitin_pledge FROM chain WHERE turnitin_pledge ~ '[^[:space:]]' ORDER BY rank LIMIT 1),
                (SELECT turnitin_comments FROM chain WHERE turnitin_comments ~ '[^[:space:]]' ORDER BY rank LIMIT 1),
                turnitin_comments FROM courses WHERE id = $1",
    )
    .bind(course_id)
    .bind(nearest_first)
    .fetch_one(pool)
    .await
}

pub async fn message_capabilities(
    pool: &PgPool,
    proxy_ids: &[i64],
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT capabilities FROM lti_message_handlers
         WHERE tool_proxy_id = ANY($1) AND capabilities IS NOT NULL",
    )
    .bind(proxy_ids)
    .fetch_all(pool)
    .await
}

/// AbstractAssignment#tool_settings_tools orders external tools before
/// message handlers. A dangling external tool association drops out of
/// the join, while an unresolved first message handler returns nil.
pub async fn similarity_tool(
    pool: &PgPool,
    assignment_id: i64,
    course_id: i64,
    nearest_first: &[i64],
) -> Result<Option<(i64, String, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "WITH lookup AS (
           SELECT l.* FROM assignment_configuration_tool_lookups l
           LEFT JOIN context_external_tools t ON t.id = l.tool_id
           WHERE l.assignment_id = $1 AND (l.tool_type = 'Lti::MessageHandler'
              OR (l.tool_type = 'ContextExternalTool' AND t.id IS NOT NULL))
           ORDER BY l.tool_type, l.id LIMIT 1
         ), bindings AS (
           SELECT DISTINCT ON (tool_proxy_id) tool_proxy_id, enabled,
              CASE WHEN context_type = 'Course' THEN 0 ELSE array_position($3::bigint[], context_id) END AS rank
           FROM lti_tool_proxy_bindings
           WHERE (context_type = 'Course' AND context_id = $2)
              OR (context_type = 'Account' AND context_id = ANY($3))
           ORDER BY tool_proxy_id, rank
         ), matches AS (
           SELECT p.*, r.id AS resource_id, b.rank, b.enabled
           FROM lookup l JOIN lti_product_families f
             ON f.product_code = l.tool_product_code AND f.vendor_code = l.tool_vendor_code
           JOIN lti_tool_proxies p ON p.product_family_id = f.id AND p.workflow_state = 'active'
           JOIN bindings b ON b.tool_proxy_id = p.id
           JOIN lti_resource_handlers r
             ON r.tool_proxy_id = p.id AND r.resource_type_code = l.tool_resource_type_code
         ), resource AS (
           SELECT resource_id FROM matches WHERE enabled
             AND ((context_type = 'Course' AND context_id = $2)
               OR (context_type = 'Account' AND context_id = ANY($3)))
           ORDER BY CASE WHEN context_type = 'Course' THEN 0 ELSE array_position($3, context_id) END, id LIMIT 1
         )
         SELECT tool_id, tool_type, NULL::text FROM lookup WHERE tool_type = 'ContextExternalTool'
         UNION ALL
         SELECT m.id, l.tool_type, p.raw_data FROM lookup l
         JOIN lti_message_handlers m ON m.id = COALESCE(l.tool_id, (
             SELECT id FROM lti_message_handlers WHERE resource_handler_id = (SELECT resource_id FROM resource)
             AND message_type = 'basic-lti-launch-request' ORDER BY id LIMIT 1))
         JOIN lti_tool_proxies p ON p.id = m.tool_proxy_id
         WHERE l.tool_type = 'Lti::MessageHandler' AND NOT COALESCE((
             SELECT enabled AND migrated_to_context_external_tool_id IS NOT NULL
             FROM matches ORDER BY rank, id DESC LIMIT 1), false)",
    )
    .bind(assignment_id)
    .bind(course_id)
    .bind(nearest_first)
    .fetch_optional(pool)
    .await
}

/// The attributes accepted by AbstractAssignment's nested tag writer.
/// A missing link_settings or external_data key preserves the stored value.
pub struct ExternalTag<'a> {
    pub content_type: &'a str,
    pub content_id: Option<i64>,
    pub title: &'a str,
    pub url: Option<&'a str>,
    pub new_tab: Option<bool>,
    pub settings: Option<&'a str>,
    pub data: Option<&'a str>,
}

pub async fn save_external_tag(
    pool: &PgPool, assignment_id: i64, root: i64, id: Option<i64>, tag: ExternalTag<'_>, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id.unwrap_or(assignment_id)).await?;
    if let Some(id) = id {
        sqlx::query(
            "UPDATE content_tags SET content_id = $2, content_type = $3, url = $4, new_tab = $5,
                link_settings = COALESCE($6::jsonb, link_settings),
                external_data = CASE WHEN $7::text IS NULL THEN external_data ELSE NULLIF($7::text, '')::jsonb END,
                updated_at = $8 WHERE id = $1",
        )
        .bind(scope.stored(id)?).bind(scope.stored_opt(tag.content_id)?).bind(tag.content_type).bind(tag.url).bind(tag.new_tab)
        .bind(tag.settings).bind(tag.data).bind(now).execute(&mut *scope.tx).await?;
    } else {
        sqlx::query(
            "INSERT INTO content_tags
              (content_id, content_type, context_id, context_type, title, url, new_tab, comments, tag_type,
               context_code, workflow_state, root_account_id, created_at, updated_at, link_settings, external_data)
             VALUES ($1, $2, $3, 'Assignment', $4, $5, $6, '', 'default',
                     'assignment_' || $3::text, 'active', $7, $8, $8, $9::jsonb, NULLIF($10::text, '')::jsonb)",
        )
        .bind(scope.stored_opt(tag.content_id)?).bind(tag.content_type).bind(scope.stored(assignment_id)?).bind(tag.title).bind(tag.url)
        .bind(tag.new_tab).bind(scope.stored(root)?).bind(now).bind(tag.settings).bind(tag.data).execute(&mut *scope.tx).await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

/// AbstractAssignment#update_line_items and #create_results_from_prior_grades.
/// Read the saved title, points and dates, including model defaults.
pub async fn create_coupled_line_item(
    pool: &PgPool, link_id: i64, resource: Option<&str>, tag: Option<&str>, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, link_id).await?;
    sqlx::query(
        "WITH li AS (
           INSERT INTO lti_line_items
             (score_maximum, label, resource_id, tag, lti_resource_link_id, assignment_id, created_at,
              updated_at, client_id, workflow_state, extensions, root_account_id, coupled, end_date_time, start_date_time)
           SELECT a.points_possible, a.title, $2, $3, rl.id, a.id, $4, $4, t.developer_key_id,
                  'active', '{}'::jsonb, a.root_account_id, true, a.due_at, a.unlock_at
             FROM lti_resource_links rl
             JOIN assignments a ON a.id = rl.context_id
             JOIN context_external_tools t ON t.id = rl.context_external_tool_id
            WHERE rl.id = $1 RETURNING id, assignment_id, root_account_id, score_maximum
         )
         INSERT INTO lti_results
           (lti_line_item_id, user_id, submission_id, root_account_id, extensions, result_score, result_maximum,
            created_at, updated_at, workflow_state)
         SELECT li.id, s.user_id, s.id, li.root_account_id,
                jsonb_build_object('https://canvas.instructure.com/lti/submission',
                  jsonb_build_object('submitted_at', to_char(CASE WHEN s.submission_type IS NOT NULL THEN COALESCE(s.submitted_at, s.updated_at) END, 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'))),
                s.score, COALESCE(li.score_maximum, 0), $4, COALESCE(s.graded_at, $4), 'active'
           FROM li JOIN submissions s ON s.assignment_id = li.assignment_id
          WHERE s.score IS NOT NULL ORDER BY s.id",
    )
    .bind(scope.stored(link_id)?).bind(resource).bind(tag).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(())
}

pub async fn quiz_posts_to_sis(pool: &PgPool, quiz: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM quizzes q JOIN assignments a ON a.id = q.assignment_id
                        WHERE q.id = $1 AND a.post_to_sis)",
    )
    .bind(quiz)
    .fetch_one(pool)
    .await
}

/// The second save of the exporter's new assignment, after quiz_lti!.
pub async fn bind_migrating_quiz(pool: &PgPool, assignment: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment).await?;
    let __res = {
    sqlx::query(
        "UPDATE assignments SET submission_types = 'external_tool',
          peer_review_submission_required = false, peer_review_across_sections = false WHERE id = $1",
    )
    .bind(scope.stored(assignment)?)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Apply one processor list atomically. Destroying a processor also soft
/// deletes its reports. The new items have already passed tool and schema checks.
pub async fn sync_assignment_processors(
    pool: &PgPool, assignment: i64, keep: &[i64], create: &str, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, assignment).await?;
    let __res = {
    sqlx::query(
        "WITH removed AS (
           UPDATE lti_asset_processors SET workflow_state = 'deleted', updated_at = $3
            WHERE assignment_id = $1 AND workflow_state <> 'deleted' AND NOT (id = ANY($2))
            RETURNING id
         ), reports AS (
           UPDATE lti_asset_reports SET workflow_state = 'deleted', updated_at = $3
            WHERE workflow_state <> 'deleted' AND lti_asset_processor_id IN (SELECT id FROM removed)
         )
         INSERT INTO lti_asset_processors
           (assignment_id, root_account_id, context_external_tool_id, url, title, text, custom, icon,
            \"window\", iframe, report, workflow_state, created_at, updated_at)
         SELECT a.id, a.root_account_id, (item->>'context_external_tool_id')::bigint, item->>'url',
                item->>'title', item->>'text', item->'custom', item->'icon', item->'window', item->'iframe',
                item->'report', 'active', $3, $3
           FROM assignments a CROSS JOIN jsonb_array_elements($4::jsonb) item WHERE a.id = $1",
    )
    .bind(scope.stored(assignment)?)
    .bind(scope.stored_slice(keep)?)
    .bind(now)
    .bind(create)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// AbstractAssignment#duplicate saves only the first plagiarism lookup.
/// Asset processors are linked by an import history, never by copied reports.
pub async fn copy_assignment_integrations(
    pool: &PgPool, src: i64, dst: i64, processors: bool, now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, src).await?;
    sqlx::query(
        "INSERT INTO assignment_configuration_tool_lookups
            (assignment_id, tool_id, tool_type, subscription_id, tool_product_code,
             tool_vendor_code, tool_resource_type_code, context_type)
         SELECT $2, tool_id, tool_type, subscription_id, tool_product_code,
                tool_vendor_code, tool_resource_type_code, context_type
         FROM assignment_configuration_tool_lookups WHERE assignment_id = $1 ORDER BY id LIMIT 1",
    ).bind(scope.stored(src)?).bind(scope.stored(dst)?).execute(&mut *scope.tx).await?;
    if processors {
        sqlx::query(
            "INSERT INTO lti_import_histories
                (source_lti_id, target_lti_id, root_account_id, created_at, updated_at)
             SELECT a.lti_context_id, b.lti_context_id, a.root_account_id, $3, $3
             FROM assignments a, assignments b WHERE a.id = $1 AND b.id = $2",
        ).bind(scope.stored(src)?).bind(scope.stored(dst)?).bind(now).execute(&mut *scope.tx).await?;
        sqlx::query(
            r#"INSERT INTO lti_asset_processors
                (assignment_id, url, title, text, custom, icon, "window", iframe, report,
                 context_external_tool_id, workflow_state, root_account_id, migration_id, created_at, updated_at)
               SELECT $2, url, title, text, custom, icon, "window", iframe, report,
                      context_external_tool_id, workflow_state, root_account_id, migration_id, $3, $3
               FROM lti_asset_processors WHERE assignment_id = $1 AND workflow_state = 'active' ORDER BY id"#,
        ).bind(scope.stored(src)?).bind(scope.stored(dst)?).bind(now).execute(&mut *scope.tx).await?;
    }
    scope.tx.commit().await
}

/// Attachment#infer_defaults on an annotation copy, including legacy rows
/// without a display name or a media id.
pub async fn set_annotation_copy_defaults(pool: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query(
        "UPDATE attachments SET display_name = COALESCE(NULLIF(display_name, ''), filename),
            media_entry_id = CASE WHEN content_type ~ '^(audio|video)' OR content_type='application/x-flash-video'
                THEN COALESCE(media_entry_id, 'maybe') ELSE media_entry_id END WHERE id = $1",
    ).bind(scope.stored(id)?).execute(&mut *scope.tx).await?;
    scope.tx.commit().await
}

/// ContentTag#content_type_class identifies New Quizzes as lti-quiz.
/// The single-item API rejects this class even though a whole module
/// can still copy the assignment through Assignment#duplicate.
pub async fn assignment_quiz_tool(pool: &PgPool, id: i64) -> Result<Option<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT tool.id, tool.lti_version
         FROM assignments a JOIN content_tags t
            ON t.context_type='Assignment' AND t.context_id=a.id AND t.content_type='ContextExternalTool'
         JOIN context_external_tools tool ON tool.id=t.content_id
         WHERE a.id=$1 AND a.submission_types='external_tool' AND tool.tool_id='Quizzes 2'
         ORDER BY t.id LIMIT 1",
    ).bind(id).fetch_optional(pool).await
}

/// Whole-module copies of New Quizzes wait for the provider's duplication
/// callback. The cloned tag belongs to the new context, including its code.
pub async fn duplicate_quiz_tag(pool: &PgPool, src: i64, dst: i64, now: NaiveDateTime) -> Result<String, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, src).await?;
    let context = sqlx::query_scalar(
        "UPDATE assignments SET workflow_state='duplicating', duplication_started_at=$2
         WHERE id=$1 RETURNING lti_context_id",
    ).bind(scope.stored(dst)?).bind(now).fetch_one(&mut *scope.tx).await?;
    sqlx::query(
        "INSERT INTO content_tags
            (content_id, content_type, context_id, context_type, title, tag, url, created_at, updated_at,
             comments, tag_type, position, indent, migration_id, context_code, workflow_state, new_tab,
             link_settings, root_account_id, external_data)
         SELECT content_id, content_type, $2, 'Assignment', title, tag, url, $3, $3, comments, tag_type,
                position, indent, migration_id, 'assignment_' || $2::bigint::text, workflow_state, new_tab,
                link_settings, root_account_id, external_data
         FROM content_tags WHERE context_type='Assignment' AND context_id=$1
            AND content_type='ContextExternalTool' ORDER BY id LIMIT 1",
    ).bind(scope.stored(src)?).bind(scope.stored(dst)?).bind(now).execute(&mut *scope.tx).await?;
    scope.tx.commit().await?;
    Ok(context)
}
