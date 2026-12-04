//! Routes owned by the `accounts` route group (`rust/docs/route-groups.md`):
//! `accounts`, `sub_accounts`, `admins`, `role_overrides`, `permissions_help`,
//! `account_notifications`, `account_reports`, `brand_configs`,
//! `shared_brand_configs`, `csp_settings`, `alerts`, `services_api`.
//!
//! Paths owned by other groups (e.g., `profile.rs`'s `GET /account_notifications`)
//! are not re-registered here. For `/api/v1/accounts/{account_id}/courses(.json)`,
//! `courses.rs` already registers `POST`/`PUT` with `ported(...)`, so we attach
//! `GET` without `.fallback(...)` to avoid an axum route-merge panic.

mod accounts_api;
mod accounts_extra;
pub(crate) mod admins;
mod alerts;
mod apps_page;
mod brand_configs;
mod courses_api;
mod csp;
mod learn_platform;
mod notifications;
pub(crate) use notifications::notifications_for_user_and_account;
pub(crate) mod pages;
pub(crate) mod reports_misc;
mod rate_limiting;
mod roles;
pub(crate) mod settings_data;
mod settings_page;
mod web_update;

use axum::Router;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{delete, get, post, put};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use canvas_core::id::GlobalId;
use canvas_db::accounts_rows::{self as adb, AccountRow};
use canvas_flags::Env;
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Facts;
use canvas_policy::ids::{AccountId, UserId};
use canvas_serializers::{Rows, View};
use serde_json::{Map, Value, json};

use super::ported;
use crate::AppState;
use crate::api::{ApiError, Call, Fallback, Page, Param, Params};
use crate::page::english_only;
use crate::policy_flags::PolicyFlags;

