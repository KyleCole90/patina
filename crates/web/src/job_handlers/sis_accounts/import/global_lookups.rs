//! GlobalLookups synchronization for SIS pseudonym creates, updates, and SIS ID changes.
//! Mirrors `GlobalLookups.enabled?` (disabled by default in OSS Canvas unless
//! `global_lookups.yml` sets `ddb_table_name`) and `Pseudonym#ensure_global_lookup_record`.
use super::super::{Call, Env, JobError, PerformableMethod, R, RubyJob, RubyOptions, bulk, ruby};
use canvas_core::id::IDS_PER_SHARD;
use canvas_web_core::dynamodb::{self, Client, Rb};
use serde_json::{Map, Value, json};
use yaml_rust2::Yaml;

pub(super) struct Config {
    pub(super) endpoint: String,
    pub(super) region: String,
    pub(super) table: String,
    pub(super) vault_path: Option<String>,
}

async fn settings(pool: &sqlx::PgPool) -> Yaml {
    let raw = canvas_web_core::dynamic_settings::find(None)
        .tree("private")
        .fetch(
            Some(pool),
            super::super::super::app().test_mode,
            "global_lookups.yml",
            Some(Some("{}".into())),
        )
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| "{}".into());
    yaml_rust2::YamlLoader::load_from_str(&raw)
        .ok()
        .and_then(|d| d.into_iter().next())
        .unwrap_or(Yaml::Null)
}

fn setting(s: &Yaml, key: &str) -> Option<String> {
    match &s[key] {
        Yaml::String(v) | Yaml::Real(v) if !v.is_empty() => Some(v.clone()),
        Yaml::Integer(i) => Some(i.to_string()),
        Yaml::Boolean(b) => Some(b.to_string()),
        _ => None,
    }
}

pub(super) async fn load_config(pool: &sqlx::PgPool) -> Option<Config> {
    let s = settings(pool).await;
    let table = setting(&s, "ddb_table_name")?;
    let region = setting(&s, "ddb_region").unwrap_or_else(|| "us-east-1".into());
    let endpoint = setting(&s, "ddb_endpoint").unwrap_or_else(|| format!("https://dynamodb.{region}.amazonaws.com"));
    let vault_path = setting(&s, "vault_credential_path");
    Some(Config {
        endpoint,
        region,
        table,
        vault_path,
    })
}

pub(super) async fn enabled(env: &Env<'_>) -> bool {
    let ctrl = super::control_pool(env);
    load_config(&ctrl).await.is_some()
}

pub(super) async fn sync_or_enqueue(
    env: &Env<'_>,
    shard_id: Option<i64>,
    pseudonym_id: i64,
    force: bool,
) -> Result<(), JobError> {
    if !enabled(env).await {
        return Ok(());
    }
    if env.local {
        return sync_pseudonym(env, shard_id, pseudonym_id, force).await;
    }
    let ctrl = super::control_pool(env);
    let method = PerformableMethod::on_record("Pseudonym", pseudonym_id, "ensure_global_lookup_record")
        .kwarg("force", R::Bool(force));
    let opts = RubyOptions {
        shard_id: match shard_id {
            Some(id) => Some(id),
            None => ruby::shard_id_from_default(canvas_db::default_shard_id(&ctrl).await?),
        },
        ..Default::default()
    };
    let mut tx = canvas_db::shards::job_transaction(&ctrl).await?;
    ruby::enqueue(&mut tx, &RubyJob::PerformableMethod(method), &opts, env.now())
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;
    tx.commit().await?;
    Ok(())
}

pub(in crate::job_handlers::sis_accounts) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let id = bulk::record(Some(&call.receiver), "Pseudonym")?;
    let force = matches!(call.keyword("force"), Some(R::Bool(true)));
    sync_pseudonym(env, call.shard_id, id, force).await
}

fn global_id(shard: i64, id: i64) -> i64 {
    if shard == 0 || id / IDS_PER_SHARD != 0 {
        id
    } else {
        shard * IDS_PER_SHARD + id
    }
}

