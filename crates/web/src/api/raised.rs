//! What a handler does when a query it runs fails.
//!
//! When Postgres raises on a statement, Rails raises on the same statement:
//! `rescue_action_in_api`/`rescue_action_in_public` writes an `ErrorReport`
//! and answers 500. Rust answers that 500 itself ([`Fallback::after_write`]);
//! proxying would only make Rails run the same failing statement again. An
//! error Rust alone hits, decoding a row say, is a port gap Rails doesn't
//! share: that request still goes to Rails under `reason`.

use crate::api::Fallback;
use canvas_flags::EvalError;

/// `.map_err(db_err)` on a database, policy-load or flag-evaluation call.
pub fn db_err<E: std::fmt::Debug + 'static>(e: E) -> Fallback {
    db_err_as(e, "db error")
}

/// [`db_err`] with the reason a Rust-only error falls back under.
pub fn db_err_as<E: std::fmt::Debug + 'static>(e: E, reason: &'static str) -> Fallback {
    let mut any: Box<dyn std::any::Any> = Box::new(e);
    if let Some(flag) = any.downcast_mut::<EvalError>() {
        match std::mem::replace(flag, EvalError::Unported("")) {
            EvalError::Unported(why) => return Fallback(why),
            EvalError::Db(e) => any = Box::new(e),
        }
    }
    match any.downcast::<canvas_db::Error>() {
        Ok(e) if raised_in_rails_too(&e) => Fallback::after_write(*e),
        _ => Fallback(reason),
    }
}

/// Postgres raised, or the connection failed: Rails' statement fails alike.
fn raised_in_rails_too(e: &canvas_db::Error) -> bool {
    matches!(
        e,
        canvas_db::Error::Database(_)
            | canvas_db::Error::Io(_)
            | canvas_db::Error::PoolTimedOut
            | canvas_db::Error::PoolClosed
    )
}

/// `YAML.load` of a stored column, as Canvas's `SafeYAML` loads it.
///
/// Where Psych raises too (a class Canvas doesn't permit), the request gets
/// Rails' 500 and `ErrorReport`. YAML this decoder doesn't model goes to
/// Rails; `canvas-core`'s `psych_diff` corpus shows every row Rails wrote in
/// the slot DBs decodes, so that only happens to hand-made YAML.
pub fn yaml(raw: &str) -> Result<canvas_core::yaml::Value, Fallback> {
    canvas_core::yaml::decode(raw).map_err(yaml_err)
}

/// `.map_err(raised::yaml_err)` on [`canvas_core::yaml::decode`].
pub fn yaml_err(e: canvas_core::yaml::Error) -> Fallback {
    if e.raised_in_rails_too() {
        Fallback::after_write(e)
    } else {
        Fallback(YAML_UNMODELED)
    }
}

/// `value.as_json` of a value [`yaml`] loaded (`canvas_core::yaml_json`).
pub fn yaml_json(v: &canvas_core::yaml::Value) -> Result<serde_json::Value, Fallback> {
    v.as_json().map_err(|_| Fallback(YAML_UNMODELED))
}

const YAML_UNMODELED: &str = "yaml the Rust decoder doesn't model";
