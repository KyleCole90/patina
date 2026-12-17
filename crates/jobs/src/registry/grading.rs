//! Grading jobs dispatched from Rails PerformableMethod rows.
mod audit;
mod lifecycle;
mod originality;
mod outcome_fix;
pub(super) mod periods;
mod regrade;
mod submission;
use super::Call;
use crate::ruby::RubyValue as R;
use crate::worker::{Env, JobError};
use canvas_core::yaml::{self, Value};
use canvas_db::{PgPool, quizzes_store, score_statistics};

pub(super) const TAGS: &[&str] = &[
    "Accessibility::CourseScanService.scan",
    "Accessibility::CourseStatisticCalculatorService.perform_calculation",
    "Accessibility::ResourceScannerService#scan_resource",
    "Accessibility::UserCourseScanService.perform_scan",
    "DataFixup::FixDataInconsistencyInLearningOutcomes.update_learning_outcome",
    "Assignment#clear_tool_settings_tools",
    "Assignment#touch_assignment_and_submittable",
    "Assignment#update_student_submissions",
    "Assignment#update_submissions",
    "SubAssignment#update_submissions",
    "Auditors::GradeChange.bulk_record_submission_events",
    "Auditors::GradeChange.create_content_participations",
    "Course#refresh_content_participation_counts",
    "Course#resubmission_for",
    "Submission#update_body_word_count",
    "StudentEnrollment#restore_submissions_and_scores_now",
    "CustomGradebookColumnDatum.process_bulk_update_custom_columns",
    "Enrollment.recompute_final_score",
    "EnrollmentTerm#recompute_scores_for_batch",
    "GradingPeriodGroup#recompute_course_scores",
    "GradingPeriodGroup#cleanup_associations_and_recompute_scores",
    "GradingPeriod#disable_post_to_sis",
    "Quizzes::Quiz#set_unpublished_question_count",
    "Quizzes::Quiz#update_learning_outcome_results",
    "Quizzes::Quiz#update_quiz_submission_end_at_times",
    "LatePolicyApplicator#process",
    "OriginalityReport.copy_to_group_submissions!",
    "SubmissionLifecycleManager.recompute_users_for_course",
    "SubmissionLifecycleManager#recompute",
    "SubmissionLifecycleManager#recompute_for_sis_import",
    "ScoreStatisticsGenerator.update_score_statistics",
];

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    if call.tag.starts_with("Accessibility::") {
        return crate::kinds::accessibility_course_scan::perform_rails(env, call).await;
    }
    if call.method == "update_learning_outcome" {
        return outcome_fix::perform(env, call).await;
    }
    if call.tag == "Course#refresh_content_participation_counts" {
        let (R::ActiveRecord { id, .. }, [R::ActiveRecord { class, .. }]) =
            (&call.receiver, call.args.as_slice())
        else {
            return Err(JobError::new("Expected course and progress"));
        };
        if class != "Progress" {
            return Err(JobError::new("Expected progress"));
        }
        return submission::refresh_counts(env, *id).await;
    }
    if call.tag == "StudentEnrollment#restore_submissions_and_scores_now" {
        let R::ActiveRecord { class, id } = &call.receiver else {
            return Err(JobError::new("Expected student enrollment"));
        };
        let (course,user):(i64,i64) = sqlx::query_as("SELECT course_id,user_id FROM public.enrollments WHERE id=$1 AND type='StudentEnrollment'")
            .bind(id).fetch_optional(env.pool).await?.ok_or_else(||JobError::not_found(class))?;
        let mut conn = env.pool.acquire().await?;
        canvas_db::enrollments_store::restore_submissions_and_scores(&mut conn, course, user, *id)
            .await?;
        return Ok(());
    }
    if matches!(
        call.method.as_str(),
        "update_student_submissions" | "update_submissions"
    ) {
        return regrade::perform(env, call).await;
    }
    if matches!(&call.receiver, R::Class(class) if class == "Auditors::GradeChange") {
        return audit::perform(env, call).await;
    }
    if matches!(
        call.tag.as_str(),
        "Submission#update_body_word_count" | "Course#resubmission_for"
    ) {
        return submission::perform(env, call).await;
    }
    if call.tag == "OriginalityReport.copy_to_group_submissions!" {
        return originality::copy(env, call).await;
    }
    if call.tag == "SubmissionLifecycleManager.recompute_users_for_course" {
        return lifecycle::resume(env, call).await;
    }
    if matches!(&call.receiver, R::Object { class, .. } if matches!(class.as_str(), "SubmissionLifecycleManager" | "LatePolicyApplicator"))
    {
        return lifecycle::perform(env, call).await;
    }
    if matches!(
        call.method.as_str(),
        "recompute_final_score"
            | "recompute_scores_for_batch"
            | "recompute_course_scores"
            | "cleanup_associations_and_recompute_scores"
    ) {
        return periods::perform(env, call).await;
    }
    let pool = env.pool;
    let invalid = || JobError::new(format!("Invalid receiver or arguments for {}", call.tag));
    match (&call.receiver, call.method.as_str(), call.args.as_slice()) {
        (
            R::Class(class),
            "process_bulk_update_custom_columns",
            [
                R::ActiveRecord {
                    class: progress, ..
                },
                R::ActiveRecord { class: course, id },
                R::Array(data),
            ],
        ) if class == "CustomGradebookColumnDatum"
            && progress == "Progress"
            && course == "Course" =>
        {
            update_columns(env, *id, data).await?;
        }
        (R::Class(class), "update_score_statistics", [R::Int(course)])
            if class == "ScoreStatisticsGenerator" =>
        {
            score_statistics::update(pool, *course, env.now()).await?;
        }
        (R::ActiveRecord { class, id }, "touch_assignment_and_submittable", [])
            if class == "Assignment" =>
        {
            touch_assignment(env, *id).await?;
        }
        (R::ActiveRecord { class, id }, "clear_tool_settings_tools", [])
            if class == "Assignment" =>
        {
            if !sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT FROM public.assignments WHERE id = $1)",
            )
            .bind(id)
            .fetch_one(pool)
            .await?
            {
                return Err(JobError::not_found(class));
            }
            sqlx::query(
                "DELETE FROM public.assignment_configuration_tool_lookups WHERE assignment_id = $1",
            )
            .bind(id)
            .execute(pool)
            .await?;
        }
        (R::ActiveRecord { class, id }, "disable_post_to_sis", []) if class == "GradingPeriod" => {
            let now = env.now();
            let closed = sqlx::query_scalar::<_, bool>(
                "SELECT close_date <= $2 FROM grading_periods WHERE id = $1",
            )
            .bind(id)
            .bind(now)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| JobError::not_found(class))?;
            if !closed {
                return Err(JobError::new("The grading period is not yet closed."));
            }
            sqlx::query(
                "UPDATE assignments SET post_to_sis = FALSE, updated_at = $2
                        WHERE post_to_sis AND workflow_state <> 'deleted' AND id IN (
                            SELECT assignment_id FROM submissions
                            WHERE grading_period_id = $1 AND workflow_state <> 'deleted'
                        )",
            )
            .bind(id)
            .bind(now)
            .execute(pool)
            .await?;
        }
        (R::ActiveRecord { class, id }, method, args) if class == "Quizzes::Quiz" => {
            let minutes = sqlx::query_scalar::<_, Option<i32>>(
                "SELECT time_limit FROM public.quizzes WHERE id = $1",
            )
            .bind(id)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| JobError::not_found(class))?;
            match (method, args) {
                ("update_quiz_submission_end_at_times", []) => {
                    let limit =
                        minutes.ok_or_else(|| JobError::new("undefined method '*' for nil"))?;
                    quizzes_store::extend_quiz_attempts(pool, *id, limit).await?;
                }
                ("update_learning_outcome_results", [R::Str(state)]) => {
                    sqlx::query(
                        "UPDATE public.learning_outcome_results SET workflow_state = $2, updated_at = $3
                                WHERE associated_asset_type = 'Quizzes::Quiz' AND associated_asset_id = $1",
                    )
                    .bind(id)
                    .bind(state)
                    .bind(env.now())
                    .execute(pool)
                    .await?;
                }
                ("set_unpublished_question_count", []) => {
                    // Quiz#set_unpublished_question_count rescues failures after loading the quiz.
                    if let Err(error) = refresh_question_count(pool, *id).await {
                        tracing::warn!(quiz_id = id, error = %error.message, "Could not refresh quiz question count");
                    }
                }
                _ => return Err(invalid()),
            }
        }
        _ => return Err(invalid()),
    }
    Ok(())
}

