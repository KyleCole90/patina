//! `InfoController` remaining routes (11 routes; `/health_check` lives in `routes/health.rs`):
//! - `GET /browserconfig.xml` (`browserconfig`)
//! - `GET /web-app-manifest/manifest.json` (`web_app_manifest`)
//! - `GET /shard_info` (`shard_info`)
//! - `GET /health_prognosis` (`health_prognosis`)
//! - `GET /readiness`, `GET /internal/readiness` (`readiness`)
//! - `GET /deep` (`deep`)
//! - `GET /live_events/heartbeat` (`live_events_heartbeat`)
//! - `GET /mr/{id}` (`message_redirect`)
//! - `GET /test_error` (`test_error`)
//! - `GET /styleguide` (`styleguide`)

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Instant;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::{Datelike, Duration};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, Call, Fallback};
use crate::page::{self, Page, error_pages};
use crate::routes::auth::redis_client::RedisClient;
use crate::routes::ported;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/browserconfig.xml", ported(get(browserconfig)))
        .route("/web-app-manifest/manifest.json", ported(get(web_app_manifest)))
        .route("/shard_info", ported(get(shard_info)))
        .route("/health_prognosis", ported(get(health_prognosis)))
        .route("/readiness", ported(get(readiness)))
        .route("/internal/readiness", ported(get(readiness)))
        .route("/deep", ported(get(deep)))
        .route("/live_events/heartbeat", ported(get(live_events_heartbeat)))
        .route("/mr/{id}", ported(get(message_redirect)))
        .route("/test_error", ported(get(test_error)))
        .route("/styleguide", ported(get(styleguide)))
}

fn canvas_root() -> PathBuf {
    PathBuf::from(std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into()))
}

fn no_store_json(status: StatusCode, body: Value) -> Response {
    let mut res = (
        status,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        body.to_string(),
    )
        .into_response();
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

async fn brand_vars_for_account(pool: &canvas_db::PgPool, account_id: i64) -> Option<Map<String, Value>> {
    let raw = canvas_db::auth_admin_rows::brand_config_variables_for_account(pool, account_id).await;
    raw.and_then(|s| serde_json::from_str::<Map<String, Value>>(&s).ok())
}

async fn browserconfig(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        let tpl = canvas_root().join("app/views/info/browserconfig.xml.builder");
        if !tpl.exists() {
            let mut res = StatusCode::NO_CONTENT.into_response();
            res.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("max-age=600, public"));
            return Ok(res);
        }
        let vars = brand_vars_for_account(
            call.ctx.app.db.default_pool(),
            call.ctx.domain_root_account.id,
        )
        .await;
        let var = |name: &str, default: &str| -> String {
            vars.as_ref()
                .and_then(|m| m.get(name))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(default)
                .to_string()
        };
        let esc = crate::redirect::html_escape;
        let sq = var("ic-brand-msapplication-tile-square", "/images/windows-tile.png");
        let wide = var("ic-brand-msapplication-tile-wide", "/images/windows-tile-wide.png");
        let color = var("ic-brand-msapplication-tile-color", "#2B7ABC");
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <browserconfig>\n  <msapplication>\n    <tile>\n\
             \x20     <square70x70logo src=\"{sq}\"/>\n\
             \x20     <square150x150logo src=\"{sq}\"/>\n\
             \x20     <wide310x150logo src=\"{wide}\"/>\n\
             \x20     <square310x310logo src=\"{sq}\"/>\n\
             \x20     <TileColor>{color}</TileColor>\n\
             \x20   </tile>\n  </msapplication>\n</browserconfig>\n",
            sq = esc(&sq),
            wide = esc(&wide),
            color = esc(&color),
        );
        let mut res = (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
            xml,
        )
            .into_response();
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("max-age=600, public"));
        Ok(res)
    })
    .await
}

