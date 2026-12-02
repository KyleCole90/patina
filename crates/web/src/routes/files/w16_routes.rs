//! Wave 16 route-coverage ports for `files`:
//! - `OPTIONS /api/v1/files/:id/create_success` (`files#api_create_success_cors`)
//! - `POST /api/v1/files/update_word_count` (`files#update_word_count`)
//! - `ActiveSupport::NumberHelper.number_to_human_size` for non-API `files#quota`
//! - `Folder.find_attachment_in_context_with_path` for `files#show_relative` / `file_contents`

use std::path::PathBuf;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::files_store as fdb;
use serde_json::json;

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};

/// `OPTIONS /api/v1/files/:id/create_success` (`files#api_create_success_cors`).
pub(super) async fn api_create_success_cors(State(_app): State<AppState>, req: Request) -> Response {
    let origin = req.headers().get(header::ORIGIN).cloned();
    let wants_json = crate::routes::inbox::wants_json(&req);
    let mut res = StatusCode::OK.into_response();
    apply_open_cors(res.headers_mut(), origin.as_ref());
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(if wants_json { "application/json" } else { "text/html" }),
    );
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res
}

fn apply_open_cors(headers: &mut HeaderMap, origin: Option<&HeaderValue>) {
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        origin.cloned().unwrap_or_else(|| HeaderValue::from_static("")),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
        HeaderValue::from_static("true"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("POST, PUT, DELETE, GET, OPTIONS"),
    );
    headers.insert(
        header::ACCESS_CONTROL_REQUEST_METHOD,
        HeaderValue::from_static("*"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(
            "Origin, X-Requested-With, Content-Type, Accept, Authorization, Accept-Encoding",
        ),
    );
}

fn load_jwt_keys() -> Vec<String> {
    let root = PathBuf::from(std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into()));
    let Ok(text) = std::fs::read_to_string(root.join("config/security.yml")) else {
        return vec![];
    };
    let mut keys = Vec::new();
    let mut in_jwt = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("jwt_encryption_keys:") {
            in_jwt = true;
            continue;
        }
        if in_jwt {
            if let Some(rest) = trimmed.strip_prefix('-') {
                let k = rest.trim().trim_matches(|c| c == '\'' || c == '"');
                if k.len() == 64 {
                    keys.push(k.to_string());
                }
            } else if !trimmed.is_empty() && !trimmed.starts_with('#') {
                in_jwt = false;
            }
        }
    }
    keys
}

/// `POST /api/v1/files/update_word_count` (`files#update_word_count`).
pub(super) async fn update_word_count(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, update_word_count_action).await
}

