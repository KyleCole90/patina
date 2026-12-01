//! Time the request spent in SQL (`db_runtime`, which `RequestThrottle`
//! reads from `process_action`'s payload; sqlx's `sqlx::query` events, summed
//! by the server's tracing layer) and in outbound HTTP (`CanvasHttp.cost`).

use std::cell::Cell;
use std::future::Future;

/// Seconds a request spent waiting on others.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Totals {
    pub db: f64,
    pub http: f64,
}

tokio::task_local! {
    static TOTALS: Cell<Totals>;
}

/// Runs `f`, returning its output and the seconds its queries and
/// outbound HTTP calls took.
pub async fn scope<F: Future>(f: F) -> (F::Output, Totals) {
    TOTALS
        .scope(Cell::new(Totals::default()), async {
            let out = f.await;
            (out, TOTALS.with(Cell::get))
        })
        .await
}

/// Adds one statement's execution time to the running request's total.
pub fn add(secs: f64) {
    let _ = TOTALS.try_with(|c| c.set(Totals { db: c.get().db + secs, ..c.get() }));
}

/// Adds one outbound HTTP request's time (`CanvasHttp.increment_cost`).
pub fn add_http(secs: f64) {
    let _ = TOTALS.try_with(|c| c.set(Totals { http: c.get().http + secs, ..c.get() }));
}
