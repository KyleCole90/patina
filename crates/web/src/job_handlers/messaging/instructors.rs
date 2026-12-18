use super::{
    Call, Env, JobError, PerformableMethod, R, RubyJob, RubyOptions, job_error, record, ruby,
    service_call, streams,
};
use canvas_db::{serializer_rows, submission_callbacks, submissions_grading};
use canvas_policy::{
    PermContext,
    coursework_facts::CourseworkScope,
    files_facts::FilesScope,
    ids::{CourseId, RoleId, UserId},
};
use canvas_web_core::routes::{
    auth::otp_mail,
    discussions::{self, DiscPerm, ResolvedContext},
};

// Course#instructors_in_charge_of considers prior sections only if the
// student has no current sections. Permissions apply to each teaching role.
async fn instructors(
    env: &Env<'_>,
    course: i64,
    student: Option<i64>,
    root: i64,
) -> Result<Vec<i64>, JobError> {
    let candidates: Vec<(i64, i64)> = sqlx::query_as(
        "WITH current_sections AS (
            SELECT course_section_id FROM enrollments WHERE course_id=$1 AND user_id=$2
             AND workflow_state NOT IN ('rejected','completed','deleted','inactive')
        ), sections AS (
            SELECT * FROM current_sections UNION ALL
            SELECT course_section_id FROM enrollments WHERE course_id=$1 AND user_id=$2
              AND workflow_state='completed' AND NOT EXISTS(SELECT FROM current_sections)
        )
        SELECT e.user_id,e.role_id FROM enrollments e
        JOIN enrollment_states es ON e.id=es.enrollment_id AND es.state='active'
        JOIN roles r ON e.role_id=r.id
        WHERE e.course_id=$1 AND e.type IN ('TeacherEnrollment','TaEnrollment')
          AND (e.limit_privileges_to_course_section IS NOT TRUE OR NOT EXISTS(SELECT FROM sections)
               OR e.course_section_id IN (SELECT * FROM sections)) ORDER BY e.user_id",
    )
    .bind(course)
    .bind(student)
    .fetch_all(env.pool)
    .await?;
    if candidates.is_empty() {
        return Ok(vec![]);
    }
    let service = service_call(env, root).await?;
    let context = ResolvedContext::Course(
        serializer_rows::courses(env.pool, &[course])
            .await?
            .pop()
            .ok_or_else(|| JobError::not_found("Course"))?,
    );
    let mut scope = discussions::context_base_scope(&context, None);
    scope
        .users
        .extend(candidates.iter().map(|(id, _)| UserId(*id)));
    let mut policy = DiscPerm::load(
        &service,
        &scope,
        &CourseworkScope::default(),
        &FilesScope::default(),
    )
    .await
    .map_err(job_error)?;
    let mut ids = policy
        .ask(|p| {
            candidates
                .iter()
                .filter_map(|(id, role)| {
                    ["view_all_grades", "manage_grades"]
                        .into_iter()
                        .filter_map(canvas_policy::registry::get)
                        .any(|perm| {
                            p.role_allows(
                                PermContext::Course(CourseId(course)),
                                perm,
                                RoleId(*role),
                                None,
                            )
                        })
                        .then_some(*id)
                })
                .collect::<Vec<_>>()
        })
        .await
        .map_err(job_error)?;
    ids.dedup();
    Ok(ids)
}

pub(super) async fn report(env: &Env<'_>, call: &Call, reason: &R) -> Result<(), JobError> {
    let entry = record(&call.receiver, "DiscussionEntry")?;
    let (root, author, course): (i64, Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT e.root_account_id,e.user_id,CASE WHEN t.context_type='Course' THEN t.context_id
         WHEN g.context_type='Course' THEN g.context_id END FROM discussion_entries e
         JOIN discussion_topics t ON e.discussion_topic_id=t.id
         LEFT JOIN groups g ON t.context_type='Group' AND t.context_id=g.id WHERE e.id=$1",
    )
    .bind(entry)
    .fetch_optional(env.pool)
    .await?
    .ok_or_else(|| JobError::not_found("DiscussionEntry"))?;
    let service = service_call(env, root).await?;
    if !otp_mail::feature_enabled(&service.ctx, Some(root), "discussions_reporting")
        .await
        .map_err(job_error)?
    {
        return Ok(());
    }
    let course = course.ok_or_else(|| JobError::not_found("Course"))?;
    let users = instructors(env, course, author, root).await?;
    let keys = users
        .into_iter()
        .map(|u| R::Str(format!("user_{u}")))
        .collect();
    let notification = canvas_db::notify_store::notification_by_name(env.pool, "Reported Reply")
        .await?
        .map_or(R::Nil, |n| R::ActiveRecord {
            class: "Notification".into(),
            id: n.id,
        });
    let data = R::Hash(vec![
        (R::Symbol("course_id".into()), R::Int(course)),
        (R::Symbol("root_account_id".into()), R::Int(root)),
        (R::Symbol("report_type".into()), reason.clone()),
    ]);
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_class("DelayedNotification", "process")
            .args(vec![
                call.receiver.clone(),
                notification,
                R::Array(keys),
                data,
            ])
            .sender(if env.local {
                ruby::Sender::SelfObject
            } else {
                ruby::Sender::Bypass
            }),
    );
    let opts = RubyOptions {
        priority: 30,
        shard_id: call.shard_id,
        ..Default::default()
    };
    let mut conn = env.pool.acquire().await?;
    ruby::enqueue(&mut conn, &job, &opts, env.now())
        .await
        .map_err(|e| JobError::new(format!("queue report: {e:?}")))?;
    Ok(())
}

pub(super) async fn comment(env: &Env<'_>, id: i64) -> Result<(), JobError> {
    let row:Option<(i64,Option<i64>,i64)>=sqlx::query_as(
        "SELECT c.submission_id,c.author_id,a.root_account_id FROM submission_comments c
         JOIN submissions s ON s.id=c.submission_id JOIN assignments a ON a.id=s.assignment_id
         WHERE c.id=$1 AND c.workflow_state IS DISTINCT FROM 'deleted' AND c.provisional_grade_id IS NULL")
        .bind(id).fetch_optional(env.pool).await?;
    let Some((submission, author, root)) = row else {
        return Ok(());
    };
    let Some(sub) = submissions_grading::load_submission_by_id(env.pool, submission).await? else {
        return Ok(());
    };
    let users = if author == Some(sub.user_id) {
        instructors(env, sub.course_id, author, root).await?
    } else {
        vec![sub.user_id]
    };
    if users.is_empty() {
        return Ok(());
    }
    submission_callbacks::generate_for_recipients(env.pool, &sub, &[], &users, Some("unread"), env.now())
        .await?;
    streams::invalidate(env.local, users, Some("Course".into()), Some(sub.course_id)).await
}
