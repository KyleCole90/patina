//! The part of `routes::users` other areas use; the rest is in
//! rust/crates/web-users/src/routes/users.rs.

pub mod confirmations;
pub mod extra_actions;
pub mod merge;
pub mod model_json;
pub mod pg_error;
pub mod profile_api;
pub mod profile_settings;
pub use profile_settings::{other_profile_form, own_profile_main, readable_enrollment_type};
pub use extra_actions::{become_user_redirect, become_user_redirect_at};
pub mod show_page;
pub use show_page::password_policy_json;
pub mod user_list;
pub mod user_list_v1;
pub mod recaptcha;
pub mod user_save;
pub use profile_api::user_list_v1_preferred as profile_api_user_list_preferred;
use axum::response::Response;
use canvas_core::yaml::Value as Yaml;
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Facts;
use canvas_policy::ids::AccountId;
use chrono::NaiveDateTime;
use serde_json::Value;
use crate::api::{Call, Fallback};
use crate::policy_flags::PolicyFlags;

/// Rack::MethodOverride: a POST is a PUT when `_method` (form body) or
/// `X-HTTP-Method-Override` says so; Rails has no POST route otherwise.
pub fn post_is_put(call: &Call, header: Option<&str>) -> bool {
    call.params
        .get("_method")
        .or(header)
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("put"))
}

pub fn method_override_header(req: &axum::extract::Request) -> Option<String> {
    req.headers()
        .get("x-http-method-override")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

/// EnrollmentState#recalculate_access for a new or changed state.
pub fn restricted_access(course: &canvas_db::enrollments_store::CourseRow, state: &str, kind: &str) -> bool {
    if !matches!(kind, "StudentEnrollment" | "ObserverEnrollment") {
        return false;
    }
    let settings = canvas_policy::facts::Settings::parse(course.settings.as_deref());
    match state {
        "pending_invited" | "pending_active" => settings.truthy("restrict_student_future_view"),
        "completed" => settings.truthy("restrict_student_past_view"),
        _ => false,
    }
}

/// The after_commit hook on new root UserAccountAssociation rows.
pub async fn sync_new_roots(call: &Call, uid: i64, gained: usize) -> Result<(), Fallback> {
    sync_new_roots_at(call.ctx.app.db.default_pool(), call.ctx.clock.now_naive(), uid, gained).await
}

/// [`sync_new_roots`] outside a request.
pub async fn sync_new_roots_at(pool: &canvas_db::PgPool, now: chrono::NaiveDateTime, uid: i64, gained: usize) -> Result<(), Fallback> {
    if gained == 0 {
        return Ok(());
    }
    // `update_root_account_ids_later` runs on the user's shard, which the
    // handler's id is relative to
    let (shard, uid) = match canvas_core::id::GlobalId(uid).shard() {
        0 => (canvas_db::default_shard_id(pool).await.map_err(Fallback::after_write)?, uid),
        shard => (shard, uid.rem_euclid(canvas_core::id::IDS_PER_SHARD)),
    };
    sync_new_roots_on(pool, now, uid, gained, shard).await
}

pub async fn sync_new_roots_on(
    pool: &canvas_db::PgPool,
    now: chrono::NaiveDateTime,
    uid: i64,
    gained: usize,
    shard: i64,
) -> Result<(), Fallback> {
    if gained > 0 && canvas_db::settings::get(pool, "sync_root_account_ids_on_user_records")
        .await.map_err(Fallback::after_write)?.is_none_or(|v| v == "true")
    {
        for _ in 0..gained {
            merge::enqueue_on_shard(pool, now, merge::root_ids_job(uid), 5, shard).await.map_err(Fallback::after_write)?;
        }
    }
    Ok(())
}

pub fn fmt_time(t: NaiveDateTime) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn opt_time(t: Option<NaiveDateTime>) -> Value {
    t.map_or(Value::Null, |dt| Value::String(fmt_time(dt)))
}

/// One request's policy facts, with flags loaded lazily via `PolicyFlags`.
pub struct Perm<'a> {
    pub facts: Facts,
    pub flags: PolicyFlags<'a>,
    pub env: Env<'a>,
    pub now: NaiveDateTime,
}

