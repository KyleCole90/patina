//! Route group `lti` (`rust/docs/route-groups.md`).
//!
//! Submodules:
//! - `crypto`: OAuth 1.0a HMAC-SHA1, Canvas::Security JWT, LTI 2 OAuth2 AccessToken,
//!   Analytics/Logout HMAC tokens, MD5, and minimal Redis RESP client.
//! - `settings`: `ContextExternalTool` YAML settings, placements, URL matching,
//!   identity hash, and `external_tool_json`.
//! - `lti_apps`: `lti/lti_apps#{launch_definitions,index}`, `lti/tool_default_icon#show`.
//! - `external_tools`: `external_tools` JSON API (`index`, `show`, `create`, `update`,
//!   `destroy`, `all_visible_nav_tools`, `visible_course_nav_tools`, `mark/unmark_rce_favorite`).

pub(crate) mod advantage;
mod account_external_tools;
mod account_lookup;
mod ags_line_items;
mod ags_results;
mod ags_scores;
mod ags_writes;
mod asset_processor;
mod asset_processor_eula;
mod public_jwk;
mod authorize;
pub(crate) use asset_processor::{
    after_notify,
    EntrySave as AssetProcessorEntrySave, Notifier, delivery_precheck as asset_processor_delivery_precheck,
    notify_submission as notify_asset_processors,
    notify_submission_ctx as notify_asset_processors_ctx, notify_entry_ctx as notify_asset_processors_of_entry_ctx,
    entry_precheck_ctx as asset_processor_entry_precheck, bulk_resubmit as asset_processor_bulk_resubmit,
    bulk_resubmit_discussions as asset_processor_bulk_resubmit_discussions,
};
pub(crate) use authorize::dev_key_test_cluster_blocked;
pub(crate) use authorize::origin_from_url;
mod data_services;
pub(crate) mod deep_linking_response;
pub mod crypto;
mod external_content;
mod bookmark;
mod context_controls;
mod context_search;
mod controls_json;
mod control_writes;
mod deployment_writes;
mod deployments;
mod domain_duplicates;
mod dynamic_registration;
mod gates;
mod hashdiff;
mod reg_services;
mod registration_writes;
mod registrations;
pub(crate) mod schema;
mod update_requests;
mod resource_links;
mod return_pages;
mod service_gates;
mod tools_ctx;
mod external_tools;
mod feature_flags;
mod finished;
mod grade_passback;
pub mod ims_services;
mod launches;
pub(super) use launches::user_opaque_identifier;
mod lti_api;
pub(crate) mod lti_apps;
mod migration_info;
mod names_and_roles;
mod notice_handlers;
pub(crate) use external_tools::serialize_tools;
pub(super) use launches::public_jwk_validation_errors;
pub(super) use schema::receiver as json_receiver;
pub(super) use tool_configurations_api::canvas_configuration_for;
pub(crate) use launches::{AssignmentLaunchArgs, TagFrame, TagLaunch, assignment_launch, assignment_launch_borderless, eula_launch_urls, new_quiz_fields, tag_launch};
pub(crate) use lti_apps::{context_control_paths, lti1_launch_definition};
mod originality_reports;
mod progress;
pub mod settings;
mod tool_configurations_api;
pub(crate) mod tool_finder;
mod tool_settings;
mod tii_migrations;
mod unregistered;
mod web_index;

use axum::Router;
use axum::response::Response;
use axum::routing::{get, post, put};
use canvas_core::id::{GlobalId, IDS_PER_SHARD};
use canvas_db::PgPool;
use canvas_db::lti_rows::{self as db, AccountRow, CourseRow, GroupRow};
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::Policy;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope, load};

use super::ported;
use crate::AppState;
use crate::api::{ApiError, Call, Fallback};
use crate::policy_flags::PolicyFlags;

