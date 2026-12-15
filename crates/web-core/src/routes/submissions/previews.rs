//! The part of `routes::submissions::previews` other areas use; the rest is in
//! rust/crates/web-submissions/src/routes/submissions/previews.rs.

#[path = "show.rs"]
pub mod show;
pub use show::full_user_json;
pub use show::assignment_attributes_json;
