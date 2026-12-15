//! AssignmentsController#pledge_text, #plagiarism_comments and #tool_eula_url.
use super::*;
use crate::routes::lti::ims_services::parse_raw_data;

#[derive(Default)]
pub(super) struct Pledge {
    pub text: Option<String>,
    pub comments: Option<String>,
    pub eula: Option<String>,
    pub turnitin: bool,
    pub vericite: bool,
}

pub(super) async fn load(
    pool: &canvas_db::PgPool,
    a: &adb::Assignment,
    rows: &AssignmentRows,
    accounts: &[i64],
    locale: &str,
) -> Result<Pledge, Fallback> {
    let nearest: Vec<_> = accounts.iter().rev().copied().collect();
    let tool = store::similarity_tool(pool, a.id, a.context_id, &nearest).await?;
    if !a.turnitin_enabled && !a.vericite_enabled && tool.is_none() {
        return Ok(Pledge::default());
    }
    let (pledge, school, course) = store::similarity_text(pool, a.context_id, &nearest).await?;
    let plugin = Settings::parse(rows.vericite.as_deref());
    let text = if !a.turnitin_enabled && a.vericite_enabled {
        plugin.str("pledge").filter(|s| !s.trim().is_empty()).map(str::to_owned)
    } else {
        None
    }.or(pledge).unwrap_or_else(|| crate::i18n::t_inferred(locale, "This assignment submission is my own, original work", &[]));
    let comments = if a.turnitin_enabled {
        let raw = [school, course].into_iter().flatten().filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join("\n\n");
        Some(crate::user_content::format_message(&raw, locale))
    } else if a.vericite_enabled {
        plugin.str("comments").map(str::to_owned)
    } else {
        None
    };
    let eula = if let Some((_, _, Some(raw))) = tool {
        let proxy = parse_raw_data(&raw)?;
        proxy["tool_profile"]["service_offered"].as_array().into_iter().flatten().find(|s| {
            s["@id"].as_str().is_some_and(|id| id.contains("vnd.Canvas.Eula")) && match &s["action"] {
                Value::String(action) => action.contains("GET"),
                Value::Array(actions) => actions.iter().any(|v| v == "GET"),
                _ => false,
            }
        }).and_then(|s| s["endpoint"].as_str()).map(str::to_owned)
    } else {
        None
    };
    let online = !a.submission_types.as_deref().unwrap_or_default().contains("none");
    let turnitin = online && a.turnitin_enabled && nearest.first().is_some_and(|&account|
        canvas_serializers::assignment::account_chain_turnitin_enabled(&rows.account_turnitin, account));
    let vericite = online && a.vericite_enabled && rows.active_plugins.contains("vericite");
    Ok(Pledge { text: Some(text), comments, eula, turnitin, vericite })
}

/// Lti::ToolProxy.capability_enabled_in_context? checks enabled bindings
/// first, then the capabilities advertised by their message handlers.
pub(super) async fn available(
    pool: &canvas_db::PgPool,
    course: i64,
    accounts: &[i64],
    skip_migrated: bool,
) -> Result<bool, Fallback> {
    let supports = |v: &Value| {
        const CAPABILITY: &str = "Canvas.placements.similarityDetection";
        v == CAPABILITY || v.as_array().is_some_and(|vs| vs.iter().any(|v| v == CAPABILITY))
    };
    let mut ids = Vec::new();
    for proxy in canvas_db::lti_rows::find_proxies_for_context(pool, "Course", course, accounts, true).await? {
        if skip_migrated && proxy.migrated_to_context_external_tool_id.is_some() {
            continue;
        }
        if supports(&parse_raw_data(&proxy.raw_data)?["enabled_capability"]) {
            return Ok(true);
        }
        ids.push(proxy.id);
    }
    if !ids.is_empty() {
        for raw in store::message_capabilities(pool, &ids).await? {
            if supports(&parse_raw_data(&raw)?) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
