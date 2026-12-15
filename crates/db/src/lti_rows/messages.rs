//! Lti::MessageController lookup by direct handler, proxy update or Lti::Link.
use super::*;

#[derive(FromRow)]
pub struct LaunchMessage {
    pub id: i64,
    pub tool_proxy_id: i64,
    pub name: Option<String>,
    pub launch_path: String,
    pub parameters: Option<String>,
    pub capabilities: Option<String>,
}

pub enum Target<'a> {
    Basic(i64),
    Update(i64),
    Resource(&'a str),
}

pub async fn resolve(
    pool: &PgPool,
    kind: &str,
    id: i64,
    account: i64,
    target: Target<'_>,
) -> Result<Option<(LaunchMessage, Option<String>)>, sqlx::Error> {
    let (handler, proxies, code, url) = match target {
        Target::Basic(i) => (Some(i), Vec::new(), None, None),
        Target::Update(i) => (None, vec![i], Some("instructure.com:default".to_owned()), None),
        Target::Resource(link) => {
            let row: Option<(String, String, String, Option<String>)> = sqlx::query_as(
                "SELECT vendor_code, product_code, resource_type_code, resource_url
                 FROM public.lti_links WHERE resource_link_id = $1 LIMIT 1",
            )
            .bind(link)
            .fetch_optional(pool)
            .await?;
            let Some((vendor, product, code, url)) = row else {
                return Ok(None);
            };
            let accounts: Vec<_> = account_chain(pool, account).await?.into_iter().map(|a| a.id).collect();
            let mut proxies = find_proxies_for_context(pool, kind, id, &accounts, true).await?;
            proxies.retain(|p| p.vendor_code == vendor && p.product_code == product);
            proxies.sort_by_key(|p| {
                if p.context_type == kind && p.context_id == id {
                    0
                } else {
                    accounts.iter().position(|a| *a == p.context_id).map_or(usize::MAX, |n| n + 1)
                }
            });
            (None, proxies.into_iter().map(|p| p.id).collect(), Some(code), url)
        }
    };
    let ty = if matches!(target, Target::Update(_)) {
        "ToolProxyUpdateRequest"
    } else {
        "basic-lti-launch-request"
    };
    let message = sqlx::query_as::<_, LaunchMessage>(
        "SELECT mh.id, rh.tool_proxy_id, rh.name, mh.launch_path, mh.parameters, mh.capabilities
         FROM public.lti_message_handlers mh
         JOIN public.lti_resource_handlers rh ON rh.id = mh.resource_handler_id
         WHERE mh.id = $1 OR (rh.tool_proxy_id = ANY($2) AND rh.resource_type_code = $3 AND mh.message_type = $4)
         ORDER BY array_position($2, rh.tool_proxy_id), mh.id LIMIT 1",
    )
    .bind(handler)
    .bind(&proxies)
    .bind(code)
    .bind(ty)
    .fetch_optional(pool)
    .await?;
    Ok(message.map(|m| (m, url)))
}
