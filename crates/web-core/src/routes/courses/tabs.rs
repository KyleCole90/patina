//! The part of `routes::courses::tabs` other areas use; the rest is in
//! rust/crates/web-courses/src/routes/courses/tabs.rs.

use canvas_db::courses_rows as cdb;
use canvas_db::feature_flags::ContextRef;
use canvas_db::nav_tabs as ndb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::Model;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};
use crate::api::{Call, Fallback};
use crate::page::context::{ToolScope, scope_tool_rights, scope_tool_tabs};
use crate::page::nav;
use crate::page::nav::{CourseFacts, Tab, TabId};
use crate::routes::courses::settings::{flag_enabled, resolve_inherited_bool};
use crate::routes::courses::{Perm, ruby_array};

pub fn context_origin(host: Option<&str>) -> String {
    format!("http://{}", host.unwrap_or("localhost"))
}

/// Origin matching Rails' `ActionController::UrlFor#url_options` +
/// `ActionDispatch::Http::URL.build_host_url` when `url_for(host: HostUrl.context_host(...))`
/// runs: uses the request's scheme and non-default port with the context host.
pub fn context_origin_for(host: Option<&str>, req_origin: &str) -> String {
    let (scheme, req_authority) = req_origin.split_once("://").unwrap_or(("http", req_origin));
    let (_, req_port) = split_host_port(req_authority);
    let optional_port = req_port.filter(|&p| {
        !((scheme.eq_ignore_ascii_case("http") && p == "80")
            || (scheme.eq_ignore_ascii_case("https") && p == "443"))
    });
    let raw_host = host.unwrap_or("localhost");
    let raw_host = raw_host.split_once("://").map_or(raw_host, |(_, rest)| rest);
    let (ctx_host, _) = split_host_port(raw_host);
    match optional_port {
        Some(port) => format!("{scheme}://{ctx_host}:{port}"),
        None => format!("{scheme}://{ctx_host}"),
    }
}

fn split_host_port(authority: &str) -> (&str, Option<&str>) {
    if let Some(rest) = authority.strip_prefix('[')
        && let Some(end) = rest.find(']')
    {
        let host = &authority[..=end + 1];
        let port = rest[end + 1..]
            .strip_prefix(':')
            .filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
        return (host, port);
    }
    if let Some((h, p)) = authority.rsplit_once(':')
        && !h.contains(':')
        && !p.is_empty()
        && p.bytes().all(|b| b.is_ascii_digit())
    {
        return (h, Some(p));
    }
    (authority, None)
}

/// `tabs_available_json(course, user, session, ["external"])`, as
/// `course_json`'s `tabs`; `None` when the user can't read the course.
pub async fn course_tabs_values(call: &Call, course: &cdb::CourseFull) -> Result<Option<Vec<Value>>, Fallback> {
    let subject_tabs = ruby_array(&call.params, "include").unwrap_or_default().iter().any(|i| i == "course_subject_tabs");
    let Some((true, tabs)) = compute_course_tabs(call, course, subject_tabs).await? else {
        return Ok(None);
    };
    let ctx_origin = context_origin_for(call.ctx.test_host.as_deref(), &call.origin);
    Ok(Some(
        tabs.iter()
            .enumerate()
            .map(|(i, t)| tab_to_json(t, i + 1, &ctx_origin, &call.origin, "courses", &course.id.to_string()))
            .collect(),
    ))
}

/// `tabs_available_json(group, ...)` for a group the caller already authorized
/// (also `group_json`'s `include[]=tabs`).
pub async fn group_tabs_values(
    call: &Call,
    group_id: i64,
    context_type: &str,
    context_id: i64,
    account_id: i64,
    host: Option<&str>,
) -> Result<Vec<Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let new_collab = if context_type == "Course" {
        flag_enabled(call, ContextRef::Course(context_id), "new_collaborations").await?
    } else {
        flag_enabled(call, ContextRef::Account(account_id), "new_collaborations").await?
    };
    let chain: Vec<i64> = cdb::account_chain(pool, account_id).await?.iter().map(|a| a.id).collect();
    // `context_tabs` keeps Conferences only under `WebConference.config`
    // with no context: an enabled conference plugin
    let content = ndb::group_content(pool, group_id, context_type, context_id, &chain).await?;
    let g = nav::GroupFacts { id: group_id, new_collaborations: new_collab, content };
    // the caller has `read`, so the conference and collaboration tabs are listed
    let tabs = nav::group_tabs(&g, &|r| r == "read");

    let ctx_origin = context_origin_for(host, &call.origin);
    Ok(tabs
        .iter()
        .enumerate()
        .map(|(i, t)| tab_to_json(t, i + 1, &ctx_origin, &call.origin, "groups", &group_id.to_string()))
        .collect())
}

// ============================================================================
// Shared course-tab computation (mirrors `Course#tabs_available(..., api: true)`)
// ============================================================================

