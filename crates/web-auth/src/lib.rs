//! canvas-web's `auth` routes (action_not_found, auth, bookmarks, chrome, feature_flags, gated, health, info, jobs, microfrontends, misc, raw_request, registration, release_notes, security).
//! Split out of canvas-web by rust/scripts/split-web; see rust/docs/group-worker.md.
//! A module whose shared items live in canvas-web-core glob-imports its core
//! half (`pub use canvas_web_core::routes::<area>::*`), so its own private
//! items shadow that glob by design.
#![allow(hidden_glob_reexports)]

pub use canvas_web_core::*;

pub mod routes;
