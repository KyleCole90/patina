//! Ids a request names, on an install with more than one Switchman shard.
//! Rust reads the default shard only. Open-source Canvas has no
//! multi-tenancy plugin, so `User#associated_shards` is `[Shard.default]`
//! and a request reaches another shard only through an id that names it.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use canvas_db::PgPool;
use canvas_db::shards::{self, Home};

use crate::AppState;
use crate::api::Fallback;

/// `Model.find(id)` for an id the request named: `Some(local)` on the
/// default shard, `None` where Switchman finds no row (no such shard). An id
/// on another shard goes to Rails, as in [`layer`].
pub async fn local_id(pool: &PgPool, id: i64) -> Result<Option<i64>, Fallback> {
    match shards::home(pool, id).await? {
        Home::Default(local) => Ok(Some(local)),
        Home::Nowhere => Ok(None),
        Home::Other => Err(Fallback(ANOTHER_SHARD)),
    }
}

const ANOTHER_SHARD: &str = "id on another shard";

/// A request that names an id on another shard, in its path, query or a
/// body of at most [`BODY_LIMIT`] bytes, goes to Rails: Switchman would read
/// that shard, and Rust can't. The cost when no other shard exists is one
/// query per request.
pub async fn layer(State(app): State<AppState>, req: Request, next: Next) -> Response {
    let others = match shards::other_shard_ids(app.db.default_pool()).await {
        Ok(ids) if !ids.is_empty() => ids,
        _ => return next.run(req).await,
    };
    let (parts, body) = req.into_parts();
    let length = parts
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok()?.parse::<usize>().ok());
    let (body, bytes) = match length {
        Some(n) if n > 0 && n <= BODY_LIMIT => match axum::body::to_bytes(body, BODY_LIMIT).await {
            Ok(b) => (Body::from(b.clone()), b),
            Err(_) => return StatusCode::BAD_REQUEST.into_response(),
        },
        _ => (body, axum::body::Bytes::new()),
    };
    let target = parts.uri.path_and_query().map_or("", |p| p.as_str());
    if names_shard(target.as_bytes(), &others) || names_shard(&bytes, &others) {
        return crate::proxy::forward_parts(&app, parts, body, ANOTHER_SHARD).await;
    }
    next.run(Request::from_parts(parts, body)).await
}

const BODY_LIMIT: usize = 1 << 20;

/// Whether `text` holds a global id (14 to 19 digits) or a short id
/// (`S~L`, `~` maybe written `%7E`) whose shard part is one of `shards`.
fn names_shard(text: &[u8], shards: &[i64]) -> bool {
    let mut i = 0;
    while i < text.len() {
        if !text[i].is_ascii_digit() || (i > 0 && text[i - 1].is_ascii_digit()) {
            i += 1;
            continue;
        }
        let start = i;
        while i < text.len() && text[i].is_ascii_digit() {
            i += 1;
        }
        let digits = std::str::from_utf8(&text[start..i]).unwrap_or("");
        let Ok(n) = digits.parse::<i64>() else { continue };
        let rest = &text[i..];
        let short = rest.starts_with(b"~") || rest.get(..3).is_some_and(|t| t.eq_ignore_ascii_case(b"%7e"));
        let shard = if short {
            Some(n)
        } else {
            (digits.len() >= 14).then_some(n / canvas_core::id::IDS_PER_SHARD)
        };
        if shard.is_some_and(|s| shards.contains(&s)) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::names_shard;

    #[test]
    fn finds_ids_on_listed_shards() {
        let s = [126];
        assert!(names_shard(b"/api/v1/courses/1260000000000004", &s));
        assert!(names_shard(b"/courses/126~4/users", &s));
        assert!(names_shard(b"/courses/126%7E4", &s));
        assert!(names_shard(br#"{"recipients":["1260000000000017"]}"#, &s));
        assert!(!names_shard(b"/api/v1/courses/1250000000000004", &s));
        assert!(!names_shard(b"/api/v1/courses/4?per_page=126", &s));
        assert!(!names_shard(b"/courses/1126~4", &s));
        assert!(!names_shard(b"x=99999999999999999999", &s));
    }
}
