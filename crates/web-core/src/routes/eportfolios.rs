//! The part of `routes::eportfolios` other areas use; the rest is in
//! rust/crates/web-submissions/src/routes/eportfolios.rs.

use crate::api::Call;

pub fn page_req_from_call(
    call: &Call,
    headers: &axum::http::HeaderMap,
    uri: &axum::http::Uri,
    html_format: bool,
) -> crate::page::Req {
    let hv = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
    let (scheme, host) = call
        .origin
        .split_once("://")
        .map(|(s, h)| (s.to_string(), h.to_string()))
        .unwrap_or_else(|| ("http".into(), "localhost".into()));
    let path = uri.path().to_string();
    let fullpath = uri.path_and_query().map(|pq| pq.as_str().to_string()).unwrap_or_else(|| path.clone());
    let mut ctx = call.ctx.clone();
    ctx.localized = true;
    crate::page::Req {
        ctx,
        params: call.params.clone(),
        host,
        scheme,
        path,
        fullpath,
        accept_language: hv("accept-language"),
        user_agent: hv("user-agent"),
        test_host: call.ctx.test_host.clone(),
        cdn_host: hv("x-canvas-test-cdn-host"),
        html_format,
    }
}
