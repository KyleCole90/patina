//! Shared LTI custom-field formatter and variable expander
//! (`LtiOutbound::LTITool#format_lti_params` and `Lti::VariableExpander`).

use std::collections::BTreeMap;

use canvas_core::id::IDS_PER_SHARD;
use serde_json::{Map, Value};

use super::super::crypto::{hmac_sha1_hex, random_hex};
use crate::api::Fallback;
use crate::routes::calendar::tz::CalTz;

/// Inputs `Lti::VariableExpander` reads for the ported substitutions.
pub(super) struct ExpandCtx<'a> {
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

fn is_supported_var(name: &str, allow_logout_service: bool) -> bool {
    match name {
        "Person.address.timezone"
        | "Context.title"
        | "Context.id"
        | "Canvas.course.id"
        | "Canvas.course.name"
        | "Canvas.course.workflowState"
        | "Canvas.account.id"
        | "Canvas.rootAccount.id"
        | "Canvas.root_account.id"
        | "Canvas.root_account.global_id"
        | "Canvas.shard.id"
        | "Canvas.api.domain"
        | "Canvas.api.baseUrl"
        | "Canvas.user.id"
        | "Canvas.user.loginId"
        | "Person.name.full"
        | "Person.name.given"
        | "Person.name.family"
        | "ToolConsumerInstance.guid"
        | "Message.locale"
        | "Message.documentTarget"
        | "ResourceLink.id"
        | "ResourceLink.title"
        | "Canvas.externalTool.global_id"
        | "Canvas.enrollment.enrollmentState" => true,
        "Canvas.logoutService.url" => allow_logout_service,
        _ => false,
    }
}

fn looks_like_var_name(name: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
}

fn check_value(raw: &str, allow_logout_service: bool) -> Result<(), Fallback> {
    if let Some(name) = raw.strip_prefix('$')
        && !raw.contains("${")
    {
        if !looks_like_var_name(name) || is_supported_var(name, allow_logout_service) {
            return Ok(());
        }
        return Err(Fallback("lti custom variable expansion"));
    }
    if raw.contains("${") {
        let mut rest = raw;
        while let Some(idx) = rest.find("${") {
            let after = &rest[idx + 2..];
            let Some(end) = after.find('}') else { break };
            let inner = &after[..end];
            if looks_like_var_name(inner) && !is_supported_var(inner, allow_logout_service) {
                return Err(Fallback("lti custom variable expansion"));
            }
            rest = &after[end + 1..];
        }
    }
    Ok(())
}

/// Check every custom field on `settings` (and `placement`, if given) before
/// any DB write runs, so an unported `$...` variable (or an unresolvable
/// request timezone when `$Person.address.timezone` is used) falls back cleanly.
pub(super) fn preflight_custom_fields(
    settings: &Map<String, Value>,
    placement: Option<&str>,
    allow_logout_service: bool,
    user_time_zone: Option<&str>,
    domain_root_time_zone: Option<&str>,
) -> Result<String, Fallback> {
    let mut needs_tz = false;
    let mut check_map = |m: &Map<String, Value>| -> Result<(), Fallback> {
        for v in m.values() {
            if let Some(s) = v.as_str() {
                check_value(s, allow_logout_service)?;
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

/// What an LTI 1.3 launch's `Lti::VariableExpander#expand_variables!` gives
/// each ported variable. A variable not listed here goes to Rails.
pub(super) struct Vars13 {
    vals: Vec<(&'static str, Val)>,
}

impl Vars13 {
    /// Only `$Canvas.user.id`.
    pub(super) fn user(user_id: i64) -> Self {
        Vars13 { vals: vec![("Canvas.user.id", Val::Text(user_id.to_string()))] }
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
            ("Canvas.shard.id", text(shard.to_string())),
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
        Vars13 { vals }
    }

    fn get(&self, name: &str) -> Result<&Val, Fallback> {
        match self.vals.iter().find(|(n, _)| *n == name) {
            Some((_, v)) => Ok(v),
            None => Err(Fallback("lti 1.3 custom variable expansion")),
        }
    }

    /// `expand_variables!` on one custom value. A 1.3 tool gets numbers and
    /// booleans as strings.
    pub(super) fn expand(&self, v: &Value) -> Result<Value, Fallback> {
        match v {
            Value::String(s) => Ok(Value::String(self.expand_str(s)?)),
            Value::Number(n) if n.is_i64() || n.is_u64() => Ok(Value::String(n.to_string())),
            // Ruby's `Float#to_s`
            Value::Number(_) => Err(Fallback("lti 1.3 non-string custom field")),
            Value::Bool(b) => Ok(Value::String(b.to_string())),
            Value::Null => Ok(Value::Null),
            // `v.to_s =~ SUBSTRING_REGEX` then `gsub` on a structure
            other if other.to_string().contains("${") => Err(Fallback("lti 1.3 non-string custom field")),
            other => Ok(other.clone()),
        }
    }

    fn expand_str(&self, s: &str) -> Result<String, Fallback> {
        // `find_expansion`: the whole value names a variable
        if let Some(name) = s.strip_prefix('$')
            && !s.contains("${")
        {
            if !looks_like_var_name(name) {
                return Ok(s.to_string());
            }
            return Ok(match self.get(name)? {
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
            let val = if looks_like_var_name(inner) { self.get(inner)? } else { &Val::Nil };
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
