//! The part of `routes::lti` other areas use; the rest is in
//! rust/crates/web-lti/src/routes/lti.rs.

pub mod advantage;
pub mod asset_processor;
pub mod authorize;
pub use asset_processor::{
    after_notify,
    EntrySave as AssetProcessorEntrySave, Notifier, delivery_precheck as asset_processor_delivery_precheck,
    notify_submission as notify_asset_processors,
    notify_submission_ctx as notify_asset_processors_ctx, notify_entry_ctx as notify_asset_processors_of_entry_ctx,
    entry_precheck_ctx as asset_processor_entry_precheck, bulk_resubmit as asset_processor_bulk_resubmit,
    bulk_resubmit_discussions as asset_processor_bulk_resubmit_discussions,
};
pub use authorize::dev_key_test_cluster_blocked;
pub use authorize::origin_from_url;
pub mod deep_linking_response;
pub mod crypto;
pub mod context_controls;
pub mod deployment_writes;
pub mod reg_services;
pub mod registrations;
pub mod schema;
pub mod service_gates;
pub mod external_tools;
pub mod ims_services;
pub mod launches;
pub use launches::user_opaque_identifier;
pub mod lti_api;
pub mod lti_apps;
pub mod notice_handlers;
pub use external_tools::serialize_tools;
pub use launches::public_jwk_validation_errors;
pub use schema::receiver as json_receiver;
pub use tool_configurations_api::canvas_configuration_for;
pub use launches::{AssignmentLaunchArgs, TagFrame, TagLaunch, assignment_launch, assignment_launch_borderless, eula_launch_urls, new_quiz_fields, tag_launch};
pub use lti_apps::{context_control_paths, lti1_launch_definition};
pub mod settings;
pub mod tool_configurations_api;
pub mod tool_finder;
use axum::response::Response;
use canvas_core::id::GlobalId;
use canvas_db::PgPool;
use canvas_db::lti_rows::{self as db, AccountRow, CourseRow, GroupRow};
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::Policy;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope, load};
use crate::api::{ApiError, Call, Fallback};
use crate::policy_flags::PolicyFlags;

pub type Outcome = Result<Response, Fallback>;

pub enum ContextKind {
    Course(CourseRow),
    Account(AccountRow),
}

impl ContextKind {
    pub fn db_type(&self) -> &'static str {
        match self {
            ContextKind::Course(_) => "Course",
            ContextKind::Account(_) => "Account",
        }
    }

    pub fn url_segment(&self) -> &'static str {
        match self {
            ContextKind::Course(_) => "courses",
            ContextKind::Account(_) => "accounts",
        }
    }

    pub fn id(&self) -> i64 {
        match self {
            ContextKind::Course(c) => c.id,
            ContextKind::Account(a) => a.id,
        }
    }

    pub fn account_id(&self) -> i64 {
        match self {
            ContextKind::Course(c) => c.account_id,
            ContextKind::Account(a) => a.id,
        }
    }

    pub fn root_account_id(&self) -> i64 {
        match self {
            ContextKind::Course(c) => c.root_account_id,
            ContextKind::Account(a) => a.resolved_root_id(),
        }
    }
}

/// `Lti::InstallTemplateRegistrationService` for a developer key binding
/// (`bind_inherited_lti_key`): `(call, account, template registration,
/// binding state)`, `Err` the response Rails renders. web-lti owns the
/// service and sets this; web-accounts owns the binding route.
pub type InstallTemplateFn = for<'a> fn(
    &'a Call,
    i64,
    i64,
    &'a str,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Result<(), Response>, Fallback>> + Send + 'a>>;
pub static INSTALL_TEMPLATE: std::sync::OnceLock<InstallTemplateFn> = std::sync::OnceLock::new();

pub struct Env<'a> {
    pub call: &'a Call,
    pub pool: &'a PgPool,
    pub site_admin: i64,
    pub shard: i64,
}

