//! `page_views` inserts and `enable_page_views` mode detection, matching
//! `PageView` (`app/models/page_view.rb`).

use chrono::NaiveDateTime;
use sqlx::PgPool;

/// How `PageView.page_view_method` + `pv4?` + `store_page_view_to_user_counts`
/// behave for the current settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageViewMode {
    Disabled,
    /// `enable_page_views` is `"db"`, `"true"`, or `"cache"`, `read_from_pv4` is
    /// not `"true"`, and `page_views_store_active_user_counts` is not `"redis"`.
    Db,
    /// `"pv4"`, `"log"`, `read_from_pv4 == "true"`, or redis active user counts.
    Unsupported,
}

pub async fn mode(pool: &PgPool) -> Result<PageViewMode, sqlx::Error> {
    let setting = crate::settings::get(pool, "enable_page_views").await?;
    let Some(val) = setting.as_deref() else {
        return Ok(PageViewMode::Disabled);
    };
    if val == "false" {
        return Ok(PageViewMode::Disabled);
    }
    if !matches!(val, "db" | "true" | "cache") {
        return Ok(PageViewMode::Unsupported);
    }
    if crate::settings::get(pool, "read_from_pv4").await?.as_deref() == Some("true") {
        return Ok(PageViewMode::Unsupported);
    }
    if crate::settings::get(pool, "page_views_store_active_user_counts")
        .await?
        .as_deref()
        == Some("redis")
    {
        return Ok(PageViewMode::Unsupported);
    }
    Ok(PageViewMode::Db)
}

pub struct NewPageView<'a> {
    pub request_id: &'a str,
    pub session_id: Option<&'a str>,
    pub user_id: i64,
    pub real_user_id: Option<i64>,
    pub account_id: i64,
    pub developer_key_id: Option<i64>,
    pub url: &'a str,
    pub context_type: Option<&'a str>,
    pub context_id: Option<i64>,
    pub controller: Option<&'a str>,
    pub action: Option<&'a str>,
    pub user_request: bool,
    pub render_time: f64,
    pub user_agent: Option<&'a str>,
    pub http_method: &'a str,
    pub remote_ip: Option<&'a str>,
    pub now: NaiveDateTime,
}

pub async fn insert(pool: &PgPool, pv: &NewPageView<'_>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO public.page_views
         (request_id, session_id, user_id, real_user_id, account_id, developer_key_id,
          url, context_type, context_id, controller, action, interaction_seconds,
          user_request, render_time, user_agent, http_method, remote_ip,
          created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, 5.0,
                 $12, $13, $14, $15, $16, $17, $17)",
    )
    .bind(pv.request_id)
    .bind(pv.session_id)
    .bind(pv.user_id)
    .bind(pv.real_user_id)
    .bind(pv.account_id)
    .bind(pv.developer_key_id)
    .bind(pv.url)
    .bind(pv.context_type)
    .bind(pv.context_id)
    .bind(pv.controller)
    .bind(pv.action)
    .bind(pv.user_request)
    .bind(pv.render_time)
    .bind(pv.user_agent)
    .bind(pv.http_method)
    .bind(pv.remote_ip)
    .bind(pv.now)
    .execute(pool)
    .await?;
    Ok(())
}

/// `LoggingFilter.filter_uri(url)[0, 255]` (`lib/logging_filter.rb`).
pub fn filter_uri(url: &str) -> String {
    const FILTERED: &[&str] = &[
        "password",
        "old_password",
        "password_confirmation",
        "auth_password",
        "access_token",
        "api_key",
        "client_secret",
        "fb_sig_friends",
        "refresh_token",
        "session_token",
        "pseudonym[password]",
        "pseudonym_session[password]",
        "login[password]",
        "login[old_password]",
    ];
    let filtered = match url.split_once('?') {
        None => url.to_string(),
        Some((base, query)) => {
            let mut out = String::with_capacity(url.len());
            out.push_str(base);
            out.push('?');
            for (i, part) in query.split('&').enumerate() {
                if i > 0 {
                    out.push('&');
                }
                if let Some((k, v)) = part.split_once('=')
                    && !v.is_empty()
                    && FILTERED.contains(&k)
                {
                    out.push_str(k);
                    out.push_str("=[FILTERED]");
                } else {
                    out.push_str(part);
                }
            }
            out
        }
    };
    filtered.chars().take(255).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_uri_redacts_secrets_and_truncates() {
        assert_eq!(
            filter_uri("http://127.0.0.1:3000/api/v1/users/self/history?password=secret&page=2&access_token=abc"),
            "http://127.0.0.1:3000/api/v1/users/self/history?password=[FILTERED]&page=2&access_token=[FILTERED]"
        );
        let long = format!("http://example.com/{}", "a".repeat(300));
        assert_eq!(filter_uri(&long).chars().count(), 255);
    }
}