pub fn routes() -> Router<AppState> {
    Router::new()
        // ---- Accounts API: courses_api (GET only; POST/PUT + fallback owned by courses.rs) ----
        .route("/api/v1/accounts/{account_id}/courses", get(courses_api::index))
        .route("/api/v1/accounts/{account_id}/courses.json", get(courses_api::index))
        // ---- Accounts API ----
        .route("/api/v1/accounts", ported(get(accounts_api::index)))
        .route("/api/v1/course_creation_accounts", ported(get(accounts_extra::course_creation_accounts)))
        .route("/api/v1/course_creation_accounts.json", ported(get(accounts_extra::course_creation_accounts)))
        .route("/api/v1/accounts/{account_id}/help_links", ported(get(accounts_extra::help_links)))
        .route("/api/v1/accounts/{account_id}/help_links.json", ported(get(accounts_extra::help_links)))
        .route("/api/v1/accounts/{account_id}/quiz_ip_filters", ported(get(accounts_extra::quiz_ip_filters)))
        .route("/api/v1/accounts/{account_id}/quiz_ip_filters.json", ported(get(accounts_extra::quiz_ip_filters)))
        .route("/api/v1/accounts/{account_id}/terms_of_service", ported(get(accounts_extra::terms_of_service)))
        .route("/api/v1/accounts/{account_id}/terms_of_service.json", ported(get(accounts_extra::terms_of_service)))
        // DELETE on /api/v1/accounts/{account_id}/users (GET/POST + fallback owned by users.rs)
        .route("/api/v1/accounts/{account_id}/users", delete(accounts_extra::remove_users))
        .route("/api/v1/accounts/{account_id}/users/bulk_update", ported(put(accounts_extra::update_users)))
        .route("/api/v1/accounts/{account_id}/users/{user_id}/restore", ported(put(accounts_extra::restore_user)))
        .route("/acceptable_use_policy", ported(get(accounts_extra::acceptable_use_policy_web)))
        .route("/acceptable_use_policy.json", ported(get(accounts_extra::acceptable_use_policy_web)))
        .route("/accounts", ported(get(accounts_extra::accounts_index)))
        .route("/accounts.json", ported(get(accounts_extra::accounts_index)))
        .route("/accounts/{account_id}/courses/{id}", ported(get(accounts_extra::courses_redirect)))
        .route("/accounts/{account_id}/search", ported(get(pages::show)))
        .route("/accounts/{account_id}/search/{tab}", ported(get(accounts_extra::search_tab)))
        .route("/accounts/{account_id}/eportfolio_moderation", ported(get(accounts_extra::eportfolio_moderation)))
        .route("/accounts/{account_id}/reports", ported(get(accounts_extra::reports)))
        .route("/accounts/{account_id}/turnitin_confirmation", ported(get(accounts_extra::turnitin_confirmation)))
        .route("/accounts/{account_id}/statistics/over_time/{attribute}", ported(get(accounts_extra::statistics_graph)))
        // DELETE on /accounts/{account_id}/users/{id} (GET + fallback owned by users.rs)
        .route("/accounts/{account_id}/users/{id}", delete(reports_misc::remove_user_web))
        .route("/accounts/{account_id}/users/{id}/delete", ported(get(accounts_extra::confirm_delete_user)))
        .route("/api/v1/accounts.json", ported(get(accounts_api::index)))
        .route("/api/v1/horizon_accounts", ported(get(accounts_api::horizon_accounts)))
        .route("/api/v1/horizon_accounts.json", ported(get(accounts_api::horizon_accounts)))
        .route("/api/v1/manageable_accounts", ported(get(accounts_api::manageable_accounts)))
        .route("/api/v1/manageable_accounts.json", ported(get(accounts_api::manageable_accounts)))
        .route("/api/v1/course_accounts", ported(get(accounts_api::course_accounts)))
        .route("/api/v1/course_accounts.json", ported(get(accounts_api::course_accounts)))
        .route(
            "/api/v1/manually_created_courses_account",
            ported(get(accounts_api::manually_created_courses_account)),
        )
        .route(
            "/api/v1/manually_created_courses_account.json",
            ported(get(accounts_api::manually_created_courses_account)),
        )
        .route("/api/v1/acceptable_use_policy", ported(get(accounts_api::acceptable_use_policy)))
        .route(
            "/api/v1/acceptable_use_policy.json",
            ported(get(accounts_api::acceptable_use_policy)),
        )
        .route("/api/v1/settings/environment", ported(get(accounts_api::environment)))
        .route("/api/v1/settings/environment.json", ported(get(accounts_api::environment)))
        .route(
            "/api/v1/accounts/{id}",
            ported(get(accounts_api::show).put(accounts_api::update)),
        )
        .route(
            "/api/v1/accounts/{account_id}/settings",
            ported(get(accounts_api::show_settings)),
        )
        .route(
            "/api/v1/accounts/{account_id}/settings.json",
            ported(get(accounts_api::show_settings)),
        )
        .route(
            "/api/v1/accounts/{account_id}/permissions",
            ported(get(accounts_api::permissions)),
        )
        .route(
            "/api/v1/accounts/{account_id}/permissions.json",
            ported(get(accounts_api::permissions)),
        )
        .route(
            "/api/v1/accounts/{account_id}/sub_accounts",
            ported(get(accounts_api::sub_accounts).post(accounts_api::create_sub_account)),
        )
        .route(
            "/api/v1/accounts/{account_id}/sub_accounts.json",
            ported(get(accounts_api::sub_accounts).post(accounts_api::create_sub_account)),
        )
        .route(
            "/api/v1/accounts/{account_id}/sub_accounts/{id}",
            ported(delete(accounts_api::destroy_sub_account)),
        )
        .route(
            "/accounts/{account_id}/sub_accounts",
            ported(get(pages::sub_accounts).post(accounts_api::create_sub_account_web)),
        )
        .route(
            "/accounts/{account_id}/sub_accounts/{id}",
            ported(delete(accounts_api::destroy_sub_account_web)),
        )
        // ---- Admins API & account_users ----
        .route(
            "/api/v1/accounts/{account_id}/admins",
            ported(get(admins::index).post(admins::create)),
        )
        .route(
            "/api/v1/accounts/{account_id}/admins.json",
            ported(get(admins::index).post(admins::create)),
        )
        .route(
            "/api/v1/accounts/{account_id}/admins/self",
            ported(get(admins::self_roles)),
        )
        .route(
            "/api/v1/accounts/{account_id}/admins/self.json",
            ported(get(admins::self_roles)),
        )
        .route(
            "/api/v1/accounts/{account_id}/admins/{user_id}",
            ported(delete(admins::destroy)),
        )
        .route("/accounts/{account_id}/account_users", ported(post(admins::web_add_account_user)))
        .route(
            "/accounts/{account_id}/account_users/{id}",
            ported(post(admins::post_account_user).delete(admins::remove_account_user)),
        )
        // ---- Roles & Role Overrides API ----
        .route(
            "/api/v1/accounts/{account_id}/roles",
            ported(get(roles::api_index).post(roles::add_role)),
        )
        .route(
            "/api/v1/accounts/{account_id}/roles.json",
            ported(get(roles::api_index).post(roles::add_role)),
        )
        .route(
            "/api/v1/accounts/{account_id}/roles/permissions",
            ported(get(roles::manageable_permissions)),
        )
        .route(
            "/api/v1/accounts/{account_id}/roles/permissions.json",
            ported(get(roles::manageable_permissions)),
        )
        .route(
            "/api/v1/accounts/{account_id}/roles/{id}",
            ported(get(roles::show).put(roles::update).delete(roles::remove_role)),
        )
        .route(
            "/api/v1/accounts/{account_id}/roles/{id}/activate",
            ported(post(roles::activate_role)),
        )
        .route(
            "/api/v1/accounts/{account_id}/roles/{id}/activate.json",
            ported(post(roles::activate_role)),
        )
        // ---- Permissions Help API ----
        .route(
            "/api/v1/permissions/{context_type}/{permission}/help",
            ported(get(roles::permissions_help)),
        )
        .route(
            "/api/v1/permissions/{context_type}/{permission}/help.json",
            ported(get(roles::permissions_help)),
        )
        .route(
            "/api/v1/permissions/groups",
            ported(get(roles::permissions_groups)),
        )
        .route(
            "/api/v1/permissions/groups.json",
            ported(get(roles::permissions_groups)),
        )
        // ---- Account Notifications API ----
        .route(
            "/api/v1/accounts/{account_id}/account_notifications",
            ported(get(notifications::user_index).post(notifications::create)),
        )
        .route(
            "/api/v1/accounts/{account_id}/account_notifications.json",
            ported(get(notifications::user_index).post(notifications::create)),
        )
        .route(
            "/api/v1/accounts/{account_id}/users/{user_id}/account_notifications",
            ported(get(notifications::user_index_deprecated)),
        )
        .route(
            "/api/v1/accounts/{account_id}/users/{user_id}/account_notifications.json",
            ported(get(notifications::user_index_deprecated)),
        )
        .route(
            "/api/v1/accounts/{account_id}/account_notifications/{id}",
            ported(
                get(notifications::show)
                    .put(notifications::update)
                    .delete(notifications::user_close_notification),
            ),
        )
        .route(
            "/api/v1/accounts/{account_id}/users/{user_id}/account_notifications/{id}",
            ported(
                get(notifications::show_deprecated)
                    .delete(notifications::user_close_notification_deprecated),
            ),
        )
        // ---- CSP Settings API ----
        .route(
            "/api/v1/accounts/{account_id}/csp_settings",
            ported(get(csp::get_account_csp).put(csp::set_account_csp)),
        )
        .route(
            "/api/v1/accounts/{account_id}/csp_settings.json",
            ported(get(csp::get_account_csp).put(csp::set_account_csp)),
        )
        .route(
            "/api/v1/courses/{course_id}/csp_settings",
            ported(get(csp::get_course_csp).put(csp::set_course_csp)),
        )
        .route(
            "/api/v1/courses/{course_id}/csp_settings.json",
            ported(get(csp::get_course_csp).put(csp::set_course_csp)),
        )
        .route(
            "/api/v1/accounts/{account_id}/csp_settings/lock",
            ported(put(csp::set_account_csp_lock)),
        )
        .route(
            "/api/v1/accounts/{account_id}/csp_settings/lock.json",
            ported(put(csp::set_account_csp_lock)),
        )
        .route(
            "/api/v1/accounts/{account_id}/csp_settings/domains",
            ported(post(csp::add_domain).delete(csp::remove_domain)),
        )
        .route(
            "/api/v1/accounts/{account_id}/csp_settings/domains.json",
            ported(post(csp::add_domain).delete(csp::remove_domain)),
        )
        .route(
            "/api/v1/accounts/{account_id}/csp_settings/domains/batch_create",
            ported(post(csp::add_multiple_domains)),
        )
        .route(
            "/api/v1/accounts/{account_id}/csp_settings/domains/batch_create.json",
            ported(post(csp::add_multiple_domains)),
        )
        // ---- Account Reports API ----
        .route(
            "/api/v1/accounts/{account_id}/learn_platform/products_categories",
            ported(get(learn_platform::products_categories)),
        )
        .route("/api/v1/accounts/{account_id}/learn_platform/filters", ported(get(learn_platform::filters)))
        .route("/accounts/{account_id}/apps", ported(get(apps_page::index)))
        .route("/accounts/{account_id}/apps/{*path}", ported(get(apps_page::index_path)))
        .route(
            "/api/v1/accounts/{account_id}/reports",
            ported(get(reports_misc::available_reports)),
        )
        .route(
            "/api/v1/accounts/{account_id}/reports.json",
            ported(get(reports_misc::available_reports)),
        )
        .route(
            "/api/v1/accounts/{account_id}/reports/{report}",
            ported(get(reports_misc::reports_index).post(reports_misc::reports_create)),
        )
        .route(
            "/api/v1/accounts/{account_id}/reports/{report}/{id}",
            ported(get(reports_misc::reports_show).delete(reports_misc::reports_destroy)),
        )
        .route(
            "/api/v1/accounts/{account_id}/reports/{report}/{id}/abort",
            ported(put(reports_misc::reports_abort)),
        )
        .route(
            "/api/v1/accounts/{account_id}/reports/{report}/{id}/abort.json",
            ported(put(reports_misc::reports_abort)),
        )
        // ---- Shared Brand Configs API ----
        .route(
            "/api/v1/accounts/{account_id}/shared_brand_configs",
            ported(post(reports_misc::shared_brand_config_create)),
        )
        .route(
            "/api/v1/accounts/{account_id}/shared_brand_configs.json",
            ported(post(reports_misc::shared_brand_config_create)),
        )
        .route(
            "/api/v1/accounts/{account_id}/shared_brand_configs/{id}",
            ported(put(reports_misc::shared_brand_config_update)),
        )
        .route(
            "/api/v1/shared_brand_configs/{id}",
            ported(delete(reports_misc::shared_brand_config_destroy)),
        )
        // ---- Services API ----
        .route(
            "/api/v1/services/kaltura",
            ported(get(reports_misc::show_kaltura_config)),
        )
        .route(
            "/api/v1/services/kaltura.json",
            ported(get(reports_misc::show_kaltura_config)),
        )
        // ---- Accounts#remove_user API ----
        .route(
            "/api/v1/accounts/{account_id}/users/{user_id}",
            ported(delete(reports_misc::remove_user)),
        )
        // ---- HTML Pages supported by AccountShell ----
        .route(
            "/accounts/{account_id}",
            ported(
                get(pages::show)
                    .put(web_update::update)
                    .patch(web_update::update)
                    .post(web_update::post_update),
            ),
        )
        .route("/accounts/{account_id}/", ported(get(pages::show)))
        .route("/accounts/{account_id}/settings", ported(get(settings_page::settings)))
        // POST + fallback on `/accounts/{account_id}/users` is owned by `users.rs`
        .route("/accounts/{account_id}/users", get(pages::users))
        .route(
            "/accounts/{account_id}/permissions",
            ported(get(pages::permissions).post(roles::web_create)),
        )
        .route(
            "/accounts/{account_id}/permissions/add_role",
            ported(post(roles::web_add_role)),
        )
        .route(
            "/accounts/{account_id}/permissions/remove_role",
            ported(delete(roles::web_remove_role)),
        )
        .route(
            "/accounts/{account_id}/role_overrides",
            ported(get(pages::permissions).post(roles::web_create)),
        )
        .route(
            "/accounts/{account_id}/role_overrides/add_role",
            ported(post(roles::web_add_role)),
        )
        .route(
            "/accounts/{account_id}/role_overrides/remove_role",
            ported(delete(roles::web_remove_role)),
        )
        .route(
            "/api/v1/accounts/{account_id}/permissions/{permission}",
            ported(get(roles::check_account_permission)),
        )
        // ---- RateLimitingSettingsController ----
        .route(
            "/accounts/{account_id}/rate_limiting",
            ported(get(rate_limiting::index)),
        )
        .route(
            "/accounts/{account_id}/rate_limiting_settings",
            ported(get(rate_limiting::index).post(rate_limiting::create)),
        )
        .route(
            "/accounts/{account_id}/rate_limiting_settings.json",
            ported(get(rate_limiting::index).post(rate_limiting::create)),
        )
        .route(
            "/accounts/{account_id}/rate_limiting_settings/{id}",
            ported(
                get(rate_limiting::show)
                    .put(rate_limiting::update)
                    .patch(rate_limiting::update)
                    .delete(rate_limiting::destroy),
            ),
        )
        .route("/accounts/{account_id}/avatars", ported(get(pages::avatars)))
        .route("/accounts/{account_id}/statistics", ported(get(pages::statistics)))
        .route("/accounts/{account_id}/sis_import", ported(get(pages::sis_import)))
        .route("/accounts/{account_id}/theme_editor", ported(get(pages::theme_editor)))
        .route("/accounts/{account_id}/theme-preview", ported(get(brand_configs::show)))
        .route("/accounts/{account_id}/theme-preview/", ported(get(brand_configs::show)))
        .route(
            "/accounts/{account_id}/brand_configs",
            ported(get(brand_configs::index).post(brand_configs::create).delete(brand_configs::destroy)),
        )
        .route(
            "/accounts/{account_id}/brand_configs/save_to_user_session",
            ported(post(brand_configs::save_to_user_session)),
        )
        .route(
            "/accounts/{account_id}/brand_configs/save_to_account",
            ported(post(brand_configs::save_to_account)),
        )
        .route("/accounts/{account_id}/reports_tab", ported(get(pages::reports_tab)))
        .route(
            "/accounts/{account_id}/admin_tools",
            ported(get(pages::admin_tools)),
        )
        .route(
            "/accounts/{account_id}/calendar_settings",
            ported(get(pages::account_calendar_settings)),
        )
        // ---- AlertsController (`accounts` & `courses`) ----
        .route(
            "/accounts/{account_id}/alerts",
            ported(post(alerts::account_create)),
        )
        .route(
            "/accounts/{account_id}/alerts.json",
            ported(post(alerts::account_create)),
        )
        .route(
            "/accounts/{account_id}/alerts/{id}",
            ported(
                put(alerts::account_update)
                    .patch(alerts::account_update)
                    .delete(alerts::account_destroy),
            ),
        )
        .route(
            "/courses/{course_id}/alerts",
            ported(post(alerts::course_create)),
        )
        .route(
            "/courses/{course_id}/alerts.json",
            ported(post(alerts::course_create)),
        )
        .route(
            "/courses/{course_id}/alerts/{id}",
            ported(
                put(alerts::course_update)
                    .patch(alerts::course_update)
                    .delete(alerts::course_destroy),
            ),
        )
        // ---- Web AccountNotificationsController ----
        .route(
            "/accounts/{account_id}/account_notifications",
            ported(post(notifications::web_create)),
        )
        .route(
            "/accounts/{account_id}/account_notifications.json",
            ported(post(notifications::web_create)),
        )
        .route(
            "/accounts/{account_id}/account_notifications/{id}",
            ported(
                post(notifications::web_post_member)
                    .put(notifications::web_update)
                    .patch(notifications::web_update)
                    .delete(notifications::web_destroy),
            ),
        )
}

