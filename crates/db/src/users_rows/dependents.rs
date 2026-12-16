//! Ownership changes that need an undo record or a uniqueness-preserving swap.
use canvas_core::yaml::{self, Value};
use chrono::NaiveDateTime;
use sqlx::{Error, PgConnection};

async fn versions(conn: &mut PgConnection, model: &str, ids: &[i64], from: i64, target: i64) -> Result<(), Error> {
    if ids.is_empty() {
        return Ok(());
    }
    let mut types = vec![model];
    if model == "Quizzes::QuizSubmission" {
        types.push("QuizSubmission");
    }
    let rows: Vec<(i64, String)> =
        sqlx::query_as("SELECT id, yaml FROM public.versions WHERE versionable_type = ANY($1) AND versionable_id = ANY($2)")
            .bind(types)
            .bind(ids)
            .fetch_all(&mut *conn)
            .await?;
    for (id, raw) in rows {
        let mut attrs = yaml::decode(&raw).map_err(|e| Error::Protocol(format!("version {id}: {e:?}")))?;
        if let Value::Hash(h) | Value::HashWithIndifferentAccess(h) = &mut attrs {
            for (k, v) in h {
                if matches!(k, Value::Str(s) | Value::Symbol(s) if s == "user_id") && v.as_i64() == Some(from) {
                    *v = Value::Int(target);
                }
            }
        }
        sqlx::query("UPDATE public.versions SET yaml = $2 WHERE id = $1")
            .bind(id)
            .bind(yaml::encode(&attrs))
            .execute(&mut *conn)
            .await?;
        if model == "Submission" {
            sqlx::query("UPDATE public.submission_versions SET user_id = $3 WHERE version_id = $1 AND user_id = $2")
                .bind(id)
                .bind(from)
                .bind(target)
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Work {
    Submission,
    Quiz,
    Override,
}

impl Work {
    fn names(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Submission => ("submissions", "Submission", "fk_rails_8d85741475"),
            Self::Quiz => ("quiz_submissions", "Quizzes::QuizSubmission", "fk_rails_04850db4b4"),
            Self::Override => ("assignment_override_students", "AssignmentOverrideStudent", "fk_rails_5215564217"),
        }
    }

    async fn record(self, conn: &mut PgConnection, md: i64, ids: &[i64]) -> Result<(), Error> {
        let (table, model, _) = self.names();
        sqlx::query(&format!(
            "INSERT INTO public.user_merge_data_records
             (user_merge_data_id, context_id, previous_user_id, context_type, previous_workflow_state)
             SELECT $1, id, user_id, $2, workflow_state FROM public.{table} WHERE id = ANY($3) ORDER BY id",
        ))
        .bind(md)
        .bind(model)
        .bind(ids)
        .execute(conn)
        .await?;
        Ok(())
    }

    async fn swap(self, conn: &mut PgConnection, from: i64, target: i64, forward: &[i64], back: &[i64]) -> Result<(), Error> {
        let (table, _, fk) = self.names();
        if !back.is_empty() {
            sqlx::query(&format!("SET CONSTRAINTS {fk} DEFERRED")).execute(&mut *conn).await?;
        }
        // The unique index is immediate even when the foreign key is deferred.
        for (ids, user) in [(back, -from), (forward, target), (back, from)] {
            if !ids.is_empty() {
                sqlx::query(&format!("UPDATE public.{table} SET user_id = $1 WHERE id = ANY($2)"))
                    .bind(user)
                    .bind(ids)
                    .execute(&mut *conn)
                    .await?;
            }
        }
        Ok(())
    }
}

pub(super) async fn merge_submissions(conn: &mut PgConnection, md: i64, from: i64, target: i64) -> Result<(), Error> {
    for work in [Work::Submission, Work::Quiz] {
        let (forward, back): (Vec<i64>, Vec<i64>) = match work {
            Work::Submission => {
                sqlx::query_as(
                    "WITH moves AS (
                    SELECT a.id, b.id AS other FROM public.submissions a LEFT JOIN public.submissions b
                      ON a.assignment_id = b.assignment_id AND b.user_id = $2
                    WHERE a.user_id = $1 AND (
                      (((a.score IS NOT NULL AND a.workflow_state = 'graded') OR a.excused)
                       AND NOT COALESCE((b.score IS NOT NULL AND b.workflow_state = 'graded') OR b.excused, false))
                      OR ((a.submission_type IS NOT NULL OR a.workflow_state = 'unsubmitted') AND b.submission_type IS NULL)))
                 SELECT ARRAY(SELECT id FROM moves), ARRAY(SELECT other FROM moves WHERE other IS NOT NULL)",
                )
                .bind(from)
                .bind(target)
                .fetch_one(&mut *conn)
                .await?
            }
            Work::Quiz => {
                sqlx::query_as(
                    "WITH moves AS (
                    SELECT a.id, a.quiz_id FROM public.quiz_submissions a LEFT JOIN public.submissions s ON s.id = a.submission_id
                    WHERE a.user_id = $1 AND (s.user_id = $2 OR NOT EXISTS (
                      SELECT 1 FROM public.quiz_submissions b WHERE b.quiz_id = a.quiz_id AND b.user_id = $2)))
                 SELECT ARRAY(SELECT id FROM moves), ARRAY(
                   SELECT b.id FROM public.quiz_submissions b LEFT JOIN public.submissions s ON s.id = b.submission_id
                   WHERE b.user_id = $2 AND (s.user_id = $1 OR b.quiz_id IN (SELECT quiz_id FROM moves)))",
                )
                .bind(from)
                .bind(target)
                .fetch_one(&mut *conn)
                .await?
            }
            Work::Override => unreachable!(),
        };
        work.record(conn, md, &forward).await?;
        work.record(conn, md, &back).await?;
        if forward.is_empty() {
            continue;
        }
        work.swap(conn, from, target, &forward, &back).await?;
        versions(conn, work.names().1, &forward, from, target).await?;
        versions(conn, work.names().1, &back, from, target).await?;
        if matches!(work, Work::Submission) {
            let (ids, conflicts): (Vec<i64>, Vec<i64>) = sqlx::query_as(
                "WITH overrides AS (SELECT id, assignment_id FROM public.assignment_override_students WHERE user_id = $1)
                 SELECT ARRAY(SELECT id FROM overrides WHERE assignment_id IN (SELECT assignment_id FROM public.submissions WHERE id = ANY($2))),
                        ARRAY(SELECT id FROM overrides WHERE assignment_id IN (SELECT assignment_id FROM public.submissions WHERE id = ANY($3)))",
            ).bind(from).bind(&forward).bind(&back).fetch_one(&mut *conn).await?;
            if !ids.is_empty() {
                Work::Override.record(conn, md, &ids).await?;
                Work::Override.record(conn, md, &conflicts).await?;
                // Both scopes in UserMerge are filtered by from_user.
                let only: Vec<_> = ids.into_iter().filter(|id| !conflicts.contains(id)).collect();
                Work::Override.swap(conn, from, target, &only, &[]).await?;
            }
        }
    }
    Ok(())
}

