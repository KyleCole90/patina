//! OriginalityReport.copy_to_group_submissions! runs on a strand per
//! assignment, group and attachment. Reports can be replaced while queued.
use super::{Call, Env, JobError, R, field, numeric_id};
use canvas_core::yaml;
use canvas_db::{chrome_counts, lti_rows, submissions_grading::generate_uuid_v4};
use chrono::{NaiveDate, NaiveDateTime, TimeDelta};

pub(super) async fn copy(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let id = numeric_id(call.keyword("report_id").unwrap_or(&R::Nil))?;
    let user = numeric_id(call.keyword("user_id").unwrap_or(&R::Nil))?;
    let source: Option<(i64, i64, Option<i64>, Option<i64>, NaiveDateTime)> = sqlx::query_as(
        "SELECT s.assignment_id, s.id, s.group_id, r.attachment_id, r.updated_at
         FROM public.originality_reports r JOIN public.submissions s ON s.id = r.submission_id
         WHERE r.id = $1",
    )
    .bind(id)
    .fetch_optional(env.pool)
    .await?;
    let Some((assignment, submission, group, attachment, updated)) = source else {
        return missing(env, call, user).await;
    };
    let Some(group) = group else { return Ok(()) };
    let peers: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM public.submissions WHERE assignment_id = $1 AND group_id = $2
           AND id <> $3 AND workflow_state <> 'deleted' ORDER BY id",
    )
    .bind(assignment)
    .bind(group)
    .bind(submission)
    .fetch_all(env.pool)
    .await?;
    for peer in peers {
        let mut tx = env.pool.begin().await?;
        if lti_rows::has_newer_report(&mut *tx, peer, attachment, updated).await? {
            continue;
        }
        lti_rows::delete_older_reports(&mut tx, peer, attachment, updated).await?;
        // dup clears created_at and submission_time. The validation callback
        // reads the peer's submitted_at even for a report with an attachment.
        let copy: i64 = sqlx::query_scalar(
            "INSERT INTO public.originality_reports
                (submission_id, attachment_id, originality_score, originality_report_attachment_id,
                 originality_report_url, originality_report_lti_url, workflow_state, link_id,
                 error_message, root_account_id, created_at, updated_at, submission_time)
             SELECT s.id, r.attachment_id, r.originality_score, r.originality_report_attachment_id,
                    r.originality_report_url, r.originality_report_lti_url, r.workflow_state, r.link_id,
                    r.error_message, r.root_account_id, $3, r.updated_at,
                    CASE WHEN s.submission_type IS NOT NULL THEN COALESCE(s.submitted_at, s.updated_at) END
             FROM public.originality_reports r CROSS JOIN public.submissions s
             WHERE r.id = $1 AND s.id = $2 RETURNING id",
        ).bind(id).bind(peer).bind(env.now()).fetch_one(&mut *tx).await?;
        sqlx::query(
            "INSERT INTO public.lti_links
              (resource_link_id, vendor_code, product_code, resource_type_code, linkable_id,
               linkable_type, custom_parameters, resource_url, created_at, updated_at)
             SELECT $2, vendor_code, product_code, resource_type_code, $3, linkable_type,
                    custom_parameters, resource_url, $4, $4
             FROM public.lti_links WHERE linkable_type = 'OriginalityReport' AND linkable_id = $1
             LIMIT 1",
        )
        .bind(id)
        .bind(generate_uuid_v4())
        .bind(copy)
        .bind(env.now())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
    }
    Ok(())
}

async fn missing(env: &Env<'_>, call: &Call, user: i64) -> Result<(), JobError> {
    match chrome_counts::fake_student_facts(env.pool, user).await {
        Err(sqlx::Error::RowNotFound) => return Ok(()),
        Err(error) => return Err(error.into()),
        Ok((Some(prefs), true)) => {
            let prefs = yaml::decode(&prefs).map_err(|e| JobError::new(e.to_string()))?;
            if matches!(prefs.get("fake_student"), Some(yaml::Value::Bool(true))) {
                return Ok(());
            }
        }
        _ => {}
    }
    let value = call.keyword("updated_at").unwrap_or(&R::Nil);
    if let R::Time(t) = field(value, "utc").unwrap_or(value) {
        let since = NaiveDate::from_ymd_opt(t.year, t.month.into(), t.day.into())
            .and_then(|d| d.and_hms_nano_opt(t.hour.into(), t.min.into(), t.sec.into(), t.nsec))
            .and_then(|dt| dt.checked_sub_signed(TimeDelta::seconds(t.utc_offset.into())))
            .ok_or_else(|| JobError::new("Invalid report timestamp"))?;
        let optional = |key| {
            call.keyword(key)
                .filter(|v| **v != R::Nil)
                .map(numeric_id)
                .transpose()
        };
        let replaced: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM public.originality_reports WHERE updated_at > $1
               AND submission_id = $2 AND attachment_id IS NOT DISTINCT FROM $3)",
        )
        .bind(since)
        .bind(optional("submission_id")?)
        .bind(optional("attachment_id")?)
        .fetch_one(env.pool)
        .await?;
        if replaced {
            return Ok(());
        }
    }
    Err(JobError::new("Couldn't find OriginalityReport"))
}
