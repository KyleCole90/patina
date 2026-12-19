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

/// `PageView.page_view_method` and the settings `store` and
/// `find_for_update` read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// `page_views_enabled?`.
    pub enabled: bool,
    /// `db?`: `store` saves the row (`log`, `pv4` or any other value
    /// generates the page view and saves nothing).
    pub db: bool,
    /// `pv4?`: `find_by` finds nothing.
    pub pv4: bool,
    /// `updates_enabled?` (`skip_pageview_updates` isn't `"true"`).
    pub updates_enabled: bool,
    /// `page_views_store_active_user_counts == "redis"`.
    pub redis_user_counts: bool,
}

pub async fn config(pool: &PgPool) -> Result<Config, sqlx::Error> {
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT name, value FROM public.settings WHERE name IN \
         ('enable_page_views', 'read_from_pv4', 'skip_pageview_updates', 'page_views_store_active_user_counts')",
    )
    .fetch_all(pool)
    .await?;
    let get = |n: &str| rows.iter().find(|(k, _)| k == n).and_then(|(_, v)| v.as_deref());
    let method = match get("enable_page_views").unwrap_or("false") {
        "true" | "cache" => "db",
        m => m,
    };
    Ok(Config {
        enabled: method != "false",
        db: method == "db",
        pv4: method == "pv4" || get("read_from_pv4") == Some("true"),
        updates_enabled: get("skip_pageview_updates") != Some("true"),
        redis_user_counts: get("page_views_store_active_user_counts") == Some("redis"),
    })
}

/// `PageView.user_count_bucket_for_time`: the 5-minute `active_users:` set.
/// Ruby subtracts whole minutes and seconds, so the fraction stays.
pub fn user_count_bucket(created_at: chrono::DateTime<chrono::Utc>) -> String {
    use chrono::Timelike;
    let back = i64::from(created_at.minute() % 5) * 60 + i64::from(created_at.second());
    let t = created_at - chrono::TimeDelta::seconds(back);
    format!("active_users:{}", t.format("%Y-%m-%dT%H:%M:%S%.3fZ"))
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
    pub user_request: Option<bool>,
    pub render_time: Option<f64>,
    pub user_agent: Option<&'a str>,
    pub http_method: &'a str,
    pub remote_ip: Option<&'a str>,
    pub asset_user_access_id: Option<i64>,
    pub participated: Option<bool>,
    pub now: NaiveDateTime,
}