pub(super) async fn merge_owners(
    conn: &mut PgConnection,
    md: i64,
    from: i64,
    target: i64,
    merger: i64,
    request_id: &str,
    now: NaiveDateTime,
) -> Result<(), Error> {
    super::add_records(conn, md, "AccountUser", "account_users", from, "").await?;
    sqlx::query(
        "WITH conflicts AS (
           SELECT b.id, b.workflow_state FROM public.account_users a JOIN public.account_users b USING (account_id, role_id)
           WHERE a.user_id = $1 AND b.user_id = $2 AND a.workflow_state = 'active' AND b.workflow_state <> 'active'),
         saved AS (INSERT INTO public.user_merge_data_records
           (user_merge_data_id, context_id, previous_user_id, context_type, previous_workflow_state)
           SELECT $3, id, $2, 'AccountUser', workflow_state FROM conflicts RETURNING context_id)
         UPDATE public.account_users SET workflow_state = 'active', updated_at = $4 WHERE id IN (SELECT context_id FROM saved)",
    )
    .bind(from)
    .bind(target)
    .bind(md)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    for (table, key) in [
        ("account_users", "a.account_id = b.account_id AND a.role_id = b.role_id"),
        (
            "institutional_tag_associations",
            "a.institutional_tag_id = b.institutional_tag_id AND b.workflow_state = 'active'",
        ),
    ] {
        let condition = if table == "account_users" {
            ""
        } else {
            super::add_records(
                conn,
                md,
                "InstitutionalTagAssociation",
                table,
                from,
                "AND workflow_state = 'active'",
            )
            .await?;
            "AND a.workflow_state = 'active'"
        };
        sqlx::query(&format!(
            "UPDATE public.{table} a SET user_id = $2, updated_at = $3 WHERE a.user_id = $1 {condition}
             AND NOT EXISTS (SELECT 1 FROM public.{table} b WHERE b.user_id = $2 AND {key})"
        ))
        .bind(from)
        .bind(target)
        .bind(now)
        .execute(&mut *conn)
        .await?;
        if table == "account_users" {
            let has_conflict: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.account_users WHERE user_id = $1 AND workflow_state <> 'deleted')")
                    .bind(from)
                    .fetch_one(&mut *conn)
                    .await?;
            if !has_conflict {
                continue;
            }
            let table = crate::auditors::ensure_partition(
                conn,
                now,
                "auditor_account_user_records",
                &[
                    ("performing_user_id", "users"),
                    ("root_account_id", "accounts"),
                    ("account_user_id", "account_users"),
                ],
            )
            .await?;
            sqlx::query(&format!(
                "WITH removed AS (UPDATE public.account_users SET workflow_state = 'deleted', updated_at = $2
                  WHERE user_id = $1 AND workflow_state <> 'deleted' RETURNING id, root_account_id)
                 INSERT INTO public.{table}
                  (performing_user_id, root_account_id, account_user_id, action, hostname, uuid, event_type, created_at, request_id)
                 SELECT $3, root_account_id, id, 'deleted', $4, gen_random_uuid()::text, 'account_user', $2, $5 FROM removed",
            ))
            .bind(from)
            .bind(now)
            .bind(merger)
            .bind(std::env::var("HOSTNAME").unwrap_or_else(|_| "canvas-rust".into()))
            .bind(request_id)
            .execute(&mut *conn)
            .await?;
        } else {
            sqlx::query(
                "UPDATE public.institutional_tag_associations SET workflow_state = 'deleted', updated_at = $2
                         WHERE user_id = $1 AND workflow_state = 'active'",
            )
            .bind(from)
            .bind(now)
            .execute(&mut *conn)
            .await?;
        }
    }
    sqlx::query(
        "INSERT INTO public.user_merge_data_records
        (user_merge_data_id, context_id, previous_user_id, context_type, previous_workflow_state)
        SELECT $1, id, $2, 'Attachment', file_state FROM public.attachments WHERE user_id = $2 ORDER BY id",
    )
    .bind(md)
    .bind(from)
    .execute(&mut *conn)
    .await?;
    for (table, model) in [("rubric_assessments", "RubricAssessment"), ("wiki_pages", "WikiPage")] {
        let ids = sqlx::query_scalar(&format!("UPDATE public.{table} SET user_id = $2 WHERE user_id = $1 RETURNING id"))
            .bind(from)
            .bind(target)
            .fetch_all(&mut *conn)
            .await?;
        versions(conn, model, &ids, from, target).await?;
    }
    Ok(())
}

