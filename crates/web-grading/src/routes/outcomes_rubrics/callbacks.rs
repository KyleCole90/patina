//! LearningOutcome and OutcomeProficiency callbacks shared with GraphQL and grading.
pub use canvas_web_core::routes::outcomes_rubrics::callbacks::*;
use super::common::Perm;
use crate::api::{Call, Fallback, raised::db_err};
use canvas_db::graphql_w12_outcomes as wdb;
use chrono::NaiveDateTime;

pub(super) async fn update_mastery_scales(
    call: &Call,
    perm: &Perm<'_>,
    scope: (&str, i64),
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    use super::common::{ContextObj, resolved_outcome_proficiency};
    use canvas_db::outcomes_rubrics_rows as db;
    let pool = call.ctx.app.db.default_pool();
    let rubrics = wdb::updateable_rubrics(pool, None, Some(scope)).await.map_err(db_err)?;
    for rubric in &rubrics {
        let ctx = match (rubric.context_type.as_deref(), rubric.context_id) {
            (Some("Course"), Some(id)) => db::find_course(pool, id).await.map_err(db_err)?.map(ContextObj::Course),
            (Some("Account"), Some(id)) => db::find_account(pool, id)
                .await
                .map_err(db_err)?
                .map(ContextObj::Account),
            _ => None,
        };
        let Some(ctx) = ctx else { continue };
        let Some(scale) = resolved_outcome_proficiency(call, perm, &ctx)
            .await
            .map_err(Fallback::after_write)?
        else {
            continue;
        };
        let mut ids = super::rubrics_writes::IdGen::new(rubric.id);
        update_criteria(pool, rubric, now, |criterion| {
            apply_mastery_scale(criterion, &scale, &mut ids);
        })
        .await
        .map_err(Fallback::after_write)?;
    }
    Ok(())
}
