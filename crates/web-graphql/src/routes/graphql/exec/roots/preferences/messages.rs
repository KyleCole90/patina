//! Remove the signed-in participant's copies, including generated messages
//! when no human message is left in the conversation.
use super::super::super::super::ops_w12_inbox;
use super::*;
use crate::routes::inbox::conversations;
use canvas_db::inbox_store;
use std::collections::HashMap;

pub(super) async fn delete(
    req: &GqlRequest,
    field: &Sel,
    input: &Value,
    payload: &mut Value,
) -> Result<(), Outcome> {
    let ctx = &req.call.ctx;
    let pool = ctx.app.db.default_pool();
    let mut texts = Vec::new();
    let mut ids = Vec::new();
    for value in input["ids"].as_array().into_iter().flatten() {
        let raw = helpers::id_text(value);
        let Some(text) = helpers::prepared_root_id(req, &raw, "ConversationMessage", &field.key)?
        else {
            ids.push(crate::api::find::NO_ROW);
            break;
        };
        ids.push(crate::api::find::where_id(&text).unwrap_or(crate::api::find::NO_ROW));
        texts.push(text);
    }
    if ops_w12_inbox::student_access_restricted(req)
        .await
        .map_err(Err)?
    {
        return Err(settings::failure(req, field, "Insufficient permissions"));
    }
    let messages: HashMap<_, _> = inbox_store::find_messages_by_ids(pool, &ids)
        .await
        .map_err(|e| Err(db_err(e)))?
        .into_iter()
        .map(|row| (row.id, row))
        .collect();
    if ids.iter().any(|id| !messages.contains_key(id)) {
        return Err(settings::failure(
            req,
            field,
            "Unable to find ConversationMessage",
        ));
    }
    let Some(first) = ids.first() else {
        crate::after_write::note_team("vice");
        return Err(Err(Fallback::raised(
            "NoMethodError",
            "undefined method 'conversation' for nil".into(),
        )));
    };
    let conversation_id = messages[first].conversation_id;
    if messages
        .values()
        .any(|row| row.conversation_id != conversation_id)
    {
        return Err(settings::failure(
            req,
            field,
            "All ConversationMessages must exist within the same Conversation",
        ));
    }
    let Some(conversation) =
        inbox_store::find_conversation(pool, conversation_id.unwrap_or(crate::api::find::NO_ROW))
            .await
            .map_err(|e| Err(db_err(e)))?
    else {
        return Err(Err(Fallback::raised(
            "NoMethodError",
            "undefined method 'id' for nil".into(),
        )));
    };
    let Some(cp) = inbox_store::find_participant(pool, req.user_id, conversation.id, true)
        .await
        .map_err(|e| Err(db_err(e)))?
    else {
        return Err(settings::failure(req, field, "Insufficient permissions"));
    };
    conversations::remove_selected_messages(
        pool,
        cp,
        conversation.private_hash.is_some(),
        &ids,
        ctx.domain_root_account.id,
        ctx.clock.now_naive(),
    )
    .await
    .map_err(Err)?;

    let mut entries = Vec::new();
    for id in ids {
        let mut roots: Vec<i64> = messages[&id]
            .root_account_ids
            .as_deref()
            .unwrap_or_default()
            .split(',')
            .filter_map(|root| root.parse().ok())
            .collect();
        roots.sort_unstable();
        for root in roots {
            entries.push((root, format!("conversation_message_{id}")));
        }
    }
    super::super::audit::log(
        req,
        "DeleteConversationMessages",
        &json!({"ids":texts}),
        &entries,
    )
    .await
    .map_err(Err)?;
    payload["conversationMessageIds"] = json!(texts);
    Ok(())
}
