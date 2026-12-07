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
/// `canvas-core`'s `psych_diff` corpus shows every row Rails wrote in the
/// slot DBs decodes to the value Psych gives. Anything else goes to Rails:
/// where Psych raises too, Rails renders its own 500 page (Rust's after-write
/// 500 has no HTML page), and before a write proxying is exact. After a write,
/// map with `Fallback::after_write`, which reports Psych's class.
pub fn yaml(raw: &str) -> Result<canvas_core::yaml::Value, Fallback> {
    canvas_core::yaml::decode(raw).map_err(yaml_err)
}

/// `.map_err(raised::yaml_err)` on [`canvas_core::yaml::decode`].
pub fn yaml_err(_: canvas_core::yaml::Error) -> Fallback {
    Fallback(YAML_FALLBACK)
}

/// `value.as_json` of a value [`yaml`] loaded (`canvas_core::yaml_json`).
///
/// A `TimeWithZone` goes to Rails: actions render it in the stored zone or in
/// the request's (the timetable API answers UTC), which `as_json` can't tell.
pub fn yaml_json(v: &canvas_core::yaml::Value) -> Result<serde_json::Value, Fallback> {
    if has_time_with_zone(v) {
        return Err(Fallback("stored yaml TimeWithZone as json"));
    }
    yaml_as_json(v)
}

/// `value.as_json` where the action renders the loaded value itself
/// (`to_json` of the column or of the record): a `TimeWithZone` prints in
/// the zone it was stored with, as Psych's `init_with` rebuilds it.
pub fn yaml_as_json(v: &canvas_core::yaml::Value) -> Result<serde_json::Value, Fallback> {
    v.as_json().map_err(|_| Fallback(YAML_FALLBACK))
}

/// `value.as_json` where `render json:` encodes the loaded value: Canvas's
/// `JsonTimeInUTC` prints a `TimeWithZone` in UTC.
pub fn yaml_json_utc(v: &canvas_core::yaml::Value) -> Result<serde_json::Value, Fallback> {
    v.as_json_utc().map_err(|_| Fallback(YAML_FALLBACK))
}

/// `key.to_s` for a loaded hash key (`stringify_keys`, `Hash#as_json`).
pub fn yaml_key(k: &canvas_core::yaml::Value) -> Result<String, Fallback> {
    k.key_to_s().map_err(|_| Fallback(YAML_FALLBACK))
}

fn has_time_with_zone(v: &canvas_core::yaml::Value) -> bool {
    use canvas_core::yaml::Value as Y;
    match v {
        Y::Object { class, .. } if class == "ActiveSupport::TimeWithZone" => true,
        Y::Array(items) => items.iter().any(has_time_with_zone),
        Y::Hash(e) | Y::HashWithIndifferentAccess(e) | Y::Object { ivars: e, .. } => {
            e.iter().any(|(k, v)| has_time_with_zone(k) || has_time_with_zone(v))
        }
        _ => false,
    }
}

const YAML_FALLBACK: &str = "stored yaml Psych rejects or Rust doesn't model";

/// `.map_err(raised::stored_yaml)` on the module YAML column parsers.
pub fn stored_yaml(e: canvas_db::modules_rows::StoredYamlError) -> Fallback {
    match e {
        canvas_db::modules_rows::StoredYamlError::Yaml(e) => yaml_err(e),
        canvas_db::modules_rows::StoredYamlError::Shape(_) => Fallback("module yaml shape"),
    }
}
