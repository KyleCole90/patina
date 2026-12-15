//! Port of `ContextModule#evaluate_for` and `ContextModuleProgression#evaluate!`.

pub use canvas_web_core::routes::modules::progression::*;

use crate::api::Fallback;

/// `ContextModule#update_for(tag, :contributed, user)` for a topic's module tags.
pub(crate) async fn contribute_action(
    ctx: &crate::ctx::Ctx,
    course_id: i64,
    user_id: i64,
    tags: &[ItemTag],
) -> Result<(), Fallback> {
    simple_item_action(ctx, course_id, user_id, tags, &["must_contribute", "must_view"]).await
}
