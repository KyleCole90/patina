//! Shared LTI custom-field formatter and variable expander
//! (`LtiOutbound::LTITool#format_lti_params` and `Lti::VariableExpander`).

mod fields;

use std::collections::BTreeMap;

use canvas_core::id::IDS_PER_SHARD;
use serde_json::{Map, Value};

use super::super::crypto::{hmac_sha1_hex, random_hex};
use crate::api::Fallback;
use crate::routes::calendar::tz::CalTz;

/// Inputs `Lti::VariableExpander` reads for the ported substitutions.
pub(super) struct ExpandCtx<'a> {
    pub extra: Option<&'a Vars13>,
    pub shard: i64,
    pub tool_id: i64,
    pub context_opaque_id: &'a str,
    pub context_name: &'a str,
    pub course_id: Option<i64>,
    pub course_name: Option<&'a str>,
    pub course_workflow_state: Option<&'a str>,
    pub account_id: i64,
    pub root_account_id: i64,
    pub root_lti_guid: Option<&'a str>,
    pub user_id: Option<i64>,
    pub user_name: Option<&'a str>,
    /// Pre-resolved `Time.zone.tzinfo.name` (`CalTz::for_request(...).iana`).
    pub time_zone_iana: &'a str,
    pub pseudonym_id: Option<i64>,
    pub pseudonym_unique_id: Option<&'a str>,
    pub enrollment_state: Option<&'a str>,
    pub resource_link_id: &'a str,
    pub resource_link_title: &'a str,
    pub api_domain: &'a str,
    pub base_url: &'a str,
    pub scheme: &'a str,
    pub locale: &'a str,
    pub allow_logout_service: bool,
    pub encryption_key: &'a str,
    pub now_ts: i64,
}

/// The common login fields are already loaded by the adapter. Only a
/// request for other registered substitutions needs the larger context.
fn needs_fields(raw: &str) -> bool {
    raw.split('$').skip(1).any(|v| {
        let key = v.trim_start_matches('{').split('}').next().unwrap_or_default();
        registered(key) && !matches!(key,
            "Person.name.full" | "Person.name.given" | "Person.name.family" | "Canvas.user.id" |
            "Canvas.user.globalId" | "Context.title" | "Canvas.account.id" | "Canvas.rootAccount.id" |
            "Canvas.root_account.id" | "Canvas.root_account.global_id" | "Canvas.api.domain" |
            "Canvas.course.id" | "Canvas.course.name" | "com.instructure.contextLabel")
    })
}

fn extra_fields(settings: &Map<String,Value>) -> bool {
    fn needs(v: &Value) -> bool {
        match v {
            Value::String(s) => needs_fields(s),
            Value::Object(o) => o.values().any(needs),
            Value::Array(a) => a.iter().any(needs),
            _ => false,
        }
    }
    settings.values().any(needs)
}

/// Include resource and asset-processor substitutions when deciding which
/// lookups to perform. This does not change the precedence of custom keys.
pub(super) fn variable_inputs<'a>(
    settings: &'a Map<String,Value>, extra: &[&Value],
) -> std::borrow::Cow<'a,Map<String,Value>> {
    let mut inputs = std::borrow::Cow::Borrowed(settings);
    for (index, value) in extra.iter().enumerate() {
        if value.as_object().is_some_and(|m| !m.is_empty()) {
            inputs.to_mut().insert(format!("__resource_{index}"), (**value).clone());
        }
    }
    inputs
}

/// Unregistered names stay literal. The capability list uses "<>" for
/// parameterized expansions, while the launch supplies the argument.
fn registered(name: &str) -> bool {
    static NAMES: std::sync::OnceLock<std::collections::HashSet<String>> = std::sync::OnceLock::new();
    let names = NAMES.get_or_init(|| super::super::ims_services::expansion_keys().into_iter().collect());
    if let Some((stem, arg)) = name.strip_suffix('>').and_then(|s| s.rsplit_once('<'))
        && !arg.is_empty()
    {
        return names.contains(&format!("{stem}<>"));
    }
    names.contains(name)
}

