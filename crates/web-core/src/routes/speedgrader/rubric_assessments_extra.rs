//! The part of `routes::speedgrader::rubric_assessments_extra` other areas use; the rest is in
//! rust/crates/web-submissions/src/routes/speedgrader/rubric_assessments_extra.rs.

use crate::api::Fallback;

pub async fn enqueue_student_outcome_rollup(
    pool: &canvas_db::PgPool,
    course_id: i64,
    student_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_jobs::ruby::{PerformableMethod, RubyJob, RubyOptions, RubyValue};
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_class("Outcomes::StudentOutcomeRollupCalculationService", "call")
            .kwarg("course_id", RubyValue::Int(course_id))
            .kwarg("student_id", RubyValue::Int(student_id)),
    );
    let opts = RubyOptions {
        run_at: Some(now + chrono::Duration::minutes(1)),
        singleton: Some(format!("calculate_for_student:{course_id}:{student_id}")),
        on_conflict: Some(canvas_jobs::queue::OnConflict::Overwrite),
        ..Default::default()
    };
    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
}
