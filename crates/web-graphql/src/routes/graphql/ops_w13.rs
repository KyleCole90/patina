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
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{CourseId, UserId};
use serde_json::{Map, Value, json};

use super::doc::doc_hash;
use super::helpers::{data_response, prepared_find_id, root_field_error};
use super::ops_discussions::{compute_subscription_hold, discussion_node};
use super::variables::required_variable;
use super::{GqlRequest, Outcome, flag_env};
use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;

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

pub(super) fn lookup(req: super::Operation) -> Option<super::Resolver> {
    let h = hashes();
    match req.op_name {
        "subscribeToDiscussionTopic" if req.doc_hash == h.subscribe_apollo => Some(resolver!(subscribe)),
        _ => None,
    }
}

/// The `Discussion` fragment of a `GetDiscussionQuery` node: the query adds
/// `anonymousAuthor`, its entry fields, and `groupSet.groups`.
async fn discussion_fragment(req: &GqlRequest, topic_id: i64) -> Result<Option<Map<String, Value>>, Fallback> {
    let Some(mut node) = discussion_node(req, &Map::new(), &topic_id.to_string(), 1, true, false).await? else {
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
    let root_child_id = if topic.is_root_topic() && topic.context_type == "Course" {
        ddb::child_topic_for_user(pool, topic.id, me).await.map_err(db_err)?
    } else {
        None
    };
    // For a root topic where the user has a child topic, Rails checks `read`,
    // `subscription_hold`, and `subscribed?` read-only and upserts the child
    // topic's participant BEFORE serializing the root topic (which lazily
    // creates the root topic's participant). Preserve that row creation order.
    let (cur_subscribed, initial_post) = if let Some(cid) = root_child_id {
        let scope = GroupScope {
            users: vec![UserId(me)],
            courses: vec![CourseId(topic.context_id)],
            ..Default::default()
        };
        let facts = load_groups(pool, &scope).await.map_err(db_err)?;
        let env = flag_env(&req.call).await?;
        let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
        let now = req.call.ctx.clock.now_naive();
        let (can_read, is_admin) = flags
            .settle(&env, |f| {
                let p = Policy::new(&facts, f, now);
                let Some(c) = facts.courses.get(&CourseId(topic.context_id)) else {
                    return (false, false);
                };
                let u = Some(UserId(me));
                let r = if topic.is_announcement() { "read_announcements" } else { "read_forum" };
                (p.grants(c, u, r), p.grants(c, u, "manage") || p.grants(c, u, "read_as_admin"))
            })
            .await
            .map_err(db_err)?;
        if !can_read || (topic.workflow_state == "unpublished" && !is_admin && topic.user_id != Some(me)) {
            return root_field_error(req, "subscribeToDiscussionTopic", "not found");
        }
        let child_ids: Vec<i64> = ddb::child_topics_for_root(pool, topic.id)
            .await
            .map_err(db_err)?
            .into_iter()
            .map(|c| c.id)
            .collect();
        let part = match ddb::find_child_topic_participant(pool, &child_ids, me)
            .await
            .map_err(db_err)?
        {
            Some(p) => Some(p),
            None => ddb::find_topic_participant(pool, topic.id, me).await.map_err(db_err)?,
        };
        let initial_post = topic.require_initial_post
            && !is_admin
            && !ddb::user_has_top_level_entry_in_topic(pool, cid, me).await.map_err(db_err)?;
        let cur_sub = match part {
            Some(p) => match p.subscribed {
                Some(b) => b,
                None => {
                    let is_poster = topic.user_id == Some(me)
                        || ddb::user_has_active_entry_in_topic(pool, p.discussion_topic_id, &[me])
                            .await
                            .map_err(db_err)?;
                    is_poster && !compute_subscription_hold(pool, &topic, me, initial_post).await?
                }
            },
            None => topic.user_id == Some(me) && !compute_subscription_hold(pool, &topic, me, initial_post).await?,
        };
        (cur_sub, initial_post)
    } else {
        // `grants_right?(:read)`: an unreadable topic is the "not found" error
        let Some(before) = discussion_fragment(req, topic_id).await? else {
            return root_field_error(req, "subscribeToDiscussionTopic", "not found");
        };
        (
            before.get("subscribed") == Some(&Value::Bool(true)),
            before.get("initialPostRequiredForCurrentUser") == Some(&Value::Bool(true)),
        )
    };
    if subscribed && !topic.is_announcement() && compute_subscription_hold(pool, &topic, me, initial_post).await? {
        return root_field_error(req, "subscribeToDiscussionTopic", "unauthorized");
    }
    // `return true if subscribed?(current_user) == new_state`
    if cur_subscribed != subscribed {
        let target = if topic.is_root_topic() {
            match root_child_id {
                Some(cid) => ddb::find_topic(pool, cid).await.map_err(db_err)?,
                None => None,
            }
        } else {
            Some(topic.clone())
        };
        if let Some(target) = target {
            let now = req.call.ctx.clock.now_naive();
            // `default_unread_count`: the topic's active entries
            let unread = dstore::subentry_counts_by_topic(pool, &[target.id])
                .await
                .map_err(db_err)?
                .into_iter()
                .next()
                .map(|(_, c)| c as i32)
                .unwrap_or(0);
            dstore::upsert_topic_participant(
                pool,
                &TopicParticipantUpsert {
                    topic_id: target.id,
                    user_id: me,
                    root_account_id: target.root_account_id,
                    default_unread_count: unread,
                    default_subscribed: false,
                    summary_enabled: target.summary_enabled,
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
