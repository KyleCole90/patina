//! The `sis-jobs` route group:
//! - `ProgressController#show` (`GET /api/v1/progress/:id`)
//! - `JobsController` (`GET /jobs_v1`, `/jobs_v1/:id`, `POST /jobs_v1/batch_update`,
//!   `GET /api/v1/jobs`, `/api/v1/jobs/:id`, `POST /api/v1/jobs/batch_update`)
//! - `JobsV2Controller` (`/api/v1/jobs2/*`)
//! - `SisImportsApiController` (`/api/v1/accounts/:account_id/sis_imports*`, `/accounts/:account_id/sis_imports`)
//! - `SisImportErrorsApiController` (`/api/v1/accounts/:account_id/sis_import_errors`, `.../sis_imports/:id/errors`)
//! - `SisApiController` (`GET /api/sis/{accounts,courses}/:id/assignments`)

mod jobs_v1;
mod jobs_v2;
mod progress;
mod sis_api;
pub(crate) mod sis_imports;

use axum::Router;
use axum::response::Response;
use canvas_core::id::GlobalId;
use canvas_core::yaml::Value as YVal;
use canvas_db::sis_jobs_rows::{self as db, SisAccountRow};
use canvas_flags::Env;
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Facts;
use canvas_policy::ids::{AccountId, UserId};
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use serde_json::{Map, Value};

use crate::AppState;
use crate::api::{ApiError, Call, Fallback, Page, Params};
use crate::policy_flags::PolicyFlags;

pub type Outcome = Result<Response, Fallback>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .merge(progress::routes())
        .merge(jobs_v1::routes())
        .merge(jobs_v2::routes())
        .merge(sis_imports::routes())
        .merge(sis_api::routes())
}

/// One request's policy facts, with flags settled on demand.
pub(crate) struct Perm<'a> {
    pub facts: Facts,
    pub site_admin: i64,
    flags: PolicyFlags<'a>,
    env: Env<'a>,
    now: NaiveDateTime,
}

impl<'a> Perm<'a> {
    pub async fn load(call: &'a Call, scope: &GroupScope) -> Result<Perm<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        let site_admin = canvas_db::accounts::special(pool, "site_admin")
            .await?
            .ok_or(Fallback("no site admin"))?
            .id;
        let mut scope = scope.clone();
        scope.accounts.extend([AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)]);
        Ok(Perm {
            facts: load_groups(pool, &scope).await?,
            site_admin,
            flags: PolicyFlags::new(&app.flags),
            env: Env {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(call.ctx.domain_root_account.id),
                local: app.test_mode,
            },
            now: call.ctx.clock.now_naive(),
        })
    }

    pub async fn ask<T>(&mut self, mut ask: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        Ok(self.flags.settle(&self.env, |features| ask(&Policy::new(facts, features, now))).await?)
    }
}

