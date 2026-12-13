//! `ContentTag#update_course_pace_module_items` (`app/models/content_tag.rb:819`),
//! the `after_save` every module item save runs. With `enable_course_paces`
//! set, each published pace of the course keeps one `course_pace_module_items`
//! row per assignable item, and republishes when the item set or its order
//! changes.

use canvas_db::module_course_paces as cpdb;
use canvas_db::modules_rows::CourseRow;
use chrono::NaiveDateTime;

use super::course_has_course_paces_setting;
use crate::api::Fallback;

/// One saved module item: `deleted?` after the save, and `saved_change_to_position?`.
pub(crate) struct SavedTag {
    pub id: i64,
    pub deleted: bool,
    pub position_changed: bool,
}

/// Quiz deletion also plans unrelated quiz callbacks before writing.
pub(crate) async fn deletes_need_rails(
    pool: &canvas_db::PgPool,
    course: &CourseRow,
    deleted_tag_ids: &[i64],
) -> Result<bool, Fallback> {
    if deleted_tag_ids.is_empty() || !course_has_course_paces_setting(course) {
        return Ok(false);
    }
    if cpdb::published_paces(pool, course.id).await?.is_empty() {
        return Ok(false);
    }
    Ok(cpdb::any_tag_assignment_overrides(pool, deleted_tag_ids).await?)
}

/// A deleted tag only resets overrides if a published pace actually
/// contains that tag (`cpmi&.module_item&.assignment`). Plan all callbacks
/// before deleting anything, including the SLM flags needed after commit.
pub(super) struct OverrideReset {
    ids: Vec<i64>,
    recompute: Option<super::slm::Recompute>,
}

pub(super) async fn deletion_plan(
    call: &crate::api::Call,
    course: &CourseRow,
    deleted_tag_ids: &[i64],
) -> Result<Vec<OverrideReset>, Fallback> {
    let mut resets = Vec::new();
    if deleted_tag_ids.is_empty() || !course_has_course_paces_setting(course) {
        return Ok(resets);
    }
    let pool = call.ctx.app.db.default_pool();
    let paces = cpdb::published_paces(pool, course.id).await?;
    let mut seen = std::collections::HashSet::new();
    for &tag in deleted_tag_ids {
        for &(pace, _) in &paces {
            if cpdb::find_pace_item(pool, pace, tag).await?.is_none() {
                continue;
            }
            let Some(id) = cpdb::tag_assignment_id(pool, tag).await? else { break };
            if !seen.insert(id) {
                break;
            }
            let rows = canvas_db::checkpoint_writes::checkpoint_overrides(pool, id).await?;
            if !rows.is_empty() {
                let active = canvas_db::checkpoint_writes::active_override_ids(pool, id).await?;
                let recompute = if active.is_empty() {
                    None
                } else {
                    super::slm::Recompute::plan(call, course.id, vec![id]).await?
                };
                resets.push(OverrideReset {
                    ids: rows.into_iter().map(|r| r.0).collect(),
                    recompute,
                });
            }
            break;
        }
    }
    Ok(resets)
}

pub(super) async fn reset_overrides(
    call: &crate::api::Call,
    course: &CourseRow,
    resets: Vec<OverrideReset>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    for reset in resets {
        for id in reset.ids {
            crate::routes::assignments::checkpoints::destroy_override(
                call.ctx.app.db.default_pool(),
                id,
                Some("assignment_id"),
                now,
            )
            .await
            .map_err(Fallback::after_write)?;
        }
        if let Some(plan) = reset.recompute {
            plan.due_dates_only()
                .run(call, course.id, course.root_account_id)
                .await?;
        }
    }
    Ok(())
}

/// Runs the callback for each tag in save order. Call it after the tags are
/// written; an error here answers Rails' 500.
pub(crate) async fn after_tag_saves(
    pool: &canvas_db::PgPool,
    course: &CourseRow,
    tags: &[SavedTag],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    if tags.is_empty() || !course_has_course_paces_setting(course) {
        return Ok(());
    }
    let paces = cpdb::published_paces(pool, course.id).await.map_err(Fallback::after_write)?;
    if paces.is_empty() {
        return Ok(());
    }
    let run_at = publish_run_at(pool, now).await?;
    for tag in tags {
        // `module_item&.assignment` decides `cpmi.valid?`
        let assignable = if tag.deleted {
            false
        } else {
            cpdb::tag_assignment_id(pool, tag.id).await.map_err(Fallback::after_write)?.is_some()
        };
        for &(pace_id, root_account_id) in &paces {
            let found = cpdb::find_pace_item(pool, pace_id, tag.id).await.map_err(Fallback::after_write)?;
            let republish = if tag.deleted {
                if let Some(id) = found {
                    cpdb::delete_pace_item(pool, id).await.map_err(Fallback::after_write)?;
                }
                true
            } else if !assignable {
                // an invalid `create` saves nothing, and `destroy` marks it destroyed anyway
                if let Some(id) = found {
                    cpdb::delete_pace_item(pool, id).await.map_err(Fallback::after_write)?;
                }
                true
            } else if found.is_none() {
                cpdb::insert_pace_item(pool, pace_id, tag.id, root_account_id, now)
                    .await
                    .map_err(Fallback::after_write)?;
                true
            } else {
                tag.position_changed
            };
            if republish {
                crate::routes::pacing::enqueue_course_pace_publish(pool, pace_id, None, run_at, now).await?;
            }
        }
    }
    Ok(())
}

/// `CoursePace#create_publish_progress`'s default `run_at`.
async fn publish_run_at(pool: &canvas_db::PgPool, now: NaiveDateTime) -> Result<NaiveDateTime, Fallback> {
    let delay: i64 = canvas_db::settings::get(pool, "course_pace_publish_interval")
        .await
        .map_err(Fallback::after_write)?
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(300);
    Ok(now + chrono::TimeDelta::seconds(delay))
}

/// `course_paces.published.find_each(&:create_publish_progress)` (`ContextModulesController#reorder`).
pub(crate) async fn republish_all(
    pool: &canvas_db::PgPool,
    course: &CourseRow,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    if !course_has_course_paces_setting(course) {
        return Ok(());
    }
    let paces = cpdb::published_paces(pool, course.id).await.map_err(Fallback::after_write)?;
    if paces.is_empty() {
        return Ok(());
    }
    let run_at = publish_run_at(pool, now).await?;
    for (pace_id, _) in paces {
        crate::routes::pacing::enqueue_course_pace_publish(pool, pace_id, None, run_at, now).await?;
    }
    Ok(())
}