fn field<'a>(row: &'a R, key: &str) -> Result<&'a R, JobError> {
    if let R::Hash(entries)
    | R::HashWithIndifferentAccess(entries)
    | R::Object { ivars: entries, .. } = row
    {
        for (name, value) in entries {
            if matches!(name, R::Str(s) | R::Symbol(s) if s == key) {
                return Ok(value);
            }
        }
    }
    Err(JobError::new(format!("key not found: :{key}")))
}

fn numeric_id(value: &R) -> Result<i64, JobError> {
    match value {
        R::Int(id) => Ok(*id),
        R::Str(s) => s
            .trim()
            .parse()
            .map_err(|_| JobError::new("Invalid record ID")),
        _ => Err(JobError::new("Invalid record ID")),
    }
}

// CustomGradebookColumnDatum.process_bulk_update_custom_columns loads the
// course's columns once. A blank cell deletes the row, including whitespace.
async fn update_columns(env: &Env<'_>, course: i64, data: &[R]) -> Result<(), JobError> {
    let pool = env.pool;
    let root: i64 = sqlx::query_scalar("SELECT root_account_id FROM public.courses WHERE id = $1")
        .bind(course)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| JobError::not_found("Course"))?;
    let columns: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM public.custom_gradebook_columns WHERE course_id = $1")
            .bind(course)
            .fetch_all(pool)
            .await?;
    for row in data {
        let column = numeric_id(field(row, "column_id")?)?;
        if !columns.contains(&column) {
            continue;
        }
        let user = numeric_id(field(row, "user_id")?)?;
        let content = match field(row, "content")? {
            R::Str(text) => text.as_str(),
            R::Nil => "",
            _ => return Err(JobError::new("Invalid custom column content")),
        };
        if content.trim().is_empty() {
            canvas_db::gradebook_rows::delete_custom_column_datum(pool, column, user).await?;
            continue;
        }
        if content.chars().count() > 255 {
            return Err(JobError::new(
                "Validation failed: Content is too long (maximum is 255 characters)",
            ));
        }
        // ActiveRecord leaves updated_at alone on an unchanged datum and
        // only allocates a sequence number for a new cell.
        let existing = sqlx::query_scalar::<_, i64>(
            "SELECT id FROM public.custom_gradebook_column_data WHERE custom_gradebook_column_id = $1 AND user_id = $2",
        )
        .bind(column)
        .bind(user)
        .fetch_optional(pool)
        .await?;
        if let Some(id) = existing {
            sqlx::query(
                "UPDATE public.custom_gradebook_column_data
                        SET content = $2, root_account_id = COALESCE(root_account_id, $3), updated_at = $4
                        WHERE id = $1 AND (content IS DISTINCT FROM $2 OR root_account_id IS NULL)",
            )
            .bind(id)
            .bind(content)
            .bind(root)
            .bind(env.now())
            .execute(pool)
            .await?;
        } else {
            canvas_db::gradebook_rows::upsert_custom_column_datum(
                pool,
                column,
                user,
                content,
                root,
                env.now(),
            )
            .await?;
        }
    }
    Ok(())
}

