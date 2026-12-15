//! `AbstractAssignment#duplicate`, for the callers that copy an assignment along
//! with what it belongs to (a wiki page's `duplicate`). The clone keeps every
//! column but the ones `duplicate` resets; the new row then gets what its first
//! save does: a default post policy, version 1, submissions and the participation
//! count refresh. The caller handles the linked page or topic.

pub use canvas_web_core::routes::assignments::duplicate::*;
use chrono::NaiveDateTime;

use crate::api::{Call, Fallback};

/// An API duplicate with processors or a peer child saves once at the
/// end of the original group, then moves into the target position.
pub(super) async fn copy_at(
    call: &Call, course: &canvas_db::serializer_rows::Course, source: i64, title: &str,
    position: i32, group: Option<i64>, horizon: bool, now: NaiveDateTime,
) -> Result<i64, Fallback> {
    let (id, _) = copy_assignment(call, course.id, course.root_account_id, source, title, Some(horizon),
        false, Some((position, group)), now).await?;
    Ok(id)
}