impl<'a> Perm<'a> {
    pub async fn load(call: &'a Call, scope: &GroupScope) -> Result<Perm<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        let mut scope = scope.clone();
        scope.accounts.extend([AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)]);
        Ok(Perm {
            facts: load_groups(pool, &scope).await?,
            flags: PolicyFlags::new(&app.flags),
            env: Env {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(call.ctx.domain_root_account.id),
                local: app.test_mode,
            },
            now: call.ctx.clock.now_naive(),
        })
    }

    pub async fn ask<T>(&mut self, mut ask: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        Ok(self
            .flags
            .settle(&self.env, |features| ask(&Policy::new(facts, features, now)))
            .await?)
    }

    pub async fn user_feature_enabled(&self, user_id: i64, flag: &str) -> Result<bool, Fallback> {
        let Some(target) = Target::load(&self.env, canvas_db::feature_flags::ContextRef::User(user_id)).await? else {
            return Ok(false);
        };
        Ok(self.env.feature_enabled(&target, flag).await?)
    }
}

/// Decode `users.preferences` YAML into mutable `(Yaml, Yaml)` pairs.
pub fn decode_prefs_hash(raw: Option<&str>) -> Result<Vec<(Yaml, Yaml)>, Fallback> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    match crate::api::raised::yaml(s)? {
        Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => Ok(entries),
        _ => Ok(vec![]),
    }
}

pub fn pref_hash_get<'a>(entries: &'a [(Yaml, Yaml)], key: &str) -> Option<&'a Yaml> {
    entries.iter().find_map(|(k, v)| match k {
        Yaml::Symbol(s) | Yaml::Str(s) if s == key => Some(v),
        _ => None,
    })
}

pub fn pref_hash_set(entries: &mut Vec<(Yaml, Yaml)>, key: &str, value: Yaml) {
    if let Some((_, v)) = entries
        .iter_mut()
        .find(|(k, _)| matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == key))
    {
        *v = value;
    } else {
        entries.push((Yaml::Symbol(key.to_string()), value));
    }
}

pub fn yaml_truthy(val: Option<&Yaml>) -> bool {
    !matches!(val, None | Some(Yaml::Nil) | Some(Yaml::Bool(false)))
}

/// `reject_student_view_student` on an HTML page: the 401 page with
/// `@unauthorized_message` and no `@context`.
pub async fn reject_student_view_page(
    req: &crate::page::Req,
    shell: &crate::page::Shell,
    headers: &axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let msg = crate::i18n::t(
        shell.locale.as_str(),
        "application.errors.student_view_unauthorized",
        "You cannot access this functionality in student view.",
        &[],
    );
    let res = crate::routes::groups_collab::pages::render_unauthorized_message(req, shell, headers, &msg).await?;
    Ok(crate::routes::auth::login_redirect::halted_before_cache_buster(res))
}

/// `require_password_session` refusing a session that logged in with a
/// remember-me token: `flash[:warning]`, `store_location`, `302 /login`.
pub fn password_session_redirect(
    req: &crate::page::Req,
    headers: &axum::http::HeaderMap,
    locale: &str,
) -> Result<Response, Fallback> {
    use crate::routes::auth::session_cookie::SessionHash;
    let key = &req.ctx.app.cookie_key;
    let now = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(key, headers, now, req.ctx.session_expire_after);
    let origin = req.base_url();
    // `store_location`: a GET stores its own fullpath
    let return_to = crate::routes::auth::session_cookie::clean_return_to(&req.fullpath, &origin);
    let msg = crate::i18n::t(
        locale,
        "application.warnings.please_log_in",
        "For security purposes, please enter your password to continue",
        &[],
    );
    set_return_to(&mut sess, return_to);
    sess.flash_keep_set("warning", &msg);
    let mut res = crate::redirect::found(&format!("{origin}/login"));
    res.headers_mut().append(axum::http::header::SET_COOKIE, sess.to_set_cookie(key, now));
    res.extensions_mut().insert(crate::page::FlashSwept);
    Ok(crate::routes::auth::login_redirect::halted_before_cache_buster(res))
}

