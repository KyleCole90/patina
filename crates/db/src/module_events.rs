//! The module actions a submission write owes, collected for the web layer.
//!
//! Outside production Rails runs `assignment.delay_if_production.multiple_module_actions`
//! (`Submission#update_final_score`) and `submit_homework`'s `context_module_action`
//! inline, inside the request. Progression evaluation needs the web layer's
//! permission facts, so the grading writes push what Rails would run here and the
//! caller runs it right after the write (`routes::modules::module_action`).
//!
//! A write with no collector installed can't run them, so its guard still falls back.

use std::sync::{Arc, Mutex};

/// Which `Submission` grade notification `grade_student` planned to dispatch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradeNotificationKind {
    Graded,
    GradeChanged,
    Posted,
}

/// Pre-planned `Submission Graded` / `Submission Grade Changed` notification
/// for one student's submission, ready to render and write in the web layer.
#[derive(Clone, Debug)]
pub struct GradeNotificationEvent {
    pub kind: GradeNotificationKind,
    pub notification: crate::notify_store::Notification,
    pub plan: crate::notify_store::Plan,
    pub submission_id: i64,
    pub assignment_id: i64,
    pub assignment_title: String,
    pub course_id: i64,
    pub course_account_id: i64,
    pub course_name: String,
    pub course_code: String,
    pub root_account_id: i64,
    pub student_id: i64,
    pub student_name: String,
    pub score: Option<f64>,
    pub letter_grade: Option<String>,
    pub points_possible: Option<f64>,
    pub excused: bool,
    pub pending_review: bool,
    pub graded_at: Option<crate::civil_date::WideTime>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstructorNotice {
    Submitted,
    Resubmitted,
    Late,
    GroupLate(i64),
}

impl InstructorNotice {
    pub fn name(self) -> &'static str {
        match self {
            Self::Submitted => "Assignment Submitted",
            Self::Resubmitted => "Assignment Resubmitted",
            Self::Late => "Assignment Submitted Late",
            Self::GroupLate(_) => "Group Assignment Submitted Late",
        }
    }
}

/// What a submission write owes the student's module progressions or notifications.
#[derive(Clone, Debug)]
pub enum ModuleEvent {
    Plagiarism {
        submission_id: i64,
        service: crate::turnitin_rows::Service,
    },
    /// `assignment.context_module_action(user, action, points)` for one student.
    Action {
        assignment_id: i64,
        user_id: i64,
        /// `:scored`, `:submitted`, or another workflow state (which meets no requirement)
        action: String,
        points: Option<f64>,
        /// `multiple_module_actions` only acts for the course's current students
        students_only: bool,
    },
    /// `assignment.recalculate_module_progressions(submission_ids)` after posting.
    Recalculate { assignment_id: i64, submission_ids: Vec<i64> },
    /// `maybe_queue_conditional_release_grade_change_handler` for a graded, posted
    /// submission of a trigger assignment (the caller checks `course.conditional_release?`).
    ConditionalRelease { assignment_id: i64, submission_id: i64, user_id: i64, score: Option<f64> },
    /// Pre-planned `Submission Graded` or `Submission Grade Changed` notification.
    GradeNotification(Box<GradeNotificationEvent>),
    QuizScore {
        qsid: i64,
        submission_id: i64,
        assignment_id: i64,
        score: Option<f64>,
        entered_score: Option<f64>,
        graded: bool,
    },
    InstructorNotice {
        kind: InstructorNotice,
        course_id: i64,
        submission_id: i64,
        student_id: i64,
    },
    /// `Submission#create_alert` or `#create_alert_on_post`: observer grade alerts.
    GradeAlert(Box<crate::observer_grade_alerts::GradeAlert>),
}

tokio::task_local! {
    static EVENTS: Arc<Mutex<Vec<ModuleEvent>>>;
}

/// Runs `f` with a collector; returns its output and the events pushed inside it.
pub async fn collect<F: std::future::Future>(f: F) -> (F::Output, Vec<ModuleEvent>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let out = EVENTS.scope(events.clone(), f).await;
    let taken = std::mem::take(&mut *events.lock().unwrap_or_else(|e| e.into_inner()));
    (out, taken)
}

/// Whether a caller will run the module actions a write pushes.
pub fn active() -> bool {
    EVENTS.try_with(|_| ()).is_ok()
}

pub(crate) fn push(event: ModuleEvent) {
    let _ = EVENTS.try_with(|e| e.lock().unwrap_or_else(|p| p.into_inner()).push(event));
}

/// The assignment fields `context_module_action` reads.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct ActionAssignment {
    pub id: i64,
    pub context_id: i64,
    pub submission_types: Option<String>,
    pub muted: Option<bool>,
    pub points_possible: Option<f64>,
}

pub async fn action_assignment(pool: &sqlx::PgPool, id: i64) -> Result<Option<ActionAssignment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, submission_types, muted, points_possible::float8 AS points_possible
         FROM public.assignments WHERE id = $1 AND context_type = 'Course'",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `AbstractAssignment#all_context_module_tags` as `(tag id, module id)`: the
