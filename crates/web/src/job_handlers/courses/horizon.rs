//! Courses::HorizonService.convert_course_to_horizon.
use super::{Call, Env, JobError, R, db};
use canvas_db::{
    assignment_versions as versions, assignments_store, discussions_store as topics,
    groups_collab_store as groups,
};
use canvas_web_core::{
    ctx::{Clock, Ctx},
    routes::{
        assignments::destroy::RubricUnlink, courses::horizon::validation_errors,
        migrations::hash_get,
    },
};

pub(super) const TAG: &str = "Courses::HorizonService.convert_course_to_horizon";

fn hash(value: &R) -> Result<&[(R, R)], JobError> {
    match value {
        R::Hash(entries) | R::HashWithIndifferentAccess(entries) => Ok(entries),
        _ => Err(JobError::new("Expected conversion errors")),
    }
}

// Assignment#update! writes a separate version for each change. Psych puts
// fields first in the order ActiveRecord accessed them during validation.
async fn version(env: &Env<'_>, id: i64) -> Result<(), JobError> {
    let attrs = versions::load_attrs(env.pool, id)
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    let yaml = attrs.version_yaml(&[
        "context_id",
        "peer_reviews",
        "peer_review_count",
        "automatic_peer_reviews",
        "group_category_id",
        "workflow_state",
        "final_grader_id",
        "grader_count",
        "grader_names_visible_to_final_grader",
        "grader_comments_visible_to_graders",
        "graders_anonymous_to_graders",
        "turnitin_enabled",
        "vericite_enabled",
        "anonymous_grading",
        "moderated_grading",
        "lti_context_id",
        "title",
        "context_type",
        "points_possible",
        "id",
    ]);
    versions::insert_version_now(env.pool, id, &yaml, env.now()).await?;
    Ok(())
}

