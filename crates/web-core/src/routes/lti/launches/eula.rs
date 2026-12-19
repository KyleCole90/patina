//! The part of `routes::lti::launches::eula` other areas use; the rest is in
//! rust/crates/web-lti/src/routes/lti/launches/eula.rs.

use serde_json::{Map, Value, json};
use super::*;
use super::variables::Vars13;

/// `Lti::RedisMessageClient::LTI_1_3_PREFIX`, `TTL` and the hint lifespan.
pub const ID_TOKEN_PREFIX: &str = "external_tool:id_token:";
pub const CACHE_TTL: i64 = 300;
pub const HINT_LIFESPAN: i64 = 300;

pub const EULA_USER_SCOPE: &str = "https://purl.imsglobal.org/spec/lti/scope/eula/user";
pub const EULA_DEPLOYMENT_SCOPE: &str = "https://purl.imsglobal.org/spec/lti/scope/eula/deployment";
pub const CLAIM: &str = "https://purl.imsglobal.org/spec/lti/claim/";

/// The launch context (`Course` or `Account`).
pub struct LaunchCtx {
    pub kind: &'static str,
    pub id: i64,
    pub name: String,
    pub label: Option<String>,
    pub lti_context_id: Option<String>,
    pub account_id: i64,
    pub root_account_id: i64,
}

impl LaunchCtx {
    pub fn course(course: &db::CourseRow) -> Self {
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

    pub fn claim(&self, opaque_id: &str) -> Value {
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

/// What a 1.3 login request takes from the tool's key: its `client_id`
/// (`global_developer_key_id`), `adapter.launch_url` (`login_or_launch_url`)
/// and the `iss`.
pub struct LoginKey {
    pub dk_id: i64,
    pub login_url: String,
    pub iss: String,
}

/// What a 1.3 launch posts to when its key has no `oidc_initiation_url`.
pub enum LaunchUrl<'a> {
    /// the adapter's `launch_url`: `opts[:resource_type]` (nil for EULA and
    /// asset processor launches)
    Placement(Option<&'a str>),
    /// `preferred_launch_url:`, as a content tag launch passes
    Preferred(&'a str),
}

pub async fn login_key(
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
pub fn validate_message(iss: &str, target: &str) -> Result<(), Fallback> {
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
pub fn launch_url_13(tool: &ExternalToolRow, settings: &Map<String, Value>, resource_type: Option<&str>) -> Result<String, Fallback> {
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
pub async fn all_roles_lti13(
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
pub async fn context_opaque_id(ctx: &crate::ctx::Ctx, c: &LaunchCtx, shard: i64) -> Result<String, Fallback> {
    if let Some(id) = &c.lti_context_id {
        return Ok(id.clone());
    }
    let key = ctx.app.encryption_keys.current();
    let id = hmac_sha1_hex(&format!("{}_{}", c.kind.to_ascii_lowercase(), canvas_db::shards::global_id(shard, c.id)), key);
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
pub enum Installation {
    Here,
    Elsewhere(LaunchCtx),
    Missing,
}

impl Installation {
    pub async fn load(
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

    pub async fn deployment_id(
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

/// `Lti::EulaUiService.eula_launch_urls(user:, assignment:)`: the EULA
/// launches a student still has to accept, for the assignment page's ENV.
/// The caller checks the root account's `lti_asset_processor` flag.
pub async fn eula_launch_urls(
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
pub fn tool_custom_fields(settings: &Map<String, Value>, custom: &mut Map<String, Value>, vars: &Vars13) -> Result<(), Fallback> {
    add_custom_fields(settings.get("custom_fields"), custom, vars)
}

pub fn add_custom_fields(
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
