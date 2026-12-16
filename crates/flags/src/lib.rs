//! Canvas feature flags: the definitions in `config/feature_flags/*.yml` and
//! evaluation against the `feature_flags` table, with account-chain, course,
//! user, and site-admin inheritance. Every route group reads flags through
//! [`Env`].

pub mod defs;
pub mod eval;
pub mod hooks;
pub mod policy;

pub use defs::{AppliesTo, Definition, Environment, Registry, State};
pub use eval::{Env, EvalError, Kind, Lookup, Resolved, Target};
