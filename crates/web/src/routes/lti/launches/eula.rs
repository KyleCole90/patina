//! `GET /courses/:course_id/external_tools/:id/eula_launch`
//! (`Lti::EulaLaunchController#launch_eula`): the LTI 1.3 login-initiation
//! form for an `LtiEulaRequest`. The id_token claims are cached in Redis
//! under a random verifier, as `Lti::RedisMessageClient#cache_launch` does,
//! so Rails' `/api/lti/authorize` can sign them.

use serde_json::{Map, Value, json};

use super::super::crypto::{RedisClient, random_hex, random_uuid_v4, sign_jwt_hs256};
use super::*;
use super::variables::Vars13;
use crate::page::Req;

/// `Lti::RedisMessageClient::LTI_1_3_PREFIX`, `TTL` and the hint lifespan.
pub(super) const ID_TOKEN_PREFIX: &str = "external_tool:id_token:";
pub(super) const CACHE_TTL: i64 = 300;
pub(super) const HINT_LIFESPAN: i64 = 300;

pub(in crate::routes::lti) const EULA_USER_SCOPE: &str = "https://purl.imsglobal.org/spec/lti/scope/eula/user";
pub(in crate::routes::lti) const EULA_DEPLOYMENT_SCOPE: &str = "https://purl.imsglobal.org/spec/lti/scope/eula/deployment";
pub(in crate::routes::lti) const CLAIM: &str = "https://purl.imsglobal.org/spec/lti/claim/";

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

/// The launch context (`Course` or `Account`).
pub(in crate::routes::lti) struct LaunchCtx {
    pub kind: &'static str,
    pub id: i64,
    pub name: String,
    pub label: Option<String>,
    pub lti_context_id: Option<String>,
    pub account_id: i64,
    pub root_account_id: i64,
}

impl LaunchCtx {
    pub(in crate::routes::lti) fn course(course: &db::CourseRow) -> Self {
        LaunchCtx {
            kind: "Course",
            id: course.id,
            name: course.name.clone(),
            label: course.course_code.clone(),
            lti_context_id: course.lti_context_id.clone(),
            account_id: course.account_id,
            root_account_id: course.root_account_id,
        }
    }

    pub(in crate::routes::lti) fn claim(&self, opaque_id: &str) -> Value {
        let mut claim = json!({"id": opaque_id, "title": self.name, "type": ["Account"]});
        if self.kind == "Group" {
            claim["type"] = json!(["http://purl.imsglobal.org/vocab/lis/v2/course#Group"]);
        }
        if self.kind == "Course" {
            claim["label"] = json!(self.label);
            claim["type"] = json!(["http://purl.imsglobal.org/vocab/lis/v2/course#CourseOffering"]);
        }
        claim
    }
}

pub(super) enum CtxShell {
    Course(CourseShell),
    Account(AccountShell),
}

/// What a 1.3 login request takes from the tool's key: its `client_id`
/// (`global_developer_key_id`), `adapter.launch_url` (`login_or_launch_url`)
/// and the `iss`.
pub(super) struct LoginKey {
    pub dk_id: i64,
    pub login_url: String,
    pub iss: String,
}

