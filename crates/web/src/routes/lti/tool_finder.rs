//! `Lti::ToolFinder`'s ranked URL matching (`potential_matching_tools` +
//! `find_matching_tool`, with `Lti::ContextToolFinder.context_ordering_sql`).
//! Shared: any launch that resolves a tool from a URL can use it.
//!
//! Rails orders by (lti_version preference, non-duplicate, context distance,
//! domain precedence) with no tiebreak, so a match that ties another match on
//! every key is ambiguous in Rails too; [`find_matching_tool`] reports it as
//! [`Match::Ambiguous`] instead of guessing.

use canvas_db::lti_rows::{self as db, ExternalToolRow};

use super::settings::{tool_matches_domain, tool_matches_url};
use crate::api::Fallback;

/// A searched context, closest first (`Lti::ToolFinderUtils.contexts_to_search`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToolContext {
    Course(i64),
    Account(i64),
}

impl ToolContext {
    fn parts(self) -> (&'static str, i64) {
        match self {
            ToolContext::Course(id) => ("Course", id),
            ToolContext::Account(id) => ("Account", id),
        }
    }
}

/// `contexts_to_search` for a course: the course, then its account chain.
pub(crate) async fn course_contexts(
    pool: &canvas_db::PgPool,
    course_id: i64,
    account_id: i64,
) -> Result<Vec<ToolContext>, Fallback> {
    let mut out = vec![ToolContext::Course(course_id)];
    out.extend(account_contexts(pool, account_id).await?);
    Ok(out)
}

/// `contexts_to_search` for an account: its chain, closest first.
pub(crate) async fn account_contexts(pool: &canvas_db::PgPool, account_id: i64) -> Result<Vec<ToolContext>, Fallback> {
    Ok(db::account_chain(pool, account_id).await?.iter().map(|a| ToolContext::Account(a.id)).collect())
}

#[derive(Clone, Debug)]
pub(crate) struct Ranked {
    pub tool: ExternalToolRow,
    key: (u8, u8, usize, i32, u8, u8),
}

/// `potential_matching_tools`: every tool in `contexts` (deleted ones too, as
/// Rails keeps them), sorted by Rails' order clauses.
pub(crate) async fn potential_matching_tools(
    pool: &canvas_db::PgPool,
    contexts: &[ToolContext],
    prefer_1_1: bool,
    preferred_tool_id: Option<i64>,
    original_client_id: Option<i64>,
) -> Result<Vec<Ranked>, Fallback> {
    let (course_ids, account_ids): (Vec<i64>, Vec<i64>) = {
        let mut c = Vec::new();
        let mut a = Vec::new();
        for ctx in contexts {
            match ctx {
                ToolContext::Course(id) => c.push(*id),
                ToolContext::Account(id) => a.push(*id),
            }
        }
        (c, a)
    };
    let tools = db::tools_in_contexts_any_state(pool, &course_ids, &account_ids).await?;
    let preferred_version = if prefer_1_1 { "1.1" } else { "1.3" };
    let mut ranked: Vec<Ranked> = tools
        .into_iter()
        .filter_map(|t| {
            let pos = contexts.iter().position(|c| {
                let (ty, id) = c.parts();
                t.context_type.as_deref() == Some(ty) && t.context_id == Some(id)
            })?;
            let precedence = match (&t.domain, &t.url) {
                (Some(d), _) => 25 - d.split('.').count() as i32,
                (None, Some(_)) => 25,
                (None, None) => 26,
            };
            let key = (
                u8::from(!original_client_id.is_some_and(|k| t.developer_key_id == Some(k))),
                u8::from(t.lti_version != preferred_version),
                pos,
                precedence,
                u8::from(t.identity_hash.as_deref() == Some("duplicate")),
                u8::from(!preferred_tool_id.is_some_and(|p| t.id == p)),
            );
            Some(Ranked { tool: t, key })
        })
        .collect();
    // Rails: original_client_id, version, non-duplicate, context, precedence, preferred
    ranked.sort_by_key(|r| (r.key.0, r.key.1, r.key.4, r.key.2, r.key.3, r.key.5));
    Ok(ranked)
}

