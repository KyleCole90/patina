//! `AuthenticationProvider::LDAP`'s connection tests and `bind_as`, on
//! `ldap_net`'s `Net::LDAP`.

use std::time::Duration;

use canvas_db::auth_rows::AuthProviderRow;

use super::ldap_net::{Encryption, ErrKind, Ldap, RubyErr};
use crate::api::Fallback;
use crate::ctx::Ctx;

/// One LDAP provider row with the account facts its methods read.
pub struct LdapProvider<'a> {
    pub row: &'a AuthProviderRow,
    /// `account.feature_enabled?(:verify_ldap_certs)`
    pub verify_ldap_certs: bool,
    /// `auth_decrypted_password`, or the decryption error.
    password: Result<Option<String>, RubyErr>,
    /// `Time.zone.now`, for `internal_ca_errors`.
    now: chrono::NaiveDateTime,
}

/// `errors.add(attribute, message)` pairs, in order.
pub type Errors = Vec<(&'static str, String)>;

impl<'a> LdapProvider<'a> {
    pub async fn load(ctx: &Ctx, row: &'a AuthProviderRow) -> Result<LdapProvider<'a>, Fallback> {
        Self::load_at(&ctx.app, ctx.clock, ctx.domain_root_account.id, row).await
    }

    pub(super) async fn load_at(
        app: &crate::AppState,
        clock: crate::ctx::Clock,
        root: i64,
        row: &'a AuthProviderRow,
    ) -> Result<LdapProvider<'a>, Fallback> {
        let verify_ldap_certs = account_feature_at(app, clock, root, row.account_id, "verify_ldap_certs").await?;
        let password = match (&row.auth_crypted_password, &row.auth_password_salt) {
            (Some(enc), Some(salt)) => {
                canvas_core::security::decrypt_password(enc, salt, "instructure_auth", &app.encryption_keys)
                    .map(Some)
                    .ok_or_else(|| RubyErr { kind: ErrKind::RuntimeError, message: "bad decrypt".into() })
            }
            _ => Ok(None),
        };
        Ok(LdapProvider { row, verify_ldap_certs, password, now: clock.now_naive() })
    }

    /// `auth_over_tls`: the column through `auth_over_tls_setting`.
    fn auth_over_tls(&self) -> Result<Option<&'static str>, RubyErr> {
        match self.row.auth_over_tls.as_deref() {
            None | Some("" | "false" | "f" | "0") => Ok(self.verify_ldap_certs.then_some("simple_tls")),
            Some("true" | "t" | "1" | "simple_tls") => Ok(Some("simple_tls")),
            Some("start_tls") => Ok(Some("start_tls")),
            // `raise ArgumentError("...")` calls a method that doesn't exist
            Some(_) => Err(RubyErr {
                kind: ErrKind::NoMethodError,
                message: "undefined method 'ArgumentError' for class AuthenticationProvider::LDAP".into(),
            }),
        }
    }

    /// `internal_ca_errors`
    fn internal_ca_errors(&self) -> (Vec<String>, Option<Vec<u8>>) {
        let Some(text) = self.row.internal_ca.as_deref().filter(|s| !s.is_empty()) else { return (vec![], None) };
        let der = match super::ldap_net::parse_certificate(text.as_bytes()) {
            Ok(d) => d,
            Err(e) => return (vec![format!("unable to parse certificate: {e}")], None),
        };
        let mut errors = Vec::new();
        let Some(f) = super::ldap_net::cert_fields(&der) else {
            return (vec!["unable to parse certificate: nested asn1 error".into()], None);
        };
        if !f.critical_ca {
            errors.push("certificate is not a CA".to_string());
        }
        let valid = matches!((f.not_before, f.not_after), (Some(a), Some(b)) if a <= self.now && self.now <= b);
        if !valid {
            errors.push("certificate is expired or not yet valid".to_string());
        }
        (errors, Some(der))
    }

    /// `ldap_connection`
    pub fn ldap_connection(&self) -> Result<Ldap, RubyErr> {
        let r = self.row;
        let required = self.verify_ldap_certs || r.verify_tls_cert_opt_in;
        let encryption = match self.auth_over_tls()? {
            None => None,
            Some(method) => {
                let mut internal_ca = None;
                if required && r.internal_ca.as_deref().is_some_and(|s| !s.trim().is_empty()) {
                    let (errors, der) = self.internal_ca_errors();
                    if !errors.is_empty() {
                        return Err(RubyErr { kind: ErrKind::RuntimeError, message: errors.join(", ") });
                    }
                    internal_ca = der;
                }
                let ssl_version = r.requested_authn_context.clone().filter(|s| !s.trim().is_empty());
                // with tls_options set, `auth_over_tls` is read again
                self.auth_over_tls()?;
                Some(Encryption { start_tls: method == "start_tls", verify: required, internal_ca, ssl_version })
            }
        };
        Ok(Ldap {
            host: r.auth_host.clone(),
            port: r.auth_port,
            base: r.auth_base.clone(),
            username: r.auth_username.clone(),
            password: self.password.clone()?,
            encryption,
        })
    }

    /// `ldap_filter(login)`
    pub fn ldap_filter(&self, login: &str) -> Result<String, RubyErr> {
        let Some(f) = self.row.auth_filter.as_deref() else {
            return Err(RubyErr { kind: ErrKind::NoMethodError, message: "undefined method 'gsub' for nil".into() });
        };
        Ok(f.replace("{{login}}", &super::ldap_net::sanitized_login(login)))
    }

    /// `test_ldap_bind`, with `Setting.get("test_ldap_bind_timeout", "60")`.
    pub async fn test_ldap_bind(&self, timeout: Option<String>) -> (bool, Errors) {
        let run = async {
            let conn = self.ldap_connection()?;
            conn.bind().await
        };
        match timed(timeout.as_deref().unwrap_or("60"), run).await {
            Timed::Done(Ok((true, _))) => (true, vec![]),
            Timed::Done(Ok((false, r))) => (false, vec![("ldap_bind_test", r.error_text())]),
            Timed::TimedOut => (false, vec![("ldap_bind_test", "Timeout when binding".into())]),
            Timed::Done(Err(e)) | Timed::Invalid(e) => {
                (false, vec![("ldap_bind_test", format!("Failed to bind with the following error: {}", e.message))])
            }
        }
    }

    /// `test_ldap_search`, with `Setting.get("test_ldap_search_timeout", "60")`.
    pub async fn test_ldap_search(&self, timeout: Option<String>) -> (bool, Errors) {
        let run = async {
            let conn = self.ldap_connection()?;
            let filter = self.ldap_filter("canvas_ldap_test_user")?;
            super::ldap_net::Filter::construct(&filter)?;
            conn.search_first().await
        };
        match timed(timeout.as_deref().unwrap_or("60"), run).await {
            Timed::Done(Ok(Ok(found))) => (found.is_some(), vec![]),
            Timed::Done(Ok(Err(r))) => (false, vec![("ldap_search_test", r.error_text())]),
            Timed::TimedOut => (false, vec![("ldap_bind_test", "Timeout when searching".into())]),
            Timed::Done(Err(e)) | Timed::Invalid(e) => {
                (false, vec![("ldap_search_test", format!("Search failed with the following error: {}", e.message))])
            }
        }
    }

    /// `test_ldap_login(username, password)`; errors other than
    /// `Net::LDAP::Error` propagate.
    pub async fn test_ldap_login(&self, username: &str, password: &str) -> Result<(bool, Errors), RubyErr> {
        let conn = self.ldap_connection()?;
        let filter = self.ldap_filter(username)?;
        match conn.bind_as(&filter, password).await {
            Ok(Some(_)) => Ok((true, vec![])),
            Ok(None) => Ok((false, vec![("ldap_login_test", "Authentication failed".into())])),
            Err(e) if e.is_net_ldap() => Ok((false, vec![("ldap_login_test", format!("Exception on login: {}", e.message))])),
            Err(e) => Err(e),
        }
    }

    /// The block `ldap_bind_result` runs inside `timeout_protection`.
    pub async fn bind_as_login(&self, unique_id: &str, password: &str) -> Result<Option<super::ldap_net::Entry>, RubyErr> {
        let conn = self.ldap_connection()?;
        let filter = self.ldap_filter(unique_id)?;
        conn.bind_as(&filter, password).await
    }
}

