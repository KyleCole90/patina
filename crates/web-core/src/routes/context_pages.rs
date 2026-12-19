//! The part of `routes::context_pages` other areas use; the rest is in
//! rust/crates/web-courses/src/routes/context_pages.rs.

pub mod extra;
pub use extra::{default_host, domain_config, file_host, protocol};
pub mod undelete;
pub use undelete::model_json;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use serde_json::{Map, Value, json};
use crate::AppState;
use crate::api::Fallback;
use crate::page;
use crate::page::{AccountShell, Crumb, Owner, Page, Req, Shell};

pub async fn developer_keys(State(app): State<AppState>, Path(account): Path<String>, req: Request) -> Response {
    page::serve(app, req, move |req| developer_keys_page(req, account)).await
}

/// `TokenScopes::LTI_SCOPES`, in order.
pub const LTI_SCOPES: &[(&str, &str)] = &[
    ("https://purl.imsglobal.org/spec/lti-reg/scope/registration.readonly", "Can view LTI registrations associated with the tool."),
    ("https://purl.imsglobal.org/spec/lti-reg/scope/registration", "Can send automatic updates to be approved by an Administrator."),
    ("https://purl.imsglobal.org/spec/lti-ags/scope/lineitem", "Can create and view assignment data in the gradebook associated with the tool."),
    ("https://purl.imsglobal.org/spec/lti-ags/scope/lineitem.readonly", "Can view assignment data in the gradebook associated with the tool."),
    ("https://purl.imsglobal.org/spec/lti-ags/scope/result.readonly", "Can view submission data for assignments associated with the tool."),
    ("https://purl.imsglobal.org/spec/lti-ags/scope/score", "Can create and update submission results for assignments associated with the tool."),
    ("https://purl.imsglobal.org/spec/lti-nrps/scope/contextmembership.readonly", "Can retrieve user data associated with the context the tool is installed in."),
    ("https://purl.imsglobal.org/spec/lti/scope/noticehandlers", "Can register to receive asynchronous notifications from Canvas."),
    ("https://purl.imsglobal.org/spec/lti/scope/asset.readonly", "Can retrieve submissions from Document Processor Assignments."),
    ("https://purl.imsglobal.org/spec/lti/scope/report", "Can send reports for Document Processor Assignments."),
    ("https://purl.imsglobal.org/spec/lti/scope/eula/deployment", "Can reset EULA acceptance status."),
    ("https://purl.imsglobal.org/spec/lti/scope/eula/user", "Can track if EULA has been accepted."),
    ("https://canvas.instructure.com/lti/public_jwk/scope/update", "Can update public jwk for LTI services."),
    ("https://canvas.instructure.com/lti/account_lookup/scope/show", "Can lookup Account information."),
    ("https://canvas.instructure.com/lti-ags/progress/scope/show", "Can view Progress records associated with the context the tool is installed in."),
    ("https://canvas.instructure.com/lti/page_content/show", "Can view the content of a page the tool is launched from."),
];

/// `SCOPES_MADE_VISIBLE_BY_FEATURE_FLAG[:lti_asset_processor]`.
pub const ASSET_PROCESSOR_SCOPES: &[&str] = &[
    "https://purl.imsglobal.org/spec/lti/scope/asset.readonly",
    "https://purl.imsglobal.org/spec/lti/scope/report",
    "https://purl.imsglobal.org/spec/lti/scope/eula/deployment",
    "https://purl.imsglobal.org/spec/lti/scope/eula/user",
];

