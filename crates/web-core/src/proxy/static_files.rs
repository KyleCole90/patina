//! `ActionDispatch::Static` / `Rack::Files`: runs before `RequestContext`,
//! `RequestThrottle`, `Rack::ETag`, and controller dispatch.
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;

use crate::AppState;

const MULTIPART_BOUNDARY: &str = "AaB03x";
const UNSATISFIABLE_BODY: &[u8] = b"Byte range unsatisfiable\n";
const MAX_RANGES: usize = 100;

/// Middleware matching Rails' `ActionDispatch::Static`: serves matching files
/// from `public/` on GET/HEAD before `RequestContext` and `RequestThrottle`.
pub async fn layer(State(app): State<AppState>, req: Request, next: Next) -> Response {
    if matches!(*req.method(), Method::GET | Method::HEAD) {
        let method = req.method().clone();
        let path = req.uri().path().to_string();
        let example = app
            .test_mode
            .then(|| {
                req.headers()
                    .get(HeaderName::from_static("x-canvas-test-example"))
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned)
            })
            .flatten();
        if let Some(res) = serve(&method, &path, req.headers()).await {
            tracing::info!(
                served = "rust",
                %method,
                path,
                status = res.status().as_u16(),
                example,
            );
            return res;
        }
    }
    next.run(req).await
}

