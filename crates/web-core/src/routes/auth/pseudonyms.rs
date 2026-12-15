//! The part of `routes::auth::pseudonyms` other areas use; the rest is in
//! rust/crates/web-auth/src/routes/auth/pseudonyms.rs.

use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::auth_rows as db;
use canvas_db::auth_rows::AuthAccountRow;
use canvas_policy::ids::AccountId;
use crate::api::Fallback;
use crate::routes::auth::crypto::{authlogic_hex_token, friendly_token, normalize_unique_id};
use crate::routes::auth::redis_client::RedisClient;
use crate::routes::auth::eval_policy;

pub const LEGACY_AUTH_TYPES: &[&str] = &["canvas", "cas", "ldap", "saml"];

pub const DEFAULT_COMMON_PASSWORDS: &[&str] = &[
    "123456", "password", "12345678", "qwerty", "123456789", "12345", "1234", "111111", "1234567",
    "dragon", "123123", "baseball", "abc123", "football", "monkey", "letmein", "696969", "shadow",
    "master", "666666", "qwertyuiop", "123321", "mustang", "1234567890", "michael", "654321",
    "superman", "1qaz2wsx", "7777777", "121212", "000000", "qazwsx", "123qwe", "killer",
    "trustno1", "jordan", "jennifer", "zxcvbnm", "asdfgh", "hunter", "buster", "soccer", "harley",
    "batman", "andrew", "tigger", "sunshine", "iloveyou", "2000", "charlie", "robert", "thomas",
    "hockey", "ranger", "daniel", "starwars", "klaster", "112233", "george", "computer",
    "michelle", "jessica", "pepper", "1111", "zxcvbn", "555555", "11111111", "131313", "freedom",
    "777777", "pass", "maggie", "159753", "aaaaaa", "ginger", "princess", "joshua", "cheese",
    "amanda", "summer", "love", "ashley", "nicole", "chelsea", "biteme", "matthew", "access",
    "yankees", "987654321", "dallas", "austin", "thunder", "taylor", "matrix", "mobilemail",
    "mom", "monitor", "monitoring", "montana", "moon", "moscow",
];

