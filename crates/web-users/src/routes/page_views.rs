//! `PageViewsController`:
//! - `PUT/PATCH/POST /page_views/{id}` (`update`)
//! - `GET /users/{user_id}/page_views` & `.json` & `.csv` (`index`)
//! (The 6 PV5 async query routes are registered in `routes/grading_content.rs`.)

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use canvas_db::users_rows::{self as db, PageViewRow};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::json;

use crate::routes::calendar::tz::CalTz;
use super::grading_content::serve_web;
use super::ported;
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::routes::users::Perm;

pub(super) mod pv4;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/page_views/{id}",
            ported(put(update).patch(update).post(update_post)),
        )
        .route("/users/{user_id}/page_views", ported(get(user_page_views)))
        .route(
            "/users/{user_id}/page_views.json",
            ported(get(user_page_views_json)),
        )
        .route(
            "/users/{user_id}/page_views.csv",
            ported(get(user_page_views_csv)),
        )
}

async fn update(State(app): State<AppState>, req: Request) -> Response {
    serve_web(app, req, true, |c| async move { Ok(c.json(json!({ "ok": true }))) }).await
}

/// `navigator.sendBeacon`'s POST with `_method=PUT` or `PATCH` (`Rack::MethodOverride`).
async fn update_post(State(app): State<AppState>, req: Request) -> Response {
    serve_web(app, req, true, |c| async move {
        let method = c.params.get("_method").map(str::to_ascii_lowercase);
        match method.as_deref() {
            Some("put") => {
                if let Some(slot) = &c.ctx.page_view {
                    slot.method_override_put();
                }
            }
            Some("patch") => {}
            _ => return Err(Fallback::method_override_or_no_route(method.as_deref())),
        }
        Ok(c.json(json!({ "ok": true })))
    })
    .await
}

fn wants_csv(req: &Request) -> bool {
    req.headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| {
            let first = a.split(',').next().unwrap_or("").trim();
            first.starts_with("text/csv")
        })
}

fn wants_html_only(req: &Request) -> bool {
    req.headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| {
            let lower = a.to_ascii_lowercase();
            lower.contains("text/html")
                && !lower.contains("application/json")
                && !lower.contains("text/csv")
                && !lower.contains("*/*")
        })
}

/// Rails reads a browser-like `Accept` (`BROWSER_LIKE_ACCEPTS`) as HTML
/// unless the request is an XHR or names a `format`.
fn browser_html(req: &Request) -> bool {
    let accept = req.headers().get(header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("");
    !crate::routes::inbox::is_xhr(req)
        && !req.uri().query().is_some_and(|q| q.split('&').any(|p| p.starts_with("format=")))
        && crate::routes::files::browser_like_accept(accept)
}

async fn user_page_views(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    if wants_csv(&req) {
        return user_page_views_csv(State(app), Path(user_id), req).await;
    }
    // no Accept at all is HTML too
    let no_accept = !crate::routes::inbox::is_xhr(&req)
        && !req.uri().query().is_some_and(|q| q.split('&').any(|p| p.starts_with("format=")))
        && req.headers().get(header::ACCEPT).and_then(|v| v.to_str().ok()).is_none_or(|a| a.trim().is_empty());
    if wants_html_only(&req) || browser_html(&req) || no_accept {
        return crate::routes::users::custom_data::page_views_index_html(State(app), Path(user_id), req).await;
    }
    crate::routes::users::custom_data::page_views_index(State(app), Path(user_id), req).await
}

async fn user_page_views_json(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    crate::routes::users::custom_data::page_views_index(State(app), Path(user_id), req).await
}

async fn user_page_views_csv(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| page_views_csv_action(call, user_id)).await
}

fn csv_escape(field: &str) -> String {
    if field.contains(',') || field.contains('"') || field.contains('\n') || field.contains('\r') {
        let mut out = String::with_capacity(field.len() + 2);
        out.push('"');
        for ch in field.chars() {
            if ch == '"' {
                out.push('"');
            }
            out.push(ch);
        }
        out.push('"');
        out
    } else {
        field.to_string()
    }
}

fn csv_line(cols: &[String]) -> String {
    let mut line = String::new();
    for (i, c) in cols.iter().enumerate() {
        if i > 0 {
            line.push(',');
        }
        line.push_str(&csv_escape(c));
    }
    line.push('\n');
    line
}

fn pv_row_to_csv(pv: &PageViewRow, zone: &CalTz) -> String {
    let opt_str = |s: &Option<String>| s.as_deref().filter(|v| !v.is_empty()).unwrap_or("").to_string();
    let opt_i64 = |n: Option<i64>| n.map_or_else(String::new, |v| v.to_string());
    let opt_f64 = |n: Option<f64>| n.map_or_else(String::new, crate::throttle::ruby_float);
    let opt_bool = |b: Option<bool>| if b == Some(true) { "true".to_string() } else { String::new() };
    // `TimeWithZone#to_s` in `Time.zone`: "UTC" only for a UTC zone
    let created = if zone.is_utc() {
        pv.created_at.format("%Y-%m-%d %H:%M:%S UTC").to_string()
    } else {
        let local = zone.utc_to_local(pv.created_at);
        let off = (local - pv.created_at).num_minutes();
        let sign = if off < 0 { '-' } else { '+' };
        format!("{} {sign}{:02}{:02}", local.format("%Y-%m-%d %H:%M:%S"), off.abs() / 60, off.abs() % 60)
    };
    let cols = [
        pv.request_id.clone(),
        pv.user_id.to_string(),
        opt_str(&pv.url),
        opt_i64(pv.context_id),
        opt_str(&pv.context_type),
        opt_i64(pv.asset_id),
        opt_str(&pv.asset_type),
        opt_str(&pv.controller),
        opt_str(&pv.action),
        opt_f64(pv.interaction_seconds),
        created,
        opt_bool(pv.user_request),
        opt_f64(pv.render_time),
        opt_str(&pv.user_agent),
        opt_bool(pv.participated),
        opt_i64(pv.account_id),
        opt_i64(pv.real_user_id),
        opt_str(&pv.http_method),
        opt_str(&pv.remote_ip),
    ];
    csv_line(&cols)
}

