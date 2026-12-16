use canvas_db::{self as db, api_find as find, feature_flags::ContextRef, sis_jobs_rows as jobs};
use canvas_jobs::{chrono::Utc, worker};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::PathBuf;

use canvas_console::{self as ops, Result};
const HELP: &str = "canvas-console [-c 'COMMAND']
  user|account|course ID
  user|account|course sis ROOT_ID VALUE
  user login ROOT_ID LOGIN
  login PSEUDONYM_ID
  setting get NAME | setting set NAME JSON_STRING_OR_NULL
  plugin get|enable|disable NAME | cache clear settings
  password reset PSEUDONYM_ID (-c only, pipe one line on stdin)
  unlock PSEUDONYM_ID | grant site-admin USER_ID
  flag get Account|Course|User ID FEATURE
  flag set Account|Course|User ID FEATURE STATE
  key create ACCOUNT_ID NAME
  keys ACCOUNT_ID | tokens USER_ID | enrollments USER_ID
  token create KEY_ID USER_ID | token masquerade KEY_ID USER_ID ACTOR_ID
  enrollment COURSE_ID ENROLLMENT_ID deactivate|reactivate|conclude|unconclude
  reports ACCOUNT_ID TYPE | report run ACCOUNT_ID USER_ID TYPE
  shards | on SHARD_ID user|course|account LOCAL_ID
  jobs list | jobs failed | jobs hold|unhold|requeue ID
  jobs run rust_queue
  help | exit";

fn registry() -> Result<canvas_flags::Registry> {
    let root = PathBuf::from(std::env::var_os("CANVAS_ROOT").unwrap_or_else(|| ".".into()));
    let mut dirs = vec![root.join("config/feature_flags")];
    for entry in std::fs::read_dir(root.join("gems/plugins"))? {
        let path = entry?.path().join("config/feature_flags");
        if path.is_dir() {
            dirs.push(path);
        }
    }
    let env = if std::env::var("RAILS_ENV").as_deref() == Ok("test") {
        canvas_flags::Environment::Ci
    } else {
        canvas_flags::Environment::Production
    };
    Ok(canvas_flags::Registry::load(
        &dirs.iter().map(|p| p.as_path()).collect::<Vec<_>>(),
        env,
    )?)
}

async fn lookup(pool: &PgPool, kind: &str, args: &[&str]) -> Result<Value> {
    let id = match args {
        [id] => id.parse()?,
        [mode, root, value] => {
            let root = root.parse()?;
            let ids = match (kind, *mode) {
                ("user", "login") => find::user_id_by(pool, find::UserColumn::SisLoginId, value, root).await?,
                ("user", "sis") => find::user_id_by(pool, find::UserColumn::SisUserId, value, root).await?,
                ("course", "sis") => find::course_id_by(pool, find::CourseColumn::SisSourceId, value, root).await?,
                ("account", "sis") => find::sis_id_by(pool, find::SisTable::Accounts, "sis_account_id", value, root)
                    .await?
                    .unwrap_or_default(),
                _ => return Err("invalid lookup".into()),
            };
            match ids.as_slice() {
                [] => return Ok(Value::Null),
                [id] => *id,
                _ => return Err("ambiguous identifier".into()),
            }
        }
        _ => return Err("expected ID, sis ROOT_ID VALUE or login ROOT_ID LOGIN".into()),
    };
    Ok(match kind {
        "user" => json!(
            db::users::find(pool, id)
                .await?
                .map(|u| (u.id, u.name, u.workflow_state))
        ),
        "account" => json!(
            db::accounts_rows::find_account(pool, id)
                .await?
                .map(|a| (a.id, a.name, a.workflow_state))
        ),
        "course" => json!(
            db::courses_rows::course_by_id(pool, id)
                .await?
                .map(|c| (c.id, c.name, c.workflow_state))
        ),
        _ => unreachable!(),
    })
}

