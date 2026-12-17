//! `Lti::ToolFinder`'s ranked URL matching (`potential_matching_tools` +
//! `find_matching_tool`, with `Lti::ContextToolFinder.context_ordering_sql`).
//! Shared: any launch that resolves a tool from a URL can use it.
//!
//! Rails orders by (lti_version preference, non-duplicate, context distance,
//! domain precedence) with no tiebreak, so a match that ties another match on
//! every key is ambiguous in Rails too; [`find_matching_tool`] reports it as
//! [`Match::Ambiguous`] instead of guessing.

pub use canvas_web_core::routes::lti::tool_finder::*;
use canvas_db::lti_rows::{self as db, ExternalToolRow};
use crate::api::Fallback;

/// Rails `find` takes the first row in query order even when all sort
/// keys tie. Keep that order for callers that can accept either match.
pub(crate) fn first_matching_tool(url: &str, tools: &[Ranked]) -> Option<ExternalToolRow> {
    match matching_tool(url, tools, false) {
        Match::Tool(t) => Some(*t),
        Match::None | Match::Ambiguous => None,
    }
}

/// `Lti::ToolFinder.from_url(url, context, prefer_1_1:)` with no preferred
/// tool: the active tools, less those context controls make unavailable
/// when `controls` (the root account's `lti_registrations_next`).
pub(crate) async fn from_url(
    pool: &canvas_db::PgPool,
    contexts: &[ToolContext],
    controls: bool,
    prefer_1_1: bool,
    url: &str,
) -> Result<Option<ExternalToolRow>, Fallback> {
    from_url_excluding(pool, contexts, controls, prefer_1_1, url, None).await
}

pub(super) async fn from_url_excluding(
    pool: &canvas_db::PgPool,
    contexts: &[ToolContext],
    controls: bool,
    prefer_1_1: bool,
    url: &str,
    exclude: Option<i64>,
) -> Result<Option<ExternalToolRow>, Fallback> {
    let mut wheres = vec![db::ToolWhere::Active];
    if let Some(id) = exclude {
        wheres.push(db::ToolWhere::NotId(id));
    }
    if controls {
        let accounts: Vec<i64> = contexts
            .iter()
            .filter_map(|c| match c {
                ToolContext::Account(id) => Some(*id),
                ToolContext::Course(_) => None,
            })
            .collect();
        let course = contexts.iter().find_map(|c| match c {
            ToolContext::Course(id) => Some(*id),
            ToolContext::Account(_) => None,
        });
        let paths = super::lti_apps::context_control_paths(&accounts, course);
        wheres.push(db::ToolWhere::AvailableOr11(db::context_control_available_deployment_ids(pool, &paths).await?));
    }
    let contexts: Vec<_> = contexts.iter().map(|c| c.parts()).collect();
    let q = db::MatchingTools { contexts: &contexts, prefer_1_1, preferred_tool_id: None, original_client_id: None, wheres };
    find_matching_in(pool, &q, url).await
}

pub(super) async fn assignment_tool(
    pool: &canvas_db::PgPool,
    course: &db::CourseRow,
    url: &str,
    controls: bool,
) -> Result<Option<ExternalToolRow>, Fallback> {
    let contexts = course_contexts(pool, course.id, course.account_id).await?;
    from_url(pool, &contexts, controls, false, url).await
}

/// Whether `Lti::ToolFinder.from_content_tag(tag, assignment)` returns the service tool.
pub(super) async fn linked_to(
    pool: &canvas_db::PgPool,
    tag: Option<&db::ContentTagRow>,
    course: &db::CourseRow,
    tool: &ExternalToolRow,
    controls: bool,
) -> Result<bool, Fallback> {
    let linked_ok = match tag {
        Some(tag) if tag.content_type.as_deref() == Some("ContextExternalTool") && tag.content_id == Some(tool.id) => true,
        Some(tag) if tag.content_type.as_deref() == Some("ContextExternalTool") => {
            if let Some(url) = tag.url.as_deref().filter(|u| !u.is_empty()) {
                assignment_tool(pool, course, url, controls).await?.is_some_and(|found| found.id == tool.id)
            } else {
                false
            }
        }
        _ => false,
    };
    Ok(linked_ok)
}