pub async fn developer_keys_page(mut req: Req, account: String) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let account = page::account_id_param(&req, &account).await?;
    let shell = Shell::load(&req).await?;
    // account_context: the domain root, or site admin with its own tabs
    let site_admin = account == shell.site_admin && account != shell.root.id;
    // `require_manage_developer_keys`: `account_context` is the domain root
    // when the param names it, else site admin
    let permission_denied = || {
        let msg = crate::i18n::t(&shell.locale, "application.errors.permission_denied", "You don't have permission to access that page", &[]);
        crate::routes::auth::session_cookie::flash_redirect(&req.ctx, &format!("{}/", req.base_url()), "error", &msg, false)
    };
    // another account: `account_context` is site admin, whose right decides,
    // and `@context` (the param's account) must be a root account
    let other = account != shell.root.id && !site_admin;
    let admin = if other {
        let admin = AccountShell::load_site_admin(&req, &shell, &["modify_site_admin_developer_keys"]).await?;
        if !admin.can("manage_developer_keys") {
            return permission_denied();
        }
        let pool = req.ctx.app.db.default_pool();
        let row = canvas_db::nav_tabs::account(pool, account).await?.ok_or(Fallback::NOT_FOUND)?;
        if row.root_account_id.is_some_and(|r| r != 0) {
            // `require_root_account`
            return Err(Fallback::not_found_at(page::error_pages::ErrorAt::new("Account", account, None)));
        }
        Some(admin)
    } else {
        None
    };
    let ctx = if other {
        AccountShell::load_any_root(&req, &shell, account, &[]).await?
    } else if site_admin {
        AccountShell::load_site_admin(&req, &shell, &["modify_site_admin_developer_keys"]).await?
    } else {
        AccountShell::load(&req, &shell, account, &[]).await?
    };
    if !other && !ctx.can("manage_developer_keys") {
        return permission_denied();
    }
    let pool = req.ctx.app.db.default_pool();
    let asset_processor = shell.flag(Owner::Root, "lti_asset_processor");
    let scopes: Map<String, Value> = LTI_SCOPES
        .iter()
        .filter(|(s, _)| asset_processor || !ASSET_PROCESSOR_SCOPES.contains(s))
        .map(|(s, d)| (s.to_string(), json!(d)))
        .collect();
    let mut env = Map::new();
    // `Account#to_param` is "site_admin" for the site admin account
    let param = if site_admin { "site_admin".to_string() } else { account.to_string() };
    env.insert("accountEndpoint".into(), json!(format!("/api/v1/accounts/{param}/developer_keys")));
    env.insert(
        "enableTestClusterChecks".into(),
        json!(canvas_db::settings::get(pool, "dev_key_test_cluster_checks_enabled").await?.is_some_and(|v| !v.trim().is_empty())),
    );
    env.insert("showApiGetWithBodyNotice".into(), json!(shell.root_settings.truthy("show_api_get_with_body_notice")));
    env.insert("validLtiScopes".into(), Value::Object(scopes));
    // `read_only_mode?`: site admin keys, the permission flag on, the right missing
    let read_only = (site_admin || other) && {
        let fenv = canvas_flags::Env {
            pool,
            registry: &req.ctx.app.flags,
            site_admin_id: Some(shell.site_admin),
            domain_root_account_id: Some(shell.root.id),
            local: req.ctx.app.test_mode,
        };
        let target = canvas_flags::Target::account(&fenv, shell.site_admin).await.map_err(crate::api::raised::db_err)?;
        fenv.feature_enabled(&target, "modify_site_admin_developer_keys_permission")
            .await
            .map_err(crate::api::raised::db_err)?
            && !admin.as_ref().unwrap_or(&ctx).can("modify_site_admin_developer_keys")
    };
    env.insert("devKeysReadOnly".into(), json!(read_only));
    let l = shell.locale.as_str();
    let page = ctx.page(Page {
        title: Some(crate::i18n::t(l, "developer_keys.index.title", "Developer Keys", &[])),
        js_bundles: vec!["developer_keys_v2"],
        css_bundles: vec!["developer_keys"],
        env,
        crumbs: vec![Crumb::text(crate::i18n::t(l, "crumbs.developer_keys", "Developer Keys", &[]))],
        active_tab: Some("developer_keys".into()),
        content: r#"<div id="reactContent"></div>"#.into(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}