pub fn routes() -> Router<AppState> {
    Router::new()
        .merge(unregistered::routes())
        // LTI Apps (`lti/lti_apps`)
        .route(
            "/api/v1/courses/{course_id}/lti_apps/launch_definitions",
            ported(get(lti_apps::course_launch_definitions)),
        )
        .route(
            "/api/v1/courses/{course_id}/lti_apps/launch_definitions.json",
            ported(get(lti_apps::course_launch_definitions)),
        )
        .route(
            "/api/v1/accounts/{account_id}/lti_apps/launch_definitions",
            ported(get(lti_apps::account_launch_definitions)),
        )
        .route(
            "/api/v1/accounts/{account_id}/lti_apps/launch_definitions.json",
            ported(get(lti_apps::account_launch_definitions)),
        )
        .route(
            "/api/v1/courses/{course_id}/lti_apps",
            ported(get(lti_apps::course_lti_apps_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/lti_apps.json",
            ported(get(lti_apps::course_lti_apps_index)),
        )
        .route(
            "/api/v1/accounts/{account_id}/lti_apps",
            ported(get(lti_apps::account_lti_apps_index)),
        )
        .route(
            "/api/v1/accounts/{account_id}/lti_apps.json",
            ported(get(lti_apps::account_lti_apps_index)),
        )
        .route("/lti/tool_default_icon", ported(get(lti_apps::tool_default_icon)))
        // External Tools API (`external_tools`)
        .route(
            "/api/v1/external_tools/visible_course_nav_tools",
            ported(get(external_tools::all_visible_nav_tools)),
        )
        .route(
            "/api/v1/external_tools/visible_course_nav_tools.json",
            ported(get(external_tools::all_visible_nav_tools)),
        )
        .route(
            "/api/v1/courses/{course_id}/external_tools/visible_course_nav_tools",
            ported(get(external_tools::visible_course_nav_tools)),
        )
        .route(
            "/api/v1/courses/{course_id}/external_tools/visible_course_nav_tools.json",
            ported(get(external_tools::visible_course_nav_tools)),
        )
        // Sessionless & HTML External Tool Launches
        .route(
            "/api/v1/courses/{course_id}/external_tools/sessionless_launch",
            ported(get(launches::course_generate_sessionless_launch)),
        )
        .route(
            "/api/v1/courses/{course_id}/external_tools/sessionless_launch.json",
            ported(get(launches::course_generate_sessionless_launch)),
        )
        .route(
            "/api/v1/accounts/{account_id}/external_tools/sessionless_launch",
            ported(get(launches::account_generate_sessionless_launch)),
        )
        .route(
            "/api/v1/accounts/{account_id}/external_tools/sessionless_launch.json",
            ported(get(launches::account_generate_sessionless_launch)),
        )
        .route("/courses/{course_id}/external_tools/retrieve", ported(get(launches::course_retrieve_html)))
        .route("/users/{user_id}/external_tools/{id}", ported(get(launches::user_external_tool_html)))
        .route(
            "/courses/{course_id}/external_tools/sessionless_launch",
            ported(get(launches::course_sessionless_launch_html)),
        )
        .route(
            "/accounts/{account_id}/external_tools/sessionless_launch",
            ported(get(launches::account_sessionless_launch_html)),
        )
        .route(
            "/courses/{course_id}/external_tools/{id}",
            ported(
                get(launches::course_external_tool_show_html)
                    .put(web_index::course_update)
                    .patch(web_index::course_update)
                    .delete(web_index::course_destroy),
            ),
        )
        .route(
            "/courses/{course_id}/external_tools/{id}/resource_selection",
            ported(get(launches::course_resource_selection_html).post(launches::course_resource_selection_post)),
        )
        .route(
            "/courses/{course_id}/external_tools",
            ported(get(web_index::course_index).post(web_index::course_create)),
        )
        .route(
            "/accounts/{account_id}/external_tools",
            ported(get(web_index::account_index).post(web_index::account_create)),
        )
        .route("/groups/{group_id}/external_tools", ported(get(web_index::group_index)))
        .route(
            "/courses/{course_id}/external_tools/{id}/finished",
            ported(get(finished::course_finished)),
        )
        .route(
            "/accounts/{account_id}/external_tools/{id}",
            ported(put(web_index::account_update).patch(web_index::account_update).delete(web_index::account_destroy)),
        )
        .route(
            "/accounts/{account_id}/external_tools/{id}/finished",
            ported(get(finished::account_finished)),
        )
        .route(
            "/groups/{group_id}/external_tools/{id}/finished",
            ported(get(finished::group_finished)),
        )
        .route(
            "/api/v1/courses/{course_id}/external_tools/{external_tool_id}/migration_info",
            ported(get(migration_info::course_migration_info)),
        )
        .route(
            "/api/v1/accounts/{account_id}/external_tools/{external_tool_id}/migration_info",
            ported(get(migration_info::account_migration_info)),
        )
        .route(
            "/courses/{course_id}/external_tools/{id}/eula_launch",
            ported(get(launches::course_eula_launch)),
        )
        .route(
            "/accounts/{account_id}/external_tools/{id}/eula_launch",
            ported(get(launches::account_eula_launch)),
        )
        .route(
            "/asset_processors/{asset_processor_id}/launch",
            ported(get(launches::launch_settings)),
        )
        .route(
            "/asset_processors/{asset_processor_id}/reports/{report_id}/launch",
            ported(get(launches::launch_report)),
        )
        .route("/test/mock_lti/login", ported(post(launches::mock_lti_login)))
        .route("/test/mock_lti/ui", ported(post(return_pages::mock_lti_ui)))
        .route("/test/mock_lti/jwks", ported(get(return_pages::mock_lti_jwks)))
        .route("/test/mock_lti/subscription_handler", ported(post(return_pages::mock_lti_subscription_handler)))
        .route("/accounts/{account_id}/deep_linking_response", ported(post(deep_linking_response::account_response)))
        .route("/courses/{course_id}/deep_linking_response", ported(post(deep_linking_response::course_response)))
        .route("/groups/{group_id}/deep_linking_response", ported(post(deep_linking_response::group_response)))
        .route("/deep_linking_cancel", ported(get(return_pages::deep_linking_cancel)))
        .route("/api/lti/authorize", ported(get(authorize::authorize)))
        .route("/api/lti/courses/{course_id}/line_items", ported(get(ags_line_items::index).post(ags_writes::create)))
        .route("/api/lti/courses/{course_id}/line_items/{line_item_id}", ported(get(ags_line_items::show).put(ags_writes::update).delete(ags_writes::destroy)))
        .route("/api/lti/courses/{course_id}/line_items/{line_item_id}/scores", ported(post(ags_scores::create)))
        .route("/api/lti/courses/{course_id}/line_items/{line_item_id}/results", ported(get(ags_results::index)))
        .route("/api/lti/courses/{course_id}/line_items/{line_item_id}/results/{id}", ported(get(ags_results::show)))
        .route("/api/lti/courses/{course_id}/names_and_roles", ported(get(names_and_roles::course_index)))
        .route("/api/lti/groups/{group_id}/names_and_roles", ported(get(names_and_roles::group_index)))
        .route("/api/lti/courses/{course_id}/progress/{id}", ported(get(progress::show)))
        .route("/api/lti/notice-handlers/{tool_id}", ported(get(notice_handlers::index).put(notice_handlers::update)))
        .route("/api/lti/developer_key/update_public_jwk", ported(put(public_jwk::update)))
        .route("/api/lti/asset_processor_eulas/{tool_id}/user", ported(post(asset_processor_eula::create_acceptance).delete(asset_processor_eula::delete_acceptances)))
        .route("/api/lti/asset_processor_eulas/{tool_id}/deployment", ported(put(asset_processor_eula::update_tool_eula)))
        .route("/api/lti/accounts/{account_id}", ported(get(account_lookup::show)))
        .route("/api/lti/accounts/{account_id}/feature_flags/{feature}", ported(get(feature_flags::account_show)))
        .route("/api/lti/courses/{course_id}/feature_flags/{feature}", ported(get(feature_flags::course_show)))
        .route("/api/lti/accounts/{account_id}/data_services", ported(get(data_services::index).post(data_services::create)))
        .route("/api/lti/accounts/{account_id}/data_services/{id}", ported(get(data_services::show).put(data_services::update).delete(data_services::destroy)))
        .route("/api/lti/accounts/{account_id}/external_tools", ported(get(account_external_tools::index).post(account_external_tools::create)))
        .route("/api/lti/accounts/{account_id}/external_tools/{external_tool_id}", ported(get(account_external_tools::show).delete(account_external_tools::destroy)))
        .route("/api/lti/asset_processors/{asset_processor_id}/reports", ported(post(asset_processor::create_report)))
        .route("/api/lti/asset_processors/{asset_processor_id}/assets/{asset_id}", ported(get(asset_processor::asset_show)))
        .route(
            "/api/lti/asset_processors/{asset_processor_id}/notices/{student_id}/attempts/{attempt}",
            ported(post(asset_processor::resubmit_notice)),
        )
        .route(
            "/api/lti/asset_processors/discussion_notices/{assignment_id}/{student_id}/resubmit_all",
            ported(post(asset_processor::resubmit_discussion_notices_all)),
        )
        .route("/api/lti/courses/{course_id}/jwt_token", ported(get(launches::course_jwt_token)))
        .route(
            "/api/v1/accounts/{account_id}/lti_registrations",
            ported(get(registrations::list)),
        )
        .route(
            "/api/lti/authorize_redirect",
            ported(get(launches::authorize_redirect).post(launches::authorize_redirect)),
        )
        .route(
            "/api/v1/courses/{course_id}/external_tools",
            ported(get(external_tools::course_index).post(external_tools::course_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/external_tools.json",
            ported(get(external_tools::course_index).post(external_tools::course_create)),
        )
        .route(
            "/api/v1/accounts/{account_id}/external_tools",
            ported(get(external_tools::account_index).post(external_tools::account_create)),
        )
        .route(
            "/api/v1/accounts/{account_id}/external_tools.json",
            ported(get(external_tools::account_index).post(external_tools::account_create)),
        )
        .route(
            "/api/v1/groups/{group_id}/external_tools",
            ported(get(external_tools::group_index)),
        )
        .route(
            "/api/v1/groups/{group_id}/external_tools.json",
            ported(get(external_tools::group_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/external_tools/{external_tool_id}",
            ported(
                get(external_tools::course_show)
                    .put(external_tools::course_update)
                    .delete(external_tools::course_destroy),
            ),
        )
        .route(
            "/api/v1/accounts/{account_id}/external_tools/{external_tool_id}",
            ported(
                get(external_tools::account_show)
                    .put(external_tools::account_update)
                    .delete(external_tools::account_destroy),
            ),
        )
        .route(
            "/api/v1/accounts/{account_id}/external_tools/top_nav_favorites/{id}",
            ported(post(external_tools::add_top_nav_favorite).delete(external_tools::remove_top_nav_favorite)),
        )
        .route(
            "/api/v1/accounts/{account_id}/external_tools/rce_favorites/{id}",
            ported(
                post(external_tools::mark_rce_favorite).delete(external_tools::unmark_rce_favorite),
            ),
        )
        // Originality Reports API (`lti/originality_reports_api`)
        .route(
            "/api/lti/assignments/{assignment_id}/submissions/{submission_id}/originality_report",
            ported(post(originality_reports::create_by_submission)),
        )
        .route(
            "/api/lti/assignments/{assignment_id}/submissions/{submission_id}/{action}",
            ported(get(unrouted_submission_action)),
        )
        .route(
            "/api/lti/assignments/{assignment_id}/submissions/{submission_id}/originality_report/{id}",
            ported(
                get(originality_reports::show_by_submission)
                    .put(originality_reports::update_by_submission),
            ),
        )
        .route(
            "/api/lti/assignments/{assignment_id}/files/{file_id}/originality_report",
            ported(
                get(originality_reports::show_by_file)
                    .put(originality_reports::update_by_file)
                    // no POST route: Rails' routing 404
                    .post(super::chrome::routing_not_found_route),
            ),
        )
        // IMS / LTI 2 Services (`lti/ims/*`, `lti/plagiarism_assignments_api`, `lti/users_api`, `lti/tool_proxy`)
        .route(
            "/api/lti/accounts/{account_id}/authorize",
            ported(post(ims_services::ims_authorize)),
        )
        .route(
            "/api/lti/assignments/{assignment_id}",
            ported(get(ims_services::plagiarism_assignment_show)),
        )
        .route(
            "/api/lti/users/{id}",
            ported(get(ims_services::lti_users_show)),
        )
        .route(
            "/api/lti/groups/{group_id}/users",
            ported(get(ims_services::lti_users_group_index)),
        )
        .route(
            "/api/lti/accounts/{account_id}/tool_consumer_profile",
            ported(get(ims_services::tool_consumer_profile_show)),
        )
        .route(
            "/api/lti/accounts/{account_id}/tool_consumer_profile/{tool_consumer_profile_id}",
            ported(get(ims_services::tool_consumer_profile_show_with_id)),
        )
        .route(
            "/api/lti/courses/{course_id}/tool_consumer_profile",
            ported(get(ims_services::course_tool_consumer_profile_show)),
        )
        .route(
            "/api/lti/courses/{course_id}/tool_consumer_profile/{tool_consumer_profile_id}",
            ported(get(ims_services::course_tool_consumer_profile_show_with_id)),
        )
        .route(
            "/api/lti/tool_proxy/{tool_proxy_guid}",
            ported(get(ims_services::ims_tool_proxy_show)),
        )
        .route(
            "/api/lti/accounts/{account_id}/tool_proxy",
            ported(post(ims_services::ims_tool_proxy_re_reg)),
        )
        .route(
            "/api/lti/accounts/{account_id}/tool_proxy.json",
            ported(post(ims_services::ims_tool_proxy_re_reg)),
        )
        .route(
            "/api/v1/accounts/{account_id}/tool_proxies/{tool_proxy_id}",
            ported(
                put(ims_services::account_tool_proxy_update)
                    .delete(ims_services::account_tool_proxy_destroy),
            ),
        )
        .route(
            "/api/v1/accounts/{account_id}/tool_proxies/{tool_proxy_id}/update",
            ported(put(ims_services::account_tool_proxy_accept_update).delete(ims_services::account_tool_proxy_dismiss_update)),
        )
        .route(
            "/api/v1/courses/{course_id}/tool_proxies/{tool_proxy_id}/update",
            ported(put(ims_services::course_tool_proxy_accept_update).delete(ims_services::course_tool_proxy_dismiss_update)),
        )
        .route(
            "/api/v1/courses/{course_id}/tool_proxies/{tool_proxy_id}",
            ported(
                put(ims_services::course_tool_proxy_update)
                    .delete(ims_services::course_tool_proxy_destroy),
            ),
        )
        // LTI 1.1 OAuth-signed Services (`lti_api`)
        .route(
            "/api/lti/v1/xapi/{token}",
            ported(post(lti_api::xapi_service)),
        )
        .route(
            "/api/lti/v1/caliper/{token}",
            ported(post(lti_api::caliper_service)),
        )
        .route(
            "/api/lti/v1/logout_service/{token}",
            ported(post(lti_api::logout_service)),
        )
        .route(
            "/api/lti/v1/turnitin/outcomes_placement/{tool_id}",
            ported(post(lti_api::turnitin_outcomes_placement)),
        )
        .route(
            "/api/lti/v1/tools/{tool_id}/grade_passback",
            ported(post(grade_passback::grade_passback)),
        )
        .route(
            "/api/lti/v1/tools/{tool_id}/ext_grade_passback",
            ported(post(grade_passback::legacy_grade_passback)),
        )
        // LTI 2 Tool Settings (`lti/ims/tool_setting`)
        .route(
            "/api/lti/tool_settings/{tool_setting_id}",
            ported(get(tool_settings::show_by_id).put(tool_settings::update_by_id)),
        )
        .route(
            "/api/lti/tool_proxy/{tool_proxy_guid}/tool_setting",
            ported(get(tool_settings::show_by_proxy).put(tool_settings::update_by_proxy)),
        )
        .route(
            "/api/lti/tool_proxy/{tool_proxy_guid}/tool_setting.json",
            ported(get(tool_settings::show_by_proxy).put(tool_settings::update_by_proxy)),
        )
        .route(
            "/api/lti/tool_proxy/{tool_proxy_guid}/accounts/{account_id}/tool_setting",
            ported(get(tool_settings::show_by_account).put(tool_settings::update_by_account)),
        )
        .route(
            "/api/lti/tool_proxy/{tool_proxy_guid}/accounts/{account_id}/tool_setting.json",
            ported(get(tool_settings::show_by_account).put(tool_settings::update_by_account)),
        )
        .route(
            "/api/lti/tool_proxy/{tool_proxy_guid}/courses/{course_id}/tool_setting",
            ported(get(tool_settings::show_by_course).put(tool_settings::update_by_course)),
        )
        .route(
            "/api/lti/tool_proxy/{tool_proxy_guid}/courses/{course_id}/tool_setting.json",
            ported(get(tool_settings::show_by_course).put(tool_settings::update_by_course)),
        )
        .route(
            "/api/lti/tool_proxy/{tool_proxy_guid}/accounts/{account_id}/resource_link_id/{resource_link_id}/tool_setting",
            ported(
                get(tool_settings::show_by_account_link)
                    .put(tool_settings::update_by_account_link),
            ),
        )
        .route(
            "/api/lti/tool_proxy/{tool_proxy_guid}/accounts/{account_id}/resource_link_id/{resource_link_id}/tool_setting.json",
            ported(
                get(tool_settings::show_by_account_link)
                    .put(tool_settings::update_by_account_link),
            ),
        )
        .route(
            "/api/lti/tool_proxy/{tool_proxy_guid}/courses/{course_id}/resource_link_id/{resource_link_id}/tool_setting",
            ported(
                get(tool_settings::show_by_course_link)
                    .put(tool_settings::update_by_course_link),
            ),
        )
        .route(
            "/api/lti/tool_proxy/{tool_proxy_guid}/courses/{course_id}/resource_link_id/{resource_link_id}/tool_setting.json",
            ported(
                get(tool_settings::show_by_course_link)
                    .put(tool_settings::update_by_course_link),
            ),
        )
}

pub(crate) type Outcome = Result<Response, Fallback>;

pub(crate) enum ContextKind {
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

pub(crate) fn require_user(call: &Call) -> Option<Response> {
    if call.ctx.login.as_ref().and_then(|l| l.pseudonym.as_ref()).is_none() {
        Some(ims_services::with_no_store(call.error(ApiError::Unauthenticated)))
    } else {
        None
    }
}

/// `GET .../submissions/:submission_id/:x`: only `history` and
/// `originality_report` (POST) are routes; anything else is Rails' routing 404.
async fn unrouted_submission_action(
    axum::extract::State(app): axum::extract::State<AppState>,
    axum::extract::Path(p): axum::extract::Path<Vec<(String, String)>>,
    req: axum::extract::Request,
) -> Response {
    if p.iter().any(|(k, v)| k == "action" && v == "history") {
        return service_gates::lti2_service(axum::extract::State(app), axum::extract::Path(p), req).await;
    }
    super::chrome::routing_not_found_route(axum::extract::State(app), req).await
}

pub(crate) fn path_id(raw: &str) -> Result<&str, Fallback> {
    Ok(raw.strip_suffix(".json").unwrap_or(raw))
}

pub(crate) struct Env<'a> {
    pub call: &'a Call,
    pub pool: &'a PgPool,
    pub site_admin: i64,
    pub shard: i64,
}

/// `DeveloperKey#destroy_associated_records!` invokes the same registration
/// callbacks as a DELETE through the registration API.
pub(super) async fn destroy_key_registration(call: &Call, account: i64, registration: i64) -> Result<Option<axum::response::Response>, Fallback> {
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

    fn flag_env(&self) -> FlagEnv<'_> {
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
        let global_id = self.shard * IDS_PER_SHARD + context_id;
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
fn account_opaque_id(global_id: i64, key: &str) -> String {
    crypto::hmac_sha1_hex(&format!("account_{global_id}"), key)
}