async fn touch_assignment(env: &Env<'_>, id: i64) -> Result<(), JobError> {
    let pool = env.pool;
    let now = env.now();
    let kind = sqlx::query_scalar::<_, Option<String>>(
        "UPDATE public.assignments SET updated_at = $2 WHERE id = $1 RETURNING submission_types",
    )
    .bind(id)
    .bind(now)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| JobError::not_found("Assignment"))?;
    let sql = match kind.as_deref() {
        Some("online_quiz") => {
            "UPDATE public.quizzes SET updated_at = $2
            WHERE id = (SELECT id FROM public.quizzes WHERE assignment_id = $1 LIMIT 1)"
        }
        Some("discussion_topic") => {
            "WITH root AS (
                SELECT id, group_category_id FROM public.discussion_topics
                WHERE assignment_id = $1 AND root_topic_id IS NULL ORDER BY created_at LIMIT 1
            ) UPDATE public.discussion_topics t SET updated_at = $2 FROM root
              WHERE t.id = root.id OR (root.group_category_id IS NOT NULL AND t.root_topic_id = root.id)"
        }
        // WikiPage belongs_to :wiki, touch: true.
        Some("wiki_page") => {
            "WITH page AS (
                UPDATE public.wiki_pages SET updated_at = $2
                WHERE id = (SELECT id FROM public.wiki_pages WHERE assignment_id = $1 LIMIT 1)
                RETURNING wiki_id
            ) UPDATE public.wikis SET updated_at = $2 WHERE id IN (SELECT wiki_id FROM page)"
        }
        _ => return Ok(()),
    };
    sqlx::query(sql).bind(id).bind(now).execute(pool).await?;
    Ok(())
}

async fn refresh_question_count(pool: &PgPool, quiz_id: i64) -> Result<(), JobError> {
    let mut count = 0;
    for question in quizzes_store::list_active_quiz_questions(pool, quiz_id).await? {
        if question.quiz_group_id.is_some() {
            continue;
        }
        let data = question
            .question_data
            .as_deref()
            .map(yaml::decode)
            .transpose()
            .map_err(|e| JobError::new(e.to_string()))?;
        count += question_weight(data.as_ref())?;
    }
    for group in quizzes_store::list_quiz_groups(pool, quiz_id).await? {
        count += if group.question_points.is_some() {
            group
                .pick_count
                .ok_or_else(|| JobError::new("Missing pick_count"))?
        } else {
            1
        };
    }
    quizzes_store::set_unpublished_question_count(pool, quiz_id, count).await?;
    Ok(())
}