/// Resolve the request timezone before the adapter writes lazy identifiers.
pub(super) fn preflight_custom_fields(
    settings: &Map<String, Value>,
    placement: Option<&str>,
    _allow_logout_service: bool,
    user_time_zone: Option<&str>,
    domain_root_time_zone: Option<&str>,
) -> Result<String, Fallback> {
    let mut needs_tz = false;
    let mut check_map = |m: &Map<String, Value>| -> Result<(), Fallback> {
        for v in m.values() {
            if let Some(s) = v.as_str() {
                if s.contains("Person.address.timezone") {
                    needs_tz = true;
                }
            }
        }
        Ok(())
    };
    if let Some(Value::Object(cf)) = settings.get("custom_fields") {
        check_map(cf)?;
    }
    if let Some(pl) = placement
        && let Some(Value::Object(p)) = settings.get(pl)
        && let Some(Value::Object(cf)) = p.get("custom_fields")
    {
        check_map(cf)?;
    }
    if needs_tz {
        Ok(CalTz::for_request(user_time_zone, domain_root_time_zone)?.iana)
    } else {
        Ok("Etc/UTC".to_string())
    }
}

/// `LtiOutbound::LTITool#format_lti_params("custom", ...)`: downcase, map
/// non-`\w` ASCII chars to `_`, and prepend `custom_` unless already present.
pub(super) fn format_custom_key(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if clean.starts_with("custom_") {
        clean
    } else {
        format!("custom_{clean}")
    }
}

fn expand_name(ctx: &ExpandCtx<'_>, name: &str) -> Option<String> {
    if let Some(extra) = ctx.extra && registered(name) && name != "Canvas.logoutService.url" {
        return match extra.value(name) {
            Val::Text(v) => Some(v.clone()),
            Val::Nil => None,
            Val::Guarded => Some(format!("${name}")),
        };
    }
    let literal = || Some(format!("${name}"));
    match name {
        "Person.address.timezone" => {
            if ctx.user_id.is_some() {
                Some(ctx.time_zone_iana.to_string())
            } else {
                literal()
            }
        }
        "Canvas.logoutService.url" if ctx.allow_logout_service => match ctx.pseudonym_id {
            Some(pid) => {
                let payload = format!("{}-{pid}-{}-{}", ctx.tool_id, ctx.now_ts, random_hex(8));
                let token = format!("{payload}-{}", hmac_sha1_hex(&payload, ctx.encryption_key));
                Some(format!("{}/api/lti/v1/logout_service/{token}", ctx.base_url))
            }
            None => literal(),
        },
        "Context.title" => Some(ctx.context_name.to_string()),
        "Context.id" => Some(ctx.context_opaque_id.to_string()),
        "Canvas.course.id" => match ctx.course_id {
            Some(id) => Some(id.to_string()),
            None => literal(),
        },
        "Canvas.course.name" => match ctx.course_name {
            Some(n) => Some(n.to_string()),
            None => literal(),
        },
        "Canvas.course.workflowState" => match ctx.course_workflow_state {
            Some(w) => Some(w.to_string()),
            None => literal(),
        },
        "Canvas.account.id" => Some(ctx.account_id.to_string()),
        "Canvas.rootAccount.id" | "Canvas.root_account.id" => Some(ctx.root_account_id.to_string()),
        "Canvas.root_account.global_id" => Some((ctx.shard * IDS_PER_SHARD + ctx.root_account_id).to_string()),
        "Canvas.shard.id" => Some(ctx.shard.to_string()),
        "Canvas.api.domain" => Some(ctx.api_domain.to_string()),
        "Canvas.api.baseUrl" => Some(format!("{}://{}", ctx.scheme, ctx.api_domain)),
        "Canvas.user.globalId" => ctx.user_id.map(|id| (ctx.shard * IDS_PER_SHARD + id).to_string()).or_else(literal),
        "com.instructure.contextLabel" => ctx.extra.and_then(|vars| match vars.value(name) {
            Val::Text(s) => Some(s.clone()), _ => literal(),
        }),
        "Canvas.user.id" => match ctx.user_id {
            Some(id) => Some(id.to_string()),
            None => literal(),
        },
        "Canvas.user.loginId" => match ctx.pseudonym_unique_id {
            Some(u) => Some(u.to_string()),
            None => literal(),
        },
        "Person.name.full" => match ctx.user_name {
            Some(n) => Some(n.to_string()),
            None => literal(),
        },
        "Person.name.given" => match ctx.user_name {
            Some(n) => Some(n.split_once(' ').map(|(f, _)| f).unwrap_or(n).to_string()),
            None => literal(),
        },
        "Person.name.family" => match ctx.user_name {
            Some(n) => Some(n.split_once(' ').map(|(_, l)| l).unwrap_or("").to_string()),
            None => literal(),
        },
        "ToolConsumerInstance.guid" => match ctx.root_lti_guid {
            Some(g) => Some(g.to_string()),
            None => literal(),
        },
        "Message.locale" => Some(ctx.locale.to_string()),
        "Message.documentTarget" => Some("iframe".to_string()),
        "ResourceLink.id" => Some(ctx.resource_link_id.to_string()),
        "ResourceLink.title" => Some(ctx.resource_link_title.to_string()),
        "Canvas.externalTool.global_id" => Some((ctx.shard * IDS_PER_SHARD + ctx.tool_id).to_string()),
        "Canvas.enrollment.enrollmentState" => match ctx.enrollment_state {
            Some(s) => Some(s.to_string()),
            None => literal(),
        },
        _ => None,
    }
}

