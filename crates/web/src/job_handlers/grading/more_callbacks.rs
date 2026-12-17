//! Delayed callbacks for enrollment preferences, tags, folders and developer keys.
use super::{Call, Clock, Env, JobError, R};
use canvas_db::{accounts, confirmations_store as confirmations, dev_keys_store as keys};
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions};
use canvas_web_core::{
    Ctx,
    notifications_enrollment::{EnrollmentBroadcast, EnrollmentSave},
    routes::auth,
};
use chrono::NaiveDateTime;

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { class, id } = &call.receiver else {
        return Err(JobError::new("Expected callback receiver"));
    };
    let id = *id;
    match class.as_str() {
        "DeveloperKey" => invalidate(env, id).await,
        "Folder" => clear(env, id, &call.tag).await,
        _ => enrollment(env, id, &call.tag).await,
    }
}

async fn enrollment(env: &Env<'_>, id: i64, tag: &str) -> Result<(), JobError> {
    let pool = env.pool;
    let (user,course,root,state):(i64,i64,i64,String)=sqlx::query_as("SELECT e.user_id, e.course_id, c.root_account_id, e.workflow_state FROM enrollments e JOIN courses c ON c.id=e.course_id WHERE e.id=$1").bind(id).fetch_optional(pool).await?.ok_or_else(||JobError::not_found("Enrollment"))?;
    if tag.ends_with("#add_to_favorites") {
        canvas_db::enrollments_store::add_to_favorites(pool, user, course, root, env.now()).await?;
    } else if state == "invited" {
        let e = confirmations::invitation(pool, id, user)
            .await?
            .ok_or_else(|| JobError::not_found("Enrollment"))?;
        let user = confirmations::user(pool, user)
            .await?
            .ok_or_else(|| JobError::not_found("User"))?;
        let account = accounts::find(pool, root)
            .await?
            .ok_or_else(|| JobError::not_found("Account"))?;
        let ctx = Ctx::for_service(
            super::super::app(),
            Clock::Frozen(env.now().and_utc()),
            account,
        );
        let save = EnrollmentSave {
            user_id: user.id,
            user_registered: user.workflow_state == "registered",
            kind: &e.kind,
            self_enrolled: e.self_enrolled == Some(true),
            course_id: e.course_id,
            course_created: false,
            root_account_id: e.root,
            section_id: 0,
            new_record: false,
            was: Some(&e.state),
            state: &e.state,
            effective: &e.state,
            re_send: true,
        };
        let mut broadcast = EnrollmentBroadcast::default();
        broadcast
            .plan(&ctx, &save)
            .await
            .map_err(|e| JobError::new(e.0))?;
        broadcast
            .send(&ctx, id)
            .await
            .map_err(|e| JobError::new(e.0))?;
    }
    Ok(())
}

async fn invalidate(env: &Env<'_>, id: i64) -> Result<(), JobError> {
    let pool = env.pool;
    let key = keys::find(pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("DeveloperKey"))?;
    let default_key = canvas_db::settings::get(pool, "User-Generated_developer_key_id")
        .await?
        .and_then(|s| s.parse::<i64>().ok());
    let manual = default_key == Some(id) || key.name.as_deref() == Some("User-Generated");
    let mut tx = pool.begin().await?;
    for t in keys::active_tokens(&mut *tx, id).await? {
        let purpose = t
            .purpose
            .as_deref()
            .or_else(|| if manual { None } else { key.name.as_deref() });
        if !purpose.is_some_and(|p| (1..=255).contains(&p.chars().count())) {
            return Err(JobError::new("Validation failed: Purpose is invalid"));
        }
        if t.has_endpoints {
            let creds = auth::sns_credentials(super::super::app().test_mode)
                .map_err(|e| JobError::new(e.0))?;
            for ep in keys::notification_endpoints(pool, &[t.id]).await? {
                canvas_db::comm_channels_extra::soft_delete_notification_endpoint(
                    &mut *tx,
                    ep.id,
                    env.now(),
                )
                .await?;
                auth::delete_platform_endpoint(pool, &ep, creds.as_ref())
                    .await
                    .map_err(|e| JobError::new(e.0))?;
            }
        }
        keys::soft_delete_token(&mut *tx, t.id, purpose, env.now()).await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn clear(env: &Env<'_>, id: i64, tag: &str) -> Result<(), JobError> {
    let mut pending = vec![id];
    let now = env.now();
    let shard = canvas_db::default_shard_id(env.pool).await?;
    while let Some(id) = pending.pop() {
        let (context, course, lock, unlock): (
            String,
            i64,
            Option<NaiveDateTime>,
            Option<NaiveDateTime>,
        ) = sqlx::query_as(
            "SELECT context_type,context_id,lock_at,unlock_at FROM folders WHERE id=$1",
        )
        .bind(id)
        .fetch_optional(env.pool)
        .await?
        .ok_or_else(|| JobError::not_found("Folder"))?;
        if tag == "Folder#clear_active_users_cache" {
            if context == "Course" {
                sqlx::query("UPDATE users SET updated_at=$2 WHERE id IN (SELECT user_id FROM enrollments WHERE course_id=$1 AND workflow_state='active')").bind(course).bind(now).execute(env.pool).await?;
            }
            return Ok(());
        }
        let mut conn = env.pool.acquire().await?;
        let gid = shard * canvas_core::id::IDS_PER_SHARD + id;
        let queue = |method: &str, run_at| {
            let sender = if env.local {
                ruby::Sender::SelfObject
            } else {
                ruby::Sender::Bypass
            };
            let job = RubyJob::PerformableMethod(
                PerformableMethod::on_record("Folder", id, method).sender(sender),
            );
            let opts = RubyOptions {
                singleton: Some(format!("{method}_{gid}")),
                run_at,
                shard_id: ruby::shard_id_from_default(shard),
                ..Default::default()
            };
            (job, opts)
        };
        if env.local {
            sqlx::query(
                "UPDATE attachments SET updated_at=$2 WHERE folder_id=$1 AND file_state<>'deleted'",
            )
            .bind(id)
            .bind(now)
            .execute(&mut *conn)
            .await?;
            let children:Vec<i64>=sqlx::query_scalar("SELECT id FROM folders WHERE parent_folder_id=$1 AND workflow_state<>'deleted' ORDER BY id DESC").bind(id).fetch_all(&mut *conn).await?;
            pending.extend(children);
        } else {
            let (job, opts) = queue("clear_downstream_permissions", None);
            ruby::enqueue(&mut conn, &job, &opts, now)
                .await
                .map_err(|e| JobError::new(format!("{e:?}")))?;
        }
        if let Some(at) = [lock, unlock]
            .into_iter()
            .flatten()
            .filter(|t| *t > now && *t < now + chrono::TimeDelta::hours(1))
            .min()
        {
            for method in ["clear_permissions_cache", "clear_active_users_cache"] {
                let (job, opts) = queue(method, Some(at));
                ruby::enqueue(&mut conn, &job, &opts, now)
                    .await
                    .map_err(|e| JobError::new(format!("{e:?}")))?;
            }
        }
    }
    Ok(())
}
