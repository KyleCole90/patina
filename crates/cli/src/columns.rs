//! Persist the ignored-column list used during online schema changes.
use crate::Result;
use canvas_core::security::decode64;
use canvas_web_core::{
    canvas_http::service_request,
    routes::auth::redis_client::RedisClient,
};
use serde_json::Value;
use sqlx::PgPool;
use std::env;

fn encode_segment(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn decode_consul_kv_response(body: &[u8]) -> Result<String> {
    let parsed: Value = serde_json::from_slice(body)?;
    let entry = parsed
        .as_array()
        .and_then(|arr| arr.first())
        .ok_or("unexpected Consul KV response")?;
    match &entry["Value"] {
        Value::Null => Ok(String::new()),
        Value::String(encoded) => {
            let bytes = decode64(encoded).ok_or("invalid base64 value from Consul")?;
            Ok(String::from_utf8(bytes)?)
        }
        _ => Err("unexpected Consul KV Value field".into()),
    }
}

async fn consul_get(url: &str, token: Option<&str>) -> Result<Option<String>> {
    let mut headers = Vec::new();
    if let Some(tok) = token {
        headers.push(("X-Consul-Token", tok));
    }
    let resp = service_request("GET", url, &headers, &[])
        .await
        .map_err(|e| format!("Consul GET failed: {e:?}"))?;
    match resp.status {
        404 => Ok(None),
        200 => Ok(Some(decode_consul_kv_response(&resp.body)?)),
        status => Err(format!("Consul GET failed with HTTP {status}").into()),
    }
}

async fn consul_write(url: &str, token: Option<&str>, value: &str) -> Result<()> {
    let mut headers = Vec::new();
    if let Some(tok) = token {
        headers.push(("X-Consul-Token", tok));
    }
    let (method, body): (&'static str, &[u8]) = if value.is_empty() {
        ("DELETE", &[])
    } else {
        ("PUT", value.as_bytes())
    };
    let resp = service_request(method, url, &headers, body)
        .await
        .map_err(|e| format!("Consul {method} failed: {e:?}"))?;
    if !(200..300).contains(&resp.status) {
        return Err(format!("Consul {method} failed with HTTP {}", resp.status).into());
    }
    Ok(())
}

pub async fn run(pool: &PgPool, action: &str, args: &str) -> Result<()> {
    let (table, requested) = args.split_once(',').unwrap_or((args, ""));
    if table.is_empty()
        || !table
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err("invalid table name".into());
    }
    let mut value = String::new();
    if action == "set" {
        let existing: Vec<String> = sqlx::query_scalar(
            "SELECT column_name::text FROM information_schema.columns
             WHERE table_schema='public' AND table_name=$1
             ORDER BY ordinal_position",
        )
        .bind(table)
        .fetch_all(pool)
        .await?;
        if existing.is_empty() {
            eprintln!(
                "Model for table '{table}' not found or has no backing table; NOT ignoring any columns."
            );
            return Ok(());
        }
        if requested.is_empty() {
            return Err("missing columns".into());
        }
        let separator = if requested.contains('+') { '+' } else { ',' };
        if separator == ',' {
            eprintln!(
                "DEPRECATED: Using comma-separated columns. Use '+' as delimiter instead."
            );
        }
        let mut columns = requested.split(separator).collect::<Vec<_>>();
        println!(
            "Ignoring columns for {table}: [{}] (parsed from '{requested}' using delimiter '{separator}')",
            columns.join(", ")
        );
        let real_columns: Vec<&str> = existing
            .iter()
            .filter(|col| columns.iter().any(|c| *c == col.as_str()))
            .map(String::as_str)
            .collect();
        if !real_columns.is_empty() {
            eprintln!(
                "NOT ignoring column '{}' from '{table}' since the column(s) already exist. Has the migration already run?",
                real_columns.join(",")
            );
            columns.retain(|name| !existing.iter().any(|s| s.as_str() == *name));
        }
        value = columns.join(",");
        if value.is_empty() {
            eprintln!(
                "No columns set for ignoring; removing all ignored columns for '{table}' instead."
            );
        }
    }
    let cfg = crate::setup::config_with_erb("consul")?;
    let host = cfg["host"].as_str().ok_or("missing Consul host")?;
    let port = cfg["port"]
        .as_u64()
        .or_else(|| cfg["port"].as_str().and_then(|s| s.parse().ok()))
        .ok_or("missing Consul port")?;
    let scheme = if cfg["ssl"] == false { "http" } else { "https" };
    let environment = cfg["environment"]
        .as_str()
        .ok_or("missing Consul environment")?;
    let token = cfg["acl_token"].as_str().filter(|t| !t.is_empty());
    let env_seg = encode_segment(environment);
    let url = format!(
        "{scheme}://{host}:{port}/v1/kv/store/canvas/{env_seg}/activerecord/ignored_columns/{table}"
    );
    if action == "get" {
        match consul_get(&url, token).await? {
            Some(cols) => println!("Ignored Columns: {cols}"),
            None => println!("Ignored Columns: -"),
        }
    } else {
        consul_write(&url, token, &value).await?;
        let test_mode = env::var("RAILS_ENV").as_deref() == Ok("test");
        let mut cache = RedisClient::connect(test_mode)
            .map_err(|e| format!("unable to connect to Redis: {e}"))?;
        cache
            .del("schema_cache")
            .map_err(|e| format!("unable to invalidate schema_cache: {e:?}"))?;
        cache
            .del("rails80:schema_cache")
            .map_err(|e| format!("unable to invalidate rails80:schema_cache: {e:?}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_consul_kv_json_payloads() {
        // "col_a,col_b" base64 = "Y29sX2EsY29sX2I="
        let body = br#"[{"LockIndex":0,"Key":"store/canvas/test/activerecord/ignored_columns/users","Flags":0,"Value":"Y29sX2EsY29sX2I=","CreateIndex":1,"ModifyIndex":1}]"#;
        assert_eq!(decode_consul_kv_response(body).unwrap(), "col_a,col_b");

        let empty = br#"[{"Key":"k","Value":null}]"#;
        assert_eq!(decode_consul_kv_response(empty).unwrap(), "");
    }

    #[test]
    fn encodes_consul_environment_segment() {
        assert_eq!(encode_segment("prod/us-east"), "prod/us-east");
        assert_eq!(encode_segment("my env"), "my%20env");
    }
}
