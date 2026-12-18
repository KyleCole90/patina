//! Discussion topic page (`ui/features/discussion_topics_post/graphql`):
//! the student filter, a student's entries, and the publish/lock and
//! read-state mutations whose payload selects the whole `Discussion`
//! fragment.

use serde_json::{Map, Value, json};

use super::super::helpers::{DEFAULT_MAX_PAGE_SIZE, var_i64, var_id, var_str};
use super::super::ops_discussions::{discussion_node, student_entries};
use super::super::variables::required_variable;
use super::super::{GqlRequest, Outcome};
use super::{answer, body_of};

/// `GetStudentDiscussionQuery`: the entries of one student, each with the
/// page (of `$perPage` root entries) its thread is on, in one default page.
pub(super) async fn student_filter(req: &GqlRequest) -> Outcome {
    let Some(per_page) = var_i64(&req.variables, "perPage") else {
        return required_variable(req, "perPage");
    };
    student_entries(req, false, None, per_page, None).await
}

/// `GetDiscussionEntriesByStudentQuery`: the topic's `DiscussionEntry`
/// nodes by one user, `discussionEntriesConnection(userSearchId:)` with the
/// default page size, as `GetDiscussionQuery` answers them.
pub(super) async fn entries_by_student(req: &GqlRequest) -> Outcome {
    let Some(raw_id) = var_id(&req.variables, "discussionID") else {
        return required_variable(req, "discussionID");
    };
    let mut vars = Map::new();
    vars.insert("discussionID".into(), json!(raw_id));
    if let Some(user) = var_str(&req.variables, "userSearchId") {
        vars.insert("userSearchId".into(), json!(user));
    }
    let node = discussion_node(req, &vars, &raw_id, DEFAULT_MAX_PAGE_SIZE as i64, true, false).await?;
    answer(req, json!({"legacyNode": node}), None)
}

/// `updateDiscussionTopic(input: {discussionTopicId, published, locked})`
/// with the topic answered as `GetDiscussionQuery` reads it.
pub(super) async fn update_topic(req: &GqlRequest) -> Outcome {
    let written = super::super::ops_wave10::update_discussion_topic(req).await;
    with_topic(req, written, "updateDiscussionTopic").await
}

/// `updateDiscussionReadState(input: {discussionTopicId, read})`, likewise.
pub(super) async fn read_state(req: &GqlRequest) -> Outcome {
    let written = super::super::ops_wave6::handle_update_announcement_read_state(req, true).await;
    with_topic(req, written, "updateDiscussionReadState").await
}

/// A topic mutation's answer with its payload's `discussionTopic` (written
/// by the mutation as `{_id ...}`) read back whole. graphql-ruby resolves
/// the payload's fields on the saved topic after the mutation returns.
async fn with_topic(req: &GqlRequest, written: Outcome, root: &str) -> Outcome {
    let mut body = match body_of(written?).await? {
        Ok(body) => body,
        Err(res) => return Ok(res),
    };
    let topic = body.get_mut("data").and_then(|d| d.get_mut(root)).and_then(|p| p.get_mut("discussionTopic"));
    if let Some(topic) = topic
        && let Some(id) = topic["_id"].as_str().map(str::to_string)
    {
        let vars: Map<String, Value> = [("discussionID".to_string(), json!(id))].into_iter().collect();
        // write-safety: reads only; the mutation committed and Rails resolves the payload after it
        let node = discussion_node(req, &vars, &id, 20, true, false).await?;
        *topic = node.map_or(Value::Null, Value::Object);
    }
    let errors = body.get("errors").cloned();
    answer(req, body["data"].take(), errors)
}