fn expand_value(ctx: &ExpandCtx<'_>, raw: &str) -> String {
    if let Some(name) = raw.strip_prefix('$')
        && !raw.contains("${")
    {
        if let Some(v) = expand_name(ctx, name) {
            return v;
        }
        return raw.to_string();
    }
    if raw.contains("${") {
        let mut out = String::with_capacity(raw.len());
        let mut rest = raw;
        while let Some(idx) = rest.find("${") {
            out.push_str(&rest[..idx]);
            let after = &rest[idx + 2..];
            let Some(end) = after.find('}') else {
                out.push_str(&rest[idx..]);
                return out;
            };
            let inner = &after[..end];
            if let Some(expanded) = expand_name(ctx, inner) {
                out.push_str(&expanded);
            } else {
                out.push_str("${");
                out.push_str(inner);
                out.push('}');
            }
            rest = &after[end + 1..];
        }
        out.push_str(rest);
        return out;
    }
    raw.to_string()
}

/// Format and expand `custom_fields` from `settings` (and `placement`, if set)
/// into `out`.
pub(super) fn append_and_expand_custom_fields(
    out: &mut BTreeMap<String, String>,
    settings: &Map<String, Value>,
    placement: Option<&str>,
    ctx: &ExpandCtx<'_>,
) {
    let mut apply = |m: &Map<String, Value>| {
        for (k, v) in m {
            let key = format_custom_key(k);
            let raw = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let val = expand_value(ctx, &raw);
            out.insert(key, val);
        }
    };
    if let Some(Value::Object(cf)) = settings.get("custom_fields") {
        apply(cf);
    }
    if let Some(pl) = placement
        && let Some(Value::Object(p)) = settings.get(pl)
        && let Some(Value::Object(cf)) = p.get("custom_fields")
    {
        apply(cf);
    }
}

/// One ported variable's answer in a 1.3 launch.
enum Val {
    Text(String),
    /// the guard failed: `expand` answers `"$name"`
    Guarded,
    /// the lambda answered nil: the value stays as written
    Nil,
}

impl Val {
    fn of(v: Option<String>) -> Val {
        v.map_or(Val::Nil, Val::Text)
    }
}

