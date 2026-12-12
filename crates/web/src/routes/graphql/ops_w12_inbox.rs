//! Inbox mutations (`ui/features/inbox/graphql/Mutations.js`), Apollo documents
//! only: `CreateConversation`, `AddConversationMessage`, `DeleteConversations`.
//!
//! Rails runs the same `ConversationsHelper` code for these mutations as for
//! `ConversationsController#create` / `#add_message`, so the writes go through
//! the ported REST handlers with the mutation's arguments as their params,
//! and the GraphQL payload is built from the rows they wrote.

use super::raised::db_err;
use std::collections::HashMap;
use std::sync::OnceLock;

use axum::body::to_bytes;
use axum::http::StatusCode;
use canvas_db::graphql_rows as grows;
use canvas_db::graphql_w12_inbox as idb;
use canvas_db::inbox_store::{self, ConversationRow, UserBrief};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use crate::after_write::RubyError;
use crate::api::{Call, Encoding, Fallback, Params};
use crate::policy_flags::PolicyFlags;
use crate::routes::inbox::address_book::{AddressBook, parse_context_recipient, partition_recipients};
use crate::routes::inbox::conversations as rest;
use crate::routes::inbox::serialize::replies_locked_for;

use super::doc::doc_hash;
use super::helpers::{Prepared, data_response, encode_relay_id, prepare_relay_or_legacy_id};
use super::variables::required_variable;
use super::{GqlRequest, Outcome, flag_env};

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

/// Registers this module's documents with `doc::doc_hash`.
pub(super) fn warm() {
    hashes();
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

/// An `[ID!]` or `[String!]` variable, already coerced.
fn str_list(v: Option<&Value>) -> Vec<String> {
    super::helpers::list_items(v)
        .iter()
        .map(super::helpers::id_text)
        .collect()
}

/// A `String` variable, already coerced.
fn opt_string(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::to_string)
}

fn truthy(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::Bool(true)))
}

pub(super) enum RestResult {
    Ok(Value),
    Err { status: StatusCode, body: Value },
}

/// Runs a ported REST handler with `params` as its request parameters,
/// returning `RestResult::Err` on non-2xx instead of falling back.
pub(super) async fn rest_call<F, Fut>(req: &GqlRequest, params: Map<String, Value>, handler: F) -> Result<RestResult, Fallback>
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
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 16 * 1024 * 1024)
        .await
        .map_err(|_| Fallback::AFTER_WRITE)?;
    let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if matches!(status, StatusCode::OK | StatusCode::CREATED | StatusCode::ACCEPTED) {
        Ok(RestResult::Ok(body))
    } else {
        Ok(RestResult::Err { status, body })
    }
}

/// Extracts `(attribute, message)` from a REST conversation error JSON body.
fn extract_rest_error(body: &Value) -> (String, String) {
    if let Some(msg) = body.get("message").and_then(Value::as_str) {
        return ("message".into(), msg.to_string());
    }
    if let Some(errs) = body.get("errors").and_then(Value::as_array) {
        if let Some(first) = errs.first() {
            let attr = first
                .get("attribute")
                .and_then(Value::as_str)
                .unwrap_or("message")
                .to_string();
            let msg = first
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Invalid request")
                .to_string();
            return (attr, msg);
        }
    }
    if let Some(obj) = body.get("errors").and_then(Value::as_object) {
        if let Some((attr, list)) = obj.iter().next() {
            if let Some(msg) = list
                .as_array()
                .and_then(|a| a.first())
                .and_then(|e| e.get("message").and_then(Value::as_str))
            {
                return (attr.clone(), msg.to_string());
            }
        }
    }
    ("message".into(), "Invalid request".into())
}

/// `Course#soft_concluded_course_for_user?` including `user_has_active_section?`.
async fn course_concluded_for_user(req: &GqlRequest, course_id: i64) -> Result<Option<bool>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let Some(c) = idb::course_conclusion(pool, course_id).await.map_err(db_err)? else {
        return Ok(None);
    };
    if c.workflow_state == "completed" {
        return Ok(Some(true));
    }
    let types = idb::active_enrollment_types(pool, course_id, req.user_id)
        .await
        .map_err(db_err)?;
    if types.is_empty() {
        return Ok(Some(soft_concluded(pool, &c, None, now).await?));
    }
    for t in &types {
        if !soft_concluded(pool, &c, Some(t), now).await? {
            return Ok(Some(false));
        }
    }
    // `user_has_active_section?`: any visible section that is not concluded.
    let course_concluded = soft_concluded(pool, &c, None, now).await?;
    let all_sections = idb::course_section_dates(pool, course_id).await.map_err(db_err)?;
    let vis = grows::section_visibilities(pool, course_id, req.user_id)
        .await
        .map_err(db_err)?;
    let (has_rr, has_adm) = {
        let scope = GroupScope {
            users: vec![UserId(req.user_id)],
            courses: vec![CourseId(course_id)],
            ..Default::default()
        };
        let facts = load_groups(pool, &scope).await.map_err(db_err)?;
        let env = flag_env(&req.call).await?;
        let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
        flags
            .settle(&env, |f| {
                let p = Policy::new(&facts, f, now);
                let Some(cf) = facts.courses.get(&CourseId(course_id)) else {
                    return (false, false);
                };
                let u = Some(UserId(req.user_id));
                let rr = p.grants(cf, u, "read_roster");
                let adm = [
                    "read_as_admin",
                    "view_all_grades",
                    "manage_grades",
                    "manage_students",
                    "allow_course_admin_actions",
                ]
                .iter()
                .any(|r| p.grants(cf, u, r));
                (rr, adm)
            })
            .await
            .map_err(db_err)?
    };
    let limited = !vis.is_empty() && vis.iter().all(|v| v.limit_privileges_to_course_section);
    let is_restricted = !(has_rr || has_adm);
    let is_sections = !is_restricted && limited && has_adm;
    let all_stu_obs = !vis.is_empty()
        && vis.iter().all(|v| {
            matches!(
                v.enrollment_type.as_str(),
                "StudentEnrollment" | "StudentViewEnrollment" | "ObserverEnrollment"
            )
        });
    let restricted_sids: Option<Vec<i64>> = if is_restricted || is_sections || all_stu_obs {
        Some(vis.iter().map(|v| v.course_section_id).collect())
    } else {
        None
    };
    let has_active_sec = all_sections.iter().any(|&(sid, end_at, restrict)| {
        if let Some(ref allowed) = restricted_sids {
            if !allowed.contains(&sid) {
                return false;
            }
        }
        // `CourseSection#concluded?`: if restrict_enrollments_to_section_dates && end_at,
        // concluded iff end_at < now; else falls back to course.soft_concluded?.
        let sec_concluded = if restrict && end_at.is_some() {
            end_at.unwrap() < now
        } else {
            course_concluded
        };
        !sec_concluded
    });
    Ok(Some(!has_active_sec))
}

