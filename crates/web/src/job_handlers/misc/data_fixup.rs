//! Legacy DataFixup background jobs outside canvas_migrate::HANDLERS.
use crate::job_handlers::Call;
use canvas_core::id::IDS_PER_SHARD;
use canvas_core::yaml::{self, Value as Y};
use canvas_db::{assignment_slm, auditors};
use canvas_jobs::queue::{Strand, priority};
use canvas_jobs::ruby::{self, RubyValue as R};
use canvas_jobs::worker::{Env, JobError};
use chrono::Timelike;

const DELETED_DEVELOPER_KEY_SCOPES: &[&str] = &[
    "url:GET|/api/v1/accounts/:account_id/app_center/apps/:app_id/reviews",
    "url:GET|/api/v1/accounts/:account_id/app_center/apps/:app_id/reviews/self",
    "url:POST|/api/v1/accounts/:account_id/app_center/apps/:app_id/reviews/self",
    "url:GET|/api/v1/accounts/:account_id/outcome_groups/:id/available_outcomes",
    "url:POST|/api/v1/accounts/:account_id/outcome_groups/:id/batch",
    "url:GET|/api/v1/courses/:course_id/app_center/apps/:app_id/reviews",
    "url:GET|/api/v1/courses/:course_id/app_center/apps/:app_id/reviews/self",
    "url:POST|/api/v1/courses/:course_id/app_center/apps/:app_id/reviews/self",
    "url:GET|/api/v1/courses/:course_id/outcome_groups/:id/available_outcomes",
    "url:POST|/api/v1/courses/:course_id/outcome_groups/:id/batch",
    "url:GET|/api/v1/global/outcome_groups/:id/available_outcomes",
    "url:POST|/api/v1/global/outcome_groups/:id/batch",
    "url:DELETE|/api/v1/groups/:group_id/followers/self",
    "url:PUT|/api/v1/groups/:group_id/followers/self",
    "url:DELETE|/api/v1/users/:user_id/followers/self",
    "url:PUT|/api/v1/users/:user_id/followers/self",
];

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    match call.tag.as_str() {
        "DataFixup::ClearFeatureFlags.run" => clear_feature_flags(env, call).await,
        "DataFixup::UpdateDeveloperKeyScopes.run_on_range" => {
            update_developer_key_scopes(env, call).await
        }
        "DataFixup::RecalculateSectionOverrideDates.run_for_shard" => {
            recalculate_section_override_dates(env).await
        }
        _ => Err(JobError::new(format!("Unhandled data_fixup job: {}", call.tag))),
    }
}

fn uuid_v4() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("OS randomness");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

