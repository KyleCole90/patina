//! PageView::Pv4Client reads the synchronous endpoint on the pv5 service.
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::users_rows::PageViewRow;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use chrono::{DateTime, NaiveDateTime, SecondsFormat};
use serde_json::{Value, json};

use crate::api::{ApiError, Call, Fallback, paginate};
use crate::canvas_http::{self, HttpError};
use crate::routes::grading_content::pv5;
use crate::routes::users::{Perm, profile_api};

pub(crate) struct Batch {
    pub rows: Vec<PageViewRow>,
    current: Option<String>,
    pub(super) next: Option<String>,
}

impl Batch {
    pub(crate) fn links(&self, call: &Call, url: &str, limit: i64) -> String {
        let link = paginate::bookmark_link_header(
            &call.params,
            url,
            limit,
            self.current.as_deref(),
            self.next.as_deref(),
        );
        if url.contains('?') {
            link.replace(&format!("{url}?"), &format!("{url}&"))
        } else {
            link
        }
    }
}

fn iso(time: NaiveDateTime) -> String {
    time.and_utc().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn row(pv: &Value, protocol: &str, base: i64) -> Result<PageViewRow, Fallback> {
    let string = |key: &str| pv[key].as_str().map(str::to_owned);
    let id = |key: &str| {
        let id = pv[key]
            .as_i64()
            .or_else(|| pv[key].as_str()?.parse().ok())?;
        Some(
            if base > 0
                && id / canvas_core::id::IDS_PER_SHARD == base / canvas_core::id::IDS_PER_SHARD
            {
                id - base
            } else {
                id
            },
        )
    };
    let number = |key: &str| pv[key].as_f64().or_else(|| pv[key].as_str()?.parse().ok());
    let host = pv["vhost"].as_str().filter(|v| !v.trim().is_empty());
    let path = pv["http_request"].as_str().filter(|v| !v.trim().is_empty());
    let url = match (host, path) {
        (Some(h), p) => Some(format!("{protocol}://{h}{}", p.unwrap_or(""))),
        (None, Some(p)) => Some(format!("{protocol}:{p}")),
        _ => None,
    };
    let time = pv["timestamp"]
        .as_str()
        .and_then(|v| DateTime::parse_from_rfc3339(v).ok())
        .ok_or_else(|| Fallback::nil_method("iso8601"))?
        .naive_utc();
    Ok(PageViewRow {
        request_id: string("request_id").unwrap_or_default(),
        session_id: string("sessionid"),
        user_id: id("user_id").unwrap_or_default(),
        url,
        context_id: id("canvas_context_id"),
        context_type: string("canvas_context_type"),
        asset_id: id("asset_id"),
        asset_type: string("asset_type"),
        controller: string("controller"),
        action: string("action"),
        interaction_seconds: number("interaction_seconds"),
        created_at: time,
        updated_at: time,
        user_request: pv["user_request"].as_bool(),
        render_time: Some(number("microseconds").unwrap_or_default() / 1_000_000.0),
        user_agent: string("agent").filter(|s| !s.trim().is_empty()),
        asset_user_access_id: id("asset_user_access_id"),
        participated: pv["participated"].as_bool(),
        summarized: pv["summarized"].as_bool(),
        account_id: id("root_account_id"),
        real_user_id: id("real_user_id"),
        http_method: string("http_method").map(|s| s.to_lowercase()),
        remote_ip: string("client_ip"),
        developer_key_id: id("developer_key_id"),
    })
}

// AccountFilter checks the viewer's roles on every subaccount of the
// returned root, even subaccounts the subject isn't associated with.
async fn visible_roots(call: &Call, viewer: i64) -> Result<Vec<i64>, Fallback> {
    let ids = canvas_db::accounts_rows::user_adminable_account_ids(
        call.ctx.app.db.default_pool(),
        viewer,
        false,
    )
    .await?;
    let scope = GroupScope {
        users: vec![UserId(viewer)],
        accounts: ids.iter().copied().map(AccountId).collect(),
        ..Default::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    perm.ask(|p| {
        ids.iter()
            .filter_map(|&id| {
                let account = p.account(AccountId(id));
                let user = Some(UserId(viewer));
                (p.grants(account, user, "view_statistics")
                    || p.grants(account, user, "manage_students"))
                .then_some(account.root.unwrap_or(account.id).0)
            })
            .collect::<Vec<_>>()
    })
    .await
}

async fn error(call: &Call, status: u16) -> Result<Response, Fallback> {
    let (code, message) = match status {
        400 => (
            StatusCode::BAD_REQUEST,
            "Page Views received an invalid or malformed request.",
        ),
        401 | 404 => (StatusCode::NOT_FOUND, "Page Views resource not found."),
        429 => (
            StatusCode::TOO_MANY_REQUESTS,
            "Page Views rate limit exceeded. Please wait and try again.",
        ),
        0 => (
            StatusCode::BAD_GATEWAY,
            "Page Views service is temporarily unavailable.",
        ),
        _ => (
            StatusCode::SERVICE_UNAVAILABLE,
            "Page Views data is not available at this time.",
        ),
    };
    let locale = profile_api::effective_locale(call).await?;
    Ok(call.error(ApiError::Json(
        code,
        json!({"error": crate::i18n::t_inferred(&locale, message, &[])}),
    )))
}

pub(crate) async fn fetch(
    call: &Call,
    user: i64,
    viewer: Option<i64>,
    oldest: Option<crate::time_parse::WideTime>,
    newest: Option<crate::time_parse::WideTime>,
    limit: i64,
    page: Option<&str>,
) -> Result<Result<Batch, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let uri = match pv5::config(call.ctx.app.test_mode) {
        Some(Ok(uri)) => uri.trim_end_matches('/'),
        Some(Err(message)) => {
            return Err(Fallback::raised("URI::InvalidURIError", message.clone()));
        }
        None => return Err(Fallback::nil_method("for_user")),
    };
    if page.is_some_and(paginate::bookmark_page_invalid) {
        return Ok(Err(call.error(paginate::invalid_page())));
    }
    let mark = page
        .and_then(|v| v.strip_prefix("bookmark:"))
        .and_then(paginate::json_token_decode)
        .filter(|v| v.as_array().is_some_and(|a| a.len() == 2));
    let base = crate::session_sync::global_base(pool)
        .await
        .map_err(crate::api::raised::db_err)?;
    let roots = canvas_db::page_views::user_root_account_uuids(pool, user)
        .await?
        .join(",");
    let timestamp = |time: crate::time_parse::WideTime| {
        let date = time.utc_iso();
        format!("{}.{:03}Z", date.trim_end_matches('Z'), time.representative.and_utc().timestamp_subsec_millis())
    };
    let start = timestamp(oldest.unwrap_or_else(|| DateTime::UNIX_EPOCH.naive_utc().into()));
    let end = mark
        .as_ref()
        .and_then(|v| DateTime::parse_from_rfc3339(v[0].as_str()?).ok())
        .map(|t| t.naive_utc().into())
        .or(newest)
        .unwrap_or_else(|| call.ctx.clock.now_naive().into());
    let mut url = format!(
        "{uri}/api/v5/users/{}/page_views?start_time={start}&end_time={}&root_account_uuids={roots}",
        base + user,
        timestamp(end)
    );
    if let Some(id) = mark.as_ref().and_then(|v| v[1].as_str()) {
        url.push_str("&last_page_view_id=");
        url.push_str(&crate::api::params::cgi_escape(id));
    }
    url.push_str(&format!("&limit={limit}"));
    let headers = pv5::headers_for_user(call, viewer.unwrap_or(user)).await?;
    let pairs: Vec<_> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let response = match canvas_http::request_checked(
        "GET",
        &url,
        &pairs,
        &[],
        call.ctx.app.test_mode,
    )
    .await
    {
        Ok(r) => r,
        Err(HttpError::ReadTimeout) => return Ok(Err(error(call, 0).await?)),
        Err(e) => {
            let (class, message) = pv5::http_raised(&e, &url);
            return Err(Fallback::raised(class, message));
        }
    };
    if matches!(response.status, 400 | 401 | 404 | 429) {
        return Ok(Err(error(call, response.status).await?));
    }
    let data = serde_json::from_slice::<Value>(&response.body).unwrap_or_default();
    let Some(views) = data["page_views"].as_array() else {
        return Ok(Err(error(call, 503).await?));
    };
    let protocol = call.origin.split(':').next().unwrap_or("http");
    let mut rows = views
        .iter()
        .map(|v| row(v, protocol, base))
        .collect::<Result<Vec<_>, _>>()?;
    let next = rows.last().filter(|_| rows.len() as i64 >= limit).map(|r| {
        let mark = json!([iso(r.created_at), r.request_id]);
        format!("bookmark:{}", paginate::json_token_encode(&mark))
    });
    if let Some(viewer) = viewer {
        let allowed = visible_roots(call, viewer).await?;
        rows.retain(|r| r.account_id.is_none_or(|id| allowed.contains(&id)));
    }
    Ok(Ok(Batch {
        rows,
        current: mark.and(page.map(str::to_owned)),
        next,
    }))
}
