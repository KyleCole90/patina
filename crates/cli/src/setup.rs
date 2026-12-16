//! Database bootstrap tasks. The console owns setting writes and cache
//! invalidation. Do not pass a different database to a child process.
use crate::Result;
use sqlx::PgPool;
use std::{
    env,
    process::{Command, Stdio},
};

pub(crate) fn setting(url: &str, name: &str, value: &str) -> Result<()> {
    let line = format!("setting set {name} {}", serde_json::to_string(value)?);
    let status =
        Command::new(env::var_os("CANVAS_CONSOLE").unwrap_or_else(|| "canvas-console".into()))
            .env("DATABASE_URL", url)
            .args(["-c", &line])
            .stdout(Stdio::null())
            .status()?;
    if !status.success() {
        return Err(format!("unable to set {name}").into());
    }
    Ok(())
}

// Psych preserves the other environments when rewriting security.yml.
// Only hashes cross the process boundary.
const SECURITY: &str = r#"
require "yaml"
require "securerandom"
require "erb"
require "digest/sha1"
require "tempfile"
path = File.realpath("config/security.yml")
File.open(path, "r") do |f|
  f.flock(File::LOCK_EX)
  config = YAML.load_file(path)
  section = config.fetch(ENV.fetch("RAILS_ENV", "development"))
  if section["encryption_key"].to_s.length < 20
    section["encryption_key"] = SecureRandom.hex(64)
    Tempfile.create("security", File.dirname(path)) do |tmp|
      YAML.dump(config, tmp)
      tmp.flush
      tmp.fsync
      File.rename(tmp.path, path)
    end
  end
  # Generation examines the YAML template, but key validation uses
  # its rendered deployment value (including Docker's ENCRYPTION_KEY).
  section = YAML.safe_load(ERB.new(File.read(path)).result, aliases: true).fetch(ENV.fetch("RAILS_ENV", "development"))
  [section["encryption_key"], *section["previous_encryption_keys"]].each { |k| puts Digest::SHA1.hexdigest(k) }
end
"#;

pub fn keys() -> Result<Vec<String>> {
    let out = Command::new("bundle")
        .args(["exec", "ruby", "-e", SECURITY])
        .stderr(Stdio::inherit())
        .output()?;
    if !out.status.success() {
        return Err("unable to read security.yml".into());
    }
    let hashes: Vec<_> = String::from_utf8(out.stdout)?
        .lines()
        .map(str::to_owned)
        .collect();
    if hashes.is_empty()
        || hashes
            .iter()
            .any(|h| h.len() != 40 || !h.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err("invalid security key hash".into());
    }
    Ok(hashes)
}

async fn environment(pool: &PgPool, url: &str, reset: bool) -> Result<()> {
    let hashes = keys()?;
    let old = canvas_db::settings::get(pool, "encryption_key_hash").await?;
    if !old.as_ref().is_some_and(|h| hashes.contains(h)) {
        if old.is_some() && !reset {
            return Err("encryption key is incorrect".into());
        }
        setting(url, "encryption_key_hash", &hashes[0])?;
    }
    if env::var_os("RAILS_HOST_WITH_PORT").is_none()
        && !crate::seed::config("domain")?["domain"].is_string()
    {
        return Err("Please configure domain.yml".into());
    }
    Ok(())
}

async fn accounts(pool: &PgPool) -> Result<()> {
    for (name, key) in [
        ("Default Account", "default_account_id"),
        ("Site Admin", "site_admin_account_id"),
    ] {
        let sql = include_str!("../../migrate/sql/default_account.sql")
            .replace("@setting", key)
            .replace("@name", name);
        sqlx::raw_sql(&sql).execute(pool).await?;
    }
    Ok(())
}

const TYPES: &str = r#"
require "erb"
require "yaml"
require "json"
puts JSON.generate(YAML.safe_load(ERB.new(File.read("app/messages/notification_types.yml")).result))
"#;

async fn notifications(pool: &PgPool) -> Result<()> {
    let out = Command::new("bundle")
        .args(["exec", "ruby", "-e", TYPES])
        .stderr(Stdio::inherit())
        .output()?;
    if !out.status.success() {
        return Err("invalid notification types".into());
    }
    let categories: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout)?;
    for group in categories {
        let category = group["category"].as_str().ok_or("missing category")?;
        for item in group["notifications"]
            .as_array()
            .ok_or("missing notifications")?
        {
            print!(".");
            let name = item["name"].as_str().ok_or("missing notification name")?;
            let delay = item["delay_for"].as_i64();
            type Existing = (i64, Option<String>, Option<i32>, Option<bool>);
            let row: Option<Existing> = sqlx::query_as(
                "SELECT id, category, delay_for, priority FROM notifications WHERE name=$1 ORDER BY id LIMIT 1")
                .bind(name).fetch_optional(pool).await?;
            if let Some((id, cat, old, priority)) = row {
                if cat.as_deref() != Some(category)
                    || old.map(i64::from) != delay
                    || priority != Some(false)
                {
                    sqlx::query("UPDATE notifications SET category=$1,delay_for=$2,priority=false,updated_at=now() WHERE id=$3")
                        .bind(category).bind(delay).bind(id).execute(pool).await?;
                }
            } else {
                sqlx::query("INSERT INTO notifications(name,subject,category,delay_for,priority,created_at,updated_at)
                             VALUES ($1,'No Subject',$2,$3,false,now(),now())")
                    .bind(name).bind(category).bind(delay).execute(pool).await?;
            }
        }
    }
    println!("\nNotifications Loaded");
    Ok(())
}