pub async fn insert(pool: &PgPool, pv: &NewPageView<'_>) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, pv.account_id).await?;
    sqlx::query(
        "INSERT INTO page_views
         (request_id, session_id, user_id, real_user_id, account_id, developer_key_id,
          url, context_type, context_id, controller, action, interaction_seconds,
          user_request, render_time, user_agent, http_method, remote_ip,
          asset_user_access_id, participated, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, 5.0,
                 $12, $13, $14, $15, $16, $18, $19, $17, $17)",
    )
    .bind(pv.request_id)
    .bind(pv.session_id)
    .bind(scope.stored(pv.user_id)?)
    .bind(scope.stored_opt(pv.real_user_id)?)
    .bind(scope.stored(pv.account_id)?)
    .bind(scope.stored_opt(pv.developer_key_id)?)
    .bind(pv.url)
    .bind(pv.context_type)
    .bind(scope.stored_opt(pv.context_id)?)
    .bind(pv.controller)
    .bind(pv.action)
    .bind(pv.user_request)
    .bind(pv.render_time)
    .bind(pv.user_agent)
    .bind(pv.http_method)
    .bind(pv.remote_ip)
    .bind(pv.now)
    .bind(scope.stored_opt(pv.asset_user_access_id)?)
    .bind(pv.participated)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// `developer_key.unified_tool_id` (the `utid` meta header).
pub async fn unified_tool_id(pool: &PgPool, developer_key_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT unified_tool_id FROM developer_keys WHERE id = $1")
        .bind(developer_key_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// `user.profile`'s id, inserting the row `build_profile` made when there
/// is none (the page view's `belongs_to :context` autosaves it).
pub async fn user_profile_id(pool: &PgPool, user_id: i64) -> Result<i64, sqlx::Error> {
    if let Some(id) = existing_user_profile_id(pool, user_id).await? {
        return Ok(id);
    }
    { let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?; let __raw = sqlx::query_scalar("INSERT INTO user_profiles (user_id) VALUES ($1) RETURNING id")
        .bind(scope.stored(user_id)?)
        .fetch_one(&mut *scope.tx)
        .await?; let __r = scope.returned(__raw)?; scope.tx.commit().await?; Ok(__r) }
}

/// The row `find_for_update` loads.
#[derive(sqlx::FromRow)]
pub struct Found {
    pub user_id: i64,
    pub interaction_seconds: Option<f64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub context_id: Option<i64>,
    pub participated: Option<bool>,
    pub asset_user_access_id: Option<i64>,
}

pub async fn find(pool: &PgPool, request_id: &str) -> Result<Option<Found>, sqlx::Error> {
    sqlx::query_as(
        "SELECT user_id, interaction_seconds, created_at, updated_at, context_id, participated, asset_user_access_id \
         FROM page_views WHERE request_id = $1 LIMIT 1",
    )
    .bind(request_id)
    .fetch_optional(pool)
    .await
}

/// `user.profile`'s id when the row exists.
pub async fn existing_user_profile_id(pool: &PgPool, user_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM user_profiles WHERE user_id = $1 ORDER BY id LIMIT 1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
}

/// Whether `get_context`'s `api_find` finds the context: `Course.active`,
/// `Account.active`, `Group.active`, `User.active`, any `CourseSection`.
pub async fn context_exists(pool: &PgPool, context_type: &str, id: i64) -> Result<bool, sqlx::Error> {
    let sql = match context_type {
        "Course" => "SELECT EXISTS(SELECT 1 FROM courses WHERE id = $1 AND workflow_state <> 'deleted')",
        "Account" => "SELECT EXISTS(SELECT 1 FROM accounts WHERE id = $1 AND workflow_state <> 'deleted')",
        "Group" => "SELECT EXISTS(SELECT 1 FROM groups WHERE id = $1 AND workflow_state <> 'deleted')",
        "User" => "SELECT EXISTS(SELECT 1 FROM users WHERE id = $1 AND workflow_state <> 'deleted')",
        "CourseSection" => "SELECT EXISTS(SELECT 1 FROM course_sections WHERE id = $1)",
        _ => return Ok(false),
    };
    sqlx::query_scalar(sql).bind(id).fetch_one(pool).await
}

/// `do_update` then `store`'s save: the columns an interaction update
/// changes (`cap_interaction_seconds` caps the seconds at 10 minutes).
pub async fn update_interaction(
    pool: &PgPool,
    request_id: &str,
    interaction_seconds: f64,
    account_id: i64,
    developer_key_id: Option<i64>,
    context: Option<(&str, i64)>,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, account_id).await?;
    let __res = {
    sqlx::query(
        "UPDATE page_views SET interaction_seconds = LEAST($2, 600.0), updated_at = $3, \
         account_id = $4, developer_key_id = $5, \
         context_type = COALESCE($6, context_type), context_id = COALESCE($7, context_id) \
         WHERE request_id = $1",
    )
    .bind(request_id)
    .bind(interaction_seconds)
    .bind(now)
    .bind(scope.stored(account_id)?)
    .bind(scope.stored_opt(developer_key_id)?)
    .bind(context.map(|c| c.0))
    .bind(context.map(|c| c.1))
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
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
    fn user_count_bucket_rounds_down_to_five_minutes() {
        let t = chrono::DateTime::parse_from_rfc3339("2026-12-01T03:43:28.512Z").unwrap().with_timezone(&chrono::Utc);
        assert_eq!(user_count_bucket(t), "active_users:2026-12-01T03:40:00.512Z");
    }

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

/// `user.root_account_ids` mapped to account uuids, in array order.
pub async fn user_root_account_uuids(pool: &PgPool, user_id: i64) -> Result<Vec<String>, sqlx::Error> {
    let uuids: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT a.uuid FROM users u CROSS JOIN LATERAL unnest(COALESCE(u.root_account_ids, '{}')) WITH ORDINALITY r(id, n) \
         JOIN accounts a ON a.id = r.id WHERE u.id = $1 ORDER BY r.n",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(uuids.into_iter().flatten().collect())
}
