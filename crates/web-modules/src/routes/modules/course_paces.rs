//! `ContentTag#update_course_pace_module_items` (`app/models/content_tag.rb:819`),
//! the `after_save` every module item save runs. With `enable_course_paces`
//! set, each published pace of the course keeps one `course_pace_module_items`
//! row per assignable item, and republishes when the item set or its order
//! changes.

pub use canvas_web_core::routes::modules::course_paces::*;
use canvas_db::module_course_paces as cpdb;
use canvas_db::modules_rows::CourseRow;
use chrono::NaiveDateTime;

use super::course_has_course_paces_setting;
use crate::api::Fallback;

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