pub(crate) type Outcome = Result<Response, Fallback>;

pub(crate) fn accept_language(req: &Request) -> Option<String> {
    req.headers()
        .get("accept-language")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

pub(crate) fn strip_json(raw: &str) -> &str {
    raw.strip_suffix(".json").unwrap_or(raw)
}

/// `set_locale`: only serve English requests; save `browser_locale` like Rails.
pub(crate) async fn english(call: &Call, accept_language: Option<&str>) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let root = canvas_db::serializer_rows::accounts_with_chain(pool, &[call.ctx.domain_root_account.id]).await?;
    if root.iter().any(|a| a.default_locale.is_some()) {
        return Err(Fallback("root account locale"));
    }
    let Some(login) = &call.ctx.login else {
        english_only(accept_language, None)?;
        return Ok(());
    };
    let id = login.user.id;
    let user = canvas_db::users::profile(pool, id).await?.ok_or(Fallback("user row"))?;
    if user.locale.is_some() {
        return Err(Fallback("user locale"));
    }
    if english_only(accept_language, user.browser_locale.as_deref())?
        // write-safety: Rails' rerun finds browser_locale already set
        && !canvas_db::users::set_browser_locale(pool, id, "en", call.ctx.clock.now_naive()).await?
    {
        return Err(Fallback("browser_locale save with callbacks"));
    }
    Ok(())
}

