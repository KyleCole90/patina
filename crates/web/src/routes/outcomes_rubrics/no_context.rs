//! `RubricsController` and `RubricAssessmentsController` under `/rubrics`:
//! no route segment names a context, so `require_context` raises
//! `RecordNotFound` ("Context is required") before any action or
//! authorization runs, and `rescue_action_in_public` renders
//! `shared/errors/404_message` in the layout (404s write no ErrorReport).

use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode};
use axum::response::Response;
use axum::routing::{MethodRouter, delete, get, patch, post, put};

use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, Page, Shell};

/// Every method Rails routes here. (`any` would install the handler as the
/// method router's fallback, which `ported` replaces with the proxy.)
pub fn every_method() -> MethodRouter<AppState> {
    get(context_required).post(context_required).put(context_required).patch(context_required).delete(context_required)
}

async fn context_required(State(app): State<AppState>, req: Request) -> Response {
    let headers = req.headers();
    let xhr = headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let accept = headers.get(axum::http::header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("*/*");
    let html = accept.contains("text/html") || accept.contains("*/*");
    page::serve(app, req, move |mut r| async move {
        if xhr || !html {
            return Err(Fallback("context required 404 as JSON"));
        }
        // logged out, `index` and `show` (not `new`) redirect to the login first
        let segs: Vec<&str> = r.path.trim_matches('/').split('/').collect();
        if r.ctx.login.is_none() && (segs.len() == 1 || (segs.len() == 2 && segs[1] != "new")) {
            return Err(Fallback("rubrics index/show logged out"));
        }
        r.ctx.localized = true;
        let mut shell = if r.ctx.login.is_some() { Shell::load(&r).await? } else { Shell::load_anonymous(&r).await? };
        // `require_context` raises `ActiveRecord::RecordNotFound`, which unwinds
        // `around_action :set_locale` and resets `I18n.locale = :en` before
        // `rescue_action_in_public` renders `shared/errors/404_message`.
        shell.locale = "en".into();
        shell.crumb_locale = "en".into();
        if shell.root_settings.str("help_link_name").is_none_or(|s| s.is_empty()) {
            shell.help_link_name = "Help".into();
        }
        let mut p = Page {
            title: Some("Page Not Found".into()),
            js_bundles: vec!["not_found_index"],
            css_bundles: vec!["not_found_index"],
            content: "<div>\n  <div id=\"not_found_root\"></div>\n\n<div class=\"ic-Error-page\">\n  <h1>Page Not Found</h1>\n</div>\n</div>".into(),
            ..Default::default()
        };
        // `js_env(SENTRY_BOOT_MESSAGE: ...) if ActionController::InvalidAuthenticityToken` (always true)
        p.env.insert("SENTRY_BOOT_MESSAGE".into(), serde_json::json!("Invalid authenticity token on post"));
        let mut res = page::render(&r, &shell, p).await?;
        *res.status_mut() = StatusCode::NOT_FOUND;
        // the rescue skips `cache_buster`
        let h = res.headers_mut();
        h.insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
        h.insert("cache-control", HeaderValue::from_static("no-cache"));
        h.remove("pragma");
        Ok(res)
    })
    .await
}
