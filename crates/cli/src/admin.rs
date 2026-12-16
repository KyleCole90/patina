//! db:configure_admin uses the same login and membership callbacks as
//! initial setup, but can also promote an existing default-account login.
use crate::Result;
use canvas_migrate::installer::{self, Answers};
use canvas_web_core::{
    App, Clock, Ctx, EncryptionKeys,
    proxy::Upstream,
    routes::auth::{crypto, validate_password_policy},
};
use sqlx::{PgPool, query, query_as};
use std::{env, path::PathBuf, sync::Arc};

pub async fn configure(pool: &PgPool, test: bool) -> Result<()> {
    let Some((mut email, mut password)) = Answers::read_admin(test).map_err(|e| e.to_string())?
    else {
        return Ok(());
    };
    loop {
        match provision(pool, &email, &password, test).await {
            Ok(()) => return Ok(()),
            Err(e) => eprintln!("Problem creating administrative account, please try again: {e}"),
        }
        if test {
            return Ok(());
        }
        (email, password) = Answers::prompt_admin().map_err(|e| e.to_string())?;
    }
}

async fn password_policy(pool: &PgPool, account: i64, password: &str, test: bool) -> Result<()> {
    let root = canvas_db::accounts::find(pool, account)
        .await?
        .ok_or("missing account")?;
    let row = canvas_db::auth_rows::find_account(pool, account)
        .await?
        .ok_or("missing account")?;
    let base = PathBuf::from(env::var_os("CANVAS_ROOT").unwrap_or_else(|| ".".into()));
    let mut dirs = vec![base.join("config/feature_flags")];
    for plugin in std::fs::read_dir(base.join("gems/plugins"))? {
        let dir = plugin?.path().join("config/feature_flags");
        if dir.is_dir() {
            dirs.push(dir)
        }
    }
    let mode = if test {
        canvas_flags::Environment::Ci
    } else {
        canvas_flags::Environment::Production
    };
    let flags =
        canvas_flags::Registry::load(&dirs.iter().map(|d| d.as_path()).collect::<Vec<_>>(), mode)?;
    let app = Arc::new(App {
        db: canvas_db::Shards::from_default_pool(pool.clone()),
        flags,
        test_mode: test,
        upstream: Upstream::new("http://127.0.0.1")?,
        cookie_key: canvas_core::cookie::CookieKey::new(&crypto::random_hex(32))
            .map_err(|_| "invalid session key")?,
        encryption_keys: EncryptionKeys::new(crypto::random_hex(32), vec![]),
    });
    let ctx = Ctx::for_service(&app, Clock::Real, root);
    if let Some(errors) = validate_password_policy(&ctx, &row, password)
        .await
        .map_err(|e| format!("password policy failed: {e:?}"))?
    {
        return Err(format!("Password {}", errors[0]).into());
    }
    Ok(())
}

async fn provision(pool: &PgPool, email: &str, password: &str, test: bool) -> Result<()> {
    let normalized =
        crypto::normalize_unique_id(email).map_err(|_| "Invalid administrator login")?;
    let production = env::var("RAILS_ENV").as_deref() == Ok("production");
    let mut tx = pool.begin().await?;
    let (site, default): (i64, i64) = query_as(
        "SELECT s.value::bigint,d.value::bigint FROM settings s,settings d
        WHERE s.name='site_admin_account_id' AND d.name='default_account_id'",
    )
    .fetch_one(&mut *tx)
    .await?;
    let existing:Option<(i64,i64,i64,String)>=query_as(
        "SELECT p.id,p.account_id,p.user_id,u.workflow_state FROM pseudonyms p JOIN users u ON u.id=p.user_id
         WHERE p.workflow_state<>'deleted' AND p.unique_id_normalized=$1 AND p.account_id IN ($2,$3)
         ORDER BY (p.account_id=$2) DESC,p.id LIMIT 1 FOR UPDATE OF p,u")
        .bind(normalized).bind(site).bind(default).fetch_optional(&mut *tx).await?;
    password_policy(
        pool,
        existing.as_ref().map_or(site, |p| p.1),
        password,
        test,
    )
    .await?;
    if let Some((login, account, user, state)) = existing {
        match state.as_str() {
            "registered" => {}
            "pre_registered" | "creation_pending" => {
                query("WITH defaults AS (
                    SELECT id,coalesce(nullif(short_name,''),(SELECT path FROM communication_channels
                        WHERE user_id=$1 AND path_type='email' AND workflow_state='active' ORDER BY position,id LIMIT 1),'User') AS label
                    FROM users WHERE id=$1)
                    UPDATE users u SET workflow_state='registered',updated_at=now(),
                        name=CASE WHEN name='User' THEN label ELSE name END,
                        sortable_name=CASE WHEN name='User' AND sortable_name='User' THEN label ELSE sortable_name END
                    FROM defaults WHERE u.id=defaults.id").bind(user).execute(&mut *tx).await?;
                installer::link_account(&mut tx, user, account, production)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            _ => return Err(format!("Cannot register user in state {state}").into()),
        }
        let salt = crypto::friendly_token(20);
        query(
            "UPDATE pseudonyms SET password_salt=$2,crypted_password=$3,persistence_token=$4,
                perishable_token=$5,password_auto_generated=false,updated_at=now() WHERE id=$1",
        )
        .bind(login)
        .bind(&salt)
        .bind(crypto::scrypt_encrypt(password, &salt))
        .bind(crypto::authlogic_hex_token())
        .bind(crypto::friendly_token(20))
        .execute(&mut *tx)
        .await?;
        installer::admin_roles(&mut tx, user, production)
            .await
            .map_err(|e| e.to_string())?;
    } else {
        if !canvas_web_core::routes::users::email_address_valid(email)
            || email.chars().count() > 100
        {
            return Err("Invalid administrator email".into());
        }
        installer::new_admin(&mut tx, email, password, production)
            .await
            .map_err(|e| e.to_string())?;
    }
    tx.commit().await?;
    Ok(())
}