/// `infer_locale(context: @account)`.
pub(crate) async fn english_account(call: &Call, account_id: i64) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if canvas_db::serializer_rows::accounts_with_chain(pool, &[account_id])
        .await?
        .iter()
        .any(|a| a.default_locale.is_some())
    {
        return Err(Fallback("account locale"));
    }
    Ok(())
}

/// `require_user`: 401 when unauthenticated.
pub(crate) fn require_user(call: &Call) -> Result<Option<Response>, Fallback> {
    match &call.ctx.login {
        None => Ok(Some(call.error(ApiError::Unauthenticated))),
        Some(l) if l.pseudonym.is_none() => Err(Fallback("require_user without a pseudonym")),
        Some(_) => Ok(None),
    }
}

/// `reject_student_view_student`.
pub(crate) async fn reject_student_view(call: &Call) -> Result<Option<Response>, Fallback> {
    if let Some(login) = &call.ctx.login {
        let pool = call.ctx.app.db.default_pool();
        if adb::user_is_fake_student(pool, login.user.id).await? {
            return Err(Fallback("student view student rejected"));
        }
    }
    Ok(None)
}

/// `render_unauthorized_action` (with `set_no_cache_headers` for both 401 and 403).
pub(crate) fn unauthorized(call: &Call) -> Response {
    if call.ctx.login.is_some() {
        call.error(ApiError::Unauthorized)
    } else {
        let mut res = call.error(ApiError::Unauthenticated);
        let h = res.headers_mut();
        h.insert(
            axum::http::header::PRAGMA,
            axum::http::HeaderValue::from_static("no-cache"),
        );
        h.insert(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        );
        res
    }
}

