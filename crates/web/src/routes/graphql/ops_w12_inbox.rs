//! Inbox mutations (`ui/features/inbox/graphql/Mutations.js`), Apollo documents
//! only: `CreateConversation` and `AddConversationMessage`.
//!
//! Rails runs the same `ConversationsHelper` code for these mutations as for
//! `ConversationsController#create` / `#add_message`, so the writes go through
//! the ported REST handlers with the mutation's arguments as their params,
//! and the GraphQL payload is built from the rows they wrote. Inputs where the
//! mutation and the controller differ fall back (`bulkMessage` goes through
//! `create_with`, as the mutation doesn't mark bulk messages `automated`
//! and goes async past `max_group_conversation_size`):
//! - no `contextCode` (the mutation's `Context cannot be blank` check),
//! - course contexts that could be soft concluded or recipients outside the
//!   course (the mutation's `validate_context`),
//! - group or differentiation tag recipients, attachments and media.

use std::collections::HashMap;
use std::sync::OnceLock;

use axum::body::to_bytes;
use axum::http::StatusCode;
use canvas_db::graphql_w12_inbox as idb;
use canvas_db::inbox_store::{self, ConversationRow, UserBrief};
use canvas_policy::facts::Settings;
use serde_json::{Map, Value, json};

use crate::api::{Call, Encoding, Fallback, Params};
use crate::routes::inbox::conversations as rest;
use crate::routes::inbox::serialize::replies_locked_for;

use super::doc::doc_hash;
use super::helpers::{data_response, encode_relay_id, parse_relay_or_legacy_id};
use super::ops_inbox_outcomes::{build_message_nodes, inbox_participant_json};
use super::{GqlRequest, Outcome};

const DOC_CREATE_CONVERSATION: &str = r#"
mutation CreateConversation($attachmentIds: [ID!], $body: String!, $bulkMessage: Boolean, $contextCode: String, $conversationId: ID, $groupConversation: Boolean, $mediaCommentId: ID, $mediaCommentType: String, $recipients: [String!]!, $subject: String, $tags: [String!]) {
  createConversation(
    input: {attachmentIds: $attachmentIds, body: $body, bulkMessage: $bulkMessage, contextCode: $contextCode, conversationId: $conversationId, groupConversation: $groupConversation, mediaCommentId: $mediaCommentId, mediaCommentType: $mediaCommentType, recipients: $recipients, subject: $subject, tags: $tags}
  ) {
    conversations {
      ...InboxConversationParticipant
      conversation {
        ...InboxConversation
        __typename
      }
      __typename
    }
    errors {
      ...Error
      __typename
    }
    __typename
  }
}

fragment Error on ValidationError {
  attribute
  message
  __typename
}

fragment InboxConversationParticipant on ConversationParticipant {
  _id
  id
  label
  user {
    ...InboxUser
    __typename
  }
  workflowState
  __typename
}

fragment InboxUser on User {
  _id
  id
  avatarUrl
  pronouns
  name
  shortName
  __typename
}

fragment InboxConversation on Conversation {
  _id
  id
  contextId
  contextType
  contextName
  contextAssetString
  subject
  canReply
  isPrivate
  conversationParticipantsConnection {
    nodes {
      ...InboxConversationParticipant
      __typename
    }
    __typename
  }
  __typename
}
"#;

const DOC_ADD_MESSAGE: &str = r#"
mutation AddConversationMessage($attachmentIds: [ID!], $body: String!, $conversationId: ID!, $includedMessages: [ID!], $mediaCommentId: ID, $mediaCommentType: String, $contextCode: String, $recipients: [String!]!) {
  addConversationMessage(
    input: {attachmentIds: $attachmentIds, body: $body, conversationId: $conversationId, includedMessages: $includedMessages, mediaCommentId: $mediaCommentId, mediaCommentType: $mediaCommentType, contextCode: $contextCode, recipients: $recipients}
  ) {
    conversationMessage {
      ...InboxConversationMessage
      __typename
    }
    errors {
      ...Error
      __typename
    }
    __typename
  }
}

fragment Error on ValidationError {
  attribute
  message
  __typename
}

fragment InboxConversationMessage on ConversationMessage {
  _id
  id
  createdAt
  body
  attachments {
    ...InboxAttachment
    __typename
  }
  author {
    ...InboxUser
    __typename
  }
  mediaComment {
    ...InboxMediaComment
    __typename
  }
  recipients {
    ...InboxUser
    __typename
  }
  __typename
}

fragment InboxAttachment on File {
  _id
  displayName
  id
  mimeClass
  url
  thumbnailUrl
  __typename
}