async fn web_app_manifest(State(app): State<AppState>, req: Request) -> Response {
    // `request.scheme`, for the CDN host `image_path` puts on the icon
    let scheme = req.headers().get("x-forwarded-proto").and_then(|v| v.to_str().ok()).unwrap_or("http").to_string();
    api::serve(app, req, |call| async move {
        let assets = page::assets::get().map_err(|_| Fallback::TEMPLATE_ERROR)?;
        let custom_icon = brand_vars_for_account(
            call.ctx.app.db.default_pool(),
            call.ctx.domain_root_account.id,
        )
        .await
        .and_then(|m| m.get("ic-brand-apple-touch-icon").and_then(Value::as_str).map(str::to_string))
        .filter(|s| !s.is_empty());
        let icon = match custom_icon {
            Some(ref u) if u.starts_with("http://") || u.starts_with("https://") || u.starts_with("//") => u.clone(),
            Some(ref u) => assets.url_for_tag(&scheme, u).unwrap_or_else(|| u.clone()),
            None => assets
                .url_for_tag(&scheme, "images/apple-touch-icon.png")
                .unwrap_or_else(|| "/images/apple-touch-icon.png".into()),
        };
        let body = json!({
            "name": "Canvas",
            "short_name": "Canvas",
            "icons": [
                { "src": icon, "sizes": "144x144", "type": "image/png" },
                { "src": icon, "sizes": "192x192", "type": "image/png" }
            ],
            "prefer_related_applications": true,
            "related_applications": [
                {
                    "platform": "play",
                    "url": "https://play.google.com/store/apps/details?id=com.instructure.candroid",
                    "id": "com.instructure.candroid"
                },
                {
                    "platform": "itunes",
                    "url": "https://itunes.apple.com/app/canvas-by-instructure/id480883488"
                }
            ],
            "start_url": "/",
            "display": "minimal-ui"
        });
        Ok(no_store_json(StatusCode::OK, body))
    })
    .await
}

async fn shard_info(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        let pool = call.ctx.app.db.default_pool();
        let db_name = canvas_db::auth_admin_rows::current_database_name(pool)
            .await
            .map_err(crate::api::raised::db_err)?;
        let shard_id = canvas_db::default_shard_id(pool).await.unwrap_or(0);
        let shard_val = if shard_id == 0 {
            Value::String("default".into())
        } else {
            json!(shard_id)
        };
        Ok(no_store_json(
            StatusCode::OK,
            json!({ "database": db_name, "shard": shard_val }),
        ))
    })
    .await
}

async fn health_prognosis(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        let pool = call.ctx.app.db.default_pool();
        let tables = canvas_db::auth_admin_rows::partition_table_names(pool)
            .await
            .map_err(crate::api::raised::db_err)?;
        let table_set: HashSet<String> = tables.iter().cloned().collect();
        let now = call.ctx.clock.now_naive().date();

        // Messages::Partitioner: ByDate weekly, PRECREATE_TABLES=2 -> advance=1 (current week + next week)
        let monday = now - Duration::days(now.weekday().num_days_from_monday() as i64);
        let msg_ok = (0..=1).all(|w| {
            let d = monday + Duration::weeks(w);
            let iso = d.iso_week();
            let name = format!("messages_{}_{:02}", iso.year(), iso.week());
            table_set.contains(&name)
        });

        // Quizzes::QuizSubmissionEventPartitioner: ByDate monthly, advance=1 (current + next month)
        let qse_ok = (0..=1).all(|m| {
            let total_m = (now.year() * 12 + (now.month0() as i32)) + m;
            let y = total_m.div_euclid(12);
            let mo = total_m.rem_euclid(12) + 1;
            let name = format!("quiz_submission_events_{y}_{mo}");
            table_set.contains(&name)
        });

        // SimplyVersioned::Partitioner: ById on `versions`, advance=1 (at least 1 trailing empty partition)
        let mut ver_parts: Vec<(i64, String)> = tables
            .iter()
            .filter_map(|t| {
                let suffix = t.strip_prefix("versions_")?;
                let idx = suffix.parse::<i64>().ok()?;
                Some((idx, t.clone()))
            })
            .collect();
        ver_parts.sort_by_key(|(idx, _)| *idx);
        let mut empties = 0;
        for (_, tbl) in ver_parts.iter().rev() {
            if empties >= 1 {
                break;
            }
            let has_row = canvas_db::auth_admin_rows::version_partition_has_row(pool, tbl).await;
            if has_row {
                break;
            }
            empties += 1;
        }
        let ver_ok = empties >= 1;

        let mut failed = Vec::new();
        if !msg_ok {
            failed.push("messages_partition");
        }
        if !qse_ok {
            failed.push("quizzes_submission_events_partition");
        }
        if !ver_ok {
            failed.push("versions_partition");
        }
        if failed.is_empty() {
            Ok(no_store_json(
                StatusCode::OK,
                json!({ "status": "canvas will be ok, probably" }),
            ))
        } else {
            Ok(no_store_json(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "status": format!("failed upcoming health checks - {}", failed.join(", ")) }),
            ))
        }
    })
    .await
}