pub async fn serve(method: &Method, path: &str, headers: &HeaderMap) -> Option<Response> {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return None;
    }
    let trimmed = path.trim_end_matches('/');
    let unescaped = canvas_core::cookie::rack_unescape(&trimmed.replace('+', "%2B"))?;
    let rel = unescaped.trim_matches('/');
    if rel.contains(['\0', '\\'])
        || Path::new(rel)
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return None;
    }
    let root =
        PathBuf::from(std::env::var_os("CANVAS_ROOT").unwrap_or_else(|| ".".into())).join("public");
    let mut candidates = Vec::with_capacity(3);
    if !rel.is_empty() {
        candidates.push(root.join(rel));
    }
    let has_known_ext = !rel.is_empty() && static_mime_opt(Path::new(rel)).is_some();
    if !has_known_ext {
        if !rel.is_empty() {
            candidates.push(root.join(format!("{rel}.html")));
        }
        candidates.push(if rel.is_empty() {
            root.join("index.html")
        } else {
            root.join(rel).join("index.html")
        });
    }
    if !candidates.iter().any(|p| p.is_file()) {
        return None;
    }
    let head = *method == Method::HEAD;
    let range = headers
        .get(header::RANGE)
        .and_then(|h| h.to_str().ok())
        .map(str::to_owned);
    let if_modified_since = headers
        .get(header::IF_MODIFIED_SINCE)
        .and_then(|h| h.to_str().ok())
        .map(str::to_owned);
    tokio::task::spawn_blocking(move || {
        let root = root.canonicalize().ok()?;
        let path = candidates
            .into_iter()
            .filter_map(|p| p.canonicalize().ok())
            .find(|p| p.starts_with(&root) && p.is_file())?;
        let mut file = std::fs::File::open(&path).ok()?;
        let meta = file.metadata().ok()?;
        let size = meta.len();
        let mime = static_mime(&path);
        let last_modified = meta.modified().ok().map(|time| {
            let time: chrono::DateTime<chrono::Utc> = time.into();
            time.format("%a, %d %b %Y %H:%M:%S GMT").to_string()
        });
        if let (Some(ims), Some(lm)) = (if_modified_since.as_deref(), last_modified.as_deref())
            && ims == lm
        {
            return Some(outside_controller(
                Response::builder()
                    .status(StatusCode::NOT_MODIFIED)
                    .header(header::CONTENT_LENGTH, 0)
                    .body(Body::empty())
                    .ok()?,
            ));
        }
        match range.as_deref().and_then(|r| get_byte_ranges(r, size)) {
            Some(ranges) if ranges.is_empty() => {
                let builder = Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_TYPE, mime)
                    .header(HeaderName::from_static("x-cascade"), HeaderValue::from_static("pass"))
                    .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                    .header(header::CONTENT_LENGTH, UNSATISFIABLE_BODY.len());
                let body = if head {
                    Body::empty()
                } else {
                    Body::from(UNSATISFIABLE_BODY)
                };
                Some(outside_controller(builder.body(body).ok()?))
            }
            Some(ranges) if ranges.len() == 1 => {
                let (start, end) = ranges[0];
                let length = end - start + 1;
                let mut builder = Response::builder()
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(header::CONTENT_TYPE, mime)
                    .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"))
                    .header(header::CONTENT_LENGTH, length);
                if let Some(lm) = last_modified {
                    builder = builder.header(header::LAST_MODIFIED, lm);
                }
                let mut data = Vec::new();
                if !head {
                    file.seek(SeekFrom::Start(start)).ok()?;
                    file.take(length).read_to_end(&mut data).ok()?;
                }
                Some(outside_controller(builder.body(Body::from(data)).ok()?))
            }
            Some(ranges) => {
                let trailer = format!("\r\n--{MULTIPART_BOUNDARY}--\r\n");
                let mut total_len: u64 = trailer.len() as u64;
                let mut headings = Vec::with_capacity(ranges.len());
                for &(start, end) in &ranges {
                    let heading = format!(
                        "\r\n--{MULTIPART_BOUNDARY}\r\ncontent-type: {mime}\r\ncontent-range: bytes {start}-{end}/{size}\r\n\r\n"
                    );
                    total_len += heading.len() as u64 + (end - start + 1);
                    headings.push(heading);
                }
                // `ActionDispatch::FileHandler#serve` overwrites `Rack::Files`'
                // `multipart/byteranges` content-type with the file's `content_headers`.
                let mut builder = Response::builder()
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(header::CONTENT_TYPE, mime)
                    .header(header::CONTENT_LENGTH, total_len);
                if let Some(lm) = last_modified {
                    builder = builder.header(header::LAST_MODIFIED, lm);
                }
                let mut data = Vec::new();
                if !head {
                    data.reserve(total_len as usize);
                    for ((start, end), heading) in ranges.into_iter().zip(headings) {
                        data.extend_from_slice(heading.as_bytes());
                        file.seek(SeekFrom::Start(start)).ok()?;
                        let mut part = Vec::with_capacity((end - start + 1) as usize);
                        file.by_ref().take(end - start + 1).read_to_end(&mut part).ok()?;
                        data.extend_from_slice(&part);
                    }
                    data.extend_from_slice(trailer.as_bytes());
                }
                Some(outside_controller(builder.body(Body::from(data)).ok()?))
            }
            None => {
                let mut builder = Response::builder()
                    .header(header::CONTENT_TYPE, mime)
                    .header(header::CONTENT_LENGTH, size);
                if let Some(lm) = last_modified {
                    builder = builder.header(header::LAST_MODIFIED, lm);
                }
                let mut data = Vec::new();
                if !head {
                    file.read_to_end(&mut data).ok()?;
                }
                Some(outside_controller(builder.body(Body::from(data)).ok()?))
            }
        }
    })
    .await
    .ok()?
}

fn outside_controller(mut res: Response) -> Response {
    res.extensions_mut().insert(crate::conditional::OutsideEtag);
    res.extensions_mut().insert(crate::proxy::RoutingError);
    res
}

fn static_mime_opt(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "eot" => "application/vnd.ms-fontobject",
        "otf" => "font/otf",
        "ttf" => "font/ttf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "psd" => "image/vnd.adobe.photoshop",
        "js" | "mjs" => "text/javascript",
        // Rack::Mime has no entry for .md/.map/.scss/.xap (defaults to text/plain).
        "md" | "markdown" | "map" | "scss" | "xap" => return None,
        _ => match crate::file_store::mimetype(path.to_str()?) {
            "application/javascript" => "text/javascript",
            "unknown/unknown" => return None,
            mime => mime,
        },
    })
}

