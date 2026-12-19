//! `GET /courses/:course_id/external_tools/:id/eula_launch`
//! (`Lti::EulaLaunchController#launch_eula`): the LTI 1.3 login-initiation
//! form for an `LtiEulaRequest`. The id_token claims are cached in Redis
//! under a random verifier, as `Lti::RedisMessageClient#cache_launch` does,
//! so Rails' `/api/lti/authorize` can sign them.

pub use canvas_web_core::routes::lti::launches::eula::*;
use serde_json::{Map, Value, json};

use super::super::crypto::{RedisClient, random_hex, random_uuid_v4, sign_jwt_hs256};
use super::*;
use super::variables::Vars13;
use crate::page::Req;

pub async fn course_eula_launch(
    State(app): State<AppState>,
    Path((course_id, tool_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| async move { eula_launch(req, "Course", course_id, tool_id).await }).await
}

pub async fn account_eula_launch(
    State(app): State<AppState>,
    Path((account_id, tool_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| async move { eula_launch(req, "Account", account_id, tool_id).await }).await
}

pub(super) enum CtxShell {
    Course(CourseShell),
    Account(AccountShell),
}

async fn eula_launch(req: Req, kind: &'static str, raw_ctx_id: String, raw_tool_id: String) -> Result<Response, Fallback> {
    // `ApplicationController`'s `require_user` runs first
    let Some(login) = req.ctx.login.as_ref() else {
        return Err(Fallback::LOGIN_REQUIRED);
    };
    let pool = req.ctx.app.db.default_pool();
    let shard = canvas_db::default_shard_id(pool).await?;
    let cid = parse_local_id(&raw_ctx_id, shard)?;
    let tid = parse_local_id(&raw_tool_id, shard)?;
    // before_actions: require_tool, require_context, require_feature_enabled,
    // require_access_to_context, require_1_3_tool
    let Some(tool) = db::find_external_tool(pool, tid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let shell = Shell::load(&req).await?;
    let (c, cshell) = if kind == "Course" {
        let Some(course) = db::find_course(pool, cid).await?.filter(|c| c.workflow_state != "deleted") else {
            return Err(Fallback::NOT_FOUND);
        };
        let cshell = CourseShell::load(&req, &shell, cid, &["read"]).await?;
        let c = LaunchCtx {
            kind,
            id: course.id,
            name: course.name.clone(),
            label: course.course_code.clone(),
            lti_context_id: course.lti_context_id.clone(),
            account_id: course.account_id,
            root_account_id: course.root_account_id,
        };
        (c, CtxShell::Course(cshell))
    } else {
        let Some(account) = db::find_account(pool, cid).await? else {
            return Err(Fallback::NOT_FOUND);
        };
        if account.workflow_state == "deleted" {
            return Err(Fallback::NOT_FOUND);
        }
        let ashell = AccountShell::load(&req, &shell, cid, &[]).await?;
        let c = LaunchCtx {
            kind,
            id: account.id,
            name: account.name.clone(),
            label: None,
            lti_context_id: account.lti_context_id.clone(),
            account_id: account.id,
            root_account_id: account.root_account_id.filter(|r| *r != 0 && account.parent_account_id.is_some()).unwrap_or(account.id),
        };
        (c, CtxShell::Account(ashell))
    };
    let root_ref = canvas_db::feature_flags::ContextRef::Account(c.root_account_id);
    if !page_flag_enabled(&req, &shell, root_ref, "lti_asset_processor").await? {
        // `require_feature_enabled`: `not_found` after `get_context`
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new(kind, c.id, None)));
    }
    if let CtxShell::Course(cs) = &cshell {
        if !cs.can("read") {
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
                page_no_cache: true, ..crate::page::error_pages::ErrorAt::new("Course", cid, None)
            }));
        }
    }
    if tool.lti_version != "1.3" {
        let mut res = (StatusCode::BAD_REQUEST, "Only LTI 1.3 tools support this launch").into_response();
        res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
        return Ok(res);
    }
    // `Lti::LogService`: `PandataEvents.send_event` does nothing unless
    // Pandata is configured, which a test server never is
    let installation = Installation::load(pool, &tool, c.kind, c.id).await?;
    let settings = parse_settings(tool.settings.as_deref())?;
    // ContextClaim is built before reading the tool's custom fields.
    let ctx_opaque_id = if tool.developer_key_id.is_some() {
        context_opaque_id(&req.ctx, &c, shard).await?
    } else {
        // An absent developer key raises on global_id first.
        return Err(Fallback::raised("NoMethodError", "undefined method 'global_id' for nil".into()));
    };
    let LoginKey { dk_id, login_url, iss } = login_key(pool, &tool, &settings, LaunchUrl::Placement(None), None).await?;
    let eula = settings
        .get("message_settings")
        .and_then(Value::as_array)
        .and_then(|a| a.iter().find(|m| m.get("type").and_then(Value::as_str) == Some("LtiEulaRequest")))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let target_link_uri = match eula.get("target_link_uri").filter(|v| !v.is_null()) {
        Some(v) => super::super::reg_services::ruby_to_s(v),
        None => launch_url_13(&tool, &settings, None)?,
    };
    // `unexpanded_custom_parameters`: the tool's custom fields plus the EULA's
    let mut custom = Map::new();
    let vars = Vars13::load(&req.ctx, &req.params, Some(&shell), &shell.default_host, &c, login.user.id, &tool, &settings, &req.base_url(), None, None).await?;
    let expand = |v: &Value| vars.expand(v);
    tool_custom_fields(&settings, &mut custom, &vars)?;
    // `eula_custom_fields`: values `to_s`
    if let Some(fields) = eula.get("custom_fields").and_then(Value::as_object) {
        for (k, v) in fields {
            let v = Value::String(super::super::reg_services::ruby_to_s(v));
            custom.insert(k.clone(), expand(&v)?);
        }
    }

    // `Lti::ToolFinder.associated_1_1_tool`
    let contexts = match c.kind {
        "Course" => super::super::tool_finder::course_contexts(pool, c.id, c.account_id).await?,
        _ => super::super::tool_finder::account_contexts(pool, c.id).await?,
    };
    let assoc = super::super::tool_finder::associated_1_1_tool(pool, &tool, &contexts, Some(&target_link_uri)).await?;

    let now = req.ctx.clock.now().timestamp();
    let user = &login.user;
    let (lti_id, user_ctx_id) = db::user_lti_ids(pool, user.id).await?;
    let sub = match db::find_past_lti_user_id(pool, user.id, c.kind, c.id).await? {
        Some(old) => Some(old),
        None => lti_id.clone(),
    };
    let course_id = (c.kind == "Course").then_some(c.id);
    let roles = all_roles_lti13(pool, user.id, course_id, c.account_id, c.root_account_id).await?;
    let dk_global = (canvas_db::shards::global_id(shard, dk_id)).to_string();
    let deployment_id = installation.deployment_id(&req.ctx, tool.id, shard, &ctx_opaque_id).await?;
    super::eula::validate_message(&iss, &target_link_uri)?;
    let host = &shell.default_host;

    let mut payload = Map::new();
    payload.insert(format!("{CLAIM}message_type"), json!("LtiEulaRequest"));
    payload.insert(format!("{CLAIM}version"), json!("1.3.0"));
    payload.insert("aud".into(), json!(dk_global));
    payload.insert("azp".into(), json!(dk_global));
    payload.insert(format!("{CLAIM}deployment_id"), json!(deployment_id));
    payload.insert("exp".into(), json!(now + 3600));
    payload.insert("iat".into(), json!(now));
    payload.insert("iss".into(), json!(iss));
    payload.insert("nonce".into(), json!(random_uuid_v4()));
    payload.insert("sub".into(), json!(sub));
    payload.insert(format!("{CLAIM}target_link_uri"), json!(target_link_uri));
    // `add_context_claims!`: `label` only for a course
    let mut context_claim = Map::new();
    context_claim.insert("id".into(), json!(ctx_opaque_id));
    if c.kind == "Course" {
        context_claim.insert("label".into(), json!(c.label));
    }
    context_claim.insert("title".into(), json!(c.name));
    let ctx_type = if c.kind == "Course" { "http://purl.imsglobal.org/vocab/lis/v2/course#CourseOffering" } else { "Account" };
    context_claim.insert("type".into(), json!([ctx_type]));
    payload.insert(format!("{CLAIM}context"), Value::Object(context_claim));
    payload.insert(format!("{CLAIM}roles"), json!(roles));
    payload.insert(format!("{CLAIM}custom"), Value::Object(custom));
    // `include_lti1p1_claims?`
    let ids_differ = user_ctx_id.as_ref().is_some_and(|c| Some(c) != lti_id.as_ref());
    if ids_differ || assoc.is_some() {
        payload.insert(format!("{CLAIM}lti1p1"), json!({ "user_id": user_ctx_id }));
    }
    payload.insert(
        format!("{CLAIM}eulaservice"),
        json!({
            "url": format!("http://{host}/api/lti/asset_processor_eulas/{}", tool.id),
            "scope": [EULA_USER_SCOPE, EULA_DEPLOYMENT_SCOPE],
        }),
    );
    let cached = json!({
        "post_payload": Value::Object(payload),
        "assoc_tool_data": {
            "shared_secret": assoc.as_ref().map(|t| t.shared_secret.clone()),
            "consumer_key": assoc.as_ref().map(|t| t.consumer_key.clone()),
        },
    });

    // `cache_launch` then the `lti_message_hint` JWT
    let verifier = random_hex(64);
    let mut redis = RedisClient::connect().ok_or_else(|| crate::routes::auth::redis_client::unreachable(req.ctx.app.test_mode))?;
    redis.setex(&format!("{}:{ID_TOKEN_PREFIX}{verifier}", c.kind), CACHE_TTL, &cached.to_string()).map_err(|err| err.raised(req.ctx.app.test_mode))?;
    let jwt_key = crate::security_yml::jwt_encryption_key()?;
    let hint = sign_jwt_hs256(
        &json!({
            "verifier": verifier,
            "canvas_domain": host,
            "context_type": c.kind,
            "context_id": canvas_db::shards::global_id(shard, c.id),
            "canvas_locale": "en",
            "include_storage_target": true,
            "exp": now + HINT_LIFESPAN,
        }),
        jwt_key,
    );
    // `login_hint`: `opaque_identifier_for(user, context:)`, saved if unset
    let login_hint = match db::find_past_lti_id(pool, user.id, c.kind, c.id).await? {
        Some(old) => old,
        None => match user_ctx_id {
            Some(id) => id,
            None => {
                let key = req.ctx.app.encryption_keys.current();
                let id = hmac_sha1_hex(&format!("user_{}", canvas_db::shards::global_id(shard, user.id)), key);
                db::set_user_lti_context_id(pool, user.id, &id, req.ctx.clock.now_naive()).await?;
                id
            }
        },
    };
    let params: Vec<(String, String)> = vec![
        ("iss".into(), iss_value(&cached)),
        ("login_hint".into(), login_hint),
        ("client_id".into(), dk_global.clone()),
        ("lti_deployment_id".into(), deployment_id),
        ("target_link_uri".into(), target_link_uri),
        ("lti_message_hint".into(), hint),
        ("canvas_environment".into(), "prod".into()),
        ("canvas_region".into(), "not_configured".into()),
        ("lti_storage_target".into(), "post_message_forwarding".into()),
    ];

    render_launch_page(&req, &shell, cshell, &tool, &settings, &login_url, &params, c.kind, c.id).await
}

