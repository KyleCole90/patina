use crate::{Result, jobs};
use canvas_core::yaml::{self, Value};
use canvas_jobs::ruby::{PerformableMethod, RubyOptions, RubyValue as R, Sender};
use canvas_web_core::routes::auth::crypto::{
    authlogic_hex_token, canvas_slug, friendly_token, normalize_unique_id, random_hex,
    scrypt_encrypt,
};
use sha1::{Digest, Sha1};
use sqlx::{PgConnection, query, query_scalar};
use std::{
    env, fs,
    io::{self, IsTerminal, Write},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
};

fn variable(name: &str) -> Option<String> {
    env::var(name).ok().filter(|s| !s.is_empty())
}

fn field<'a>(map: &'a mut Value, name: &str) -> Result<&'a mut Value> {
    let Value::Hash(entries) = map else {
        return Err("Expected security.yml mapping".into());
    };
    let key = Value::Str(name.into());
    let idx = entries
        .iter()
        .position(|(k, _)| k == &key)
        .unwrap_or_else(|| {
            entries.push((key, Value::Nil));
            entries.len() - 1
        });
    Ok(&mut entries[idx].1)
}

// Preserve other environments. Create the replacement with owner-only
// permissions before making it visible, including on a shared installation.
pub fn security(environment: &str) -> Result<String> {
    let path = PathBuf::from(
        env::var_os("CANVAS_SECURITY_CONFIG").unwrap_or_else(|| "config/security.yml".into()),
    );
    if !path.exists()
        && let Some(key) = variable("ENCRYPTION_KEY")
    {
        if key.len() < 20 {
            return Err("ENCRYPTION_KEY must contain at least 20 characters".into());
        }
        return Ok(key);
    }
    let path = path.canonicalize()?;
    let mut config =
        yaml::decode(&fs::read_to_string(&path)?).map_err(|_| "Cannot parse security.yml")?;
    let value = field(field(&mut config, environment)?, "encryption_key")?;
    if let Value::Str(key) = value
        && key.chars().count() >= 20
    {
        return Ok(key.clone());
    }
    let key = random_hex(64);
    *value = Value::Str(key.clone());
    let tmp = path.with_extension(format!("{}.tmp", random_hex(12)));
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = (|| -> io::Result<()> {
        f.write_all(yaml::encode(&config).as_bytes())?;
        f.sync_all()?;
        fs::rename(&tmp, &path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result?;
    Ok(key)
}

pub async fn check_key(db: &mut PgConnection, environment: &str) -> Result<()> {
    let key = security(environment)?;
    let hash = format!("{:x}", Sha1::digest(key.as_bytes()));
    let existing:String=query_scalar("INSERT INTO settings(name,value,created_at,updated_at) VALUES('encryption_key_hash',$1,now(),now()) ON CONFLICT(name) DO UPDATE SET value=settings.value RETURNING value")
        .bind(&hash).fetch_one(db).await?;
    if existing != hash {
        return Err("Encryption key does not match the database".into());
    }
    Ok(())
}

struct Echo(libc::termios);
impl Drop for Echo {
    fn drop(&mut self) {
        // SAFETY: saved terminal settings were read from this descriptor.
        unsafe {
            libc::tcsetattr(0, libc::TCSANOW, &self.0);
        }
    }
}
fn ask(prompt: &str, hidden: bool) -> Result<String> {
    print!("{prompt} > ");
    io::stdout().flush()?;
    let mut echo = None;
    if hidden && io::stdin().is_terminal() {
        // SAFETY: tcgetattr writes the full struct before it is read.
        unsafe {
            let mut t = std::mem::MaybeUninit::uninit();
            if libc::tcgetattr(0, t.as_mut_ptr()) != 0 {
                return Err(io::Error::last_os_error().into());
            }
            let mut t = t.assume_init();
            echo = Some(Echo(t));
            t.c_lflag &= !libc::ECHO;
            if libc::tcsetattr(0, libc::TCSANOW, &t) != 0 {
                return Err(io::Error::last_os_error().into());
            }
        }
    }
    let mut input = String::new();
    if io::stdin().read_line(&mut input)? == 0 {
        return Err("Input closed during initial setup".into());
    }
    if echo.is_some() {
        drop(echo);
        println!();
    }
    Ok(input.trim_end_matches(['\n', '\r']).to_string())
}
fn confirm(prompt: &str, hide: bool) -> Result<String> {
    loop {
        let answer = ask(prompt, hide)?;
        if answer == ask("Please confirm", hide)? && !answer.is_empty() {
            return Ok(answer);
        }
    }
}

pub struct Answers {
    pub name: Option<String>,
    pub stats: String,
    admin: Option<(String, String)>,
}
impl Answers {
    pub fn read_admin(test: bool) -> Result<Option<(String, String)>> {
        let credentials =
            variable("CANVAS_LMS_ADMIN_EMAIL").zip(variable("CANVAS_LMS_ADMIN_PASSWORD"));
        if credentials.is_some() || test {
            return Ok(credentials);
        }
        Self::prompt_admin().map(Some)
    }

    pub fn prompt_admin() -> Result<(String, String)> {
        let hidden = variable("TELEMETRY_OPT_IN").is_some();
        loop {
            let email = confirm(
                "What email address will the site administrator account use?",
                hidden,
            )?;
            let password = confirm("What password will the site administrator use?", true)?;
            if email
                .split_once('@')
                .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty())
                && normalize_unique_id(&email).is_ok()
            {
                return Ok((email, password));
            } else {
                eprintln!("Invalid administrator email");
            }
        }
    }

    pub fn read(test: bool) -> Result<Self> {
        let admin = Self::read_admin(test)?;
        let hidden = variable("TELEMETRY_OPT_IN").is_some();
        let mut name = variable("CANVAS_LMS_ACCOUNT_NAME");
        if name.is_none() && !test {
            let prompt = "What do you want users to see as the account name? This should probably be the name of your organization.";
            name = Some(if hidden {
                confirm(prompt, true)?
            } else {
                ask(prompt, false)?
            });
        }
        let stats = if let Some(s) = variable("CANVAS_LMS_STATS_COLLECTION") {
            s
        } else if test {
            "opt_out".into()
        } else {
            loop {
                match ask("Usage statistics collection\n1. Opt in\n2. Only send anonymized data\n3. Opt out completely",false)?.as_str(){
                    "1"=>break "opt_in".into(),"2"=>break "anonymized".into(),"3"=>break "opt_out".into(),_=>continue,
                }
            }
        };
        Ok(Self { name, stats, admin })
    }

    pub async fn create_admin(&self, db: &mut PgConnection, production: bool) -> Result<()> {
        let Some((email, pw)) = &self.admin else {
            return Ok(());
        };
        new_admin(db, email, pw, production).await
    }
}

pub async fn new_admin(
    db: &mut PgConnection,
    email: &str,
    pw: &str,
    production: bool,
) -> Result<()> {
    let normalized = normalize_unique_id(email).map_err(|_| "Invalid administrator login")?;
    if !email
        .split_once('@')
        .is_some_and(|(local, domain)| !local.is_empty() && !domain.is_empty())
    {
        return Err("Invalid administrator email".into());
    }
    let salt = friendly_token(20);
    let hash = scrypt_encrypt(pw, &salt);
    let user:i64=query_scalar("INSERT INTO users(name,sortable_name,workflow_state,uuid,lti_id,stuck_sis_fields,created_at,updated_at)
            VALUES('User','User','registered',$1,gen_random_uuid(),'name,sortable_name',now(),now()) RETURNING id")
            .bind(canvas_slug(None,40)).fetch_one(&mut *db).await?;
    query("INSERT INTO pseudonyms(workflow_state,user_id,account_id,unique_id,unique_id_normalized,password_salt,crypted_password,persistence_token,single_access_token,perishable_token,reset_password_token,position,stuck_sis_fields,password_auto_generated,created_at,updated_at)
            VALUES('active',$1,(SELECT value::bigint FROM settings WHERE name='site_admin_account_id'),$2,$3,$4,$5,$6,$7,$8,'',1,'unique_id,workflow_state',false,now(),now())")
            .bind(user).bind(email).bind(normalized).bind(salt).bind(hash).bind(authlogic_hex_token()).bind(friendly_token(20)).bind(friendly_token(20)).execute(&mut *db).await?;
    let channel:i64=query_scalar("INSERT INTO communication_channels(root_account_ids,user_id,path,path_type,workflow_state,position,confirmation_code,created_at,updated_at)
            VALUES('{}',$1,$2,'email','active',1,$3,now(),now()) RETURNING id")
            .bind(user).bind(email).bind(canvas_slug(None,25)).fetch_one(&mut *db).await?;
    let priorities: Vec<(i64, Option<String>)> =
        sqlx::query_as("SELECT id,category FROM notifications WHERE priority ORDER BY id")
            .fetch_all(&mut *db)
            .await?;
    for (id, category) in priorities {
        let frequency =
            canvas_db::notify_store::default_frequency(category.as_deref().unwrap_or_default());
        query("INSERT INTO notification_policies(communication_channel_id,notification_id,frequency,created_at,updated_at)
                   VALUES($1,$2,$3,now(),now())").bind(channel).bind(id).bind(frequency).execute(&mut *db).await?;
    }
    let site =
        query_scalar("SELECT value::bigint FROM settings WHERE name='site_admin_account_id'")
            .fetch_one(&mut *db)
            .await?;
    link_account(db, user, site, production).await?;
    admin_roles(db, user, production).await
}

pub async fn link_account(
    db: &mut PgConnection,
    user: i64,
    account: i64,
    production: bool,
) -> Result<()> {
    // A login and the first role can link the same root. Even an
    // ON CONFLICT DO NOTHING insert advances the association sequence.
    let linked: bool = query_scalar(
        "SELECT EXISTS(SELECT FROM user_account_associations
                       WHERE user_id=$1 AND account_id=$2 AND depth=0)",
    )
    .bind(user)
    .bind(account)
    .fetch_one(&mut *db)
    .await?;
    if linked {
        return Ok(());
    }
    if canvas_db::auth_rows::ensure_user_account_association_on(
        db,
        account,
        user,
        chrono::Utc::now().naive_utc(),
    )
    .await?
    {
        let sender = if production {
            Sender::Bypass
        } else {
            Sender::SelfObject
        };
        jobs::send(
            db,
            PerformableMethod::on_record("User", user, "update_root_account_ids").sender(sender),
            RubyOptions {
                max_attempts: 5,
                ..Default::default()
            },
        )
        .await?;
        if production {
            jobs::send(
                db,
                PerformableMethod::on_class(
                    "MicrosoftSync::UserMapping",
                    "flag_as_needs_updating_if_using_email",
                )
                .arg(jobs::record("User", user)),
                RubyOptions::default(),
            )
            .await?;
        }
    }
    Ok(())
}

pub async fn admin_roles(db: &mut PgConnection, user: i64, production: bool) -> Result<()> {
    for role in ["site_admin_account_id", "default_account_id"] {
        let account: i64 = query_scalar("SELECT value::bigint FROM settings WHERE name=$1")
            .bind(role)
            .fetch_one(&mut *db)
            .await?;
        let inserted = query("INSERT INTO account_users(user_id,account_id,role_id,root_account_id,workflow_state,created_at,updated_at)
                SELECT $1,$2,r.id,$2,'active',now(),now() FROM roles r WHERE r.name='AccountAdmin' AND r.root_account_id=$2
                AND NOT EXISTS (SELECT FROM account_users WHERE user_id=$1 AND account_id=$2 AND role_id=r.id)")
                .bind(user).bind(account).execute(&mut *db).await?;
        if inserted.rows_affected() == 0 {
            continue;
        }
        query("UPDATE users SET updated_at=now() WHERE id=$1")
            .bind(user)
            .execute(&mut *db)
            .await?;
        if !production {
            link_account(db, user, account, false).await?;
        } else {
            jobs::send(
                db,
                PerformableMethod::on_record("User", user, "update_account_associations"),
                RubyOptions::default(),
            )
            .await?;
        }
    }
    Ok(())
}

pub async fn queue_chain_clear(db: &mut PgConnection, setting: &str) -> Result<()> {
    let id: i64 = query_scalar("SELECT value::bigint FROM settings WHERE name=$1")
        .bind(setting)
        .fetch_one(&mut *db)
        .await?;
    let gid = canvas_db::shards::global_id(jobs::shard(db).await?, id);
    let lsn: String = query_scalar("SELECT pg_current_wal_lsn()::text")
        .fetch_one(&mut *db)
        .await?;
    jobs::send(
        db,
        PerformableMethod::on_record("Account", id, "clear_downstream_caches")
            .arg(R::Symbol("account_chain".into()))
            .kwarg("xlog_location", R::Str(lsn)),
        RubyOptions {
            singleton: Some(format!(
                "Account#clear_downstream_caches/{gid}:account_chain"
            )),
            ..Default::default()
        },
    )
    .await
}
