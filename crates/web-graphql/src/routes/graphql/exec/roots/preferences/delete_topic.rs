//! DeleteDiscussionTopic distinguishes an unreadable topic from a denied
//! delete. The API's context-level read check does not apply to this mutation.
use super::*;
use crate::routes::discussions::{DiscPerm, ResolvedContext, context_base_scope, topics};
use canvas_db::discussions_store as db;
use canvas_policy::{coursework_facts::CourseworkScope, files_facts::FilesScope, ids::UserId};

pub(super) async fn apply(
    req: &GqlRequest,
    field: &Sel,
    input: &Value,
    payload: &mut Value,
) -> Result<(), Outcome> {
    let id = helpers::prepared_find_id(
        req,
        &helpers::id_text(&input["id"]),
        "DiscussionTopic",
        &field.key,
    )?;
    let missing = || settings::failure(req, field, "Unable to find Discussion Topic");
    let pool = req.call.ctx.app.db.default_pool();
    let error = |e| Err(db_err(e));
    let topic = db::topics_by_ids(pool, &[id])
        .await
        .map_err(error)?
        .pop()
        .filter(|t| t.workflow_state != "deleted")
        .ok_or_else(missing)?;
    let ctx = match topic.context_type.as_str() {
        "Course" => canvas_db::serializer_rows::courses(pool, &[topic.context_id])
            .await
            .map_err(error)?
            .pop()
            .map(ResolvedContext::Course),
        "Group" => db::groups_by_ids(pool, &[topic.context_id])
            .await
            .map_err(error)?
            .pop()
            .map(ResolvedContext::Group),
        _ => None,
    }
    .ok_or_else(missing)?;
    let mut scope = context_base_scope(&ctx, Some(req.user_id));
    scope.users.extend(topic.user_id.map(UserId));
    let coursework = CourseworkScope {
        discussion_topics: vec![id],
        assignments: topic.assignment_id.into_iter().collect(),
        ..Default::default()
    };
    let mut perm = DiscPerm::load(&req.call, &scope, &coursework, &FilesScope::default())
        .await
        .map_err(Err)?;
    let (read, delete) = perm
        .ask(|p| {
            let Some(record) = p.facts.coursework.discussion_topics.get(&id) else {
                return (false, false);
            };
            let user = Some(UserId(req.user_id));
            (
                p.grants(record, user, "read"),
                p.grants(record, user, "delete"),
            )
        })
        .await
        .map_err(Err)?;
    if !read {
        return Err(missing());
    }
    if !delete {
        return Err(settings::failure(req, field, "Insufficient permissions"));
    }
    let migration = canvas_db::master_courses::content_migration_id(pool, "DiscussionTopic", id)
        .await
        .map_err(error)?;
    topics::destroy_topic_rows(&req.call, &ctx, &topic, req.user_id, migration.as_deref())
        .await
        .map_err(Err)?;
    super::super::audit::log(
        req,
        "DeleteDiscussionTopic",
        &json!({"id":id.to_string()}),
        &[(topic.root_account_id, topic.asset_string())],
    )
    .await
    .map_err(Err)?;
    payload["discussionTopicId"] = json!(id.to_string());
    Ok(())
}
