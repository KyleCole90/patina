//! `Lti::ToolProxyService#process_tool_proxy_json` writes for
//! initial installation and `lti/tool_proxy#accept_update`, in one transaction the caller
//! commits or rolls back after the acknowledgement call.

use chrono::NaiveDateTime;
use sqlx::{PgPool, Postgres, Transaction};

/// `create_product_family`: the row to insert when no family matches.
pub struct FamilySpec {
    pub developer_key_id: Option<i64>,
    pub vendor_code: String,
    pub product_code: String,
    pub vendor_name: Option<String>,
    pub vendor_description: Option<String>,
    pub website: Option<String>,
    pub vendor_email: Option<String>,
    pub root_account_id: i64,
}

pub enum Installation {
    New { guid: String, registration_url: Option<String> },
    Existing(i64),
}

/// `create_tool_proxy`'s assignments.
pub struct ProxySpec {
    pub installation: Installation,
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

/// DeveloperKey.by_cached_vendor_code must include the installing key,
/// or be empty when installing without one.
pub async fn vendor_matches(pool: &PgPool, vendor: &str, key: Option<i64>) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT CASE WHEN $2::bigint IS NULL THEN count(*)=0 ELSE count(*) FILTER (WHERE id=$2)>0 END
                       FROM public.developer_keys WHERE vendor_code=$1",
    )
    .bind(vendor)
    .bind(key)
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

/// Re-registration only saves a proposal. Installation waits for acceptance.
pub async fn save_pending_update(
    pool: &PgPool,
    id: i64,
    pending: &str,
    subscription: Option<&str>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.lti_tool_proxies SET update_payload = $1, updated_at = CASE WHEN update_payload IS DISTINCT FROM $1 THEN $2 ELSE updated_at END, subscription_id=$4 WHERE id=$3")
        .bind(pending).bind(now).bind(id).bind(subscription).execute(pool).await?;
    Ok(())
}