/// Substitutions for this launch. A registered variable whose guard
/// requires absent input keeps its name, even in an embedded expression.
pub(super) struct Vars13 {
    vals: Vec<(&'static str, Val)>,
    permissions: BTreeMap<String, Val>,
}

impl Vars13 {
    pub(super) async fn load(
        ctx: &crate::ctx::Ctx,
        params: &crate::api::Params,
        shell: Option<&crate::page::Shell>,
        host: &str,
        c: &super::eula::LaunchCtx,
        user_id: i64,
        tool: &super::db::ExternalToolRow,
        settings: &Map<String,Value>,
        origin: &str,
        assignment: Option<i64>,
        tag: Option<i64>,
    ) -> Result<Self, Fallback> {
        let pool = ctx.app.db.default_pool();
        let u = canvas_db::lti13_launch::user(pool, user_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let shard = canvas_db::default_shard_id(pool).await?;
        let course = (c.kind == "Course").then_some((c.id, c.name.as_str(), c.label.as_deref()));
        let mut vars = Self::launch(
            user_id, u.name.as_deref(), u.sortable_name.as_deref(), course,
            &c.name, c.account_id, ctx.domain_root_account.id, shard, host,
        );
        if extra_fields(settings) {
            if let Some(shell) = shell {
                vars.brand_fields(shell, origin, settings)?;
            }
            vars.request_fields(ctx, c, params, settings, user_id).await?;
            vars.fields(ctx, c, tool, host, origin, user_id, assignment, tag).await?;
        }
        Ok(vars)
    }

    /// The context-free and context variables for a launch in a course or
    /// an account by `user_id`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn launch(
        user_id: i64,
        user_name: Option<&str>,
        sortable_name: Option<&str>,
        course: Option<(i64, &str, Option<&str>)>,
        context_name: &str,
        account_id: i64,
        domain_root_account_id: i64,
        shard: i64,
        api_domain: &str,
    ) -> Self {
        let (given, family) = {
            let (f, l, _) = canvas_serializers::user::name_parts(sortable_name, true);
            (f.unwrap_or_default(), l.unwrap_or_default())
        };
        let text = |s: String| Val::Text(s);
        let mut vals = vec![
            ("Canvas.user.id", text(user_id.to_string())),
            ("Canvas.user.globalId", text((shard * IDS_PER_SHARD + user_id).to_string())),
            ("Person.name.full", Val::of(user_name.map(str::to_string))),
            ("Person.name.given", text(given)),
            ("Person.name.family", text(family)),
            ("Context.title", text(context_name.to_string())),
            ("Canvas.account.id", text(account_id.to_string())),
            ("Canvas.rootAccount.id", text(domain_root_account_id.to_string())),
            ("Canvas.root_account.id", text(domain_root_account_id.to_string())),
            ("Canvas.root_account.global_id", text((shard * IDS_PER_SHARD + domain_root_account_id).to_string())),
            ("Canvas.shard.id", text(if shard == 0 { "default".into() } else { shard.to_string() })),
            ("Canvas.api.domain", text(api_domain.to_string())),
        ];
        // `COURSE_GUARD`
        match course {
            Some((id, name, code)) => {
                vals.push(("Canvas.course.id", text(id.to_string())));
                vals.push(("Canvas.course.name", text(name.to_string())));
                vals.push(("com.instructure.contextLabel", Val::of(code.map(str::to_string))));
            }
            None => {
                for n in ["Canvas.course.id", "Canvas.course.name", "com.instructure.contextLabel"] {
                    vals.push((n, Val::Guarded));
                }
            }
        }
        Vars13 { vals, permissions: BTreeMap::new() }
    }

    pub(super) fn resource_link(&mut self, link: &canvas_db::lti13_launch::ResourceLink, fallback_title: &str) {
        self.vals.push(("ResourceLink.id", Val::Text(link.resource_link_uuid.clone())));
        if link.title.is_some() || !matches!(self.value("ResourceLink.title"), Val::Text(_)) {
            self.vals.push(("ResourceLink.title", Val::Text(link.title.as_deref().unwrap_or(fallback_title).to_string())));
        }
    }

    fn value(&self, name: &str) -> &Val {
        if let Some(v) = self.permissions.get(name) { return v; }
        self.vals.iter().rev().find(|(n, _)| *n == name).map(|(_,v)| v).unwrap_or(&Val::Guarded)
    }

    pub(super) async fn for_legacy(
        ctx: &crate::ctx::Ctx, params: &crate::api::Params, shell: Option<&crate::page::Shell>, host: &str, origin: &str, c: &super::eula::LaunchCtx,
        tool: &super::db::ExternalToolRow, settings: &Map<String,Value>, assignment: Option<i64>, tag: Option<i64>,
    ) -> Result<Option<Self>, Fallback> {
        let Some(login) = &ctx.login else { return Ok(None) };
        if !extra_fields(settings) && !settings.values().any(|v| v.to_string().contains("com.instructure.contextLabel")) {
            return Ok(None);
        }
        Self::load(ctx,params,shell,host,c,login.user.id,tool,settings,origin,assignment,tag).await.map(Some)
    }

