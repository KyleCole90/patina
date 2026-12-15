//! The `sis-jobs` route group:
//! - `ProgressController#show` (`GET /api/v1/progress/:id`)
//! - `JobsController` (`GET /jobs_v1`, `/jobs_v1/:id`, `POST /jobs_v1/batch_update`,
//!   `GET /api/v1/jobs`, `/api/v1/jobs/:id`, `POST /api/v1/jobs/batch_update`)
//! - `JobsV2Controller` (`/api/v1/jobs2/*`)
//! - `SisImportsApiController` (`/api/v1/accounts/:account_id/sis_imports*`, `/accounts/:account_id/sis_imports`)
//! - `SisImportErrorsApiController` (`/api/v1/accounts/:account_id/sis_import_errors`, `.../sis_imports/:id/errors`)
//! - `SisApiController` (`GET /api/sis/{accounts,courses}/:id/assignments`)

pub use canvas_web_core::routes::sis_jobs::*;
mod jobs_v1;
mod jobs_v2;
mod progress;
mod sis_api;
pub(crate) mod sis_imports;

use axum::Router;
use axum::response::Response;
use canvas_core::yaml::Value as YVal;
use canvas_db::sis_jobs_rows::{self as db, SisAccountRow};
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use serde_json::Value;

use crate::AppState;
use crate::api::{ApiError, Call, Fallback, Page, Params};

pub type Outcome = Result<Response, Fallback>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .merge(progress::routes())
        .merge(jobs_v1::routes())
        .merge(jobs_v2::routes())
        .merge(sis_imports::routes())
        .merge(sis_api::routes())
}

pub(crate) fn unauthorized(call: &Call) -> Response {
    if call.ctx.login.is_some() {
        call.error(ApiError::Unauthorized)
    } else {
        // `authorized_action` with no user calls `render_unauthorized_action`,
        // which also calls `set_no_cache_headers` (`Pragma: no-cache`, `Cache-Control: no-store`).
        let mut res = call.error(ApiError::Unauthenticated);
        let h = res.headers_mut();
        h.insert(axum::http::header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
        h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
        res
    }
}

/// `Model.find(raw)`'s id ([`crate::api::find::find_id`]), with 0, which
/// matches no row, for the `RecordNotFound` no lookup can avoid.
pub(crate) fn parse_id(raw: &str) -> Result<i64, Fallback> {
    Ok(crate::api::find::find_id(strip_json(raw))?.unwrap_or(0))
}

/// `Api::ISO8601_REGEX` + `Time.zone.parse` (UTC in Canvas test mode).
pub(crate) fn parse_iso8601_strict(s: &str) -> Option<NaiveDateTime> {
    // Must start with YYYY-MM-DDTHH:MM:SS
    if s.len() < 19 {
        return None;
    }
    let b = s.as_bytes();
    if b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let rest = &s[19..];
    // Optional .fraction followed by optional Z or +HH:MM / -HH:MM
    let after_frac = if let Some(r) = rest.strip_prefix('.') {
        let digits = r.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        &r[digits..]
    } else {
        rest
    };
    if after_frac.is_empty() {
        let with_z = format!("{s}Z");
        return DateTime::parse_from_rfc3339(&with_z).ok().map(|dt| dt.with_timezone(&Utc).naive_utc());
    }
    if after_frac == "Z" {
        return DateTime::parse_from_rfc3339(s).ok().map(|dt| dt.with_timezone(&Utc).naive_utc());
    }
    if after_frac.len() == 6
        && matches!(after_frac.as_bytes()[0], b'+' | b'-')
        && after_frac.as_bytes()[3] == b':'
    {
        return DateTime::parse_from_rfc3339(s).ok().map(|dt| dt.with_timezone(&Utc).naive_utc());
    }
    None
}

/// `CanvasTime.try_parse`: ISO8601 / RFC3339 or YYYY-MM-DD.
pub(crate) fn parse_canvas_time(s: &str) -> Option<NaiveDateTime> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc).naive_utc());
    }
    if let Some(dt) = parse_iso8601_strict(s) {
        return Some(dt);
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return d.and_hms_opt(0, 0, 0);
    }
    None
}

