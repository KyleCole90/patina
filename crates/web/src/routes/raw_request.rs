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
        let kept = parts.clone();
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
        let mut parts = self.parts.clone();
        let header = |k: &str| self.parts.headers.get(k).and_then(|v| v.to_str().ok());
        // Rack::MethodOverride runs before routing and error reporting.
        if parts.method == axum::http::Method::POST
            && let Some(method) = call.params.get("_method").or_else(|| header("x-http-method-override"))
            && let Ok(method) = method.to_ascii_uppercase().parse::<axum::http::Method>()
        {
            parts.method = method;
        }
        // serve_json has already accepted any multipart body as text fields.
        let request_parameters = api::error_report::inspect_body(header("content-type"), &self.body)
            .unwrap_or_else(|| "{}".into());
        let path = api::error_report::route_path_parameters(&parts);
        let path: Vec<(&str, &str)> = path.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let get = |key: &str| path.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
        let mut meta = match (get("controller"), get("action")) {
            (Some(c), Some(a)) => format!("o={c};n={a};"),
            // an overridden method no route takes: the router's 404 comes first
            _ if parts.method != self.parts.method => return Err(Fallback::NO_ROUTE),
            // the request reached a Rust handler for a Rails route
            _ => return Err(crate::page::error_pages::rust_bug(format!("{} {} outside the route table", parts.method, parts.uri.path()))),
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
        let id = api::error_report::log_team(&call.ctx, &parts, &raised, &api::error_report::request_context_id(), team).await?;
        Ok(call.error(ApiError::Json(
            status,
            serde_json::json!({
                "errors": [{ "message": "An error occurred.", "error_code": error_code }],
                "error_report_id": id,
            }),
        )))
    }
}
