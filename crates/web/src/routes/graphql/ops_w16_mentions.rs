//! Wave 16: `GetMentionableUsers`
//! (`ui/shared/rce/plugins/canvas_mentions/.../graphql/Queries.js`).
//!
//! `MentionableUserLoader` reads `MessageableUser.where(id: visible ids)`
//! with no ORDER BY, `LIMIT 20 OFFSET 0`. Rust works out the same visible
//! ids, as the REST `messageable_users` port does, and reads the page with
//! that SQL, the ids inlined as ActiveRecord inlines them, so Postgres
//! returns the rows in the same order.
use super::raised::db_err;
use std::sync::OnceLock;

use canvas_db::discussions_store as dstore;
use canvas_db::graphql_discussions as ddb;
use serde_json::{Map, Value, json};

use super::doc::doc_hash;
use super::helpers::{data_response, encode_cursor, encode_relay_id, parse_relay_or_legacy_id, var_id, var_str};
use super::ops_discussions::discussion_node;
use super::variables::required_variable;
use super::{GqlRequest, Outcome};
use crate::api::Fallback;
use crate::routes::inbox::address_book::AddressBook;

const DOC: &str = include_str!("docs/get_mentionable_users.graphql");

/// Registers this module's documents with `doc::doc_hash`.
pub(super) fn warm() {
    hash();
}

fn hash() -> &'static str {
    static H: OnceLock<String> = OnceLock::new();
    H.get_or_init(|| doc_hash(DOC))
}

pub async fn dispatch(req: &GqlRequest) -> Option<Outcome> {
    if req.op_name != "GetMentionableUsers" || req.doc_hash != hash() {
        return None;
    }
    Some(mentionable(req).await)
}


async fn mentionable(req: &GqlRequest) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let me = req.user_id;
    let Some(raw) = var_id(&req.variables, "discussionTopicId") else {
        return required_variable(req, "discussionTopicId");
    };
    if var_str(&req.variables, "searchTerm") != Some("") {
        return Err(Fallback("graphql: GetMentionableUsers search term"));
    }
    if !matches!(req.variables.get("after"), None | Some(Value::Null)) {
        return Err(Fallback("graphql: GetMentionableUsers after"));
    }
    let topic_id = parse_relay_or_legacy_id(&raw, "Discussion").map_err(|_| Fallback("graphql: GetMentionableUsers id"))?;
    // `GraphQLNodeLoader` for a Discussion: the readable topic, as
    // `GetDiscussionQuery` loads it
    let mut vars = Map::new();
    vars.insert("discussionID".into(), json!(topic_id.to_string()));
    vars.insert("perPage".into(), json!(1));
    let Some(_) = discussion_node(req, &vars, true, false).await? else {
        let mut data = Map::new();
        data.insert("legacyNode".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    };
    let topic = ddb::find_topic(pool, topic_id).await.map_err(db_err)?.ok_or(Fallback::NOT_FOUND)?;
    let connection = if topic.anonymous_state.is_some() {
        // `return nil if object.anonymous?`
        Value::Null
    } else {
        // The topic is visible to every messageable course user only for a
        // published, ungraded, unsectioned course topic (see the REST port).
        if topic.context_type != "Course"
            || topic.workflow_state != "active"
            || topic.is_announcement()
            || topic.is_section_specific
            || topic.only_visible_to_overrides
            || topic.assignment_id.is_some()
            || dstore::read_forum_overridden(pool).await.map_err(db_err)?
            || dstore::course_has_partial_enrollments(pool, topic.context_id).await.map_err(db_err)?
        {
            return Err(Fallback("graphql: GetMentionableUsers MessageableUser::Calculator"));
        }
        let mut ab = AddressBook::load(&req.call, me, &[topic.context_id], &[]).await?;
        let mut ids: Vec<i64> = ab
            .users_in_context(pool, &format!("course_{}", topic.context_id), false, true, true, false)
            .await?
            .into_iter()
            .map(|e| e.user.id)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            return Err(Fallback("graphql: GetMentionableUsers no users"));
        }
        let page = canvas_db::graphql_reads::messageable_users_page(pool, &ids).await.map_err(db_err)?;
        let has_next = ids.len() > 20;
        let nodes: Vec<Value> = page
            .iter()
            .map(|u| {
                json!({
                    "id": encode_relay_id("MessageableUser", u.id),
                    "_id": u.id.to_string(),
                    "name": u.name,
                    "shortName": u.short_name.clone().or_else(|| u.name.clone()),
                    "__typename": "MessageableUser",
                })
            })
            .collect();
        let end = if page.is_empty() { Value::Null } else { json!(encode_cursor(page.len())) };
        json!({
            "nodes": nodes,
            "pageInfo": {"endCursor": end, "hasNextPage": has_next, "__typename": "PageInfo"},
            "__typename": "MessageableUserConnection",
        })
    };
    let mut node = Map::new();
    node.insert("id".into(), json!(encode_relay_id("Discussion", topic_id)));
    node.insert("mentionableUsersConnection".into(), connection);
    node.insert("__typename".into(), json!("Discussion"));
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(node));
    Ok(req.call.json(data_response(data)))
}