/// `Course#soft_concluded?(enrollment_type)`.
async fn soft_concluded(
    pool: &canvas_db::PgPool,
    c: &idb::CourseConclusion,
    enrollment_type: Option<&str>,
    now: chrono::NaiveDateTime,
) -> Result<bool, Fallback> {
    if let (Some(end), Some(true)) = (c.conclude_at, c.restrict_enrollments_to_course_dates) {
        return Ok(end < now);
    }
    let mut end = None;
    if let (Some(t), Some(term)) = (enrollment_type, c.enrollment_term_id) {
        if let Some(o) = idb::term_override_end_at(pool, term, t).await.map_err(db_err)? {
            end = o;
        }
    }
    Ok(end.or(c.term_end_at).is_some_and(|e| e < now))
}

/// `validate_context(context, recipients)` for a course context: returns
/// `Some((attribute, message))` on validation error.
async fn check_course_context(
    req: &GqlRequest,
    course_id: i64,
    context_code: &str,
    user_ids: &[i64],
) -> Result<Option<(&'static str, String)>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let (can_send, _) = super::ops_reads::course_rights_pair(req, course_id, "send_messages", "read").await?;
    if !can_send {
        if idb::recipient_missing_right(pool, course_id, req.user_id, user_ids)
            .await
            .map_err(db_err)?
        {
            let name = idb::context_name(pool, "Course", course_id)
                .await
                .map_err(db_err)?
                .unwrap_or_default();
            return Ok(Some((
                "permissions",
                format!("Unable to send messages to users in {name}"),
            )));
        }
        if !idb::has_course_membership(pool, course_id, req.user_id)
            .await
            .map_err(db_err)?
        {
            return Ok(Some((
                "context_code",
                format!("No context found for the following context code: {context_code}"),
            )));
        }
    }
    match course_concluded_for_user(req, course_id).await? {
        None => {
            return Ok(Some((
                "context_code",
                format!("No context found for the following context code: {context_code}"),
            )));
        }
        Some(true) => {
            return Ok(Some((
                "message",
                "Course concluded, unable to send messages".to_string(),
            )));
        }
        Some(false) => {}
    }
    if !user_ids.is_empty() {
        let n = idb::enrolled_user_count(pool, course_id, user_ids)
            .await
            .map_err(db_err)?;
        if n as usize != user_ids.len() {
            return Ok(Some(("message", "Invalid recipients".to_string())));
        }
    }
    Ok(None)
}