fragment InboxUser on User {
  _id
  id
  avatarUrl
  pronouns
  name
  shortName
  __typename
}

fragment InboxMediaComment on MediaObject {
  _id
  id
  title
  canAddCaptions
  mediaSources {
    ...InboxMediaSource
    __typename
  }
  mediaTracks {
    ...InboxMediaTrack
    __typename
  }
  __typename
}

fragment InboxMediaSource on MediaSource {
  type: contentType
  src: url
  height
  width
  bitrate
  __typename
}

fragment InboxMediaTrack on MediaTrack {
  _id
  content
  locale
  kind
  __typename
}
"#;

const DOC_DELETE_CONVERSATIONS: &str = r#"
mutation DeleteConversations($ids: [ID!]!) {
  deleteConversations(input: {ids: $ids}) {
    conversationIds
    errors {
      message
      __typename
    }
    __typename
  }
}
"#;

struct Hashes {
    create: String,
    add: String,
    delete: String,
}

fn hashes() -> &'static Hashes {
    static H: OnceLock<Hashes> = OnceLock::new();
    H.get_or_init(|| Hashes {
        create: doc_hash(DOC_CREATE_CONVERSATION),
        add: doc_hash(DOC_ADD_MESSAGE),
        delete: doc_hash(DOC_DELETE_CONVERSATIONS),
    })
}

pub async fn dispatch(req: &GqlRequest) -> Option<Outcome> {
    let h = hashes();
    let dh = req.doc_hash.as_str();
    match req.op_name.as_str() {
        "CreateConversation" if dh == h.create => Some(create_conversation(req).await),
        "AddConversationMessage" if dh == h.add => Some(add_message(req).await),
        "DeleteConversations" if dh == h.delete => Some(delete_conversations(req).await),
        _ => None,
    }
}

fn db_err<E>(_: E) -> Fallback {
    Fallback("graphql: inbox mutation db error")
}

fn str_list(v: Option<&Value>) -> Result<Vec<String>, Fallback> {
    match v {
        None | Some(Value::Null) => Ok(vec![]),
        Some(Value::Array(items)) => items
            .iter()
            .map(|i| match i {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .collect::<Option<_>>()
            .ok_or(Fallback("graphql: inbox mutation bad list")),
        Some(_) => Err(Fallback("graphql: inbox mutation bad list")),
    }
}

fn opt_string(v: Option<&Value>) -> Result<Option<String>, Fallback> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(Fallback("graphql: inbox mutation bad string")),
    }
}

fn truthy(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::Bool(true)))
}

/// Runs a ported REST handler with `params` as its request parameters.
pub(super) async fn rest_json<F, Fut>(req: &GqlRequest, params: Map<String, Value>, handler: F) -> Result<Value, Fallback>
where
    F: FnOnce(Call) -> Fut,
    Fut: std::future::Future<Output = Outcome>,
{
    let call = Call {
        ctx: req.call.ctx.clone(),
        params: Params::from_query("").with_json(params),
        enc: Encoding::default(),
        origin: req.call.origin.clone(),
    };
    let resp = handler(call).await?;
    if !matches!(resp.status(), StatusCode::OK | StatusCode::CREATED | StatusCode::ACCEPTED) {
        return Err(Fallback("graphql: inbox mutation validation error"));
    }
    let bytes = to_bytes(resp.into_body(), 16 * 1024 * 1024)
        .await
        .map_err(|_| Fallback("graphql: inbox mutation body"))?;
    serde_json::from_slice(&bytes).map_err(|_| Fallback("graphql: inbox mutation body"))
}

/// The mutation's `validate_context` for course contexts, conservatively: a
/// course that nothing can conclude, and recipients all enrolled in it.
async fn check_course_context(
    req: &GqlRequest,
    course_id: i64,
    user_ids: &[i64],
) -> Result<(), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    if !idb::course_cannot_conclude(pool, course_id).await.map_err(db_err)? {
        return Err(Fallback("graphql: CreateConversation concludable course"));
    }
    if !user_ids.is_empty() {
        let n = idb::enrolled_user_count(pool, course_id, user_ids).await.map_err(db_err)?;
        if n as usize != user_ids.len() {
            return Err(Fallback("graphql: CreateConversation recipients outside course"));
        }
    }
    Ok(())
}

struct Render {
    root: inbox_store::AccountBrief,
    can_add_pronouns: bool,
}

async fn render_ctx(req: &GqlRequest) -> Result<Render, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let root = inbox_store::find_account(pool, req.call.ctx.domain_root_account.id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback("graphql: inbox root account"))?;
    let can_add_pronouns = Settings::parse(root.settings.as_deref()).truthy("can_add_pronouns");
    Ok(Render { root, can_add_pronouns })
}