fn plain_401(body: &'static str) -> Response {
    let mut res = (StatusCode::UNAUTHORIZED, body).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    res
}

/// A `format.any` 400, raised before the csv block's `cancel_cache_buster`.
fn plain_400(body: &'static str) -> Response {
    let mut res = (StatusCode::BAD_REQUEST, body).into_response();
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    res
}

async fn page_views_csv_action(call: Call, user_id_raw: String) -> Result<Response, Fallback> {
    let Some(login) = call
        .ctx
        .login
        .as_ref()
        .filter(|l| matches!(l.source, crate::auth::Source::Session))
    else {
        if call.ctx.session.is_none() && let Some(rc) = &call.ctx.request_context {
            rc.forget_session_id();
        }
        return Ok(plain_401("Unauthenticated"));
    };
    let me = login.user.id;
    let pool = call.ctx.app.db.default_pool();

    let found = crate::api::find::user_id(pool, call.ctx.domain_root_account.id, Some(me), &user_id_raw).await?;
    let Some(target_id) = found else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(target_user) = db::find_user(pool, target_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.users[&UserId(target_id)], Some(UserId(me)), "view_statistics"))
        .await?;
    if !allowed {
        // Authorization halts before the CSV action cancels the cache buster.
        let mut res = plain_401("Unauthorized");
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        return Ok(res);
    }

    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let start_time = crate::time_parse::param_try_parse(&call.ctx, call.params.get("start_time")).await?;
    let end_time = crate::time_parse::param_try_parse(&call.ctx, call.params.get("end_time")).await?;
    let now = call.ctx.clock.now_naive();
    if let Some(st) = start_time
        && st > now.into()
    {
        return Ok(plain_400("start_time cannot be in the future"));
    }
    if let (Some(st), Some(et)) = (start_time, end_time)
        && et < st
    {
        return Ok(plain_400("end_time must be after start_time"));
    }

    let allowed_accounts: Option<Vec<i64>> = if me == target_id {
        None
    } else {
        let sa_all = perm
            .ask(|p| {
                let sa = p.account(p.site_admin());
                p.grants(sa, Some(UserId(me)), "view_statistics")
                    || p.grants(sa, Some(UserId(me)), "manage_students")
            })
            .await?;
        if sa_all {
            None
        } else {
            let assoc = db::user_associated_accounts(pool, target_id).await?;
            let acc_ids: Vec<i64> = assoc.into_iter().map(|(id, _)| id).collect();
            let as_scope = GroupScope {
                users: vec![UserId(me)],
                accounts: acc_ids.iter().copied().map(AccountId).collect(),
                ..GroupScope::default()
            };
            let mut aperm = Perm::load(&call, &as_scope).await?;
            let visible = aperm
                .ask(|p| {
                    acc_ids
                        .iter()
                        .copied()
                        .filter(|&aid| {
                            let a = p.account(AccountId(aid));
                            p.grants(a, Some(UserId(me)), "view_statistics")
                                || p.grants(a, Some(UserId(me)), "manage_students")
                        })
                        .collect::<Vec<_>>()
                })
                .await?;
            Some(visible)
        }
    };

    let limit: i64 = canvas_db::settings::get(pool, "page_views_csv_export_rows")
        .await?
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(300)
        .max(0);
    let rows = if canvas_db::audit_rows::page_views_pv4(pool).await? {
        let mut rows = Vec::new();
        let mut page = None;
        while rows.len() < limit as usize {
            let result = pv4::fetch(&call, target_id, allowed_accounts.is_some().then_some(me),
                start_time, end_time, limit, page.as_deref()).await?;
            let batch = match result {
                Ok(batch) => batch,
                Err(res) => return Ok(res),
            };
            rows.extend(batch.rows);
            if batch.next.is_none() || batch.next == page {
                break;
            }
            page = batch.next;
        }
        rows.truncate(limit as usize);
        rows
    } else {
        db::list_page_views(pool, target_id, start_time, end_time, allowed_accounts.as_deref(), 0, limit).await?
    };

    let mut body = String::new();
    if !rows.is_empty() {
        body.push_str(
            "request_id,user_id,url,context_id,context_type,asset_id,asset_type,controller,action,interaction_seconds,created_at,user_request,render_time,user_agent,participated,account_id,real_user_id,http_method,remote_ip\n",
        );
        for row in &rows {
            body.push_str(&pv_row_to_csv(row, &zone));
        }
    }

    let safe_name = target_user.name.unwrap_or_default().replace(' ', "_");
    let filename = format!("Pageviews For {safe_name}.csv");
    let escaped_fn = filename.replace('"', "\\\"");
    let mut encoded_fn = String::new();
    for b in filename.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                encoded_fn.push(*b as char);
            }
            _ => encoded_fn.push_str(&format!("%{b:02X}")),
        }
    }
    let disposition = format!("attachment; filename=\"{escaped_fn}\"; filename*=UTF-8''{encoded_fn}");
    let mut res = (StatusCode::OK, body).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv"),
    );
    if let Ok(v) = HeaderValue::from_str(&disposition) {
        res.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(res)
}
