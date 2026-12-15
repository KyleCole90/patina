//! The Respondus SOAP endpoint (`gems/plugins/respondus_soap_endpoint`):
//! `RespondusSoapEndpoint::Middleware` answers `POST /api/respondus/soap`
//! before any controller runs, with soap4r's rpc/encoded envelopes and the
//! servant `RespondusAPIPort`.
//!
//! Rails' `make_call` loads the user (writes: the login registry, a failed
//! login count, the user's time zone, the token's `last_used_at`), then the
//! session, then runs the method. Here every read and every reason to fall
//! back comes first; the login writes come last, so a fallback never
//! follows a write. A QTI import (`do_import` past its checks) is decided
//! with the reads and written after the login holds.

pub use canvas_web_core::routes::respondus::*;
mod context;
mod soap;
use std::io::Write;

use axum::Router;
use axum::response::IntoResponse;
use axum::routing::post;
use super::ported;
use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new().route(
        "/api/respondus/soap",
        ported(post(soap_endpoint).get(soap_endpoint).put(soap_endpoint).patch(soap_endpoint).delete(soap_endpoint)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn casts_ids_like_active_model() {
        assert_eq!(cast_id("12"), Some(12));
        assert_eq!(cast_id(" 12abc"), Some(12));
        assert_eq!(cast_id("abc"), None);
        assert_eq!(cast_id(""), None);
    }
}