/// `Canvas::Security::PasswordPolicy.validate` (`lib/canvas/security/password_policy.rb`).
pub async fn validate_password_policy(
    ctx: &crate::Ctx,
    account: &AuthAccountRow,
    password: &str,
) -> Result<Option<Vec<&'static str>>, Fallback> {
    let mut errs = Vec::new();
    if password.chars().count() > 255 {
        errs.push("too_long");
    }
    let complexity_enabled = eval_policy(ctx, &[], &[account.id], |p| {
        p.feature_enabled(AccountId(account.id), "password_complexity")
    })
    .await?;

    // Check if account has custom `password_policy` hash in settings
    let policy_entries = account.settings.as_deref().and_then(|raw| {
        let (Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries)) =
            yaml::decode(raw).ok()?
        else {
            return None;
        };
        entries.into_iter().find_map(|(k, v)| {
            if matches!(&k, Yaml::Symbol(s) | Yaml::Str(s) if s == "password_policy") {
                match v {
                    Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => Some(e),
                    _ => None,
                }
            } else {
                None
            }
        })
    });

    let get_pol = |key: &str| -> Option<Yaml> {
        policy_entries.as_ref()?.iter().find_map(|(k, v)| {
            matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == key).then(|| v.clone())
        })
    };

    let dictionary = match get_pol("common_passwords_attachment_id") {
        Some(Yaml::Int(n)) => Some(n),
        Some(Yaml::Str(s)) if !s.trim().is_empty() => Some(crate::api::paginate::ruby_to_i(&s)),
        _ => None,
    };
    // `PasswordPolicy.validate` checks runs before the complexity feature flag.
    let repeats = match get_pol("max_repeats") {
        Some(Yaml::Int(n)) => usize::try_from(n).ok(),
        Some(Yaml::Str(s)) => s.parse::<usize>().ok(),
        _ => None,
    };
    if let Some(limit) = repeats {
        let mut last = None;
        let mut run = 0;
        for c in password.chars() {
            run = if last == Some(c) { run + 1 } else { 1 };
            if c != '\n' && run > limit {
                errs.push("repeated");
                break;
            }
            last = Some(c);
        }
    }
    match get_pol("max_sequence") {
        Some(Yaml::Int(n)) if (0..26).contains(&n) => {
            // The Rails sequences are ASCII. A non-ASCII byte cannot match
            // a window in one of these rows in either direction.
            const ROWS: &[&[u8]] = &[b"abcdefghijklmnopqrstuvwxyz", b"`1234567890-=", b"qwertyuiop[]\\", b"asdfghjkl;'", b"zxcvbnm,./"];
            let width = n as usize + 1;
            if password.as_bytes().windows(width).any(|candidate| {
                ROWS.iter().any(|row| row.windows(width).any(|w| w == candidate || w.iter().rev().eq(candidate)))
            }) {
                errs.push("sequence");
            }
        }
        Some(Yaml::Str(_)) => return Err(Fallback::raised("ArgumentError", "comparison of Integer with String failed".into())),
        _ => {}
    }
    let disallow_common = match get_pol("disallow_common_passwords") {
        Some(Yaml::Bool(b)) => b,
        Some(Yaml::Str(s)) => matches!(s.as_str(), "true" | "1"),
        _ => false,
    };
    let default_common = || disallow_common && DEFAULT_COMMON_PASSWORDS.contains(&password.to_ascii_lowercase().as_str());
    if dictionary.is_none() && default_common() {
        errs.push("common");
    }

    if complexity_enabled {
        let min_len = match get_pol("minimum_character_length") {
            Some(Yaml::Int(n)) => n.max(0) as usize,
            Some(Yaml::Str(s)) => s.parse().unwrap_or(8),
            _ => 8,
        };
        if password.chars().count() < min_len {
            errs.push("too_short");
        }
        let req_num = match get_pol("require_number_characters") {
            Some(Yaml::Bool(b)) => b,
            Some(Yaml::Str(s)) => matches!(s.as_str(), "true" | "1"),
            _ => false,
        };
        if req_num && !password.chars().any(|c| c.is_ascii_digit()) {
            errs.push("no_digits");
        }
        let req_sym = match get_pol("require_symbol_characters") {
            Some(Yaml::Bool(b)) => b,
            Some(Yaml::Str(s)) => matches!(s.as_str(), "true" | "1"),
            _ => false,
        };
        if req_sym
            && !password
                .chars()
                .any(|c| "!@#$%^&*()_+-=[]{}|;:'\"<>,.?/".contains(c))
        {
            errs.push("no_symbols");
        }
        if let Some(id) = dictionary
            && dictionary_contains(ctx, account.id, id, password).await?.unwrap_or_else(default_common)
        {
            errs.push("common");
        }
    } else if password.chars().count() < 8 {
        errs.push("too_short");
    }

    if errs.is_empty() {
        Ok(None)
    } else {
        Ok(Some(errs))
    }
}

/// PasswordPolicy.check_password_membership returns nil only when Redis
/// is unavailable. A missing, oversized or corrupt attachment returns false.
pub async fn dictionary_contains(ctx: &crate::Ctx, account: i64, id: i64, password: &str) -> Result<Option<bool>, Fallback> {
    let pool = ctx.app.db.default_pool();
    let gid = crate::session_sync::global_base(pool).await.map_err(crate::api::raised::db_err)? + account;
    let key = format!("common_passwords:{{{gid}}}/{id}");
    let Ok(mut redis) = RedisClient::connect(ctx.app.test_mode) else { return Ok(None) };
    let Ok(sample) = redis.cmd(&["SRANDMEMBER", &key]) else { return Ok(None) };
    if sample.into_string().is_none_or(|s| s.trim().is_empty()) {
        let Some(att) = canvas_db::files_store::attachment_by_id(pool, id).await.map_err(crate::api::raised::db_err)?
            .filter(|a| a.file_state.as_deref() != Some("deleted") && a.size.unwrap_or(0) <= 1_048_576)
        else { return Ok(Some(false)) };
        let root = att.root_account_id.unwrap_or(account);
        if !eval_policy(ctx, &[], &[root], |p| p.feature_enabled(AccountId(root), "password_complexity")).await? {
            return Ok(Some(false));
        }
        let Some((path_id, name)) = crate::file_store::resolve_storage_location(pool, &att).await.map_err(crate::api::raised::db_err)? else {
            return Ok(Some(false));
        };
        let store = crate::file_store::LocalStore::from_env(ctx.app.test_mode)?;
        let Ok(bytes) = store.read(path_id, &name) else { return Ok(Some(false)) };
        if att.md5.as_deref().is_some_and(|md5| !md5.is_empty() && md5 != crate::file_store::md5_hex(&bytes)) {
            return Ok(Some(false));
        }
        let text = String::from_utf8(bytes).map_err(|_| Fallback::raised("ArgumentError", "invalid byte sequence in UTF-8".into()))?;
        let words: Vec<_> = text.trim_end_matches('\n').split_terminator('\n').map(str::trim).collect();
        for chunk in words.chunks(10_000) {
            let mut args = vec!["SADD", key.as_str()];
            args.extend_from_slice(chunk);
            if redis.cmd(&args).is_err() {
                return Ok(None);
            }
        }
    }
    Ok(redis.cmd(&["SISMEMBER", &key, password]).ok().and_then(|v| v.into_i64()).map(|n| n == 1))
}

