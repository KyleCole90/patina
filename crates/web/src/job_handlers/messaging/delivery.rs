//! ConversationBatch#deliver. The message template has no conversation.
use super::{job_error, service_call};
use canvas_db::inbox_store::{self as store, ConversationBatchRow};
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::routes::inbox::{conversations, serialize};
use std::collections::HashSet;

pub(super) async fn deliver(env: &Env<'_>, id: i64, update_progress: bool) -> Result<(), JobError> {
    let batch: ConversationBatchRow =
        sqlx::query_as("SELECT * FROM conversation_batches WHERE id=$1")
            .bind(id)
            .fetch_optional(env.pool)
            .await?
            .ok_or_else(|| JobError::not_found("ConversationBatch"))?;
    let mut sent: Vec<_> = batch
        .conversation_message_ids
        .as_deref()
        .unwrap_or_default()
        .split(',')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    // Delivery failures are reflected on the batch, without retrying messages
    // already sent to earlier recipients.
    let state = match send(env, &batch, &mut sent, update_progress).await {
        Ok(()) => "sent",
        Err(e) => {
            tracing::warn!(batch_id=id,error=%e.message,"conversation delivery failed");
            "error"
        }
    };
    store::finish_conversation_batch(env.pool, id, state, &sent.join(","), env.now()).await?;
    Ok(())
}

async fn send(
    env: &Env<'_>,
    batch: &ConversationBatchRow,
    sent: &mut Vec<String>,
    update_progress: bool,
) -> Result<(), JobError> {
    let pool = env.pool;
    let template = store::find_messages_by_ids(pool, &[batch.root_conversation_message_id])
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| JobError::not_found("ConversationMessage"))?;
    let root = template
        .context_id
        .ok_or_else(|| JobError::not_found("Account"))?;
    let call = service_call(env, root).await?;
    let recipients = batch
        .recipient_ids
        .as_deref()
        .unwrap_or_default()
        .split(',')
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<i64>().unwrap_or(0))
        .collect::<Vec<_>>();
    let mut users = recipients.clone();
    users.push(batch.user_id);
    let found = store::users_by_ids(pool, &users)
        .await?
        .into_iter()
        .map(|u| u.id)
        .collect::<HashSet<_>>();
    if !found.contains(&batch.user_id) {
        return Err(JobError::not_found("User"));
    }
    let tags = serialize::parse_context_tags(batch.tags.as_deref());
    let parent_tag = match (batch.context_type.as_deref(), batch.context_id) {
        (Some("Group"), Some(id)) => store::find_group(pool, id)
            .await?
            .map(|g| format!("{}_{}", g.context_type.to_ascii_lowercase(), g.context_id)),
        _ => None,
    };
    let extras = conversations::MessageMediaExtras {
        attachment_ids: template
            .attachment_ids
            .as_deref()
            .unwrap_or_default()
            .split(',')
            .filter_map(|s| s.parse().ok())
            .collect(),
        attachment_ids_csv: template.attachment_ids,
        media_comment_id: template.media_comment_id,
        media_comment_type: template.media_comment_type,
        has_attachments: template.has_attachments.unwrap_or_default(),
        has_media_objects: template.has_media_objects.unwrap_or_default(),
        ..Default::default()
    };
    store::finish_conversation_batch(pool, batch.id, "sending", &sent.join(","), env.now()).await?;
    let mut cc_author = true;
    for chunk in recipients.chunks(25) {
        for &id in chunk {
            if !found.contains(&id) {
                return Err(JobError::not_found("User"));
            }
            let mut participants = vec![batch.user_id];
            if id != batch.user_id {
                participants.push(id);
            }
            let conversation = conversations::initiate_conversation(
                pool,
                &participants,
                batch.group != Some(true),
                batch.subject.as_deref(),
                batch.context_type.as_deref(),
                batch.context_id,
                batch.context_id.map(|_| root),
                parent_tag.as_deref(),
                env.now(),
            )
            .await
            .map_err(job_error)?;
            let message = conversations::add_message_cc(
                &call,
                pool,
                &conversation,
                batch.user_id,
                template.body.as_deref().unwrap_or_default(),
                template.generated.unwrap_or_default(),
                template.automated,
                root,
                template.forwarded_message_ids.as_deref(),
                &extras,
                &tags,
                false,
                None,
                cc_author,
                env.now(),
            )
            .await
            .map_err(job_error)?;
            cc_author = false;
            sent.push(message.id.to_string());
        }
        if update_progress {
            store::finish_conversation_batch(pool, batch.id, "sending", &sent.join(","), env.now())
                .await?;
        }
    }
    Ok(())
}