pub async fn compute_course_tabs(
    call: &Call,
    course: &cdb::CourseFull,
    subject_tabs: bool,
) -> Result<Option<(bool, Vec<Tab>)>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let ctx = ContextRef::Course(course.id);
    let account = ContextRef::Account(course.account_id);
    let root = ContextRef::Account(course.root_account_id);
    let chain = cdb::account_chain(pool, course.account_id).await?;
    let chain_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    // `elementary_enabled?`, `elementary_homeroom_course?`, `elementary_subject_course?`
    let k5 = resolve_inherited_bool(&chain, "enable_as_k5_account", false)?.0;
    let k5_homeroom = k5 && course.homeroom_course;
    let k5_subject = k5 && !course.homeroom_course;
    // `horizon_course?`
    let horizon = course.horizon_course && flag_enabled(call, account, "horizon_course_setting").await?;
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let all_tools = ndb::active_tools(pool).await?;
    let tool_scope = ToolScope { course: Some(course.id), chain: &chain_ids };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: chain_ids.iter().copied().map(AccountId).collect(),
        ..Default::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    let mut names = nav::rights::course();
    names.extend(scope_tool_rights::<canvas_policy::facts::Course>(&all_tools, "course_navigation", &tool_scope));
    let rights: std::collections::HashMap<&'static str, bool> = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            names
                .iter()
                .map(|&r| (r, p.grants(c, me.map(UserId), r)))
                .collect()
        })
        .await?;

    let can_read = rights["read"];
    if !can_read {
        return Ok(Some((false, vec![])));
    }

    let granted = |p: &str| {
        canvas_policy::facts::Course::right(p).is_some_and(|r| rights.get(r).copied().unwrap_or(false))
    };
    let locale = crate::api::locale::current();
    let lti_next = flag_enabled(call, root, "lti_registrations_next").await?;
    // `include_external` is false for a homeroom
    let (tools, quiz_tools) = if k5_homeroom {
        (vec![], vec![])
    } else {
        scope_tool_tabs(
            pool,
            &all_tools,
            "course_navigation",
            &tool_scope,
            lti_next,
            flag_enabled(call, ctx, "analytics_2").await?,
            false,
            locale,
            granted,
        )
        .await?
    };
    // `Course#tab_configuration` under `canvas_k6_theme`
    let config = if course.tab_configuration.is_none() && flag_enabled(call, ctx, "canvas_k6_theme").await? {
        nav::canvas_k6_tab_configuration().into_iter().map(|(id, h)| (id, h.unwrap_or(false))).collect()
    } else {
        parse_tab_config_pairs(course.tab_configuration.as_deref())?
    };
    let s = Settings::parse(course.settings.as_deref());
    let mut content = ndb::course_content(pool, course.id).await?;
    let ams = flag_enabled(call, root, "ams_root_account_integration").await?
        && flag_enabled(call, ctx, "ams_course_integration").await?;
    // `Context#active_record_types` counts AMS as quiz content
    content.quizzes |= ams;
    // `SmartSearch.smart_search_available?`
    content.smart_search = flag_enabled(call, ctx, "smart_search").await?
        && crate::page::context::bedrock_client_present(&call.ctx).await?;
    // `has_studio_integration?`: an available arc.instructure.com tool
    if flag_enabled(call, ctx, "youtube_migration").await? {
        let deployments = if lti_next {
            let mut root_first = chain_ids.clone();
            root_first.reverse();
            Some(crate::page::context::control_deployments(pool, &root_first, Some(course.id)).await?)
        } else {
            None
        };
        content.youtube_migration = all_tools.iter().any(|t| {
            tool_scope.has(t)
                && t.domain.as_deref() == Some("arc.instructure.com")
                && (t.lti_version == "1.1" || deployments.as_ref().is_none_or(|d| d.contains(&t.id)))
        });
    }
    let a11y_checker = (flag_enabled(call, account, "a11y_checker").await?
        && flag_enabled(call, ctx, "a11y_checker_eap").await?)
        || flag_enabled(call, account, "a11y_checker_ga1").await?;
    let cf = CourseFacts {
        id: course.id,
        config,
        course_paces: s.truthy("enable_course_paces"),
        a11y_checker,
        ai_experiences: flag_enabled(call, ctx, "ai_experiences").await?,
        notebook: flag_enabled(call, account, "notebook").await?,
        new_collaborations: flag_enabled(call, ctx, "new_collaborations").await?,
        template: course.template,
        allow_student_discussion_topics: s.not_false("allow_student_discussion_topics"),
        content,
        tools,
    };
    let can = |r: &str| rights.get(r).copied().unwrap_or(false);
    // `NavMenuLinkTabs.course_tabs` under the root's `nav_menu_links`
    let mut links = Vec::new();
    if !k5_homeroom && flag_enabled(call, root, "nav_menu_links").await? {
        let rows = canvas_db::courses_self_enroll::course_nav_menu_links(pool, course.id, &chain_ids).await?;
        for (id, label, url, _) in rows {
            links.push(nav::Tab::menu_link(id, &label, url));
        }
    }
    let mut tabs = if k5_homeroom {
        nav::elementary_homeroom_nav_tabs(&cf, &can)
    } else if k5_subject && subject_tabs {
        let groups = cdb::course_has_active_groups(pool, course.id).await?;
        nav::course_subject_tabs_with_links(&cf, &can, groups, links)
    } else if k5_subject {
        nav::elementary_course_nav_tabs_with_links(&cf, &can, links, true)
    } else {
        nav::course_tabs_full(&cf, &can, horizon, true, false, links)
    };
    // `NewQuizzesHelper.override_item_banks_tab`
    let banks = crate::i18n::t(locale, "tabs.item_banks", "Item Banks", &[]);
    if ams || flag_enabled(call, ctx, "new_quizzes_native_experience").await? {
        let href = format!("/courses/{}/{}", course.id, if ams { "item_banks" } else { "banks" });
        nav::override_item_banks(&mut tabs, &banks, &href, ams);
    }
    // the item banks tab only for a user who may manage content or assignments
    if !nav::rights::GRANULAR_MANAGE_COURSE_CONTENT.iter().chain(nav::rights::GRANULAR_MANAGE_ASSIGNMENT).any(|r| can(r))
        && let Some(at) = tabs.iter().position(|t| t.label == banks && (t.external || t.id == TabId::Builtin(nav::TAB_ITEM_BANKS)))
    {
        tabs.remove(at);
    }
    // `context_tabs` then drops quiz LTI tabs (an overridden item banks tab
    // no longer names its tool) unless `new_quizzes_navigation_placements_enabled?`
    if !quiz_tools.is_empty()
        && !(flag_enabled(call, ContextRef::Account(site_admin), "new_quizzes_account_course_level_item_banks").await?
            && flag_enabled(call, ctx, "quizzes_next").await?)
    {
        tabs.retain(|t| !matches!(t.id, TabId::Tool(i) if quiz_tools.contains(&i)));
    }
    Ok(Some((true, tabs)))
}