/// `resolve_account`: resolves `self`, `site_admin`, `default`, numeric GlobalId,
/// or `sis_account_id:` / `sis_integration_id:` against `Account.active`.
pub(crate) async fn resolve_account(
    call: &Call,
    raw: &str,
) -> Result<Result<AccountRow, Response>, Fallback> {
    let raw = strip_json(raw);
    let pool = call.ctx.app.db.default_pool();
    if adb::is_multi_shard(pool).await? {
        return Err(Fallback("multi-shard environment"));
    }

    if raw == "self" {
        let Some(acct) = adb::find_account(pool, call.ctx.domain_root_account.id).await? else {
            return Ok(Err(call.error(ApiError::NotFound)));
        };
        if acct.workflow_state == "deleted" {
            return Ok(Err(call.error(ApiError::NotFound)));
        }
        return Ok(Ok(acct));
    }
    if raw == "site_admin" {
        let Some(sa) = canvas_db::accounts::special(pool, "site_admin").await? else {
            return Err(Fallback("Account.site_admin creation"));
        };
        let Some(acct) = adb::find_account(pool, sa.id).await? else {
            return Ok(Err(call.error(ApiError::NotFound)));
        };
        return Ok(Ok(acct));
    }
    if raw == "default" {
        let Some(def) = canvas_db::accounts::special(pool, "default").await? else {
            return Err(Fallback("Account.default creation"));
        };
        let Some(acct) = adb::find_account(pool, def.id).await? else {
            return Ok(Err(call.error(ApiError::NotFound)));
        };
        return Ok(Ok(acct));
    }

    if let Some(sis_id) = raw.strip_prefix("sis_account_id:") {
        let Some(me) = call.ctx.login.as_ref().map(|l| l.user.id) else {
            return Ok(Err(call.error(ApiError::NotFound)));
        };
        let root_id = call.ctx.domain_root_account.id;
        let scope = GroupScope {
            users: vec![UserId(me)],
            accounts: vec![AccountId(root_id)],
            ..Default::default()
        };
        let mut perm = Perm::load(call, &scope).await?;
        let can_sis = perm
            .ask(|p| {
                let a = p.account(AccountId(root_id));
                p.grants(a, Some(UserId(me)), "read_sis") || p.grants(a, Some(UserId(me)), "manage_sis")
            })
            .await?;
        if !can_sis {
            return Ok(Err(call.error(ApiError::NotFound)));
        }
        let Some(acct) = adb::find_active_account_by_sis(pool, root_id, sis_id).await? else {
            return Ok(Err(call.error(ApiError::NotFound)));
        };
        return Ok(Ok(acct));
    }

    if let Some(int_id) = raw.strip_prefix("sis_integration_id:") {
        let Some(me) = call.ctx.login.as_ref().map(|l| l.user.id) else {
            return Ok(Err(call.error(ApiError::NotFound)));
        };
        let root_id = call.ctx.domain_root_account.id;
        let scope = GroupScope {
            users: vec![UserId(me)],
            accounts: vec![AccountId(root_id)],
            ..Default::default()
        };
        let mut perm = Perm::load(call, &scope).await?;
        let can_sis = perm
            .ask(|p| {
                let a = p.account(AccountId(root_id));
                p.grants(a, Some(UserId(me)), "read_sis") || p.grants(a, Some(UserId(me)), "manage_sis")
            })
            .await?;
        if !can_sis {
            return Ok(Err(call.error(ApiError::NotFound)));
        }
        let Some(acct) = adb::find_active_account_by_integration_id(pool, root_id, int_id).await? else {
            return Ok(Err(call.error(ApiError::NotFound)));
        };
        return Ok(Ok(acct));
    }

    let Some(gid) = GlobalId::parse(raw) else {
        return Err(Fallback("api_find account with non-numeric id"));
    };
    if gid.shard() != 0 {
        return Err(Fallback("cross-shard account id"));
    }
    let Some(acct) = adb::find_account(pool, gid.0).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    if acct.workflow_state == "deleted" {
        return Ok(Err(call.error(ApiError::NotFound)));
    }
    Ok(Ok(acct))
}

/// One request's policy facts, with flags loaded on demand.
pub(crate) struct Perm<'a> {
    pub facts: Facts,
    pub flags: PolicyFlags<'a>,
    pub env: Env<'a>,
    pub now: chrono::NaiveDateTime,
}

impl<'a> Perm<'a> {
    pub async fn load(call: &'a Call, scope: &GroupScope) -> Result<Perm<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        // `Account.site_admin` creates the account when it is missing (not in production)
        let site_admin = match canvas_db::accounts::special(pool, "site_admin").await? {
            Some(a) => a.id,
            None if app.test_mode => {
                let (uuid, dummy) = (crate::ctx::random_alnum(40), crate::ctx::random_alnum(40));
                canvas_db::accounts::ensure_special(pool, "site_admin", "Site Admin", &uuid, &dummy, call.ctx.clock.now_naive())
                    .await?
                    .id
            }
            None => return Err(Fallback("no site admin")),
        };
        let mut scope = scope.clone();
        scope
            .accounts
            .extend([AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)]);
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

