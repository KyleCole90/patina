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
    page::serve(app, req, move |req| index_page(req, account_id)).await
}

pub async fn index_path(
    State(app): State<AppState>,
    Path((account_id, _path)): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| index_page(req, account_id)).await
}

async fn index_page(mut req: Req, account_raw: String) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    // `require_account_context`: `api_find(Account.active, ...)`
    let account_id = crate::api::find::account_id(&req.ctx, &account_raw)
        .await?
        .ok_or_else(|| Fallback::not_found_at(ErrorAt::default()))?;
    if account_id == shell.site_admin {
        return Err(Fallback("apps on site_admin"));
    }
    let ctx = AccountShell::load_any_root(&req, &shell, account_id, &["manage_lti_registrations"]).await?;
    // `require_root_account_instrumented_or_sub_account_and_feature_flag`
    if ctx.account.root_account_id.is_some_and(|r| r != 0 && r != account_id) {
        return Err(Fallback("apps on a sub-account"));
    }
    if !ctx.can("manage_lti_registrations") {
        return Err(Fallback("apps unauthorized"));
    }
    let pool = req.ctx.app.db.default_pool();
    let root = canvas_db::accounts_rows::find_account(pool, account_id)
        .await?
        .ok_or(Fallback("apps missing account"))?;
    if canvas_db::accounts_ext_rows::setting_get(pool, "lti_discover_page_dyn_reg_url")
        .await?
        .is_some_and(|v| !v.is_empty())
    {
        return Err(Fallback("apps dynamic registration url setting"));
    }
    let fenv = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let target = Target::account(&fenv, account_id).await.map_err(crate::api::raised::db_err)?;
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
    // `turnitinAPClientId` only when `turnitin_asset_processor_client_id`
    // (the root's setting, else the Setting) is present
    if on("lti_asset_processor_tii_migration") == Value::Bool(true)
        && (root.settings.as_deref().is_some_and(|s| s.contains("turnitin_asset_processor_client_id"))
            || canvas_db::accounts_ext_rows::setting_get(pool, "turnitin_asset_processor_client_id")
                .await?
                .is_some_and(|v| !v.is_empty()))
    {
        return Err(Fallback("apps turnitin asset processor client id"));
    }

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
            "rootAccountId": account_id,
            "rootAccountUuid": root.uuid,
            "isPremiumAccount": on("lti_usage_premium"),
            "flags": {
                "isPremium": on("lti_usage_premium"),
                "isDevelopment": on("lti_registrations_usage_data_dev"),
                "isLowUsageAlerts": on("lti_registrations_usage_data_low_usage"),
            },
        }),
    );
    env.insert("LTI_REGISTRATIONS_HISTORY".into(), on("lti_registrations_history"));
    env.insert("LTI_DR_REGISTRATIONS_UPDATE".into(), on("lti_dr_registrations_update"));
    env.insert("LTI_EDIT_JSON".into(), on("lti_edit_json"));
    env.insert("ACCOUNT_GLOBAL_ID".into(), json!(shell.shard * canvas_core::id::IDS_PER_SHARD + account_id));
    env.insert("ACCOUNT_IS_SITE_ADMIN".into(), json!(false));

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