/// What a 1.3 launch posts to when its key has no `oidc_initiation_url`.
pub(super) enum LaunchUrl<'a> {
    /// the adapter's `launch_url`: `opts[:resource_type]` (nil for EULA and
    /// asset processor launches)
    Placement(Option<&'a str>),
    /// `preferred_launch_url:`, as a content tag launch passes
    Preferred(&'a str),
}

pub(super) async fn login_key(
    pool: &canvas_db::PgPool,
    tool: &ExternalToolRow,
    settings: &Map<String, Value>,
    launch: LaunchUrl<'_>,
    resource: Option<(&crate::ctx::Ctx, &LaunchCtx)>,
) -> Result<LoginKey, Fallback> {
    let dk = match tool.developer_key_id {
        Some(id) => db::find_developer_key(pool, id).await?,
        None => None,
    };
    let Some(dk) = dk else {
        // ResourceLinkRequest sets its link id before reading the key's
        // service scopes. Other messages first read the audience.
        let method = if let Some((ctx, context)) = resource {
            context_opaque_id(ctx, context, canvas_db::default_shard_id(pool).await?).await?;
            "scopes"
        } else {
            "global_id"
        };
        return Err(Fallback::raised("NoMethodError", format!("undefined method '{method}' for nil")));
    };
    let dk_id = dk.id;
    // `settings.dig("oidc_initiation_urls", region)`: the region is unset
    // (`canvas_region` "not_configured"), so a hash never matches
    if let Some(regions) = settings.get("oidc_initiation_urls").filter(|v| !v.is_object() && !v.is_null()) {
        let message = match regions {
            Value::Array(_) => "no implicit conversion of nil into Integer",
            Value::String(_) => "String does not have #dig method",
            Value::Bool(true) => "TrueClass does not have #dig method",
            Value::Bool(false) => "FalseClass does not have #dig method",
            Value::Number(n) if n.is_f64() => "Float does not have #dig method",
            _ => "Integer does not have #dig method",
        };
        return Err(Fallback::raised("TypeError", message.into()));
    }
    // `login_or_launch_url`: `lti_1_3_login_url`, else the tool's `launch_url`
    let login_url = match dk.oidc_initiation_url {
        Some(u) => u,
        None => match launch {
            LaunchUrl::Preferred(u) => u.to_string(),
            LaunchUrl::Placement(resource_type) => launch_url_13(tool, settings, resource_type)?,
        },
    };
    let iss = crate::security_yml::lti_iss().unwrap_or_default().to_string();
    Ok(LoginKey { dk_id, login_url, iss })
}

/// `JwtMessage#generate_post_payload_message` calls `validate!` after
/// computing the context and deployment identifiers.
pub(super) fn validate_message(iss: &str, target: &str) -> Result<(), Fallback> {
    let mut errors = Vec::new();
    if iss.trim().is_empty() {
        errors.push("Iss can't be blank");
    }
    if target.trim().is_empty() {
        errors.push("Target link uri can't be blank");
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(Fallback::raised("ActiveModel::ValidationError", format!("Validation failed: {}", errors.join(", "))))
    }
}

/// `ContextExternalTool#launch_url(extension_type:)` for a 1.3 tool
/// (no environment overrides): the placement's `target_link_uri`, else its
/// `url`, else the tool's `url`. With no placement, the top-level settings.
pub(super) fn launch_url_13(tool: &ExternalToolRow, settings: &Map<String, Value>, resource_type: Option<&str>) -> Result<String, Fallback> {
    let truthy = |v: Option<&Value>| v.filter(|v| !v.is_null() && **v != Value::Bool(false)).cloned();
    let picked = match resource_type {
        None => truthy(settings.get("target_link_uri")).or_else(|| truthy(settings.get("url"))),
        // `extension_setting(type, :target_link_uri)` defaults to `url`
        Some(t) => truthy(Some(&crate::routes::lti::settings::extension_setting_prop(tool, settings, t, "target_link_uri"))),
    };
    match picked {
        Some(value) => Ok(super::super::reg_services::ruby_to_s(&value)),
        None => Ok(tool.url.clone().unwrap_or_default()),
    }
}

/// `Lti::SubstitutionsHelper#all_roles("lti1_3")`.
pub(in crate::routes::lti) async fn all_roles_lti13(
    pool: &canvas_db::PgPool,
    user_id: i64,
    course_id: Option<i64>,
    account_id: i64,
    root_account_id: i64,
) -> Result<Vec<String>, Fallback> {
    let chain = db::account_chain(pool, account_id).await?;
    let chain_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let f = db::user_lti_role_facts(pool, user_id, course_id, &chain_ids, root_account_id).await?;
    const V2: &str = "http://purl.imsglobal.org/vocab/lis/v2/";
    let mut roles: Vec<String> = Vec::new();
    for t in &f.course_enrollment_types {
        let mapped: &[&str] = match t.as_str() {
            "StudentEnrollment" => &["membership#Learner"],
            "StudentViewEnrollment" => &["membership#Learner", "TESTUSER"],
            "TeacherEnrollment" => &["membership#Instructor"],
            "TaEnrollment" => &["membership/Instructor#TeachingAssistant", "membership#Instructor"],
            "DesignerEnrollment" => &["membership#ContentDeveloper"],
            "ObserverEnrollment" => &["membership#Mentor"],
            _ => &[],
        };
        roles.extend(mapped.iter().map(|m| m.to_string()));
    }
    // `user.roles(root_account, true)`
    roles.push("system/person#User".into());
    let root_types = &f.root_active_enrollment_types;
    if root_types.iter().any(|t| t == "StudentEnrollment" || t == "StudentViewEnrollment") {
        roles.push("institution/person#Student".into());
    }
    // `fake_student`: the Student View user
    if root_types.iter().any(|t| t == "StudentViewEnrollment") {
        roles.push("TESTUSER".into());
    }
    if root_types.iter().any(|t| t == "TeacherEnrollment" || t == "TaEnrollment" || t == "DesignerEnrollment") {
        roles.push("institution/person#Instructor".into());
    }
    if f.has_root_account_admin {
        roles.push("institution/person#Administrator".into());
    }
    if f.is_site_admin {
        roles.push("system/person#SysAdmin".into());
    }
    let mut out: Vec<String> = roles
        .into_iter()
        .map(|r| if r == "TESTUSER" { "http://purl.imsglobal.org/vocab/lti/system/person#TestUser".into() } else { format!("{V2}{r}") })
        .collect();
    out.sort();
    out.dedup();
    Ok(out)
}

/// `Lti::V1p1::Asset.opaque_identifier_for(context)`, saving the id if unset.
pub(super) async fn context_opaque_id(ctx: &crate::ctx::Ctx, c: &LaunchCtx, shard: i64) -> Result<String, Fallback> {
    if let Some(id) = &c.lti_context_id {
        return Ok(id.clone());
    }
    let key = ctx.app.encryption_keys.current();
    let id = hmac_sha1_hex(&format!("{}_{}", c.kind.to_ascii_lowercase(), shard * IDS_PER_SHARD + c.id), key);
    let (pool, now) = (ctx.app.db.default_pool(), ctx.clock.now_naive());
    if c.kind == "Course" {
        db::set_course_lti_context_id(pool, c.id, &id, now).await?;
    } else if c.kind == "Group" {
        canvas_db::lti_ags::set_group_lti_context_id(pool, c.id, &id, now).await?;
    } else {
        db::set_account_lti_context_id(pool, c.id, &id, now).await?;
    }
    Ok(id)
}

/// ContextExternalTool#deployment_id uses the installation context. In
/// particular, a course launch of an inherited tool uses the account id.
/// Resolve it before starting the opaque-id writes.
pub(super) enum Installation {
    Here,
    Elsewhere(LaunchCtx),
    Missing,
}

impl Installation {
    pub(super) async fn load(
        pool: &canvas_db::PgPool, tool: &ExternalToolRow, kind: &str, id: i64,
    ) -> Result<Self, Fallback> {
        let context = match (tool.context_type.as_deref(), tool.context_id) {
            (Some(k), Some(i)) if k == kind && i == id => return Ok(Self::Here),
            (Some("Account"), Some(i)) => db::find_account(pool, i).await?.map(|a| LaunchCtx {
                kind: "Account", id: i, name: a.name, label: None, lti_context_id: a.lti_context_id,
                account_id: i, root_account_id: a.root_account_id.filter(|r| *r != 0).unwrap_or(i),
            }),
            (Some("Course"), Some(i)) => db::find_course(pool, i).await?.map(|c| LaunchCtx {
                kind: "Course", id: i, name: c.name, label: c.course_code, lti_context_id: c.lti_context_id,
                account_id: c.account_id, root_account_id: c.root_account_id,
            }),
            _ => None,
        };
        Ok(context.map_or(Self::Missing, Self::Elsewhere))
    }

    pub(super) async fn deployment_id(
        &self, ctx: &crate::ctx::Ctx, tool_id: i64, shard: i64, here: &str,
    ) -> Result<String, Fallback> {
        let opaque = match self {
            Self::Here => here.to_string(),
            Self::Elsewhere(other) => context_opaque_id(ctx, other, shard).await?,
            // Asset.opaque_identifier_for(nil) is nil, interpolated as "".
            Self::Missing => String::new(),
        };
        Ok(format!("{tool_id}:{opaque}").chars().take(255).collect())
    }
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
    let dk_global = (shard * IDS_PER_SHARD + dk_id).to_string();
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
            "context_id": shard * IDS_PER_SHARD + c.id,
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
                let id = hmac_sha1_hex(&format!("user_{}", shard * IDS_PER_SHARD + user.id), key);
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

/// `Lti::EulaUiService.eula_launch_urls(user:, assignment:)`: the EULA
/// launches a student still has to accept, for the assignment page's ENV.
/// The caller checks the root account's `lti_asset_processor` flag.
pub(crate) async fn eula_launch_urls(
    pool: &canvas_db::PgPool,
    host: &str,
    user_id: i64,
    assignment_id: i64,
) -> Result<Value, Fallback> {
    let tools = canvas_db::lti13_launch::asset_processor_tools(pool, assignment_id, user_id).await?;
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for t in tools {
        if seen.contains(&t.id) {
            continue;
        }
        seen.push(t.id);
        let settings = parse_settings(t.settings.as_deref())?;
        // `eula_enabled?`: the first `LtiEulaRequest` message setting's `enabled`
        let enabled = settings
            .get("message_settings")
            .and_then(Value::as_array)
            .and_then(|a| a.iter().find(|m| m.get("type").and_then(Value::as_str) == Some("LtiEulaRequest")))
            .and_then(|m| m.get("enabled"))
            .is_some_and(|v| !matches!(v, Value::Null | Value::Bool(false)));
        if !enabled || t.asset_processor_eula_required == Some(false) {
            continue;
        }
        let scopes = super::resource_link::key_scopes(t.developer_key_scopes.as_deref())?;
        if !scopes.iter().any(|s| s == EULA_USER_SCOPE) || t.accepted == Some(true) {
            continue;
        }
        let url = match (t.context_type.as_deref(), t.context_id) {
            (Some("Course"), Some(id)) => format!("http://{host}/courses/{id}/external_tools/{}/eula_launch", t.id),
            (Some("Account"), Some(id)) => format!("http://{host}/accounts/{id}/external_tools/{}/eula_launch", t.id),
            _ => {
                out.push(Value::Null);
                continue;
            }
        };
        out.push(json!({ "name": t.name, "url": url }));
    }
    Ok(Value::Array(out))
}

/// `set_custom_fields(nil)`, then `slice! "custom_"` on each key, expanded.
pub(super) fn tool_custom_fields(settings: &Map<String, Value>, custom: &mut Map<String, Value>, vars: &Vars13) -> Result<(), Fallback> {
    add_custom_fields(settings.get("custom_fields"), custom, vars)
}

pub(super) fn add_custom_fields(
    fields: Option<&Value>, custom: &mut Map<String, Value>, vars: &Vars13,
) -> Result<(), Fallback> {
    let Some(fields) = fields.filter(|v| !matches!(v, Value::Null | Value::Bool(false))) else { return Ok(()) };
    let fields = fields.as_object().ok_or_else(|| Fallback::raised(
        "NoMethodError", format!("undefined method 'each' for {}", super::super::schema::receiver(fields)),
    ))?;
    for (k, v) in fields {
        let mut key: String = k
            .chars()
            .map(|ch| if ch.is_alphanumeric() || ch == '_' { ch } else { '_' })
            .collect::<String>()
            .to_lowercase();
        if !key.starts_with("custom_") {
            key = format!("custom_{key}");
        }
        let key = key.replacen("custom_", "", 1);
        custom.insert(key, vars.expand(v)?);
    }
    Ok(())
}