/// `DeveloperKey#destroy_associated_records!` invokes the same registration
/// callbacks as a DELETE through the registration API.
pub async fn destroy_key_registration(call: &Call, account: i64, registration: i64) -> Result<Option<axum::response::Response>, Fallback> {
    let env = Env::new(call).await?;
    let acc = canvas_db::lti_rows::find_account(env.pool, account).await?.ok_or(Fallback::NOT_FOUND)?;
    let reg = canvas_db::lti_reg_rows::registration_full_any_state(env.pool, registration).await?.ok_or(Fallback::NOT_FOUND)?;
    Ok(reg_services::destroy_registration(&env, &acc, &reg).await?.err().map(|invalid| invalid.render(call)))
}

impl<'a> Env<'a> {
    pub async fn new(call: &'a Call) -> Result<Env<'a>, Fallback> {
        Self::acting_as(call).await
    }

    /// For actions that only read as `@current_user` (the masqueraded user)
    /// and never look at the real user.
    pub async fn acting_as(call: &'a Call) -> Result<Env<'a>, Fallback> {
        let pool = call.ctx.app.db.default_pool();
        // `Account.site_admin` creates the account when it is missing
        // (`get_special_account`; not in production)
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        let shard = canvas_db::default_shard_id(pool).await?;
        Ok(Env { call, pool, site_admin, shard })
    }

    pub fn user_id(&self) -> Option<i64> {
        self.call.ctx.login.as_ref().map(|l| l.user.id)
    }

    pub fn unauthorized_error(&self) -> ApiError {
        if self.user_id().is_some() {
            ApiError::Unauthorized
        } else {
            ApiError::Unauthenticated
        }
    }

    pub fn render(&self, e: ApiError) -> Outcome {
        let no_store = matches!(e, ApiError::Unauthenticated);
        let res = self.call.error(e);
        Ok(if no_store {
            ims_services::with_no_store(res)
        } else {
            res
        })
    }

    pub fn local_id(&self, raw: &str) -> Result<i64, Fallback> {
        let Some(id) = crate::api::find::find_id(raw)?.map(GlobalId) else {
            return Ok(crate::api::find::NO_ROW);
        };
        if id.shard() != 0 && id.shard() != self.shard {
            return Ok(id.0);
        }
        Ok(id.local())
    }

    pub async fn course_id(&self, raw: &str) -> Result<i64, Fallback> {
        Ok(crate::api::find::course_id(self.call, raw).await?.unwrap_or(crate::api::find::NO_ROW))
    }

    pub async fn find_account(&self, raw: &str) -> Result<Option<AccountRow>, Fallback> {
        let Some(id) = crate::api::find::account_id(&self.call.ctx, raw).await? else { return Ok(None) };
        Ok(db::find_account(self.pool, id)
            .await?
            .filter(|a| a.workflow_state != "deleted"))
    }

    pub fn flag_env(&self) -> FlagEnv<'_> {
        FlagEnv {
            pool: self.pool,
            registry: &self.call.ctx.app.flags,
            site_admin_id: Some(self.site_admin),
            domain_root_account_id: Some(self.call.ctx.domain_root_account.id),
            local: self.call.ctx.app.test_mode,
        }
    }

    pub async fn site_admin_flag(&self, flag: &str) -> Result<bool, Fallback> {
        let env = self.flag_env();
        let target = Target::account(&env, self.site_admin).await?;
        Ok(env.feature_enabled(&target, flag).await?)
    }

    pub async fn account_flag(&self, account_id: i64, flag: &str) -> Result<bool, Fallback> {
        let env = self.flag_env();
        let target = Target::account(&env, account_id).await?;
        Ok(env.feature_enabled(&target, flag).await?)
    }

    pub async fn course_flag(&self, course_id: i64, flag: &str) -> Result<bool, Fallback> {
        let env = self.flag_env();
        let Some(target) = Target::load(
            &env,
            canvas_db::feature_flags::ContextRef::Course(course_id),
        )
        .await?
        else {
            return Ok(false);
        };
        Ok(env.feature_enabled(&target, flag).await?)
    }

    pub async fn grants_account(&self, account_id: i64, right: &'static str) -> Result<bool, Fallback> {
        let uid = self.user_id().map(UserId);
        let scope = Scope {
            users: uid.into_iter().collect(),
            accounts: vec![AccountId(account_id), AccountId(self.site_admin)],
            courses: vec![],
        };
        let facts = load(self.pool, &scope).await?;
        let target = facts
            .accounts
            .get(&AccountId(account_id))
            .ok_or(Fallback::NOT_FOUND)?;
        let env = self.flag_env();
        let now = self.call.ctx.clock.now_naive();
        let granted = PolicyFlags::new(&self.call.ctx.app.flags)
            .settle(&env, |flags| Policy::new(&facts, flags, now).grants(target, uid, right))
            .await?;
        Ok(granted)
    }

    pub async fn grants_course(&self, course_id: i64, right: &str) -> Result<bool, Fallback> {
        let uid = self.user_id().map(UserId);
        let scope = Scope {
            users: uid.into_iter().collect(),
            accounts: vec![AccountId(self.site_admin)],
            courses: vec![CourseId(course_id)],
        };
        let facts = load(self.pool, &scope).await?;
        let target = facts
            .courses
            .get(&CourseId(course_id))
            .ok_or(Fallback::NOT_FOUND)?;
        let env = self.flag_env();
        let now = self.call.ctx.clock.now_naive();
        let granted = PolicyFlags::new(&self.call.ctx.app.flags)
            .settle(&env, |flags| Policy::new(&facts, flags, now).grants(target, uid, right))
            .await?;
        Ok(granted)
    }

    pub async fn grants_context(&self, ctx: &ContextKind, right: &'static str) -> Result<bool, Fallback> {
        match ctx {
            ContextKind::Course(c) => self.grants_course(c.id, right).await,
            ContextKind::Account(a) => self.grants_account(a.id, right).await,
        }
    }

    pub async fn grants_group(&self, g: &GroupRow) -> Result<bool, Fallback> {
        let Some(uid) = self.user_id() else {
            return Ok(false);
        };
        if db::is_group_member(self.pool, g.id, uid).await? {
            return Ok(true);
        }
        match g.context_type.as_str() {
            "Course" => self.grants_course(g.context_id, "read").await,
            "Account" => self.grants_account(g.context_id, "read").await,
            _ => Ok(false),
        }
    }

    /// `Lti::V1p1::Asset.opaque_identifier_for(context)` for Course or Account.
    pub async fn opaque_id_for_context(
        &self,
        context_type: &str,
        context_id: i64,
    ) -> Result<String, Fallback> {
        let key = self
            .call
            .ctx
            .app
            .encryption_keys.current();
        let global_id = canvas_db::shards::global_id(self.shard, context_id);
        let now = self.call.ctx.clock.now_naive();
        match context_type {
            "Course" => {
                if let Some(c) = db::find_course(self.pool, context_id).await? {
                    if let Some(id) = c.lti_context_id {
                        return Ok(id);
                    }
                    let computed = crypto::hmac_sha1_hex(&format!("course_{global_id}"), key);
                    db::set_course_lti_context_id(self.pool, context_id, &computed, now).await?;
                    return Ok(computed);
                }
            }
            "Account" => {
                if let Some(a) = db::find_account(self.pool, context_id).await? {
                    if let Some(id) = a.lti_context_id {
                        return Ok(id);
                    }
                    let computed = account_opaque_id(global_id, key);
                    db::set_account_lti_context_id(self.pool, context_id, &computed, now).await?;
                    return Ok(computed);
                }
            }
            _ => {}
        }
        Ok(crypto::hmac_sha1_hex(
            &format!("{}_{global_id}", context_type.to_lowercase()),
            key,
        ))
    }
}

/// `Lti::V1p1::Asset.opaque_identifier_for` before the lazy account save.
pub fn account_opaque_id(global_id: i64, key: &str) -> String {
    crypto::hmac_sha1_hex(&format!("account_{global_id}"), key)
}
