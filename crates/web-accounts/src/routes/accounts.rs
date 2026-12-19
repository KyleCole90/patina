//! Routes owned by the `accounts` route group (`rust/docs/route-groups.md`):
//! `accounts`, `sub_accounts`, `admins`, `role_overrides`, `permissions_help`,
//! `account_notifications`, `account_reports`, `brand_configs`,
//! `shared_brand_configs`, `csp_settings`, `alerts`, `services_api`.
//!
//! Paths owned by other groups (e.g., `profile.rs`'s `GET /account_notifications`)
//! are not re-registered here. For `/api/v1/accounts/{account_id}/courses(.json)`,
//! `courses.rs` already registers `POST`/`PUT` with `ported(...)`, so we attach
//! `GET` without `.fallback(...)` to avoid an axum route-merge panic.

pub use canvas_web_core::routes::accounts::*;
mod accounts_api;
mod accounts_extra;
mod admin_notices;
pub(crate) mod admins;
mod alerts;
mod apps_page;
mod brand_configs;
mod course_reports;
mod courses_api;
pub(crate) mod csp;
mod learn_platform;
mod misc_api;
mod notifications;
pub(crate) mod pages;
pub use pages::enabled_reports;
pub(crate) mod reports_misc;
pub use reports_misc::bulk_remove_user;
mod rate_limiting;
mod roles;
mod settings_page;
mod web_update;

use axum::Router;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{delete, get, post, put};
use canvas_db::accounts_rows as adb;
use serde_json::{Value, json};

