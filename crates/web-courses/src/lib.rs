//! canvas-web's `courses` routes (audit, block_editor_templates, context_pages, courses, enrollments, k5_subject).
//! Split out of canvas-web by rust/scripts/split-web; see rust/docs/group-worker.md.
//! A module whose shared items live in canvas-web-core glob-imports its core
//! half (`pub use canvas_web_core::routes::<area>::*`), so its own private
//! items shadow that glob by design.
#![allow(hidden_glob_reexports)]

pub use canvas_web_core::*;

pub mod routes;