pub const TAKEN: &str = "ID already in use for this account and authentication provider";

/// `validates :unique_id, format: /\A[[:print:]]+\z/, length: 1..100`.
/// Onigmo's Unicode `[[:print:]]` is `Graph` plus `Space_Separator`: no
/// control, surrogate, unassigned, or non-`Zs` whitespace character.
pub fn unique_id_errors(unique_id: &str) -> Vec<(&'static str, String, Option<&'static str>)> {
    static PRINT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let print = PRINT.get_or_init(|| regex::Regex::new(r"\A(?:\p{Zs}|[^\p{White_Space}\p{Cc}\p{Cn}])+\z").expect("print class"));
    let mut out = Vec::new();
    if !print.is_match(unique_id) {
        out.push(("unique_id", "is invalid".to_string(), Some("invalid")));
    }
    if unique_id.is_empty() {
        out.push(("unique_id", "is too short (minimum is 1 character)".to_string(), Some("too_short")));
    } else if unique_id.chars().count() > 100 {
        out.push(("unique_id", "is too long (maximum is 100 characters)".to_string(), Some("too_long")));
    }
    out
}

/// The login `CommunicationChannel#consider_building_pseudonym` saves when a
/// channel that asked for one becomes active: in `Account.default`, with the
/// user's first active login's password there, or a generated one
/// (`infer_defaults`). Its validations raise `RecordInvalid`.
pub struct ChannelLogin {
    pub user_id: i64,
    pub account_id: i64,
    pub unique_id: String,
    pub normalized: String,
    pub crypted: String,
    pub salt: String,
    pub persistence: String,
    pub single_access: String,
    pub perishable: String,
    pub generated: bool,
}

impl ChannelLogin {
    pub async fn build(pool: &canvas_db::PgPool, user_id: i64, path: &str) -> Result<ChannelLogin, Fallback> {
        let account = canvas_db::accounts::special(pool, "default").await?.ok_or(Fallback::NOT_FOUND)?;
        let normalized = normalize_unique_id(path)?;
        if normalized.is_empty()
            || path.chars().count() > 100
            || db::exists_pseudonym_unique_id(pool, account.id, &normalized, None, true, None).await?
        {
            return Err(Fallback::RECORD_INVALID);
        }
        let old = db::list_pseudonyms_for_user(pool, user_id)
            .await?
            .into_iter()
            .find(|p| p.account_id == account.id && p.workflow_state == "active");
        let generated = old.is_none();
        let (salt, crypted) = match old {
            Some(p) => (p.password_salt, p.crypted_password),
            None => {
                let salt = friendly_token(20);
                let crypted = super::crypto::scrypt_encrypt(&friendly_token(20), &salt);
                (salt, crypted)
            }
        };
        Ok(ChannelLogin {
            user_id,
            account_id: account.id,
            unique_id: path.to_string(),
            normalized,
            crypted,
            salt,
            persistence: authlogic_hex_token(),
            single_access: friendly_token(20),
            perishable: friendly_token(20),
            generated,
        })
    }

    pub fn account_id(&self) -> i64 {
        self.account_id
    }

    pub fn new_pseudonym(&self, now: chrono::NaiveDateTime) -> db::NewPseudonym<'_> {
        db::NewPseudonym {
            user_id: self.user_id,
            account_id: self.account_id,
            workflow_state: "active",
            unique_id: &self.unique_id,
            unique_id_normalized: &self.normalized,
            crypted_password: &self.crypted,
            password_salt: &self.salt,
            persistence_token: &self.persistence,
            single_access_token: &self.single_access,
            perishable_token: &self.perishable,
            password_auto_generated: self.generated.then_some(true),
            sis_user_id: None,
            integration_id: None,
            authentication_provider_id: None,
            declared_user_type: None,
            now,
        }
    }
}
