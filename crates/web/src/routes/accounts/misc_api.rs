//! `BrandConfigsApiController` (`show`, `show_context`) and
//! `AppCenterController#index`.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, header};
use axum::response::Response;
use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Env, Target};
use canvas_policy::facts::Settings;
use serde_json::{Value, json};

use super::{require_user, resolve_account, strip_json};
use crate::AppState;
use crate::api::{self, Call, Fallback, find};

type Outcome = Result<Response, Fallback>;

/// `GET /api/v1/brand_variables`: skips `require_user`, and allows any origin.
pub async fn brand_variables(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        let account = crate::page::brand::viewer_account(&call.ctx).await?;
        let mut res = brand_json_redirect(&call, account).await?;
        res.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
        Ok(res)
    })
    .await
}

/// `show_context` on an account: `require_user`, then `require_context`.
pub async fn account_brand_variables(State(app): State<AppState>, Path(raw): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(res) = require_user(&call)? {
            return Ok(res);
        }
        let account = match resolve_account(&call, &raw).await? {
            Ok(a) => a,
            Err(res) => return Ok(res),
        };
        brand_json_redirect(&call, account.id).await
    })
    .await
}

/// `show_context` on a course: `require_user`, then `require_context`.
pub async fn course_brand_variables(State(app): State<AppState>, Path(raw): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(res) = require_user(&call)? {
            return Ok(res);
        }
        let course = match active_course(&call, &raw).await? {
            Ok(c) => c,
            Err(res) => return Ok(res),
        };
        brand_json_redirect(&call, course.account_id).await
    })
    .await
}

/// `get_context`'s `api_find(Course.active, params[:course_id])`.
pub(super) async fn active_course(call: &Call, raw: &str) -> Result<Result<canvas_db::nav_tabs::NavCourse, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let Some(id) = find::course_id(call, strip_json(raw)).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    match canvas_db::nav_tabs::course(pool, id).await? {
        Some(c) if c.workflow_state != "deleted" => Ok(Ok(c)),
        Some(_) => {
            find::deleted_course(&call.ctx)?;
            Err(Fallback::NOT_FOUND)
        }
        None => Err(Fallback::NOT_FOUND),
    }
}

/// `redirect_to active_brand_config_url("json")` for the selected account.
async fn brand_json_redirect(call: &Call, account: i64) -> Outcome {
    let ctx = &call.ctx;
    let pool = ctx.app.db.default_pool();
    let env = Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: Some(crate::site_admin::id(ctx).await?),
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    // `@current_user&.prefers_high_contrast?`
    let high_contrast = match ctx.login.as_ref() {
        Some(l) => match Target::load(&env, ContextRef::User(l.user.id)).await? {
            Some(t) => env.feature_enabled(&t, "high_contrast").await?,
            None => false,
        },
        None => false,
    };
    let domain = Target::existing(&env, ContextRef::Account(ctx.domain_root_account.id)).await?;
    let k12 = env.feature_enabled(&domain, "k12").await?;
    let brand = crate::page::brand::resolve(ctx, account, crate::site_admin::id(ctx).await?, high_contrast, k12).await?.active;
    let a = crate::page::assets::get().map_err(Fallback)?;
    let path = match &brand {
        Some(b) => b.url("json", &a.default_brand_md5),
        None => a.default_brand_url("json", high_contrast),
    };
    let res = crate::redirect::found(&format!("{}{path}", call.origin));
    Ok(crate::page::frame_ancestors(res, &crate::routes::modules::default_host(ctx).unwrap_or_default()))
}

/// `app_center#index` on an account: `require_user`, then `require_context`.
pub async fn account_app_center(State(app): State<AppState>, Path(raw): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(res) = require_user(&call)? {
            return Ok(res);
        }
        let account = match resolve_account(&call, &raw).await? {
            Ok(account) => account,
            Err(response) => return Ok(response),
        };
        app_center_apps(&call, account.id, None).await
    })
    .await
}

/// `app_center#index` on a course: `require_user`, then `require_context`.
pub async fn course_app_center(State(app): State<AppState>, Path(raw): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| async move {
        if let Some(res) = require_user(&call)? {
            return Ok(res);
        }
        let course = match active_course(&call, &raw).await? {
            Ok(course) => course,
            Err(response) => return Ok(response),
        };
        app_center_apps(&call, course.account_id, Some(course.id)).await
    })
    .await
}