pub(super) async fn sync_pseudonym(
    env: &Env<'_>,
    shard_id: Option<i64>,
    pseudonym_id: i64,
    force: bool,
) -> Result<(), JobError> {
    let ctrl = super::control_pool(env);
    let Some(cfg) = load_config(&ctrl).await else {
        return Ok(());
    };
    let row: Option<(i64, i64, Option<String>, Option<String>, String, String)> = sqlx::query_as(
        "SELECT user_id, account_id, sis_user_id, integration_id, unique_id_normalized, workflow_state
         FROM pseudonyms WHERE id = $1",
    )
    .bind(pseudonym_id)
    .fetch_optional(env.pool)
    .await?;
    let Some((user_id, account_id, sis_user_id, integration_id, unique_id, workflow_state)) = row else {
        return Err(JobError::not_found("Pseudonym"));
    };
    let shard = match shard_id {
        Some(id) => id,
        None => canvas_db::default_shard_id(&ctrl).await?,
    };
    let creds = dynamodb::credentials(
        "global_lookups_creds",
        cfg.vault_path.as_deref(),
        super::super::super::app().test_mode,
    )
    .map_err(|e| JobError::new(e.0))?;
    let client = Client {
        endpoint: cfg.endpoint,
        region: cfg.region,
        creds,
    };
    let now = chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(env.now(), chrono::Utc);
    let global_pseudo = global_id(shard, pseudonym_id);
    let global_user = global_id(shard, user_id);
    let global_account = global_id(shard, account_id);
    let mut keys: Vec<(&str, String)> = vec![("unique_id", unique_id)];
    if let Some(sis) = sis_user_id.filter(|s| !s.is_empty()) {
        keys.push(("sis_user_id", sis));
    }
    if let Some(int) = integration_id.filter(|s| !s.is_empty()) {
        keys.push(("integration_id", int));
    }
    for (lookup_type, lookup_value) in keys {
        let mut item = Map::new();
        item.insert("pk".into(), Rb::Str(format!("{lookup_type}#{global_account}#{lookup_value}")).to_attr());
        item.insert("sk".into(), Rb::Str(format!("pseudonym#{global_pseudo}")).to_attr());
        item.insert("shard_id".into(), Rb::Int(shard.to_string()).to_attr());
        item.insert("user_id".into(), Rb::Int(global_user.to_string()).to_attr());
        item.insert("account_id".into(), Rb::Int(global_account.to_string()).to_attr());
        item.insert("pseudonym_id".into(), Rb::Int(global_pseudo.to_string()).to_attr());
        item.insert("workflow_state".into(), Rb::Str(workflow_state.clone()).to_attr());
        item.insert("force".into(), Rb::Bool(force).to_attr());
        let body = if workflow_state == "deleted" {
            json!({
                "TableName": cfg.table,
                "Key": {
                    "pk": item["pk"],
                    "sk": item["sk"],
                }
            })
        } else {
            json!({
                "TableName": cfg.table,
                "Item": Value::Object(item),
            })
        };
        let op = if workflow_state == "deleted" { "DeleteItem" } else { "PutItem" };
        client
            .call(op, &body, now)
            .await
            .map_err(|e| JobError::new(e.0))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn spawn_dynamodb_double() -> (String, Arc<Mutex<Vec<(String, Value)>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let recorded: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
        let store = recorded.clone();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let store = store.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let header_end = loop {
                        let Ok(n) = sock.read(&mut tmp).await else { return };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..header_end]);
                    let mut target = String::new();
                    let mut content_len = 0usize;
                    for line in head.lines().skip(1) {
                        if let Some((k, v)) = line.split_once(':') {
                            if k.eq_ignore_ascii_case("x-amz-target") {
                                target = v.trim().to_owned();
                            } else if k.eq_ignore_ascii_case("content-length") {
                                content_len = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }
                    while buf.len() - header_end < content_len {
                        let Ok(n) = sock.read(&mut tmp).await else { return };
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                    }
                    let body: Value = serde_json::from_slice(&buf[header_end..header_end + content_len])
                        .unwrap_or(Value::Null);
                    store.lock().unwrap().push((target, body));
                    let resp = b"HTTP/1.1 200 OK\r\nContent-Type: application/x-amz-json-1.0\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                    let _ = sock.write_all(resp).await;
                });
            }
        });
        (format!("http://{addr}"), recorded)
    }

    #[tokio::test]
    #[ignore = "uses DATABASE_URL and local loopback DynamoDB double"]
    async fn global_lookups_enqueue_and_dynamodb_sync() {
        let (endpoint, calls) = spawn_dynamodb_double().await;
        let root = std::env::temp_dir().join(format!("w28_gl_{}", std::process::id()));
        let cfg_dir = root.join("config");
        std::fs::create_dir_all(&cfg_dir).unwrap();
        std::fs::write(
            cfg_dir.join("dynamic_settings.yml"),
            format!(
                "test:\n  private:\n    canvas:\n      global_lookups.yml: |\n        ddb_table_name: canvas_global_lookups_test\n        ddb_region: us-east-1\n        ddb_endpoint: {endpoint}\n"
            ),
        )
        .unwrap();
        std::fs::write(
            cfg_dir.join("credentials.test.yml"),
            "global_lookups_creds:\n  aws_access_key_id: test-access\n  aws_secret_access_key: test-secret\n",
        )
        .unwrap();
        // SAFETY: dedicated ignored test process.
        unsafe {
            std::env::set_var("CANVAS_ROOT", &root);
            std::env::set_var("RAILS_ENV", "test");
        }
        let (pool, app) = super::super::super::tests::test_app(true).await;
        let now: chrono::NaiveDateTime = "2026-12-01T00:00:00".parse().unwrap();
        let env = Env {
            pool: &pool,
            flags: &app.flags,
            local: false,
            now: &|| "2026-12-01T00:00:00".parse().unwrap(),
        };
        let acct: i64 = sqlx::query_scalar(
            "INSERT INTO accounts(name,root_account_id,workflow_state,created_at,updated_at) VALUES('GL Test',0,'active',$1,$1) RETURNING id",
        )
        .bind(now)
        .fetch_one(&pool)
        .await
        .unwrap();
        let user: i64 = sqlx::query_scalar(
            "INSERT INTO users(name,workflow_state,created_at,updated_at) VALUES('GL User','registered',$1,$1) RETURNING id",
        )
        .bind(now)
        .fetch_one(&pool)
        .await
        .unwrap();
        let pseudo: i64 = sqlx::query_scalar(
            "INSERT INTO pseudonyms(user_id,account_id,unique_id,unique_id_normalized,sis_user_id,integration_id,
              crypted_password,password_salt,persistence_token,single_access_token,perishable_token,workflow_state,created_at,updated_at)
             VALUES($1,$2,'gl@example.com','gl@example.com','GL_SIS','GL_INT','x','y','p','s','r','active',$3,$3) RETURNING id",
        )
        .bind(user)
        .bind(acct)
        .bind(now)
        .fetch_one(&pool)
        .await
        .unwrap();

        sqlx::query("DELETE FROM delayed_jobs WHERE tag='Pseudonym#ensure_global_lookup_record'")
            .execute(&pool)
            .await
            .unwrap();
        sync_or_enqueue(&env, None, pseudo, true).await.unwrap();
        let row: canvas_jobs::queue::JobRow = sqlx::query_as(
            "SELECT * FROM delayed_jobs WHERE tag='Pseudonym#ensure_global_lookup_record' ORDER BY id DESC LIMIT 1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(row.priority, 10);
        assert_eq!(row.max_attempts, Some(1));
        let handler = row.handler.as_deref().unwrap();
        assert!(handler.contains(&format!("!ruby/ActiveRecord:Pseudonym {pseudo}")));
        assert!(handler.contains("method: :ensure_global_lookup_record"));
        assert!(handler.contains(":force: true"));
        assert_eq!(
            canvas_jobs::worker::perform(&env, row).await.unwrap(),
            canvas_jobs::worker::Outcome::Completed
        );
        {
            let got = calls.lock().unwrap();
            assert_eq!(got.len(), 3, "expected unique_id, sis_user_id, integration_id PutItem calls");
            assert!(got.iter().all(|(t, b)| t == "DynamoDB_20120810.PutItem" && b["TableName"] == "canvas_global_lookups_test"));
            let pks: Vec<&str> = got.iter().map(|(_, b)| b["Item"]["pk"]["S"].as_str().unwrap()).collect();
            assert!(pks.iter().any(|k| k.ends_with("#gl@example.com")));
            assert!(pks.iter().any(|k| k.ends_with("#GL_SIS")));
            assert!(pks.iter().any(|k| k.ends_with("#GL_INT")));
        }
        calls.lock().unwrap().clear();
        sqlx::query("UPDATE pseudonyms SET workflow_state='deleted' WHERE id=$1")
            .bind(pseudo)
            .execute(&pool)
            .await
            .unwrap();
        sync_pseudonym(&env, None, pseudo, true).await.unwrap();
        {
            let got = calls.lock().unwrap();
            assert_eq!(got.len(), 3);
            assert!(got.iter().all(|(t, _)| t == "DynamoDB_20120810.DeleteItem"));
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
