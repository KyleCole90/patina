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
  plugin get|enable|disable NAME | plugin set NAME JSON_OBJECT
  cache clear settings|rails|multi|local|redis|all
  password reset PSEUDONYM_ID (-c only, pipe one line on stdin)
  unlock PSEUDONYM_ID | grant site-admin USER_ID
  flag get Account|Course|User ID FEATURE
  flag set Account|Course|User ID FEATURE STATE
  key create ACCOUNT_ID NAME
  keys ACCOUNT_ID | tokens USER_ID | enrollments USER_ID
  token create KEY_ID|default USER_ID [JSON_SCOPES]
  token masquerade KEY_ID|default USER_ID ACTOR_ID [JSON_SCOPES]
  enrollment COURSE_ID ENROLLMENT_ID deactivate|reactivate|conclude|unconclude
  reports ACCOUNT_ID TYPE | report run|enqueue ACCOUNT_ID USER_ID TYPE [JSON_PARAMS]
  shards | on SHARD_ID COMMAND
  jobs list [QUEUE|all] | jobs failed [QUEUE|all] | jobs hold|unhold|requeue ID
  jobs run [QUEUE|all]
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

fn tail(mut line: &str, count: usize) -> Result<&str> {
    for _ in 0..count {
        line = line
            .trim_start()
            .split_once(char::is_whitespace)
            .ok_or("missing argument")?
            .1;
    }
    Ok(line.trim_start())
}

async fn command(default: &PgPool, line: &str, one: bool) -> Result<String> {
    // Web job handlers retain the first AppState for the life of a process.
    // Give each run its own registration even when the REPL switches shards.
    let mut parts = line.split_whitespace().peekable();
    if parts.peek() == Some(&"on") {
        parts.next();
        parts.next();
    }
    if !one && parts.next() == Some("jobs") && parts.next() == Some("run") {
        let output = std::process::Command::new(std::env::current_exe()?)
            .args(["-c", line])
            .output()?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned().into());
        }
        return Ok(serde_json::from_slice::<Value>(&output.stdout)?.to_string());
    }
    let (selected, line) = ops::select_shard(default, line).await?;
    let pool = &selected;

    let words: Vec<_> = line.split_whitespace().collect();
    let now = || Utc::now().naive_utc();
    let output = match words.as_slice() {
        ["token", action @ ("create" | "masquerade"), key, user, args @ ..] => {
            let actor = if *action == "masquerade" {
                Some(args.first().ok_or("missing actor")?.parse()?)
            } else {
                None
            };
            let count = 4 + usize::from(actor.is_some());
            let scopes = if words.len() > count {
                serde_json::from_str(tail(line, count)?)?
            } else {
                vec![]
            };
            let key = if *key == "default" { None } else { Some(key.parse()?) };
            json!(ops::issue_token(pool, key, user.parse()?, actor, scopes, registry()?).await?)
        }
        ["plugin", "set", name, _, ..] => {
            ops::plugins::set(pool, name, serde_json::from_str(tail(line, 3)?)?, registry()?).await?;
            Value::Null
        }
        [
            "cache",
            "clear",
            store @ ("rails" | "multi" | "local" | "redis" | "all"),
        ] => {
            ops::cache::clear(pool, store).await?;
            Value::Null
        }
        ["enrollment", course, id, action] => json!(ops::transition(pool, course.parse()?, id.parse()?, action).await?),
        ["grant", "site-admin", id] => json!(ops::grant_site_admin(pool, id.parse()?).await?),
        ["password", "reset", id] if one => {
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
            Value::Null
        }
        ["unlock", id] => json!(ops::unlock(pool, id.parse()?).await?),
        ["cache", "clear", "settings"] => json!(ops::clear_settings_cache()?),
        ["setting", "set", name, _, ..] => {
            let value: Option<String> = serde_json::from_str(tail(line, 3)?)?;
            ops::set_setting(pool, name, value.as_deref()).await?;
            Value::Null
        }
        [kind @ ("user" | "course" | "account"), args @ ..] => lookup(pool, kind, args).await?,
        ["login", id] => json!(
            sqlx::query_as::<_, (i64, String, Option<i64>)>(
                "SELECT account_id,unique_id,authentication_provider_id FROM pseudonyms WHERE id=$1"
            )
            .bind(id.parse::<i64>()?)
            .fetch_optional(pool)
            .await?
        ),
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
                use canvas_core::yaml::{self, Value as Yaml};
                let settings = raw.as_deref().map(yaml::decode).transpose()
                    .map_err(|e| format!("plugin settings: {e:?}"))?;
                let result = Yaml::Array(vec![
                    settings.unwrap_or(Yaml::Nil),
                    disabled.map_or(Yaml::Nil, Yaml::Bool),
                ]);
                return Ok(result.encode_json()?);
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
            sqlx::query_as::<_, (i64, Option<String>, String)>(
                "SELECT id,name,workflow_state FROM developer_keys
                 WHERE account_id=$1 AND workflow_state<>'deleted' ORDER BY id DESC"
            )
            .bind(account.parse::<i64>()?)
            .fetch_all(pool)
            .await?
        ),
        ["report", action @ ("run" | "enqueue"), account, user, kind, rest @ ..] => {
            let params = if !rest.is_empty() {
                let parsed: Value = serde_json::from_str(tail(line, 5)?)?;
                if !parsed.is_object() {
                    return Err("report parameters must be a JSON object".into());
                }
                Some(parsed)
            } else {
                None
            };
            if *action == "run" {
                json!(
                    ops::reports::run_with_params(pool, account.parse()?, user.parse()?, kind, params, &registry()?)
                        .await
                        .map_err(|e| e.to_string())?
                )
            } else {
                json!(ops::run_report_with_params(pool, account.parse()?, user.parse()?, kind, params).await?)
            }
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
        ["jobs", "list", ..] if words.len() <= 3 => {
            let queue = words.get(2).copied().filter(|q| *q != "all");
            json!(
                sqlx::query_as::<_, (i64, Option<String>, i32, Option<String>)>(
                    "SELECT id,tag,attempts,locked_by FROM delayed_jobs
                 WHERE run_at<=$1 AND ($2::text IS NULL OR queue=$2) ORDER BY id DESC LIMIT 100"
                )
                .bind(now())
                .bind(queue)
                .fetch_all(pool)
                .await?
            )
        }
        ["jobs", "failed", ..] if words.len() <= 3 => {
            let queue = words.get(2).copied().filter(|q| *q != "all");
            json!(sqlx::query_as::<_,(i64,Option<String>,Option<i32>)>(
                "SELECT id,tag,attempts FROM failed_jobs WHERE $1::text IS NULL OR queue=$1 ORDER BY id DESC LIMIT 100"
            ).bind(queue).fetch_all(pool).await?)
        }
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
        ["jobs", "run", ..] if words.len() <= 3 => {
            let flags = registry()?;
            let env = worker::Env {
                pool,
                flags: &flags,
                local: matches!(std::env::var("RAILS_ENV").as_deref(), Ok("test" | "development")),
                now: &now,
            };
            let queue = words.get(2).copied().unwrap_or("all");
            json!(ops::run_jobs(&env, queue).await?)
        }
        _ => return Err("invalid command, see --help".into()),
    };
    Ok(output.to_string())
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
        println!("{}", command(pool, line, true).await?);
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
            cmd => match command(pool, cmd, false).await {
                Ok(value) => println!("{value}"),
                Err(e) if interactive => eprintln!("{e}"),
                Err(e) => return Err(e),
            },
        }
    }
    Ok(())
}