/// `session[:return_to] = clean_return_to(uri)`: nil when it cleans to nothing.
pub fn set_return_to(sess: &mut crate::routes::auth::session_cookie::SessionHash, url: Option<String>) {
    use crate::routes::auth::session_cookie::SessionVal;
    match url {
        Some(u) => sess.set_str("return_to", &u),
        None => sess.set("return_to", SessionVal::Nil),
    }
}

/// Same `require_password_session` redirect for `Call`-based handlers.
/// `uri` is what `store_location` reads: the fullpath of a GET, else the
/// `Referer`.
pub fn password_session_redirect_call(
    call: &Call,
    headers: &axum::http::HeaderMap,
    uri: Option<&str>,
    locale: &str,
) -> Result<Response, Fallback> {
    use crate::routes::auth::session_cookie::SessionHash;
    let key = &call.ctx.app.cookie_key;
    let now = call.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(key, headers, now, call.ctx.session_expire_after);
    let origin = &call.origin;
    let return_to = uri.and_then(|u| crate::routes::auth::session_cookie::clean_return_to(u, origin));
    let msg = crate::i18n::t(
        locale,
        "application.warnings.please_log_in",
        "For security purposes, please enter your password to continue",
        &[],
    );
    set_return_to(&mut sess, return_to);
    sess.flash_keep_set("warning", &msg);
    let mut res = crate::redirect::found(&format!("{origin}/login"));
    res.headers_mut().append(axum::http::header::SET_COOKIE, sess.to_set_cookie(key, now));
    res.extensions_mut().insert(crate::page::FlashSwept);
    Ok(crate::routes::auth::login_redirect::halted_before_cache_buster(res))
}

/// `EmailAddressValidator.valid?` asks Mail 2.9 for an address with a
/// domain that renders back to exactly the supplied string. That excludes
/// display names and comments. Mail accepts UTF-8, consecutive dots and
/// quoted segments in either part, but no trailing dot in the domain.
pub fn email_address_valid(value: &str) -> bool {
    use std::sync::LazyLock;
    use regex::Regex;

    static ADDR: LazyLock<Regex> = LazyLock::new(|| {
        let atom = r"[a-zA-Z0-9!#$%&'*+/=?^_`{|}~\x80-\x{10ffff}-]";
        let space = r"(?:[ \t]|\r\n[ \t])";
        let quoted = r#"(?:[^\x00\t\n\r "\\]|\\[\x00-\x7f])"#;
        let word = format!(r#"(?:{atom}|"(?:{space}*{quoted})+{space}*")"#);
        // A whole quoted local part, unlike a quoted segment, may be empty.
        let local = format!(r#"(?:[.]*{word}(?:{word}|[.])*|"(?:{space}|{quoted})*")"#);
        let literal = r"\[(?:[^\x00\n\r\[\]\\]|\\[\x00-\x7f]|\r\n[ \t])*\]";
        let domain = format!(r"(?:(?:{word}|[.])*{word}|{literal}|{atom}+(?:{space}*[.]{space}*{atom}+)*)");
        Regex::new(&format!(r"\A{local}@{domain}\z")).expect("Mail address grammar")
    });
    // Mail decodes encoded words when returning the local part or domain.
    static ENCODED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)=\?[^?\s]+\?[bq]\?[^?]*\?=").expect("MIME encoded word")
    });
    ADDR.is_match(value) && !ENCODED.is_match(value)
}

/// Mail keeps a quoted local part and a bracketed domain literal intact;
/// `email_address_valid` already models that round trip.
pub fn mail_address_valid(value: &str) -> bool {
    email_address_valid(value)
}
