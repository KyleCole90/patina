//! `GET /courses/:course_id/external_tools/:id/eula_launch`
//! (`Lti::EulaLaunchController#launch_eula`): the LTI 1.3 login-initiation
//! form for an `LtiEulaRequest`. The id_token claims are cached in Redis
//! under a random verifier, as `Lti::RedisMessageClient#cache_launch` does,
//! so Rails' `/api/lti/authorize` can sign them.

use serde_json::{Map, Value, json};

use super::super::crypto::{RedisClient, jwt_encryption_keys, random_hex, random_uuid_v4, sign_jwt_hs256};
use super::super::settings::{tool_matches_domain, tool_matches_url};
use super::*;
use crate::page::Req;

/// `Lti::RedisMessageClient::LTI_1_3_PREFIX`, `TTL` and the hint lifespan.
const ID_TOKEN_PREFIX: &str = "external_tool:id_token:";
const CACHE_TTL: i64 = 300;
const HINT_LIFESPAN: i64 = 300;

const EULA_USER_SCOPE: &str = "https://purl.imsglobal.org/spec/lti/scope/eula/user";
const EULA_DEPLOYMENT_SCOPE: &str = "https://purl.imsglobal.org/spec/lti/scope/eula/deployment";
const CLAIM: &str = "https://purl.imsglobal.org/spec/lti/claim/";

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
struct LaunchCtx {
    kind: &'static str,
    id: i64,
    name: String,
    label: Option<String>,
    lti_context_id: Option<String>,
    account_id: i64,
    root_account_id: i64,
}

enum CtxShell {
    Course(CourseShell),
    Account(AccountShell),
}

/// `Canvas::Security.config["lti_iss"]` from config/security.yml.
fn lti_iss() -> Option<String> {
    let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
    let text = std::fs::read_to_string(format!("{root}/config/security.yml")).ok()?;
    let line = text.lines().find(|l| l.trim_start().starts_with("lti_iss:"))?;
    let v = line.trim_start().trim_start_matches("lti_iss:").trim();
    Some(v.trim_matches(|c| c == '\'' || c == '"').to_string()).filter(|s| !s.is_empty())
}

