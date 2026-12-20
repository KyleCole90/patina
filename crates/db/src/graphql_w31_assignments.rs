//! Postgres queries for the wave 31 teacher assignment documents
//! (`web-graphql` `routes/graphql/ops_w31_assignments`).

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

/// The assignment columns the teacher page reads beyond `StudentAsgRow`.
#[derive(Clone, Debug, FromRow)]
pub struct TeacherAssignment {
    pub id: i64,
    pub suppress_assignment: bool,
    pub peer_reviews: bool,
    pub peer_review_count: Option<i32>,
    pub only_visible_to_overrides: bool,
    pub submissions_downloads: Option<i32>,
    pub anonymous_grading: bool,
    pub moderated_grading: bool,
    pub grades_published_at: Option<NaiveDateTime>,
    pub group_category_id: Option<i64>,
    pub settings: Option<String>,
    pub submission_types: Option<String>,
    pub quiz_id: Option<i64>,
    pub topic_id: Option<i64>,
}

pub async fn teacher_assignment(pool: &PgPool, id: i64) -> Result<Option<TeacherAssignment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, COALESCE(a.suppress_assignment, FALSE) AS suppress_assignment,
                COALESCE(a.peer_reviews, FALSE) AS peer_reviews, a.peer_review_count,
                COALESCE(a.only_visible_to_overrides, FALSE) AS only_visible_to_overrides,
                a.submissions_downloads, COALESCE(a.anonymous_grading, FALSE) AS anonymous_grading,
                COALESCE(a.moderated_grading, FALSE) AS moderated_grading, a.grades_published_at,
                a.group_category_id, a.settings::text AS settings, a.submission_types,
                (SELECT q.id FROM quizzes q WHERE q.assignment_id = a.id AND q.workflow_state <> 'deleted' LIMIT 1) AS quiz_id,
                (SELECT t.id FROM discussion_topics t WHERE t.assignment_id = a.id AND t.workflow_state <> 'deleted'
                   ORDER BY t.id LIMIT 1) AS topic_id
         FROM assignments a WHERE a.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `submissions.where.not(workflow_state: "unsubmitted").count` and
/// `submissions.graded.count` over the active submissions.
pub async fn submission_totals(pool: &PgPool, assignment_id: i64) -> Result<(i64, i64), sqlx::Error> {
    sqlx::query_as(
        "SELECT COUNT(*) FILTER (WHERE workflow_state <> 'unsubmitted'),
                COUNT(*) FILTER (WHERE (score IS NOT NULL AND workflow_state = 'graded') OR excused = TRUE)
         FROM submissions WHERE assignment_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

/// A content's `context_module_tags` (`tag_type = 'context_module'`, not
/// deleted) as `(tag id, title)`, in id order.
pub async fn module_item_tags(
    pool: &PgPool,
    content_type: &str,
    content_id: i64,
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, title FROM content_tags
         WHERE content_type = $1 AND content_id = $2
           AND tag_type = 'context_module' AND workflow_state <> 'deleted'
         ORDER BY id",
    )
    .bind(content_type)
    .bind(content_id)
    .fetch_all(pool)
    .await
}

/// `context_module_tag_ids` loaded with their modules, sorted by position
/// (`ModuleItemInterface#modules`): `(module id, name)`.
pub async fn assignment_modules(pool: &PgPool, assignment_id: i64) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT cm.id, cm.name FROM content_tags ct
         JOIN context_modules cm ON cm.id = ct.context_module_id
         WHERE ct.content_type = 'Assignment' AND ct.content_id = $1
           AND ct.tag_type = 'context_module' AND ct.workflow_state <> 'deleted'
         ORDER BY cm.position, ct.id",
    )
    .bind(assignment_id)
    .fetch_all(pool)
    .await
}

/// `load_association(:assignment_group)`: `(id, name)`.
pub async fn assignment_group(pool: &PgPool, assignment_id: i64) -> Result<Option<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT ag.id, ag.name FROM assignments a JOIN assignment_groups ag ON ag.id = a.assignment_group_id
         WHERE a.id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// `(user_has_been_admin?, user_has_no_enrollments?)` in a course.
