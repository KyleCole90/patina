//! Operations shared by the console and command-line maintenance tasks.
use canvas_web_core::{api, routes, ruby_uri};
pub mod cache;
pub mod plugins;
pub use canvas_web::job_handlers::reports;
mod shard;
use canvas_db::{self as db, auditors, feature_flag_writes as writes, feature_flags::ContextRef};
use canvas_flags::{Env, Target};
use canvas_jobs::chrono::{Timelike, Utc};
use canvas_web_core::{page::services_jwt::random_uuid_v4, routes::auth::redis_client::RedisClient};
pub use shard::select_shard;
use sqlx::PgPool;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn redis() -> Result<RedisClient> {
    Ok(RedisClient::connect(
        std::env::var("RAILS_ENV").as_deref() == Ok("test"),
    )?)
}

pub fn clear_settings_cache() -> Result<i64> {
    Ok(redis()?
        .del("all_settings")
        .map_err(|e| format!("cache invalidation: {e:?}"))?)
}

/// Setting.set preserves the secret bit and skips timestamp changes on a no-op.
pub async fn set_setting(pool: &PgPool, name: &str, value: Option<&str>) -> Result<()> {
    let mut cache = redis()?;
    let mut tx = db::shards::begin_write(pool).await?;
    let old: Option<Option<String>> = sqlx::query_scalar("SELECT value FROM settings WHERE name=$1 FOR UPDATE")
        .bind(name)
        .fetch_optional(&mut *tx)
        .await?;
    match old {
        None => {
            sqlx::query("INSERT INTO settings(name,value,created_at,updated_at) VALUES ($1,$2,$3,$3)")
                .bind(name)
                .bind(value)
                .bind(Utc::now().naive_utc())
                .execute(&mut *tx)
                .await?;
        }
        Some(previous) if previous.as_deref() != value => {
            sqlx::query("UPDATE settings SET value=$2,updated_at=$3 WHERE name=$1")
                .bind(name)
                .bind(value)
                .bind(Utc::now().naive_utc())
                .execute(&mut *tx)
                .await?;
        }
        _ => {}
    }
    tx.commit().await?;
    cache
        .del("all_settings")
        .map_err(|e| format!("setting saved, cache invalidation failed: {e:?}"))?;
    eprintln!("Send SIGHUP to running Canvas processes to refresh settings.");
    Ok(())
}

async fn inferred_user(pool: &PgPool, site: Option<i64>) -> Result<Option<i64>> {
    Ok(
        if let (Some(site), Ok(login)) = (site, std::env::var("SUDO_USER").or_else(|_| std::env::var("USER"))) {
            sqlx::query_scalar::<_,i64>("SELECT user_id FROM pseudonyms WHERE account_id=$1 AND workflow_state='active' AND lower(unique_id)=lower($2) ORDER BY id LIMIT 1")
            .bind(site).bind(login).fetch_optional(pool).await?
        } else {
            None
        },
    )
}

