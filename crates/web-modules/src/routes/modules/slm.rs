//! `ContentTag#update_module_item_submissions` and the module destroy's
//! `SubmissionLifecycleManager.recompute(..., update_grades: true)` when a
//! graded item enters or leaves a module with active overrides, run inline
//! as test mode's `delay_if_production` does.

pub use canvas_web_core::routes::modules::slm::*;
use canvas_db::modules_rows as mdb;

use crate::api::{Call, Fallback};

/// `content.assignment` for a graded item, as one recompute plan: `None`
/// when the item has none.
pub(super) async fn plan_item(call: &Call, course_id: i64, content_type: &str, content_id: i64) -> Result<Option<Recompute>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let ids = mdb::item_assignment_id(pool, content_type, content_id).await?.into_iter().collect();
    Recompute::plan(call, course_id, ids).await
}
