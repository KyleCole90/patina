//! `record.to_json` for the models `users#create` returns: every column in
//! table order except each model's `serialization_excludes`, read through
//! the getters Rails serializes with.

use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::users_rows as db;
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use crate::api::Fallback;

/// `TimeWithZone#as_json` in UTC.
pub(super) fn ts(t: NaiveDateTime) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn is_pg_timestamp(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 19 && b[4] == b'-' && b[7] == b'-' && b[10] == b'T' && b[13] == b':' && b[16] == b':'
        && s[..19].bytes().enumerate().all(|(i, c)| matches!(i, 4 | 7 | 10 | 13 | 16) || c.is_ascii_digit())
        && (b.len() == 19 || (b[19] == b'.' && s[20..].bytes().all(|c| c.is_ascii_digit())))
}

async fn row(pool: &canvas_db::PgPool, table: &str, id: i64, excludes: &[&str]) -> Result<Map<String, Value>, Fallback> {
    let raw = db::row_json(pool, table, id).await?.ok_or(Fallback("model_json missing row"))?;
    let Value::Object(mut m) = serde_json::from_str::<Value>(&raw).map_err(|_| Fallback("model_json row"))? else {
        return Err(Fallback("model_json row"));
    };
    for k in excludes {
        m.shift_remove(*k);
    }
    for v in m.values_mut() {
        if let Value::String(s) = v {
            if is_pg_timestamp(s) {
                *s = format!("{}Z", &s[..19]);
            }
        }
    }
    Ok(m)
}

/// A serialized column's Ruby value as JSON.
fn yaml_json(v: &Yaml) -> Result<Value, Fallback> {
    Ok(match v {
        Yaml::Nil => Value::Null,
        Yaml::Bool(b) => json!(b),
        Yaml::Int(i) => json!(i),
        Yaml::Str(s) | Yaml::Symbol(s) => json!(s),
        Yaml::Time(t) | Yaml::DateTime(t) if t.utc => json!(format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            t.year, t.month, t.day, t.hour, t.min, t.sec
        )),
        Yaml::Array(a) => Value::Array(a.iter().map(yaml_json).collect::<Result<_, _>>()?),
        Yaml::Hash(h) | Yaml::HashWithIndifferentAccess(h) => {
            let mut m = Map::new();
            for (k, v) in h {
                let key = match k {
                    Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
                    _ => return Err(Fallback("model_json non-string hash key")),
                };
                m.insert(key, yaml_json(v)?);
            }
            Value::Object(m)
        }
        _ => return Err(Fallback("model_json serialized value")),
    })
}

fn serialized(m: &mut Map<String, Value>, col: &str, empty: Value) -> Result<(), Fallback> {
    let v = match m.get(col) {
        Some(Value::String(raw)) if !raw.trim().is_empty() => {
            yaml_json(&yaml::decode(raw).map_err(|_| Fallback("model_json yaml"))?)?
        }
        _ => empty,
    };
    m.insert(col.into(), v);
    Ok(())
}

/// `{"user": user.as_json}`; `stuck` is the order the save marked sticky
/// fields in. After a self-enrollment Rails holds `updated_at` second.
pub(super) async fn user(pool: &canvas_db::PgPool, id: i64, stuck: &[&str], updated_first: bool) -> Result<Value, Fallback> {
    let mut m = row(
        pool,
        "users",
        id,
        &["uuid", "phone", "features_used", "otp_secret_key_enc", "otp_secret_key_salt", "otp_communication_channel_id"],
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

pub(super) async fn pseudonym(pool: &canvas_db::PgPool, id: i64) -> Result<Value, Fallback> {
    let mut m = row(
        pool,
        "pseudonyms",
        id,
        &["crypted_password", "password_salt", "persistence_token", "single_access_token", "perishable_token", "reset_password_token", "sis_ssha"],
    )
    .await?;
    let stuck: Vec<String> = match m.get("stuck_sis_fields") {
        Some(Value::String(s)) => s.split(',').filter(|f| !f.is_empty()).map(str::to_string).collect(),
        _ => vec![],
    };
    m.insert("stuck_sis_fields".into(), json!(stuck));
    if let Some(Value::String(s)) = m.get("unique_ids") {
        let v: Value = serde_json::from_str(s).map_err(|_| Fallback("model_json unique_ids"))?;
        m.insert("unique_ids".into(), v);
    }
    Ok(json!({ "pseudonym": m }))
}

pub(super) async fn communication_channel(pool: &canvas_db::PgPool, id: i64) -> Result<Value, Fallback> {
    let m = row(pool, "communication_channels", id, &["confirmation_code"]).await?;
    Ok(json!({ "communication_channel": m }))
}

/// `{"course": course.as_json}` for a course whose quota and time zone come
/// from a root account with the defaults.
pub(super) async fn course(pool: &canvas_db::PgPool, id: i64, root: &canvas_db::accounts_rows::AccountRow) -> Result<Value, Fallback> {
    let mut m = row(pool, "courses", id, &["uuid"]).await?;
    if m.get("storage_quota").is_none_or(Value::is_null) {
        if root.default_storage_quota.is_some() || m.get("account_id").and_then(Value::as_i64) != Some(root.id) {
            return Err(Fallback("model_json course storage quota"));
        }
        m.insert("storage_quota".into(), json!(500_000_000));
    }
    if m.get("time_zone").is_none_or(Value::is_null) {
        if root.default_time_zone.as_deref().is_some_and(|z| !z.is_empty() && z != "Etc/UTC" && z != "UTC") {
            return Err(Fallback("model_json course time zone"));
        }
        m.insert("time_zone".into(), json!("Etc/UTC"));
    }
    serialized(&mut m, "settings", json!({}))?;
    serialized(&mut m, "tab_configuration", json!([]))?;
    // `add_setting :allow_student_forum_attachments, boolean: true, default: true`
    // shadows the column of that name
    let setting = m.get("settings").and_then(|v| v.get("allow_student_forum_attachments")).cloned();
    let forum = match setting {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => b,
        Some(Value::String(v)) => matches!(v.as_str(), "1" | "true" | "yes" | "on" | "t" | "y"),
        Some(_) => return Err(Fallback("model_json course forum attachments setting")),
    };
    m.insert("allow_student_forum_attachments".into(), json!(forum));
    let stuck: Vec<String> = match m.get("stuck_sis_fields") {
        Some(Value::String(s)) => s.split(',').filter(|f| !f.is_empty()).map(str::to_string).collect(),
        _ => vec![],
    };
    m.insert("stuck_sis_fields".into(), json!(stuck));
    Ok(json!({ "course": m }))
}
