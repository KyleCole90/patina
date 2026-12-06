//! Wave 13 discussion mutations: `subscribeToDiscussionTopic`
//! (`ui/features/discussion_topics_post/graphql/Mutations.js`).
//!
//! The payload is the `Discussion` fragment, which `GetDiscussionQuery`
//! selects with the same fragment text, so it comes from that query's node
//! with the query's own extra fields removed.
use super::raised::db_err;
use std::sync::OnceLock;

use canvas_db::discussions_store::{self as dstore, TopicParticipantUpsert};
use canvas_db::graphql_discussions as ddb;
use serde_json::{Map, Value, json};

use super::doc::doc_hash;
use super::helpers::{data_response, prepared_find_id, root_field_error};
use super::ops_discussions::{compute_subscription_hold, discussion_node};
use super::variables::required_variable;
use super::{GqlRequest, Outcome};
use crate::api::Fallback;

const DOC_SUBSCRIBE_APOLLO: &str = include_str!("docs/subscribe_to_discussion_topic_apollo.graphql");

struct Hashes {
    subscribe_apollo: String,
}

/// Registers this module's documents with `doc::doc_hash`.
pub(super) fn warm() {
    hashes();
}

fn hashes() -> &'static Hashes {
    static H: OnceLock<Hashes> = OnceLock::new();
    H.get_or_init(|| Hashes { subscribe_apollo: doc_hash(DOC_SUBSCRIBE_APOLLO) })
}

pub async fn dispatch(req: &GqlRequest) -> Option<Outcome> {
    let h = hashes();
    match req.op_name.as_str() {
        "subscribeToDiscussionTopic" if req.doc_hash == h.subscribe_apollo => Some(subscribe(req).await),
        _ => None,
    }
}


/// The `Discussion` fragment of a `GetDiscussionQuery` node: the query adds
/// `anonymousAuthor`, its entry fields, and `groupSet.groups`.
async fn discussion_fragment(req: &GqlRequest, topic_id: i64) -> Result<Option<Map<String, Value>>, Fallback> {
    let mut vars = Map::new();
    vars.insert("discussionID".into(), json!(topic_id.to_string()));
    vars.insert("perPage".into(), json!(1));
    let Some(mut node) = discussion_node(req, &vars, true, false).await? else {
        return Ok(None);
    };
    for k in ["anonymousAuthor", "discussionEntriesConnection", "entriesTotalPages", "searchEntryCount"] {
        node.remove(k);
    }
    if let Some(Value::Object(gs)) = node.get_mut("groupSet") {
        gs.remove("groups");
    }
    Ok(Some(node))
}

/// `Mutations::SubscribeToDiscussionTopic`: `change_subscribed_state` after
/// the read check and, for a subscribe, the `subscription_hold` check.
async fn subscribe(req: &GqlRequest) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let me = req.user_id;
    let raw = match req.variables.get("discussionTopicId") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => return required_variable(req, "discussionTopicId"),
    };
    let Some(Value::Bool(subscribed)) = req.variables.get("subscribed").cloned() else {
        return required_variable(req, "subscribed");
    };
    let topic_id = match prepared_find_id(req, &raw, "DiscussionTopic", "subscribeToDiscussionTopic") {
        Ok(id) => id,
        Err(out) => return out,
    };
    let Some(topic) = ddb::find_topic(pool, topic_id).await.map_err(db_err)? else {
        return root_field_error(req, "subscribeToDiscussionTopic", "not found");
    };
    // `grants_right?(:read)`: an unreadable topic is the "not found" error
    let Some(before) = discussion_fragment(req, topic_id).await? else {
        return root_field_error(req, "subscribeToDiscussionTopic", "not found");
    };
    if subscribed && !topic.is_announcement() {
        let initial_post = before.get("initialPostRequiredForCurrentUser") == Some(&Value::Bool(true));
        if compute_subscription_hold(pool, &topic, me, initial_post).await? {
            return root_field_error(req, "subscribeToDiscussionTopic", "unauthorized");
        }
    }
    // `return true if subscribed?(current_user) == new_state`
    if before.get("subscribed") != Some(&Value::Bool(subscribed)) {
        if topic.is_root_topic() {
            return Err(Fallback("graphql: subscribeToDiscussionTopic root topic"));
        }
        let now = req.call.ctx.clock.now_naive();
        // `default_unread_count`: the topic's active entries
        let unread = dstore::subentry_counts_by_topic(pool, &[topic.id])
            .await
            .map_err(db_err)?
            .into_iter()
            .next()
            .map(|(_, c)| c as i32)
            .unwrap_or(0);
        dstore::upsert_topic_participant(
            pool,
            &TopicParticipantUpsert {
                topic_id: topic.id,
                user_id: me,
                root_account_id: topic.root_account_id,
                default_unread_count: unread,
                default_subscribed: false,
                summary_enabled: topic.summary_enabled,
                new_state: None,
                offset: 0,
                new_count: None,
                subscribed: Some(subscribed),
                now,
            },
        )
        .await
        .map_err(db_err)?;
    }
    let after = discussion_fragment(req, topic_id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let mut payload = Map::new();
    payload.insert("discussionTopic".into(), Value::Object(after));
    payload.insert("__typename".into(), json!("SubscribeToDiscussionTopicPayload"));
    let mut data = Map::new();
    data.insert("subscribeToDiscussionTopic".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}