    /// `expand_variables!` on one custom value. A 1.3 tool gets numbers and
    /// booleans as strings.
    pub(super) fn expand(&self, v: &Value) -> Result<Value, Fallback> {
        match v {
            Value::String(s) => Ok(Value::String(self.expand_str(s)?)),
            Value::Number(n) => Ok(Value::String(crate::api::params::ruby_num_to_s(&n.to_string()))),
            Value::Bool(b) => Ok(Value::String(b.to_string())),
            Value::Null => Ok(Value::Null),
            // `v.to_s =~ SUBSTRING_REGEX` then `gsub` on a structure
            other if other.to_string().split_once("${").is_some_and(|(_, tail)| tail.contains('}')) => {
                Err(Fallback::raised("NoMethodError", format!("undefined method 'gsub' for {}", super::super::schema::receiver(other))))
            }
            other => Ok(other.clone()),
        }
    }

    fn expand_str(&self, s: &str) -> Result<String, Fallback> {
        // `find_expansion`: the whole value names a variable
        if let Some(name) = s.strip_prefix('$')
            && !s.contains("${")
        {
            if !registered(name) {
                return Ok(s.to_string());
            }
            return Ok(match self.value(name) {
                Val::Text(v) => v.clone(),
                Val::Guarded | Val::Nil => s.to_string(),
            });
        }
        // `expand_substring_variables`: `(self[match] || substring).to_s`,
        // where a failed guard answers `"$name"`
        if !s.contains("${") {
            return Ok(s.to_string());
        }
        let mut out = String::with_capacity(s.len());
        let mut rest = s;
        while let Some(idx) = rest.find("${") {
            out.push_str(&rest[..idx]);
            let after = &rest[idx + 2..];
            let Some(end) = after.find('}') else {
                out.push_str(&rest[idx..]);
                return Ok(out);
            };
            let inner = &after[..end];
            // a name no expansion has stays as written
            let val = if registered(inner) { self.value(inner) } else { &Val::Nil };
            match val {
                Val::Text(v) => out.push_str(v),
                Val::Guarded => out.push_str(&format!("${inner}")),
                Val::Nil => out.push_str(&format!("${{{inner}}}")),
            }
            rest = &after[end + 1..];
        }
        out.push_str(rest);
        Ok(out)
    }
}

/// NamesAndRolesSerializer restricts the launch expander to the member
/// and (only for course rosters) their course. Do not expose account or
/// other launch variables through the ordinary custom-field expansion.
pub(in crate::routes::lti) fn membership_custom(
    tool: &canvas_db::lti_rows::ExternalToolRow,
    user: &canvas_db::lti_ags::NrpsUser,
    course: Option<&canvas_db::lti_rows::CourseRow>,
    shard: i64,
    link: &serde_json::Map<String, Value>,
    locale: &str,
) -> Result<serde_json::Map<String, Value>, Fallback> {
    let mut vars = Vars13::launch(
        user.id, user.name.as_deref(), user.sortable_name.as_deref(),
        course.map(|c| (c.id, c.name.as_str(), c.course_code.as_deref())),
        "", 0, 0, shard, "",
    );
    for (name, value) in &mut vars.vals {
        if !matches!(*name, "Canvas.user.id" | "Canvas.user.globalId" | "Person.name.full" |
            "Person.name.given" | "Person.name.family" | "Canvas.course.id" | "Canvas.course.name") {
            *value = Val::Nil;
        }
    }
    vars.vals.push(("Message.locale", Val::Text(locale.to_owned())));
    let settings = super::parse_settings(tool.settings.as_deref())?;
    let mut custom = super::deep_linking::custom_claim(&settings, None, &vars)?;
    for (key, value) in link {
        custom.insert(key.clone(), vars.expand(value)?);
    }
    Ok(custom)
}