pub(super) async fn restore(conn: &mut PgConnection, md: i64, source: i64, restored: i64, now: NaiveDateTime) -> Result<(), Error> {
    for work in [Work::Submission, Work::Quiz] {
        let (ids, mut other): (Vec<i64>, Vec<i64>) = sqlx::query_as(
            "WITH saved AS (SELECT * FROM public.user_merge_data_records WHERE user_merge_data_id = $1 AND context_type = $2)
             SELECT ARRAY(SELECT context_id FROM saved WHERE previous_user_id = $3),
                    ARRAY(SELECT context_id FROM saved WHERE previous_user_id = $4)",
        )
        .bind(md)
        .bind(work.names().1)
        .bind(restored)
        .bind(source)
        .fetch_one(&mut *conn)
        .await?;
        if matches!(work, Work::Submission) && (!ids.is_empty() || !other.is_empty()) {
            other = sqlx::query_scalar(
                "SELECT b.id FROM public.submissions b WHERE b.id = ANY($1) AND NOT (
                    b.user_id = $2 AND b.workflow_state IN ('deleted','unsubmitted') AND EXISTS (
                      SELECT 1 FROM public.submissions s WHERE s.user_id = $3 AND s.assignment_id = b.assignment_id AND s.id <> ALL($4)))
                 UNION SELECT b.id FROM public.submissions b WHERE b.user_id = $2 AND b.workflow_state IN ('deleted','unsubmitted')
                    AND b.assignment_id IN (SELECT assignment_id FROM public.submissions WHERE id = ANY($4))",
            )
            .bind(&other)
            .bind(restored)
            .bind(source)
            .bind(&ids)
            .fetch_all(&mut *conn)
            .await?;
        }
        work.swap(conn, source, restored, &ids, &other).await?;
    }
    sqlx::query(
        "UPDATE public.institutional_tag_associations a SET user_id = $3, workflow_state = 'active', updated_at = $4
        FROM public.user_merge_data_records r WHERE r.user_merge_data_id = $1 AND r.context_type = 'InstitutionalTagAssociation'
        AND r.context_id = a.id AND (a.user_id = $3 OR (a.user_id = $2 AND NOT EXISTS (
          SELECT 1 FROM public.institutional_tag_associations b WHERE b.user_id = $3 AND b.workflow_state = 'active'
            AND b.institutional_tag_id = a.institutional_tag_id)))",
    )
    .bind(md)
    .bind(source)
    .bind(restored)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE public.attachments a SET context_id = $3, user_id = $3, updated_at = $4,
        folder_id = COALESCE((SELECT b.id FROM public.folders f JOIN public.folders b ON b.full_name = f.full_name
          AND b.context_type = 'User' AND b.context_id = $3 AND b.workflow_state <> 'deleted'
          WHERE f.id = a.folder_id LIMIT 1), a.folder_id)
        FROM public.user_merge_data_records r WHERE r.user_merge_data_id = $1 AND r.context_type = 'Attachment'
          AND r.context_id = a.id AND a.context_type = 'User' AND a.context_id = $2",
    )
    .bind(md)
    .bind(source)
    .bind(restored)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    for (table, model, state) in [
        ("attachments", "Attachment", "file_state"),
        ("account_users", "AccountUser", "workflow_state"),
        ("submissions", "Submission", "workflow_state"),
        ("quiz_submissions", "Quizzes::QuizSubmission", "workflow_state"),
        ("assignment_override_students", "AssignmentOverrideStudent", "workflow_state"),
    ] {
        sqlx::query(&format!(
            "UPDATE public.{table} a SET {state} = r.previous_workflow_state, updated_at = $3
            FROM public.user_merge_data_records r WHERE r.user_merge_data_id = $1 AND r.context_type = $2
            AND r.context_id = a.id AND a.{state} IS DISTINCT FROM r.previous_workflow_state"
        ))
        .bind(md)
        .bind(model)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

pub(crate) async fn move_course_work(conn: &mut PgConnection, source: i64, restored: i64, courses: &[i64]) -> Result<(), Error> {
    let (ids, back): (Vec<i64>, Vec<i64>) = sqlx::query_as(
        "WITH moves AS (SELECT a.id, b.id AS other FROM public.submissions a LEFT JOIN public.submissions b
         ON b.assignment_id = a.assignment_id AND b.user_id = $2 WHERE a.user_id = $1 AND a.course_id = ANY($3)
         AND a.workflow_state <> 'deleted' AND (b.id IS NULL OR b.workflow_state IN ('deleted','unsubmitted')))
         SELECT ARRAY(SELECT id FROM moves), ARRAY(SELECT other FROM moves WHERE other IS NOT NULL)",
    )
    .bind(source)
    .bind(restored)
    .bind(courses)
    .fetch_one(&mut *conn)
    .await?;
    Work::Submission.swap(conn, source, restored, &ids, &back).await?;
    sqlx::query(
        "UPDATE public.quiz_submissions a SET user_id = $2 WHERE a.user_id = $1
        AND a.quiz_id IN (SELECT id FROM public.quizzes WHERE context_id = ANY($3))
        AND NOT EXISTS (SELECT 1 FROM public.quiz_submissions b WHERE b.user_id = $2 AND b.quiz_id = a.quiz_id)",
    )
    .bind(source)
    .bind(restored)
    .bind(courses)
    .execute(conn)
    .await?;
    Ok(())
}
