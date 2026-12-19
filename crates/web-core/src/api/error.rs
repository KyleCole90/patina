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
        // `authorized_action` refuses inside the action, whose after_actions
        // (`log_page_view`) run; a before_action's refusal marks itself
        // `Filters::Halted`
        let refusal = matches!(self, ApiError::Unauthenticated | ApiError::Unauthorized);
        let res = self.render_body(enc);
        if refusal { crate::session_sync::Filters::Ran.mark(res) } else { res }
    }

    fn render_body(self, enc: Encoding) -> Response {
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
        .map(|&(field, message, code)| json!({ "field": field, "message": record_message(message, code), "error_code": code }))
        .collect();
    call.error(super::ApiError::Json(StatusCode::UNPROCESSABLE_ENTITY, json!({ "errors": list })))
}

/// ActiveModel's stock validation messages. Custom messages and codes
/// supplied by the controller pass through verbatim.
fn record_message<'a>(message: &'a str, code: &str) -> std::borrow::Cow<'a, str> {
    let locale = super::locale::current();
    if locale == "en" {
        return message.into();
    }
    let count = match (code, message) {
        ("blank", "can't be blank") | ("invalid", "is invalid") |
        ("inclusion", "is not included in the list") | ("not_a_number", "is not a number") |
        ("taken", "has already been taken") | ("required", "must exist") => "",
        ("greater_than_or_equal_to", "must be greater than or equal to 0") => "0",
        ("less_than_or_equal_to", "must be less than or equal to 100") => "100",
        ("too_long", "is too long (maximum is 255 characters)") => {
            return crate::i18n::t_count(locale, "errors.messages.too_long",
                "is too long (maximum is 1 character)", message, 255, &[]).into();
        }
        _ => return message.into(),
    };
    crate::i18n::t(locale, &format!("errors.messages.{code}"), message, &[("count", count)]).into()
}

pub fn record_errors(errors: &[RecordError]) -> Value {
    let mut by = serde_json::Map::new();
    for &(attr, message, ty) in errors {
        let attribute = if attr == "base" { Value::Null } else { attr.into() };
        let list = by.entry(attr.to_string()).or_insert_with(|| json!([]));
        if let Value::Array(list) = list {
            list.push(json!({ "attribute": attribute, "message": record_message(message, ty), "type": ty }));
        }
    }
    json!({ "errors": by })
}