async fn convert_assignment(
    env: &Env<'_>,
    course: &db::CourseFull,
    id: i64,
    errors: &[(R, R)],
) -> Result<(), JobError> {
    let meta = assignments_store::find_active_assignment_meta(env.pool, course.id, id)
        .await?
        .ok_or_else(|| JobError::not_found("Assignment"))?;
    let has = |key: &str| matches!(hash_get(errors,key),Some(R::Array(items)) if !items.is_empty());
    if sqlx::query("UPDATE public.assignments SET peer_reviews=false,peer_review_count=0,automatic_peer_reviews=false,group_category_id=NULL,updated_at=$2
        WHERE id=$1 AND (peer_reviews IS DISTINCT FROM false OR peer_review_count IS DISTINCT FROM 0 OR automatic_peer_reviews IS DISTINCT FROM false OR group_category_id IS NOT NULL)")
        .bind(id).bind(env.now()).execute(env.pool).await?.rows_affected()>0 {version(env,id).await?;}
    if has("rubric")
        && let Some(unlink) = RubricUnlink::plan(env.pool, id, meta.points_possible)
            .await
            .map_err(|e| JobError::new(e.0))?
    {
        let root = canvas_db::accounts::find(env.pool, course.root_account_id)
            .await?
            .ok_or_else(|| JobError::not_found("Account"))?;
        let ctx = Ctx::for_service(
            super::super::app(),
            Clock::Frozen(env.now().and_utc()),
            root,
        );
        let call = canvas_web_core::api::Call {
            ctx,
            params: Default::default(),
            enc: Default::default(),
            origin: String::new(),
        };
        unlink
            .apply(&call, id, course.root_account_id, env.now())
            .await
            .map_err(|e| JobError::new(e.0))?;
    }
    if has("submission_types") && meta.submission_types.as_deref() != Some("online_text_entry") {
        sqlx::query("UPDATE public.assignments SET submission_types='online_text_entry',updated_at=$2 WHERE id=$1").bind(id).bind(env.now()).execute(env.pool).await?;
        version(env, id).await?;
        if meta.submission_types.as_deref() == Some("not_graded") {
            canvas_web_core::routes::assignments::refresh_participation_counts(
                env.pool,
                course.id,
                1,
                env.now(),
            )
            .await
            .map_err(|e| JobError::new(e.0))?;
        }
    }
    if has("workflow_state") && meta.workflow_state == "published" {
        sqlx::query(
            "UPDATE public.assignments SET workflow_state='unpublished',updated_at=$2 WHERE id=$1",
        )
        .bind(id)
        .bind(env.now())
        .execute(env.pool)
        .await?;
        version(env, id).await?;
        canvas_web_core::routes::assignments::refresh_participation_counts(
            env.pool,
            course.id,
            1,
            env.now(),
        )
        .await
        .map_err(|e| JobError::new(e.0))?;
    }
    Ok(())
}

pub(super) async fn perform(env: &Env<'_>, job: &Call) -> Result<(), JobError> {
    let (Some(R::ActiveRecord { class, id: cid }), Some(value)) =
        (job.keyword("context"), job.keyword("errors"))
    else {
        return Err(JobError::new("Expected course and conversion errors"));
    };
    if class != "Course" {
        return Err(JobError::not_found("Course"));
    }
    let errors = hash(value)?;
    let course = db::course_by_id(env.pool, *cid)
        .await?
        .ok_or_else(|| JobError::not_found("Course"))?;
    let pid = match job.args.first() {
        Some(R::ActiveRecord { class, id }) if class == "Progress" => Some(*id),
        None | Some(R::Nil) => None,
        _ => return Err(JobError::new("Expected Progress")),
    };
    if let Some(pid) = pid {
        db::set_progress_completion(&mut *env.pool.acquire().await?, pid, 0.).await?;
    }
    for (step, kind) in ["discussions", "groups", "assignments"]
        .into_iter()
        .enumerate()
    {
        if let Some(R::Array(items)) = hash_get(errors, kind) {
            for item in items {
                let fields = hash(item)?;
                let Some(R::Int(id)) = hash_get(fields, "id") else {
                    return Err(JobError::new("Expected entity id"));
                };
                match kind {
                    "discussions" => {
                        let topic = topics::find_topic(env.pool, "Course", *cid, *id, true)
                            .await?
                            .ok_or_else(|| JobError::not_found("DiscussionTopic"))?;
                        let class = if topic.is_announcement() {
                            "Announcement"
                        } else {
                            "DiscussionTopic"
                        };
                        topics::soft_delete_topic(
                            env.pool,
                            *id,
                            "Course",
                            *cid,
                            class,
                            env.local,
                            env.now(),
                        )
                        .await?;
                    }
                    "groups" => {
                        groups::find_group(env.pool, *id)
                            .await?
                            .filter(|g| g.context_type == "Course" && g.context_id == *cid)
                            .ok_or_else(|| JobError::not_found("Group"))?;
                        let mut tx = env.pool.begin().await?;
                        groups::soft_delete_group(&mut tx, *id, env.now()).await?;
                        groups::touch_context(&mut tx, "Course", *cid, env.now()).await?;
                        tx.commit().await?;
                    }
                    _ => {
                        let details = hash_get(fields, "errors")
                            .ok_or_else(|| JobError::new("Missing assignment errors"))?;
                        convert_assignment(env, &course, *id, hash(details)?).await?;
                    }
                }
            }
        }
        if let Some(pid) = pid {
            db::set_progress_completion(
                &mut *env.pool.acquire().await?,
                pid,
                100. * (step + 1) as f64 / errors.len().max(1) as f64,
            )
            .await?;
        }
    }
    let data = db::horizon_validation_data(env.pool, *cid).await?;
    let remaining = validation_errors(*cid, &data, |_, _, _, _, _| ());
    if !course.horizon_course
        && remaining
            .iter()
            .all(|(kind, _)| matches!(*kind, "collaborations" | "outcomes"))
    {
        let flags = super::flag_env(env, course.root_account_id).await?;
        let account = canvas_db::feature_flags::ContextRef::Account(course.account_id);
        let ingest = match canvas_flags::Target::load(&flags, account).await? {
            Some(target) => {
                flags
                    .feature_enabled(&target, "horizon_course_setting")
                    .await?
            }
            None => false,
        };
        canvas_web_courses::routes::courses::activate_horizon(
            env.pool,
            &course,
            canvas_db::default_shard_id(env.pool).await?,
            ingest,
            env.now(),
        )
        .await
        .map_err(|e| JobError::new(e.0))?;
    }
    Ok(())
}
