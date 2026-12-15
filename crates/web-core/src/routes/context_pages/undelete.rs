//! The part of `routes::context_pages::undelete` other areas use; the rest is in
//! rust/crates/web-courses/src/routes/context_pages/undelete.rs.

use chrono::NaiveDateTime;
use serde_json::{Value, json};
use crate::api;
use crate::api::Fallback;

use canvas_db::undelete_rows::RecordKind;
use crate::routes::calendar::tz::CalTz;

pub fn serialized_column(row: &mut Value, name: &str, default: Value) -> Result<(), Fallback> {
    row[name] = match row[name].as_str() {
        Some(raw) if !raw.is_empty() => api::raised::yaml_json_utc(&api::raised::yaml(raw)?)?,
        _ => default,
    };
    Ok(())
}

/// ActiveRecord::Base#as_json, shared by ContextController and the
/// ActiveModel::Error base in Canvas Career validation.
pub fn model_json(kind: RecordKind, mut row: Value, zone: &CalTz) -> Result<Value, Fallback> {
        match kind {
            RecordKind::Group => {
                row["stuck_sis_fields"] = json!(row["stuck_sis_fields"].as_str().unwrap_or("").split(',')
                    .filter(|s| !s.is_empty()).collect::<Vec<_>>());
            }
            RecordKind::Assignment => {
                row.as_object_mut().expect("assignment").shift_remove("type");
                for key in ["lti_resource_link_title", "lti_resource_link_url", "lti_resource_link_custom_params",
                    "lti_resource_link_lookup_uuid", "line_item_resource_id", "line_item_tag"] {
                    row[key] = Value::Null;
                }
                if row["time_zone_edited"].is_null() { row["time_zone_edited"] = json!(""); }
                serialized_column(&mut row, "integration_data", json!({}))?;
                serialized_column(&mut row, "allowed_extensions", json!([]))?;
                row["turnitin_settings"] = Value::Object(canvas_serializers::assignment::turnitin_settings(
                    row["turnitin_settings"].as_str(), "immediate")?);
            }
            RecordKind::DiscussionTopic => {
                row.as_object_mut().expect("topic").shift_remove("type");
            }
            RecordKind::Collaboration => {
                row.as_object_mut().expect("collaboration").shift_remove("type");
                serialized_column(&mut row, "data", Value::Null)?;
            }
            RecordKind::Quiz => {
                serialized_column(&mut row, "quiz_data", Value::Null)?;
            }
            _ => {}
        }
        // ActiveRecord::Base#as_json applies serialization_excludes, including
        // the file verifier, to the response from ContextController.
        let excludes: &[&str] = match kind {
            RecordKind::Enrollment => &["uuid", "computed_final_score", "computed_current_score"],
            RecordKind::Quiz => &["access_code"],
            RecordKind::Collaboration => &["uuid"],
            RecordKind::Attachment => &["uuid", "namespace"],
            _ => &[],
        };
        for key in excludes {
            row.as_object_mut().expect("restore row").shift_remove(*key);
        }
        for (key, v) in row.as_object_mut().expect("row_to_json object") {
            if key.ends_with("_at") && let Some(s) = v.as_str()
                && let Ok(t) = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f")
            {
                *v = json!(crate::time_parse::oj_time(zone, t));
            }
        }
        Ok(row)
}