/// The borderless page `Lti::AppUtil.display_template("borderless")`
/// renders around a 1.3 login-initiation form.
#[allow(clippy::too_many_arguments)]
pub(super) async fn render_launch_page(
    req: &Req,
    shell: &Shell,
    cshell: CtxShell,
    tool: &ExternalToolRow,
    settings: &Map<String, Value>,
    login_url: &str,
    params: &[(String, String)],
    ctx_kind: &str,
    ctx_id: i64,
) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let label = label_for(tool, settings, None, "en");
    let analytics_id = tool.tool_id.clone().unwrap_or_else(|| host_of_url(login_url).unwrap_or_else(|| "unknown".into()));
    let html = render_lti_message_html(
        login_url,
        params.iter().map(|(k, v)| (k.as_str(), v.as_str())),
        None,
        &random_uuid_v4(),
        "self",
        &analytics_id,
        &path_of_url(login_url),
        "tool_launch",
        &label,
        "100%",
        "100%",
    );
    let mut page = Page::default();
    page.title = Some(label);
    page.js_bundles.push("external_tools_show");
    let enhanced = page_flag_enabled(req, shell, canvas_db::feature_flags::ContextRef::Account(shell.site_admin), "enhanced_rubrics_assignments").await?
        && page_flag_enabled(req, shell, match ctx_kind { "Course" => canvas_db::feature_flags::ContextRef::Course(ctx_id), _ => canvas_db::feature_flags::ContextRef::Account(ctx_id) }, "enhanced_rubrics").await?;
    if !enhanced {
        page.js_bundles.push("edit_rubric");
    }
    let delay_key = format!("interop_8200_delay_form_submit_{}", shell.global_id(shell.root.id));
    if let Some(delay) = canvas_db::settings::get(pool, &delay_key).await?.filter(|s| !s.is_empty()) {
        page.env.insert("LTI_FORM_SUBMIT_DELAY".into(), json!(delay));
    }
    let mut page = match cshell {
        CtxShell::Course(cs) => cs.page(page),
        CtxShell::Account(a) => a.page(page),
    };
    page.borderless_lti = true;
    // `js_env` runs only from the view (`lti/_launch_iframe`)
    page.js_env_from_view = true;
    page.content = html;
    page::render(req, shell, page).await
}

fn iss_value(cached: &Value) -> String {
    cached["post_payload"]["iss"].as_str().unwrap_or_default().to_string()
}