fn create_validation_error(req: &GqlRequest, attribute: &str, message: &str) -> Outcome {
    let mut err = Map::new();
    err.insert("attribute".into(), Value::String(attribute.into()));
    err.insert("message".into(), Value::String(message.into()));
    err.insert("__typename".into(), Value::String("ValidationError".into()));
    let mut payload = Map::new();
    payload.insert("conversations".into(), Value::Null);
    payload.insert("errors".into(), Value::Array(vec![Value::Object(err)]));
    payload.insert("__typename".into(), Value::String("CreateConversationPayload".into()));
    let mut data = Map::new();
    data.insert("createConversation".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

fn add_validation_error(req: &GqlRequest, attribute: &str, message: &str) -> Outcome {
    let mut err = Map::new();
    err.insert("attribute".into(), Value::String(attribute.into()));
    err.insert("message".into(), Value::String(message.into()));
    err.insert("__typename".into(), Value::String("ValidationError".into()));
    let mut payload = Map::new();
    payload.insert("conversationMessage".into(), Value::Null);
    payload.insert("errors".into(), Value::Array(vec![Value::Object(err)]));
    payload.insert("__typename".into(), Value::String("AddConversationMessagePayload".into()));
    let mut data = Map::new();
    data.insert("addConversationMessage".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

struct Render {
    root: inbox_store::AccountBrief,
    can_add_pronouns: bool,
    avatars_allowed: bool,
    avatar_setting: String,
}

async fn render_ctx(req: &GqlRequest) -> Result<Render, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let root = inbox_store::find_account(pool, req.call.ctx.domain_root_account.id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback::NOT_FOUND)?;
    let parsed_settings = Settings::parse(root.settings.as_deref());
    let can_add_pronouns = parsed_settings.truthy("can_add_pronouns");
    let avatars_allowed = root
        .allowed_services
        .as_deref()
        .is_some_and(|s| s.split(',').any(|p| p.trim() == "avatars"));
    let avatar_setting = root
        .settings
        .as_deref()
        .and_then(|s| canvas_core::yaml::decode(s).ok())
        .and_then(|v| {
            v.get("avatars")
                .and_then(canvas_core::yaml::Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| "enabled".to_string());
    Ok(Render {
        root,
        can_add_pronouns,
        avatars_allowed,
        avatar_setting,
    })
}

/// Renders an `InboxUser` using `ops_people::resolve_avatar_url` (`use_fallback: false`),
/// supporting custom attachment/external and gravatar avatars without falling back.
async fn inbox_user_json_resolved(
    req: &GqlRequest,
    u: &UserBrief,
    r: &Render,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let email = if u.avatar_image_source.as_deref() == Some("gravatar") {
        canvas_db::graphql_people::primary_emails_for_users(pool, &[u.id])
            .await
            .map_err(db_err)?
            .remove(&u.id)
    } else {
        None
    };
    let file_assoc = if matches!(
        u.avatar_image_source.as_deref(),
        Some("attachment" | "external")
    ) {
        let env = flag_env(&req.call).await?;
        let target = canvas_flags::Target::account(&env, r.root.id)
            .await
            .map_err(db_err)?;
        env.feature_enabled(&target, "file_association_access")
            .await
            .unwrap_or(false)
    } else {
        false
    };
    let avatar_url = super::ops_people::resolve_avatar_url(
        req,
        u.id,
        u.avatar_image_url.as_deref(),
        u.avatar_image_source.as_deref(),
        u.avatar_state.as_deref(),
        r.avatars_allowed,
        &r.avatar_setting,
        false,
        email.as_deref(),
        file_assoc,
    )
    .await?;
    let pronouns = if r.can_add_pronouns {
        u.pronouns
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| Value::String(s.to_string()))
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let short_name = u
        .short_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(u.name.as_deref())
        .map(|s| Value::String(s.to_string()))
        .unwrap_or(Value::Null);
    Ok(json!({
        "_id": u.id.to_string(),
        "id": encode_relay_id("User", u.id),
        "avatarUrl": avatar_url,
        "pronouns": pronouns,
        "name": u.name,
        "shortName": short_name,
        "__typename": "User",
    }))
}

async fn inbox_participant_json_resolved(
    req: &GqlRequest,
    cp_id: i64,
    label: Option<&str>,
    workflow_state: &str,
    user: Option<&UserBrief>,
    r: &Render,
) -> Result<Value, Fallback> {
    let user_val = match user {
        Some(u) => inbox_user_json_resolved(req, u, r).await?,
        None => Value::Null,
    };
    Ok(json!({
        "_id": cp_id.to_string(),
        "id": encode_relay_id("ConversationParticipant", cp_id),
        "label": label,
        "user": user_val,
        "workflowState": workflow_state,
        "__typename": "ConversationParticipant",
    }))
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
    let mut parts = idb::conversation_participants(pool, conv.id).await.map_err(db_err)?;
    parts.sort_by_key(|p| p.user_id);
    if fresh_single {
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
        nodes.push(
            inbox_participant_json_resolved(
                req,
                p.id,
                p.label.as_deref(),
                &p.workflow_state,
                users.get(&p.user_id),
                r,
            )
            .await?,
        );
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
    let Value::Object(mut out) = inbox_participant_json_resolved(
        req,
        cp.id,
        cp.label.as_deref(),
        &cp.workflow_state,
        users.get(&cp.user_id),
        r,
    )
    .await?
    else {
        unreachable!("inbox_participant_json_resolved builds an object")
    };
    out.insert("conversation".into(), conversation);
    Ok(Value::Object(out))
}

/// Checks `@current_user.associated_root_accounts.first.try(:grants_right?, @current_user, session, :read_roster)`.
async fn can_blank_context(req: &GqlRequest) -> Result<bool, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(root_aid) = idb::first_associated_root_account(pool, req.user_id)
        .await
        .map_err(db_err)?
    else {
        return Ok(false);
    };
    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        accounts: vec![AccountId(root_aid)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope).await.map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            facts
                .accounts
                .get(&AccountId(root_aid))
                .is_some_and(|a| p.grants(a, Some(UserId(req.user_id)), "read_roster"))
        })
        .await
        .map_err(db_err)
}

/// Prepares an `[ID!]` list argument with `relay_or_legacy_ids_prepare_func(ty)`.
/// An explicit JSON `null` invokes Ruby's `nil.map` -> 500 `NoMethodError`.
fn prepare_id_list(
    req: &GqlRequest,
    val: Option<&Value>,
    ty: &str,
    field: &str,
) -> Result<Option<Vec<String>>, Outcome> {
    match val {
        None => Ok(None),
        Some(Value::Null) => Err(Err(Fallback::after_write(RubyError {
            class: "NoMethodError",
            message: "undefined method 'map' for nil".into(),
        }))),
        Some(_) => {
            let mut ids = Vec::new();
            for s in str_list(val) {
                match prepare_relay_or_legacy_id(&s, ty) {
                    Prepared::Id(t) => ids.push(t),
                    Prepared::WrongType => return Err(Err(super::helpers::prepared_list_error())),
                    Prepared::InvalidInput => {
                        return Err(super::helpers::path_invalid_input(req, &[field], &s));
                    }
                }
            }
            Ok(Some(ids))
        }
    }
}

pub(super) fn kaltura_has_partner(settings_yaml: Option<&str>) -> bool {
    let Some(s) = settings_yaml else { return false };
    let Ok(canvas_core::yaml::Value::Hash(pairs)) = canvas_core::yaml::decode(s) else {
        return false;
    };
    let has = |k: &str| {
        pairs.iter().any(|(pk, pv)| {
            matches!(pk, canvas_core::yaml::Value::Str(s) | canvas_core::yaml::Value::Symbol(s) if s == k)
                && !matches!(pv, canvas_core::yaml::Value::Nil | canvas_core::yaml::Value::Bool(false))
        })
    };
    has("partner_id") && has("subpartner_id")
}

/// The InboxAttachment fragment is shared by reads and AddConversationMessage.
pub(super) async fn message_attachments(
    req: &GqlRequest,
    message_id: i64,
    root_id: i64,
    apollo: bool,
) -> Result<Vec<Value>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let atts = idb::message_attachments(pool, message_id).await.map_err(db_err)?;
    let origin = &req.call.origin;
    let mut att_vals = Vec::with_capacity(atts.len());
    if !atts.is_empty() {
        let env = flag_env(&req.call).await?;
        let target = canvas_flags::Target::account(&env, root_id).await.map_err(db_err)?;
        let use_loc = env
            .feature_enabled(&target, "file_association_access_conversation")
            .await
            .unwrap_or(false)
            || env
                .feature_enabled(&target, "file_association_access")
                .await
                .unwrap_or(false);
        let no_verifier = env
            .feature_enabled(&target, "disable_adding_uuid_verifier_in_api")
            .await
            .unwrap_or(false);
        let in_app = req
            .call
            .ctx
            .login
            .as_ref()
            .is_some_and(|l| matches!(l.source, crate::Source::Session));
        let include_verifier = in_app && !no_verifier;
        let loc = if use_loc {
            Some(format!("conversation_message_{}", message_id))
        } else {
            None
        };
        let now = req.call.ctx.clock.now_naive();
        for att in &atts {
            let blocked = att.locked == Some(true)
                || att.file_state.as_deref() == Some("locked")
                || att.unlock_at.is_some_and(|u| u > now)
                || att.lock_at.is_some_and(|l| l < now);
            let url = if blocked {
                Value::Null
            } else {
                let mut params: Vec<(&str, String)> = vec![("download_frd", "1".into())];
                if let Some(ref l) = loc {
                    params.push(("location", l.clone()));
                }
                if include_verifier {
                    if let Some(ref u) = att.uuid {
                        params.push(("verifier", u.clone()));
                    }
                }
                params.sort_by(|a, b| a.0.cmp(b.0));
                let qs = params
                    .into_iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join("&");
                Value::String(format!("{origin}/files/{}/download?{qs}", att.id))
            };
            let thumb_url = if !blocked && att.thumbnail_id.is_some() {
                let tid = att.thumbnail_id.unwrap();
                let mut u = if use_loc {
                    format!("{origin}/images/thumbnails/{tid}")
                } else {
                    format!("{origin}/images/thumbnails/{tid}/{}", att.uuid.as_deref().unwrap_or(""))
                };
                if let Some(ref l) = loc {
                    u.push_str(&format!("?location={l}"));
                }
                Value::String(u)
            } else {
                Value::Null
            };
            let mut value = json!({
                "_id": att.id.to_string(),
                "displayName": att.display_name.clone().or_else(|| att.filename.clone()),
                "id": encode_relay_id("File", att.id),
                "mimeClass": canvas_serializers::attachment::mime_class(att.content_type.as_deref()),
                "url": url,
                "thumbnailUrl": thumb_url,
            });
            if apollo {
                value["__typename"] = json!("File");
            }
            att_vals.push(value);
        }
    }
    Ok(att_vals)
}

/// Renders the `InboxConversationMessage` payload for `AddConversationMessage`,
/// supporting `attachments` (`File`) and unconfigured-Kaltura `mediaComment` errors.
async fn render_added_message(
    req: &GqlRequest,
    m: &canvas_db::graphql_inbox_outcomes::VisibleConversationMessageRow,
    r: &Render,
) -> Result<Value, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    if m.media_comment_id.as_deref().is_some_and(|s| !s.is_empty()) {
        // Kaltura is checked before the write; reaching here means Kaltura is
        // unconfigured, so `MediaObject#media_sources` raises `NoMethodError`.
        return Err(Fallback::after_write(RubyError {
            class: "NoMethodError",
            message: "undefined method '[]' for nil".into(),
        }));
    }
    let cmp_rows = canvas_db::graphql_inbox_outcomes::message_participant_user_ids(pool, &[m.id])
        .await
        .map_err(db_err)?;
    let mut cmps: Vec<i64> = cmp_rows.into_iter().map(|(_, uid)| uid).collect();
    let mut user_ids = cmps.clone();
    if let Some(aid) = m.author_id {
        user_ids.push(aid);
    }
    user_ids.sort_unstable();
    user_ids.dedup();
    let users: HashMap<i64, UserBrief> = inbox_store::users_by_ids(pool, &user_ids)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|u| (u.id, u))
        .collect();
    let att_vals = message_attachments(req, m.id, r.root.id, true).await?;
    let author_v = match m.author_id.and_then(|aid| users.get(&aid)) {
        Some(u) => inbox_user_json_resolved(req, u, r).await?,
        None => Value::Null,
    };
    let mut recip_vals = Vec::new();
    if cmps.len() == 1 {
        if let Some(u) = users.get(&cmps[0]) {
            recip_vals.push(inbox_user_json_resolved(req, u, r).await?);
        }
    } else {
        cmps.retain(|&uid| uid != req.user_id);
        for uid in cmps {
            if let Some(u) = users.get(&uid) {
                recip_vals.push(inbox_user_json_resolved(req, u, r).await?);
            }
        }
    }
    let mut mm = Map::new();
    mm.insert("_id".into(), Value::String(m.id.to_string()));
    mm.insert("id".into(), Value::String(encode_relay_id("ConversationMessage", m.id)));
    mm.insert("createdAt".into(), super::helpers::opt_iso8601(m.created_at));
    mm.insert("body".into(), Value::String(m.body.clone().unwrap_or_default()));
    mm.insert("attachments".into(), Value::Array(att_vals));
    mm.insert("author".into(), author_v);
    mm.insert("mediaComment".into(), Value::Null);
    mm.insert("recipients".into(), Value::Array(recip_vals));
    mm.insert("__typename".into(), Value::String("ConversationMessage".into()));
    Ok(Value::Object(mm))
}

