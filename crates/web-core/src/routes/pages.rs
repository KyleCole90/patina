//! The part of `routes::pages` other areas use; the rest is in
//! rust/crates/web-modules/src/routes/pages.rs.

pub mod api_handlers;
pub use api_handlers::{delete_page_rows, duplicate_page_rows, unique_page_title};
pub mod assignment_json;
pub mod html;
pub use html::{add_temporary_page_facts, course_home_wiki_json, temporary_course_page};
pub mod json;
use canvas_db::pages_store as db;
use canvas_db::pages_store::{CourseRow, GroupRow, WikiPageRow};
use chrono::{NaiveDateTime, TimeZone, Utc};
use serde_json::json;
use crate::api;
use crate::api::Fallback;

// ============================================================================
// Shared context, policy, flag, and slug helpers
// ============================================================================

pub enum PageContext {
    Course(CourseRow),
    Group(GroupRow),
}

impl PageContext {
    pub fn id(&self) -> i64 {
        match self {
            PageContext::Course(c) => c.id,
            PageContext::Group(g) => g.id,
        }
    }

    pub fn context_type(&self) -> &'static str {
        match self {
            PageContext::Course(_) => "Course",
            PageContext::Group(_) => "Group",
        }
    }

    pub fn path_prefix(&self) -> &'static str {
        match self {
            PageContext::Course(_) => "courses",
            PageContext::Group(_) => "groups",
        }
    }

    pub fn account_id(&self) -> i64 {
        match self {
            PageContext::Course(c) => c.account_id,
            PageContext::Group(g) => g.account_id.unwrap_or(g.root_account_id),
        }
    }

    pub fn root_account_id(&self) -> i64 {
        match self {
            PageContext::Course(c) => c.root_account_id,
            PageContext::Group(g) => g.root_account_id,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            PageContext::Course(c) => c.name.as_deref().unwrap_or(""),
            PageContext::Group(g) => g.name.as_deref().unwrap_or(""),
        }
    }

    pub fn wiki_id(&self) -> Option<i64> {
        match self {
            PageContext::Course(c) => c.wiki_id,
            PageContext::Group(g) => g.wiki_id,
        }
    }

    pub fn default_wiki_editing_roles(&self) -> Option<&str> {
        match self {
            PageContext::Course(c) => c.default_wiki_editing_roles.as_deref(),
            PageContext::Group(_) => None,
        }
    }

    pub fn default_roles(&self) -> &'static str {
        match self {
            PageContext::Course(_) => "teachers",
            PageContext::Group(_) => "members",
        }
    }

    pub fn conditional_release(&self) -> bool {
        match self {
            PageContext::Course(c) => {
                canvas_policy::facts::Settings::parse(c.settings.as_deref())
                    .truthy("conditional_release")
            }
            PageContext::Group(_) => false,
        }
    }

    pub fn course(&self) -> Option<&CourseRow> {
        match self {
            PageContext::Course(c) => Some(c),
            PageContext::Group(_) => None,
        }
    }
}

pub use super::courses::unauthorized;

/// `Wiki#find_page(param)`
pub async fn find_wiki_page(
    pool: &canvas_db::PgPool,
    wiki_id: i64,
    param: &str,
    permanent_page_links: bool,
) -> Result<Option<WikiPageRow>, Fallback> {
    if let Some(rest) = param.strip_prefix("page_id:") {
        if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
            // `where(id: match[1].to_i)` past a bigint raises
            let Ok(id) = rest.parse::<i64>() else {
                let n = rest.trim_start_matches('0');
                return Err(Fallback::raised(
                    "ActiveModel::RangeError",
                    format!("{n} is out of range for ActiveModel::Type::Integer with limit 8 bytes"),
                ));
            };
            return Ok(db::find_page_by_explicit_id(pool, wiki_id, id).await?);
        }
    }
    let slug = crate::stringex::to_url(param);
    if permanent_page_links {
        if let Some(p) = db::find_page_by_lookup_slug(pool, wiki_id, param, false).await? {
            return Ok(Some(p));
        }
        if slug != param {
            if let Some(p) = db::find_page_by_lookup_slug(pool, wiki_id, &slug, false).await? {
                return Ok(Some(p));
            }
        }
    }
    let mut urls = vec![param.to_string()];
    if slug != param {
        urls.push(slug);
    }
    if let Some(p) = db::find_page_by_urls(pool, wiki_id, &urls, false).await? {
        return Ok(Some(p));
    }
    // Fallback to id: `param.to_i` (Ruby leading digits)
    let id = api::paginate::ruby_to_i(param);
    if id > 0 {
        if let Some(p) = db::find_page_by_id(pool, wiki_id, id, false).await? {
            return Ok(Some(p));
        }
    }
    Ok(None)
}

pub fn iso8601(t: NaiveDateTime) -> String {
    api::json::time(Utc.from_utc_datetime(&t))
}

/// `authorized_action` rendered the 401 and the action calls
/// `render_unauthorized_action` again: `AbstractController::DoubleRenderError`.
pub fn double_render_error() -> Fallback {
    Fallback::raised(
        "AbstractController::DoubleRenderError",
        "Render and/or redirect were called multiple times in this action. Please note that you may only call render OR redirect, and at most once per action. Also note that neither redirect nor render terminate execution of the action, so if you want to exit an action after redirecting, you need to do something like \"redirect_to(...); return\".".into(),
    )
}
