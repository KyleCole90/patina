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
    /// `ActionController::ParameterMissing` (`params.require`, `params.expect`)
    /// as `api_error_json` renders it.
    pub fn param_missing(param: &str) -> ApiError {
        ApiError::Json(StatusCode::BAD_REQUEST, json!({"errors": [{"message": format!("{param} is missing")}]}))
    }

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

/// One `errors.add`: the attribute (`"base"` for `errors.add(:base, ...)`),
/// the message, and the type (`:blank` and the like, or the message itself
/// when a string was added).
pub type RecordError<'a> = (&'a str, &'a str, &'a str);

/// `Api::Errors::Reporter.to_json(record.errors)`, which `render json:` uses
/// for any `ActiveModel::Errors` (`recursively_transform_errors`): errors
/// grouped by attribute in the order they were added, `base` as a null
/// attribute.
/// A `RecordInvalid` rescued in the API (`api_error_json`): 422 with
/// `Api::Errors::Reporter.to_hash`, a flat list of `field`, `message` and
/// `error_code`, and no ErrorReport.
pub fn record_invalid(call: &super::Call, errors: &[RecordError]) -> Response {
    let list: Vec<Value> = errors
        .iter()
        .map(|&(field, message, code)| json!({ "field": field, "message": message, "error_code": code }))
        .collect();
    call.error(super::ApiError::Json(StatusCode::UNPROCESSABLE_ENTITY, json!({ "errors": list })))
}

pub fn record_errors(errors: &[RecordError]) -> Value {
    let mut by = serde_json::Map::new();
    for &(attr, message, ty) in errors {
        let attribute = if attr == "base" { Value::Null } else { attr.into() };
        let list = by.entry(attr.to_string()).or_insert_with(|| json!([]));
        if let Value::Array(list) = list {
            list.push(json!({ "attribute": attribute, "message": message, "type": ty }));
        }
    }
    json!({ "errors": by })
}
