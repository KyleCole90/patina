//! The part of `routes::quizzes::module_action` other areas use; the rest is in
//! rust/crates/web-quizzes/src/routes/quizzes/module_action.rs.

use canvas_db::modules_rows as mdb;
use chrono::NaiveDateTime;

use crate::api::Fallback;
use crate::ctx::Ctx;
use crate::routes::modules::progression;

/// Module items (`content_tags`) for the quiz and its assignment, with their modules.
pub struct QuizModuleTags {
    pub tags: Vec<(i64, i64)>,
}

impl QuizModuleTags {
    pub fn is_empty(&self) -> bool {
        self.tags.is_empty()
    }
}

/// The quiz's module items and, for a module that could lock it, the
/// `locked_for?` module lock (`context_module_tags.all? { locked_for? }`),
/// evaluating the user's progressions as Rails does.
pub async fn load_with_lock(
    ctx: &Ctx,
    course_id: i64,
    quiz_id: i64,
    assignment_id: Option<i64>,
    user_id: i64,
    now: NaiveDateTime,
    // `locked_for?(deep_check_if_needed: true)`, as show and the submissions API ask
    deep: bool,
) -> Result<(QuizModuleTags, Option<canvas_serializers::locked_for::LockInfo>), Fallback> {
    let pool = ctx.app.db.default_pool();
    let tags = canvas_db::quizzes_store::quiz_module_tags_positioned(pool, quiz_id, assignment_id).await?;
    let out = QuizModuleTags { tags: tags.iter().map(|t| (t.0, t.1)).collect() };
    if tags.is_empty() {
        return Ok((out, None));
    }
    let module_ids: Vec<i64> = mdb::uniq_i64(tags.iter().map(|t| t.1).collect::<Vec<i64>>());
    let modules = mdb::context_modules_by_ids(pool, &module_ids).await?;
    // `available_for?` is false for an unpublished module before any progression
    let unpublished: Vec<i64> = modules.iter().filter(|m| m.workflow_state != "active").map(|m| m.id).collect();
    let pending = modules.iter().any(|m| m.workflow_state == "active" && m.unlock_at.is_some_and(|u| u > now.into()));
    if unpublished.is_empty() && !pending && !canvas_db::quizzes_store::modules_can_lock(pool, &module_ids, now).await? {
        return Ok((out, None));
    }
    let items: Vec<progression::ItemTag> = tags
        .iter()
        .map(|t| progression::ItemTag { tag_id: t.0, context_module_id: t.1, position: t.2 })
        .collect();
    // (`gated_tag_locks` skips the unpublished modules' tags, as `all?` does by finding them locked)
    // (a module waiting on `unlock_at` locks through the user's progression)
    let locks = progression::gated_tag_locks_including_pending(ctx, course_id, user_id, &items, deep).await?;
    let all_locked = items
        .iter()
        .all(|t| unpublished.contains(&t.context_module_id) || locks.get(&t.tag_id) == Some(&true));
    if !all_locked {
        return Ok((out, None));
    }
    let Some(cm) = modules.iter().find(|m| m.id == items[0].context_module_id) else {
        return Err(Fallback::NOT_FOUND);
    };
    let lock = canvas_serializers::locked_for::LockInfo {
        asset_string: format!("quizzes:quiz_{quiz_id}"),
        unlock_at: None,
        lock_at: None,
        can_view: None,
        context_module: Some(canvas_serializers::locked_for::ContextModuleLock {
            id: cm.id,
            name: cm.name.clone(),
            context_type: cm.context_type.clone(),
            context_id: cm.context_id,
            workflow_state: cm.workflow_state.clone(),
            unlock_at: cm.unlock_at,
        }),
        manually_locked: None,
        missing_permission: None,
    };
    Ok((out, Some(lock)))
}
