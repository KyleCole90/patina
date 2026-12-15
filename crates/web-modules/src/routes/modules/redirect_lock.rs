//! `reevaluate_modules_if_locked(@tag)` in `ContextModulesController#item_redirect`:
//! `tag.content.locked_for?(@current_user, context: @context)`, each content
//! type's `low_level_locked_for?` without `check_policies` or
//! `deep_check_if_needed`.

pub use canvas_web_core::routes::modules::redirect_lock::*;
use canvas_db::module_item_locks as ldb;
use chrono::NaiveDateTime;
use crate::api::{Fallback, raised::db_err};

/// `locked_for?(nil)` creates and evaluates nothing, but an assignment's
/// `touch_on_unlock_if_necessary` (directly, or a quiz's) still enqueues a job.
pub(super) async fn nobody_touches_on_unlock(
    pool: &canvas_db::PgPool,
    content_type: &str,
    content_id: i64,
    now: NaiveDateTime,
) -> Result<Option<(i64, NaiveDateTime)>, Fallback> {
    let assignment_id = match content_type {
        "Assignment" => Some(content_id),
        "Quizzes::Quiz" => ldb::quiz(pool, content_id, 0).await.map_err(db_err)?.and_then(|q| q.assignment_id),
        _ => None,
    };
    let Some(aid) = assignment_id else {
        return Ok(None);
    };
    let a = ldb::assignment(pool, aid).await.map_err(db_err)?;
    Ok(a.and_then(|a| a.unlock_at.filter(|&u| unlocks_within_the_hour(Some(u), now)).map(|u| (aid, u))))
}
