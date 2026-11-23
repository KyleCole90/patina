//! The API's error responses (`render_json_unauthorized`,
//! `ApplicationController#api_error_json`).

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use serde_json::{Value, json};

use super::json::Encoding;

#[derive(Debug)]
pub enum ApiError {
    /// `render_unauthorized_action` with no user: 401.
    Unauthenticated,
    /// `render_unauthorized_action` with a user: 403.
    Unauthorized,
    /// `ActiveRecord::RecordNotFound`.
    NotFound,
    /// Any other exception Rails maps to `status`: the generic body.
    Status(StatusCode),
    /// A controller's own `render json:, status:`.
    Json(StatusCode, Value),
}

impl ApiError {
    pub fn render(self, enc: Encoding) -> Response {
        match self {
            ApiError::Unauthenticated => {
                let mut res = enc.render(
                    StatusCode::UNAUTHORIZED,
                    json!({"status": "unauthenticated", "errors": [{"message": "user authorization required"}]}),
                );
                res.headers_mut().insert(
                    header::WWW_AUTHENTICATE,
                    HeaderValue::from_static("Bearer realm=\"canvas-lms\""),
                );
                res
            }
            ApiError::Unauthorized => {
                let mut res = enc.render(
                    StatusCode::FORBIDDEN,
                    json!({"status": "unauthorized", "errors": [{"message": "user not authorized to perform that action"}]}),
                );
                // render_unauthorized_action's set_no_cache_headers
                let h = res.headers_mut();
                h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
                h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                res
            }
            ApiError::NotFound => enc.render(
                StatusCode::NOT_FOUND,
                json!({"errors": [{"message": "The specified resource does not exist."}]}),
            ),
            ApiError::Status(status) => {
                // "Not Found" -> "not_found", as `api_error_json` builds it
                let code = status
                    .canonical_reason()
                    .unwrap_or("error")
                    .to_ascii_lowercase()
                    .replace(' ', "_");
                enc.render(
                    status,
                    json!({"errors": [{"message": "An error occurred.", "error_code": code}]}),
                )
            }
            ApiError::Json(status, body) => enc.render(status, body),
        }
    }
}