pub async fn course_admin_history(pool: &PgPool, course_id: i64, user_id: i64) -> Result<(bool, bool), sqlx::Error> {
    sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM enrollments WHERE course_id = $1 AND user_id = $2
                          AND type IN ('TaEnrollment', 'TeacherEnrollment', 'DesignerEnrollment')
                          AND workflow_state <> 'deleted'),
                NOT EXISTS (SELECT 1 FROM enrollments WHERE course_id = $1 AND user_id = $2
                          AND workflow_state <> 'deleted')",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct OverrideRow {
    pub assignment_id: Option<i64>,
    pub context_module_id: Option<i64>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub all_day: Option<bool>,
    pub all_day_date: Option<NaiveDateTime>,
    pub unassign_item: Option<bool>,
    pub id: i64,
    pub set_type: Option<String>,
    pub set_id: Option<i64>,
    pub title: Option<String>,
    pub due_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
}

const OVERRIDE_COLS: &str = "o.id, o.set_type, o.set_id, o.title, o.due_at, o.lock_at, o.unlock_at,
    o.assignment_id, o.context_module_id, o.created_at, o.updated_at, o.all_day,
    o.all_day_date::timestamp AS all_day_date, o.unassign_item";

/// The admin branch of `AssignmentOverrideApplicator.overrides_for_assignment_and_user`:
/// `all_assignment_overrides` (the assignment's and its modules'), active,
/// non-ADHOC ones then ADHOC ones with a student in `visible_users`.
pub async fn admin_overrides(
    pool: &PgPool,
    assignment_id: i64,
    visible_users: &[i64],
) -> Result<Vec<OverrideRow>, sqlx::Error> {
    let all = "(o.assignment_id = $1 OR (o.workflow_state = 'active' AND o.context_module_id IN (
                 SELECT ct.context_module_id FROM content_tags ct
                 WHERE ct.content_type = 'Assignment' AND ct.content_id = $1
                   AND ct.tag_type = 'context_module' AND ct.workflow_state <> 'deleted')))
               AND o.workflow_state = 'active'";
    let mut rows: Vec<OverrideRow> = sqlx::query_as(&format!(
        "SELECT {OVERRIDE_COLS} FROM assignment_overrides o WHERE {all} AND o.set_type <> 'ADHOC' ORDER BY o.id"
    ))
    .bind(assignment_id)
    .fetch_all(pool)
    .await?;
    let adhoc: Vec<OverrideRow> = sqlx::query_as(&format!(
        "SELECT {OVERRIDE_COLS} FROM assignment_overrides o WHERE {all} AND o.set_type = 'ADHOC'
           AND EXISTS (SELECT 1 FROM assignment_override_students aos
                       WHERE aos.assignment_override_id = o.id AND aos.workflow_state <> 'deleted'
                         AND aos.user_id = ANY($2))
         ORDER BY o.id"
    ))
    .bind(assignment_id)
    .bind(visible_users)
    .fetch_all(pool)
    .await?;
    rows.extend(adhoc);
    Ok(rows)
}

/// Overrides by id, in the given order.
pub async fn overrides_in_order(pool: &PgPool, ids: &[i64]) -> Result<Vec<OverrideRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {OVERRIDE_COLS} FROM assignment_overrides o WHERE o.id = ANY($1)
         ORDER BY array_position($1::int8[], o.id)"
    ))
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `assignment_override_students` -> `user` for each override:
/// `(override id, user id, name)`, in id order.
pub async fn override_students(pool: &PgPool, ids: &[i64]) -> Result<Vec<(i64, i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT aos.assignment_override_id, u.id, u.name FROM assignment_override_students aos
         JOIN users u ON u.id = aos.user_id
         WHERE aos.assignment_override_id = ANY($1) AND aos.workflow_state <> 'deleted'
         ORDER BY aos.id",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// `(id, name)` of sections or groups.
pub async fn set_names(pool: &PgPool, table: SetTable, ids: &[i64]) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    let table = match table {
        SetTable::Sections => "course_sections",
        SetTable::Groups => "groups",
    };
    sqlx::query_as(&format!("SELECT id, name FROM {table} WHERE id = ANY($1)"))
        .bind(ids)
        .fetch_all(pool)
        .await
}

#[derive(Clone, Copy)]
pub enum SetTable {
    Sections,
    Groups,
}

/// One `SubmissionSearch` order: `(field, descending)`.
pub type Order<'a> = (&'a str, bool);