/// The outcome of URL matching.
#[derive(Debug)]
pub(crate) enum Match {
    None,
    Tool(Box<ExternalToolRow>),
    /// Two matching tools tie on every sort key; Rails' pick is undefined.
    Ambiguous,
}

fn sort_tuple(r: &Ranked) -> (u8, u8, u8, usize, i32, u8) {
    (r.key.0, r.key.1, r.key.4, r.key.2, r.key.3, r.key.5)
}

/// `find_tool_match`: non-duplicates first; a 1.1 non-duplicate match still
/// loses to a matching 1.3 duplicate.
fn find_tool_match(tools: &[Ranked], detect_ties: bool, matcher: impl Fn(&ExternalToolRow) -> bool) -> Match {
    let first = |pool: &mut dyn Iterator<Item = &Ranked>| -> Match {
        let hits: Vec<&Ranked> = pool.filter(|r| matcher(&r.tool)).collect();
        match hits.as_slice() {
            [] => Match::None,
            [a, b, ..] if detect_ties && sort_tuple(a) == sort_tuple(b) => Match::Ambiguous,
            [a, ..] => Match::Tool(Box::new(a.tool.clone())),
        }
    };
    let non_dup = first(&mut tools.iter().filter(|r| r.tool.identity_hash.as_deref() != Some("duplicate")));
    match non_dup {
        Match::Tool(t) if t.lti_version == "1.3" => Match::Tool(t),
        Match::Ambiguous => Match::Ambiguous,
        _ => first(&mut tools.iter()),
    }
}

/// `find_matching_tool(url, sorted_external_tools)` (outside a test cluster).
pub(crate) fn find_matching_tool(url: &str, tools: &[Ranked]) -> Match {
    matching_tool(url, tools, true)
}

/// Rails `find` takes the first row in query order even when all sort
/// keys tie. Keep that order for callers that can accept either match.
pub(crate) fn first_matching_tool(url: &str, tools: &[Ranked]) -> Option<ExternalToolRow> {
    match matching_tool(url, tools, false) {
        Match::Tool(t) => Some(*t),
        Match::None | Match::Ambiguous => None,
    }
}

fn matching_tool(url: &str, tools: &[Ranked], detect_ties: bool) -> Match {
    for m in [
        find_tool_match(tools, detect_ties, |t| t.url.as_deref().is_some_and(|u| !u.is_empty()) && tool_matches_url(t, url, true)),
        find_tool_match(tools, detect_ties, |t| t.url.as_deref().is_some_and(|u| !u.is_empty()) && tool_matches_url(t, url, false)),
        find_tool_match(tools, detect_ties, |t| t.domain.as_deref().is_some_and(|d| !d.is_empty()) && tool_matches_domain(t, url)),
    ] {
        if !matches!(m, Match::None) {
            return m;
        }
    }
    Match::None
}

