//! Shared LTI custom-field formatter and variable expander
//! (`LtiOutbound::LTITool#format_lti_params` and `Lti::VariableExpander`).

pub use canvas_web_core::routes::lti::launches::variables::*;

use serde_json::Value;
use crate::api::Fallback;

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
