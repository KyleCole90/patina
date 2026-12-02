//! `Lti::ToolProxyService#process_tool_proxy_json` writes for
//! `lti/tool_proxy#accept_update`, run in one transaction that the caller
//! commits or rolls back after the acknowledgement call.

use chrono::NaiveDateTime;
use sqlx::{PgPool, Postgres, Transaction};

/// `create_product_family`: the row to insert when no family matches.
pub struct FamilySpec {
    pub vendor_code: String,
    pub product_code: String,
    pub vendor_name: Option<String>,
    pub vendor_description: Option<String>,
    pub website: Option<String>,
    pub vendor_email: Option<String>,
    pub root_account_id: i64,
}

/// `create_tool_proxy`'s assignments.
pub struct ProxySpec {
    pub id: i64,
    pub shared_secret: String,
    pub product_version: String,
    pub lti_version: String,
    pub name: Option<String>,
    pub description: Option<String>,
    /// YAML, as `serialize :raw_data` dumps it.
    pub raw_data: String,
}

/// `create_placements`: placements outside `keep` are destroyed, then each
/// of `create` is found or created.
pub struct PlacementSpec {
    pub keep: Vec<String>,
    pub create: Vec<String>,
}

pub struct MessageSpec {
    pub message_type: String,
    pub launch_path: String,
    pub capabilities: Option<String>,
    pub parameters: Option<String>,
    pub placements: PlacementSpec,
}

pub struct ResourceSpec {
    pub code: String,
    pub name: String,
    pub description: Option<String>,
    pub icon_info: Option<String>,
    pub messages: Vec<MessageSpec>,
}

pub struct ToolProxyUpdate {
    pub family: FamilySpec,
    pub proxy: ProxySpec,
    pub resources: Vec<ResourceSpec>,
    pub context_id: i64,
    pub context_type: &'static str,
    pub now: NaiveDateTime,
}

/// `ProductFamily.where(vendor_code:, product_code:, developer_key: nil).first`
pub async fn find_product_family(pool: &PgPool, vendor_code: &str, product_code: &str) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.lti_product_families
         WHERE vendor_code = $1 AND product_code = $2 AND developer_key_id IS NULL ORDER BY id LIMIT 1",
    )
    .bind(vendor_code)
    .bind(product_code)
    .fetch_optional(pool)
    .await
}

/// `DeveloperKey.by_cached_vendor_code(vendor_code).present?`
pub async fn vendor_has_developer_keys(pool: &PgPool, vendor_code: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.developer_keys WHERE vendor_code = $1)")
        .bind(vendor_code)
        .fetch_one(pool)
        .await
}

/// `validates :guid, uniqueness: true` against the other proxies.
pub async fn guid_taken(pool: &PgPool, guid: &str, id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.lti_tool_proxies WHERE guid = $1 AND id <> $2)")
        .bind(guid)
        .bind(id)
        .fetch_one(pool)
        .await
}

/// `ToolSetting.where(tool_proxy:).first`: its id and `custom` YAML.
pub async fn first_tool_setting(pool: &PgPool, tool_proxy_id: i64) -> Result<Option<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT id, custom FROM public.lti_tool_settings WHERE tool_proxy_id = $1 ORDER BY id LIMIT 1")
        .bind(tool_proxy_id)
        .fetch_optional(pool)
        .await
}

