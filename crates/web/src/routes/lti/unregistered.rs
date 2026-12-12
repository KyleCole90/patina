//! LTI and external-content routes Rails has and Rust registered late
//! (`rust/oracle/route-coverage.tsv`, wave 17 lti-routes).

use axum::Router;
use axum::routing::{get, post, put};

use super::external_content as ec;
use super::context_controls as cc;
use super::context_search as cs;
use super::deployments as dp;
use super::dynamic_registration as dr;
use super::registrations as rg;
use super::resource_links as rl;
use super::service_gates as sg;
use super::tool_configurations_api as tca;
use super::tools_ctx as tc;
use crate::AppState;
use crate::routes::ported;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/external_content/cancel/{service}", ported(get(ec::cancel)))
        .route("/external_content/success/{service}", ported(get(ec::success)))
        .route("/external_content/success/{service}/{id}", ported(get(ec::success_id)))
        // `GET` is `assignments::web_actions::external_content_success`
        .route("/courses/{course_id}/external_content/success/{service}", post(ec::course_success))
        .route("/courses/{course_id}/external_content/success/{service}/{id}", ported(get(ec::course_success_id).post(ec::course_success_id)))
        .route("/groups/{group_id}/external_content/success/{service}", ported(get(ec::group_success).post(ec::group_success)))
        .route("/groups/{group_id}/external_content/success/{service}/{id}", ported(get(ec::group_success_id).post(ec::group_success_id)))
        .route("/accounts/{account_id}/external_content/success/{service}", ported(get(ec::account_success).post(ec::account_success)))
        .route("/accounts/{account_id}/external_content/success/{service}/{id}", ported(get(ec::account_success_id).post(ec::account_success_id)))
        .route("/users/{user_id}/external_content/success/{service}", ported(get(ec::user_success).post(ec::user_success)))
        .route("/users/{user_id}/external_content/success/{service}/{id}", ported(get(ec::user_success_id).post(ec::user_success_id)))
        // `Lti::RegistrationsController` (`GET .../lti_registrations` is `registrations::list`)
        .route("/api/v1/accounts/{account_id}/lti_registrations", post(super::registration_writes::create))
        .route("/api/v1/accounts/{account_id}/lti_registrations/check_domain_duplicates", ported(get(super::domain_duplicates::check_domain_duplicates)))
        .route("/api/v1/accounts/{account_id}/lti_registrations/configuration/validate", ported(post(super::registration_writes::validate)))
        .route("/api/v1/accounts/{account_id}/lti_registrations/install_status/{client_id}", ported(get(rg::install_status)))
        .route("/api/v1/accounts/{account_id}/lti_registrations/by_utid/{utid}", ported(get(rg::show_by_utid)))
        .route("/api/v1/accounts/{account_id}/lti_registration_by_client_id/{client_id}", ported(get(rg::show_by_client_id)))
        .route(
            "/api/v1/accounts/{account_id}/lti_registrations/{id}",
            ported(get(rg::show).put(super::registration_writes::update).delete(super::registration_writes::destroy)),
        )
        .route("/api/v1/accounts/{account_id}/lti_registrations/{id}/bind", ported(post(super::registration_writes::bind).delete(super::registration_writes::unbind)))
        .route("/api/v1/accounts/{account_id}/lti_registrations/{id}/history", ported(get(rg::history)))
        .route("/api/v1/accounts/{account_id}/lti_registrations/{id}/overlay_history", ported(get(super::registrations::overlay_history)))
        .route("/api/v1/accounts/{account_id}/lti_registrations/{id}/reset", ported(put(super::registrations::reset)))
        .route("/api/v1/accounts/{account_id}/lti_registrations/{id}/install_from_template", ported(post(super::registration_writes::install_from_template)))
        .route("/api/v1/accounts/{account_id}/lti_registrations/{id}/latest_update_request", ported(get(super::update_requests::latest)))
        .route("/api/v1/accounts/{account_id}/lti_registrations/{id}/update_requests/{update_request_id}", ported(get(super::update_requests::show).post(super::update_requests::show_post)))
        .route("/api/v1/accounts/{account_id}/lti_registrations/{id}/update_requests/{update_request_id}/apply", ported(put(super::registration_writes::apply_update_request)))
        .route("/api/v1/accounts/{account_id}/lti_registrations/{id}/deployments/{deployment_id}/context_search", ported(get(cs::context_search).post(cs::context_search)))
        // `Lti::ContextControlsController` and `Lti::DeploymentsController`
        .route("/api/v1/accounts/{account_id}/lti_registrations/{id}/controls", ported(get(cc::index).post(super::control_writes::create)))
        .route("/api/v1/accounts/{account_id}/lti_registrations/{id}/controls/bulk", ported(post(super::control_writes::create_many)))
        .route("/api/v1/accounts/{account_id}/lti_registrations/{id}/controls/{control_id}", ported(get(cc::show).put(cc::update).delete(cc::delete)))
        .route("/api/v1/accounts/{account_id}/lti_registrations/{id}/deployments", ported(get(dp::list).post(super::deployment_writes::create)))
        .route("/api/v1/accounts/{account_id}/lti_registrations/{id}/deployments/{deployment_id}", ported(get(dp::show).delete(super::deployment_writes::destroy)))
        .route("/api/v1/accounts/{account_id}/lti_registrations/{id}/deployments/{deployment_id}/controls", ported(get(dp::list_controls)))
        // `Lti::AssetProcessorTiiMigrationsApiController`
        .route("/api/v1/accounts/{account_id}/asset_processors/tii_migrations", ported(get(super::tii_migrations::index).post(super::tii_migrations::create)))
        .route("/api/v1/accounts/{account_id}/asset_processors/tii_migrations/migrate_all", ported(post(super::tii_migrations::migrate_all)))
        // `Lti::ResourceLinksController`
        .route("/api/v1/courses/{course_id}/lti_resource_links", ported(get(rl::index).post(rl::create)))
        .route("/api/v1/courses/{course_id}/lti_resource_links/bulk", ported(post(rl::bulk_create)))
        .route("/api/v1/courses/{course_id}/lti_resource_links/{id}", ported(get(rl::show).put(rl::update).delete(rl::destroy)))
        // `ExternalToolsController` outside the contexts its ported handlers take
        .route("/groups/{group_id}/external_tools", post(tc::group_create))
        .route(
            "/groups/{group_id}/external_tools/{id}",
            ported(get(tc::group_launch).put(tc::group_write).patch(tc::group_write).delete(tc::group_write)),
        )
        .route("/groups/{group_id}/external_tools/{id}/resource_selection", ported(get(tc::group_launch).post(tc::group_launch)))
        .route("/groups/{group_id}/external_tools/retrieve", ported(get(tc::group_launch)))
        // `PUT`/`PATCH`/`DELETE` are `web_index`'s
        .route("/accounts/{account_id}/external_tools/{id}", get(tc::account_launch))
        .route("/accounts/{account_id}/external_tools/{id}/resource_selection", ported(get(tc::account_launch).post(tc::account_launch)))
        .route("/accounts/{account_id}/external_tools/retrieve", ported(get(tc::account_launch)))
        .route("/api/lti/accounts/{account_id}/jwt_token", ported(get(tc::account_jwt_token)))
        .route("/api/v1/courses/{course_id}/create_tool_with_verification", ported(post(tc::create_tool_with_verification)))
        .route("/api/v1/accounts/{account_id}/create_tool_with_verification", ported(post(tc::create_tool_with_verification)))
        // `Lti::MessageController`
        .route("/courses/{course_id}/lti/basic_lti_launch_request/{message_handler_id}", ported(get(sg::message)))
        .route("/accounts/{account_id}/lti/basic_lti_launch_request/{message_handler_id}", ported(get(sg::message)))
        .route("/courses/{course_id}/lti/tool_proxy_registration", ported(post(sg::message)))
        .route("/accounts/{account_id}/lti/tool_proxy_registration", ported(post(sg::message)))
        .route("/courses/{course_id}/lti/registration_return", ported(get(sg::message)))
        .route("/accounts/{account_id}/lti/registration_return", ported(get(sg::message)))
        .route("/courses/{course_id}/lti/tool_proxy_reregistration/{tool_proxy_id}", ported(get(sg::message)))
        .route("/accounts/{account_id}/lti/tool_proxy_reregistration/{tool_proxy_id}", ported(get(sg::message)))
        .route("/courses/{course_id}/lti/resource/{resource_link_id}", ported(get(sg::message)))
        .route("/accounts/{account_id}/lti/resource/{resource_link_id}", ported(get(sg::message)))
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/lti/resource/{resource_link_id}",
            ported(get(sg::message)),
        )
        .route("/api/lti/courses/{course_id}/membership_service", ported(get(sg::membership_service)))
        .route("/api/lti/groups/{group_id}/membership_service", ported(get(sg::membership_service)))
        .route("/api/lti/subscriptions", ported(get(sg::lti2_service).post(sg::lti2_service)))
        .route("/api/lti/subscriptions/{id}", ported(get(sg::lti2_service).put(sg::lti2_service).delete(sg::lti2_service)))
        .route("/api/lti/assignments/{assignment_id}/submissions/{submission_id}", ported(get(sg::lti2_service)))
        .route(
            "/api/lti/assignments/{assignment_id}/submissions/{submission_id}/attachment/{attachment_id}",
            ported(get(sg::lti2_attachment)),
        )
        .route("/api/lti/courses/{course_id}/authorize", ported(post(super::ims_services::ims_authorize)))
        .route("/api/lti/courses/{course_id}/tool_proxy", ported(post(super::ims_services::ims_tool_proxy_re_reg)))
        .route("/api/lti/advantage_token", ported(get(sg::token)))
        .route("/api/lti/lti_2_token", ported(get(sg::token)))
        // `Lti::IMS::DynamicRegistrationController`
        .route("/api/lti/accounts/{account_id}/registration_token", ported(get(dr::registration_token)))
        .route("/api/lti/accounts/{account_id}/dr_iframe", ported(get(dr::dr_iframe)))
        .route("/api/lti/accounts/{account_id}/registrations/{registration_id}", ported(get(dr::show)))
        .route("/api/lti/accounts/{account_id}/registrations/{registration_id}/view", ported(get(dr::registration_view)))
        .route("/api/lti/accounts/{account_id}/registrations/{registration_id}/overlay", ported(put(dr::update_registration_overlay)))
        .route("/api/lti/accounts/{account_id}/registrations/uuid/{registration_uuid}", ported(get(dr::ims_registration_by_uuid)))
        .route("/api/lti/accounts/{account_id}/lti_registrations/uuid/{registration_uuid}", ported(get(dr::lti_registration_by_uuid)))
        .route(
            "/api/lti/accounts/{account_id}/lti_registration_update_request/uuid/{registration_uuid}",
            ported(get(dr::lti_registration_update_request_by_uuid)),
        )
        .route("/api/lti/registrations", ported(post(dr::create)))
        .route("/api/lti/registrations/{registration_id}", ported(get(dr::show_configuration).put(dr::update)))
        // `Lti::ToolConfigurationsApiController`
        .route(
            "/api/lti/accounts/{account_id}/developer_keys/{developer_key_id}/tool_configuration",
            ported(get(tca::show_account)),
        )
        .route(
            "/api/lti/accounts/{account_id}/developer_keys/tool_configuration",
            ported(post(tca::create)),
        )
        .route(
            "/api/lti/courses/{course_id}/developer_keys/{developer_key_id}/tool_configuration",
            ported(get(tca::show_course)),
        )
        .route(
            "/api/lti/developer_keys/{developer_key_id}/tool_configuration",
            ported(put(tca::update).delete(tca::destroy)),
        )
}