/// `SubmissionSearch#search`'s scope beyond the user set the caller
/// already narrowed: the states filter, then `add_order_bys`.
pub struct SearchQuery<'a> {
    pub assignment_id: i64,
    pub states: &'a [String],
    pub users: &'a [i64],
    pub orders: &'a [Order<'a>],
    /// `anonymize_students? || new_quizzes_anonymous_participants?`
    pub anonymous_names: bool,
    /// `anonymize_students?`, for the final order
    pub anonymize: bool,
    /// active group category for `group_name`
    pub group_category_id: Option<i64>,
    pub test_student: Option<i64>,
    pub viewer: i64,
    /// `best_unicode_collation_key`'s collation
    pub collation: &'static str,
}

/// `Submission.needs_grading_conditions`
const NEEDS_GRADING: &str = "s.submission_type IS NOT NULL
      AND (s.excused = false OR s.excused IS NULL)
      AND (s.workflow_state = 'pending_review'
        OR (s.workflow_state IN ('submitted', 'graded')
          AND (s.score IS NULL OR s.grade_matches_current_submission = 'f')))";

/// `ComputedSubmissionColumnBuilder.submission_status_conditions`
fn status_case(viewer: i64) -> String {
    format!(
        "CASE
        WHEN s.workflow_state = 'unsubmitted'
          OR (s.submitted_at IS NULL AND s.grade IS NULL AND s.excused IS NOT TRUE) THEN 'not_submitted'
        WHEN a.moderated_grading IS TRUE AND a.grades_published_at IS NULL AND a.grader_count IS NOT NULL
          AND a.final_grader_id IS DISTINCT FROM {viewer}
          AND (SELECT COUNT(*) FROM moderation_graders mg WHERE mg.assignment_id = s.assignment_id
                 AND (mg.user_id IS DISTINCT FROM a.final_grader_id) AND mg.slot_taken = TRUE) >= a.grader_count
          AND NOT EXISTS (SELECT 1 FROM moderation_graders mg WHERE mg.assignment_id = s.assignment_id
                 AND mg.user_id = {viewer} AND mg.slot_taken = TRUE)
          THEN 'not_gradeable'
        WHEN a.moderated_grading IS TRUE AND a.grades_published_at IS NULL AND a.final_grader_id IS DISTINCT FROM {viewer}
          AND EXISTS (SELECT 1 FROM moderated_grading_provisional_grades pg WHERE pg.submission_id = s.id
                 AND pg.scorer_id = {viewer} AND pg.score IS NOT NULL) THEN 'graded'
        WHEN a.moderated_grading IS TRUE AND a.grades_published_at IS NULL AND a.final_grader_id = {viewer}
          AND EXISTS (SELECT 1 FROM moderated_grading_selections sel WHERE sel.assignment_id = s.assignment_id
                 AND sel.student_id = s.user_id AND sel.selected_provisional_grade_id IS NOT NULL) THEN 'graded'
        WHEN s.excused IS NOT TRUE AND (s.grade IS NULL OR s.workflow_state = 'pending_review') THEN 'not_graded'
        WHEN s.grade_matches_current_submission IS FALSE THEN 'resubmitted'
        ELSE 'graded'
      END"
    )
}