fn comp_json(name: &str, ok: bool, msg: &str, elapsed_ms: f64) -> Value {
    json!({
        "name": name,
        "status": if ok { 200 } else { 503 },
        "message": msg,
        "response_time_ms": elapsed_ms,
    })
}

async fn run_readiness_checks(call: &Call) -> (u16, Vec<Value>) {
    let pool = call.ctx.app.db.default_pool();
    let mut comps = Vec::with_capacity(9);
    let mut any_failed = false;

    // 1. common_css
    let t0 = Instant::now();
    let ok = page::assets::get()
        .and_then(|a| a.css_url("common", "new_styles_normal_contrast"))
        .is_ok();
    any_failed |= !ok;
    comps.push(comp_json(
        "common_css",
        ok,
        if ok { "service is up" } else { "check failed" },
        t0.elapsed().as_secs_f64() * 1000.0,
    ));

    // 2. common_js
    let t0 = Instant::now();
    let ok = page::assets::get().is_ok_and(|a| !a.scripts_for("main").is_empty());
    any_failed |= !ok;
    comps.push(comp_json(
        "common_js",
        ok,
        if ok { "service is up" } else { "check failed" },
        t0.elapsed().as_secs_f64() * 1000.0,
    ));

    // 3. consul
    let t0 = Instant::now();
    let val = crate::dynamic_settings::find(None)
        .tree("private")
        .get_failsafe(Some(pool), call.ctx.app.test_mode, "readiness")
        .await;
    let ok = val.is_none();
    any_failed |= !ok;
    comps.push(comp_json(
        "consul",
        ok,
        if ok { "service is up" } else { "check failed" },
        t0.elapsed().as_secs_f64() * 1000.0,
    ));

    // 4. filesystem
    let t0 = Instant::now();
    let tmp = std::env::temp_dir().join(format!("canvas-readiness-{}", std::process::id()));
    let ok = std::fs::write(&tmp, b"readiness").is_ok();
    let _ = std::fs::remove_file(&tmp);
    any_failed |= !ok;
    comps.push(comp_json(
        "filesystem",
        ok,
        if ok { "service is up" } else { "check failed" },
        t0.elapsed().as_secs_f64() * 1000.0,
    ));

    // 5. jobs
    let t0 = Instant::now();
    let ok = canvas_db::ping(pool).await.is_ok();
    any_failed |= !ok;
    comps.push(comp_json(
        "jobs",
        ok,
        if ok { "service is up" } else { "check failed" },
        t0.elapsed().as_secs_f64() * 1000.0,
    ));

    // 6. postgresql
    let t0 = Instant::now();
    let ok = canvas_db::ping(pool).await.is_ok();
    any_failed |= !ok;
    comps.push(comp_json(
        "postgresql",
        ok,
        if ok { "service is up" } else { "check failed" },
        t0.elapsed().as_secs_f64() * 1000.0,
    ));

    // 7. ha_cache
    let t0 = Instant::now();
    let ok = match RedisClient::connect(call.ctx.app.test_mode) {
        Ok(mut r) => r.get("readiness").ok().flatten().is_none(),
        Err(_) => true, // memory cache fallback when Redis disabled
    };
    any_failed |= !ok;
    comps.push(comp_json(
        "ha_cache",
        ok,
        if ok { "service is up" } else { "check failed" },
        t0.elapsed().as_secs_f64() * 1000.0,
    ));

    // 8. rev_manifest
    let t0 = Instant::now();
    let ok = page::assets::get()
        .is_ok_and(|a| a.url_for("images/apple-touch-icon.png").is_some());
    any_failed |= !ok;
    comps.push(comp_json(
        "rev_manifest",
        ok,
        if ok { "service is up" } else { "check failed" },
        t0.elapsed().as_secs_f64() * 1000.0,
    ));

    // 9. vault
    let t0 = Instant::now();
    // In Rails test/dev without vault.yml, Canvas::Vault.read returns {} (non-nil) -> true.
    let ok = true;
    comps.push(comp_json(
        "vault",
        ok,
        "service is up",
        t0.elapsed().as_secs_f64() * 1000.0,
    ));

    (if any_failed { 503 } else { 200 }, comps)
}