    pub async fn ask<T>(&mut self, mut f: impl FnMut(&Policy<'_>) -> T) -> Result<T, Fallback> {
        let facts = &self.facts;
        let now = self.now;
        self.flags
            .settle(&self.env, |flags| {
                let p = Policy::new(facts, flags, now);
                f(&p)
            })
            .await
            .map_err(crate::routes::courses::flag_error)
    }

    pub async fn feature_enabled_account(
        &self,
        account_id: i64,
        flag: &str,
    ) -> Result<bool, Fallback> {
        let target = canvas_flags::Target::account(&self.env, account_id)
            .await
            .map_err(|_| Fallback("flag target"))?;
        self.env.feature_enabled(&target, flag).await.map_err(crate::routes::courses::flag_error)
    }
}

pub(crate) fn view<'a>(call: &'a Call, p: &'a Policy<'a>, rows: &'a Rows) -> View<'a> {
    View {
        p,
        rows,
        viewer: call.ctx.login.as_ref().map(|l| l.user.id),
        domain_root: call.ctx.domain_root_account.id,
        origin: &call.origin,
    }
}

/// Matches `rust/harness/rails_test_mode.rb`: in test mode,
/// `Account.time_zone_attribute_defaults[:default_time_zone] = "UTC"`.
pub(crate) fn apply_test_mode_default_tz(call: &Call, rows: &mut Rows) {
    if call.ctx.app.test_mode {
        for a in rows.account_details.values_mut() {
            if a.root_account_id == 0 && a.default_time_zone.is_none() {
                a.default_time_zone = Some("UTC".into());
            }
        }
    }
}

/// `Array(params[key])`.
pub(crate) fn ruby_array(params: &Params, key: &str) -> Option<Vec<String>> {
    match params.value(key)? {
        Param::List(list) => Some(
            list.iter()
                .filter_map(|p| p.text().map(str::to_string))
                .collect(),
        ),
        other => other.text().map(|s| vec![s.to_string()]),
    }
}

/// `Canvas::Plugin.value_to_boolean(val)`.
pub(crate) fn param_to_bool(val: Option<&Param>) -> Result<bool, Fallback> {
    match val {
        None | Some(Param::Null) => Ok(false),
        Some(Param::Bool(b)) => Ok(*b),
        Some(Param::Num(s)) => Ok(s != "0" && s != "0.0"),
        Some(Param::Str(s)) => Ok(matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "true" | "t" | "1" | "y" | "yes" | "on"
        )),
        Some(Param::List(_) | Param::Hash(_)) => Err(Fallback("non-scalar boolean param")),
    }
}

/// Extracts `params[:include] || params[:includes]` as a Vec<String>.
pub(crate) fn extract_includes(params: &Params) -> Vec<String> {
    ruby_array(params, "include")
        .or_else(|| ruby_array(params, "includes"))
        .unwrap_or_default()
}

/// Generates a 40-char alphanumeric Canvas UUID (`SecureRandom.base58(40)`-like).
pub(crate) fn generate_uuid() -> String {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut buf = [0u8; 40];
    let _ = getrandom::fill(&mut buf);
    buf.iter()
        .map(|b| ALPHABET[(*b as usize) % ALPHABET.len()] as char)
        .collect()
}

/// `Api.paginate(..., total_entries: nil)` Link header.
pub(crate) fn ordinal_no_total_links(
    call: &Call,
    path: &str,
    page: &Page,
    has_next: bool,
) -> String {
    let mut base = format!("{}{path}?", call.origin);
    let query = call
        .params
        .to_query(&["page", "per_page", "access_token", "api_key"]);
    if !query.is_empty() {
        base.push_str(&query);
        base.push('&');
    }
    let rels = [
        ("next", has_next.then(|| page.current + 1)),
        ("prev", (page.current > 1).then(|| page.current - 1)),
        ("current", Some(page.current)),
        ("first", Some(1)),
    ];
    let mut kept = Vec::new();
    let mut size = 0;
    for (rel, n) in rels {
        let Some(n) = n else { continue };
        let link = format!("{base}page={n}&per_page={}", page.per_page);
        if size + link.len() > 6 * 1024 {
            break;
        }
        size += link.len();
        kept.push((rel, link));
    }
    ["current", "next", "prev", "first", "last"]
        .iter()
        .filter_map(|r| kept.iter().find(|(k, _)| k == r))
        .map(|(r, l)| format!("<{l}>; rel=\"{r}\""))
        .collect::<Vec<_>>()
        .join(",")
}

/// Bookmarked pagination for `Account::Bookmarker` (`[:name, :id]`, `always_use_bookmarks: true`).
pub(crate) fn paginate_bookmarked_accounts(
    call: &Call,
    path: &str,
    items: &[(i64, Option<String>)],
) -> Result<(Vec<i64>, String), Fallback> {
    let per_page = call
        .params
        .get("per_page")
        .map_or(crate::api::paginate::PER_PAGE, crate::api::paginate::ruby_to_i)
        .clamp(1, crate::api::paginate::MAX_PER_PAGE) as usize;
    let raw_page = call.params.get("page").unwrap_or("");
    let cur_bm: Option<Value> = if raw_page.is_empty() || raw_page == "first" {
        None
    } else if let Some(rest) = raw_page.strip_prefix("bookmark:") {
        let bytes = URL_SAFE_NO_PAD
            .decode(rest)
            .map_err(|_| Fallback("invalid bookmark"))?;
        let val = serde_json::from_slice::<Value>(&bytes)
            .map_err(|_| Fallback("invalid bookmark json"))?;
        Some(val)
    } else {
        return Err(Fallback("bookmarked collection non-bookmark page"));
    };

    let start = match &cur_bm {
        None => 0,
        Some(Value::Array(arr)) if arr.len() == 2 => {
            let bm_name = arr[0].as_str().unwrap_or("");
            let bm_id = arr[1].as_i64().unwrap_or(0);
            items
                .iter()
                .position(|(id, name)| {
                    let n = name.as_deref().unwrap_or("");
                    (n, *id) > (bm_name, bm_id)
                })
                .unwrap_or(items.len())
        }
        _ => return Err(Fallback("unexpected account bookmark shape")),
    };

    let end = (start + per_page).min(items.len());
    let slice = &items[start..end];
    let has_more = end < items.len();
    let cur_str = match &cur_bm {
        Some(bm) => format!("bookmark:{}", URL_SAFE_NO_PAD.encode(bm.to_string().as_bytes())),
        None => "first".into(),
    };
    let next_str = if has_more {
        slice.last().map(|(id, name)| {
            let bm = json!([name.as_deref().unwrap_or(""), *id]);
            format!("bookmark:{}", URL_SAFE_NO_PAD.encode(bm.to_string().as_bytes()))
        })
    } else {
        None
    };

    let last_str = if next_str.is_none() {
        Some(cur_str.as_str())
    } else {
        None
    };
    let mut base = format!("{}{path}?", call.origin);
    let query = call
        .params
        .to_query(&["page", "per_page", "access_token", "api_key"]);
    if !query.is_empty() {
        base.push_str(&query);
        base.push('&');
    }
    let rels: [(&str, Option<&str>); 4] = [
        ("next", next_str.as_deref()),
        ("last", last_str),
        ("current", Some(cur_str.as_str())),
        ("first", Some("first")),
    ];
    let mut kept = Vec::new();
    let mut size = 0;
    for (rel, tok) in rels {
        let Some(tok) = tok else { continue };
        let link = format!("{base}page={tok}&per_page={per_page}");
        if size + link.len() > 6 * 1024 {
            break;
        }
        size += link.len();
        kept.push((rel, link));
    }
    let link = ["current", "next", "prev", "first", "last"]
        .iter()
        .filter_map(|r| kept.iter().find(|(k, _)| k == r))
        .map(|(r, l)| format!("<{l}>; rel=\"{r}\""))
        .collect::<Vec<_>>()
        .join(",");

    Ok((slice.iter().map(|(id, _)| *id).collect(), link))
}

