//! `ContentTag#context_module_action(user, action)` for the module items of a topic or
//! page: `ContextModule#update_for` evaluates the user's progression and, when the tag
//! has a matching completion requirement, marks it met and re-evaluates.

pub use canvas_web_core::routes::discussions::module_action::*;
use canvas_db::discussions_store as ddb;

use crate::api::Fallback;

/// `DiscussionTopic#context_module_action(user, action)`: a child topic defers to its
/// root; a graded topic adds its assignment's module items. `course_id` is the course
/// the topic (or its group) belongs to.
pub(crate) async fn topic_module_action(
    ctx: &crate::ctx::Ctx,
    course_id: i64,
    user_id: i64,
    topic: &ddb::TopicRow,
    action: ModuleAction,
) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let (topic_id, assignment_id) = match topic.root_topic_id {
        // `root_topic` is nil when its row is gone: the topic acts for itself
        Some(rt) => match ddb::find_topic(pool, "Course", course_id, rt, false).await? {
            Some(root) => (root.id, root.assignment_id),
            None => (topic.id, topic.assignment_id),
        },
        None => (topic.id, topic.assignment_id),
    };
    let mut contents = vec![("DiscussionTopic", topic_id)];
    contents.extend(assignment_id.map(|a| ("Assignment", a)));
    context_module_action(ctx, course_id, user_id, &contents, action).await
}
