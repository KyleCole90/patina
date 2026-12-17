//! A due-post scan queues separate high-priority jobs. Each job rechecks
//! the scheduled time so an edit or cancellation wins over a stale worker.
use super::{Call, Clock, Env, JobError, R};
use canvas_jobs::{
    progress,
    queue::{OnConflict, Strand, priority},
    ruby,
};
use chrono::{NaiveDateTime, TimeDelta};

async fn enqueue(
    env: &Env<'_>,
    course: i64,
    assignment: i64,
    run_at: NaiveDateTime,
    grade: bool,
    both: bool,
) -> Result<(), JobError> {
    let kind = if grade { "grades" } else { "comments" };
    let tag = if both { "grades_and_comments" } else { kind };
    let method = if grade {
        "post_scheduled_submissions"
    } else {
        "post_scheduled_comments"
    };
    let shard = canvas_db::default_shard_id(env.pool).await?;
    let global = |id: i64| shard * canvas_core::id::IDS_PER_SHARD + id;
    let now = env.now();
    let mut conn = env.pool.acquire().await?;
    let progress = progress::create(
        &mut conn,
        &format!("scheduled_post_assignment_{tag}:{assignment}"),
        "Course",
        course,
        None,
        now,
    )
    .await?;
    let mut options = ruby::progress_job_options(ruby::shard_id_from_default(shard));
    options.priority = priority::HIGH;
    options.run_at = Some(run_at);
    options.strand = Strand::N(
        format!("Assignment#post_scheduled_{kind}"),
        Some(global(course).to_string()),
    );
    options.singleton = Some(format!(
        "scheduled_post_assignment_{kind}:{}",
        global(assignment)
    ));
    options.on_conflict = Some(OnConflict::Overwrite);
    let mut kwargs = vec![
        ("run_at".into(), ruby::naive_utc_to_time_with_zone(run_at)),
        (
            "progress".into(),
            R::ActiveRecord {
                class: "Progress".into(),
                id: progress.id,
            },
        ),
    ];
    if grade {
        kwargs.push(("skip_content_participation_refresh".into(), R::Bool(false)))
    }
    ruby::progress_process_job(
        &mut conn,
        &progress,
        ruby::Target::ActiveRecord {
            class: "Assignment".into(),
            id: assignment,
        },
        method,
        vec![],
        kwargs,
        options,
        true,
        now,
    )
    .await
    .map_err(|e| JobError::new(format!("{e:?}")))?;
    Ok(())
}

async fn scan(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let ids = match call.keyword("ids") {
        None | Some(R::Nil) => vec![],
        Some(R::Array(items)) => items
            .iter()
            .map(|item| match item {
                R::Int(n) => Ok(*n),
                _ => Err(JobError::new("Invalid scheduled post id")),
            })
            .collect::<Result<Vec<_>, _>>()?,
        _ => return Err(JobError::new("Invalid scheduled posts")),
    };
    let now = env.now();
    let until = now + TimeDelta::minutes(40);
    let due:Vec<(i64,i64,i64,NaiveDateTime,NaiveDateTime,bool,bool,bool)>=sqlx::query_as(
        "SELECT s.id,a.context_id,s.assignment_id,s.post_grades_at,s.post_comments_at,
        s.post_grades_ran_at IS NULL,s.post_comments_ran_at IS NULL,coalesce(p.post_manually,false)
        FROM scheduled_posts s JOIN post_policies p ON s.post_policy_id=p.id JOIN assignments a ON s.assignment_id=a.id
        WHERE (cardinality($1::bigint[])=0 OR s.id=ANY($1)) AND
        ((s.post_comments_ran_at IS NULL AND s.post_comments_at<=$2) OR (s.post_grades_ran_at IS NULL AND s.post_grades_at<=$2))
        ORDER BY s.id").bind(&ids).bind(until).fetch_all(env.pool).await?;
    for (id, course, assignment, grades, comments, grade_pending, comment_pending, manual) in due {
        let both = grades.and_utc().timestamp() == comments.and_utc().timestamp();
        let grade = both || (manual && grade_pending && grades <= until);
        let comment = manual && !both && comment_pending && comments <= until;
        if grade {
            enqueue(env, course, assignment, grades, true, both).await?
        }
        if comment {
            enqueue(env, course, assignment, comments, false, false).await?
        }
        sqlx::query("UPDATE scheduled_posts SET post_grades_ran_at=CASE WHEN $2 THEN $4 ELSE post_grades_ran_at END,post_comments_ran_at=CASE WHEN $3 THEN $4 ELSE post_comments_ran_at END,updated_at=$4 WHERE id=$1")
            .bind(id).bind(!manual||grade).bind(!manual||both||comment).bind(now).execute(env.pool).await?;
    }
    Ok(())
}

pub(in crate::job_handlers) fn timestamp(v: &R) -> Option<NaiveDateTime> {
    match v {
        R::Time(t) => chrono::NaiveDate::from_ymd_opt(t.year, t.month.into(), t.day.into())?
            .and_hms_nano_opt(t.hour.into(), t.min.into(), t.sec.into(), t.nsec)?
            .checked_sub_signed(TimeDelta::seconds(t.utc_offset.into())),
        R::Object { class, ivars } if class == "ActiveSupport::TimeWithZone" => {
            ivars.iter().find_map(|(k, v)| match k {
                R::Str(key) if key == "utc" => timestamp(v),
                _ => None,
            })
        }
        _ => None,
    }
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    if call.method == "process_scheduled_posts" {
        return scan(env, call).await;
    }
    let R::ActiveRecord { id, .. } = &call.receiver else {
        return Err(JobError::new("Expected assignment"));
    };
    let grade = call.method == "post_scheduled_submissions";
    let run_at = call
        .keyword("run_at")
        .and_then(timestamp)
        .ok_or_else(|| JobError::new("Missing scheduled time"))?;
    let current:Option<NaiveDateTime>=sqlx::query_scalar("SELECT CASE WHEN $2 THEN post_grades_at ELSE post_comments_at END FROM scheduled_posts WHERE assignment_id=$1").bind(id).bind(grade).fetch_optional(env.pool).await?;
    if current != Some(run_at) {
        return Ok(());
    }
    let now = env.now();
    if grade {
        return super::visibility(env, call, *id, &Clock::Frozen(now.and_utc())).await;
    }
    let mut tx = env.pool.begin().await?;
    let rows:Vec<(i64,i64)>=sqlx::query_as("WITH posted AS (UPDATE submissions SET posted_comments_at=$2,updated_at=$2 WHERE assignment_id=$1 RETURNING id,user_id) SELECT id,user_id FROM posted ORDER BY id").bind(id).bind(now).fetch_all(&mut *tx).await?;
    if !rows.is_empty() {
        let (subs, users): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
        sqlx::query("UPDATE stream_item_instances SET hidden=FALSE WHERE hidden AND stream_item_id IN (SELECT id FROM stream_items WHERE asset_type='Submission' AND asset_id=ANY($1))").bind(&subs).execute(&mut *tx).await?;
        if let Some(R::ActiveRecord { id: progress, .. }) = call.keyword("progress") {
            let results = R::Hash(vec![
                (R::Symbol("assignment_id".into()), R::Int(*id)),
                (
                    R::Symbol("posted_comments_at".into()),
                    ruby::naive_utc_to_time_with_zone(now),
                ),
                (
                    R::Symbol("user_ids".into()),
                    R::Array(users.into_iter().map(R::Int).collect()),
                ),
            ]);
            progress::set_results(
                &mut tx,
                *progress,
                &canvas_core::yaml::encode_ruby(&results),
                now,
            )
            .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}