/// Calls `View::account_json` and also supports `include[]=global_id` in exact Rails key order.
pub(crate) fn build_account_json(
    v: &View<'_>,
    id: i64,
    includes: &[String],
    read_only: bool,
) -> Result<Map<String, Value>, Fallback> {
    let want_global_id = !read_only && includes.iter().any(|i| i == "global_id");
    let want_horizon = !read_only && includes.iter().any(|i| i == "horizon_account");
    let mut filtered: Vec<String> = includes
        .iter()
        .filter(|i| *i != "global_id" && (!want_global_id || *i != "horizon_account"))
        .cloned()
        .collect();
    // If `global_id` is requested alongside `horizon_account`, add `global_id` before `horizon_account`
    // to match Rails' exact key order (`lib/api/v1/account.rb:75-79`).
    if !want_global_id && want_horizon && !filtered.iter().any(|i| i == "horizon_account") {
        filtered.push("horizon_account".into());
    }
    let mut obj = v.account_json(id, &filtered, read_only)?;
    if want_global_id {
        obj.insert("global_id".into(), id.into());
        if want_horizon {
            let on = v.p.inherited_setting(AccountId(id), "horizon_account", false).0;
            obj.insert("horizon_account".into(), on.into());
        }
    }
    Ok(obj)
}

/// ActiveSupport::TimeZone mapping for common Rails + IANA time zones.
/// Returns `Some(canonical_stored_name)` when recognized, `None` when invalid/unknown.
/// For unknown strings that look like valid IANA zones not in our table, returns `Err(Fallback)`.
pub(crate) fn validate_time_zone(tz: &str) -> Result<Option<&str>, Fallback> {
    // Known Rails friendly names (all standard ActiveSupport::TimeZone::MAPPING keys)
    const RAILS_ZONES: &[&str] = &[
        "International Date Line West",
        "American Samoa",
        "Midway Island",
        "Hawaii",
        "Alaska",
        "Pacific Time (US & Canada)",
        "Tijuana",
        "Arizona",
        "Mazatlan",
        "Mountain Time (US & Canada)",
        "Central America",
        "Central Time (US & Canada)",
        "Chihuahua",
        "Guadalajara",
        "Mexico City",
        "Monterrey",
        "Saskatchewan",
        "Bogota",
        "Eastern Time (US & Canada)",
        "Indiana (East)",
        "Lima",
        "Quito",
        "Atlantic Time (Canada)",
        "Caracas",
        "Georgetown",
        "La Paz",
        "Puerto Rico",
        "Santiago",
        "Newfoundland",
        "Brasilia",
        "Buenos Aires",
        "Montevideo",
        "Greenland",
        "Mid-Atlantic",
        "Azores",
        "Cape Verde Is.",
        "Edinburgh",
        "Lisbon",
        "London",
        "Monrovia",
        "UTC",
        "Amsterdam",
        "Belgrade",
        "Berlin",
        "Bern",
        "Bratislava",
        "Brussels",
        "Budapest",
        "Casablanca",
        "Copenhagen",
        "Dublin",
        "Ljubljana",
        "Madrid",
        "Paris",
        "Prague",
        "Rome",
        "Sarajevo",
        "Skopje",
        "Stockholm",
        "Vienna",
        "Warsaw",
        "West Central Africa",
        "Zagreb",
        "Zurich",
        "Athens",
        "Bucharest",
        "Cairo",
        "Harare",
        "Helsinki",
        "Jerusalem",
        "Kaliningrad",
        "Kyiv",
        "Pretoria",
        "Riga",
        "Sofia",
        "Tallinn",
        "Vilnius",
        "Baghdad",
        "Istanbul",
        "Kuwait",
        "Minsk",
        "Moscow",
        "Nairobi",
        "Riyadh",
        "St. Petersburg",
        "Volgograd",
        "Tehran",
        "Abu Dhabi",
        "Baku",
        "Muscat",
        "Samara",
        "Tbilisi",
        "Yerevan",
        "Kabul",
        "Almaty",
        "Ekaterinburg",
        "Islamabad",
        "Karachi",
        "Tashkent",
        "Chennai",
        "Kolkata",
        "Mumbai",
        "New Delhi",
        "Sri Jayawardenepura",
        "Kathmandu",
        "Astana",
        "Dhaka",
        "Urumqi",
        "Rangoon",
        "Bangkok",
        "Hanoi",
        "Jakarta",
        "Krasnoyarsk",
        "Novosibirsk",
        "Beijing",
        "Chongqing",
        "Hong Kong",
        "Irkutsk",
        "Kuala Lumpur",
        "Perth",
        "Singapore",
        "Taipei",
        "Ulaanbaatar",
        "Osaka",
        "Sapporo",
        "Seoul",
        "Tokyo",
        "Yakutsk",
        "Adelaide",
        "Darwin",
        "Brisbane",
        "Canberra",
        "Guam",
        "Hobart",
        "Melbourne",
        "Port Moresby",
        "Sydney",
        "Vladivostok",
        "Magadan",
        "New Caledonia",
        "Solomon Is.",
        "Srednekolymsk",
        "Auckland",
        "Fiji",
        "Kamchatka",
        "Marshall Is.",
        "Wellington",
        "Chatham Is.",
        "Nuku'alofa",
        "Samoa",
        "Tokelau Is.",
    ];
    const COMMON_IANA: &[&str] = &[
        "Etc/UTC",
        "Etc/GMT",
        "America/Denver",
        "America/New_York",
        "America/Chicago",
        "America/Los_Angeles",
        "America/Phoenix",
        "America/Anchorage",
        "America/Honolulu",
        "Pacific/Honolulu",
        "America/Toronto",
        "America/Vancouver",
        "America/Halifax",
        "America/St_Johns",
        "America/Mexico_City",
        "America/Sao_Paulo",
        "America/Argentina/Buenos_Aires",
        "America/Bogota",
        "America/Lima",
        "America/Santiago",
        "Europe/London",
        "Europe/Paris",
        "Europe/Berlin",
        "Europe/Madrid",
        "Europe/Rome",
        "Europe/Amsterdam",
        "Europe/Zurich",
        "Europe/Dublin",
        "Europe/Stockholm",
        "Europe/Moscow",
        "Europe/Warsaw",
        "Europe/Athens",
        "Europe/Istanbul",
        "Asia/Tokyo",
        "Asia/Seoul",
        "Asia/Shanghai",
        "Asia/Hong_Kong",
        "Asia/Singapore",
        "Asia/Kolkata",
        "Asia/Dubai",
        "Asia/Jerusalem",
        "Australia/Sydney",
        "Australia/Melbourne",
        "Australia/Brisbane",
        "Australia/Perth",
        "Australia/Adelaide",
        "Pacific/Auckland",
        "Africa/Johannesburg",
        "Africa/Cairo",
    ];
    if RAILS_ZONES.contains(&tz) || COMMON_IANA.contains(&tz) {
        return Ok(Some(tz));
    }
    if tz.contains('/') {
        // `ActiveSupport::TimeZone[tz]` finds any TZInfo zone: one the zoneinfo
        // database has under a plain area/location name
        let plain = tz.split('/').all(|p| {
            p.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                && p.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+'))
        });
        let area_ok = matches!(
            tz.split('/').next(),
            Some("Africa" | "America" | "Antarctica" | "Arctic" | "Asia" | "Atlantic" | "Australia" | "Europe" | "Indian" | "Pacific")
        );
        if plain && area_ok && crate::routes::calendar::tz::CalTz::resolve(Some(tz)).is_ok() {
            return Ok(Some(tz));
        }
        return Err(Fallback("unmapped IANA time zone"));
    }
    Ok(None)
}

