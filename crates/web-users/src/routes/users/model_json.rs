//! `record.to_json` for the models `users#create` returns: every column in
//! table order except each model's `serialization_excludes`, read through
//! the getters Rails serializes with.

pub use canvas_web_core::routes::users::model_json::*;

use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::routes::calendar::tz::CalTz;

fn serialized(m: &mut Map<String, Value>, col: &str, empty: Value) -> Result<(), Fallback> {
    let v = match m.get(col) {
        Some(Value::String(raw)) if !raw.trim().is_empty() => {
            crate::api::raised::yaml_as_json(&crate::api::raised::yaml(raw)?)?
        }
        _ => empty,
    };
    m.insert(col.into(), v);
    Ok(())
}

/// `{"user": user.as_json}`; `stuck` is the order the save marked sticky
/// fields in. After a self-enrollment Rails holds `updated_at` second.
pub(super) async fn user(pool: &canvas_db::PgPool, zone: &CalTz, id: i64, stuck: &[&str], updated_first: bool) -> Result<Value, Fallback> {
    let mut m = row(
        pool,
        "users",
        id,
        &["uuid", "phone", "features_used", "otp_secret_key_enc", "otp_secret_key_salt", "otp_communication_channel_id"],
        zone,
    )
    .await?;
    if m.get("short_name").is_none_or(Value::is_null) {
        let name = m.get("name").cloned().unwrap_or(Value::Null);
        m.insert("short_name".into(), name);
    }
    if m.get("avatar_state").is_none_or(Value::is_null) {
        m.insert("avatar_state".into(), json!("none"));
    }
    serialized(&mut m, "preferences", json!({}))?;
    m.insert("stuck_sis_fields".into(), json!(stuck));
    if updated_first {
        let mut out = Map::new();
        if let Some(v) = m.shift_remove("id") {
            out.insert("id".into(), v);
        }
        if let Some(v) = m.shift_remove("updated_at") {
            out.insert("updated_at".into(), v);
        }
        out.extend(m);
        m = out;
    }
    Ok(json!({ "user": m }))
}

pub(super) async fn communication_channel(pool: &canvas_db::PgPool, zone: &CalTz, id: i64) -> Result<Value, Fallback> {
    let m = row(pool, "communication_channels", id, &["confirmation_code"], zone).await?;
    Ok(json!({ "communication_channel": m }))
}

/// `{"course": course.as_json}` for a course whose quota and time zone come
/// from a root account with the defaults.
pub(super) async fn course(pool: &canvas_db::PgPool, zone: &CalTz, id: i64, root: &canvas_db::accounts_rows::AccountRow) -> Result<Value, Fallback> {
    let mut m = row(pool, "courses", id, &["uuid"], zone).await?;
    if m.get("storage_quota").is_none_or(Value::is_null) {
        let mut quota = None;
        if let Some(mut aid) = m.get("account_id").and_then(Value::as_i64) {
            for _ in 0..16 {
                if aid == root.id {
                    quota = root.default_storage_quota;
                    break;
                }
                let Some(a) = canvas_db::accounts_rows::find_account(pool, aid).await? else {
                    break;
                };
                if let Some(q) = a.default_storage_quota {
                    quota = Some(q);
                    break;
                }
                let Some(p) = a.parent_account_id else {
                    break;
                };
                aid = p;
            }
        }
        m.insert("storage_quota".into(), json!(quota.unwrap_or(500_000_000)));
    }
    if m.get("time_zone").is_none_or(Value::is_null) {
        let tz = root
            .default_time_zone
            .as_deref()
            .filter(|z| !z.is_empty())
            .and_then(crate::time_parse::known_zone)
            .map_or_else(|| "Etc/UTC".to_string(), |z| z.iana);
        m.insert("time_zone".into(), json!(tz));
    }
    serialized(&mut m, "settings", json!({}))?;
    serialized(&mut m, "tab_configuration", json!([]))?;
    // `add_setting :allow_student_forum_attachments, boolean: true, default: true`
    // shadows the column of that name
    let setting = m.get("settings").and_then(|v| v.get("allow_student_forum_attachments")).cloned();
    let forum = match setting {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => b,
        Some(Value::String(v)) => matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on" | "t" | "y"),
        Some(Value::Number(n)) => n.as_i64() == Some(1),
        Some(_) => false,
    };
    m.insert("allow_student_forum_attachments".into(), json!(forum));
    let stuck: Vec<String> = match m.get("stuck_sis_fields") {
        Some(Value::String(s)) => s.split(',').filter(|f| !f.is_empty()).map(str::to_string).collect(),
        _ => vec![],
    };
    m.insert("stuck_sis_fields".into(), json!(stuck));
    Ok(json!({ "course": m }))
}