/// `Lti::SubstitutionsHelper#all_roles("lti1_3")`.
async fn all_roles_lti13(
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
    if root_types.iter().any(|t| t == "StudentViewEnrollment") {
        return Err(Fallback("eula_launch fake student roles"));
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
async fn context_opaque_id(req: &Req, c: &LaunchCtx, shard: i64) -> Result<String, Fallback> {
    if let Some(id) = &c.lti_context_id {
        return Ok(id.clone());
    }
    let key = req.ctx.app.encryption_keys.first().ok_or(Fallback("missing encryption key"))?;
    let id = hmac_sha1_hex(&format!("{}_{}", c.kind.to_ascii_lowercase(), shard * IDS_PER_SHARD + c.id), key);
    let (pool, now) = (req.ctx.app.db.default_pool(), req.ctx.clock.now_naive());
    if c.kind == "Course" {
        db::set_course_lti_context_id(pool, c.id, &id, now).await?;
    } else {
        db::set_account_lti_context_id(pool, c.id, &id, now).await?;
    }
    Ok(id)
}

async fn eula_launch(req: Req, kind: &'static str, raw_ctx_id: String, raw_tool_id: String) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let shard = canvas_db::default_shard_id(pool).await?;
    let cid = parse_local_id(&raw_ctx_id, shard)?;
    let tid = parse_local_id(&raw_tool_id, shard)?;
    // before_actions: require_tool, require_context, require_feature_enabled,
    // require_access_to_context, require_1_3_tool
    let Some(tool) = db::find_external_tool(pool, tid).await? else {
        return Err(Fallback("eula_launch tool not found"));
    };
    let shell = Shell::load(&req).await?;
    let (c, cshell) = if kind == "Course" {
        let Some(course) = db::find_course(pool, cid).await? else {
            return Err(Fallback("eula_launch course not found"));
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
            return Err(Fallback("eula_launch account not found"));
        };
        if account.workflow_state == "deleted" {
            return Err(Fallback("eula_launch deleted account"));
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
        return Err(Fallback("eula_launch feature off (404)"));
    }
    // `require_access_to_context`: `require_user` for an account
    let Some(login) = req.ctx.login.as_ref() else {
        return Err(Fallback("eula_launch without a user"));
    };
    if let CtxShell::Course(cs) = &cshell {
        if !cs.can("read") {
            return Err(Fallback("eula_launch unauthorized"));
        }
    }
    if tool.lti_version != "1.3" {
        let mut res = (StatusCode::BAD_REQUEST, "Only LTI 1.3 tools support this launch").into_response();
        res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
        return Ok(res);
    }
    if page_flag_enabled(&req, &shell, root_ref, "lti_log_launches").await? {
        return Err(Fallback("eula_launch logs the launch"));
    }
    if tool.context_type.as_deref() != Some(c.kind) || tool.context_id != Some(c.id) {
        return Err(Fallback("eula_launch tool outside the launch context"));
    }
    let dk_id = tool.developer_key_id.ok_or(Fallback("eula_launch tool without a developer key"))?;
    let dk = db::find_developer_key(pool, dk_id).await?.ok_or(Fallback("eula_launch developer key"))?;
    let settings = parse_settings(tool.settings.as_deref())?;
    // `settings.dig("oidc_initiation_urls", region)`: the region is unset
    // (`canvas_region` "not_configured"), so a hash never matches
    if settings.get("oidc_initiation_urls").is_some_and(|v| !v.is_object()) {
        return Err(Fallback("eula_launch non-hash oidc_initiation_urls"));
    }
    let login_url = dk.oidc_initiation_url.clone().filter(|u| !u.is_empty()).ok_or(Fallback("eula_launch no oidc url"))?;
    let eula = settings
        .get("message_settings")
        .and_then(Value::as_array)
        .and_then(|a| a.iter().find(|m| m.get("type").and_then(Value::as_str) == Some("LtiEulaRequest")))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let target_link_uri = match eula.get("target_link_uri") {
        Some(Value::String(s)) => s.clone(),
        Some(_) => return Err(Fallback("eula_launch non-string target_link_uri")),
        None => tool.url.clone().ok_or(Fallback("eula_launch no launch url"))?,
    };
    // `unexpanded_custom_parameters`: the tool's custom fields plus the EULA's
    let mut custom = Map::new();
    // `expand_variables!`: only `$Canvas.user.id` is ported (a 1.3 tool gets
    // numbers as strings)
    let expand = |v: &Value| -> Result<Value, Fallback> {
        match v {
            Value::String(s) if s == "$Canvas.user.id" => Ok(json!(login.user.id.to_string())),
            Value::String(s) if s.contains('$') => Err(Fallback("eula_launch custom variable expansion")),
            Value::String(_) => Ok(v.clone()),
            _ => Err(Fallback("eula_launch non-string custom field")),
        }
    };
    // `set_custom_fields(nil)`, then `slice! "custom_"` on each key
    if let Some(fields) = settings.get("custom_fields") {
        let fields = fields.as_object().ok_or(Fallback("eula_launch non-hash custom_fields"))?;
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
            custom.insert(key, expand(v)?);
        }
    }
    // `eula_custom_fields`: values `to_s`
    if let Some(fields) = eula.get("custom_fields").and_then(Value::as_object) {
        for (k, v) in fields {
            let v = match v {
                Value::String(_) => v.clone(),
                Value::Number(n) => json!(n.to_string()),
                _ => return Err(Fallback("eula_launch non-scalar custom field")),
            };
            custom.insert(k.clone(), expand(&v)?);
        }
    }

    // `Lti::ToolFinder.associated_1_1_tool`: only when the match is unambiguous
    let chain = db::account_chain(pool, c.account_id).await?;
    let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let candidates: Vec<ExternalToolRow> = db::list_active_tools_for_contexts(pool, if c.kind == "Course" { std::slice::from_ref(&c.id) } else { &[] }, &account_ids, &[])
        .await?
        .into_iter()
        .filter(|t| t.lti_version == "1.1")
        .filter(|t| {
            (t.url.is_some() && (tool_matches_url(t, &target_link_uri, true) || tool_matches_url(t, &target_link_uri, false)))
                || (t.domain.is_some() && tool_matches_domain(t, &target_link_uri))
        })
        .collect();
    if candidates.len() > 1 {
        return Err(Fallback("eula_launch several matching 1.1 tools"));
    }
    let assoc = candidates.into_iter().next();

    let now = req.ctx.clock.now().timestamp();
    let user = &login.user;
    let (lti_id, user_ctx_id) = db::user_lti_ids(pool, user.id).await?;
    let ctx_opaque_id = context_opaque_id(&req, &c, shard).await?;
    let iss = lti_iss().ok_or(Fallback("eula_launch no lti_iss"))?;
    let sub = match db::find_past_lti_user_id(pool, user.id, c.kind, c.id).await? {
        Some(old) => Some(old),
        None => lti_id.clone(),
    };
    let course_id = (c.kind == "Course").then_some(c.id);
    let roles = all_roles_lti13(pool, user.id, course_id, c.account_id, c.root_account_id).await?;
    let dk_global = (shard * IDS_PER_SHARD + dk_id).to_string();
    let deployment_id: String = format!("{}:{ctx_opaque_id}", tool.id).chars().take(255).collect();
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
    let mut redis = RedisClient::connect().ok_or(Fallback("redis unavailable"))?;
    if !redis.setex(&format!("{}:{ID_TOKEN_PREFIX}{verifier}", c.kind), CACHE_TTL, &cached.to_string()) {
        return Err(Fallback("redis setex failed"));
    }
    let jwt_key = jwt_encryption_keys().first().ok_or(Fallback("eula_launch no jwt key"))?;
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
                let key = req.ctx.app.encryption_keys.first().ok_or(Fallback("missing encryption key"))?;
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

    let label = label_for(&tool, &settings, None, "en");
    let analytics_id = tool.tool_id.clone().unwrap_or_else(|| host_of_url(&login_url).unwrap_or_else(|| "unknown".into()));
    let html = render_lti_message_html(
        &login_url,
        params.iter().map(|(k, v)| (k.as_str(), v.as_str())),
        None,
        &random_uuid_v4(),
        "self",
        &analytics_id,
        &path_of_url(&login_url),
        "tool_launch",
        &label,
        "100%",
        "100%",
    );
    let mut page = Page::default();
    page.title = Some(label);
    page.js_bundles.push("external_tools_show");
    let enhanced = page_flag_enabled(&req, &shell, canvas_db::feature_flags::ContextRef::Account(shell.site_admin), "enhanced_rubrics_assignments").await?
        && page_flag_enabled(&req, &shell, match c.kind { "Course" => canvas_db::feature_flags::ContextRef::Course(c.id), _ => canvas_db::feature_flags::ContextRef::Account(c.id) }, "enhanced_rubrics").await?;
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
    page::render(&req, &shell, page).await
}

fn iss_value(cached: &Value) -> String {
    cached["post_payload"]["iss"].as_str().unwrap_or_default().to_string()
}