enum Timed<T> {
    Done(T),
    TimedOut,
    /// `Timeout.timeout` refused the duration.
    Invalid(RubyErr),
}

/// `Timeout.timeout(setting.to_i) { ... }`: 0 runs without a deadline.
async fn timed<T>(setting: &str, f: impl std::future::Future<Output = T>) -> Timed<T> {
    let secs = crate::api::paginate::ruby_to_i(setting);
    if secs < 0 {
        return Timed::Invalid(RubyErr { kind: ErrKind::ArgumentError, message: "Timeout sec must be a non-negative number".into() });
    }
    if secs == 0 {
        return Timed::Done(f.await);
    }
    match tokio::time::timeout(Duration::from_secs(secs as u64), f).await {
        Ok(v) => Timed::Done(v),
        Err(_) => Timed::TimedOut,
    }
}

/// `account.feature_enabled?(flag)` for the provider's account.
pub async fn account_feature(ctx: &Ctx, account_id: i64, flag: &str) -> Result<bool, Fallback> {
    account_feature_at(&ctx.app, ctx.clock, ctx.domain_root_account.id, account_id, flag).await
}

async fn account_feature_at(
    app: &crate::AppState, clock: crate::ctx::Clock, root: i64, account_id: i64, flag: &str,
) -> Result<bool, Fallback> {
    let pool = app.db.default_pool();
    let site_admin = crate::site_admin::id_at(app, clock.now_naive()).await?;
    let env = canvas_flags::Env {
        pool,
        registry: &app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(root),
        local: app.test_mode,
    };
    let target = canvas_flags::Target::account(&env, account_id).await?;
    Ok(env.feature_enabled(&target, flag).await?)
}