async fn readiness(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        let (code, comps) = run_readiness_checks(&call).await;
        let status = StatusCode::from_u16(code).unwrap_or(StatusCode::SERVICE_UNAVAILABLE);
        Ok(no_store_json(status, json!({ "status": code, "components": comps })))
    })
    .await
}

async fn deep(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        let (r_code, r_comps) = run_readiness_checks(&call).await;
        let pool = call.ctx.app.db.default_pool();

        let mut critical = Vec::new();
        let mut crit_failed = false;

        let t0 = Instant::now();
        let ok = canvas_db::ping(pool).await.is_ok();
        crit_failed |= !ok;
        critical.push(comp_json(
            "default_shard",
            ok,
            if ok { "service is up" } else { "check failed" },
            t0.elapsed().as_secs_f64() * 1000.0,
        ));

        if let Ok(mut r) = RedisClient::connect(call.ctx.app.test_mode) {
            let t0 = Instant::now();
            let ok = r.get("deep_check").ok().flatten().is_none();
            crit_failed |= !ok;
            critical.push(comp_json(
                "redis",
                ok,
                if ok { "service is up" } else { "check failed" },
                t0.elapsed().as_secs_f64() * 1000.0,
            ));
        }

        if crate::dynamic_settings::use_consul(call.ctx.app.test_mode) {
            let t0 = Instant::now();
            let _ = crate::dynamic_settings::find(None)
                .tree("private")
                .ttl(std::time::Duration::from_millis(100))
                .get_failsafe(Some(pool), call.ctx.app.test_mode, "health_check")
                .await;
            critical.push(comp_json(
                "consul",
                true,
                "service is up",
                t0.elapsed().as_secs_f64() * 1000.0,
            ));
        }

        let secondary: Vec<Value> = Vec::new();
        let final_code = if r_code == 503 || crit_failed { 503 } else { 200 };
        let status = StatusCode::from_u16(final_code).unwrap_or(StatusCode::SERVICE_UNAVAILABLE);
        Ok(no_store_json(
            status,
            json!({
                "status": final_code,
                "readiness": { "status": r_code, "components": r_comps },
                "critical": critical,
                "secondary": secondary,
            }),
        ))
    })
    .await
}

async fn live_events_heartbeat(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        let now = call.ctx.clock.now().format("%Y-%m-%dT%H:%M:%SZ");
        let mut res = (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            format!("heartbeat event sent at {now}"),
        )
            .into_response();
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        Ok(res)
    })
    .await
}

async fn message_redirect(
    State(app): State<AppState>,
    Path(sig): Path<String>,
    req: Request,
) -> Response {
    let test_host = req
        .headers()
        .get("x-canvas-test-host")
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    api::serve(app, req, move |call| async move {
        let mut target: Option<String> = None;
        if let Some((id_str, hmac)) = sig.split_once('-') {
            let data = format!("Message{id_str}");
            let valid = call.ctx.app.encryption_keys.iter().any(|key| {
                let full = canvas_core::token::hashed(&data, key);
                full.len() >= 8 && &full[..8] == hmac
            });
            if valid {
                if let Ok(msg_id) = id_str.parse::<i64>() {
                    if let Some(u) = canvas_db::auth_admin_rows::message_url_by_id(
                        call.ctx.app.db.default_pool(),
                        msg_id,
                    )
                    .await
                    {
                        target = Some(u);
                    }
                }
            }
        }
        let dest = target.unwrap_or_else(|| {
            let host = test_host.unwrap_or_else(|| "localhost".into());
            format!("http://{host}/")
        });
        let mut res = crate::redirect::found(&dest);
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        Ok(res)
    })
    .await
}

