//! `AbstractAssignment#destroy` from the API or the web form.

pub use canvas_web_core::routes::assignments::destroy::*;

use canvas_db::assignments_store as store;

use crate::api::{Call, Fallback};

/// `AbstractAssignment#destroy` from the API or the web: `ContentTag.delete_for`,
/// the grading rubric association, the deleted save, then the linked topic or
/// quiz (or a checkpointed topic's sub-assignments). Every plan is made before
/// the first write.
pub(super) async fn destroy_cascade(
    call: &Call,
    course: &canvas_db::serializer_rows::Course,
    existing: &store::AssignmentWriteMeta,
    asg_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let plan = DestroyPlan::plan(call, course.id, existing, asg_id, None).await?;
    plan.apply(call, course, existing, asg_id, None, false, now).await
}
