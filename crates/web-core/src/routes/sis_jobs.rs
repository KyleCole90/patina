//! The part of `routes::sis_jobs` other areas use; the rest is in
//! rust/crates/web-accounts/src/routes/sis_jobs.rs.

pub mod sis_imports;
use axum::response::Response;
use canvas_flags::Env;
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Facts;
use canvas_policy::ids::{AccountId, UserId};
use chrono::NaiveDateTime;
use serde_json::Value;
use crate::api::{ApiError, Call, Fallback};
use crate::policy_flags::PolicyFlags;

/// One request's policy facts, with flags settled on demand.
pub struct Perm<'a> {
    pub facts: Facts,
    pub site_admin: i64,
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
            site_admin,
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
        Ok(self.flags.settle(&self.env, |features| ask(&Policy::new(facts, features, now))).await?)
    }
}

/// `require_user`, a before_action: its refusal halts the chain.
pub fn require_user(call: &Call) -> Result<Option<Response>, Fallback> {
    match &call.ctx.login {
        None => Ok(Some(crate::session_sync::Filters::Halted.mark(call.error(ApiError::Unauthenticated)))),
        Some(l) if l.pseudonym.is_none() => Err(Fallback::LOGIN_REQUIRED),
        Some(_) => Ok(None),
    }
}

/// `require_site_admin_with_permission(permission)` for JSON endpoints.
pub async fn require_site_admin_permission(call: &Call, permission: &'static str) -> Result<Option<Response>, Fallback> {
    if let Some(res) = require_user(call)? {
        return Ok(Some(res));
    }
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        ..Default::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    let sa = perm.site_admin;
    let allowed = perm
        .ask(|p| p.grants(p.account(AccountId(sa)), me.map(UserId), permission))
        .await?;
    if !allowed {
        // `require_site_admin_with_permission` calls `render_json_unauthorized`
        // (no `set_no_cache_headers`, unlike `render_unauthorized_action`).
        return Ok(Some(crate::session_sync::Filters::Halted.mark(call.error(ApiError::Json(
            axum::http::StatusCode::FORBIDDEN,
            serde_json::json!({
                "status": "unauthorized",
                "errors": [{"message": "user not authorized to perform that action"}]
            }),
        )))));
    }
    Ok(None)
}

pub fn strip_json(raw: &str) -> &str {
    raw.strip_suffix(".json").unwrap_or(raw)
}

pub fn iso8601(t: NaiveDateTime) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn iso8601_opt(t: Option<NaiveDateTime>) -> Value {
    t.map_or(Value::Null, |dt| Value::String(iso8601(dt)))
}