/// Convert a Rails friendly time zone name to IANA name for `account_json`
/// (when `account.default_time_zone` was stored as a Rails name like `"Mountain Time (US & Canada)"`).
pub(crate) fn rails_tz_to_iana(name: &str) -> Option<&'static str> {
    Some(match name {
        "UTC" => "Etc/UTC",
        "Hawaii" => "Pacific/Honolulu",
        "Alaska" => "America/Juneau",
        "Pacific Time (US & Canada)" => "America/Los_Angeles",
        "Arizona" => "America/Phoenix",
        "Mountain Time (US & Canada)" => "America/Denver",
        "Central Time (US & Canada)" => "America/Chicago",
        "Eastern Time (US & Canada)" => "America/New_York",
        "Indiana (East)" => "America/Indiana/Indianapolis",
        "Atlantic Time (Canada)" => "America/Halifax",
        "Newfoundland" => "America/St_Johns",
        "Lima" | "Quito" => "America/Lima",
        "Bogota" => "America/Bogota",
        "Santiago" => "America/Santiago",
        "Mexico City" | "Guadalajara" | "Monterrey" => "America/Mexico_City",
        "Buenos Aires" => "America/Argentina/Buenos_Aires",
        "Brasilia" => "America/Sao_Paulo",
        "London" | "Edinburgh" => "Europe/London",
        "Dublin" => "Europe/Dublin",
        "Lisbon" => "Europe/Lisbon",
        "Paris" => "Europe/Paris",
        "Berlin" => "Europe/Berlin",
        "Amsterdam" => "Europe/Amsterdam",
        "Madrid" => "Europe/Madrid",
        "Rome" => "Europe/Rome",
        "Stockholm" => "Europe/Stockholm",
        "Zurich" | "Bern" => "Europe/Zurich",
        "Tokyo" | "Osaka" | "Sapporo" => "Asia/Tokyo",
        "Seoul" => "Asia/Seoul",
        "Hong Kong" => "Asia/Hong_Kong",
        "Singapore" => "Asia/Singapore",
        "Sydney" | "Canberra" => "Australia/Sydney",
        "Melbourne" => "Australia/Melbourne",
        "Auckland" | "Wellington" => "Pacific/Auckland",
        _ => return None,
    })
}

pub(crate) fn status_json(call: &Call, status: StatusCode, body: Value) -> Response {
    call.error(ApiError::Json(status, body))
}

/// `get_context`'s `api_find(Account.active, params[:account_id])` for a
/// page, after `reject_student_view_student`: the account's id, or the
/// `RecordNotFound` 404 page for an id that names no active account.
pub(crate) async fn page_account_id(
    req: &crate::page::Req,
    shell: &crate::page::Shell,
    raw: &str,
    headers: &axum::http::HeaderMap,
) -> Result<Result<i64, Response>, Fallback> {
    if shell.fake_student() {
        return Err(Fallback("student view user"));
    }
    if raw == "self" {
        return Ok(Ok(shell.root.id));
    }
    if let Some(id) = crate::api::find::account_id(&req.ctx, raw).await?
        && adb::find_account(req.ctx.app.db.default_pool(), id).await?.is_some_and(|a| a.workflow_state != "deleted")
    {
        return Ok(Ok(id));
    }
    crate::page::error_pages::not_found_page(req, headers, None).await.map(Err)
}
