//! The part of `routes::feature_flags` other areas use; the rest is in
//! rust/crates/web-auth/src/routes/feature_flags.rs.

use canvas_flags::EvalError;
use crate::api::Fallback;

impl From<EvalError> for Fallback {
    fn from(e: EvalError) -> Fallback {
        crate::api::raised::db_err(e)
    }
}

impl From<canvas_db::Error> for Fallback {
    fn from(e: canvas_db::Error) -> Fallback {
        EvalError::Db(e).into()
    }
}