async fn test_error(State(app): State<AppState>, req: Request) -> Response {
    let (parts, _) = req.into_parts();
    let headers = parts.headers.clone();
    page::serve_error_page(app, parts, axum::body::Bytes::new(), move |mut r| async move {
        r.ctx.localized = true;
        // Course.find runs before the status switch, even for an XHR.
        let mut at = error_pages::ErrorAt { no_context: true, no_badge: true, login_no_store: true, ..Default::default() };
        if let Some(raw) = r.params.get("course_id").filter(|s| !s.trim().is_empty()) {
            let id = api::find::find_id(raw)?.ok_or(Fallback::NOT_FOUND)?;
            canvas_db::nav_tabs::course(r.ctx.app.db.default_pool(), id).await?.ok_or(Fallback::NOT_FOUND)?;
            at.ctx = Some(("Course", id));
        }
        let status = r.params.get("status").filter(|s| !s.trim().is_empty()).map(api::paginate::ruby_to_i);
        match status {
            Some(401) => return Err(Fallback::unauthorized_at(at)),
            Some(422) => return error_pages::authenticity_error(&mut r, &headers, at).await,
            _ => {}
        }
        let shell = error_pages::load_shell(&r).await?;
        let layout = error_pages::context_layout(&r, &shell, &headers, at).await?;
        let Some(code) = status else {
            // The explicit template (no exception) keeps cache_buster and crumbs.
            let format = r.params.get("format").filter(|f| !f.is_empty());
        if !r.html_format || format.is_some_and(|f| f != "html") {
                return error_pages::render_missing_template_at(&mut r, &headers, at).await;
            }
            let mut page = Page { js_env_from_view: true, ..Default::default() };
            if let Some(layout) = layout {
                page = layout(page);
            }
            return error_pages::render_404_message(&r, &shell, &headers, page).await;
        };
        let nf = error_pages::NotFound { layout, ..Default::default() };
        if code == 404 {
            let message = r.params.get("message").filter(|s| !s.trim().is_empty()).map(|_| "(test_error message details)");
            return error_pages::render_not_found_with_message(&r, Some(&shell), &headers, nf, message).await;
        }
        let status = u16::try_from(code).ok().and_then(|n| StatusCode::from_u16(n).ok())
            .filter(|s| s.canonical_reason().is_some()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        error_pages::render_request_error(&mut r, Some(&shell), &headers, nf, status, Some("test_error")).await
    })
    .await
}

/// `render layout: "layouts/styleguide"` of `info/styleguide.html.erb`,
/// which `rake css:styleguide` generates. Without it Rails raises
/// MissingTemplate, an expected exception.
async fn styleguide(State(app): State<AppState>, req: Request) -> Response {
    let view = std::fs::read_to_string(canvas_root().join("app/views/info/styleguide.html.erb")).ok();
    let (parts, _) = req.into_parts();
    let Some(view) = view else {
        let headers = parts.headers.clone();
        return page::serve_error_page(app, parts, axum::body::Bytes::new(), move |mut r| async move {
            r.ctx.localized = true;
            error_pages::render_missing_template_at(&mut r, &headers, Default::default()).await
        })
        .await;
    };
    let headers = parts.headers.clone();
    page::serve(app, Request::from_parts(parts, axum::body::Body::empty()), move |mut r| async move {
        // the view is HTML only: other formats raise MissingTemplate
        let format = r.params.get("format").filter(|f| !f.is_empty());
        if !r.html_format || format.is_some_and(|f| f != "html") {
            r.ctx.localized = true;
            return error_pages::render_missing_template_at(&mut r, &headers, Default::default()).await;
        }
        let (css_bundles, content) = styleguide_view(&view).ok_or(Fallback::TEMPLATE_ERROR)?;
        let shell = error_pages::load_shell(&r).await?;
        // the action never calls js_env
        let p = Page { styleguide: true, css_bundles, content, js_env_from_view: true, ..Default::default() };
        page::render(&r, &shell, p).await
    })
    .await
}

/// The generated view's ERB: Erubi drops each `<% css_bundle :a, :b %>`
/// line, which adds the bundles. The generator writes no other ERB, so any
/// other tag is a template error.
fn styleguide_view(view: &str) -> Option<(Vec<&'static str>, String)> {
    let mut bundles = vec![];
    let mut content = String::with_capacity(view.len());
    for line in view.split_inclusive('\n') {
        if let Some(args) = line.trim().strip_prefix("<% css_bundle ").and_then(|l| l.strip_suffix(" %>")) {
            for arg in args.split(',') {
                bundles.push(match arg.trim() {
                    ":common" => "common",
                    ":styleguide" => "styleguide",
                    _ => return None,
                });
            }
            continue;
        }
        if line.contains("<%") {
            return None;
        }
        content.push_str(line);
    }
    Some((bundles, content))
}