pub struct ToolProxyUpdateTx(Transaction<'static, Postgres>);

impl ToolProxyUpdateTx {
    pub async fn begin(pool: &PgPool) -> Result<Self, sqlx::Error> {
        Ok(Self(pool.begin().await?))
    }

    pub async fn commit(self) -> Result<(), sqlx::Error> {
        self.0.commit().await
    }

    pub async fn set_subscription(&mut self, id: i64, subscription: Option<&str>) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE public.lti_tool_proxies SET subscription_id=$2 WHERE id=$1")
            .bind(id)
            .bind(subscription)
            .execute(&mut *self.0)
            .await?;
        Ok(())
    }

    pub async fn rollback(self) -> Result<(), sqlx::Error> {
        self.0.rollback().await
    }

    /// Product family, tool proxy, resources and binding, in Rails' order.
    pub async fn apply(&mut self, u: &ToolProxyUpdate) -> Result<Result<i64, Vec<&'static str>>, sqlx::Error> {
        // first_or_create! validates only newly created rows. Return the
        // missing fields in model order so the caller can roll back and render.
        let blank = |fields: &[(&'static str, &str)]| {
            fields
                .iter()
                .filter_map(|(key, value)| value.trim().is_empty().then_some(*key))
                .collect::<Vec<_>>()
        };
        let tx = &mut self.0;
        let f = &u.family;
        let family_id: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM public.lti_product_families
             WHERE vendor_code = $1 AND product_code = $2 AND developer_key_id IS NOT DISTINCT FROM $3 ORDER BY id LIMIT 1",
        )
        .bind(&f.vendor_code)
        .bind(&f.product_code)
        .bind(f.developer_key_id)
        .fetch_optional(&mut **tx)
        .await?;
        let family_id = match family_id {
            Some(id) => id,
            None => {
                let missing = blank(&[
                    ("vendor_code", &f.vendor_code),
                    ("product_code", &f.product_code),
                    ("vendor_name", f.vendor_name.as_deref().unwrap_or("")),
                ]);
                if !missing.is_empty() {
                    return Ok(Err(missing));
                }
                sqlx::query_scalar(
                    "INSERT INTO public.lti_product_families (vendor_code, product_code, vendor_name,
                        vendor_description, website, vendor_email, root_account_id, created_at, updated_at, developer_key_id)
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8,$9) RETURNING id",
                )
                .bind(&f.vendor_code)
                .bind(&f.product_code)
                .bind(&f.vendor_name)
                .bind(&f.vendor_description)
                .bind(&f.website)
                .bind(&f.vendor_email)
                .bind(f.root_account_id)
                .bind(u.now)
                .bind(f.developer_key_id)
                .fetch_one(&mut **tx)
                .await?
            }
        };

        let p = &u.proxy;
        let missing = blank(&[
            ("shared_secret", &p.shared_secret),
            ("product_version", &p.product_version),
            ("lti_version", &p.lti_version),
        ]);
        if !missing.is_empty() {
            return Ok(Err(missing));
        }
        let proxy_id: i64 = match &p.installation {
            Installation::New { guid, registration_url } => {
                sqlx::query_scalar(
                    "INSERT INTO public.lti_tool_proxies (guid, registration_url, product_family_id,
                    shared_secret, product_version, lti_version, name, description, raw_data,
                    context_id,context_type,workflow_state,created_at,updated_at)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,'disabled',$12,$12) RETURNING id",
                )
                .bind(guid)
                .bind(registration_url)
                .bind(family_id)
                .bind(&p.shared_secret)
                .bind(&p.product_version)
                .bind(&p.lti_version)
                .bind(&p.name)
                .bind(&p.description)
                .bind(&p.raw_data)
                .bind(u.context_id)
                .bind(u.context_type)
                .bind(u.now)
                .fetch_one(&mut **tx)
                .await?
            }
            Installation::Existing(id) => {
                sqlx::query(
                    "UPDATE public.lti_tool_proxies SET registration_url = NULL, product_family_id = $2,
                shared_secret = $3, product_version = $4, lti_version = $5, name = $6, description = $7,
                raw_data = $8, update_payload = NULL, updated_at = $9, context_id=$10, context_type=$11
             WHERE id = $1",
                )
                .bind(id)
                .bind(family_id)
                .bind(&p.shared_secret)
                .bind(&p.product_version)
                .bind(&p.lti_version)
                .bind(&p.name)
                .bind(&p.description)
                .bind(&p.raw_data)
                .bind(u.now)
                .bind(u.context_id)
                .bind(u.context_type)
                .execute(&mut **tx)
                .await?;

                *id
            }
        };
        // `process_resources`
        let codes: Vec<String> = u.resources.iter().map(|r| r.code.clone()).collect();
        let stale: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM public.lti_resource_handlers WHERE tool_proxy_id = $1 AND NOT (resource_type_code = ANY($2))",
        )
        .bind(proxy_id)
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
            .bind(proxy_id)
            .bind(&r.code)
            .fetch_optional(&mut **tx)
            .await?;
            let rh = match found {
                Some(id) => id,
                None => {
                    let missing = blank(&[("resource_type_code", &r.code), ("name", &r.name)]);
                    if !missing.is_empty() {
                        return Ok(Err(missing));
                    }
                    sqlx::query_scalar(
                        "INSERT INTO public.lti_resource_handlers (resource_type_code, name, description, icon_info,
                            tool_proxy_id, created_at, updated_at)
                         VALUES ($1, $2, $3, $4, $5, $6, $6) RETURNING id",
                    )
                    .bind(&r.code)
                    .bind(&r.name)
                    .bind(&r.description)
                    .bind(&r.icon_info)
                    .bind(proxy_id)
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
                        let missing = blank(&[("message_type", &m.message_type), ("launch_path", &m.launch_path)]);
                        if !missing.is_empty() {
                            return Ok(Err(missing));
                        }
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
                        .bind(proxy_id)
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
        .bind(proxy_id)
        .bind(u.now)
        .execute(&mut **tx)
        .await?;
        Ok(Ok(proxy_id))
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
