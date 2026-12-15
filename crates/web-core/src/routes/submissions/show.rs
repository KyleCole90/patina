//! The part of `routes::submissions::previews::show` other areas use; the rest is in
//! rust/crates/web-submissions/src/routes/submissions/show.rs.

use canvas_core::yaml;
use canvas_db::speedgrader_rows as sgdb;
use canvas_db::submissions_rows as sdb;
use serde_json::{Map, Value, json};
use crate::routes::speedgrader::common::{json_f64, opt_time, yaml_to_json};
use crate::api::Fallback;

/// `Assignment#attributes` as `to_json` writes it: table columns in order, times at second
/// precision in UTC, the YAML-serialized columns decoded, then the model's virtual attributes.
pub async fn assignment_attributes_json(pool: &canvas_db::PgPool, id: i64) -> Result<Map<String, Value>, Fallback> {
    let (row, types) = sdb::assignment_row_json(pool, id).await?.ok_or(Fallback::NOT_FOUND)?;
    let Value::Object(row) = serde_json::from_str::<Value>(&row).unwrap_or(Value::Object(Map::new())) else {
        return Ok(Map::new());
    };
    let mut out = Map::new();
    for (col, ty) in types {
        let v = row.get(&col).cloned().unwrap_or(Value::Null);
        let v = match (col.as_str(), ty.as_str(), v) {
            (_, "timestamp without time zone", Value::String(t)) => {
                if let Some(prefix) = t.get(..19) {
                    Value::String(format!("{prefix}Z"))
                } else {
                    Value::String(t)
                }
            }
            (_, "double precision", Value::Number(n)) => n.as_f64().map_or(Value::Null, json_f64),
            ("allowed_extensions", _, v) | ("turnitin_settings", _, v) | ("integration_data", _, v) => {
                let empty = if col == "allowed_extensions" { json!([]) } else { json!({}) };
                match v {
                    Value::Null => empty,
                    Value::String(raw) if raw.trim().is_empty() => empty,
                    Value::String(raw) => yaml::decode(&raw).map(|y| yaml_to_json(&y)).unwrap_or(empty),
                    other => other,
                }
            }
            (_, "numeric", Value::Number(n)) => n.as_f64().map_or(Value::Null, json_f64),
            (_, _, v) => v,
        };
        out.insert(col, v);
    }
    // `attribute :lti_resource_link_custom_params` and the other virtual attributes
    for virt in [
        "lti_resource_link_custom_params",
        "lti_resource_link_lookup_uuid",
        "lti_resource_link_url",
        "lti_resource_link_title",
        "line_item_resource_id",
        "line_item_tag",
    ] {
        out.insert(virt.into(), Value::Null);
    }
    Ok(out)
}

pub fn full_user_json(u: &sgdb::FullUserRow) -> Value {
    let preferences = u
        .preferences
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| yaml::decode(s).ok())
        .map(|y| yaml_to_json(&y))
        .unwrap_or_else(|| json!({}));
    let stuck_sis = match u.stuck_sis_fields.as_deref().map(str::trim) {
        Some(s) if !s.is_empty() => Value::Array(
            s.split(',')
                .map(|part| Value::String(part.trim().to_string()))
                .collect(),
        ),
        _ => json!([]),
    };
    let features_used = u
        .features_used
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| yaml::decode(s).ok())
        .map(|y| yaml_to_json(&y))
        .unwrap_or(Value::Null);
    let mut m = Map::new();
    m.insert("id".into(), json!(u.id));
    m.insert("name".into(), json!(u.name));
    m.insert("sortable_name".into(), json!(u.sortable_name));
    m.insert("workflow_state".into(), json!(u.workflow_state));
    m.insert("time_zone".into(), json!(u.time_zone));
    m.insert("uuid".into(), json!(u.uuid));
    m.insert("created_at".into(), opt_time(Some(u.created_at)));
    m.insert("updated_at".into(), opt_time(Some(u.updated_at)));
    m.insert("avatar_image_url".into(), json!(u.avatar_image_url));
    m.insert("avatar_image_source".into(), json!(u.avatar_image_source));
    m.insert("avatar_image_updated_at".into(), opt_time(u.avatar_image_updated_at));
    m.insert("phone".into(), json!(u.phone));
    m.insert("school_name".into(), json!(u.school_name));
    m.insert("school_position".into(), json!(u.school_position));
    m.insert("short_name".into(), json!(u.short_name));
    m.insert("deleted_at".into(), opt_time(u.deleted_at));
    m.insert("show_user_services".into(), json!(u.show_user_services));
    m.insert("reminder_time_for_due_dates".into(), json!(u.reminder_time_for_due_dates));
    m.insert("reminder_time_for_grading".into(), json!(u.reminder_time_for_grading));
    m.insert("storage_quota".into(), json!(u.storage_quota));
    m.insert("visible_inbox_types".into(), json!(u.visible_inbox_types));
    m.insert("subscribe_to_emails".into(), json!(u.subscribe_to_emails));
    m.insert("features_used".into(), features_used);
    m.insert("preferences".into(), preferences);
    m.insert("avatar_state".into(), json!(u.avatar_state.as_deref().unwrap_or("none")));
    m.insert("locale".into(), json!(u.locale));
    m.insert("browser_locale".into(), json!(u.browser_locale));
    m.insert("unread_conversations_count".into(), json!(u.unread_conversations_count));
    m.insert("stuck_sis_fields".into(), stuck_sis);
    m.insert("public".into(), json!(u.public));
    m.insert("otp_secret_key_enc".into(), json!(u.otp_secret_key_enc));
    m.insert("otp_secret_key_salt".into(), json!(u.otp_secret_key_salt));
    m.insert("otp_communication_channel_id".into(), json!(u.otp_communication_channel_id));
    m.insert("initial_enrollment_type".into(), json!(u.initial_enrollment_type));
    m.insert("crocodoc_id".into(), json!(u.crocodoc_id));
    m.insert("last_logged_out".into(), opt_time(u.last_logged_out));
    m.insert("lti_context_id".into(), json!(u.lti_context_id));
    m.insert("turnitin_id".into(), json!(u.turnitin_id));
    m.insert("lti_id".into(), json!(u.lti_id));
    m.insert("pronouns".into(), json!(u.pronouns));
    m.insert("root_account_ids".into(), json!(u.root_account_ids));
    m.insert("merged_into_user_id".into(), json!(u.merged_into_user_id));
    m.insert("instructure_identity_id".into(), json!(u.instructure_identity_id));
    json!({ "user": Value::Object(m) })
}