/// assignment's `context_module_tags`, then its submittable's. Same SQL as Rails,
/// with no ORDER BY, so both servers walk the tags in the heap's order.
pub async fn all_context_module_tags(
    pool: &sqlx::PgPool,
    asg: &ActionAssignment,
    wiki_pages_count: bool,
) -> Result<Vec<(i64, Option<i64>)>, sqlx::Error> {
    let mut tags = context_module_tags(pool, "Assignment", asg.id).await?;
    // `each_submission_type`: discussion_topic, quiz, and wiki_page under conditional release
    let submittable: Option<(&str, &str)> = match asg.submission_types.as_deref() {
        Some("discussion_topic") => Some((
            "DiscussionTopic",
            "SELECT id FROM public.discussion_topics WHERE assignment_id = $1 AND root_topic_id IS NULL ORDER BY created_at ASC LIMIT 1",
        )),
        Some("online_quiz") => Some(("Quizzes::Quiz", "SELECT id FROM public.quizzes WHERE assignment_id = $1 LIMIT 1")),
        Some("wiki_page") if wiki_pages_count => {
            Some(("WikiPage", "SELECT id FROM public.wiki_pages WHERE assignment_id = $1 LIMIT 1"))
        }
        _ => None,
    };
    if let Some((kind, sql)) = submittable {
        let id: Option<i64> = sqlx::query_scalar(sql).bind(asg.id).fetch_optional(pool).await?;
        if let Some(id) = id {
            tags.extend(context_module_tags(pool, kind, id).await?);
        }
    }
    Ok(tags)
}

/// `has_many :context_module_tags` (`ContextModuleItem`), unordered as Rails loads it.
async fn context_module_tags(
    pool: &sqlx::PgPool,
    content_type: &str,
    content_id: i64,
) -> Result<Vec<(i64, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT content_tags.id, content_tags.context_module_id FROM public.content_tags
         WHERE content_tags.content_id = $1 AND content_tags.content_type = $2
           AND (content_tags.tag_type='context_module' AND content_tags.workflow_state<>'deleted')",
    )
    .bind(content_id)
    .bind(content_type)
    .fetch_all(pool)
    .await
}

/// `context.students.where(id: user_id).exists?`: an active student enrollment.
pub async fn is_current_student(pool: &sqlx::PgPool, course_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.enrollments
         WHERE course_id = $1 AND user_id = $2
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment'))",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `submissions.merge(having_submission.or(graded)).where(id:).pluck(:user_id)`.
pub async fn submitted_or_graded_user_ids(
    pool: &sqlx::PgPool,
    assignment_id: i64,
    submission_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT user_id FROM public.submissions
         WHERE assignment_id = $1 AND workflow_state <> 'deleted' AND id = ANY($2)
           AND (submission_type IS NOT NULL
                OR ((score IS NOT NULL AND workflow_state = 'graded') OR excused = true))",
    )
    .bind(assignment_id)
    .bind(submission_ids)
    .fetch_all(pool)
    .await
}

/// `context_module_progressions.where(current: true, user_id:).update_all(current: false)`
/// (optimistic locking bumps `lock_version`); the number of rows it changed.
pub async fn outdate_current_progressions(
    pool: &sqlx::PgPool,
    module_id: i64,
    user_ids: &[i64],
) -> Result<u64, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, module_id).await?;
    let __res: u64 = sqlx::query(
        "UPDATE context_module_progressions
         SET current = FALSE, lock_version = COALESCE(lock_version, 0) + 1
         WHERE context_module_id = $1 AND current = TRUE AND user_id = ANY($2)",
    )
    .bind(scope.stored(module_id)?)
    .bind(scope.stored_slice(user_ids)?)
    .execute(&mut *scope.tx)
    .await?
    .rows_affected();
    scope.tx.commit().await?;
    Ok(__res)
}

/// `(id, user_id)` of the module's progressions with `current` NULL or false, by id
/// (`find_in_batches`).
pub async fn outdated_progression_ids(pool: &sqlx::PgPool, module_id: i64) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id FROM public.context_module_progressions
         WHERE context_module_id = $1
           AND (context_module_progressions.current IS NULL OR context_module_progressions.current = FALSE)
         ORDER BY id",
    )
    .bind(module_id)
    .fetch_all(pool)
    .await
}

/// `ContextModule#concluded_enrollment_user_ids`: users whose every enrollment in the
/// course has a completed enrollment state.
pub async fn concluded_user_ids(pool: &sqlx::PgPool, course_id: i64, user_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT e.user_id FROM public.enrollments e
         INNER JOIN public.enrollment_states es ON es.enrollment_id = e.id
         WHERE e.course_id = $1 AND e.workflow_state <> 'deleted' AND e.user_id = ANY($2)
         GROUP BY e.user_id
         HAVING COUNT(CASE WHEN es.state != 'completed' THEN 1 END) = 0",
    )
    .bind(course_id)
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

/// `progression.update_column(:current, true)`.
// write-safety: Rails' rerun finds the progression current
pub async fn mark_progression_current(pool: &sqlx::PgPool, id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    sqlx::query("UPDATE context_module_progressions SET current = TRUE WHERE id = $1 AND current IS NOT TRUE")
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `ConditionalRelease::Rule.is_trigger_assignment?(assignment)`.
pub async fn is_trigger_assignment(pool: &sqlx::PgPool, assignment_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.conditional_release_rules
         WHERE trigger_assignment_id = $1 AND deleted_at IS NULL)",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await
}

pub async fn course_settings_yaml(pool: &sqlx::PgPool, course_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<String>>("SELECT settings FROM public.courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

pub async fn user_preferences_yaml(pool: &sqlx::PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<String>>("SELECT preferences FROM public.users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

pub async fn user_pref_value_yaml(
    pool: &sqlx::PgPool,
    user_id: i64,
    key: &str,
    sub_key: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<String>>(
        "SELECT value FROM public.user_preference_values
         WHERE user_id = $1 AND key = $2 AND sub_key = $3
         LIMIT 1",
    )
    .bind(user_id)
    .bind(key)
    .bind(sub_key)
    .fetch_optional(pool)
    .await
    .map(Option::flatten)
}