fn question_weight(data: Option<&Value>) -> Result<i32, JobError> {
    let get = |key| data.and_then(|d| d.get(key));
    let truthy = |key| !matches!(get(key), None | Some(Value::Nil | Value::Bool(false)));
    if truthy("question_points") {
        return get("pick_count")
            .and_then(Value::as_i64)
            .and_then(|v| v.try_into().ok())
            .ok_or_else(|| JobError::new("Invalid pick_count"));
    }
    Ok(i32::from(
        !truthy("unsupported")
            && get("question_type").and_then(Value::as_str) != Some("text_only_question"),
    ))
}

pub(super) async fn on_permanent_failure(
    env: &Env<'_>,
    call: &Call,
    _: &JobError,
) -> Result<(), sqlx::Error> {
    if call.tag == "Submission#update_body_word_count"
        && matches!(call.field("permanent_fail_cb"), Some(R::Symbol(name)) if name == "set_body_word_count_to_zero")
        && let R::ActiveRecord { id, .. } = &call.receiver
    {
        submission::save_count(env, *id, true).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_counts_exclude_text_and_unsupported_questions() {
        for (data, expected) in [
            ("--- {}\n", 1),
            ("---\n:question_type: text_only_question\n", 0),
            ("---\nunsupported: false\n", 1),
            ("---\n:unsupported: true\n", 0),
            ("---\n:question_points: 0\n:pick_count: 3\n", 3),
        ] {
            let value = yaml::decode(data).unwrap();
            assert_eq!(question_weight(Some(&value)).unwrap(), expected, "{data}");
        }
        let invalid = yaml::decode("---\nquestion_points: 1\n").unwrap();
        assert!(question_weight(Some(&invalid)).is_err());
    }

    #[tokio::test]
    async fn close_only_affects_assignments_with_a_live_submission_in_the_period() {
        let url = std::env::var("CANVAS_RUST_TEST_DATABASE_URL").unwrap();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect(&url)
            .await
            .unwrap();
        sqlx::raw_sql(
            "CREATE TEMP TABLE grading_periods (id bigint, close_date timestamp);
             CREATE TEMP TABLE assignments (id bigint, workflow_state text, post_to_sis bool, updated_at timestamp);
             CREATE TEMP TABLE submissions (assignment_id bigint, grading_period_id bigint, workflow_state text);
             INSERT INTO grading_periods VALUES (1, '2026-01-01'), (2, '2027-01-01');
             INSERT INTO assignments VALUES (1,'published',true,NULL), (2,'published',true,NULL),
               (3,'deleted',true,NULL), (4,'published',true,NULL), (5,'published',false,NULL);
             INSERT INTO submissions VALUES (1,1,'graded'), (1,1,'submitted'), (2,1,'deleted'),
               (3,1,'graded'), (4,2,'graded'), (5,1,'graded');",
        ).execute(&pool).await.unwrap();
        let flags = canvas_flags::Registry::load(&[], canvas_flags::Environment::Ci).unwrap();
        let clock = || "2026-01-01T00:00:00".parse().unwrap();
        let env = Env {
            pool: &pool,
            flags: &flags,
            local: true,
            now: &clock,
        };
        let job = |id| {
            Call::parse(1,None,"GradingPeriod#disable_post_to_sis",
            &format!("--- !ruby/struct:Delayed::PerformableMethod\nobject: !ruby/ActiveRecord:GradingPeriod {id}\nmethod: :disable_post_to_sis\nargs: []\nkwargs: {{}}\n")).unwrap()
        };
        assert!(job(9).perform(&env).await.unwrap_err().record_not_found);
        assert_eq!(
            job(2).perform(&env).await.unwrap_err().message,
            "The grading period is not yet closed."
        );
        job(1).perform(&env).await.unwrap();
        let changed: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM assignments WHERE NOT post_to_sis AND updated_at=$1",
        )
        .bind(clock())
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(changed, [1]);
    }
}

impl Env<'_> {
    /// Course#recompute_student_scores at the end of a bulk grade operation.
    pub async fn recompute_student_scores(
        &self,
        course: i64,
        users: &[i64],
    ) -> Result<(), JobError> {
        periods::recompute(self, course, users, None, true).await
    }
}
