//! `PluginSetting.settings_for_plugin(:graphql_tuning)`'s source row.

use sqlx::PgPool;

/// Whether an enabled `graphql_tuning` row overrides the plugin's defaults.
pub async fn graphql_tuning_overridden(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, i32>("SELECT 1 FROM public.plugin_settings WHERE name = 'graphql_tuning' AND disabled IS NOT TRUE LIMIT 1")
        .fetch_optional(pool)
        .await
        .map(|r| r.is_some())
}
