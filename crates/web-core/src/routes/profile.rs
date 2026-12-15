//! The part of `routes::profile` other areas use; the rest is in
//! rust/crates/web-users/src/routes/profile.rs.

use serde_json::{Value, json};
use crate::api::Fallback;
use crate::page::Shell;

/// `Notification::ALLOWED_PUSH_NOTIFICATION_CATEGORIES`.
pub const PUSH_CATEGORIES: &str = "announcement,appointment_availability,appointment_cancelations,\
calendar,conversation_message,course_content,discussion_mention,reported_reply,due_date,grading,\
invitation,student_appointment_signups,submission_comment,discussion,discussion_entry";

/// The two notification preferences shared by the profile and course views.
pub async fn notification_options(pool: &canvas_db::PgPool, shell: &Shell) -> Result<(String, Value), Fallback> {
    let categories = canvas_db::settings::get(pool, "allowed_push_notification_categories")
        .await?
        .unwrap_or_else(|| PUSH_CATEGORIES.into());
    let l = shell.locale.as_str();
    let grading = canvas_db::notifications::first_in_category(pool, "Grading").await?;
    let send_scores = match grading {
        Some(id) if !shell.anonymous && shell.root_settings.not_false("allow_sending_scores_in_emails") => {
            let prefs = shell.user.preferences.as_deref().map(crate::api::raised::yaml).transpose()?;
            json!({
                "name": "send_scores_in_emails",
                "value": yaml_scalar(prefs.as_ref(), "send_scores_in_emails")?,
                "label": crate::i18n::t(
                    l,
                    "include_scores_when_alerting_about_grades_if_your__b221c2c8",
                    "Include scores when alerting about grades.\nIf your email is not an institution email this means sensitive content will be sent outside of the institution.",
                    &[],
                ),
                "id": format!("cat_{id}_option"),
            })
        }
        _ => Value::Null,
    };
    Ok((categories, send_scores))
}

/// A preference or setting the page prints as is, through `to_json`.
pub fn yaml_scalar(s: Option<&canvas_core::yaml::Value>, key: &str) -> Result<Value, Fallback> {
    match s.and_then(|v| v.get(key)) {
        None => Ok(Value::Null),
        Some(v) => crate::api::raised::yaml_as_json(v),
    }
}