async fn update_word_count_action(call: Call) -> Result<Response, Fallback> {
    let Some(jwt) = call.params.get("attachment_jwt").filter(|s| !s.trim().is_empty()) else {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Missing attachment_jwt param" }),
        ));
    };
    let Some(wc_raw) = call.params.get("word_count").filter(|s| !s.trim().is_empty()) else {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Missing word_count param" }),
        ));
    };
    let keys = load_jwt_keys();
    let Some(claims) = crate::file_store::decode_jwt(jwt, &keys, call.ctx.clock.now().timestamp()) else {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Invalid attachment_jwt param" }),
        ));
    };
    let id_opt = claims
        .get("id")
        .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
    let word_count = match wc_raw.trim().parse::<i32>() {
        Ok(n) => n,
        Err(_) => {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "message": "Invalid word_count param" }),
            ));
        }
    };
    let Some(id) = id_opt else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    if !fdb::update_attachment_word_count(pool, id, word_count, call.ctx.clock.now_naive()).await? {
        return Ok(call.error(ApiError::NotFound));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `ActiveSupport::NumberHelper.number_to_human_size` (base 1024, precision 3,
/// significant digits, strip insignificant zeros).
pub(super) fn number_to_human_size(bytes: i64) -> String {
    if bytes == 1 {
        return "1 Byte".to_string();
    }
    if bytes < 1024 {
        return format!("{bytes} Bytes");
    }
    const UNITS: &[&str] = &["Bytes", "KB", "MB", "GB", "TB", "PB", "EB"];
    let mut val = bytes as f64;
    let mut idx = 0usize;
    while val >= 1024.0 && idx + 1 < UNITS.len() {
        val /= 1024.0;
        idx += 1;
    }
    // 3 significant digits
    let digits = if val >= 100.0 {
        0
    } else if val >= 10.0 {
        1
    } else {
        2
    };
    let factor = 10f64.powi(digits);
    let rounded = (val * factor).round() / factor;
    let mut s = format!("{rounded:.*}", digits as usize);
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    format!("{s} {}", UNITS[idx])
}

fn percent_unescape(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

fn matches_name(name: Option<&str>, target: &str) -> bool {
    let Some(name) = name else { return false };
    if name == target || name.eq_ignore_ascii_case(target) {
        return true;
    }
    let unescaped = percent_unescape(name);
    unescaped == target || unescaped.eq_ignore_ascii_case(target)
}

/// `Folder.find_attachment_in_context_with_path(context, path)`.
pub(super) async fn find_attachment_in_context_with_path(
    pool: &canvas_db::PgPool,
    context_type: &str,
    context_id: i64,
    path: &str,
) -> Result<Option<i64>, Fallback> {
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() < 2 {
        return Ok(None);
    }
    let root_name = parts[0];
    let roots = fdb::root_folder_ids_by_name(pool, context_type, context_id, root_name).await?;
    for root_id in roots {
        if let Some(att_id) = find_in_folder(pool, root_id, &parts[1..]).await? {
            return Ok(Some(att_id));
        }
    }
    Ok(None)
}

fn find_in_folder<'a>(
    pool: &'a canvas_db::PgPool,
    folder_id: i64,
    components: &'a [&'a str],
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Option<i64>, Fallback>> + Send + 'a>>
{
    Box::pin(async move {
        if components.is_empty() {
            return Ok(None);
        }
        let head = components[0];
        let rest = &components[1..];
        if rest.is_empty() {
            let atts = fdb::visible_folder_attachment_ids(pool, folder_id).await?;
            if let Some((id, _, _)) = atts.iter().find(|(_, dn, _)| matches_name(dn.as_deref(), head)) {
                return Ok(Some(*id));
            }
            if let Some((id, _, _)) = atts.iter().find(|(_, _, fn_)| matches_name(fn_.as_deref(), head)) {
                return Ok(Some(*id));
            }
            return Ok(None);
        }
        let subs = fdb::sub_folder_ids_by_name(pool, folder_id, head).await?;
        for sub_id in subs {
            if let Some(att_id) = find_in_folder(pool, sub_id, rest).await? {
                return Ok(Some(att_id));
            }
        }
        Ok(None)
    })
}

#[cfg(test)]
mod tests {
    use super::number_to_human_size;

    #[test]
    fn human_size_matches_rails() {
        assert_eq!(number_to_human_size(0), "0 Bytes");
        assert_eq!(number_to_human_size(1), "1 Byte");
        assert_eq!(number_to_human_size(2), "2 Bytes");
        assert_eq!(number_to_human_size(512), "512 Bytes");
        assert_eq!(number_to_human_size(1023), "1023 Bytes");
        assert_eq!(number_to_human_size(1024), "1 KB");
        assert_eq!(number_to_human_size(1025), "1 KB");
        assert_eq!(number_to_human_size(1536), "1.5 KB");
        assert_eq!(number_to_human_size(10240), "10 KB");
        assert_eq!(number_to_human_size(1_048_576), "1 MB");
        assert_eq!(number_to_human_size(52_428_800), "50 MB");
        assert_eq!(number_to_human_size(524_288_000), "500 MB");
        assert_eq!(number_to_human_size(1_073_741_824), "1 GB");
        assert_eq!(number_to_human_size(2_147_483_648), "2 GB");
        assert_eq!(number_to_human_size(1_234_567), "1.18 MB");
    }
}
