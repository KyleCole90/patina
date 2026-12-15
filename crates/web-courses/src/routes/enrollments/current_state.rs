//! `EnrollmentState#ensure_current_state`: a read that finds a stale
//! `enrollment_states` row recalculates and saves it first, as Rails does
//! inside `Enrollment#state_based_on_date` and `#readable_state_based_on_date`.

pub use canvas_web_core::routes::enrollments::current_state::*;
use canvas_db::enrollment_state_rows as rows;
use canvas_db::enrollments_store as store;
use canvas_db::PgPool;
use chrono::NaiveDateTime;

use crate::api::Fallback;

/// Compute the state without saving it while a caller is still rendering.
pub(crate) async fn preview_current(pool: &PgPool, enrollment_id: i64, now: NaiveDateTime) -> Result<Current, Fallback> {
    let e = rows::enrollment_with_state(pool, enrollment_id).await?.ok_or(Fallback::NOT_FOUND)?;
    Ok(recalculate(pool, &e, now, false, false).await?.0)
}

/// [`ending_of`] for an enrollment of `course`, read before any write.
pub(crate) async fn temporary_ending(
    pool: &PgPool,
    course: &store::CourseRow,
    enrollment_id: i64,
) -> Result<(super::callbacks::Event, &'static str), Fallback> {
    let e = store::enrollment_in_course(pool, course.id, enrollment_id).await?.ok_or(Fallback::NOT_FOUND)?;
    ending_of(pool, &e).await
}
