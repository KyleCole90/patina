pub use canvas_flags::policy::PolicyFlags;
use canvas_flags::{Env, Target};

/// `context.feature_enabled?(name)` for a context this request already read.
pub async fn enabled(
    ctx: &crate::ctx::Ctx,
    context: canvas_db::feature_flags::ContextRef,
    name: &str,
) -> Result<bool, crate::api::Fallback> {
    use crate::api::raised::db_err;
    let app = &ctx.app;
    let env = Env {
        pool: app.db.default_pool(),
        registry: &app.flags,
        site_admin_id: Some(crate::site_admin::id(ctx).await?),
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: app.test_mode,
    };
    let target = Target::existing(&env, context).await.map_err(db_err)?;
    env.feature_enabled(&target, name).await.map_err(db_err)
}
