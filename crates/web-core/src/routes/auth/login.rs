//! The part of `routes::auth::login` other areas use; the rest is in
//! rust/crates/web-auth/src/routes/auth/login.rs.

use axum::http::HeaderMap;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::auth_rows::{self as db, AuthAccountRow, AuthPseudonymRow};
use crate::api::Fallback;
use crate::routes::auth::redis_client::RedisClient;
use crate::routes::auth::account_setting_bool;

pub fn yaml_time_to_naive_utc(t: yaml::Time) -> Option<chrono::NaiveDateTime> {
    let date = chrono::NaiveDate::from_ymd_opt(t.year, t.month as u32, t.day as u32)?;
    let time = chrono::NaiveTime::from_hms_nano_opt(t.hour as u32, t.min as u32, t.sec as u32, t.nsec)?;
    let dt = chrono::NaiveDateTime::new(date, time);
    if t.utc || t.utc_offset == 0 {
        Some(dt)
    } else {
        Some(dt - chrono::Duration::seconds(t.utc_offset as i64))
    }
}

pub fn yaml_hash_time(raw: Option<&str>, key: &str) -> Option<chrono::NaiveDateTime> {
    let raw = raw?;
    let val = yaml::decode(raw).ok()?;
    let pairs = match val {
        Yaml::Hash(p) | Yaml::HashWithIndifferentAccess(p) => p,
        _ => return None,
    };
    for (k, v) in pairs {
        let matched = matches!(&k, Yaml::Symbol(s) | Yaml::Str(s) if s == key);
        if matched {
            return match v {
                Yaml::Time(t) | Yaml::DateTime(t) => yaml_time_to_naive_utc(t),
                _ => None,
            };
        }
    }
    None
}

