//! `Lti::RegistrationsController#index`: the Apps page shell
//! (`/accounts/:id/apps`, `apps/manage`, `apps/*path`), a React mount with
//! the `LTI_USAGE` env and the root account's LTI flags.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_flags::{Env, Target};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::Fallback;
use crate::page::error_pages::ErrorAt;
use crate::page::{self, AccountShell, Page, Req, Shell};

pub async fn index(State(app): State<AppState>, Path(account_id): Path<String>, req: Request) -> Response {
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| index_page(req, account_id)).await
}

pub async fn index_path(
    State(app): State<AppState>,
    Path((account_id, _path)): Path<(String, String)>,
    req: Request,
) -> Response {
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| index_page(req, account_id)).await
}

async fn index_page(mut req: Req, account_raw: String) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    // `require_account_context`: `api_find(Account.active, ...)`
    let account_id = crate::api::find::account_id(&req.ctx, &account_raw)
        .await?
        .ok_or_else(|| Fallback::not_found_at(ErrorAt::default()))?;
    let pool = req.ctx.app.db.default_pool();
    let account = canvas_db::accounts_rows::find_account(pool, account_id)
        .await?
        .filter(|account| account.workflow_state != "deleted")
        .ok_or_else(|| Fallback::not_found_at(ErrorAt::default()))?;
    let root_id = account.resolved_root_account_id();
    let fenv = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let target = Target::account(&fenv, root_id).await.map_err(crate::api::raised::db_err)?;
    // `require_root_account_instrumented_or_sub_account_and_feature_flag`
    // runs before the permission check, even for users outside the account.
    if root_id != account_id && !fenv.feature_enabled(&target, "canvas_apps_sub_account_access").await? {
        return Err(Fallback::not_found_at(ErrorAt::new("Account", account_id, None)));
    }
    let rights = &["manage_lti_registrations"];
    let ctx = if account_id == shell.site_admin {
        AccountShell::load_site_admin(&req, &shell, rights).await?
    } else {
        AccountShell::load_any_root(&req, &shell, account_id, rights).await?
    };
    if !ctx.can("manage_lti_registrations") {
        if !req.html_format {
            return Err(Fallback::unauthorized_at(ErrorAt::new("Account", account_id, None)));
        }
        let msg = crate::i18n::t(&shell.locale, "application.errors.permission_denied", "You don't have permission to access that page", &[]);
        return crate::routes::auth::session_cookie::flash_redirect(&req.ctx, &format!("{}/", req.base_url()), "error", &msg, false);
    }
    let root = if root_id == account_id {
        account
    } else {
        canvas_db::accounts_rows::find_account(pool, root_id).await?.ok_or(Fallback::NOT_FOUND)?
    };
    let mut flags = Map::new();
    for name in [
        "lti_usage_premium",
        "lti_registrations_usage_data_dev",
        "lti_registrations_usage_data_low_usage",
        "lti_asset_processor_tii_migration",
        "lti_registrations_history",
        "lti_dr_registrations_update",
        "lti_edit_json",
    ] {
        let on = fenv.feature_enabled(&target, name).await.map_err(crate::routes::courses::flag_error)?;
        flags.insert(name.into(), Value::Bool(on));
    }
    let on = |name: &str| flags[name].clone();
    let l = shell.locale.as_str();
    let mut env = Map::new();
    env.insert(
        "LTI_USAGE".into(),
        json!({
            "env": "test",
            "region": null,
            "canvasBaseUrl": shell.base_url,
            "firstName": shell.user.short_name(),
            "locale": l,
            "rootAccountId": root_id,
            "rootAccountUuid": root.uuid,
            "isPremiumAccount": on("lti_usage_premium"),
            "flags": {
                "isPremium": on("lti_usage_premium"),
                "isDevelopment": on("lti_registrations_usage_data_dev"),
                "isLowUsageAlerts": on("lti_registrations_usage_data_low_usage"),
            },
        }),
    );
    if let Some(url) = canvas_db::accounts_ext_rows::setting_get(pool, "lti_discover_page_dyn_reg_url")
        .await?
        .filter(|s| !s.trim().is_empty())
    {
        env.insert("dynamicRegistrationUrl".into(), json!(url));
    }
    if on("lti_asset_processor_tii_migration") == Value::Bool(true) {
        let setting = "turnitin_asset_processor_client_id";
        let settings = canvas_policy::facts::Settings::parse(root.settings.as_deref());
        let id = if let Some(s) = settings.str(setting).filter(|s| !s.trim().is_empty()) {
            Some(json!(s))
        } else if let Some(n) = settings.int(setting) {
            Some(json!(n))
        } else {
            canvas_db::accounts_ext_rows::setting_get(pool, setting).await?.filter(|s| !s.trim().is_empty()).map(Value::String)
        };
        if let Some(id) = id {
            env.insert("turnitinAPClientId".into(), id);
        }
    }
    env.insert("LTI_REGISTRATIONS_HISTORY".into(), on("lti_registrations_history"));
    env.insert("LTI_DR_REGISTRATIONS_UPDATE".into(), on("lti_dr_registrations_update"));
    env.insert("LTI_EDIT_JSON".into(), on("lti_edit_json"));
    env.insert("ACCOUNT_GLOBAL_ID".into(), json!(shell.shard * canvas_core::id::IDS_PER_SHARD + account_id));
    env.insert("ACCOUNT_IS_SITE_ADMIN".into(), json!(account_id == shell.site_admin));

    let page = ctx.page(Page {
        title: Some(crate::i18n::t(l, "lti.registrations.index.title", "Apps", &[])),
        active_tab: Some("apps".into()),
        js_bundles: vec!["lti_registrations"],
        css_bundles: vec!["lti_registrations"],
        env,
        remotes: Some(json!({ "ltiUsage": null })),
        content: "\n\n\n\n\n\n<div id=\"reactContent\"></div>\n".into(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}
