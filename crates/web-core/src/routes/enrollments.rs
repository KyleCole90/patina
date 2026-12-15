//! The part of `routes::enrollments` other areas use; the rest is in
//! rust/crates/web-courses/src/routes/enrollments.rs.

pub mod api;
pub use api::compute_enrollment_state;
pub mod callbacks;
pub mod current_state;
use crate::api::Fallback;

/// [`create_publish_progresses`] outside a request.
pub async fn create_publish_progresses_at(pool: &canvas_db::PgPool, now: chrono::NaiveDateTime, pace_ids: &[i64]) -> Result<(), Fallback> {
    if pace_ids.is_empty() {
        return Ok(());
    }
    let secs: i64 = canvas_db::settings::get(pool, "course_pace_publish_interval")
        .await
        .map_err(Fallback::after_write)?
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(300);
    for &id in pace_ids {
        crate::routes::pacing::enqueue_course_pace_publish(pool, id, None, now + chrono::TimeDelta::seconds(secs), now)
            .await
            .map_err(Fallback::after_write)?;
    }
    Ok(())
}

/// `CanvasSlug.generate_securish_uuid`: 40 random alphanumerics (`Enrollment#assign_uuid`).
pub fn random_uuid() -> String {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut buf = [0u8; 40];
    getrandom::fill(&mut buf).expect("OS randomness");
    buf.iter().map(|&b| ALPHABET[(b as usize) % ALPHABET.len()] as char).collect()
}
