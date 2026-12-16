//! Account grading-standard changes propagate until the next explicit standard.
use super::{Call, Env, JobError, R, numeric_id, periods, yaml};
use crate::ruby::{self, PerformableMethod, RubyJob, RubyOptions};
use canvas_db::submissions_grading::{self as grades, GradingStandardData};

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { id: account, .. } = &call.receiver else {
        return Err(JobError::new("Expected account"));
    };
    let (ids, standard) = match (call.method.as_str(), call.args.as_slice()) {
        ("regrade_affected_assignments", [R::Array(ids), standard]) => (Some(ids), standard),
        ("recompute_assignments_using_account_default", [standard]) => (None, standard),
        _ => return Err(JobError::new("Invalid account grading arguments")),
    };
    if !sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT FROM public.accounts WHERE id=$1)")
        .bind(account)
        .fetch_one(env.pool)
        .await?
    {
        return Err(JobError::not_found("Account"));
    }
    let scheme = if standard == &R::Nil {
        GradingStandardData::default_scheme()
    } else {
        grades::load_grading_standard_by_id(env.pool, numeric_id(standard)?)
            .await?
            .ok_or_else(|| JobError::not_found("GradingStandard"))?
    };
    if let Some(ids) = ids {
        let assignments = ids.iter().map(numeric_id).collect::<Result<Vec<_>, _>>()?;
        return regrade(env, &assignments, &scheme).await;
    }
    let courses: Vec<(i64,i64,Vec<i64>)> = sqlx::query_as(
        "WITH RECURSIVE inheriting(id,path) AS (
           SELECT id,ARRAY[id] FROM public.accounts WHERE id=$1
           UNION ALL
           SELECT a.id,i.path||a.id FROM public.accounts a JOIN inheriting i ON a.parent_account_id=i.id
             WHERE a.grading_standard_id IS NULL AND NOT a.id=ANY(i.path)
         ) SELECT i.id,c.id,ARRAY(SELECT a.id FROM public.assignments a
             WHERE a.context_id=c.id AND a.context_type='Course'
               AND a.grading_type IN ('letter_grade','gpa_scale') AND a.grading_standard_id IS NULL)
         FROM inheriting i JOIN public.courses c ON c.account_id=i.id
         WHERE c.grading_standard_id IS NULL AND c.workflow_state NOT IN ('completed','deleted')
         ORDER BY i.path,c.id")
        .bind(account).fetch_all(env.pool).await?;
    let shard = canvas_db::default_shard_id(env.pool).await?;
    let server = canvas_db::lti_ags::default_database_server_id(env.pool)
        .await?
        .unwrap_or_default();
    for (owner, course, assignments) in courses {
        if env.local {
            regrade(env, &assignments, &scheme).await?;
        } else {
            let global = shard * canvas_core::id::IDS_PER_SHARD + course;
            let job = RubyJob::PerformableMethod(
                PerformableMethod::on_record("Account", owner, "regrade_affected_assignments")
                    .arg(R::Array(assignments.into_iter().map(R::Int).collect()))
                    .arg(standard.clone()),
            );
            let opts = RubyOptions {
                priority: crate::queue::priority::LOWER,
                strand: crate::queue::Strand::One(format!("recalc_account_default/{server}")),
                singleton: Some(format!("recalc_account_default:{global}")),
                shard_id: ruby::shard_id_from_default(shard),
                ..Default::default()
            };
            periods::enqueue(env, (job, opts)).await?;
        }
    }
    Ok(())
}

