//! `Api::V1::Conversation` JSON serializers, `AvatarHelper`, `CanvasTextHelper.truncate_text`,
//! `ConversationMessage::EventFormatter`, and `Conversation#replies_locked_for?`.

pub use canvas_web_core::routes::inbox::serialize::*;

use canvas_db::PgPool;
use canvas_db::inbox_store;
use canvas_db::inbox_store::{ConversationBatchRow, ConversationMessageRow, ConversationMessageWithTags, DeletedMessageRow};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};
use crate::api::{Call, Fallback, json::time};

pub fn msg_from_with_tags(m: &ConversationMessageWithTags) -> ConversationMessageRow {
    ConversationMessageRow {
        id: m.id,
        conversation_id: m.conversation_id,
        author_id: m.author_id,
        created_at: m.created_at,
        generated: m.generated,
        body: m.body.clone(),
        forwarded_message_ids: m.forwarded_message_ids.clone(),
        media_comment_id: m.media_comment_id.clone(),
        media_comment_type: m.media_comment_type.clone(),
        context_id: None,
        context_type: None,
        asset_id: None,
        asset_type: None,
        attachment_ids: m.attachment_ids.clone(),
        has_attachments: m.has_attachments,
        has_media_objects: m.has_media_objects,
        root_account_ids: m.root_account_ids.clone(),
        automated: false,
        inbox_settings_ooo_hash: None,
    }
}

/// `Api::V1::Conversation#deleted_conversation_json`.
pub async fn deleted_conversation_json(
    call: &Call,
    pool: &PgPool,
    viewer_id: i64,
    row: &DeletedMessageRow,
) -> Result<Value, Fallback> {
    let msg = ConversationMessageRow {
        id: row.message_id,
        conversation_id: row.conversation_id,
        author_id: row.author_id,
        created_at: row.created_at,
        generated: row.generated,
        body: row.body.clone(),
        forwarded_message_ids: row.forwarded_message_ids.clone(),
        media_comment_id: row.media_comment_id.clone(),
        media_comment_type: row.media_comment_type.clone(),
        context_id: None,
        context_type: None,
        asset_id: None,
        asset_type: None,
        attachment_ids: row.attachment_ids.clone(),
        has_attachments: row.has_attachments,
        has_media_objects: row.has_media_objects,
        root_account_ids: row.root_account_ids.clone(),
        automated: false,
        inbox_settings_ooo_hash: None,
    };
    let mut val = conversation_message_json(call, pool, viewer_id, &msg).await?;
    let obj = val.as_object_mut().expect("message object");
    obj.insert(
        "deleted_at".into(),
        row.deleted_at
            .map(|t| json!(time(t.and_utc())))
            .unwrap_or(Value::Null),
    );
    obj.insert("user_id".into(), json!(row.user_id));
    obj.insert("conversation_id".into(), json!(row.conversation_id));
    Ok(val)
}

/// `Api::V1::Conversation#conversation_batch_json`.
pub async fn conversation_batch_json(
    call: &Call,
    pool: &PgPool,
    viewer_id: i64,
    batch: &ConversationBatchRow,
    now: NaiveDateTime,
) -> Result<Value, Fallback> {
    let recipient_ids: Vec<i64> = batch
        .recipient_ids
        .as_deref()
        .unwrap_or("")
        .split(',')
        .filter_map(|s| s.trim().parse::<i64>().ok())
        .collect();
    let msg_ids: Vec<i64> = batch
        .conversation_message_ids
        .as_deref()
        .unwrap_or("")
        .split(',')
        .filter_map(|s| s.trim().parse::<i64>().ok())
        .collect();
    let rec_len = recipient_ids.len() as f64;
    let job_start_factor = 20.0 / (rec_len + 20.0);
    let completion: Value = match batch.workflow_state.as_str() {
        "sent" => json!(1),
        "created" => {
            let secs = (now - batch.created_at).num_seconds();
            let minutes = (secs as f64) / 60.0;
            json!(job_start_factor * (1.0 - (1.0 / 2.0f64.powf(minutes))))
        }
        _ => {
            let done = if rec_len > 0.0 {
                (msg_ids.len() as f64) / rec_len
            } else {
                0.0
            };
            json!(job_start_factor + (1.0 - job_start_factor) * done)
        }
    };
    let root_msg = inbox_store::find_messages_by_ids(pool, &[batch.root_conversation_message_id])
        .await?
        .pop()
        .ok_or(Fallback::NOT_FOUND)?;
    let msg_json = conversation_message_json(call, pool, viewer_id, &root_msg).await?;
    let tags: Vec<&str> = batch
        .tags
        .as_deref()
        .unwrap_or("")
        .split(',')
        .filter(|s| !s.is_empty())
        .collect();

    let mut obj = Map::new();
    obj.insert("id".into(), json!(batch.id));
    obj.insert("workflow_state".into(), json!(batch.workflow_state));
    obj.insert("completion".into(), completion);
    obj.insert("recipient_count".into(), json!(recipient_ids.len()));
    obj.insert("message".into(), msg_json);
    obj.insert("tags".into(), json!(tags));
    Ok(Value::Object(obj))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_like_canvas_text_helper() {
        assert_eq!(truncate_text("hello", 100), "hello");
        assert_eq!(truncate_text("This\ntext\nhere", 9), "This\nt...");
        assert_eq!(truncate_text("a".repeat(100).as_str(), 100).len(), 100);
        let t101 = truncate_text(&"a".repeat(101), 100);
        assert_eq!(t101.len(), 100);
        assert!(t101.ends_with("..."));
    }

    #[test]
    fn formats_sentences_like_activesupport() {
        assert_eq!(to_sentence(&["a".into()]), "a");
        assert_eq!(to_sentence(&["a".into(), "b".into()]), "a and b");
        assert_eq!(to_sentence(&["a".into(), "b".into(), "c".into()]), "a, b, and c");
    }
}
