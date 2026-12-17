//! ActionDispatch::Static runs before controller dispatch and outside Rack::ETag.
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

use axum::body::Body;
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};

pub async fn serve(method: &Method, path: &str, headers: &HeaderMap) -> Option<Response> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    let path = canvas_core::cookie::rack_unescape(&path.replace('+', "%2B"))?;
    let rel = path.trim_matches('/');
    if rel.contains(['\0', '\\']) || Path::new(rel).components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    let root = PathBuf::from(std::env::var_os("CANVAS_ROOT").unwrap_or_else(|| ".".into())).join("public");
    let candidates = [root.join(rel), root.join(format!("{rel}.html")), root.join(rel).join("index.html")];
    let head = method == Method::HEAD;
    let range = headers.get(header::RANGE).and_then(|h| h.to_str().ok()).map(str::to_owned);
    tokio::task::spawn_blocking(move || {
        let root = root.canonicalize().ok()?;
        let path = candidates.into_iter().filter_map(|p| p.canonicalize().ok())
            .find(|p| p.starts_with(&root) && p.is_file())?;
        let mut file = std::fs::File::open(&path).ok()?;
        let meta = file.metadata().ok()?;
        let size = meta.len();
        let mime = match crate::file_store::mimetype(path.to_str()?) {
            "application/javascript" => "text/javascript",
            "unknown/unknown" => "application/octet-stream",
            mime => mime,
        };
        let mut builder = Response::builder().header(header::CONTENT_TYPE, mime);
        if let Ok(time) = meta.modified() {
            let time: chrono::DateTime<chrono::Utc> = time.into();
            builder = builder.header(header::LAST_MODIFIED, time.format("%a, %d %b %Y %H:%M:%S GMT").to_string());
        }
        let mut length = size;
        if let Some(range) = range.as_deref().and_then(|r| r.strip_prefix("bytes="))
            && !range.contains(',')
        {
            let Some((start, end)) = byte_range(range, size) else {
                let mut res = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
                res.headers_mut().insert(header::CONTENT_RANGE, format!("bytes */{size}").parse().ok()?);
                return Some(outside_controller(res));
            };
            builder = builder.status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
            file.seek(SeekFrom::Start(start)).ok()?;
            length = end - start + 1;
        }
        let mut data = Vec::new();
        if !head {
            file.take(length).read_to_end(&mut data).ok()?;
        }
        Some(outside_controller(builder.header(header::CONTENT_LENGTH, length).body(Body::from(data)).ok()?))
    }).await.ok()?
}

fn outside_controller(mut res: Response) -> Response {
    res.extensions_mut().insert(crate::conditional::OutsideEtag);
    res.extensions_mut().insert(crate::proxy::RoutingError);
    res
}

fn byte_range(value: &str, size: u64) -> Option<(u64, u64)> {
    let (first, last) = value.split_once('-')?;
    let max = size.checked_sub(1)?;
    let start = if first.is_empty() { size.saturating_sub(last.parse().ok()?) } else { first.parse().ok()? };
    let end = if last.is_empty() || first.is_empty() { max } else { max.min(last.parse().ok()?) };
    (start <= end).then_some((start, end))
}