/// Undo LoginRegistry throttling and Pseudonym#suspend_with_notification!.
pub async fn unlock(pool: &PgPool, id: i64) -> Result<i64> {
    let mut tx = pool.begin().await?;
    let (account, login, state): (i64, String, String) =
        sqlx::query_as("SELECT account_id, unique_id, workflow_state FROM pseudonyms WHERE id=$1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or("login not found")?;
    if !matches!(state.as_str(), "active" | "suspended") {
        return Err("login is not active or suspended".into());
    }
    let gid = global_id(pool, id).await?;
    let key = format!("login_attempts:{gid}");
    let mut cache = redis()?;
    if cache.hget(&key, "unique_id")?.is_some_and(|v| v != login) {
        return Err("login ID differs from cached login".into());
    }
    if state == "suspended" {
        let now = Utc::now().naive_utc();
        if db::settings::get(pool, "pseudonym_auditor_killswitch")
            .await?
            .as_deref()
            != Some("true")
        {
            let site = db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
            let actor = inferred_user(pool, site).await?.unwrap_or(0);
            db::auth_rows::insert_pseudonym_audit_on(
                &mut tx,
                id,
                account,
                actor,
                "unsuspended",
                &std::env::var("HOSTNAME").unwrap_or_else(|_| "rust".into()),
                &std::process::id().to_string(),
                &random_uuid_v4(),
                Some("MISSING"),
                now.with_nanosecond(0).unwrap(),
            )
            .await?;
        }
        sqlx::query("UPDATE pseudonyms SET workflow_state='active',updated_at=$2,perishable_token=$3 WHERE id=$1")
            .bind(id)
            .bind(now)
            .bind(canvas_web_core::routes::auth::crypto::friendly_token(20))
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    cache
        .checked(&["DEL", &key, &format!("successful_logins:{gid}")])
        .map_err(|e| format!("login saved, throttle reset failed: {e:?}"))?
        .into_i64()
        .ok_or_else(|| "invalid Redis response".into())
}

async fn active_shard(pool: &PgPool) -> Result<i64> {
    let selected: Option<String> = sqlx::query_scalar("SELECT current_setting('canvas.console_shard',true)")
        .fetch_one(pool)
        .await?;
    Ok(match selected {
        Some(id) => id.parse()?,
        None => db::default_shard_id(pool).await?,
    })
}

async fn global_id(pool: &PgPool, id: i64) -> Result<i64> {
    use canvas_core::id::{GlobalId, IDS_PER_SHARD};
    if id >= IDS_PER_SHARD {
        return Ok(id);
    }
    let shard = active_shard(pool).await?;
    Ok(GlobalId::parse(&format!("{shard}~{id}")).ok_or("invalid global ID")?.0)
}

/// The console uses FeatureFlags#set_feature_flag!, without controller hooks.
pub async fn set_flag(env: &Env<'_>, target: &Target, name: &str, state: &str) -> Result<()> {
    let context = target.context;
    let def = env.registry.get(name).ok_or("unknown feature")?;
    if !target.applies(def.applies_to) {
        return Err("feature does not apply to context".into());
    }
    if !(matches!(state, "on" | "off")
        || matches!(context, ContextRef::Account(_)) && matches!(state, "allowed" | "allowed_on"))
    {
        return Err("invalid state for context".into());
    }
    let pool = env.pool;
    let roots = match context {
        ContextRef::User(id) => writes::user_root_account_ids(pool, id).await?,
        _ => vec![target.root_account.as_ref().ok_or("missing root account")?.id],
    };
    let actor = inferred_user(pool, env.site_admin_id).await?;
    let now = Utc::now().naive_utc();
    let mut tx = pool.begin().await?;
    let mut cache = redis()?;
    let old: Option<(i64, String)> = sqlx::query_as(
        "SELECT id,state FROM feature_flags WHERE context_type=$1 AND context_id=$2 AND feature=$3 FOR UPDATE",
    )
    .bind(context.type_name())
    .bind(context.id())
    .bind(name)
    .fetch_optional(&mut *tx)
    .await?;
    let changed = old.as_ref().is_none_or(|(_, previous)| previous != state);
    let (id, before) = match old {
        Some((id, previous)) => {
            if changed {
                writes::update_state(&mut tx, id, state, now).await?;
            }
            (id, previous)
        }
        None => (
            writes::insert(&mut tx, context, name, state, &roots, now).await?.id,
            def.state.as_str().to_owned(),
        ),
    };
    if !matches!(context, ContextRef::User(_)) {
        let at = now.with_nanosecond(0).unwrap();
        auditors::ensure_flag_audit_partition(&mut tx, at).await?;
        auditors::insert_feature_flag(
            &mut tx,
            &auditors::FeatureFlagRecord {
                uuid: &random_uuid_v4(),
                feature_flag_id: id,
                root_account_id: roots[0],
                context_type: context.type_name(),
                context_id: context.id(),
                feature_name: name,
                state_before: &before,
                state_after: state,
                request_id: "MISSING",
                user_id: actor,
                created_at: at,
            },
        )
        .await?;
    }
    if changed && (def.touch_context || target.is_root_account()) {
        writes::touch(&mut tx, context, now).await?;
    }
    tx.commit().await?;
    if changed {
        let global_id = global_id(pool, context.id()).await?;
        cache
            .del(&format!("feature_flag3/{}/{global_id}/{name}", context.type_name()))
            .map_err(|e| format!("flag saved, cache invalidation failed: {e:?}"))?;
    }
    Ok(())
}

/// Grant the built-in AccountAdmin role directly, as in an operator console.
pub async fn grant_site_admin(pool: &PgPool, user_id: i64) -> Result<i64> {
    use db::accounts_roles_rows as roles;
    let site = db::accounts::special(pool, "site_admin")
        .await?
        .ok_or("site admin not provisioned")?;
    let user = db::users::find(pool, user_id)
        .await?
        .filter(|u| !u.unavailable())
        .ok_or("user not found")?;
    let role = roles::built_in_roles(pool, site.id)
        .await?
        .into_iter()
        .find(|r| r.name == "AccountAdmin")
        .ok_or("AccountAdmin role not provisioned")?;
    let now = Utc::now().naive_utc();
    let (id, changed) = roles::create_or_reactivate_account_user(
        pool,
        site.id,
        user.id,
        role.id,
        site.id,
        &[site.id],
        &user.workflow_state,
        now,
    )
    .await?;
    canvas_web_core::routes::users::sync_new_roots_at(pool, now, user.id, usize::from(changed))
        .await
        .map_err(|e| format!("grant saved, root account refresh failed: {e:?}"))?;
    Ok(id)
}

pub async fn transition(pool: &PgPool, course: i64, enrollment: i64, action: &str) -> Result<&'static str> {
    use canvas_web_core::routes::{
        calendar::tz::CalTz,
        enrollments::callbacks::{self, Event},
    };
    use db::enrollments_store as store;
    let event = match action {
        "deactivate" => Event::Deactivate,
        "reactivate" => Event::Reactivate,
        "conclude" => Event::Conclude,
        "unconclude" => Event::Unconclude,
        _ => return Err("invalid enrollment action".into()),
    };
    let course = store::course_by_id(pool, course).await?.ok_or("course not found")?;
    let row = store::enrollment_in_course(pool, course.id, enrollment)
        .await?
        .ok_or("enrollment not found")?;
    callbacks::transition(pool, &course, &row, event, &CalTz::utc(), Utc::now().naive_utc())
        .await
        .map_err(|e| format!("enrollment transition failed: {e:?}"))?;
    Ok(event.to_state())
}

/// Preserve plugin-owned settings, including encrypted fields.
pub async fn set_plugin_disabled(pool: &PgPool, name: &str, disabled: bool) -> Result<()> {
    use db::public_feeds_rows as plugins;
    let mut cache = redis()?;
    let row = plugins::plugin_setting_full(pool, name).await?;
    if row.as_ref().and_then(|p| p.disabled) != Some(disabled) {
        plugins::upsert_plugin_setting(
            pool,
            row.as_ref().map(|p| p.id),
            name,
            row.as_ref().and_then(|p| p.settings.as_deref()),
            disabled,
            Utc::now().naive_utc(),
        )
        .await?;
    }
    cache
        .del(&format!("settings_for_plugin4/{name}"))
        .map_err(|e| format!("plugin saved, cache invalidation failed: {e:?}"))?;
    Ok(())
}

pub async fn create_key(pool: &PgPool, account: i64, name: &str) -> Result<i64> {
    use db::dev_keys_store as keys;
    let owner = db::accounts_rows::find_account(pool, account)
        .await?
        .ok_or("unknown account")?;
    let root = owner.resolved_root_account_id();
    let fields = keys::Fields {
        name: Some(name.to_owned()),
        email: None,
        icon_url: None,
        notes: None,
        redirect_uri: None,
        redirect_uris: vec![],
        unified_tool_id: None,
        vendor_code: None,
        client_credentials_audience: None,
        scopes: None,
        auto_expire_tokens: Some(true),
        visible: Some(true),
        test_cluster_only: Some(false),
        require_scopes: Some(false),
        allow_includes: Some(false),
        workflow_state: "active".into(),
    };
    let secret = canvas_web_core::routes::auth::crypto::canvas_slug(None, 64);
    let now = Utc::now().naive_utc();
    let mut tx = pool.begin().await?;
    let id = keys::insert(&mut *tx, &fields, Some(account), root, &secret, now).await?;
    keys::insert_binding(&mut *tx, account, id, "off", root, now).await?;
    tx.commit().await?;
    Ok(id)
}

pub async fn requeue(pool: &PgPool, id: i64) -> Result<i64> {
    use db::sis_jobs_rows as jobs;
    let failed = jobs::find_failed_job(pool, id).await?.ok_or("failed job not found")?;
    let handler = failed.handler.as_deref().ok_or("missing handler")?;
    // inst-jobs deserializes the payload before creating a replacement.
    if canvas_jobs::Job::parse(handler).is_none() {
        canvas_jobs::registry::Call::parse(id, failed.shard_id, failed.tag.as_deref().unwrap_or_default(), handler)
            .map_err(|e| format!("invalid failed job: {e:?}"))?;
    }
    Ok(jobs::requeue_failed_job(pool, id, Utc::now().naive_utc())
        .await?
        .ok_or("failed job disappeared")?
        .id)
}

/// AccountReport#run_report schedules the work on the root account strand.
pub async fn run_report(pool: &PgPool, account: i64, user: i64, kind: &str) -> Result<i64> {
    run_report_with_params(pool, account, user, kind, None).await
}

fn json_to_ruby(v: serde_json::Value) -> canvas_core::yaml::RubyValue {
    use canvas_core::yaml::RubyValue as R;
    match v {
        serde_json::Value::Null => R::Nil,
        serde_json::Value::Bool(b) => R::Bool(b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                R::Int(i)
            } else {
                R::Float(n.as_f64().unwrap_or_default())
            }
        }
        serde_json::Value::String(s) => R::Str(s),
        serde_json::Value::Array(items) => R::Array(items.into_iter().map(json_to_ruby).collect()),
        serde_json::Value::Object(map) => R::Hash(
            map.into_iter()
                .map(|(k, v)| (R::Str(k), json_to_ruby(v)))
                .collect(),
        ),
    }
}