/// `Lti::ToolFinder.from_url` for content tags. Equal-ranked matches use the
/// first candidate, preserving the database's id order within each rank.
pub(crate) async fn course_tag_tool(
    pool: &canvas_db::PgPool,
    course: &canvas_db::modules_rows::CourseRow,
    url: Option<&str>,
    preferred: Option<i64>,
    use_controls: bool,
) -> Result<Option<ExternalToolRow>, Fallback> {
    let contexts = course_contexts(pool, course.id, course.account_id).await?;
    let client = match preferred {
        Some(id) => db::find_external_tool(pool, id).await?.and_then(|t| t.developer_key_id),
        None => None,
    };
    let mut ranked = potential_matching_tools(pool, &contexts, false, preferred, client).await?;
    ranked.retain(|r| !matches!(r.tool.workflow_state.as_str(), "deleted" | "disabled"));
    // `available_in_context?` accepts the preferred tool when it has no
    // registration or no control. The general scope also retains all 1.1s.
    let mut pref = ranked
        .iter()
        .find(|r| Some(r.tool.id) == preferred)
        .map(|r| r.tool.clone());
    if use_controls {
        let ids = contexts
            .iter()
            .filter_map(|c| match c {
                ToolContext::Account(id) => Some(*id),
                ToolContext::Course(_) => None,
            })
            .collect::<Vec<_>>();
        let paths = super::lti_apps::context_control_paths(&ids, Some(course.id));
        let available = db::context_control_available_deployment_ids(pool, &paths).await?;
        if let Some(tool) = &pref
            && tool.lti_registration_id.is_some()
            && !available.contains(&tool.id)
            && canvas_db::lti_gates_rows::active_control_paths(pool, &[tool.id])
                .await?
                .iter()
                .any(|(_, path)| paths.contains(path))
        {
            pref = None;
        }
        ranked.retain(|r| r.tool.lti_version == "1.1" || available.contains(&r.tool.id));
    }
    let pref = pref.as_ref();
    let Some(url) = url.filter(|u| !u.trim().is_empty()) else {
        return Ok(pref.cloned());
    };
    let matched = match matching_tool(url, &ranked, false) {
        Match::Tool(t) => Some(*t),
        Match::None | Match::Ambiguous => None,
    };
    if let Some(tool) = pref
        && super::settings::tool_matches_host(tool, url)
        && (tool.lti_version == "1.3" || !matched.as_ref().is_some_and(|t| t.lti_version == "1.3"))
    {
        return Ok(Some(tool.clone()));
    }
    Ok(matched)
}

/// `Lti::ToolFinder.associated_1_1_tool(tool, context, launch_url)`.
pub(crate) async fn associated_1_1_tool(
    pool: &canvas_db::PgPool,
    tool: &ExternalToolRow,
    contexts: &[ToolContext],
    launch_url: Option<&str>,
) -> Result<Option<ExternalToolRow>, Fallback> {
    if tool.lti_version != "1.3" {
        return Ok(None);
    }
    let Some(url) = launch_url.or(tool.url.as_deref()).or(tool.domain.as_deref()) else {
        return Ok(None);
    };
    let contexts: Vec<_> = contexts.iter().map(|c| c.parts()).collect();
    let q = db::MatchingTools {
        contexts: &contexts,
        prefer_1_1: false,
        preferred_tool_id: None,
        original_client_id: None,
        wheres: vec![db::ToolWhere::Version("1.1")],
    };
    find_matching_in(pool, &q, url).await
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
    let mut wheres = vec![db::ToolWhere::Active];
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

/// `find_matching_tool(url, relation)` on Rails' own statements: each
/// matcher takes the first hit in `.not_duplicate` order, and unless that
/// is a 1.3 tool, the first hit in the whole relation's order. Ties in
/// the ORDER BY are left to PostgreSQL, as in Rails.
pub(crate) async fn find_matching_in(
    pool: &canvas_db::PgPool,
    q: &db::MatchingTools<'_>,
    url: &str,
) -> Result<Option<ExternalToolRow>, Fallback> {
    let present = |v: Option<&str>| v.is_some_and(|v| !v.trim().is_empty());
    let matchers: [&(dyn Fn(&ExternalToolRow) -> bool + Sync); 3] = [
        &|t| present(t.url.as_deref()) && tool_matches_url(t, url, true),
        &|t| present(t.url.as_deref()) && tool_matches_url(t, url, false),
        &|t| present(t.domain.as_deref()) && tool_matches_domain(t, url),
    ];
    let not_duplicate = q.load(pool, true).await?;
    let mut all = None;
    for matcher in matchers {
        let hit = not_duplicate.iter().find(|t| matcher(t));
        if let Some(t) = hit.filter(|t| t.lti_version == "1.3") {
            return Ok(Some(t.clone()));
        }
        if all.is_none() {
            all = Some(q.load(pool, false).await?);
        }
        if let Some(t) = all.iter().flatten().find(|t| matcher(t)) {
            return Ok(Some(t.clone()));
        }
    }
    Ok(None)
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