/// The submission ids `SubmissionSearch#search` returns, in its order.
pub async fn search(pool: &PgPool, q: &SearchQuery<'_>) -> Result<Vec<i64>, sqlx::Error> {
    const ASC: &str = "ASC";
    const DESC: &str = "DESC NULLS LAST";
    let coll = q.collation;
    let mut joins: Vec<String> = Vec::new();
    let mut order: Vec<String> = Vec::new();
    let join = |j: String, joins: &mut Vec<String>| {
        if !joins.contains(&j) {
            joins.push(j);
        }
    };
    for (field, desc) in q.orders {
        let dir = if *desc { DESC } else { ASC };
        let rev = if *desc { ASC } else { DESC };
        match *field {
            "group_name" => {
                let Some(cat) = q.group_category_id else { continue };
                join(
                    format!(
                        "LEFT OUTER JOIN (SELECT gm.user_id, g.name FROM group_memberships gm
                           JOIN groups g ON g.id = gm.group_id
                           JOIN group_categories gc ON gc.id = g.group_category_id
                           WHERE gc.id = {cat} AND gc.deleted_at IS NULL AND g.workflow_state <> 'deleted'
                             AND gm.workflow_state <> 'deleted') AS memberships ON memberships.user_id = s.user_id"
                    ),
                    &mut joins,
                );
                order.push(format!("(memberships.name COLLATE public.\"{coll}\") {dir}"));
            }
            "random" => order.push("hashint8(s.id)".into()),
            "submission_status" => {
                join("JOIN assignments a ON a.id = s.assignment_id".into(), &mut joins);
                order.push(format!(
                    "CASE {} WHEN 'not_graded' THEN 1 WHEN 'resubmitted' THEN 2 WHEN 'not_submitted' THEN 3
                       WHEN 'graded' THEN 4 WHEN 'not_gradeable' THEN 5 ELSE 6 END {dir}",
                    status_case(q.viewer)
                ));
            }
            "needs_grading" => {
                join("JOIN assignments a ON a.id = s.assignment_id".into(), &mut joins);
                order.push(format!(
                    "(({NEEDS_GRADING}) AND (a.moderated_grading IS FALSE OR a.grades_published_at IS NOT NULL
                       OR NOT EXISTS (SELECT 1 FROM moderated_grading_provisional_grades pg
                         WHERE pg.submission_id = s.id AND pg.scorer_id = {} AND pg.score IS NOT NULL))) {rev}",
                    q.viewer
                ));
            }
            "username_first_last" | "username" if q.anonymous_names => {
                order.push(format!("s.anonymous_id COLLATE \"C\" {dir}"));
            }
            "username_first_last" | "username" => {
                join("JOIN users u ON u.id = s.user_id".into(), &mut joins);
                let col = if *field == "username" { "u.sortable_name" } else { "u.name" };
                order.push(format!("({col} COLLATE public.\"{coll}\") {dir}"));
            }
            "score" => order.push(format!("s.score {dir}")),
            "submitted_at" => order.push(format!("s.submitted_at {dir}")),
            "test_student" => {
                if let Some(t) = q.test_student {
                    order.push(format!("s.user_id = {t} {rev}"));
                }
            }
            _ => {}
        }
    }
    order.push(if q.anonymize { "s.anonymous_id COLLATE \"C\" ASC".into() } else { "s.user_id".into() });
    let sql = format!(
        "SELECT s.id FROM submissions s {}
         WHERE s.assignment_id = $1 AND s.workflow_state = ANY($2) AND s.user_id = ANY($3)
         ORDER BY {}",
        joins.join(" "),
        order.join(", ")
    );
    sqlx::query_scalar(&sql)
        .bind(q.assignment_id)
        .bind(q.states)
        .bind(q.users)
        .fetch_all(pool)
        .await
}

/// `course.enrollments.where(type: types)` user ids (not deleted).
pub async fn enrollment_type_users(pool: &PgPool, course_id: i64, types: &[String]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM enrollments
         WHERE course_id = $1 AND workflow_state <> 'deleted' AND type = ANY($2)",
    )
    .bind(course_id)
    .bind(types)
    .fetch_all(pool)
    .await
}

/// `course.student_view_students.active.first`
pub async fn test_student(pool: &PgPool, course_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT u.id FROM enrollments e JOIN users u ON u.id = e.user_id
         WHERE e.course_id = $1 AND e.type = 'StudentViewEnrollment' AND e.workflow_state <> 'deleted'
           AND u.workflow_state <> 'deleted'
         ORDER BY u.id LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// What `UserSearch.for_user_in_context` matches of `users`
/// (`complex_sql`: name, id, login, SIS and integration ids, email).
pub struct UserMatch<'a> {
    pub users: &'a [i64],
    pub pattern: &'a str,
    pub id: Option<i64>,
    pub login: bool,
    pub sis: bool,
    pub email: bool,
    pub root_account_id: i64,
}

pub async fn user_search(pool: &PgPool, m: &UserMatch<'_>) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT u.id FROM users u WHERE u.id = ANY($1) AND (
           (COALESCE(LOWER(u.name), '') || ' ' || COALESCE(LOWER(u.short_name), '')) LIKE $2
           OR ($3::int8 IS NOT NULL AND u.id = $3)
           OR ($4 AND EXISTS (SELECT 1 FROM pseudonyms p
               WHERE p.user_id = u.id AND p.account_id = $7 AND p.workflow_state = 'active'
                 AND LOWER(p.unique_id) LIKE $2))
           OR ($5 AND EXISTS (SELECT 1 FROM pseudonyms p
               WHERE p.user_id = u.id AND p.account_id = $7 AND p.workflow_state IN ('active', 'suspended')
                 AND (LOWER(p.sis_user_id) LIKE $2 OR LOWER(p.integration_id) LIKE $2)))
           OR ($6 AND EXISTS (SELECT 1 FROM communication_channels cc
               WHERE cc.user_id = u.id AND cc.workflow_state IN ('active', 'unconfirmed')
                 AND cc.path_type = 'email' AND LOWER(cc.path) LIKE $2)))",
    )
    .bind(m.users)
    .bind(m.pattern)
    .bind(m.id)
    .bind(m.login)
    .bind(m.sis)
    .bind(m.email)
    .bind(m.root_account_id)
    .fetch_all(pool)
    .await
}