pub async fn run_report_with_params(
    pool: &PgPool,
    account: i64,
    user: i64,
    kind: &str,
    params: Option<serde_json::Value>,
) -> Result<i64> {
    use canvas_jobs::{
        queue::{Strand, priority},
        ruby::{self, PerformableMethod, RubyJob, RubyOptions},
    };
    let owner = db::accounts_rows::find_account(pool, account)
        .await?
        .ok_or("account not found")?;
    db::users::find(pool, user).await?.ok_or("user not found")?;
    let shard = active_shard(pool).await?;
    let root_gid = global_id(pool, owner.resolved_root_account_id()).await?;
    let now = Utc::now().naive_utc();
    let encoded_params = params.map(|v| canvas_core::yaml::encode_ruby(&json_to_ruby(v)));
    let row = db::accounts_ext_rows::insert_account_report(
        pool,
        account,
        user,
        kind,
        encoded_params.as_deref(),
        now,
    )
    .await?;
    let mut method = PerformableMethod::on_record("AccountReport", row.id, "run_report")
        .kwarg("synchronous", canvas_core::yaml::RubyValue::Bool(true))
        .sender(ruby::Sender::Other);
    method.permanent_fail_cb = Some("mark_as_errored".into());
    let opts = RubyOptions {
        priority: priority::LOW,
        strand: Strand::N("account_reports".into(), Some(root_gid.to_string())),
        shard_id: ruby::shard_id_from_default(shard),
        ..Default::default()
    };
    // The controller initializes progress to zero. AccountReport.create!
    // leaves it unset until the worker publishes its first update.
    let mut conn = pool.begin().await?;
    sqlx::query("UPDATE account_reports SET progress=NULL WHERE id=$1 AND workflow_state='created'")
        .bind(row.id)
        .execute(&mut *conn)
        .await?;
    ruby::enqueue(&mut conn, &RubyJob::PerformableMethod(method), &opts, now)
        .await
        .map_err(|e| format!("report {} saved, enqueue failed: {e:?}", row.id))?;
    conn.commit().await?;
    Ok(row.id)
}