async fn command(pool: &PgPool, line: &str) -> Result<Value> {
    let words: Vec<_> = line.split_whitespace().collect();
    let now = || Utc::now().naive_utc();
    let output = match words.as_slice() {
        ["token", "create", key, user] => {
            json!(ops::issue_token(pool, key.parse()?, user.parse()?, None, registry()?).await?)
        }
        ["token", "masquerade", key, user, actor] => {
            json!(ops::issue_token(pool, key.parse()?, user.parse()?, Some(actor.parse()?), registry()?).await?)
        }
        ["enrollment", course, id, action] => json!(ops::transition(pool, course.parse()?, id.parse()?, action).await?),
        ["grant", "site-admin", id] => json!(ops::grant_site_admin(pool, id.parse()?).await?),
        ["unlock", id] => json!(ops::unlock(pool, id.parse()?).await?),
        ["cache", "clear", "settings"] => json!(ops::clear_settings_cache()?),
        ["setting", "set", name, _, ..] => {
            let mut value = line.trim_start();
            for _ in 0..3 {
                value = value
                    .trim_start()
                    .split_once(char::is_whitespace)
                    .ok_or("missing setting value")?
                    .1;
            }
            let value: Option<String> = serde_json::from_str(value)?;
            ops::set_setting(pool, name, value.as_deref()).await?;
            Value::Null
        }
        [kind @ ("user" | "course" | "account"), args @ ..] => return lookup(pool, kind, args).await,
        ["login", id] => json!(db::auth_login_rows::pseudonym_hint(pool, id.parse()?).await?.map(|p| (
            p.account_id,
            p.unique_id,
            p.provider_id
        ))),
        ["setting", "get", key] => json!(db::settings::get(pool, key).await?),
        ["key", "create", account, name @ ..] if !name.is_empty() => {
            json!(ops::create_key(pool, account.parse()?, &name.join(" ")).await?)
        }
        ["plugin", op @ ("disable" | "enable"), key] => {
            let disabled = *op == "disable";
            ops::set_plugin_disabled(pool, key, disabled).await?;
            json!(disabled)
        }
        ["plugin", "get", key] => match db::settings::plugin_setting(pool, key).await? {
            None => Value::Null,
            Some((raw, disabled)) => {
                let settings = raw
                    .map(|s| canvas_core::yaml::decode(&s).and_then(|v| v.as_json()))
                    .transpose()
                    .map_err(|e| format!("plugin settings: {e:?}"))?;
                json!([settings, disabled])
            }
        },
        ["flag", "get", kind, id, name] | ["flag", "set", kind, id, name, _] => {
            let id = id.parse()?;
            let context = match *kind {
                "Account" => ContextRef::Account(id),
                "Course" => ContextRef::Course(id),
                "User" => ContextRef::User(id),
                _ => return Err("unknown flag context".into()),
            };
            let flags = registry()?;
            let env = canvas_flags::Env {
                pool,
                registry: &flags,
                site_admin_id: db::accounts::special(pool, "site_admin").await?.map(|a| a.id),
                domain_root_account_id: db::accounts::special(pool, "default").await?.map(|a| a.id),
                local: matches!(std::env::var("RAILS_ENV").as_deref(), Ok("test" | "development")),
            };
            let target = canvas_flags::Target::load(&env, context)
                .await
                .map_err(|canvas_flags::EvalError::Db(e)| e)?
                .ok_or("context not found")?;
            if let Some(state) = words.get(5) {
                ops::set_flag(&env, &target, name, state).await?;
                json!(state)
            } else {
                json!(
                    env.feature_enabled(&target, name)
                        .await
                        .map_err(|canvas_flags::EvalError::Db(e)| e)?
                )
            }
        }
        ["keys", account] => json!(
            db::dev_keys_store::list(pool, db::dev_keys_store::Owner::Account(account.parse()?), None)
                .await?
                .into_iter()
                .map(|k| (k.id, k.name, k.workflow_state))
                .collect::<Vec<_>>()
        ),
        ["report", "run", account, user, kind] => {
            json!(ops::run_report(pool, account.parse()?, user.parse()?, kind).await?)
        }
        ["on", shard, kind @ ("user" | "course" | "account"), local] => {
            let shard: i64 = shard.parse()?;
            let gid =
                canvas_core::id::GlobalId::parse(&format!("{shard}~{local}")).ok_or("invalid shard or local ID")?;
            if shard == db::default_shard_id(pool).await? {
                return lookup(pool, kind, &[local]).await;
            }
            let shards = db::Shards::from_default_pool(pool.clone())
                .including(&[shard])
                .await?
                .ok_or("unknown shard")?;
            return lookup(shards.default_pool(), kind, &[&gid.0.to_string()]).await;
        }
        ["reports", account, kind] => json!(
            db::accounts_ext_rows::list_account_reports(pool, account.parse()?, kind, 100, 0)
                .await?
                .0
                .into_iter()
                .map(|r| (r.id, r.workflow_state, r.progress))
                .collect::<Vec<_>>()
        ),
        ["tokens", user] => json!(
            sqlx::query_as::<_, (i64, Option<i64>, Option<String>, String)>(
                "SELECT id,developer_key_id,purpose,workflow_state FROM access_tokens WHERE user_id=$1 ORDER BY id"
            )
            .bind(user.parse::<i64>()?)
            .fetch_all(pool)
            .await?
        ),
        ["enrollments", user] => json!(
            sqlx::query_as::<_, (i64, i64, String, String)>(
                "SELECT id,course_id,type,workflow_state FROM enrollments WHERE user_id=$1 ORDER BY id"
            )
            .bind(user.parse::<i64>()?)
            .fetch_all(pool)
            .await?
        ),
        ["shards"] => json!(
            sqlx::query_as::<_, (i64, Option<String>, bool)>(
                r#"SELECT id,name,"default" FROM public.switchman_shards ORDER BY id"#
            )
            .fetch_all(pool)
            .await?
        ),
        ["jobs", "list"] => json!(
            jobs::v1_list_jobs(pool, jobs::V1Flavor::Current, None, now(), 100, 0)
                .await?
                .into_iter()
                .map(|j| (j.id, j.tag, j.attempts, j.locked_by))
                .collect::<Vec<_>>()
        ),
        ["jobs", "failed"] => json!(
            jobs::v1_list_failed_jobs(pool, 100, 0)
                .await?
                .into_iter()
                .map(|j| (j.id, j.tag, j.attempts))
                .collect::<Vec<_>>()
        ),
        ["jobs", op @ ("hold" | "unhold"), id] => {
            let action = if *op == "hold" {
                jobs::BulkAction::Hold
            } else {
                jobs::BulkAction::Unhold
            };
            json!(
                jobs::bulk_update(
                    pool,
                    action,
                    jobs::BulkTarget::Ids {
                        ids: &[id.parse()?],
                        failed: false
                    },
                    now()
                )
                .await?
            )
        }
        ["jobs", "requeue", id] => json!(ops::requeue(pool, id.parse()?).await?),
        ["jobs", "run", canvas_jobs::queue::RUST_QUEUE] => {
            let flags = registry()?;
            let env = worker::Env {
                pool,
                flags: &flags,
                local: matches!(std::env::var("RAILS_ENV").as_deref(), Ok("test" | "development")),
                now: &now,
            };
            json!(worker::drain(&env, &format!("console:{}", std::process::id())).await?)
        }
        _ => return Err("invalid command, see --help".into()),
    };
    Ok(output)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let one = match args.as_slice() {
        [] => None,
        [c] if c == "--help" || c == "-h" => {
            println!("{HELP}");
            return Ok(());
        }
        [c, line] if c == "-c" => Some(line),
        _ => return Err(HELP.into()),
    };
    let shards = db::Shards::connect(&db::DbConfig::from_env()?).await?;
    let pool = shards.default_pool();
    if let Some(line) = one {
        if let ["password", "reset", id] = line.split_whitespace().collect::<Vec<_>>().as_slice() {
            if io::stdin().is_terminal() {
                return Err("pipe the password on standard input".into());
            }
            let password = io::stdin()
                .lock()
                .lines()
                .next()
                .transpose()?
                .ok_or("missing password")?;
            ops::reset_password(pool, id.parse()?, &password, registry()?).await?;
            println!("null");
        } else {
            println!("{}", command(pool, line).await?);
        }
        return Ok(());
    }
    let interactive = io::stdin().is_terminal();
    let mut lines = io::stdin().lock().lines();
    loop {
        if interactive {
            print!("canvas> ");
            io::stdout().flush()?;
        }
        let Some(line) = lines.next().transpose()? else {
            break;
        };
        match line.trim() {
            "exit" | "quit" => break,
            "" => continue,
            "help" => println!("{HELP}"),
            cmd => match command(pool, cmd).await {
                Ok(value) => println!("{value}"),
                Err(e) if interactive => eprintln!("{e}"),
                Err(e) => return Err(e),
            },
        }
    }
    Ok(())
}