async fn regrade(
    env: &Env<'_>,
    assignments: &[i64],
    scheme: &GradingStandardData,
) -> Result<(), JobError> {
    let mut last = 0;
    loop {
        let rows:Vec<(i64,f64)>=sqlx::query_as(
            "SELECT s.id,(COALESCE(s.score,0)::numeric/a.points_possible::numeric*100)::float8
             FROM public.submissions s JOIN public.assignments a ON a.id=s.assignment_id
             WHERE s.id>$1 AND s.assignment_id=ANY($2) AND s.grade IS NOT NULL AND a.points_possible<>0
             ORDER BY s.id LIMIT 1000").bind(last).bind(assignments).fetch_all(env.pool).await?;
        let Some((id, _)) = rows.last() else { break };
        last = *id;
        let (ids, grades): (Vec<_>, Vec<_>) = rows
            .into_iter()
            .map(|(id, pct)| (id, scheme.score_to_grade(pct)))
            .unzip();
        sqlx::query(
            "UPDATE public.submissions s SET grade=g.grade,published_grade=g.grade,updated_at=$3
             FROM unnest($1::bigint[],$2::text[]) g(id,grade) WHERE s.id=g.id
              AND (s.grade IS DISTINCT FROM g.grade OR s.published_grade IS DISTINCT FROM g.grade)",
        )
        .bind(ids)
        .bind(grades)
        .bind(env.now())
        .execute(env.pool)
        .await?;
    }
    // Version.model.attributes uses the current column order but reads values
    // from the saved version, which may predate an edit to the live submission.
    let mut tx = env.pool.begin().await?;
    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT attname::text FROM pg_attribute WHERE attrelid='public.submissions'::regclass
         AND attnum>0 AND NOT attisdropped ORDER BY attnum",
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut last = 0;
    loop {
        let versions: Vec<(i64, i64, String, f64)> = sqlx::query_as(
            "SELECT DISTINCT ON (s.id) s.id,v.id,v.yaml,a.points_possible::float8
             FROM public.submissions s JOIN public.assignments a ON a.id=s.assignment_id
             JOIN public.versions v ON v.versionable_type='Submission' AND v.versionable_id=s.id
             WHERE s.id>$1 AND s.assignment_id=ANY($2) AND a.points_possible>0
             ORDER BY s.id,v.number DESC LIMIT 1000",
        )
        .bind(last)
        .bind(assignments)
        .fetch_all(&mut *tx)
        .await?;
        if versions.is_empty() {
            break;
        }
        for (submission, id, raw, points) in versions {
            last = submission;
            if let Some(updated) = version_grade(&raw, &columns, points, scheme)? {
                sqlx::query("UPDATE public.versions SET yaml=$1 WHERE id=$2 AND versionable_id=$3 AND versionable_type='Submission'")
                    .bind(updated).bind(id).bind(submission).execute(&mut *tx).await?;
            }
        }
    }
    tx.commit().await?;
    Ok(())
}

fn version_grade(
    raw: &str,
    columns: &[String],
    points: f64,
    scheme: &GradingStandardData,
) -> Result<Option<String>, JobError> {
    let R::Hash(entries) = yaml::decode_ruby(raw).map_err(|e| JobError::new(e.to_string()))? else {
        return Err(JobError::new("Invalid submission version"));
    };
    let mut fields: std::collections::HashMap<_, _> = entries
        .into_iter()
        .filter_map(|(key, value)| match key {
            R::Str(s) | R::Symbol(s) => Some((s, value)),
            _ => None,
        })
        .collect();
    if !matches!(fields.get("grade"), Some(R::Str(s)) if !s.trim().is_empty()) {
        return Ok(None);
    }
    let score = match fields.get("score") {
        Some(R::Float(x)) => *x,
        Some(R::Int(x)) => *x as f64,
        Some(R::Str(s) | R::BigDecimal(s)) => {
            s.parse().map_err(|_| JobError::new("Invalid score"))?
        }
        _ => 0.0,
    };
    let grade = R::Str(scheme.score_to_grade(score / points * 100.0));
    if fields.get("grade") == Some(&grade) && fields.get("published_grade") == Some(&grade) {
        return Ok(None);
    }
    fields.insert("grade".into(), grade.clone());
    fields.insert("published_grade".into(), grade);
    let ordered = columns
        .iter()
        .map(|key| (R::Str(key.clone()), fields.remove(key).unwrap_or(R::Nil)))
        .collect();
    Ok(Some(yaml::encode_ruby(&R::Hash(ordered))))
}