// ---- CreateConversation ----

async fn create_conversation(req: &GqlRequest) -> Outcome {
    let v = &req.variables;
    let pool = req.call.ctx.app.db.default_pool();
    let attachment_ids = match prepare_id_list(req, v.get("attachmentIds"), "Attachment", "createConversation") {
        Ok(ids) => ids,
        Err(out) => return out,
    };
    let media_comment_id = v
        .get("mediaCommentId")
        .filter(|m| !m.is_null())
        .map(super::helpers::id_text);
    let media_comment_type = opt_string(v.get("mediaCommentType"));
    let Some(body) = opt_string(v.get("body")) else {
        return required_variable(req, "body");
    };
    let recipients = str_list(v.get("recipients"));
    let raw_context_code = opt_string(v.get("contextCode")).filter(|s| !s.is_empty());
    let group = truthy(v.get("groupConversation"));
    let bulk = truthy(v.get("bulkMessage"));

    let mut wrong_type_conv_id = false;
    let conversation_id = match v.get("conversationId").filter(|c| !c.is_null()) {
        None => None,
        Some(c) => {
            let raw = super::helpers::id_text(c);
            match prepare_relay_or_legacy_id(&raw, "Conversation") {
                Prepared::Id(t) => Some(t),
                Prepared::WrongType => {
                    wrong_type_conv_id = true;
                    None
                }
                Prepared::InvalidInput => {
                    return super::helpers::path_invalid_input(req, &["createConversation"], &raw);
                }
            }
        }
    };

    // Check `AddressBook.valid_context?(context_code)` -> `AddressBook.load_context(context_code)`
    // which calls `Course.find`/`Group.find`/`CourseSection.find` (RecordNotFound -> "not found").
    let mut parsed_ctx_kind: Option<(&'static str, i64)> = None;
    if let Some(ref cc) = raw_context_code {
        if let Some(p) = parse_context_recipient(cc) {
            match p.kind.as_str() {
                "course" => {
                    if inbox_store::find_course(pool, p.id).await.map_err(db_err)?.is_none() {
                        return super::helpers::root_field_error(req, "createConversation", "not found");
                    }
                    parsed_ctx_kind = Some(("Course", p.id));
                }
                "group" | "differentiation_tag" => {
                    if inbox_store::find_group(pool, p.id).await.map_err(db_err)?.is_none() {
                        return super::helpers::root_field_error(req, "createConversation", "not found");
                    }
                    parsed_ctx_kind = Some(("Group", p.id));
                }
                "section" => {
                    if inbox_store::find_section(pool, p.id).await.map_err(db_err)?.is_none() {
                        return super::helpers::root_field_error(req, "createConversation", "not found");
                    }
                    parsed_ctx_kind = Some(("CourseSection", p.id));
                }
                _ => {}
            }
        } else if let Some(aid) = cc.strip_prefix("account_").and_then(|s| s.parse::<i64>().ok()) {
            if inbox_store::find_account(pool, aid).await.map_err(db_err)?.is_some() {
                parsed_ctx_kind = Some(("Account", aid));
            }
        }
    }

    // Wrong-type `conversationId` (`GraphQL::ExecutionError` passed to `known_users` and `Conversation.find`):
    // - When `context` is nil (no `AddressBook` context) and `strict_checks` is on and any
    //   available recipient is unknown (not self, no shared course/group), `load_messageable_users`
    //   calls `options[:conversation_id].to_i` -> 500 `NoMethodError` (`vice`).
    // - Otherwise `Conversation.find(conversation_id)` raises `RecordNotFound` -> `"not found"`.
    if wrong_type_conv_id {
        let has_ab_ctx = matches!(parsed_ctx_kind, Some(("Course" | "Group" | "CourseSection", _)));
        if !has_ab_ctx {
            let site_admin = crate::site_admin::id(&req.call.ctx).await?;
            let (raw_uids, _) = partition_recipients(&recipients);
            let avail = idb::available_user_ids(pool, &raw_uids).await.map_err(db_err)?;
            let others: Vec<i64> = avail.into_iter().filter(|&u| u != req.user_id).collect();
            if !others.is_empty() {
                let mut ab = AddressBook::load(&req.call, req.user_id, &[], &[]).await?;
                let known = match rest::normalize_recipients(
                    &req.call,
                    pool,
                    &mut ab,
                    req.user_id,
                    &others.iter().map(i64::to_string).collect::<Vec<_>>(),
                    None,
                    None,
                    false,
                    false,
                    site_admin,
                )
                .await?
                {
                    Ok(u) => u,
                    Err(_) => vec![],
                };
                let known_ids: Vec<i64> = known.iter().map(|u| u.id).collect();
                if others.iter().any(|id| !known_ids.contains(id)) {
                    crate::after_write::note_team("vice");
                    return Err(Fallback::after_write(RubyError {
                        class: "NoMethodError",
                        message: "undefined method 'to_i' for an instance of GraphQL::ExecutionError"
                            .into(),
                    }));
                }
            }
        }
        return super::helpers::root_field_error(req, "createConversation", "not found");
    }

    // `get_recipients`: normalize recipients first (runs before `validate_context` and blank-context check).
    let site_admin = crate::site_admin::id(&req.call.ctx).await?;
    let mut ab = AddressBook::load(&req.call, req.user_id, &[], &[]).await?;
    let normalized = match rest::normalize_recipients(
        &req.call,
        pool,
        &mut ab,
        req.user_id,
        &recipients,
        raw_context_code.as_deref(),
        conversation_id.as_deref(),
        group,
        bulk,
        site_admin,
    )
    .await?
    {
        Ok(users) => users,
        Err(resp) => {
            let status = resp.status();
            let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap_or_default();
            let err_body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            if status == StatusCode::NOT_FOUND {
                return super::helpers::root_field_error(req, "createConversation", "not found");
            }
            let (attr, msg) = extract_rest_error(&err_body);
            if msg == "ConversationsHelper::InvalidContextError" {
                let cc = raw_context_code.as_deref().unwrap_or("");
                return create_validation_error(
                    req,
                    "context_code",
                    &format!("No context found for the following context code: {cc}"),
                );
            }
            return create_validation_error(req, &attr, &msg);
        }
    };
    if normalized.is_empty() {
        return create_validation_error(req, "message", "Invalid recipients");
    }
    let norm_ids: Vec<i64> = normalized.iter().map(|u| u.id).collect();

    // `validate_context(context, recipients)` + blank-context check
    match parsed_ctx_kind {
        Some(("Course", cid)) => {
            if let Some((attr, msg)) =
                check_course_context(req, cid, raw_context_code.as_deref().unwrap_or(""), &norm_ids)
                    .await?
            {
                return create_validation_error(req, attr, &msg);
            }
        }
        Some(("Group", gid)) => {
            let is_mem = idb::has_group_membership(pool, gid, req.user_id)
                .await
                .map_err(db_err)?;
            if !is_mem {
                let scope = GroupScope {
                    users: vec![UserId(req.user_id)],
                    groups: vec![gid],
                    ..Default::default()
                };
                let facts = load_groups(pool, &scope).await.map_err(db_err)?;
                let env = flag_env(&req.call).await?;
                let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
                let now = req.call.ctx.clock.now_naive();
                let can_send = flags
                    .settle(&env, |f| {
                        let p = Policy::new(&facts, f, now);
                        facts
                            .group_facts
                            .groups
                            .get(&gid)
                            .is_some_and(|g| p.grants(g, Some(UserId(req.user_id)), "send_messages"))
                    })
                    .await
                    .map_err(db_err)?;
                if !can_send {
                    let cc = raw_context_code.as_deref().unwrap_or("");
                    return create_validation_error(
                        req,
                        "context_code",
                        &format!("No context found for the following context code: {cc}"),
                    );
                }
            }
        }
        Some(("Account", aid)) => {
            let scope = GroupScope {
                users: vec![UserId(req.user_id)],
                accounts: vec![AccountId(aid)],
                ..Default::default()
            };
            let facts = load_groups(pool, &scope).await.map_err(db_err)?;
            let env = flag_env(&req.call).await?;
            let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
            let now = req.call.ctx.clock.now_naive();
            let valid = flags
                .settle(&env, |f| {
                    let p = Policy::new(&facts, f, now);
                    facts.accounts.get(&AccountId(aid)).is_some_and(|a| {
                        a.parent.is_none() && p.grants(a, Some(UserId(req.user_id)), "read_roster")
                    })
                })
                .await
                .map_err(db_err)?;
            if !valid {
                let cc = raw_context_code.as_deref().unwrap_or("");
                return create_validation_error(
                    req,
                    "context_code",
                    &format!("No context found for the following context code: {cc}"),
                );
            }
        }
        _ => {
            // `context.blank?` (also covers unrecognized context codes like `"foo_1"`)
            if !can_blank_context(req).await? {
                return create_validation_error(req, "context_code", "Context cannot be blank");
            }
        }
    }

    // `batch_private_messages || batch_group_messages`
    let batch = (!group && norm_ids.len() > 1) || (group && bulk);
    let existed_private = if !group && !batch {
        match norm_ids.first() {
            Some(&other) => idb::private_conversation_exists(pool, req.user_id, other)
                .await
                .map_err(db_err)?,
            None => false,
        }
    } else {
        false
    };

    let mut params = Map::new();
    params.insert("recipients".into(), json!(recipients));
    params.insert("body".into(), Value::String(body));
    if let Some(cc) = raw_context_code.filter(|_| parsed_ctx_kind.is_some()) {
        params.insert("context_code".into(), Value::String(cc));
    }
    if let Some(s) = opt_string(v.get("subject")) {
        params.insert("subject".into(), Value::String(s));
    }
    if group {
        params.insert("group_conversation".into(), Value::String("true".into()));
    }
    if bulk {
        params.insert("bulk_message".into(), Value::String("true".into()));
    }
    let tags = str_list(v.get("tags"));
    if !tags.is_empty() {
        params.insert("tags".into(), json!(tags));
    }
    if let Some(id) = conversation_id {
        params.insert("from_conversation_id".into(), Value::String(id));
    }
    if let Some(aids) = attachment_ids.filter(|a| !a.is_empty()) {
        params.insert("attachment_ids".into(), json!(aids));
    }
    if let Some(mcid) = media_comment_id {
        params.insert("media_comment_id".into(), Value::String(mcid));
    }
    if let Some(mct) = media_comment_type {
        params.insert("media_comment_type".into(), Value::String(mct));
    }

    let out = match rest_call(req, params, |call| rest::create_with(call, None, true)).await? {
        RestResult::Ok(v) => v,
        RestResult::Err { status, body } => {
            if status == StatusCode::NOT_FOUND {
                return super::helpers::root_field_error(req, "createConversation", "not found")
                    .map_err(Fallback::after_write);
            }
            let (attr, msg) = extract_rest_error(&body);
            return create_validation_error(req, &attr, &msg);
        }
    };
    let conv_ids: Vec<i64> = out
        .as_array()
        .ok_or(Fallback::AFTER_WRITE)?
        .iter()
        .map(|c| c.get("id").and_then(Value::as_i64))
        .collect::<Option<_>>()
        .ok_or(Fallback::AFTER_WRITE)?;
    let cps = idb::my_participants(pool, req.user_id, &conv_ids).await.map_err(db_err)?;
    let convs: HashMap<i64, ConversationRow> = inbox_store::find_conversations(pool, &conv_ids)
        .await
        .map_err(db_err)?
        .into_iter()
        .map(|c| (c.id, c))
        .collect();
    let r = render_ctx(req)
        .await
        .map_err(Fallback::after_write)?;
    let mut nodes = Vec::with_capacity(cps.len());
    for cp in &cps {
        let conv = convs.get(&cp.conversation_id).ok_or(Fallback::AFTER_WRITE)?;
        nodes.push(
            participant_with_conversation(req, &r, cp, conv, !batch && !existed_private)
                .await
                .map_err(Fallback::after_write)?,
        );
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
    let attachment_ids = match prepare_id_list(req, v.get("attachmentIds"), "Attachment", "addConversationMessage") {
        Ok(ids) => ids,
        Err(out) => return out,
    };
    let media_comment_id = v
        .get("mediaCommentId")
        .filter(|m| !m.is_null())
        .map(super::helpers::id_text);
    let media_comment_type = opt_string(v.get("mediaCommentType"));
    let conv_text = match v.get("conversationId") {
        Some(Value::String(s)) => match prepare_relay_or_legacy_id(s, "Conversation") {
            Prepared::Id(t) => Some(t),
            Prepared::WrongType => None,
            Prepared::InvalidInput => {
                return super::helpers::path_invalid_input(req, &["addConversationMessage"], s);
            }
        },
        _ => return required_variable(req, "conversationId"),
    };
    let included = match prepare_id_list(req, v.get("includedMessages"), "ConversationMessage", "addConversationMessage") {
        Ok(ids) => ids,
        Err(out) => return out,
    };
    let Some(body) = opt_string(v.get("body")) else {
        return required_variable(req, "body");
    };
    let cp = match conv_text.as_deref().and_then(crate::api::find::where_id) {
        Some(id) => inbox_store::find_participant(pool, req.user_id, id, true)
            .await
            .map_err(db_err)?,
        None => None,
    };
    let Some(cp) = cp else {
        return super::helpers::root_field_error(req, "addConversationMessage", "not found");
    };
    let conv_id = cp.conversation_id;
    let Some(conv) = inbox_store::find_conversation(pool, conv_id).await.map_err(db_err)? else {
        return super::helpers::root_field_error(req, "addConversationMessage", "not found");
    };
    let context_code = match opt_string(v.get("contextCode")) {
        Some(c) => Some(c),
        None => match (conv.context_type.as_deref(), conv.context_id) {
            (Some(ct), Some(cid)) => Some(format!("{}_{}", ct.to_ascii_lowercase(), cid)),
            _ => None,
        },
    };

    if media_comment_id.is_some() {
        let ks = idb::kaltura_plugin_settings(pool).await.map_err(db_err)?;
        if kaltura_has_partner(ks.as_deref()) {
            return Err(Fallback("graphql: AddConversationMessage kaltura mediaSources"));
        }
    }

    let mut params = Map::new();
    params.insert("recipients".into(), json!(str_list(v.get("recipients"))));
    params.insert("body".into(), Value::String(body));
    if let Some(c) = context_code {
        params.insert("context_code".into(), Value::String(c));
    }
    if let Some(ids) = included {
        params.insert("included_messages".into(), json!(ids));
    }
    if let Some(aids) = attachment_ids.filter(|a| !a.is_empty()) {
        params.insert("attachment_ids".into(), json!(aids));
    }
    if let Some(mcid) = media_comment_id {
        params.insert("media_comment_id".into(), Value::String(mcid));
    }
    if let Some(mct) = media_comment_type {
        params.insert("media_comment_type".into(), Value::String(mct));
    }

    let out = match rest_call(req, params, |call| rest::add_message(call, conv_id.to_string(), None)).await? {
        RestResult::Ok(v) => v,
        RestResult::Err { status, body } => {
            if status == StatusCode::NOT_FOUND {
                return super::helpers::root_field_error(req, "addConversationMessage", "not found")
                    .map_err(Fallback::after_write);
            }
            let (attr, msg) = extract_rest_error(&body);
            return add_validation_error(req, &attr, &msg);
        }
    };
    let msg_id = out
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|m| m.first())
        .and_then(|m| m.get("id"))
        .and_then(Value::as_i64)
        .ok_or(Fallback::AFTER_WRITE)?;
    let row = idb::message_row(pool, msg_id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback::AFTER_WRITE)?;
    let r = render_ctx(req).await.map_err(Fallback::after_write)?;
    let node = render_added_message(req, &row, &r)
        .await
        .map_err(Fallback::after_write)?;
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
/// participant row of each conversation.
async fn delete_conversations(req: &GqlRequest) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let mut wrong_type = false;
    let texts: Vec<String> = match req.variables.get("ids") {
        Some(Value::Array(a)) => {
            let mut texts = Vec::with_capacity(a.len());
            for v in a {
                let raw = super::helpers::id_text(v);
                match prepare_relay_or_legacy_id(&raw, "Conversation") {
                    Prepared::Id(t) => texts.push(t),
                    Prepared::WrongType => wrong_type = true,
                    Prepared::InvalidInput => {
                        return super::helpers::path_invalid_input(req, &["deleteConversations"], &raw);
                    }
                }
            }
            texts
        }
        _ => return required_variable(req, "ids"),
    };
    // `current_user.account.root_account.feature_enabled?(:restrict_student_access)`
    // runs BEFORE `input[:ids].filter_map` in Rails.
    let account = match canvas_db::unreg_a_rows::user_pseudonym_account(pool, req.user_id)
        .await
        .map_err(db_err)?
    {
        Some(a) => a,
        None => crate::site_admin::default_id(&req.call.ctx).await?,
    };
    let root = match canvas_db::graphql_notif_prefs::account_root(pool, account)
        .await
        .map_err(db_err)?
    {
        Some(Some(r)) if r != 0 => r,
        _ => account,
    };
    let env = super::flag_env(&req.call).await?;
    let target = canvas_flags::Target::account(&env, root).await.map_err(db_err)?;
    if env
        .feature_enabled(&target, "restrict_student_access")
        .await
        .map_err(db_err)?
    {
        return super::helpers::root_field_error(req, "deleteConversations", "Insufficient permissions");
    }
    if wrong_type {
        crate::after_write::note_team("vice");
        return Err(Fallback::after_write(RubyError {
            class: "NoMethodError",
            message: "undefined method 'filter_map' for an instance of GraphQL::ExecutionError".into(),
        }));
    }
    let mut errors: Vec<(String, &str)> = Vec::new();
    let mut add_error = |key: &str, msg: &'static str| match errors.iter_mut().find(|(k, _)| k == key) {
        Some(e) => e.1 = msg,
        None => errors.push((key.to_string(), msg)),
    };
    let mut cps = Vec::with_capacity(texts.len());
    for t in &texts {
        let conv = match crate::api::find::where_id(t) {
            Some(id) => inbox_store::find_conversation(pool, id).await.map_err(db_err)?,
            None => None,
        };
        let Some(conv) = conv else {
            add_error(t, "Unable to find Conversation");
            continue;
        };
        let Some(cp) = inbox_store::find_participant(pool, req.user_id, conv.id, true)
            .await
            .map_err(db_err)?
        else {
            add_error(t, "Insufficient permissions");
            continue;
        };
        cps.push(cp);
    }
    let zone = rest::request_zone(pool, req.user_id, req.call.ctx.domain_root_account.id).await?;
    let ids: Vec<i64> = cps.iter().map(|cp| cp.conversation_id).collect();
    let mut seen_ids: Vec<i64> = Vec::new();
    for cp in cps {
        let conv_id = cp.conversation_id;
        // Duplicate ids in `ids` all appear in `conversationIds`, while the
        // DB deletion on a second pass is idempotent (`remove_messages(:all)`).
        if seen_ids.contains(&conv_id) {
            continue;
        }
        seen_ids.push(conv_id);
        rest::remove_all_messages(pool, cp, now).await?;
        rest::regenerate_stream_item(pool, conv_id, &zone, now).await?;
    }
    let body = json!({
        "conversationIds": if ids.is_empty() { Value::Null } else { json!(ids.iter().map(i64::to_string).collect::<Vec<_>>()) },
        "errors": if errors.is_empty() {
            Value::Null
        } else {
            Value::Array(errors.iter().map(|(_, m)| json!({ "message": m, "__typename": "ValidationError" })).collect())
        },
        "__typename": "DeleteConversationsPayload",
    });
    let mut data = Map::new();
    data.insert("deleteConversations".into(), body);
    Ok(req.call.json(data_response(data)))
}