/// The `User` fields the teacher page reads.
#[derive(Clone, Debug, FromRow)]
pub struct UserRow {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
    pub sortable_name: Option<String>,
    pub avatar_image_url: Option<String>,
    pub avatar_image_source: Option<String>,
    pub avatar_state: Option<String>,
}

pub async fn users(pool: &PgPool, ids: &[i64]) -> Result<Vec<UserRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, short_name, sortable_name, avatar_image_url, avatar_image_source, avatar_state
         FROM users WHERE id = ANY($1)",
    )
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// `Mutations::CreateSubmission`'s `online_upload` lookup, per file id:
/// `Attachment.active` in the owner's `User` context, else in a `Group`
/// the owner has an accepted membership in. Rows come back in `ids` order;
/// an id with no row is missing.
pub async fn owned_submission_files(
    pool: &PgPool,
    owner: Option<i64>,
    ids: &[i64],
) -> Result<Vec<(i64, Option<crate::submissions_grading::SubmitAttachmentRow>)>, sqlx::Error> {
    let rows: Vec<crate::submissions_grading::SubmitAttachmentRow> = match owner {
        None => Vec::new(),
        Some(owner) => {
            sqlx::query_as(
                "SELECT a.id, a.context_type, a.context_id, a.content_type, a.display_name,
                        a.filename, a.size, a.md5, a.namespace, a.encoding, a.media_entry_id,
                        a.root_account_id, a.user_id, a.folder_id, a.root_attachment_id,
                        f.submission_context_code AS folder_submission_context_code
                 FROM attachments a
                 LEFT JOIN folders f ON f.id = a.folder_id
                 WHERE a.id = ANY($1)
                   AND a.file_state = 'available'
                   AND ((a.context_type = 'User' AND a.context_id = $2)
                        OR (a.context_type = 'Group' AND a.context_id IN (
                              SELECT group_id FROM group_memberships
                              WHERE workflow_state = 'accepted' AND user_id = $2)))",
            )
            .bind(ids)
            .bind(owner)
            .fetch_all(pool)
            .await?
        }
    };
    Ok(ids.iter().map(|id| (*id, rows.iter().find(|r| r.id == *id).cloned())).collect())
}

/// `MediaObject.by_media_id(media_id).first&.media_type`; `None` when no
/// media object has the id.
pub async fn media_object_type(pool: &PgPool, media_id: &str) -> Result<Option<Option<String>>, sqlx::Error> {
    sqlx::query_scalar("SELECT media_type FROM media_objects WHERE media_id = $1 OR old_media_id = $1 ORDER BY id LIMIT 1")
        .bind(media_id)
        .fetch_optional(pool)
        .await
}

/// `assignment.submissions.find_by(user_id:)&.user`: the user id of the
/// assignment's submission for `user_id`, not deleted.
pub async fn submission_owner(pool: &PgPool, assignment_id: i64, user_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT user_id FROM submissions WHERE assignment_id = $1 AND user_id = $2 AND workflow_state <> 'deleted' LIMIT 1")
        .bind(assignment_id)
        .bind(user_id)
        .fetch_optional(pool)
        .await
}

/// The assignment's `root_account_id` (for its asset access row).
pub async fn assignment_root_account(pool: &PgPool, assignment_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT root_account_id FROM assignments WHERE id = $1")
        .bind(assignment_id)
        .fetch_optional(pool)
        .await
}

/// AbstractAssignment#anonymous_student_identities numbers in byte order.
pub async fn anonymous_students(pool: &PgPool, assignment: i64) -> Result<Vec<Option<String>>, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT anonymous_id FROM submissions
           WHERE assignment_id = $1 AND workflow_state <> 'deleted'
           ORDER BY anonymous_id COLLATE "C", md5(id::text)"#,
    )
    .bind(assignment)
    .fetch_all(pool)
    .await
}

pub async fn rubric_details(pool: &PgPool, association: i64) -> Result<(bool, Option<String>), sqlx::Error> {
    sqlx::query_as("SELECT COALESCE(hide_outcome_results, false), summary_data FROM rubric_associations WHERE id = $1")
        .bind(association)
        .fetch_one(pool)
        .await
}