fn static_mime(path: &Path) -> &'static str {
    static_mime_opt(path).unwrap_or("text/plain")
}

/// Port of `Rack::Utils.get_byte_ranges(http_range, size, max_ranges: 100)`.
/// `None` means ignore Range (serve 200); `Some(vec![])` means 416;
/// `Some(ranges)` means 206 (single or multi-range).
pub(crate) fn get_byte_ranges(http_range: &str, size: u64) -> Option<Vec<(u64, u64)>> {
    if size == 0 {
        return None;
    }
    let idx = http_range.find("bytes=")?;
    let rest = &http_range[idx + 6..];
    let byte_range = rest.split(';').next()?;
    if byte_range.is_empty() || byte_range.bytes().filter(|&b| b == b',').count() >= MAX_RANGES {
        return None;
    }
    let mut ranges = Vec::new();
    let mut total_size: u128 = 0;
    for raw_spec in byte_range.split(',') {
        let range_spec = raw_spec.trim_start_matches([' ', '\t']);
        if !range_spec.contains('-') {
            return None;
        }
        // Ruby `String#split('-')` drops trailing empty fields.
        let mut parts = range_spec.split('-').collect::<Vec<_>>();
        while parts.last() == Some(&"") {
            parts.pop();
        }
        let r0 = parts.first().copied();
        let r1 = parts.get(1).copied();
        let (start, end): (i128, i128) = if r0.is_none() || r0 == Some("") {
            let r1 = r1?;
            let suffix = ruby_to_i(r1);
            let s = (size as i128 - suffix).max(0);
            (s, size as i128 - 1)
        } else {
            let s = ruby_to_i(r0.unwrap());
            let e = match r1 {
                None => size as i128 - 1,
                Some(r1_str) => {
                    let parsed = ruby_to_i(r1_str);
                    if parsed < s {
                        return None;
                    }
                    parsed.min(size as i128 - 1)
                }
            };
            (s, e)
        };
        if start <= end {
            let s = start as u64;
            let e = end as u64;
            total_size += (e - s + 1) as u128;
            ranges.push((s, e));
        }
    }
    if total_size > size as u128 {
        return Some(Vec::new());
    }
    Some(ranges)
}

fn ruby_to_i(s: &str) -> i128 {
    let t = s.trim_start();
    let (neg, rest) = if let Some(r) = t.strip_prefix('-') {
        (true, r)
    } else if let Some(r) = t.strip_prefix('+') {
        (false, r)
    } else {
        (false, t)
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let n: i128 = digits.parse().unwrap_or(0);
    if neg { -n } else { n }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_ranges_match_rack() {
        assert_eq!(get_byte_ranges("bytes=0-9", 930), Some(vec![(0, 9)]));
        assert_eq!(get_byte_ranges("bytes=-10", 930), Some(vec![(920, 929)]));
        assert_eq!(get_byte_ranges("bytes=900-", 930), Some(vec![(900, 929)]));
        assert_eq!(get_byte_ranges("bytes=999999-", 930), Some(vec![]));
        assert_eq!(get_byte_ranges("bytes=0-4,10-14", 930), Some(vec![(0, 4), (10, 14)]));
        assert_eq!(get_byte_ranges("bytes=0-4, 10-14", 930), Some(vec![(0, 4), (10, 14)]));
        // Backwards range is syntactically invalid -> None (serve 200)
        assert_eq!(get_byte_ranges("bytes=10-5", 930), None);
        // Zero-length file ignores Range -> None (serve 200)
        assert_eq!(get_byte_ranges("bytes=0-0", 0), None);
        // Sum of ranges > file size -> empty (416)
        assert_eq!(get_byte_ranges("bytes=0-500,0-500", 930), Some(vec![]));
    }
}