pub fn parse_tab_config_pairs(raw: Option<&str>) -> Result<Vec<(TabId, bool)>, Fallback> {
    crate::page::context::tab_configuration(raw)
}

/// `Api::V1::Tab#tab_json`.
pub fn tab_to_json(
    tab: &Tab,
    position: usize,
    ctx_origin: &str,
    req_origin: &str,
    ctx_plural: &str,
    ctx_id: &str,
) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(tab.css_class));
    m.insert("html_url".into(), json!(tab.href));
    // `nav_menu_link_url`: an absolute link keeps its URL
    let full = if matches!(tab.id, TabId::NavMenuLink(_)) && !tab.href.starts_with('/') {
        tab.href.clone()
    } else {
        format!("{ctx_origin}{}", tab.href)
    };
    m.insert("full_url".into(), json!(full));
    m.insert("position".into(), json!(position));
    if tab.hidden {
        m.insert("hidden".into(), json!(true));
    }
    if tab.unused {
        m.insert("unused".into(), json!(true));
    }
    let vis = if tab.css_class == "settings" || tab.unused || tab.hidden {
        "admins"
    } else {
        tab.visibility.as_deref().unwrap_or("public")
    };
    m.insert("visibility".into(), json!(vis));
    m.insert("label".into(), tab.raw_label.clone().unwrap_or_else(|| json!(tab.localized_label(crate::api::locale::current()))));
    m.insert("type".into(), json!(if tab.external { "external" } else { "internal" }));
    if tab.external {
        if let TabId::Tool(tool_id) = tab.id {
            if ctx_plural == "users" {
                m.insert("url".into(), Value::Null);
            } else {
                let launch_type = if ctx_plural == "accounts" {
                    "account_navigation"
                } else {
                    "course_navigation"
                };
                m.insert(
                    "url".into(),
                    json!(format!(
                        "{req_origin}/api/v1/{ctx_plural}/{ctx_id}/external_tools/sessionless_launch?id={tool_id}&launch_type={launch_type}"
                    )),
                );
            }
        }
    }
    Value::Object(m)
}

#[cfg(test)]
mod tests {
    use super::context_origin_for;

    #[test]
    fn context_origin_preserves_non_default_port_and_scheme() {
        assert_eq!(context_origin_for(None, "http://localhost:3000"), "http://localhost:3000");
        assert_eq!(context_origin_for(None, "http://localhost:80"), "http://localhost");
        assert_eq!(context_origin_for(None, "http://localhost"), "http://localhost");
        assert_eq!(context_origin_for(Some("foo.test:9000"), "http://localhost"), "http://foo.test");
        assert_eq!(context_origin_for(Some("foo.test:9000"), "http://localhost:3000"), "http://foo.test:3000");
        assert_eq!(context_origin_for(None, "https://localhost:443"), "https://localhost");
        assert_eq!(context_origin_for(None, "https://localhost:8443"), "https://localhost:8443");
    }
}
