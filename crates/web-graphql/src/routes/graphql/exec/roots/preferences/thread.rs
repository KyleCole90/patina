//! A thread changes all active descendants. Its result uses the same
//! DiscussionEntry fragment as UpdateDiscussionEntryParticipant.
use super::super::super::super::{ops_discussions::view_entries, ops_wave7};
use super::super::super::{Group, compile, flatten_op, parsed, project_value};
use super::*;
use canvas_db::discussions_store::{TopicParticipantUpsert, mark_thread};

fn selection(field: &Sel) -> Option<Vec<Group>> {
    let doc = parsed(ops_wave7::DOC_ENTRY_PARTICIPANT_APOLLO)?;
    let op = flatten_op(&doc, None, &Map::new())?;
    let entry = op
        .root
        .first()?
        .children
        .iter()
        .find(|s| s.name == "discussionEntry")?;
    compile(&field.children, &entry.children, &mut Default::default(), None)
}

pub(super) async fn execute(
    req: &GqlRequest,
    op: &Op,
    field: &Sel,
    input: Value,
) -> Option<Outcome> {
    let mut projections = Vec::new();
    for child in &field.children {
        if child.name == "discussionEntry" {
            projections.push((child.key.clone(), selection(child)?));
        }
    }
    Some(apply(req, op, field, input, projections).await)
}

async fn apply(
    req: &GqlRequest,
    op: &Op,
    field: &Sel,
    input: Value,
    projections: Vec<(String, Vec<Group>)>,
) -> Outcome {
    if let Some(error) = variable_errors(&req.call, &req.raw_query, &req.variables).await? {
        return Ok(error);
    }
    let id = match helpers::prepared_find_id(
        req,
        &helpers::id_text(&input["discussionEntryId"]),
        "DiscussionEntry",
        &field.key,
    ) {
        Ok(id) => id,
        Err(response) => return response,
    };
    let Some((entry, topic)) = ops_wave7::load_entry_and_topic(req, id).await? else {
        return settings::failure(req, field, "not found");
    };
    if view_entries(req, &topic, &[&entry], "read", false, true, true)
        .await?
        .is_none()
    {
        return settings::failure(req, field, "not found");
    }
    let (_, default_subscribed) = ops_wave7::topic_participant_plan(req, &topic).await?;
    let pool = req.call.ctx.app.db.default_pool();
    mark_thread(
        pool,
        id,
        input["read"].as_bool().unwrap_or_default(),
        TopicParticipantUpsert {
            topic_id: topic.id,
            user_id: req.user_id,
            root_account_id: topic.root_account_id,
            default_unread_count: 0,
            default_subscribed,
            summary_enabled: topic.summary_enabled,
            new_state: None,
            new_count: None,
            offset: 0,
            subscribed: None,
            now: req.call.ctx.clock.now_naive(),
        },
    )
    .await
    .map_err(db_err)?;
    super::super::audit::log(
        req,
        "UpdateDiscussionThreadReadState",
        &json!({"discussionEntryId":id.to_string(), "read":input["read"]}),
        &[(entry.root_account_id, format!("discussion_entry_{id}"))],
    )
    .await?;
    let payload = json!({"__typename":"UpdateDiscussionThreadReadStatePayload","errors":null});
    let mut body = settings::select(field, &payload);
    if !projections.is_empty() {
        let Some(value) = view_entries(req, &topic, &[&entry], "read", true, true, true)
            .await
            .map_err(Fallback::after_write)?
            .and_then(|mut rows| rows.pop())
        else {
            return Err(Fallback::AFTER_WRITE);
        };
        for (key, groups) in projections {
            body[&key] = project_value(&groups, &value).map_err(|_| Fallback::AFTER_WRITE)?;
        }
    }
    let mut data = Map::new();
    for root in &op.root {
        data.insert(
            root.key.clone(),
            if root.name == "__typename" {
                json!("Mutation")
            } else {
                body.clone()
            },
        );
    }
    Ok(req.call.json(json!({"data":data})))
}
