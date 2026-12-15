//! The part of `routes::lti::context_controls` other areas use; the rest is in
//! rust/crates/web-lti/src/routes/lti/context_controls.rs.

use canvas_db::lti_gates_rows as rows;

use super::Env;
use crate::api::Fallback;

/// `invalidate_navigation_cache_for_deployments`: deletes the `Rails.cache`
/// `Lti::NavigationCache` key in Redis (a no-op in `test_mode`).
pub async fn nav_cache_ok(e: &Env<'_>, deployment_ids: &[i64]) -> Result<(), Fallback> {
    invalidate_tool_cache(e.pool, e.call.ctx.app.test_mode, e.shard, deployment_ids).await
}

pub async fn invalidate_tool_cache(
    pool: &canvas_db::PgPool, test_mode: bool, shard: i64, deployment_ids: &[i64],
) -> Result<(), Fallback> {
    if test_mode {
        return Ok(());
    }
    for id in deployment_ids {
        if rows::tool_uses_cached_placements(pool, *id).await? {
            if let Some(tool) = canvas_db::lti_rows::find_external_tool(pool, *id).await? {
                if let Some(ts) = canvas_db::lti_reg_rows::account_updated_at(pool, tool.root_account_id).await? {
                    super::reg_services::invalidate_navigation_cache(false, shard, tool.root_account_id, ts);
                }
            }
        }
    }
    Ok(())
}
