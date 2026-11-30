//! `media_objects#create_media_object` (`POST /api/v1/media_objects`) for a
//! new media object in the caller's own user context.

use axum::extract::{Request, State};
use axum::response::Response;
use serde_json::json;

use crate::AppState;
use crate::api::{self, Call, Fallback};
use crate::routes::auth::crypto::canvas_slug;

pub(super) async fn create(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, create_action).await
}

async fn create_action(call: Call) -> Result<Response, Fallback> {
    let Some(login) = call.ctx.login.as_ref() else {
        return Err(Fallback("media_objects create without a login"));
    };
    if login.real.is_some() {
        return Err(Fallback("media_objects create masquerading"));
    }
    let me = login.user.id;
    // `Context.find_by_asset_string` + `authorized_action(@context, @current_user, :read)`
    if call.params.get("context_code") != Some(&format!("user_{me}")) {
        return Err(Fallback("media_objects create other context"));
    }
    let (Some(media_id), Some(media_type), Some(title)) =
        (call.params.get("id"), call.params.get("type"), call.params.get("title"))
    else {
        return Err(Fallback("media_objects create missing id, type or title"));
    };
    if media_id.is_empty() || media_type.is_empty() || title.trim().is_empty() || title.chars().count() > 255 {
        return Err(Fallback("media_objects create blank or long values"));
    }
    if call.params.has("user_entered_title") || call.params.has("viewer_restrictions") {
        return Err(Fallback("media_objects create user title or viewer restrictions"));
    }
    let pool = call.ctx.app.db.default_pool();
    if canvas_db::public_feeds_rows::media_object_blocked(pool, me, media_id).await? {
        return Err(Fallback("media_objects create existing object, attachment or folder"));
    }
    let root_id = call.ctx.domain_root_account.id;
    let env = crate::routes::graphql::flag_env(&call).await?;
    let target = canvas_flags::Target::account(&env, root_id).await?;
    let rolling = env.feature_enabled(&target, "rce_asr_captioning_improvements").await?;
    let now = call.ctx.clock.now_naive();
    let uuid = canvas_slug(None, 40);
    let restrictions = json!({ "show_rolling_transcript": rolling });
    let (id, attachment_id) = canvas_db::public_feeds_rows::create_user_media_object(
        pool,
        &canvas_db::public_feeds_rows::NewMediaObject {
            user_id: me,
            root_account_id: root_id,
            media_id,
            media_type,
            title,
            attachment_uuid: &uuid,
            viewer_restrictions: &restrictions.to_string(),
            now,
        },
    )
    .await?;
    // `after_create :retrieve_details_later`
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        canvas_jobs::ruby::PerformableMethod::on_record("MediaObject", id, "retrieve_details_ensure_codecs")
            .sender(canvas_jobs::ruby::Sender::SelfObject),
    );
    let default_shard_id = canvas_db::default_shard_id(pool).await?;
    let opts = canvas_jobs::ruby::RubyOptions {
        max_attempts: 1,
        shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard_id),
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(|_| Fallback("media_objects create retrieve_details job"))?;
    let ts = crate::routes::auth::fmt_time(now);
    Ok(call.json(json!({
        "media_object": {
            "id": id,
            "user_id": me,
            "context_id": me,
            "context_type": "User",
            "workflow_state": "active",
            "user_type": null,
            "title": title,
            "user_entered_title": null,
            "media_id": media_id,
            "media_type": media_type,
            "duration": null,
            "max_size": null,
            "root_account_id": root_id,
            "data": {},
            "created_at": ts,
            "updated_at": ts,
            "attachment_id": attachment_id,
            "total_size": null,
            "old_media_id": null,
            "auto_caption_status": null,
            "auto_caption_media_id": null,
            "viewer_restrictions": restrictions,
            "uuid": uuid,
        },
        "embedded_iframe_url": format!("{}/media_attachments_iframe/{attachment_id}", call.origin),
    })))
}