/// PluginSetting.settings_for_plugin only uses a saved row when enabled.
pub(super) async fn catalog_settings(call: &Call, name: &str) -> Result<Option<Settings>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let row = canvas_db::outcomes_rubrics_rows::plugin_settings_by_name(pool, name).await?;
    Ok(row.filter(|(_, disabled)| *disabled != Some(true)).map(|(yaml,_)| Settings::parse(yaml.as_deref())))
}

/// Cache only parsed successes. Keep credentials out of Redis key names.
pub(super) async fn catalog_get(
    call: &Call, url: &str, authorization: Option<&str>, ttl: i64,
) -> Result<Value, Fallback> {
    use crate::canvas_http::{self, HttpError};
    use crate::routes::auth::redis_client::RedisClient;
    use sha2::{Digest, Sha256};
    let test = call.ctx.app.test_mode;
    let key = format!("canvas:catalog:{:x}", Sha256::digest(url.as_bytes()));
    if !test && let Ok(mut r) = RedisClient::connect(test)
        && let Ok(Some(raw)) = r.get(&key)
        && let Ok(v) = serde_json::from_str(&raw)
    {
        return Ok(v);
    }
    let bearer = authorization.map(|token| format!("Bearer {token}"));
    let res = canvas_http::request_authorized("GET", url, 3, test, bearer.as_deref(), None).await.map_err(|e| {
        let class = match e {
            HttpError::Insecure => "CanvasHttp::InsecureUriError",
            HttpError::Unresolvable => "CanvasHttp::UnresolvableUriError",
            HttpError::CircuitOpen => "CanvasHttp::CircuitBreaker::CircuitOpenError",
            HttpError::TooManyRedirects => "CanvasHttp::TooManyRedirectsError",
            HttpError::OpenTimeout => "Net::OpenTimeout",
            HttpError::ReadTimeout => "Net::ReadTimeout",
            HttpError::Url => "URI::InvalidURIError",
            HttpError::Io(message) => return Fallback::raised("IOError", message),
        };
        Fallback::raised(class, class.to_owned())
    })?;
    let v: Value = serde_json::from_slice(&res.body).map_err(|e| Fallback::raised("JSON::ParserError", e.to_string()))?;
    if authorization.is_some() && !(200..300).contains(&res.status) {
        return Ok(json!({"lp_server_error": true, "code": res.status.to_string(), "errors": v["errors"], "json": v}));
    }
    if !test && let Ok(mut r) = RedisClient::connect(test) {
        let _ = r.setex(&key, ttl, &v.to_string());
    }
    Ok(v)
}

async fn app_center_apps(call: &Call, account: i64, course: Option<i64>) -> Outcome {
    use canvas_db::lti_rows as lti;
    use api::paginate::ruby_to_i;
    let pool = call.ctx.app.db.default_pool();
    let Some(settings) = catalog_settings(call, "app_center").await? else {
        return Ok(call.json(json!({})));
    };
    let base = settings.str("base_url").ok_or_else(|| Fallback::nil_method("empty?"))?;
    if base.is_empty() {
        return Ok(call.json(json!({})));
    }
    let endpoint = settings.str("apps_index_endpoint").ok_or_else(|| Fallback::raised(
        "URI::InvalidURIError", "bad URI (is not URI?): nil".into()))?;
    let chain = lti::account_chain(pool, account).await?;
    let inherited = chain.iter().find_map(|a| {
        let settings = Settings::parse(a.settings.as_deref());
        settings.str("app_center_access_token").filter(|s| !s.trim().is_empty()).map(str::to_owned)
    });
    let token = inherited.as_deref().or_else(|| settings.str("token"));
    let page = call.params.get("page").map_or(1, ruby_to_i);
    let size = call.params.get("per_page").map_or(72, ruby_to_i).clamp(1,72);
    let offset = (i128::from(page) - 1) * i128::from(size);
    let (path, query) = endpoint.split_once('?').unwrap_or((endpoint, ""));
    let url = {
    let mut params = form_urlencoded::Serializer::new(String::new());
    params.extend_pairs(form_urlencoded::parse(query.as_bytes()));
    if let Some(token) = token {
        params.append_pair("access_token", token);
    } else {
        params.append_key_only("access_token");
    }
    format!("{base}{path}?{}&offset={offset}", params.finish())
    };
    // AppCenter::AppApi rescues transport errors and malformed JSON.
    let Ok(mut data) = catalog_get(call, &url, None, 300).await else {
        return Ok(call.json(json!({})));
    };
    let more = data["meta"]["next"].as_bool().unwrap_or(!data["meta"]["next"].is_null())
        || data["objects"].as_array().is_some_and(|v| v.len() > size as usize);
    let Some(mut apps) = map_apps(&mut data, size as usize)? else {
        return Ok(call.json(data));
    };
    let accounts: Vec<_> = chain.iter().map(|a| a.id).collect();
    let tools = lti::list_active_tools_for_contexts(pool, course.as_slice(), &accounts, &[]).await?;
    for tool in tools {
        if let Some(id) = tool.app_center_id.or(tool.tool_id)
            && let Some(app) = apps.iter_mut().find(|app| app["short_name"].as_str() == Some(&id))
        {
            app["is_installed"] = json!(true);
        }
    }
    let context = course.map_or_else(|| format!("accounts/{account}"), |id| format!("courses/{id}"));
    let base = format!("{}/api/v1/{context}/app_center/apps", call.origin);
    let next = more.then(|| page.saturating_add(1)).or_else(|| data["meta"]["next_page"].as_i64());
    let pager = api::paginate::Page { current: page.into(), per_page: size, total: next.unwrap_or(page).saturating_mul(size) };
    let link = pager.links(&base, &call.params).into_iter()
        .filter(|(rel,_)| *rel != "last").map(|(rel,url)| format!("<{url}>; rel=\"{rel}\"")).collect::<Vec<_>>().join(",");
    Ok(api::with_link(call.json(Value::Array(apps)), &link))
}