pub(crate) fn require_user(call: &Call) -> Result<Option<Response>, Fallback> {
    match &call.ctx.login {
        None => Ok(Some(call.error(ApiError::Unauthenticated))),
        Some(l) if l.pseudonym.is_none() => Err(Fallback("require_user without a pseudonym")),
        Some(_) => Ok(None),
    }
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

/// `require_site_admin_with_permission(permission)` for JSON endpoints.
pub(crate) async fn require_site_admin_permission(call: &Call, permission: &'static str) -> Result<Option<Response>, Fallback> {
    if let Some(res) = require_user(call)? {
        return Ok(Some(res));
    }
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        ..Default::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    let sa = perm.site_admin;
    let allowed = perm
        .ask(|p| p.grants(p.account(AccountId(sa)), me.map(UserId), permission))
        .await?;
    if !allowed {
        // `require_site_admin_with_permission` calls `render_json_unauthorized`
        // (no `set_no_cache_headers`, unlike `render_unauthorized_action`).
        return Ok(Some(call.error(ApiError::Json(
            axum::http::StatusCode::FORBIDDEN,
            serde_json::json!({
                "status": "unauthorized",
                "errors": [{"message": "user not authorized to perform that action"}]
            }),
        ))));
    }
    Ok(None)
}

pub(crate) fn strip_json(raw: &str) -> &str {
    raw.strip_suffix(".json").unwrap_or(raw)
}

pub(crate) fn parse_id(raw: &str) -> Result<i64, Fallback> {
    let clean = strip_json(raw);
    let Some(id) = GlobalId::parse(clean) else {
        return Err(Fallback("non-numeric id"));
    };
    if id.shard() != 0 {
        return Err(Fallback("cross-shard id"));
    }
    Ok(id.0)
}

pub(crate) fn iso8601(t: NaiveDateTime) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub(crate) fn iso8601_opt(t: Option<NaiveDateTime>) -> Value {
    t.map_or(Value::Null, |dt| Value::String(iso8601(dt)))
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
    match v {
        YVal::Nil => Ok(Value::Null),
        YVal::Bool(b) => Ok(Value::Bool(*b)),
        YVal::Int(n) => Ok(Value::Number((*n).into())),
        YVal::Float(f) => Ok(serde_json::Number::from_f64(*f).map_or(Value::Null, Value::Number)),
        YVal::Str(s) | YVal::Symbol(s) => Ok(Value::String(s.clone())),
        YVal::Date(d) => Ok(Value::String(format!("{:04}-{:02}-{:02}", d.year, d.month, d.day))),
        YVal::Time(t) | YVal::DateTime(t) => {
            if t.utc {
                Ok(Value::String(format!(
                    "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
                    t.year, t.month, t.day, t.hour, t.min, t.sec
                )))
            } else {
                let sign = if t.utc_offset < 0 { '-' } else { '+' };
                let abs = t.utc_offset.abs();
                Ok(Value::String(format!(
                    "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{sign}{:02}:{:02}",
                    t.year,
                    t.month,
                    t.day,
                    t.hour,
                    t.min,
                    t.sec,
                    abs / 3600,
                    (abs % 3600) / 60
                )))
            }
        }
        YVal::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(yaml_to_json(item)?);
            }
            Ok(Value::Array(out))
        }
        YVal::Hash(entries) | YVal::HashWithIndifferentAccess(entries) => {
            let mut map = Map::new();
            for (k, val) in entries {
                let key = match k {
                    YVal::Str(s) | YVal::Symbol(s) => s.clone(),
                    YVal::Int(n) => n.to_string(),
                    _ => return Err(Fallback("non-string yaml map key")),
                };
                map.insert(key, yaml_to_json(val)?);
            }
            Ok(Value::Object(map))
        }
        YVal::BigDecimal(s) => {
            let f = canvas_core::yaml::parse_bigdecimal(s).map_err(|_| Fallback("yaml bigdecimal"))?;
            Ok(serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number))
        }
        // `TimeWithZone#as_json` in UTC (`PostPolicy` progress `posted_at`)
        YVal::Object { class, ivars } if class == "ActiveSupport::TimeWithZone" => {
            let get = |ivars: &[(YVal, YVal)], k: &str| {
                ivars.iter().find(|(n, _)| matches!(n, YVal::Str(s) if s == k)).map(|(_, v)| v.clone())
            };
            let zone = match get(ivars, "zone") {
                Some(YVal::Object { ivars: z, .. }) => get(&z, "name"),
                _ => None,
            };
            match (get(ivars, "utc"), zone) {
                (Some(utc @ YVal::Time(_)), Some(YVal::Str(z))) if z == "Etc/UTC" || z == "UTC" => yaml_to_json(&utc),
                _ => Err(Fallback("TimeWithZone outside UTC in yaml")),
            }
        }
        YVal::Binary(_) | YVal::Object { .. } => Err(Fallback("unsupported yaml object")),
    }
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
        "default" => match canvas_db::accounts::special(pool, "default").await? {
            Some(a) => db::find_sis_account(pool, a.id).await?,
            None => return Err(Fallback("Account.default creation")),
        },
        "site_admin" => match canvas_db::accounts::special(pool, "site_admin").await? {
            Some(a) => db::find_sis_account(pool, a.id).await?,
            None => return Err(Fallback("Account.site_admin creation")),
        },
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
        s => {
            let Some(id) = GlobalId::parse(s) else {
                return Err(Fallback("api_find account with non-numeric id"));
            };
            if id.shard() != 0 {
                return Err(Fallback("cross-shard id"));
            }
            db::find_sis_account(pool, id.0).await?
        }
    };
    match row {
        Some(a) => Ok(Ok(a)),
        None => Ok(Err(call.error(ApiError::NotFound))),
    }
}