/// Converts a decoded Psych YAML value into a `serde_json::Value`.
pub(crate) fn yaml_to_json(v: &YVal) -> Result<Value, Fallback> {
    // `as_json`, as checked against Rails in canvas-core's psych_diff
    crate::api::raised::yaml_json(v)
}

/// `Array(params[name])`: a `name[]` list, else the scalar as one item.
pub(crate) fn ruby_array(params: &Params, name: &str) -> Option<Vec<String>> {
    let list = params.list(name);
    if !list.is_empty() {
        return Some(list.into_iter().map(str::to_string).collect());
    }
    params.get(name).map(|v| vec![v.to_string()])
}

/// `Link` header for `Api.paginate(..., total_entries: nil)`.
pub(crate) fn links_no_total(call: &Call, path: &str, page: &Page, has_next: bool) -> String {
    let mut base = format!("{}{path}?", call.origin);
    let query = call.params.to_query(&["page", "per_page", "access_token", "api_key"]);
    if !query.is_empty() {
        base.push_str(&query);
        base.push('&');
    }
    let rels = [
        ("next", has_next.then(|| page.current + 1)),
        ("last", (!has_next).then_some(page.current)),
        ("prev", (page.current > 1).then(|| page.current - 1)),
        ("current", Some(page.current)),
        ("first", Some(1)),
    ];
    let mut kept = Vec::new();
    let mut size = 0;
    for (rel, n) in rels {
        let Some(n) = n else { continue };
        let link = format!("{base}page={n}&per_page={}", page.per_page);
        if size + link.len() > 6 * 1024 {
            break;
        }
        size += link.len();
        kept.push((rel, link));
    }
    ["current", "next", "prev", "first", "last"]
        .iter()
        .filter_map(|r| kept.iter().find(|(k, _)| k == r))
        .map(|(r, l)| format!("<{l}>; rel=\"{r}\""))
        .collect::<Vec<_>>()
        .join(",")
}

/// `api_find(Account, raw)` for `sis_imports_api`, `sis_import_errors_api`, `sis_api`.
pub(crate) async fn find_sis_account(call: &Call, raw: &str) -> Result<Result<SisAccountRow, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let clean = strip_json(raw).trim();
    let row = match clean {
        "self" => db::find_sis_account(pool, call.ctx.domain_root_account.id).await?,
        "default" => db::find_sis_account(pool, crate::site_admin::default_id(&call.ctx).await?).await?,
        "site_admin" => db::find_sis_account(pool, crate::site_admin::id(&call.ctx).await?).await?,
        s if s.starts_with("sis_account_id:") => {
            let val = &s["sis_account_id:".len()..];
            db::find_sis_account_by_sis_id(pool, "sis_source_id", val, Some(call.ctx.domain_root_account.id)).await?
        }
        s if s.starts_with("sis_integration_id:") => {
            let val = &s["sis_integration_id:".len()..];
            db::find_sis_account_by_sis_id(pool, "integration_id", val, Some(call.ctx.domain_root_account.id)).await?
        }
        s if s.starts_with("lti_context_id:") => {
            let val = &s["lti_context_id:".len()..];
            db::find_sis_account_by_sis_id(pool, "lti_context_id", val, None).await?
        }
        s if s.starts_with("uuid:") => {
            let val = &s["uuid:".len()..];
            db::find_sis_account_by_sis_id(pool, "uuid", val, None).await?
        }
        s => match crate::api::find::account_id(&call.ctx, s).await? {
            Some(id) => db::find_sis_account(pool, id).await?,
            None => None,
        },
    };
    match row {
        Some(a) => Ok(Ok(a)),
        None => Ok(Err(call.error(ApiError::NotFound))),
    }
}