async fn clear_feature_flags(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let feature = match call.args.first() {
        Some(R::Str(s) | R::Symbol(s)) => s.as_str(),
        _ => return Err(JobError::new("Expected feature flag name")),
    };
    let pool = env.pool;
    let now = env.now();
    let default_state = env
        .flags
        .get(feature)
        .map(|d| d.state.as_str())
        .unwrap_or("undefined");
    let touch_context = env.flags.get(feature).is_some_and(|d| d.touch_context);

    let rows: Vec<(i64, String, i64, String)> = sqlx::query_as(
        "SELECT id, context_type, context_id, state
         FROM public.feature_flags
         WHERE feature = $1
         ORDER BY id ASC",
    )
    .bind(feature)
    .fetch_all(pool)
    .await?;

    let audit_at = now.with_nanosecond(0).unwrap_or(now);
    let mut tx = pool.begin().await?;
    for (flag_id, context_type, context_id, state) in &rows {
        if context_type != "User" {
            let root_account_id: Option<i64> = match context_type.as_str() {
                "Account" => sqlx::query_scalar(
                    "SELECT COALESCE(NULLIF(root_account_id, 0), id) FROM public.accounts WHERE id = $1",
                )
                .bind(context_id)
                .fetch_optional(&mut *tx)
                .await?,
                "Course" => sqlx::query_scalar(
                    "SELECT root_account_id FROM public.courses WHERE id = $1",
                )
                .bind(context_id)
                .fetch_optional(&mut *tx)
                .await?,
                _ => None,
            };
            if let Some(root_id) = root_account_id {
                auditors::ensure_flag_audit_partition(&mut tx, audit_at).await?;
                let uuid = uuid_v4();
                let req_id = call.job_id.to_string();
                let rec = auditors::FeatureFlagRecord {
                    uuid: &uuid,
                    feature_flag_id: *flag_id,
                    root_account_id: root_id,
                    context_type,
                    context_id: *context_id,
                    feature_name: feature,
                    state_before: state,
                    state_after: default_state,
                    request_id: &req_id,
                    user_id: None,
                    created_at: audit_at,
                };
                auditors::insert_feature_flag(&mut tx, &rec).await?;
            }
        }
        sqlx::query("DELETE FROM public.feature_flags WHERE id = $1")
            .bind(flag_id)
            .execute(&mut *tx)
            .await?;

        if context_type == "Account" {
            let is_root: Option<bool> = sqlx::query_scalar(
                "SELECT root_account_id IS NULL FROM public.accounts WHERE id = $1",
            )
            .bind(context_id)
            .fetch_optional(&mut *tx)
            .await?;
            if touch_context || is_root == Some(true) {
                sqlx::query("UPDATE public.accounts SET updated_at = $2 WHERE id = $1")
                    .bind(context_id)
                    .bind(now)
                    .execute(&mut *tx)
                    .await?;
            }
        } else if context_type == "Course" && touch_context {
            sqlx::query("UPDATE public.courses SET updated_at = $2 WHERE id = $1")
                .bind(context_id)
                .bind(now)
                .execute(&mut *tx)
                .await?;
        } else if context_type == "User" && touch_context {
            sqlx::query("UPDATE public.users SET updated_at = $2 WHERE id = $1")
                .bind(context_id)
                .bind(now)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

async fn update_developer_key_scopes(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let [R::Int(start_at), R::Int(end_at)] = call.args.as_slice() else {
        return Err(JobError::new("Expected start_at and end_at integer arguments"));
    };
    let pool = env.pool;
    let now = env.now();

    let rows: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT id, scopes FROM public.developer_keys
         WHERE id BETWEEN $1 AND $2 AND scopes IS NOT NULL
         ORDER BY id ASC",
    )
    .bind(start_at)
    .bind(end_at)
    .fetch_all(pool)
    .await?;

    for (dk_id, raw_scopes) in rows {
        let Some(raw) = raw_scopes else { continue };
        if !DELETED_DEVELOPER_KEY_SCOPES.iter().any(|s| raw.contains(s)) {
            continue;
        }
        let Ok(Y::Array(items)) = yaml::decode(&raw) else {
            continue;
        };
        let mut changed = false;
        let mut kept = Vec::with_capacity(items.len());
        for item in items {
            if let Y::Str(ref s) = item
                && DELETED_DEVELOPER_KEY_SCOPES.contains(&s.as_str())
            {
                changed = true;
                continue;
            }
            kept.push(item);
        }
        if !changed {
            continue;
        }
        let encoded = yaml::encode(&Y::Array(kept));
        sqlx::query(
            "UPDATE public.developer_keys SET scopes = $2, updated_at = $3 WHERE id = $1",
        )
        .bind(dk_id)
        .bind(&encoded)
        .bind(now)
        .execute(pool)
        .await?;
    }
    Ok(())
}

async fn recalculate_section_override_dates(env: &Env<'_>) -> Result<(), JobError> {
    let pool = env.pool;
    let now = env.now();
    let shard = canvas_db::default_shard_id(pool).await?;

    let courses: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT id, root_account_id FROM public.courses
         WHERE workflow_state = 'available'
         ORDER BY id ASC",
    )
    .fetch_all(pool)
    .await?;

    for (course_id, root_account_id) in courses {
        let all_aids: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM public.assignments
             WHERE context_type = 'Course' AND context_id = $1
             ORDER BY id ASC",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await?;

        for batch in all_aids.chunks(100) {
            let affected: Vec<i64> = sqlx::query_scalar(
                "SELECT a.id
                 FROM public.assignments a
                 JOIN public.assignment_overrides ao ON ao.assignment_id = a.id
                 WHERE a.id = ANY($1)
                   AND a.workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate', 'duplicating', 'migrating', 'failed_to_migrate')
                   AND ao.workflow_state = 'active'
                 GROUP BY a.id, a.only_visible_to_overrides
                 HAVING COUNT(a.id) FILTER (WHERE ao.set_type = 'CourseSection') > 0
                    AND (a.only_visible_to_overrides IS FALSE OR COUNT(a.id) >= 2)
                 ORDER BY a.id ASC",
            )
            .bind(batch)
            .fetch_all(pool)
            .await?;

            if affected.is_empty() {
                continue;
            }

            if env.local {
                let run = assignment_slm::SlmRun {
                    course_id,
                    root_account_id,
                    assignment_ids: &affected,
                    update_grades: false,
                    deprioritize_nonactive: false,
                    checkpoints: false,
                    executing_user: None,
                    late_policy: true,
                };
                assignment_slm::recompute(pool, &run, now)
                    .await
                    .map_err(|e| JobError::new(format!("{e:?}")))?;
            } else {
                let course_global = shard * IDS_PER_SHARD + course_id;
                let db_server_id = std::env::var("CANVAS_DATABASE_SERVER_ID")
                    .unwrap_or_else(|_| "test".to_string());
                let (job, mut opts) = ruby::submission_lifecycle_manager_recompute_course(
                    course_id,
                    course_global,
                    affected,
                    vec![],
                    false,
                    None,
                    "lib/data_fixup/recalculate_section_override_dates.rb:80:in `block (3 levels) in run_for_shard'",
                    true,
                    ruby::shard_id_from_default(shard),
                );
                opts.priority = priority::LOWER;
                opts.strand = Strand::One(format!(
                    "recalc_section_override_dates/{db_server_id}"
                ));
                let mut conn = pool.acquire().await?;
                ruby::enqueue(&mut conn, &job, &opts, now)
                    .await
                    .map_err(|e| JobError::new(format!("{e:?}")))?;
            }
        }
    }
    Ok(())
}