use super::ported;
use crate::AppState;
use crate::api::{ApiError, Call, Fallback, Page, Param, Params};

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
        .route("/accounts/{account_id}/sub_accounts.json", ported(get(pages::sub_accounts)))
        .route(
            "/accounts/{account_id}/sub_accounts/{id}",
            ported(
                get(accounts_api::sub_account_show_web)
                    .put(accounts_api::update_sub_account_web)
                    .patch(accounts_api::update_sub_account_web)
                    .delete(accounts_api::destroy_sub_account_web),
            ),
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
        .route("/api/v1/accounts/{account_id}/learn_platform/products", ported(get(learn_platform::index)))
        .route("/api/v1/accounts/{account_id}/learn_platform/products/{id}", ported(get(learn_platform::show)))
        .route(
            "/api/v1/accounts/{account_id}/learn_platform/organizations/{organization_salesforce_id}/products",
            ported(get(learn_platform::organization)),
        )
        .route("/api/v1/accounts/{account_id}/learn_platform/custom_filters", ported(get(learn_platform::custom_filters)))
        // ---- brand_configs_api, app_center ----
        .route("/api/v1/brand_variables", ported(get(misc_api::brand_variables)))
        .route("/api/v1/accounts/{account_id}/brand_variables", ported(get(misc_api::account_brand_variables)))
        .route("/api/v1/courses/{course_id}/brand_variables", ported(get(misc_api::course_brand_variables)))
        .route("/api/v1/accounts/{account_id}/app_center/apps", ported(get(misc_api::account_app_center)))
        .route("/api/v1/courses/{course_id}/app_center/apps", ported(get(misc_api::course_app_center)))
        // ---- course_reports ----
        .route(
            "/api/v1/courses/{course_id}/reports/{report_type}",
            ported(get(course_reports::last).post(course_reports::create)),
        )
        .route("/api/v1/courses/{course_id}/reports/{report_type}/{id}", ported(get(course_reports::show)))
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

/// `set_locale`: only serve English requests; save `browser_locale` like Rails.
pub(crate) async fn english(call: &Call, _accept_language: Option<&str>) -> Result<(), Fallback> {
    crate::api::locale::english(&call.ctx, crate::api::locale::Context::None).await
}

/// `require_user`: 401 when unauthenticated.
pub(crate) fn require_user(call: &Call) -> Result<Option<Response>, Fallback> {
    match &call.ctx.login {
        None => Ok(Some(crate::session_sync::Filters::Halted.mark(call.error(ApiError::Unauthenticated)))),
        Some(l) if l.pseudonym.is_none() => Err(Fallback::LOGIN_REQUIRED),
        Some(_) => Ok(None),
    }
}

/// `reject_student_view_student`.
pub(crate) async fn reject_student_view(call: &Call) -> Result<Option<Response>, Fallback> {
    if let Some(login) = &call.ctx.login {
        let pool = call.ctx.app.db.default_pool();
        if adb::user_is_fake_student(pool, login.user.id).await? {
            return Ok(Some(unauthorized(call)));
        }
    }
    Ok(None)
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

/// Extracts `params[:include] || params[:includes]` as a Vec<String>.
pub(crate) fn extract_includes(params: &Params) -> Vec<String> {
    ruby_array(params, "include")
        .or_else(|| ruby_array(params, "includes"))
        .unwrap_or_default()
}

/// `params[:include] || params[:includes]` handed to `account_json` as is:
/// a scalar value stays a String, so each `includes.include?(name)` there is
/// a substring test (`include=course_count,sub_account_count` asks for both).
pub(crate) fn account_json_includes(params: &Params) -> Vec<String> {
    const CHECKED: &[&str] = &["course_count", "global_id", "horizon_account", "lti_guid",
                               "registration_settings", "services", "site_admin", "sub_account_count"];
    for name in ["include", "includes"] {
        let list = params.list(name);
        if !list.is_empty() {
            return list.into_iter().map(str::to_string).collect();
        }
        if let Some(s) = params.get(name) {
            return CHECKED.iter().filter(|k| s.contains(*k)).map(|k| k.to_string()).collect();
        }
    }
    vec![]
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
) -> Result<Result<(Vec<i64>, String), crate::api::ApiError>, Fallback> {
    let per_page = call
        .params
        .get("per_page")
        .map_or(crate::api::paginate::PER_PAGE, crate::api::paginate::ruby_to_i)
        .clamp(1, crate::api::paginate::MAX_PER_PAGE) as usize;
    let raw_page = call.params.get("page").unwrap_or("");
    // `page_to_bookmark`: an undecodable token is no bookmark, and
    // `current_bookmark=` drops one `Account::Bookmarker#validate` rejects
    // (`[String or nil, Integer]`); either way the first page.
    let cur_bm: Option<Value> = if let Some(rest) = raw_page.strip_prefix("bookmark:") {
        crate::api::paginate::json_token_decode(rest).filter(|bm| {
            matches!(bm, Value::Array(a) if a.len() == 2
                && (a[0].is_string() || a[0].is_null())
                && (a[1].is_i64() || a[1].is_u64()))
        })
    } else if crate::api::paginate::bookmark_page_invalid(raw_page) {
        return Ok(Err(crate::api::paginate::invalid_page()));
    } else {
        None
    };

    // `name > ? OR name IS NULL OR name = ? AND id > ?`: NULL names sort last
    let start = match &cur_bm {
        None => 0,
        Some(bm) => {
            let bm_id = bm[1].as_i64().unwrap_or(i64::MAX);
            items
                .iter()
                .position(|(id, name)| match (name.as_deref(), bm[0].as_str()) {
                    (Some(n), Some(b)) => (n, *id) > (b, bm_id),
                    (None, Some(_)) => true,
                    (Some(_), None) => false,
                    (None, None) => *id > bm_id,
                })
                .unwrap_or(items.len())
        }
    };

    let end = (start + per_page).min(items.len());
    let slice = &items[start..end];
    let has_more = end < items.len();
    let cur_str = match &cur_bm {
        Some(bm) => format!("bookmark:{}", crate::api::paginate::json_token_encode(bm)),
        None => "first".into(),
    };
    let next_str = if has_more {
        slice.last().map(|(id, name)| {
            let bm = json!([name.as_deref().unwrap_or(""), *id]);
            format!("bookmark:{}", crate::api::paginate::json_token_encode(&bm))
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

    Ok(Ok((slice.iter().map(|(id, _)| *id).collect(), link)))
}

/// `ActiveSupport::TimeZone[tz]`: `Some(tz)`, the name the setter stores,
/// when Rails knows the zone.
pub(crate) fn validate_time_zone(tz: &str) -> Result<Option<&str>, Fallback> {
    Ok(crate::time_parse::rails_zone_exists(tz).then_some(tz))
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
        return crate::routes::users::reject_student_view_page(req, shell, headers).await.map(Err);
    }
    if raw == "self" {
        return Ok(Ok(shell.root.id));
    }
    Ok(page_account(req, shell, raw, headers).await?.map(|a| a.id))
}

/// [`page_account_id`]'s account row, for an action that reads it.
pub(crate) async fn page_account(
    req: &crate::page::Req,
    shell: &crate::page::Shell,
    raw: &str,
    headers: &axum::http::HeaderMap,
) -> Result<Result<adb::AccountRow, Response>, Fallback> {
    if shell.fake_student() {
        return crate::routes::users::reject_student_view_page(req, shell, headers).await.map(Err);
    }
    account_before_layout(req, raw, headers).await
}

async fn account_before_layout(
    req: &crate::page::Req,
    raw: &str,
    headers: &axum::http::HeaderMap,
) -> Result<Result<adb::AccountRow, Response>, Fallback> {
    // `api_find(Account, "self")` is `@domain_root_account`, whatever its state
    let (id, any_state) = match raw {
        "self" => (Some(req.ctx.domain_root_account.id), true),
        _ => (crate::api::find::account_id(&req.ctx, raw).await?, false),
    };
    if let Some(id) = id
        && let Some(a) = adb::find_account(req.ctx.app.db.default_pool(), id).await?
        && (any_state || a.workflow_state != "deleted")
    {
        return Ok(Ok(a));
    }
    crate::page::error_pages::not_found_page(req, headers, None).await.map(Err)
}

/// `get_context` on an AccountsController route runs
/// `params.dig(:account, :event)`: a non-hash `account` param raises there,
/// before the action and its authorization.
pub(crate) fn account_param_dig(params: &Params) -> Result<(), Fallback> {
    check_hash_dig(params.value("account"))
}

fn check_hash_dig(value: Option<&Param>) -> Result<(), Fallback> {
    let on = match value {
        None | Some(Param::Null | Param::Hash(_)) => return Ok(()),
        Some(Param::List(_)) => {
            return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()));
        }
        Some(Param::Str(_)) => "String",
        Some(Param::Num(n)) if n.contains(['.', 'e', 'E']) => "Float",
        Some(Param::Num(_)) => "Integer",
        Some(Param::Bool(true)) => "TrueClass",
        Some(Param::Bool(false)) => "FalseClass",
    };
    Err(Fallback::raised("TypeError", format!("{on} does not have #dig method")))
}

/// `params.require(:x).permit(...)` when `x` is not a hash: `require` hands
/// back a String, Array, number or boolean as is, which has no `permit`.
fn no_permit(p: &Param) -> Fallback {
    Fallback::no_method_on("permit", p)
}