pub struct ToolProxyUpdateTx(Transaction<'static, Postgres>);

impl ToolProxyUpdateTx {
    pub async fn begin(pool: &PgPool) -> Result<Self, sqlx::Error> {
        Ok(Self(pool.begin().await?))
    }

    pub async fn commit(self) -> Result<(), sqlx::Error> {
        self.0.commit().await
    }

    pub async fn rollback(self) -> Result<(), sqlx::Error> {
        self.0.rollback().await
    }

    /// Product family, tool proxy, resources and binding, in Rails' order.
    pub async fn apply(&mut self, u: &ToolProxyUpdate) -> Result<(), sqlx::Error> {
        let tx = &mut self.0;
        let f = &u.family;
        let family_id: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM public.lti_product_families
             WHERE vendor_code = $1 AND product_code = $2 AND developer_key_id IS NULL ORDER BY id LIMIT 1",
        )
        .bind(&f.vendor_code)
        .bind(&f.product_code)
        .fetch_optional(&mut **tx)
        .await?;
        let family_id = match family_id {
            Some(id) => id,
            None => {
                let Some(vendor_name) = &f.vendor_name else {
                    return Err(sqlx::Error::Protocol("product family without vendor_name".into()));
                };
                sqlx::query_scalar(
                    "INSERT INTO public.lti_product_families (vendor_code, product_code, vendor_name,
                        vendor_description, website, vendor_email, root_account_id, created_at, updated_at)
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8) RETURNING id",
                )
                .bind(&f.vendor_code)
                .bind(&f.product_code)
                .bind(vendor_name)
                .bind(&f.vendor_description)
                .bind(&f.website)
                .bind(&f.vendor_email)
                .bind(f.root_account_id)
                .bind(u.now)
                .fetch_one(&mut **tx)
                .await?
            }
        };

        let p = &u.proxy;
        sqlx::query(
            "UPDATE public.lti_tool_proxies SET registration_url = NULL, product_family_id = $2,
                shared_secret = $3, product_version = $4, lti_version = $5, name = $6, description = $7,
                raw_data = $8, update_payload = NULL, updated_at = $9
             WHERE id = $1",
        )
        .bind(p.id)
        .bind(family_id)
        .bind(&p.shared_secret)
        .bind(&p.product_version)
        .bind(&p.lti_version)
        .bind(&p.name)
        .bind(&p.description)
        .bind(&p.raw_data)
        .bind(u.now)
        .execute(&mut **tx)
        .await?;

        // `process_resources`
        let codes: Vec<String> = u.resources.iter().map(|r| r.code.clone()).collect();
        let stale: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM public.lti_resource_handlers WHERE tool_proxy_id = $1 AND NOT (resource_type_code = ANY($2))",
        )
        .bind(p.id)
        .bind(&codes)
        .fetch_all(&mut **tx)
        .await?;
        for rh in stale {
            sqlx::query(
                "DELETE FROM public.lti_resource_placements WHERE message_handler_id IN
                    (SELECT id FROM public.lti_message_handlers WHERE resource_handler_id = $1)",
            )
            .bind(rh)
            .execute(&mut **tx)
            .await?;
            sqlx::query("DELETE FROM public.lti_message_handlers WHERE resource_handler_id = $1")
                .bind(rh)
                .execute(&mut **tx)
                .await?;
            sqlx::query("DELETE FROM public.lti_resource_handlers WHERE id = $1").bind(rh).execute(&mut **tx).await?;
        }
        for r in &u.resources {
            let found: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM public.lti_resource_handlers WHERE tool_proxy_id = $1 AND resource_type_code = $2 ORDER BY id LIMIT 1",
            )
            .bind(p.id)
            .bind(&r.code)
            .fetch_optional(&mut **tx)
            .await?;
            let rh = match found {
                Some(id) => id,
                None => {
                    sqlx::query_scalar(
                        "INSERT INTO public.lti_resource_handlers (resource_type_code, name, description, icon_info,
                            tool_proxy_id, created_at, updated_at)
                         VALUES ($1, $2, $3, $4, $5, $6, $6) RETURNING id",
                    )
                    .bind(&r.code)
                    .bind(&r.name)
                    .bind(&r.description)
                    .bind(&r.icon_info)
                    .bind(p.id)
                    .bind(u.now)
                    .fetch_one(&mut **tx)
                    .await?
                }
            };
            let types: Vec<String> = r.messages.iter().map(|m| m.message_type.clone()).collect();
            sqlx::query(
                "DELETE FROM public.lti_resource_placements WHERE message_handler_id IN
                    (SELECT id FROM public.lti_message_handlers WHERE resource_handler_id = $1 AND NOT (message_type = ANY($2)))",
            )
            .bind(rh)
            .bind(&types)
            .execute(&mut **tx)
            .await?;
            sqlx::query("DELETE FROM public.lti_message_handlers WHERE resource_handler_id = $1 AND NOT (message_type = ANY($2))")
                .bind(rh)
                .bind(&types)
                .execute(&mut **tx)
                .await?;
            for m in &r.messages {
                let found: Option<i64> = sqlx::query_scalar(
                    "SELECT id FROM public.lti_message_handlers WHERE resource_handler_id = $1 AND message_type = $2 ORDER BY id LIMIT 1",
                )
                .bind(rh)
                .bind(&m.message_type)
                .fetch_optional(&mut **tx)
                .await?;
                let mh = match found {
                    Some(id) => id,
                    None => {
                        sqlx::query_scalar(
                            "INSERT INTO public.lti_message_handlers (message_type, launch_path, capabilities, parameters,
                                resource_handler_id, tool_proxy_id, created_at, updated_at)
                             VALUES ($1, $2, $3, $4, $5, $6, $7, $7) RETURNING id",
                        )
                        .bind(&m.message_type)
                        .bind(&m.launch_path)
                        .bind(&m.capabilities)
                        .bind(&m.parameters)
                        .bind(rh)
                        .bind(p.id)
                        .bind(u.now)
                        .fetch_one(&mut **tx)
                        .await?
                    }
                };
                sqlx::query("DELETE FROM public.lti_resource_placements WHERE message_handler_id = $1 AND NOT (placement = ANY($2))")
                    .bind(mh)
                    .bind(&m.placements.keep)
                    .execute(&mut **tx)
                    .await?;
                for placement in &m.placements.create {
                    sqlx::query(
                        "INSERT INTO public.lti_resource_placements (placement, message_handler_id, created_at, updated_at)
                         SELECT $1, $2, $3, $3 WHERE NOT EXISTS
                            (SELECT 1 FROM public.lti_resource_placements WHERE message_handler_id = $2 AND placement = $1)",
                    )
                    .bind(placement)
                    .bind(mh)
                    .bind(u.now)
                    .execute(&mut **tx)
                    .await?;
                }
            }
        }

        // `create_proxy_binding`
        sqlx::query(
            "INSERT INTO public.lti_tool_proxy_bindings (context_id, context_type, tool_proxy_id, created_at, updated_at, enabled)
             SELECT $1, $2, $3, $4, $4, true WHERE NOT EXISTS (SELECT 1 FROM public.lti_tool_proxy_bindings
                WHERE context_id = $1 AND context_type = $2 AND tool_proxy_id = $3)",
        )
        .bind(u.context_id)
        .bind(u.context_type)
        .bind(p.id)
        .bind(u.now)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    /// `ToolSetting.where(tool_proxy:).first`, read inside the transaction.
    pub async fn first_tool_setting(&mut self, tool_proxy_id: i64) -> Result<Option<(i64, Option<String>)>, sqlx::Error> {
        sqlx::query_as("SELECT id, custom FROM public.lti_tool_settings WHERE tool_proxy_id = $1 ORDER BY id LIMIT 1")
            .bind(tool_proxy_id)
            .fetch_optional(&mut *self.0)
            .await
    }

    /// `first_or_create!` then `update(custom:)` for a proxy with no setting.
    pub async fn create_tool_setting(&mut self, tool_proxy_id: i64, custom: &str, now: NaiveDateTime) -> Result<(), sqlx::Error> {
        sqlx::query("INSERT INTO public.lti_tool_settings (tool_proxy_id, custom, created_at, updated_at) VALUES ($1, $2, $3, $3)")
            .bind(tool_proxy_id)
            .bind(custom)
            .bind(now)
            .execute(&mut *self.0)
            .await?;
        Ok(())
    }

    pub async fn update_tool_setting_custom(&mut self, id: i64, custom: &str, now: NaiveDateTime) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE public.lti_tool_settings SET custom = $2, updated_at = $3 WHERE id = $1")
            .bind(id)
            .bind(custom)
            .bind(now)
            .execute(&mut *self.0)
            .await?;
        Ok(())
    }
}