/// `InboxConversationParticipant` with its `conversation { ...InboxConversation }`.
async fn participant_with_conversation(
    req: &GqlRequest,
    r: &Render,
    cp: &idb::ParticipantRow,
    conv: &ConversationRow,
    fresh_single: bool,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let origin = &req.call.origin;
    let mut parts = idb::conversation_participants(pool, conv.id).await.map_err(db_err)?;
    // Rails loads the participants unordered; it bulk-inserted them in user
    // id order, so that is the order its rows come back in.
    parts.sort_by_key(|p| p.user_id);
    if fresh_single {
        // `Conversation.initiate` + `add_message` hand back the participants
        // loaded at creation: user id order, still "read" (the recipients'
        // unread update is an update_all).
        for p in &mut parts {
            p.workflow_state = "read".into();
        }
    }
    let mut uids: Vec<i64> = parts.iter().map(|p| p.user_id).collect();
    uids.sort_unstable();
    uids.dedup();
    let users: HashMap<i64, UserBrief> = inbox_store::users_by_ids(pool, &uids)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|u| (u.id, u))
        .collect();
    let audience: Vec<i64> = uids.iter().copied().filter(|&u| u != req.user_id).collect();
    let locked = replies_locked_for(&req.call, pool, conv, req.user_id, &audience, &uids).await?;
    let mut nodes = Vec::with_capacity(parts.len());
    for p in &parts {
        nodes.push(inbox_participant_json(
            p.id,
            p.label.as_deref(),
            &p.workflow_state,
            users.get(&p.user_id),
            origin,
            &r.root,
            r.can_add_pronouns,
            true,
        )?);
    }
    let (context_name, asset) = match (conv.context_type.as_deref(), conv.context_id) {
        (Some(ct), Some(cid)) => (
            idb::context_name(pool, ct, cid).await.map_err(db_err)?,
            Some(format!("{}_{}", ct.to_ascii_lowercase(), cid)),
        ),
        _ => (None, None),
    };
    let conversation = json!({
        "_id": conv.id.to_string(),
        "id": encode_relay_id("Conversation", conv.id),
        "contextId": conv.context_id.map(|v| v.to_string()),
        "contextType": conv.context_type,
        "contextName": context_name,
        "contextAssetString": asset,
        "subject": conv.subject,
        "canReply": !locked,
        "isPrivate": conv.private_hash.is_some(),
        "conversationParticipantsConnection": {
            "nodes": nodes,
            "__typename": "ConversationParticipantConnection",
        },
        "__typename": "Conversation",
    });
    let mut out = match inbox_participant_json(
        cp.id,
        cp.label.as_deref(),
        &cp.workflow_state,
        users.get(&cp.user_id),
        origin,
        &r.root,
        r.can_add_pronouns,
        true,
    )? {
        Value::Object(m) => m,
        _ => return Err(Fallback("graphql: inbox participant json")),
    };
    // graphql-ruby keeps the fragment's `__typename` at its first position.
    out.insert("conversation".into(), conversation);
    Ok(Value::Object(out))
}

// ---- CreateConversation ----

