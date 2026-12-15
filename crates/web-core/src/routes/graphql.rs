//! The part of `routes::graphql` other areas use; the rest is in
//! rust/crates/web-graphql/src/routes/graphql.rs.

pub mod helpers;
pub mod raised;
pub mod ops_wave7;
pub mod ops_wave10;
pub mod ops_discussions;
pub mod ops_w12_writes;
pub use ops_discussions::compute_subscription_hold;
pub use ops_wave7::{StreamTimes, build_topic_stream_item_yaml_keyed};
pub use ops_wave10::regenerate_topic_stream_item;
pub use ops_w12_writes::{finish_graded_remove, plan_graded_remove};
use canvas_flags::Env;
use crate::api::{Call, Fallback};

pub async fn flag_env(call: &Call) -> Result<Env<'_>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    // `Account.site_admin`: created on first use outside production, nil in it
    let site_admin_id = match canvas_db::accounts::special(pool, "site_admin").await.map_err(raised::db_err)? {
        Some(a) => Some(a.id),
        None if call.ctx.app.test_mode => Some(crate::site_admin::id(&call.ctx).await?),
        None => None,
    };
    Ok(Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id,
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    })
}