async fn evaluate(pool: &PgPool) -> Result<()> {
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM notifications ORDER BY id")
        .fetch_all(pool)
        .await?;
    // The template names use ActiveSupport's inflections (IDs, acronyms).
    let status=Command::new("bundle").args(["exec","ruby","-e",r#"
require "active_support/all"
require "json"
names = JSON.parse(ARGV.fetch(0))
templates = Dir["app/messages/*.erb"]
templates.each do |file|
  key = File.basename(file).split(".").first
  next if key.start_with?("_")
  puts "No notification found in db for #{key}" unless names.include?(key.titleize.gsub("Sms", "SMS"))
end
names.each do |name|
  prefix = name.downcase.gsub(/\s/, "_")
  puts "No notification files found for #{name}" if Dir["app/messages/#{prefix}.*.erb"].empty?
end
"#,&serde_json::to_string(&names)?]).status()?;
    if !status.success() {
        return Err("template evaluation failed".into());
    }
    Ok(())
}

pub async fn run(pool: &PgPool, url: &str, task: &str) -> Result<()> {
    match task {
        "ci:discard_past_quiz_event_partitions" => {
            return setting(url, "quiz_events_partitions_keep_months", "0");
        }
        "db:create_default_accounts" => return accounts(pool).await,
        _ => {}
    }
    environment(pool, url, task == "db:reset_encryption_key_hash").await?;
    let initial = task == "db:load_initial_data";
    let test = env::var("RAILS_ENV").as_deref() == Ok("test");
    if initial {
        accounts(pool).await?;
    }
    if initial || task == "db:configure_admin" {
        crate::admin::configure(pool, test).await?;
    }
    if initial || task == "db:configure_account_name" {
        let name = env::var("CANVAS_LMS_ACCOUNT_NAME").unwrap_or_default();
        if !name.is_empty() {
            sqlx::query(
                "UPDATE accounts SET name=$1,updated_at=now() WHERE name IS DISTINCT FROM $1
                     AND id=(SELECT value::bigint FROM settings WHERE name='default_account_id')",
            )
            .bind(name)
            .execute(pool)
            .await?;
        } else if !test {
            return Err("Set CANVAS_LMS_ACCOUNT_NAME".into());
        }
    }
    if initial || task == "db:configure_statistics_collection" {
        let value = env::var("CANVAS_LMS_STATS_COLLECTION").unwrap_or_default();
        if value.is_empty() && !test {
            return Err("Set CANVAS_LMS_STATS_COLLECTION to opt_in, anonymized or opt_out".into());
        }
        let mode = if value.is_empty() { "opt_out" } else { &value };
        if !matches!(mode, "opt_in" | "opt_out" | "anonymized") {
            return Err("invalid usage statistics mode".into());
        }
        setting(url, "usage_statistics_collection", mode)?;
        crate::counts::report(pool, url, mode).await?;
    }
    let task = if initial { "db:generate_data" } else { task };
    if matches!(task, "db:configure_default_settings" | "db:generate_data") {
        setting(url, "support_multiple_account_types", "false")?;
        setting(url, "show_opensource_linkback", "true")?;
    }
    if matches!(task, "db:load_notifications" | "db:generate_data") {
        notifications(pool).await?;
    }
    if matches!(
        task,
        "db:evaluate_notification_templates" | "db:generate_data"
    ) {
        evaluate(pool).await?;
    }
    if initial {
        println!("\nInitial data loaded");
    }
    Ok(())
}

// The legacy task destroys attachments before it examines the development
// adapter. It has no PostgreSQL database reset implementation.
pub async fn nuke(pool: &PgPool) -> Result<()> {
    use canvas_db::files_store::{soft_delete_attachment, touch_context};
    let attachments: Vec<(i64, Option<String>, Option<i64>)> =
        sqlx::query_as("SELECT id,context_type,context_id FROM public.attachments ORDER BY id")
            .fetch_all(pool)
            .await?;
    for (id, kind, context) in attachments {
        let now = sqlx::query_scalar("SELECT now() AT TIME ZONE 'UTC'")
            .fetch_one(pool)
            .await?;
        sqlx::query(
            "UPDATE public.content_tags SET workflow_state='deleted',updated_at=$1
          WHERE workflow_state <> 'deleted' AND ((content_type='Attachment' AND content_id=$2)
          OR (context_type='Attachment' AND context_id=$2))",
        )
        .bind(now)
        .bind(id)
        .execute(pool)
        .await?;
        sqlx::query("UPDATE public.media_objects SET attachment_id=NULL,updated_at=$1 WHERE attachment_id=$2")
            .bind(now).bind(id).execute(pool).await?;
        sqlx::query("UPDATE public.lti_assets SET workflow_state='deleted',updated_at=now() WHERE attachment_id=$1")
            .bind(id)
            .execute(pool)
            .await?;
        sqlx::query("UPDATE public.users u SET avatar_image_url=NULL FROM public.attachments a
             WHERE a.id=$1 AND a.context_type='User' AND a.context_id=u.id AND u.avatar_image_url LIKE '%'||a.uuid||'%'")
            .bind(id).execute(pool).await?;
        sqlx::query("DELETE FROM public.submission_draft_attachments WHERE attachment_id=$1")
            .bind(id)
            .execute(pool)
            .await?;
        soft_delete_attachment(pool, id, now).await?;
        if let (Some(kind), Some(context)) = (kind, context) {
            touch_context(pool, &kind, context, now).await?;
        }
    }
    Err("Attachments processed. PostgreSQL does not support the legacy SQLite reset.".into())
}

// canvas-migrate owns the migration catalog and installer. Its test
// installer prints the two completion messages without the per-template
// progress and diagnostics of the top-level task.
pub async fn initial(pool: &PgPool, url: &str, environment: &str) -> Result<()> {
    let mut command =
        Command::new(env::var_os("CANVAS_MIGRATE").unwrap_or_else(|| "canvas-migrate".into()));
    command
        .args([environment, "initial_setup"])
        .env("DATABASE_URL", url);
    if environment != "test" {
        if !command.status()?.success() {
            return Err("initial setup failed".into());
        }
        return Ok(());
    }
    let output = command.stderr(Stdio::inherit()).output()?;
    let text = String::from_utf8(output.stdout)?;
    if !output.status.success() {
        print!("{text}");
        return Err("initial setup failed".into());
    }
    let mut shard = canvas_db::shards::default_shard_id(pool).await?;
    if shard == 0 {
        shard = sqlx::query_scalar(
            r#"INSERT INTO switchman_shards("default",created_at,updated_at)
                                      VALUES(true,now(),now()) RETURNING id"#,
        )
        .fetch_one(pool)
        .await?;
    }
    println!("{shard}: {environment}:public");
    let prefix = text
        .strip_suffix("Notifications Loaded\n\nInitial data loaded\n")
        .unwrap_or(&text);
    print!("{prefix}");
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notifications")
        .fetch_one(pool)
        .await?;
    println!("{}\nNotifications Loaded", ".".repeat(count as usize));
    evaluate(pool).await?;
    println!("\nInitial data loaded");
    Ok(())
}

// The shard selector is the only reachable part of db:create_user.
// Canvas::DisableActivateBang raises before any user fields are read.
pub async fn create_user(pool: &PgPool) -> Result<()> {
    use std::io::{self, Write};
    let shards: Vec<String> =
        sqlx::query_scalar("SELECT coalesce(name,'public') FROM switchman_shards ORDER BY id")
            .fetch_all(pool)
            .await?;
    let default = shards.first().ok_or("No shards available")?;
    for (i, name) in shards.iter().enumerate() {
        println!("{}. {name}", i + 1);
    }
    print!("({default}) Select a Shard: |{default}| ");
    loop {
        io::stdout().flush()?;
        let mut input = String::new();
        if io::stdin().read_line(&mut input)? == 0 {
            return Err(
                "rake aborted!\nEOFError: The input stream is exhausted. (EOFError)".into(),
            );
        }
        let choice = input.trim();
        if choice.is_empty()
            || shards.iter().any(|s| s == choice)
            || choice
                .parse::<usize>()
                .is_ok_and(|n| (1..=shards.len()).contains(&n))
        {
            return Err("rake aborted!\nNotImplementedError: NotImplementedError (NotImplementedError)\nCanvas::DisableActivateBang#activate!".into());
        }
        let choices = (1..=shards.len())
            .map(|i| i.to_string())
            .chain(shards.iter().cloned())
            .collect::<Vec<_>>();
        print!("You must choose one of [{}].\n?  ", choices.join(", "));
    }
}
