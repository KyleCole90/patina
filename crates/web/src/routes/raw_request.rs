//! A request kept whole for the `ErrorReport` row Rails writes when an
//! action raises (`api::error_report`).

use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::Response;

use crate::api::{self, ApiError, Call, Fallback};

type Outcome = Result<Response, Fallback>;

/// The request line, headers and body, kept for the `ErrorReport` a
/// `raise ActionController::BadRequest` writes.
pub(crate) struct RawRequest {
    parts: axum::http::request::Parts,
    body: axum::body::Bytes,
}

impl RawRequest {
    pub(crate) async fn split(req: Request) -> Result<(Request, RawRequest), Response> {
        let (parts, body) = req.into_parts();
        let body = axum::body::to_bytes(body, 64 << 20).await.map_err(|_| {
            axum::response::IntoResponse::into_response((axum::http::StatusCode::PAYLOAD_TOO_LARGE, "body too large"))
        })?;
        let mut copy = axum::http::Request::builder().method(parts.method.clone()).uri(parts.uri.clone()).version(parts.version);
        if let Some(h) = copy.headers_mut() {
            *h = parts.headers.clone();
        }
        let (mut kept, ()) = copy.body(()).expect("copied request line").into_parts();
        if let Some(ci) = parts.extensions.get::<axum::extract::ConnectInfo<std::net::SocketAddr>>() {
            kept.extensions.insert(*ci);
        }
        let req = Request::from_parts(parts, axum::body::Body::from(body.clone()));
        Ok((req, RawRequest { parts: kept, body }))
    }

    /// `rescue_action_in_api` for `raise ActionController::BadRequest, message`:
    /// an ErrorReport row and its id in the 400 body.
    /// `context` is what `get_context` found (`t=` and `i=` in the request's
    /// meta headers, after the controller and action).
    /// `team` owns the file that raised (`config/teams/*.yml`), or "unknown".
    pub(crate) async fn bad_request(&self, call: &Call, team: &str, message: &str, context: Option<(&str, i64)>) -> Outcome {
        self.raised(call, team, "ActionController::BadRequest", message, StatusCode::BAD_REQUEST, "bad_request", context).await
    }

    /// `rescue_action_in_api` for any exception `api_error_json` doesn't
    /// name: "An error occurred." with the status's `error_code`.
    pub(crate) async fn raised(
        &self,
        call: &Call,
        team: &str,
        class: &str,
        message: &str,
        status: StatusCode,
        error_code: &str,
        context: Option<(&str, i64)>,
    ) -> Outcome {
        let content_type = self.parts.headers.get(axum::http::header::CONTENT_TYPE).and_then(|v| v.to_str().ok());
        // `request.request_parameters`: Rack reads a body with no type as a form
        let request_parameters = match content_type {
            _ if self.body.is_empty() => api::error_report::inspect_form(b""),
            None => api::error_report::inspect_form(&self.body),
            Some(t) if t.starts_with("multipart/") || t.starts_with("text/x-json") || t.starts_with("application/jsonrequest") => {
                return Err(Fallback("BadRequest error report with a multipart body"));
            }
            // a type no params parser reads leaves them empty
            Some(t) => api::error_report::inspect_body(Some(t), &self.body).unwrap_or_else(|| api::error_report::inspect_form(b"")),
        };
        let path = api::error_report::route_path_parameters(&self.parts);
        let path: Vec<(&str, &str)> = path.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let get = |key: &str| path.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
        let mut meta = match (get("controller"), get("action")) {
            (Some(c), Some(a)) => format!("o={c};n={a};"),
            _ => return Err(Fallback("BadRequest error report outside the route table")),
        };
        if let Some((t, i)) = context {
            meta.push_str(&format!("t={t};i={i};"));
        }
        let raised = api::error_report::Raised {
            class,
            message,
            response_code: status.as_u16(),
            meta_headers: &meta,
            path_parameters: &path,
            request_parameters: &request_parameters,
            json: true,
        };
        let id = api::error_report::log_team(&call.ctx, &self.parts, &raised, &api::error_report::request_context_id(), team).await?;
        Ok(call.error(ApiError::Json(
            status,
            serde_json::json!({
                "errors": [{ "message": "An error occurred.", "error_code": error_code }],
                "error_report_id": id,
            }),
        )))
    }
}
