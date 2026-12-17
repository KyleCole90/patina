//! Scheduled wiki and discussion callbacks re-read the saved publish dates.
use super::{Call, Clock, Env, JobError, R};
use canvas_db::{accounts, discussions_store, pages_store};
use canvas_web_core::{Ctx, api, routes::discussions};
use chrono::TimeDelta;

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let pool = env.pool;
    let R::ActiveRecord { class, id } = &call.receiver else {
        return Err(JobError::new("Expected content record"));
    };
    let now = env.now();
    if call.method == "refresh_subtopics" {
        let plan = discussions::plan_subtopics(pool, *id, None, None).await?;
        discussions_store::refresh_subtopics(pool, *id, &plan, now).await?;
        return Ok(());
    }
    if class == "Announcement" && call.method != "update_based_on_date" {
        return announcement(env, *id, &call.method).await;
    }
    if call.method == "update_materialized_view" {
        return materialize(env, *id).await;
    }
    if call.method == "update_based_on_date" {
        let topic = discussions_store::topics_by_ids(pool, &[*id])
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| JobError::not_found(class))?;
        if topic.workflow_state != "post_delayed" || topic.delayed_post_at.is_some_and(|t| t > now.into())
        {
            return Ok(());
        }
        let root = accounts::find(pool, topic.root_account_id)
            .await?
            .ok_or_else(|| JobError::not_found("Account"))?;
        let service = api::Call {
            ctx: Ctx::for_service(super::super::app(), Clock::Frozen(now.and_utc()), root),
            params: Default::default(),
            enc: Default::default(),
            origin: "http://localhost".into(),
        };
        let mut tx = pool.begin().await?;
        let rows=sqlx::query("UPDATE discussion_topics SET workflow_state='active',posted_at=$2,last_reply_at=$2,updated_at=$2 WHERE id=$1 AND workflow_state='post_delayed' AND (delayed_post_at IS NULL OR delayed_post_at<=$2)").bind(id).bind(now).execute(&mut *tx).await?;
        if rows.rows_affected() == 0 {
            return Ok(());
        }
        let update = match topic.context_type.as_str() {
            "Course" => "UPDATE courses SET updated_at=$2 WHERE id=$1",
            "Group" => "UPDATE groups SET updated_at=$2 WHERE id=$1",
            _ => return Err(JobError::new("Invalid delayed topic context")),
        };
        sqlx::query(update)
            .bind(topic.context_id)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return canvas_web_discussions::routes::discussions::finish_delayed_post(&service, &topic)
            .await
            .map_err(|e| JobError::new(e.0));
    }
    let wiki: i64 = sqlx::query_scalar("SELECT wiki_id FROM wiki_pages WHERE id=$1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| JobError::not_found(class))?;
    let page = pages_store::find_page_by_id(pool, wiki, *id, true)
        .await?
        .ok_or_else(|| JobError::not_found(class))?;
    if page.workflow_state == "active"
        || page
            .publish_at
            .is_none_or(|at| at > (now + TimeDelta::seconds(15)).into())
    {
        return Ok(());
    }
    let root_id = page
        .root_account_id
        .ok_or_else(|| JobError::not_found("Account"))?;
    let root = accounts::find(pool, root_id)
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    let service = api::Call {
        ctx: Ctx::for_service(super::super::app(), Clock::Frozen(now.and_utc()), root),
        params: Default::default(),
        enc: Default::default(),
        origin: "http://localhost".into(),
    };
    canvas_web_modules::routes::modules::publish_scheduled(&service, &page, root_id)
        .await
        .map_err(|e| JobError::new(e.0))
}
async fn announcement(env: &Env<'_>, id: i64, method: &str) -> Result<(), JobError> {
    use discussions::{ResolvedContext, topic_stream};
    let pool = env.pool;
    let topic = discussions_store::topics_by_ids(pool, &[id])
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| JobError::not_found("Announcement"))?;
    if topic.context_type != "Course" {
        return Ok(());
    }
    let course = topic.context_id;
    let c = canvas_db::serializer_rows::courses(pool, &[course])
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| JobError::not_found("Course"))?;
    let ctx = ResolvedContext::Course(c);
    let now = env.now();
    if method != "create_observer_alerts" {
        let sections = if topic.is_section_specific {
            Some(discussions_store::topic_section_visibility_ids(pool, id).await?)
        } else {
            None
        };
        let users = canvas_web_discussions::routes::discussions::announcement_participant_ids(
            pool,
            &ctx,
            sections.as_deref(),
            now,
        )
        .await
        .map_err(|e| JobError::new(e.0))?;
        discussions_store::sync_announcement_participants(
            pool,
            id,
            topic.root_account_id,
            &users,
            method == "sync_participants_with_visibility",
            now,
        )
        .await?;
        return Ok(());
    }
    let published = canvas_db::graphql_discussions::find_topic(pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("Announcement"))?;
    let visible = topic_stream::participants_with_visibility(pool, &ctx, &published, now)
        .await
        .map_err(|e| JobError::new(e.0))?;
    let code = discussions_store::course_code(pool, course)
        .await?
        .unwrap_or_default();
    let title = format!(
        "Course announcement: \"{}\" in {code}",
        topic.title.as_deref().unwrap_or_default()
    );
    sqlx::query("INSERT INTO observer_alerts (observer_alert_threshold_id,context_type,context_id,alert_type,workflow_state,action_date,title,created_at,updated_at,user_id,observer_id)
        SELECT t.id,'DiscussionTopic',$2,'course_announcement','unread',$3,$4,$5,$5,e.associated_user_id,e.user_id
        FROM enrollments e JOIN LATERAL (SELECT id FROM observer_alert_thresholds WHERE observer_id=e.user_id AND user_id=e.associated_user_id AND alert_type='course_announcement' ORDER BY id LIMIT 1) t ON true
        WHERE e.course_id=$1 AND e.type='ObserverEnrollment' AND e.workflow_state='active' AND e.associated_user_id=ANY($6) ORDER BY e.id")
        .bind(course).bind(id).bind(topic.updated_at).bind(title).bind(now).bind(&visible).execute(pool).await?;
    Ok(())
}
async fn materialize(env: &Env<'_>, id: i64) -> Result<(), JobError> {
    let pool = env.pool;
    let topic = discussions_store::topics_by_ids(pool, &[id])
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| JobError::not_found("DiscussionTopic"))?;
    let root = accounts::find(pool, topic.root_account_id)
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    let started = env.now();
    let service = api::Call {
        ctx: Ctx::for_service(super::super::app(), Clock::Frozen(started.and_utc()), root),
        params: Default::default(),
        enc: Default::default(),
        origin: "https://placeholder.invalid".into(),
    };
    let (json, users, ids) =
        canvas_web_discussions::routes::discussions::serialize_materialized_entries(
            &service, &topic,
        )
        .await
        .map_err(|e| JobError::new(e.0))?;
    let dump = |v: Vec<R>| (!v.is_empty()).then(|| canvas_core::yaml::encode_ruby(&R::Array(v)));
    let participants = dump(
        users
            .into_iter()
            .map(|u| u.map(R::Int).unwrap_or(R::Nil))
            .collect(),
    );
    let entries = dump(ids.into_iter().map(R::Int).collect());
    sqlx::query("UPDATE discussion_topic_materialized_views SET json_structure=$2,participants_array=$3,entry_ids_array=$4,updated_at=$5,generation_started_at=$6 WHERE discussion_topic_id=$1").bind(id).bind(json).bind(participants).bind(entries).bind(env.now()).bind(started).execute(pool).await?;
    Ok(())
}
