//! LearnPlatformController skips require_user and does not load the account.
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::json;

use super::misc_api::{catalog_get, catalog_settings};
use crate::AppState;
use crate::api::{self, Call, Fallback, Param};

enum Endpoint {
    Categories,
    Filters,
    Products,
    Product(String),
    Organization(String),
    CustomFilters,
}

pub async fn products_categories(State(app): State<AppState>, req: Request) -> Response {
    serve(app, req, Endpoint::Categories).await
}

pub async fn filters(State(app): State<AppState>, req: Request) -> Response {
    serve(app, req, Endpoint::Filters).await
}

pub async fn show(State(app): State<AppState>, Path((_, id)): Path<(String, String)>, req: Request) -> Response {
    serve(app, req, Endpoint::Product(id)).await
}

pub async fn organization(State(app): State<AppState>, Path((_, id)): Path<(String, String)>, req: Request) -> Response {
    serve(app, req, Endpoint::Organization(id)).await
}

pub async fn custom_filters(State(app): State<AppState>, req: Request) -> Response {
    serve(app, req, Endpoint::CustomFilters).await
}

pub async fn index(State(app): State<AppState>, req: Request) -> Response {
    serve(app, req, Endpoint::Products).await
}

async fn serve(app: AppState, req: Request, endpoint: Endpoint) -> Response {
    api::serve(app, req, move |call| async move {
        crate::after_write::note_no_context();
        if matches!(endpoint, Endpoint::Products) {
            match call.params.value("q") {
                Some(Param::Hash(_)) => {}
                None | Some(Param::Null) => return Err(Fallback::nil_method("[]=")),
                Some(Param::Str(_) | Param::List(_)) => {
                    return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()));
                }
                Some(other) => return Err(Fallback::no_method_on("[]=", other)),
            }
        } else if matches!(endpoint, Endpoint::Organization(_))
            && let Some(q) = call.params.value("q")
            && !matches!(q, Param::Null | Param::Hash(_))
        {
            return Err(Fallback::no_method_on("to_unsafe_h", q));
        }
        products(&call, endpoint).await
    })
    .await
}

async fn products(call: &Call, endpoint: Endpoint) -> Result<Response, Fallback> {
    let Some(settings) = catalog_settings(call, "learnplatform").await? else {
        return Ok(call.json(json!({})));
    };
    let credential = |name: &str| {
        canvas_core::security::decrypt_password(
            settings.str(&format!("{name}_enc"))?, settings.str(&format!("{name}_salt"))?,
            "instructure_plugin_setting", &call.ctx.app.encryption_keys,
        )
    };
    // PluginSetting marks the row invalid when decryption fails.
    let (Some(issuer), Some(secret)) = (credential("jwt_issuer"), credential("jwt_secret")) else {
        return Ok(call.json(json!({})));
    };
    let mut params = Vec::new();
    let pair = |key: &str, val: &str| format!("{}={}", api::params::cgi_escape(key), api::params::cgi_escape(val));
    if matches!(endpoint, Endpoint::Products | Endpoint::Organization(_)) {
        params.push(pair("page", call.params.get("page").unwrap_or("1")));
        params.push(pair("per_page", call.params.get("per_page").unwrap_or("20")));
        let query = call.params.to_query(&[]);
        params.extend(query.split('&').filter(|part| part.starts_with("q%5B")
            && (!matches!(endpoint, Endpoint::Products) || !part.starts_with("q%5Bcanvas_integrated_only%5D=")))
            .map(str::to_owned));
        if matches!(endpoint, Endpoint::Products) {
            params.push(pair("q[canvas_integrated_only]", "true"));
        }
    }
    if !matches!(endpoint, Endpoint::Organization(_) | Endpoint::CustomFilters) {
        let locale = api::locale::infer(&call.ctx, api::locale::Context::None).await?;
        if locale != "en" {
            params.push(pair("translate_lang", &locale));
        }
    }
    let path = match endpoint {
        Endpoint::Products => "tools".into(),
        Endpoint::Categories => "tools_by_display_group".into(),
        Endpoint::Filters => "tools_filters".into(),
        Endpoint::Product(id) => format!("tools/{}", api::params::cgi_escape(&id)),
        Endpoint::Organization(id) => format!("organizations/{}/tools", api::params::cgi_escape(&id)),
        Endpoint::CustomFilters => format!("organizations/{}/tools_filters",
            api::params::cgi_escape(call.params.get("salesforce_id").unwrap_or(""))),
    };
    let mut url = format!("{}/api/v2/lti/{path}", settings.str("base_url").unwrap_or_default());
    if !params.is_empty() {
        params.sort_by(|a,b| a.split('=').next().cmp(&b.split('=').next()));
        url.push('?');
        url.push_str(&params.join("&"));
    }
    let payload = json!({"iss": issuer, "exp": call.ctx.clock.now().timestamp() + 3600});
    let token = crate::page::services_jwt::sign_hs256_jws(&payload, secret.as_bytes());
    let data = catalog_get(call, &url, Some(&token), 3600).await?;
    if data["lp_server_error"] == true {
        return Ok(call.enc.render(StatusCode::INTERNAL_SERVER_ERROR, data));
    }
    Ok(call.json(data))
}