/// Exact port of `Account#terms_required?` + `Account#require_acceptance_of_terms?(user)`.
pub async fn check_require_acceptance_of_terms(
    pool: &canvas_db::PgPool,
    root_account_id: i64,
    root_row: Option<&AuthAccountRow>,
    user: &db::AuthUserRow,
) -> Result<bool, Fallback> {
    let tos = db::find_terms_of_service(pool, root_account_id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let (terms_required, tos_updated_at) = match tos {
        Some(t) => (!(t.terms_type == "no_terms" || t.passive), t.terms_updated_at),
        None => {
            let global_req = canvas_db::settings::get(pool, "terms_required")
                .await
                .ok()
                .flatten()
                .map(|s| s == "true")
                .unwrap_or(true);
            let acct_req = root_row
                .map(|r| {
                    account_setting_bool(r.settings.as_deref(), "account_terms_required", true)
                })
                .unwrap_or(true);
            (global_req && acct_req, None)
        }
    };
    if !terms_required {
        return Ok(false);
    }

    let soc2_start = if let Some(raw) = canvas_db::settings::get(pool, "SOC2_start_date")
        .await
        .ok()
        .flatten()
    {
        // `Setting.get(...).to_time`; `created_at < nil` raises
        let parsed = crate::time_parse::string_to_time(&raw, chrono::Utc::now().naive_utc())
            .map_err(|e| match e {
                crate::time_parse::Invalid::Raised(m) => Fallback::raised("ArgumentError", m),
                crate::time_parse::Invalid::Unmodeled => Fallback::raised("ArgumentError", "argument out of range".into()),
            })?;
        parsed.ok_or_else(|| {
            Fallback::raised("ArgumentError", "comparison of ActiveSupport::TimeWithZone with nil failed".into())
        })?
    } else {
        chrono::NaiveDate::from_ymd_opt(2015, 5, 16)
            .expect("valid date")
            .and_hms_opt(0, 0, 0)
            .expect("valid time")
    };
    if user.created_at < soc2_start {
        return Ok(false);
    }

    let terms_changed_at = tos_updated_at.or_else(|| {
        yaml_hash_time(
            root_row.and_then(|r| r.settings.as_deref()),
            "terms_changed_at",
        )
    });
    let last_accepted = yaml_hash_time(user.preferences.as_deref(), "accepted_terms");
    if let Some(accepted) = last_accepted
        && (terms_changed_at.is_none() || terms_changed_at.is_some_and(|c| accepted > c))
    {
        return Ok(false);
    }
    Ok(true)
}

/// `PseudonymSession#destroy_cookie`: deletes the `SessionPersistenceToken`
/// row named by the `pseudonym_credentials` cookie (or freshly rotated by
/// `persist_by_cookie` on this request) and returns the cookie-clearing
/// `Set-Cookie` header when the cookie was present.
pub async fn destroy_remember_me_cookie(
    pool: &canvas_db::PgPool,
    headers: &HeaderMap,
    slot: Option<&crate::session_sync::UserIdSlot>,
) -> Option<axum::http::HeaderValue> {
    let rotated = slot.and_then(|s| s.take_remember());
    let has_cookie = super::session_cookie::has_remember_me_cookie(headers);
    if let Some(rem) = rotated {
        let _ = canvas_db::auth_remember::delete_session_persistence_token(pool, rem.new_token_id).await;
    } else if let Some(raw) = super::session_cookie::cookie_raw(headers, "pseudonym_credentials")
        && let Some(decoded) = canvas_core::cookie::rack_unescape(&raw)
    {
        let mut split = decoded.split("::");
        if let (Some(tid_str), Some(pt), Some(uuid)) = (split.next(), split.next(), split.next())
            && !tid_str.is_empty()
            && !pt.is_empty()
            && !uuid.is_empty()
            && let Ok(token_id) = tid_str.parse::<i64>()
            && let Ok(Some(row)) = canvas_db::auth_remember::find_token_with_pseudonym(pool, token_id).await
            && row.persistence_token == pt
            && bcrypt::verify(format!("{}{}", row.token_salt, uuid), &row.crypted_token).unwrap_or(false)
        {
            let _ = canvas_db::auth_remember::delete_session_persistence_token(pool, row.id).await;
        }
    }
    if has_cookie {
        Some(axum::http::HeaderValue::from_static(
            "pseudonym_credentials=; path=/; max-age=0; expires=Thu, 01 Jan 1970 00:00:00 GMT",
        ))
    } else {
        None
    }
}

// ============================================================================
// Canvas::Security::LoginRegistry (Redis lockout & rapid-login throttle)
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginError {
    RemainingAttempts2,
    RemainingAttempts1,
    FinalAttempt,
    TooManyAttempts,
    TooRecentLogin,
}

pub async fn audit_login_registry(
    pool: &canvas_db::PgPool,
    test_mode: bool,
    ps: &AuthPseudonymRow,
    account: Option<&AuthAccountRow>,
    valid_password: bool,
    now: chrono::NaiveDateTime,
) -> Option<LoginError> {
    let Ok(mut redis) = RedisClient::connect(test_mode) else {
        // Failsafe open when Redis is unreachable, matching `Canvas::Security::LoginRegistry`
        return None;
    };

    let allow_suspension = account.is_some_and(|a| {
        account_setting_bool(a.settings.as_deref(), "allow_login_suspension", false)
    });

    let max_attempts = account
        .and_then(|a| password_policy_max_attempts(a.settings.as_deref()))
        .filter(|&n| n > 0 && n <= 20)
        .unwrap_or(10);

    let attempts_key = format!("login_attempts:{}", ps.id);
    let total: i64 = redis
        .hget(&attempts_key, "total")
        .ok()
        .flatten()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);

    let ttl_secs: i64 = canvas_db::settings::get(pool, "login_attempts_ttl")
        .await
        .ok()
        .flatten()
        .and_then(|s| s.parse().ok())
        .unwrap_or(300);

    if allow_suspension {
        if total > max_attempts {
            return Some(LoginError::FinalAttempt);
        }
        let diff = (max_attempts - total).abs();
        match diff {
            3 => {
                record_failed_redis(&mut redis, &attempts_key, &ps.unique_id, ttl_secs);
                return Some(LoginError::RemainingAttempts2);
            }
            2 => {
                record_failed_redis(&mut redis, &attempts_key, &ps.unique_id, ttl_secs);
                return Some(LoginError::RemainingAttempts1);
            }
            1 => {
                if ps.workflow_state == "active" {
                    let _ = db::suspend_pseudonym(pool, ps.id, now).await;
                }
                return Some(LoginError::FinalAttempt);
            }
            _ => {}
        }
    } else if total >= max_attempts {
        return Some(LoginError::TooManyAttempts);
    }

    if valid_password {
        let success_key = format!("successful_logins:{}", ps.id);
        let allowed: i64 = canvas_db::settings::get(pool, "succesful_logins_allowed")
            .await
            .ok()
            .flatten()
            .and_then(|s| s.parse().ok())
            .unwrap_or(5);
        let recent: i64 = redis
            .hget(&success_key, "count")
            .ok()
            .flatten()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        if recent > allowed {
            return Some(LoginError::TooRecentLogin);
        }
        let _ = redis.del(&attempts_key);
        let window_secs: i64 = canvas_db::settings::get(pool, "successful_login_window")
            .await
            .ok()
            .flatten()
            .and_then(|s| s.parse::<f64>().ok())
            .map(|f| f.round() as i64)
            .unwrap_or(5);
        let _ = redis.hincrby(&success_key, "count", 1);
        let _ = redis.expire(&success_key, window_secs.max(1));
        None
    } else {
        record_failed_redis(&mut redis, &attempts_key, &ps.unique_id, ttl_secs);
        None
    }
}

pub fn record_failed_redis(redis: &mut RedisClient, key: &str, unique_id: &str, ttl_secs: i64) {
    let _ = redis.hset(key, "unique_id", unique_id);
    let _ = redis.hincrby(key, "total", 1);
    let _ = redis.expire(key, ttl_secs.max(1));
}

pub fn password_policy_max_attempts(settings_yaml: Option<&str>) -> Option<i64> {
    let raw = settings_yaml?;
    let (Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries)) =
        yaml::decode(raw).ok()?
    else {
        return None;
    };
    for (k, v) in entries {
        if matches!(&k, Yaml::Symbol(s) | Yaml::Str(s) if s == "password_policy")
            && let Yaml::Hash(inner) | Yaml::HashWithIndifferentAccess(inner) = v
        {
            for (ik, iv) in inner {
                if matches!(&ik, Yaml::Symbol(s) | Yaml::Str(s) if s == "maximum_login_attempts") {
                    return match iv {
                        Yaml::Int(n) => Some(n),
                        Yaml::Str(s) => s.parse().ok(),
                        _ => None,
                    };
                }
            }
        }
    }
    None
}