/// Both v1 and v2 catalogs are exposed in the v2 shape.
fn map_apps(data: &mut Value, size: usize) -> Result<Option<Vec<Value>>, Fallback> {
    if let Some(apps) = data["lti_apps"].as_array() {
        let mut apps = apps.clone();
        for app in &mut apps {
            let tags = app.get_mut("tags").map(Value::take).unwrap_or_default();
            if let Some(obj) = app.as_object_mut() {
                obj.remove("tags");
            }
            for tag in tags.as_array().ok_or_else(|| Fallback::nil_method("each"))? {
                let key = match tag["context"].as_str() {
                    Some("category") => "categories",
                    Some("extension") => "extensions",
                    Some("education_level") => "levels",
                    _ => "custom_tags",
                };
                if app[key].is_null() {
                    app[key] = json!([]);
                }
                if let Some(values) = app[key].as_array_mut() {
                    values.push(tag["name"].clone());
                }
            }
        }
        return Ok(Some(apps));
    }
    let Some(objects) = data["objects"].as_array() else { return Ok(None); };
    let mut apps: Vec<_> = objects.iter().take(size).cloned().collect();
    for app in &mut apps {
        for (from, to) in [
            ("description","short_description"), ("id","short_name"), ("banner_url","banner_image_url"),
            ("logo_url","logo_image_url"), ("icon_url","icon_image_url"), ("config_url","config_xml_url"),
            ("avg_rating","average_rating"), ("ratings_count","total_ratings"),
        ] {
            app[to] = app[from].clone();
        }
        app["requires_secret"] = json!(app["any_key"].is_null() || app["any_key"] == false);
        if let Some(options) = app.get_mut("config_options").and_then(Value::as_array_mut) {
            for option in options {
                option["param_type"] = option["type"].clone();
                option["is_required"] = option["required"].clone();
            }
        }
    }
    Ok(Some(apps))
}

#[cfg(test)]
mod catalog_table_tests {
    use super::*;

    #[test]
    fn catalog_tags_and_legacy_names() {
        let mut v2 = json!({"lti_apps": [{"tags": [
            {"context": "category", "name": "Authoring"},
            {"context": "other", "name": "Other"}
        ]}]});
        let apps = map_apps(&mut v2, 1).unwrap().unwrap();
        assert_eq!(apps[0], json!({"categories":["Authoring"], "custom_tags":["Other"]}));
        let mut v1 = json!({"objects":[
            {"id":"Writer", "any_key":true, "config_options":[{"required":true,"type":"text"}]}, {}
        ]});
        let apps = map_apps(&mut v1, 1).unwrap().unwrap();
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0]["short_name"], "Writer");
        assert_eq!(apps[0]["config_options"][0]["param_type"], "text");
        assert_eq!(apps[0]["requires_secret"], false);
    }
}
