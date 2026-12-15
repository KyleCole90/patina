//! The part of `routes::assignments::web_actions` other areas use; the rest is in
//! rust/crates/web-assignments/src/routes/assignments/web_actions.rs.

use serde_json::{Value, json};

/// `update_new_quizzes_params` for a `quiz_lti?` new record: `settings["new_quizzes"]`
/// gets `type` then `anonymous_participants`, each only when its param is present.
/// Returns `(map, invalid_type)` where `invalid_type` is true when `new_quizzes_quiz_type`
/// is not one of the allowed values.
pub fn new_quizzes_settings(
    ap: &indexmap::IndexMap<String, crate::api::Param>,
) -> (serde_json::Map<String, Value>, bool) {
    let mut nq = serde_json::Map::new();
    let mut invalid_type = false;
    // `.present?`: a JSON `false` is blank too
    let present = |k: &str| {
        ap.get(k)
            .filter(|p| !matches!(p, crate::api::Param::Bool(false)))
            .and_then(crate::api::Param::text)
            .filter(|s| !s.trim().is_empty())
    };
    if let Some(t) = present("new_quizzes_quiz_type") {
        if !matches!(t, "graded_quiz" | "graded_survey" | "ungraded_survey") {
            invalid_type = true;
        }
        nq.insert("type".into(), json!(t));
    }
    if let Some(v) = present("new_quizzes_anonymous_submission") {
        // `ActiveModel::Type::Boolean.new.cast`
        let on = !matches!(v.to_ascii_lowercase().as_str(), "0" | "f" | "false" | "off");
        nq.insert("anonymous_participants".into(), json!(on));
    }
    (nq, invalid_type)
}