async fn create_conversation(req: &GqlRequest) -> Outcome {
    let v = &req.variables;
    let pool = req.call.ctx.app.db.default_pool();
    if !str_list(v.get("attachmentIds"))?.is_empty()
        || !matches!(v.get("mediaCommentId"), None | Some(Value::Null))
    {
        return Err(Fallback("graphql: CreateConversation attachments or media"));
    }
    let body = opt_string(v.get("body"))?.ok_or(Fallback("graphql: CreateConversation body"))?;
    let recipients = str_list(v.get("recipients"))?;
    let Some(context_code) = opt_string(v.get("contextCode"))?.filter(|s| !s.is_empty()) else {
        return Err(Fallback("graphql: CreateConversation blank context"));
    };
    let course_id = context_code.strip_prefix("course_").and_then(|s| s.parse::<i64>().ok());
    if !(context_code.starts_with("account_") || context_code.starts_with("group_") || course_id.is_some()) {
        return Err(Fallback("graphql: CreateConversation context code"));
    }
    let mut user_ids: Vec<i64> = Vec::new();
    for r in &recipients {
        if let Ok(id) = r.parse::<i64>() {
            if !user_ids.contains(&id) {
                user_ids.push(id);
            }
            continue;
        }
        // `course_N` / `course_N_<role>` of the context course only.
        let same_course = course_id.is_some_and(|cid| {
            let p = format!("course_{cid}");
            r == &p || r.strip_prefix(&format!("{p}_")).is_some_and(|role| {
                matches!(role, "students" | "teachers" | "tas" | "observers")
            })
        });
        if !same_course {
            return Err(Fallback("graphql: CreateConversation context recipients"));
        }
    }
    if let Some(cid) = course_id {
        check_course_context(req, cid, &user_ids).await?;
    }
    let group = truthy(v.get("groupConversation"));
    let has_context_recipients = user_ids.len() != recipients.len();
    if !group && has_context_recipients {
        return Err(Fallback("graphql: CreateConversation private context recipients"));
    }
    let bulk = truthy(v.get("bulkMessage"));
    // `batch_private_messages || batch_group_messages`
    let batch = (!group && user_ids.len() > 1) || (group && bulk);
    if !group && !batch {
        // `Conversation.initiate` reuses an existing private conversation.
        if let Some(&other) = user_ids.first() {
            if idb::private_conversation_exists(pool, req.user_id, other).await.map_err(db_err)? {
                return Err(Fallback("graphql: CreateConversation existing private conversation"));
            }
        }
    }

    let mut params = Map::new();
    params.insert("recipients".into(), json!(recipients));
    params.insert("body".into(), Value::String(body));
    params.insert("context_code".into(), Value::String(context_code));
    if let Some(s) = opt_string(v.get("subject"))? {
        params.insert("subject".into(), Value::String(s));
    }
    if group {
        params.insert("group_conversation".into(), Value::String("true".into()));
    }
    if bulk {
        params.insert("bulk_message".into(), Value::String("true".into()));
    }
    let tags = str_list(v.get("tags"))?;
    if !tags.is_empty() {
        params.insert("tags".into(), json!(tags));
    }
    match v.get("conversationId") {
        None | Some(Value::Null) => {}
        Some(Value::String(s)) => {
            let id = parse_relay_or_legacy_id(s, "Conversation")
                .map_err(|_| Fallback("graphql: CreateConversation conversation id"))?;
            params.insert("from_conversation_id".into(), Value::String(id.to_string()));
        }
        Some(_) => return Err(Fallback("graphql: CreateConversation conversation id")),
    }

    let out = rest_json(req, params, |call| rest::create_with(call, None, true)).await?;
    let conv_ids: Vec<i64> = out
        .as_array()
        .ok_or(Fallback("graphql: CreateConversation rest body"))?
        .iter()
        .map(|c| c.get("id").and_then(Value::as_i64))
        .collect::<Option<_>>()
        .ok_or(Fallback("graphql: CreateConversation rest body"))?;
    // An async batch (202, `[]`) has no conversations yet: Rails returns
    // `conversations: []`.
    // `ConversationParticipant.where(id: batch.conversations)
    //    .order(visible_last_authored_at: :desc, last_message_at: :desc, id: :desc)`;
    // a single conversation is the one participant.
    let cps = idb::my_participants(pool, req.user_id, &conv_ids).await.map_err(db_err)?;
    let convs: HashMap<i64, ConversationRow> = inbox_store::find_conversations(pool, &conv_ids)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|c| (c.id, c))
        .collect();
    let r = render_ctx(req).await?;
    let mut nodes = Vec::with_capacity(cps.len());
    for cp in &cps {
        let conv = convs
            .get(&cp.conversation_id)
            .ok_or(Fallback("graphql: CreateConversation conversation missing"))?;
        nodes.push(participant_with_conversation(req, &r, cp, conv, !batch).await?);
    }
    let mut payload = Map::new();
    payload.insert("conversations".into(), Value::Array(nodes));
    payload.insert("errors".into(), Value::Null);
    payload.insert("__typename".into(), Value::String("CreateConversationPayload".into()));
    let mut data = Map::new();
    data.insert("createConversation".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

// ---- AddConversationMessage ----

async fn add_message(req: &GqlRequest) -> Outcome {
    let v = &req.variables;
    let pool = req.call.ctx.app.db.default_pool();
    if !str_list(v.get("attachmentIds"))?.is_empty()
        || !matches!(v.get("mediaCommentId"), None | Some(Value::Null))
    {
        return Err(Fallback("graphql: AddConversationMessage attachments or media"));
    }
    let conv_id = match v.get("conversationId") {
        Some(Value::String(s)) => parse_relay_or_legacy_id(s, "Conversation")
            .map_err(|_| Fallback("graphql: AddConversationMessage conversation id"))?,
        _ => return Err(Fallback("graphql: AddConversationMessage conversation id")),
    };
    let body = opt_string(v.get("body"))?.ok_or(Fallback("graphql: AddConversationMessage body"))?;
    let conv = inbox_store::find_conversation(pool, conv_id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback("graphql: AddConversationMessage not found"))?;
    // `input[:context_code] || conversation.conversation.context&.asset_string`
    let context_code = match opt_string(v.get("contextCode"))? {
        Some(c) => Some(c),
        None => match (conv.context_type.as_deref(), conv.context_id) {
            (Some(ct), Some(cid)) => Some(format!("{}_{}", ct.to_ascii_lowercase(), cid)),
            _ => None,
        },
    };

    let mut params = Map::new();
    params.insert("recipients".into(), json!(str_list(v.get("recipients"))?));
    params.insert("body".into(), Value::String(body));
    if let Some(c) = context_code {
        params.insert("context_code".into(), Value::String(c));
    }
    match v.get("includedMessages") {
        None | Some(Value::Null) => {}
        Some(_) => {
            let ids: Vec<String> = str_list(v.get("includedMessages"))?
                .iter()
                .map(|s| {
                    parse_relay_or_legacy_id(s, "ConversationMessage")
                        .map(|id| id.to_string())
                        .map_err(|_| Fallback("graphql: AddConversationMessage message id"))
                })
                .collect::<Result<_, _>>()?;
            params.insert("included_messages".into(), json!(ids));
        }
    }

    let out = rest_json(req, params, |call| rest::add_message(call, conv_id.to_string(), None)).await?;
    let msg_id = out
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|m| m.first())
        .and_then(|m| m.get("id"))
        .and_then(Value::as_i64)
        .ok_or(Fallback("graphql: AddConversationMessage rest body"))?;
    let row = idb::message_row(pool, msg_id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback("graphql: AddConversationMessage message missing"))?;
    let r = render_ctx(req).await?;
    let node = build_message_nodes(req, pool, &[&row], &r.root, r.can_add_pronouns, true)
        .await?
        .into_iter()
        .next()
        .ok_or(Fallback("graphql: AddConversationMessage message node"))?;
    let mut payload = Map::new();
    payload.insert("conversationMessage".into(), node);
    payload.insert("errors".into(), Value::Null);
    payload.insert("__typename".into(), Value::String("AddConversationMessagePayload".into()));
    let mut data = Map::new();
    data.insert("addConversationMessage".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

// ---- DeleteConversations ----

/// `Mutations::DeleteConversations`: `remove_messages(:all)` on the caller's
/// participant row of each conversation (any ids that would error fall back).
async fn delete_conversations(req: &GqlRequest) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let ids: Vec<i64> = match req.variables.get("ids") {
        Some(Value::Array(a)) if !a.is_empty() => a
            .iter()
            .map(|v| match v {
                Value::String(s) => parse_relay_or_legacy_id(s, "Conversation").ok(),
                Value::Number(n) => n.as_i64(),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .ok_or(Fallback("graphql: DeleteConversations bad id"))?,
        _ => return Err(Fallback("graphql: DeleteConversations ids")),
    };
    if ids.iter().enumerate().any(|(i, id)| ids[..i].contains(id)) {
        return Err(Fallback("graphql: DeleteConversations duplicate ids"));
    }
    if idb::feature_flag_row_exists(pool, "restrict_student_access").await.map_err(db_err)? {
        return Err(Fallback("graphql: DeleteConversations restrict_student_access"));
    }
    let mut cps = Vec::with_capacity(ids.len());
    for &id in &ids {
        if inbox_store::find_conversation(pool, id).await.map_err(db_err)?.is_none() {
            return Err(Fallback("graphql: DeleteConversations not found"));
        }
        let cp = inbox_store::find_participant(pool, req.user_id, id, true)
            .await
            .map_err(db_err)?
            .ok_or(Fallback("graphql: DeleteConversations not a participant"))?;
        rest::check_regenerate_supported(
            pool,
            id,
            req.user_id,
            req.call.ctx.domain_root_account.id,
        )
        .await?;
        cps.push(cp);
    }
    for cp in cps {
        let conv_id = cp.conversation_id;
        rest::remove_all_messages(pool, cp, now).await?;
        rest::regenerate_stream_item(pool, conv_id, now).await?;
    }
    let body = json!({
        "conversationIds": ids.iter().map(|i| i.to_string()).collect::<Vec<_>>(),
        "errors": null,
        "__typename": "DeleteConversationsPayload",
    });
    let mut data = Map::new();
    data.insert("deleteConversations".into(), body);
    Ok(req.call.json(data_response(data)))
}