pub async fn reset_password(pool: &PgPool, id: i64, password: &str, flags: canvas_flags::Registry) -> Result<()> {
    use canvas_web_core::routes::auth::{crypto, pseudonyms};
    let (account_id, updated_at): (i64, canvas_jobs::chrono::NaiveDateTime) = sqlx::query_as(
        "SELECT p.account_id, p.updated_at FROM pseudonyms p
         LEFT JOIN authentication_providers ap ON ap.id=p.authentication_provider_id
         WHERE p.id=$1 AND p.workflow_state='active' AND (ap.auth_type IS NULL OR ap.auth_type='canvas')",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or("expected an active Canvas login")?;
    let account = sqlx::query_as::<_, db::auth_rows::AuthAccountRow>("SELECT * FROM accounts WHERE id=$1")
        .bind(account_id)
        .fetch_one(pool)
        .await?;
    let root = db::accounts::find(pool, account_id).await?.ok_or("missing account")?;
    let ctx = service_context(pool, root, flags)?;
    if let Some(errors) = pseudonyms::validate_password_policy(&ctx, &account, password)
        .await
        .map_err(|e| format!("password policy failed: {e:?}"))?
    {
        return Err(format!("invalid password: {errors:?}").into());
    }
    let salt = crypto::friendly_token(20);
    // A console reset rotates the perishable token in the same save as
    // the password. Refuse a concurrent provider or credential change.
    let changed = sqlx::query(
        "UPDATE pseudonyms SET crypted_password=$2,password_salt=$3,persistence_token=$4,
         perishable_token=$5,password_auto_generated=false,updated_at=$6
         WHERE id=$1 AND workflow_state='active' AND updated_at=$7",
    )
    .bind(id)
    .bind(crypto::scrypt_encrypt(password, &salt))
    .bind(salt)
    .bind(crypto::authlogic_hex_token())
    .bind(crypto::friendly_token(20))
    .bind(Utc::now().naive_utc())
    .bind(updated_at)
    .execute(pool)
    .await?;
    if changed.rows_affected() != 1 {
        return Err("login changed during reset".into());
    }
    Ok(())
}

fn service_context(
    pool: &PgPool,
    root: db::accounts::Account,
    flags: canvas_flags::Registry,
) -> Result<canvas_web_core::Ctx> {
    use canvas_web_core::{App, Clock, Ctx, EncryptionKeys, routes::auth::crypto};
    // Policy checks need a service context for feature and dictionary lookups.
    // This never serves requests or consumes the ephemeral session keys.
    let app = std::sync::Arc::new(App {
        db: db::Shards::from_default_pool(pool.clone()),
        flags,
        test_mode: std::env::var("RAILS_ENV").as_deref() == Ok("test"),
        cookie_key: canvas_core::cookie::CookieKey::new(&crypto::random_hex(32)).map_err(|_| "invalid session key")?,
        encryption_keys: EncryptionKeys::new(crypto::random_hex(32), vec![]),
    });
    Ok(Ctx::for_service(&app, Clock::Real, root))
}

/// AccessToken.create! with the selected developer key and user.
pub async fn issue_token(
    pool: &PgPool,
    key_id: Option<i64>,
    user: i64,
    actor: Option<i64>,
    scopes: Vec<String>,
    flags: canvas_flags::Registry,
) -> Result<String> {
    use canvas_core::{
        token::hashed,
        yaml::{self, Value as Yaml},
    };
    use canvas_jobs::chrono::Duration;
    use canvas_policy::ids::{AccountId, UserId};
    use canvas_web_core::routes::auth::{crypto::canvas_slug, eval_policy};
    use db::{auth_rows as auth, dev_keys_store as keys, developer_keys};
    let secret = std::env::var("ENCRYPTION_KEY")
        .ok()
        .filter(|s| s.len() >= 20)
        .ok_or("ENCRYPTION_KEY required")?;
    auth::find_active_user(pool, user).await?.ok_or("unknown user")?;
    let site = db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let owner = match key_id {
        Some(id) => developer_keys::find(pool, id).await?.ok_or("unknown key")?.account_id,
        None => None,
    };
    let root = match owner {
        Some(id) => {
            let account = db::accounts_rows::find_account(pool, id)
                .await?
                .ok_or("missing account")?;
            db::accounts::find(pool, account.resolved_root_account_id()).await?
        }
        None => {
            let account: Option<i64> = sqlx::query_scalar(
                "SELECT account_id FROM pseudonyms WHERE user_id=$1 AND workflow_state='active' ORDER BY id LIMIT 1",
            )
            .bind(user)
            .fetch_optional(pool)
            .await?;
            db::accounts::find(pool, account.ok_or("no active login")?).await?
        }
    }
    .ok_or("missing root")?;
    if db::pseudonyms::sis_for(pool, user, root.id)
        .await?
        .is_none_or(|p| p.account_id != root.id || p.workflow_state != "active")
    {
        return Err("no login in this root account".into());
    }
    let mut chain = keys::account_chain(pool, owner.unwrap_or(root.id)).await?;
    chain.reverse();
    let root_id = root.id;
    let ctx = service_context(pool, root, flags)?;
    if let Some(real) = actor {
        auth::find_active_user(pool, real).await?.ok_or("unknown actor")?;
        if !canvas_web_core::auth::can_masquerade(&ctx, user, real)
            .await
            .map_err(|e| format!("policy failed: {e:?}"))?
        {
            return Err("masquerade denied".into());
        }
    }
    let now = Utc::now().naive_utc();
    let ensure_default = || async {
        developer_keys::ensure_default(
            pool,
            &canvas_slug(None, 64),
            &canvas_slug(None, 40),
            &canvas_slug(None, 40),
            now,
        )
        .await
    };
    let key_id = match key_id {
        Some(id) => id,
        None => ensure_default().await?,
    };
    let key = keys::find(pool, key_id).await?.ok_or("unknown key")?;
    let enabled = if key.is_lti_key
        && eval_policy(&ctx, &[user], &[root_id], |p| {
            p.feature_enabled(AccountId(root_id), "lti_deactivate_registrations")
        })
        .await
        .map_err(|e| format!("LTI registration policy: {e:?}"))?
    {
        match key.lti_registration_id {
            Some(id) => db::lti13_launch::registration_state(pool, id).await?.as_deref() == Some("active"),
            None => false,
        }
    } else {
        developer_keys::binding_state(
            pool,
            &developer_keys::find(pool, key_id).await?.ok_or("unknown key")?,
            site,
            &chain,
        )
        .await?
        .as_deref()
            == Some("on")
    };
    if key.workflow_state != "active"
        || !enabled
        || (key.test_cluster_only
            && db::settings::get(pool, "dev_key_test_cluster_checks_enabled")
                .await?
                .is_some_and(|v| !v.trim().is_empty())
            && !ctx.app.test_mode)
    {
        return Err("developer key is not enabled for this account".into());
    }
    if key.require_scopes {
        let allowed = key
            .scopes
            .as_deref()
            .map(yaml::decode)
            .transpose()
            .map_err(|e| format!("key scopes: {e:?}"))?;
        if scopes
            .iter()
            .any(|s| !matches!(&allowed,Some(Yaml::Array(a)) if a.contains(&Yaml::Str(s.clone()))))
        {
            return Err("requested scopes must match scopes on developer key".into());
        }
    }
    let scopes = (!scopes.is_empty()).then(|| yaml::encode(&Yaml::Array(scopes.into_iter().map(Yaml::Str).collect())));
    let mut ttl = if key.client_type == "public" {
        let minutes = db::settings::get(pool, "public_client_token_ttl")
            .await?
            .unwrap_or_else(|| "120".into());
        Some((canvas_web_core::api::format::ruby_to_f(&minutes) * 60.) as i64)
    } else {
        None
    };
    if let Some(site) = site
        && eval_policy(&ctx, &[user], &[site], |p| {
            p.feature_enabled(AccountId(site), "site_admin_access_token_expiration")
                && p.grants(p.account(AccountId(site)), Some(UserId(user)), "read")
        })
        .await
        .map_err(|e| format!("site admin policy: {e:?}"))?
    {
        let limit = canvas_web_core::dynamic_settings::find(None)
            .tree("private")
            .get_failsafe(Some(pool), ctx.app.test_mode, "site_admin_access_token_expires_in")
            .await
            .and_then(|s| s.parse().ok())
            .unwrap_or(604800);
        ttl = Some(ttl.map_or(limit, |n| n.min(limit)));
    }
    let permanent_expires_at = ttl
        .map(|n| {
            Duration::try_seconds(n)
                .and_then(|d| now.checked_add_signed(d))
                .ok_or("invalid token lifetime")
        })
        .transpose()?;
    // Broadcast evaluation resolves DeveloperKey.default for application tokens too.
    ensure_default().await?;
    let token = canvas_slug(None, 64);
    auth::insert_access_token(
        pool,
        &auth::NewAccessToken {
            developer_key_id: key.id,
            user_id: user,
            real_user_id: actor,
            root_account_id: key.root_account_id,
            workflow_state: "active",
            purpose: Some("Console"),
            crypted_token: &hashed(&token, &secret),
            token_hint: &token[..5],
            crypted_refresh_token: &hashed(&canvas_slug(None, 64), &secret),
            scopes: scopes.as_deref(),
            remember_access: None,
            expires_at: key.auto_expire_tokens.then(|| now + Duration::hours(1)),
            permanent_expires_at,
            now,
        },
    )
    .await?;
    Ok(token)
}

pub async fn run_jobs(env: &canvas_jobs::worker::Env<'_>, queue: &str) -> Result<usize> {
    use canvas_web_core::{App, EncryptionKeys, routes::auth::crypto};
    let app = std::sync::Arc::new(App {
        db: db::Shards::from_default_pool(env.pool.clone()),
        flags: env.flags.clone(),
        test_mode: std::env::var("RAILS_ENV").as_deref() == Ok("test"),
        cookie_key: canvas_core::cookie::CookieKey::new(
            &std::env::var("CANVAS_SESSION_SECRET").unwrap_or_else(|_| crypto::random_hex(32)),
        )
        .map_err(|_| "invalid session key")?,
        encryption_keys: EncryptionKeys::new(
            std::env::var("ENCRYPTION_KEY")
                .ok()
                .filter(|s| s.len() >= 20)
                .ok_or("ENCRYPTION_KEY required for jobs")?,
            vec![],
        ),
    });
    canvas_web::job_handlers::register(app);
    canvas_web::job_handlers::init_statsd().await?;
    let name = format!("console:{}", std::process::id());
    if queue != "all" {
        return Ok(canvas_jobs::worker::drain_registered_queue(env, &name, queue).await?);
    }
    let mut ran = 0;
    loop {
        let queues: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT queue FROM delayed_jobs WHERE run_at <= $1 AND locked_at IS NULL
             AND next_in_strand AND queue IS NOT NULL ORDER BY queue",
        )
        .bind(env.now())
        .fetch_all(env.pool)
        .await?;
        let mut pass = 0;
        for queue in queues {
            pass += canvas_jobs::worker::drain_registered_queue(env, &name, &queue).await?;
        }
        if pass == 0 {
            return Ok(ran);
        }
        ran += pass;
    }
}
