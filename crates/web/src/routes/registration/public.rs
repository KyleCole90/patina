//! `public/simple_response.json` (the take_quiz connectivity probe) and
//! `graphql#graphiql`.

use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, Page, Req, Shell};
use crate::routes::auth::session_cookie::fresh_csrf_cookie;

/// `public/simple_response.json`, served by `ActionDispatch::Static`: the
/// file with its mtime as Last-Modified.
pub(super) async fn simple_response(State(app): State<AppState>, req: Request) -> Response {
    let root = std::path::PathBuf::from(std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into()));
    let path = root.join("public/simple_response.json");
    let (Ok(body), Ok(meta)) = (std::fs::read(&path), std::fs::metadata(&path)) else {
        let (parts, body) = req.into_parts();
        return crate::proxy::forward_parts(&app, parts, body, "public file missing").await;
    };
    let modified = meta.modified().ok().map(chrono::DateTime::<chrono::Utc>::from);
    let mut res = (StatusCode::OK, body).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    if let Some(t) = modified.and_then(|t| HeaderValue::from_str(&t.format("%a, %d %b %Y %H:%M:%S GMT").to_string()).ok()) {
        h.insert(header::LAST_MODIFIED, t);
    }
    res.extensions_mut().insert(crate::conditional::OutsideEtag);
    res
}

/// `graphql#graphiql`: the GraphiQL bundle on the bare layout. `require_user`.
pub(super) async fn graphiql(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, graphiql_page).await
}

async fn graphiql_page(mut req: Req) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    if req.ctx.login.is_none() {
        let mut res = crate::routes::auth::login_redirect::redirect_to_login(&req, None)?;
        res.headers_mut().append(header::SET_COOKIE, fresh_csrf_cookie().1);
        return Ok(res);
    }
    let shell = Shell::load(&req).await?;
    let l = shell.locale.as_str();
    let content = "\n\n<style>\n  html, body, #graphiql { height: 100% }\n  body { margin: 0 }\n</style>\n\n<div id=\"graphiql\"></div>\n".to_string();
    // the action never calls `js_env`
    let page = Page {
        title: Some(crate::i18n::t_inferred(l, "GraphiQL", &[])),
        js_bundles: vec!["graphiql"],
        bare: true,
        js_env_from_view: true,
        content,
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

