//! Operations shared by the console and command-line maintenance tasks.
use canvas_db::{self as db, auditors, feature_flag_writes as writes, feature_flags::ContextRef};
use canvas_flags::{Env, Target};
use canvas_jobs::chrono::{Timelike, Utc};
use canvas_web_core::{page::services_jwt::random_uuid_v4, routes::auth::redis_client::RedisClient};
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
    let mut tx = pool.begin().await?;
    let old: Option<Option<String>> = sqlx::query_scalar("SELECT value FROM public.settings WHERE name=$1 FOR UPDATE")
        .bind(name)
        .fetch_optional(&mut *tx)
        .await?;
    match old {
        None => {
            sqlx::query("INSERT INTO public.settings(name,value,created_at,updated_at) VALUES ($1,$2,$3,$3)")
                .bind(name)
                .bind(value)
                .bind(Utc::now().naive_utc())
                .execute(&mut *tx)
                .await?;
        }
        Some(previous) if previous.as_deref() != value => {
            sqlx::query("UPDATE public.settings SET value=$2,updated_at=$3 WHERE name=$1")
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

/// Clear the failed-attempt throttle without reactivating a suspended login.
pub async fn unlock(pool: &PgPool, id: i64) -> Result<i64> {
    let login = db::auth_login_rows::pseudonym_hint(pool, id)
        .await?
        .ok_or("login not found")?;
    let shard = db::default_shard_id(pool).await?;
    let gid = shard
        .checked_mul(canvas_core::id::IDS_PER_SHARD)
        .and_then(|n| n.checked_add(id))
        .ok_or("invalid global ID")?;
    let key = format!("login_attempts:{gid}");
    let mut cache = redis()?;
    if cache.hget(&key, "unique_id")?.is_some_and(|v| v != login.unique_id) {
        return Err("login ID differs from cached login".into());
    }
    Ok(cache.del(&key).map_err(|e| format!("unlock failed: {e:?}"))?)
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
    let actor = if let (Some(site), Ok(login)) = (
        env.site_admin_id,
        std::env::var("SUDO_USER").or_else(|_| std::env::var("USER")),
    ) {
        sqlx::query_scalar::<_,i64>("SELECT user_id FROM public.pseudonyms WHERE account_id=$1 AND workflow_state='active' AND lower(unique_id)=lower($2) ORDER BY id LIMIT 1")
            .bind(site).bind(login).fetch_optional(pool).await?
    } else {
        None
    };
    let now = Utc::now().naive_utc();
    let mut tx = pool.begin().await?;
    let mut cache = redis()?;
    let old: Option<(i64, String)> = sqlx::query_as(
        "SELECT id,state FROM public.feature_flags WHERE context_type=$1 AND context_id=$2 AND feature=$3 FOR UPDATE",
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
        let global_id = db::default_shard_id(pool).await? * canvas_core::id::IDS_PER_SHARD + context.id();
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
    use canvas_jobs::{
        queue::{Strand, priority},
        ruby::{self, PerformableMethod, RubyJob, RubyOptions},
    };
    let owner = db::accounts_rows::find_account(pool, account)
        .await?
        .ok_or("account not found")?;
    db::users::find(pool, user).await?.ok_or("user not found")?;
    let shard = db::default_shard_id(pool).await?;
    let now = Utc::now().naive_utc();
    let row = db::accounts_ext_rows::insert_account_report(pool, account, user, kind, None, now).await?;
    let mut method = PerformableMethod::on_record("AccountReport", row.id, "run_report")
        .kwarg("synchronous", canvas_core::yaml::RubyValue::Bool(true))
        .sender(ruby::Sender::Other);
    method.permanent_fail_cb = Some("mark_as_errored".into());
    let opts = RubyOptions {
        priority: priority::LOW,
        strand: Strand::N(
            "account_reports".into(),
            Some(owner.resolved_root_account_id().to_string()),
        ),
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
    let login = db::auth_rows::find_pseudonym_by_id(pool, id)
        .await?
        .ok_or("login not found")?;
    if login.workflow_state != "active"
        || login
            .authentication_provider_type
            .as_deref()
            .is_some_and(|s| s != "canvas")
    {
        return Err("expected an active Canvas login".into());
    }
    let account = db::auth_rows::find_account(pool, login.account_id)
        .await?
        .ok_or("missing account")?;
    let root = db::accounts::find(pool, login.account_id)
        .await?
        .ok_or("missing account")?;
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
        "UPDATE public.pseudonyms SET crypted_password=$2,password_salt=$3,persistence_token=$4,
         perishable_token=$5,password_auto_generated=false,updated_at=$6
         WHERE id=$1 AND workflow_state='active' AND updated_at=$7",
    )
    .bind(id)
    .bind(crypto::scrypt_encrypt(password, &salt))
    .bind(salt)
    .bind(crypto::authlogic_hex_token())
    .bind(crypto::friendly_token(20))
    .bind(Utc::now().naive_utc())
    .bind(login.updated_at)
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
    use canvas_web_core::{App, Clock, Ctx, EncryptionKeys, proxy::Upstream, routes::auth::crypto};
    // Policy checks need a service context for feature and dictionary lookups.
    // This never serves requests or consumes the ephemeral session keys.
    let app = std::sync::Arc::new(App {
        db: db::Shards::from_default_pool(pool.clone()),
        flags,
        test_mode: std::env::var("RAILS_ENV").as_deref() == Ok("test"),
        upstream: Upstream::new("http://localhost")?,
        cookie_key: canvas_core::cookie::CookieKey::new(&crypto::random_hex(32)).map_err(|_| "invalid session key")?,
        encryption_keys: EncryptionKeys::new(crypto::random_hex(32), vec![]),
    });
    Ok(Ctx::for_service(&app, Clock::Real, root))
}

/// Create an application token for a provisioned key. Personal tokens
/// follow a separate notification and approval workflow.
pub async fn issue_token(
    pool: &PgPool,
    key_id: i64,
    user: i64,
    actor: Option<i64>,
    flags: canvas_flags::Registry,
) -> Result<String> {
    use canvas_core::token::hashed;
    use canvas_web_core::routes::auth::crypto::canvas_slug;
    use db::{auth_rows as auth, dev_keys_store as keys};
    let secret = std::env::var("ENCRYPTION_KEY")
        .ok()
        .filter(|s| !s.is_empty())
        .ok_or("ENCRYPTION_KEY required")?;
    let key = keys::find(pool, key_id).await?.ok_or("unknown key")?;
    let owner = key.account_id.ok_or("expected an account developer key")?;
    let binding = keys::find_binding(pool, owner, key_id)
        .await?
        .ok_or("missing key binding")?;
    if key.workflow_state != "active"
        || binding.workflow_state != "on"
        || key.require_scopes
        || key.is_lti_key
        || key.test_cluster_only
        || !key.auto_expire_tokens
        || key.name.as_deref() == Some("User-Generated")
    {
        return Err("expected an enabled, auto-expiring API key without required scopes".into());
    }
    auth::find_active_user(pool, user).await?.ok_or("unknown user")?;
    let root = db::accounts::find(pool, key.root_account_id)
        .await?
        .ok_or("missing root")?;
    if db::pseudonyms::sis_for(pool, user, root.id)
        .await?
        .is_none_or(|p| p.account_id != root.id || p.workflow_state != "active")
    {
        return Err("no login in this root account".into());
    }
    if let Some(real) = actor {
        auth::find_active_user(pool, real).await?.ok_or("unknown actor")?;
        let ctx = service_context(pool, root, flags)?;
        if !canvas_web_core::auth::can_masquerade(&ctx, user, real)
            .await
            .map_err(|e| format!("policy failed: {e:?}"))?
        {
            return Err("masquerade denied".into());
        }
    }
    // AccessToken#manually_created? resolves DeveloperKey.default
    // during broadcast evaluation, even on an application token.
    db::developer_keys::ensure_default(
        pool,
        &canvas_slug(None, 64),
        &canvas_slug(None, 40),
        &canvas_slug(None, 40),
        Utc::now().naive_utc(),
    )
    .await?;
    let token = canvas_slug(None, 64);
    let now = Utc::now().naive_utc();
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
            scopes: None,
            remember_access: None,
            expires_at: Some(now + canvas_jobs::chrono::Duration::hours(1)),
            permanent_expires_at: None,
            now,
        },
    )
    .await?;
    Ok(token)
}
