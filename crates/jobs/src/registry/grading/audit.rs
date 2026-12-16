//! Grade change jobs emitted when applying a missing policy.
use super::{Call, Env, JobError, R, numeric_id};
use canvas_db::submissions_grading as grades;

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let invalid = || JobError::new(format!("Invalid arguments for {}", call.tag));
    match (call.method.as_str(), call.args.as_slice()) {
        ("bulk_record_submission_events", [R::Array(values)]) => {
            let ids = values
                .iter()
                .map(|v| match v {
                    R::ActiveRecord { class, id } if class == "Submission" => Ok(*id),
                    _ => Err(invalid()),
                })
                .collect::<Result<Vec<_>, _>>()?;
            grades::record_bulk_grade_changes(env.pool, &ids, &call.job_id.to_string(), env.now())
                .await
                .map_err(|e| match e {
                    sqlx::Error::RowNotFound => JobError::not_found("Submission"),
                    _ => e.into(),
                })
        }
        (
            "create_content_participations",
            [
                R::Array(values),
                R::ActiveRecord { class, id },
                R::Array(users),
            ],
        ) if class == "Assignment" => {
            let assignment = grades::load_grading_assignment(env.pool, *id)
                .await?
                .ok_or_else(|| JobError::not_found("Assignment"))?;
            let users = users
                .iter()
                .map(numeric_id)
                .collect::<Result<Vec<_>, _>>()?;
            let mut students = Vec::new();
            let mut submissions = Vec::new();
            let mut courses = Vec::new();
            for value in values {
                let R::Array(entry) = value else {
                    return Err(invalid());
                };
                let [student, submission, course] = entry.as_slice() else {
                    return Err(invalid());
                };
                students.push(numeric_id(student)?);
                submissions.push(numeric_id(submission)?);
                courses.push(if course == &R::Nil {
                    assignment.context_id
                } else {
                    numeric_id(course)?
                });
            }
            // insert_all uses database time and ignores unique conflicts.
            for (students, submissions) in students.chunks(1000).zip(submissions.chunks(1000)) {
                sqlx::query("INSERT INTO public.content_participations
                    (content_type, user_id, content_id, workflow_state, content_item, root_account_id, created_at, updated_at)
                    SELECT 'Submission', student, submission, 'unread', 'grade', $3, now(), now()
                    FROM unnest($1::bigint[], $2::bigint[]) AS rows(student, submission) ON CONFLICT DO NOTHING")
                    .bind(students).bind(submissions).bind(assignment.root_account_id).execute(env.pool).await?;
            }
            for (students, courses) in students.chunks(1000).zip(courses.chunks(1000)) {
                sqlx::query("INSERT INTO public.content_participation_counts
                    (content_type, context_type, user_id, root_account_id, unread_count, context_id, created_at, updated_at)
                    SELECT 'Submission', 'Course', student, $3, 0, course, now(), now()
                    FROM unnest($1::bigint[], $2::bigint[]) AS rows(student, course) ON CONFLICT DO NOTHING")
                    .bind(students).bind(courses).bind(assignment.root_account_id).execute(env.pool).await?;
            }
            grades::refresh_submission_counts(env.pool, assignment.context_id, &users, env.now())
                .await?;
            Ok(())
        }
        _ => Err(invalid()),
    }
}
