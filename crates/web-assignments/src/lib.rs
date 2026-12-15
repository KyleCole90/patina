//! canvas-web's `assignments` routes (assignments, grading_config, grading_content).
//! Split out of canvas-web by rust/scripts/split-web; see rust/docs/group-worker.md.
//! A module whose shared items live in canvas-web-core glob-imports its core
//! half (`pub use canvas_web_core::routes::<area>::*`), so its own private
//! items shadow that glob by design.
#![allow(hidden_glob_reexports)]

pub use canvas_web_core::*;

pub mod routes;
