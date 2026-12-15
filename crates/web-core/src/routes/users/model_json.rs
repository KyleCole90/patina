//! The part of `routes::users::model_json` other areas use; the rest is in
//! rust/crates/web-users/src/routes/users/model_json.rs.

use canvas_db::users_rows as db;
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::routes::calendar::tz::CalTz;

/// `TimeWithZone#as_json` in UTC.
pub fn ts(t: NaiveDateTime) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn is_pg_timestamp(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 19 && b[4] == b'-' && b[7] == b'-' && b[10] == b'T' && b[13] == b':' && b[16] == b':'
        && s[..19].bytes().enumerate().all(|(i, c)| matches!(i, 4 | 7 | 10 | 13 | 16) || c.is_ascii_digit())
        && (b.len() == 19 || (b[19] == b'.' && s[20..].bytes().all(|c| c.is_ascii_digit())))
}

pub async fn row(pool: &canvas_db::PgPool, table: &str, id: i64, excludes: &[&str], zone: &CalTz) -> Result<Map<String, Value>, Fallback> {
    let raw = db::row_json(pool, table, id).await?.ok_or(Fallback::NOT_FOUND)?;
    let Value::Object(mut m) = serde_json::from_str::<Value>(&raw).expect("row_to_json gives valid JSON") else {
        unreachable!("row_to_json gives an object");
    };
    for k in excludes {
        m.shift_remove(*k);
    }
    for v in m.values_mut() {
        if let Value::String(s) = v {
            if is_pg_timestamp(s) {
                if let Ok(t) = NaiveDateTime::parse_from_str(&s[..19], "%Y-%m-%dT%H:%M:%S") {
                    *s = crate::time_parse::oj_time(zone, t);
                }
            }
        }
    }
    Ok(m)
}

pub async fn pseudonym(pool: &canvas_db::PgPool, zone: &CalTz, id: i64) -> Result<Value, Fallback> {
    let mut m = row(
        pool,
        "pseudonyms",
        id,
        &["crypted_password", "password_salt", "persistence_token", "single_access_token", "perishable_token", "reset_password_token", "sis_ssha"],
        zone,
    )
    .await?;
    let stuck: Vec<String> = match m.get("stuck_sis_fields") {
        Some(Value::String(s)) => s.split(',').filter(|f| !f.is_empty()).map(str::to_string).collect(),
        _ => vec![],
    };
    m.insert("stuck_sis_fields".into(), json!(stuck));
    if let Some(Value::String(s)) = m.get("unique_ids") {
        let v: Value = serde_json::from_str(s).unwrap_or(Value::Null);
        m.insert("unique_ids".into(), v);
    }
    Ok(json!({ "pseudonym": m }))
}
