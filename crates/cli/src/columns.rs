//! Persist the ignored-column list used during online schema changes.
use crate::Result;
use sqlx::PgPool;
use std::{
    io::Write,
    process::{Command, Stdio},
};

// Use the configured Consul ACL and the same KV protocol as DynamicSettings.
// Credentials are passed through stdin and never placed in arguments.
const KV: &str = r#"
require "json"
require "diplomat"
require "redis"
config = JSON.parse(STDIN.read)
Diplomat.configure do |c|
  c.url = config.fetch("url")
  c.acl_token = config["acl_token"]
end
action, key, value = ARGV
if action == "get"
  begin
    puts "Ignored Columns: #{Diplomat::Kv.get(key)}"
  rescue Diplomat::KeyNotFound
    puts "Ignored Columns: -"
  end
else
  cache = Redis.new(host: ENV.fetch("CANVAS_REDIS_HOST", "redis"),
                    port: ENV.fetch("CANVAS_REDIS_PORT", 6379).to_i,
                    db: ENV["RAILS_ENV"] == "test" ? ENV.fetch("PARALLEL_INDEX", 1).to_i : 0)
  value.empty? ? Diplomat::Kv.delete(key) : Diplomat::Kv.put(key, value)
  cache.del("schema_cache")
end
"#;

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
            "SELECT column_name::text FROM information_schema.columns WHERE table_schema='public' AND table_name=$1")
            .bind(table).fetch_all(pool).await?;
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
        let mut columns = requested.split(separator).collect::<Vec<_>>();
        println!(
            "Ignoring columns for {table}: [{}] (parsed from '{requested}' using delimiter '{separator}')",
            columns.join(", ")
        );
        columns.retain(|name| !existing.iter().any(|s| s.as_str() == *name));
        value = columns.join(",");
    }
    let mut cfg = crate::seed::config("consul")?;
    let host = cfg["host"].as_str().ok_or("missing Consul host")?;
    let port = cfg["port"].as_u64().ok_or("missing Consul port")?;
    let scheme = if cfg["ssl"] == false { "http" } else { "https" };
    cfg["url"] = format!("{scheme}://{host}:{port}").into();
    let environment = cfg["environment"]
        .as_str()
        .ok_or("missing Consul environment")?;
    let key = format!("store/canvas/{environment}/activerecord/ignored_columns/{table}");
    let mut child = Command::new("bundle")
        .args(["exec", "ruby", "-e", KV, "--", action, &key, &value])
        .stdin(Stdio::piped())
        .spawn()?;
    let written = child
        .stdin
        .take()
        .unwrap()
        .write_all(serde_json::to_string(&cfg)?.as_bytes());
    let status = child.wait()?;
    written?;
    if !status.success() {
        return Err("ignored-column operation failed".into());
    }
    Ok(())
}
