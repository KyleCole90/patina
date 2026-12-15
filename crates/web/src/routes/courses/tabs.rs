//! `TabsController#index` (users, courses, accounts, groups) and
//! `TabsController#update` (courses).

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::id::GlobalId;
use canvas_core::yaml::{self, Value as YamlVal};
use canvas_db::courses_rows as cdb;
use canvas_db::feature_flags::ContextRef;
use canvas_db::nav_tabs as ndb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::Model;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::page::context::{ToolGate, ToolScope, scope_tool_rights, scope_tool_tabs, tool_permissions, tool_tabs};
use crate::page::nav::{self, AccountFacts, CourseFacts, TAB_HOME, TAB_SETTINGS, Tab, TabId, ToolTab};
use crate::routes::courses::settings::{
    bool_setting, english_context_full, flag_enabled, param_to_bool, resolve_inherited_bool,
};
use crate::routes::courses::{
    Outcome, Perm, accept_language, english, find_course_full, require_user, ruby_array,
    strip_json, test_host, unauthorized,
};

pub async fn user_tabs(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let host = test_host(&req);
    api::serve(app, req, move |call| user_tabs_action(call, user_id, lang, host)).await
}

pub async fn course_tabs(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let host = test_host(&req);
    api::serve(app, req, move |call| course_tabs_action(call, course_id, lang, host)).await
}

pub async fn account_tabs(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let host = test_host(&req);
    api::serve(app, req, move |call| account_tabs_action(call, account_id, lang, host)).await
}

pub async fn group_tabs(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let host = test_host(&req);
    api::serve(app, req, move |call| group_tabs_action(call, group_id, lang, host)).await
}

pub async fn update_course_tab(
    State(app): State<AppState>,
    Path((course_id, tab_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let host = test_host(&req);
    api::serve_json(app, req, move |call| {
        update_course_tab_action(call, course_id, tab_id, lang, host)
    })
    .await
}

fn context_origin(host: Option<&str>) -> String {
    format!("http://{}", host.unwrap_or("localhost"))
}

// ============================================================================
// `GET /api/v1/users/:user_id/tabs` (221 reqs in check suite!)
// ============================================================================

async fn user_tabs_action(
    call: Call,
    raw_user: String,
    lang: Option<String>,
    host: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();

    let target_uid = if raw_user == "self" {
        me
    } else {
        match crate::api::find::user_id(pool, call.ctx.domain_root_account.id, Some(me), &raw_user).await? {
            Some(id) => id,
            None => return Ok(call.error(ApiError::NotFound)),
        }
    };

    let facts = cdb::load_user_tabs_facts(pool, target_uid, call.ctx.domain_root_account.id).await?;
    if !facts.exists {
        return Ok(call.error(ApiError::NotFound));
    }

    // `if @context.grants_right?(@current_user, session, :read) ... else raise ActiveRecord::RecordNotFound`
    if target_uid != me {
        let scope = GroupScope {
            users: vec![UserId(me), UserId(target_uid)],
            accounts: vec![AccountId(call.ctx.domain_root_account.id)],
            ..Default::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        let can_read = perm
            .ask(|p| p.grants(&p.facts.users[&UserId(target_uid)], Some(UserId(me)), "read"))
            .await?;
        if !can_read {
            return Ok(call.error(ApiError::NotFound));
        }
    }

    let root_id = call.ctx.domain_root_account.id;

    let root_chain = cdb::account_chain(pool, root_id).await?;
    let user_tools = user_tool_tabs(&call, root_id, me).await?;

    let root_settings = Settings::parse(root_chain.first().and_then(|a| a.settings.as_deref()));

    let enable_profiles = bool_setting(&root_settings, "enable_profiles", false)?;
    let root_eportfolios_disabled = root_settings
        .get("enable_eportfolios")
        .and_then(|v| v.as_bool())
        == Some(false);
    let eportfolios_enabled = facts.associated_root_account_ids.is_empty()
        || (facts.associated_root_account_ids.contains(&root_id) && !root_eportfolios_disabled);
    let eportfolio_dep = if eportfolios_enabled {
        flag_enabled(&call, ContextRef::Account(root_id), "eportfolio_deprecation_notice").await?
    } else {
        false
    };

    let mut tabs = vec![
        Tab::link(1, "Notifications", "notifications", "/profile/communication"),
        Tab::link(2, "Files", "files", "/files"),
        Tab::link(4, "Settings", "profile_settings", "/profile/settings"),
    ];
    if enable_profiles {
        tabs.insert(1, Tab::link(0, "Profile", "profile", "/profile"));
    }
    if eportfolios_enabled {
        let label = if eportfolio_dep {
            "ePortfolios (Legacy)"
        } else {
            "ePortfolios"
        };
        tabs.push(Tab::link(3, label, "eportfolios", "/dashboard/eportfolios"));
    }
    if facts.has_non_student_enrollment || facts.has_account_membership {
        tabs.push(Tab::link(8, "Shared Content", "content_shares", "/profile/content_shares"));
    }
    for t in user_tools {
        let href = if t.blank {
            format!("/users/{target_uid}/external_tools/{}?display=borderless", t.tool_id)
        } else {
            format!("/users/{target_uid}/external_tools/{}", t.tool_id)
        };
        tabs.push(Tab {
            id: TabId::Tool(t.tool_id),
            label: t.label,
            raw_label: t.raw_label,
            css_class: format!("context_external_tool_{}", t.tool_id),
            href,
            target: t.blank.then(|| "_blank".to_string()),
            visibility: t.visibility,
            external: true,
            hidden: t.hidden,
            unused: false,
        });
    }
    if facts.fake_student {
        tabs.truncate(2);
    }
    if facts.has_active_observees {
        tabs.push(Tab::link(5, "Observing", "observees", "/profile/observees"));
    }
    tabs.push(Tab::link(
        7,
        "Global Announcements",
        "past_global_announcements",
        "/account_notifications",
    ));
    // `insert_nav_menu_link_tabs`: the root account's `user_nav` links
    if flag_enabled(&call, ContextRef::Account(root_id), "nav_menu_links").await? {
        for (id, label, url) in ndb::account_menu_links(pool, &[root_id], true).await? {
            tabs.push(Tab::menu_link(id, &label, url));
        }
    }

    let ctx_origin = context_origin(host.as_deref());
    let out: Vec<Value> = tabs
        .iter()
        .enumerate()
        .map(|(i, t)| tab_to_json(t, i + 1, &ctx_origin, &call.origin, "users", &target_uid.to_string()))
        .collect();
    Ok(call.json(Value::Array(out)))
}

// ============================================================================
// `GET /api/v1/courses/:course_id/tabs` & `PUT /api/v1/courses/:course_id/tabs/:tab_id`
// ============================================================================

async fn course_tabs_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
    host: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    let includes = ruby_array(&call.params, "include").unwrap_or_default();
    // `course_subject_tabs` only changes a K-5 subject course
    let subject_tabs = includes.iter().any(|i| i == "course_subject_tabs");

    let (can_read, tabs) = match compute_course_tabs(&call, &course, subject_tabs).await? {
        Some(v) => v,
        None => return Ok(call.error(ApiError::NotFound)),
    };
    if !can_read {
        return Ok(call.error(ApiError::NotFound));
    }

    let ctx_origin = context_origin(host.as_deref());
    let out: Vec<Value> = tabs
        .iter()
        .enumerate()
        .map(|(i, t)| tab_to_json(t, i + 1, &ctx_origin, &call.origin, "courses", &course.id.to_string()))
        .collect();
    Ok(call.json(Value::Array(out)))
}

/// `tabs_available_json(course, user, session, ["external"])`, as
/// `course_json`'s `tabs`; `None` when the user can't read the course.
pub(crate) async fn course_tabs_values(call: &Call, course: &cdb::CourseFull) -> Result<Option<Vec<Value>>, Fallback> {
    let subject_tabs = ruby_array(&call.params, "include").unwrap_or_default().iter().any(|i| i == "course_subject_tabs");
    let Some((true, tabs)) = compute_course_tabs(call, course, subject_tabs).await? else {
        return Ok(None);
    };
    let ctx_origin = context_origin(call.ctx.test_host.as_deref());
    Ok(Some(
        tabs.iter()
            .enumerate()
            .map(|(i, t)| tab_to_json(t, i + 1, &ctx_origin, &call.origin, "courses", &course.id.to_string()))
            .collect(),
    ))
}

async fn update_course_tab_action(
    call: Call,
    raw_course: String,
    raw_tab: String,
    lang: Option<String>,
    host: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context_full(&call, &course).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_edit = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                me.map(UserId),
                "manage_course_content_edit",
            )
        })
        .await?;
    if !can_edit {
        return Ok(unauthorized(&call));
    }

    // `context_tabs` reads `tab_configuration` first, so its raises come first
    let mut stored: Vec<TabCfgEntry> = parse_tab_config_entries(course.tab_configuration.as_deref())?;
    let Some((_can_read, tabs)) = compute_course_tabs(&call, &course, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let css_class = strip_json(&raw_tab);
    let Some(found_idx) = tabs.iter().position(|t| t.css_class == css_class) else {
        return Err(Fallback::nil_method("with_indifferent_access"));
    };
    // `tab_configuration` is `canvas_k6_tab_configuration`'s full tab hashes
    // when unset under canvas_k6_theme; they're kept only when the counts match
    if course.tab_configuration.is_none()
        && tabs.len() == crate::page::nav::canvas_k6_tab_configuration().len()
        && flag_enabled(&call, ContextRef::Course(course.id), "canvas_k6_theme").await?
    {
        let content = ndb::course_content(call.ctx.app.db.default_pool(), course.id).await?;
        let defaults = crate::page::nav::course_defaults(course.id, content.conference_tab_name());
        for (id, hidden) in crate::page::nav::canvas_k6_tab_configuration() {
            let t = defaults.iter().find(|t| t.id == id).expect("K-6 default tab");
            let TabId::Builtin(n) = id else { unreachable!("built-in K-6 tab") };
            let (href, icon) = super::settings_html::builtin_tab_route(n);
            let key = |s: &str| YamlVal::Str(s.to_string());
            let mut pairs = vec![
                (key("id"), YamlVal::Int(n)),
                (key("label"), key(&t.label)),
                (key("css_class"), key(&t.css_class)),
                (key("href"), YamlVal::Symbol(href.into())),
            ];
            if let Some(icon) = icon {
                pairs.push((key("icon"), key(icon)));
            }
            if let Some(v) = &t.visibility {
                pairs.push((key("visibility"), key(v)));
            }
            if let Some(h) = hidden {
                pairs.push((key("hidden"), YamlVal::Bool(h)));
            }
            stored.push(TabCfgEntry { id: Some(id), pairs, indifferent: true });
        }
    }
    let mut tab = tabs[found_idx].clone();
    let mut tab_pos = found_idx + 1;

    // Build / normalize tab_configuration
    let mut tab_config = stored.clone();
    if tab_config.is_empty() || tab_config.len() != tabs.len() {
        tab_config = tabs
            .iter()
            .enumerate()
            .map(|(i, t)| TabCfgEntry::fresh(&t.id, t.hidden, (i + 1) as i64))
            .collect();
    }

    if matches!(tab.id, TabId::Builtin(TAB_HOME) | TabId::Builtin(TAB_SETTINGS)) {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": format!("{css_class} is not manageable") }),
        )));
    }

    let new_pos: Option<usize> = if let Some(raw_pos) = call.params.get("position") {
        let p: i64 = raw_pos.parse().unwrap_or(0);
        if p <= 1 || (p as usize) >= tab_config.len() + 1 {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "error": "That tab location is invalid" }),
            )));
        }
        Some(p as usize)
    } else {
        None
    };

    let pos = match tab_config.iter().position(|e| e.id.as_ref() == Some(&tab.id)) {
        Some(p) => p,
        None => {
            let insert_at = tab_pos.saturating_sub(1).min(tab_config.len());
            let mut entry = TabCfgEntry::fresh(&tab.id, tab.hidden, tab_pos as i64);
            // `tab.with_indifferent_access.slice(*%w[id hidden position])`
            entry.indifferent = true;
            tab_config.insert(insert_at, entry);
            insert_at
        }
    };

    if call.params.has("hidden") {
        let hidden = param_to_bool(call.params.value("hidden"))?;
        if hidden {
            tab.hidden = true;
            tab_config[pos].set_hidden(true);
        } else {
            tab.hidden = false;
            tab_config[pos].set_hidden(false);
        }
    }

    if let Some(np) = new_pos {
        let entry = tab_config.remove(pos);
        tab_config.insert(np - 1, entry);
        tab_pos = np;
    }

    // Encode `tab_configuration` as Ruby YAML array of hashes
    // `if @context.tab_configuration != tab_config` (Hash#== ignores key order)
    let same_hash = |a: &TabCfgEntry, b: &TabCfgEntry| {
        a.pairs.len() == b.pairs.len() && a.pairs.iter().all(|p| b.pairs.contains(p))
    };
    if stored.len() != tab_config.len() || !stored.iter().zip(&tab_config).all(|(a, b)| same_hash(a, b)) {
        let yaml_items: Vec<YamlVal> = tab_config.iter().map(TabCfgEntry::yaml).collect();
        let encoded = yaml::encode(&YamlVal::Array(yaml_items));
        let pool = call.ctx.app.db.default_pool();
        let now = call.ctx.clock.now_naive();
        // before_save `touch_root_folder_if_necessary`
        if files_tab_hidden_changed(course.tab_configuration.as_deref(), &tab_config)? {
            let root = canvas_db::files_store::get_or_create_root_folder(pool, "Course", course.id, course.root_account_id, now)
                .await?;
            cdb::touch_folder(pool, root.id, now).await.map_err(Fallback::after_write)?;
        }
        cdb::update_course_tab_configuration(pool, course.id, &encoded, now)
            .await
            .map_err(Fallback::after_write)?;
    }

    let ctx_origin = context_origin(host.as_deref());
    Ok(call.json(tab_to_json(&tab, tab_pos, &ctx_origin, &call.origin, "courses", &course.id.to_string())))
}

// ============================================================================
// `GET /api/v1/accounts/:account_id/tabs`
// ============================================================================

async fn account_tabs_action(
    call: Call,
    raw_account: String,
    lang: Option<String>,
    host: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let Some(gid) = crate::api::find::account_id(&call.ctx, &raw_account).await?.map(GlobalId) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(account) = ndb::account(pool, gid.0).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if account.workflow_state != "active" {
        return Ok(call.error(ApiError::NotFound));
    }
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let is_site_admin = account.id == site_admin;
    let root = account.root_account_id.filter(|&r| r != 0).unwrap_or(account.id);
    let chain = cdb::account_chain(pool, account.id).await?;
    let chain_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(root), AccountId(site_admin), AccountId(account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let all_tools = ndb::active_tools(pool).await?;
    let tool_scope = ToolScope { course: None, chain: &chain_ids };
    let mut right_names: Vec<&'static str> = nav::rights::ACCOUNT.to_vec();
    right_names.extend_from_slice(&["read", "read_as_admin"]);
    right_names.extend(scope_tool_rights::<canvas_policy::facts::Account>(&all_tools, "account_navigation", &tool_scope));
    let rights: std::collections::HashMap<&'static str, bool> = perm
        .ask(|p| {
            let a = &p.facts.accounts[&AccountId(account.id)];
            right_names
                .iter()
                .map(|&r| (r, p.grants(a, Some(UserId(me)), r)))
                .collect()
        })
        .await?;
    if !rights["read"] {
        return Ok(call.error(ApiError::NotFound));
    }

    let is_root = root == account.id;
    let granted = |p: &str| {
        canvas_policy::facts::Account::right(p).is_some_and(|r| rights.get(r).copied().unwrap_or(false))
    };
    let (tools, quiz_tools) = scope_tool_tabs(
        pool,
        &all_tools,
        "account_navigation",
        &tool_scope,
        flag_enabled(&call, ContextRef::Account(root), "lti_registrations_next").await?,
        flag_enabled(&call, ContextRef::Account(account.id), "admin_analytics").await?,
        !is_root,
        "en",
        granted,
    )
    .await?;
    let root_settings = Settings::parse(chain.last().and_then(|a| a.settings.as_deref()));
    let a11y = flag_enabled(&call, ContextRef::Account(account.id), "a11y_checker").await?
        || flag_enabled(&call, ContextRef::Account(site_admin), "a11y_checker_ga2_features").await?;
    let stats =
        flag_enabled(&call, ContextRef::Account(site_admin), "a11y_checker_account_statistics")
            .await?
            && a11y;
    let af = AccountFacts {
        id: account.id,
        root: is_root,
        site_admin: is_site_admin,
        allow_sis_import: account.allow_sis_import,
        new_reports_ui: flag_enabled(&call, ContextRef::Account(account.id), "new_account_reports_ui").await?,
        grading_scheme_updates: flag_enabled(&call, ContextRef::Account(site_admin), "grading_scheme_updates").await?,
        a11y_statistics: stats,
        branding_allowed: is_root || bool_setting(&root_settings, "sub_account_includes", false)?,
        sub_account_apps: flag_enabled(&call, ContextRef::Account(root), "canvas_apps_sub_account_access").await?
            && flag_enabled(&call, ContextRef::Account(root), "lti_registrations_usage_data").await?,
        // `can_see_admin_tools_tab?` is false on site admin
        admin_tools: !is_site_admin && ["undelete_courses", "view_course_changes", "view_grade_changes", "view_notifications"]
            .iter()
            .any(|p| rights[p]),
        eportfolios_deprecated: root_settings.get("enable_eportfolios").and_then(|v| v.as_bool()) == Some(true)
            && flag_enabled(&call, ContextRef::Account(root), "eportfolio_deprecation_notice").await?,
        release_notes: is_site_admin && crate::release_note::enabled(&call.ctx).await,
        tools,
    };
    let can = |r: &str| rights.get(r).copied().unwrap_or(false);
    // `NavMenuLinkTabs.account_tabs` under the root's `nav_menu_links`
    let links = if flag_enabled(&call, ContextRef::Account(root), "nav_menu_links").await? {
        ndb::account_menu_links(pool, &chain_ids, false)
            .await?
            .into_iter()
            .map(|(id, label, url)| Tab::menu_link(id, &label, url))
            .collect()
    } else {
        vec![]
    };
    let mut tabs = nav::account_tabs_with_links(&af, &can, links);
    // `Account#to_param`
    let param = if is_site_admin { "site_admin".to_string() } else { account.id.to_string() };
    if flag_enabled(&call, ContextRef::Account(account.id), "new_quizzes_native_experience").await? {
        nav::override_item_banks(&mut tabs, "Item Banks", &format!("/accounts/{param}/banks"), false);
    }
    // `context_tabs` drops quiz LTI tabs unless `new_quizzes_navigation_placements_enabled?`
    if !quiz_tools.is_empty()
        && !(flag_enabled(&call, ContextRef::Account(site_admin), "new_quizzes_account_course_level_item_banks").await?
            && flag_enabled(&call, ContextRef::Account(account.id), "quizzes_next").await?)
    {
        tabs.retain(|t| !matches!(t.id, TabId::Tool(i) if quiz_tools.contains(&i)));
    }
    let ctx_origin = context_origin(host.as_deref());
    let out: Vec<Value> = tabs
        .iter()
        .enumerate()
        .map(|(i, t)| tab_to_json(t, i + 1, &ctx_origin, &call.origin, "accounts", &param))
        .collect();
    Ok(call.json(Value::Array(out)))
}

// ============================================================================
// `GET /api/v1/groups/:group_id/tabs`
// ============================================================================

async fn group_tabs_action(
    call: Call,
    raw_group: String,
    lang: Option<String>,
    host: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let Some(gid) = crate::api::find::group_id(&call.ctx, &raw_group).await?.map(GlobalId) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(group) = cdb::group_by_id(pool, gid.0).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let mut scope = GroupScope {
        users: vec![UserId(me)],
        groups: vec![group.id],
        accounts: vec![AccountId(group.account_id), AccountId(group.root_account_id)],
        ..Default::default()
    };
    if group.context_type == "Course" {
        scope.courses.push(CourseId(group.context_id));
    }
    let mut perm = Perm::load(&call, &scope).await?;
    let can_read = perm
        .ask(|p| {
            p.facts
                .group_facts
                .groups
                .get(&group.id)
                .is_some_and(|g| p.grants(g, Some(UserId(me)), "read"))
        })
        .await?;
    if !can_read {
        return Ok(call.error(ApiError::NotFound));
    }

    let out = group_tabs_values(&call, group.id, &group.context_type, group.context_id, group.account_id, host.as_deref()).await?;
    Ok(call.json(Value::Array(out)))
}

/// `tabs_available_json(group, ...)` for a group the caller already authorized
/// (also `group_json`'s `include[]=tabs`).
pub(crate) async fn group_tabs_values(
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

    let ctx_origin = context_origin(host);
    Ok(tabs
        .iter()
        .enumerate()
        .map(|(i, t)| tab_to_json(t, i + 1, &ctx_origin, &call.origin, "groups", &group_id.to_string()))
        .collect())
}

// ============================================================================
// Shared course-tab computation (mirrors `Course#tabs_available(..., api: true)`)
// ============================================================================

pub(crate) async fn compute_course_tabs(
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
            "en",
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
    if ams || flag_enabled(call, ctx, "new_quizzes_native_experience").await? {
        let href = format!("/courses/{}/{}", course.id, if ams { "item_banks" } else { "banks" });
        nav::override_item_banks(&mut tabs, "Item Banks", &href, ams);
    }
    // the item banks tab only for a user who may manage content or assignments
    if !nav::rights::GRANULAR_MANAGE_COURSE_CONTENT.iter().chain(nav::rights::GRANULAR_MANAGE_ASSIGNMENT).any(|r| can(r))
        && let Some(at) = tabs.iter().position(|t| t.label == "Item Banks" && (t.external || t.id == TabId::Builtin(nav::TAB_ITEM_BANKS)))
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

/// `UserProfile#insert_lti_tool_tabs`: the root's `user_navigation` tools
/// whose `required_permissions` the user has on the root, and
/// `visibility: admins` ones only for an LTI administrator.
async fn user_tool_tabs(call: &Call, root: i64, me: i64) -> Result<Vec<ToolTab>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let all = ndb::active_tools(pool).await?;
    let in_root = |t: &ndb::NavTool| t.context_type == "Account" && t.context_id == root;
    if !all.iter().any(|t| in_root(t) && t.placements.iter().any(|p| p == "user_navigation")) {
        return Ok(vec![]);
    }
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let gate = ToolGate {
        deployments: if flag_enabled(call, ContextRef::Account(root), "lti_registrations_next").await? {
            Some(ndb::available_deployment_ids(pool, &[format!("a{root}.")]).await?)
        } else {
            None
        },
        // not read for `user_navigation`
        analytics: true,
    };
    let names = tool_permissions::<canvas_policy::facts::Account>(&all, "user_navigation", in_root);
    let granted: std::collections::HashMap<&'static str, bool> = if names.is_empty() {
        Default::default()
    } else {
        let scope = GroupScope {
            users: vec![UserId(me)],
            accounts: vec![AccountId(root), AccountId(site_admin)],
            ..Default::default()
        };
        let mut perm = Perm::load(call, &scope).await?;
        perm.ask(|p| {
            let a = &p.facts.accounts[&AccountId(root)];
            names.iter().map(|&r| (r, p.grants(a, Some(UserId(me)), r))).collect()
        })
        .await?
    };
    let can = |p: &str| {
        canvas_policy::facts::Account::right(p).is_some_and(|r| granted.get(r).copied().unwrap_or(false))
    };
    let mut tabs = tool_tabs(&all, "user_navigation", gate, "en", false, can, in_root)?;
    if tabs.iter().any(|t| t.visibility.as_deref() == Some("admins"))
        && !ndb::admin_role(pool, me, root, site_admin).await?
    {
        tabs.retain(|t| t.visibility.as_deref() != Some("admins"));
    }
    Ok(tabs)
}

/// One `tab_configuration` entry. Entries read back from the column are
/// `with_indifferent_access` hashes and keep every key; `id` is `None` when
/// it matches no tab (Rails compares it and never finds one).
#[derive(Clone, Debug)]
struct TabCfgEntry {
    id: Option<TabId>,
    pairs: Vec<(YamlVal, YamlVal)>,
    indifferent: bool,
}

impl TabCfgEntry {
    /// `{"id" => ..., "hidden" => ..., "position" => ...}` built from a tab.
    fn fresh(id: &TabId, hidden: bool, position: i64) -> TabCfgEntry {
        // a shown tab has no `hidden`, so its entry stores `hidden: nil`; a
        // tool's tab always has one (`default: disabled`)
        let hidden = match (hidden, id) {
            (true, _) => YamlVal::Bool(true),
            (false, TabId::Tool(_)) => YamlVal::Bool(false),
            (false, _) => YamlVal::Nil,
        };
        let pairs = vec![
            (YamlVal::Str("id".into()), tab_id_yaml(id)),
            (YamlVal::Str("hidden".into()), hidden),
            (YamlVal::Str("position".into()), YamlVal::Int(position)),
        ];
        TabCfgEntry { id: Some(id.clone()), pairs, indifferent: false }
    }

    fn set_hidden(&mut self, hidden: bool) {
        let at = self.pairs.iter().position(|(k, _)| matches!(k, YamlVal::Str(s) if s == "hidden"));
        match (at, hidden) {
            (Some(i), true) => self.pairs[i].1 = YamlVal::Bool(true),
            (None, true) => self.pairs.push((YamlVal::Str("hidden".into()), YamlVal::Bool(true))),
            (Some(i), false) => {
                self.pairs.remove(i);
            }
            (None, false) => {}
        }
    }

    fn yaml(&self) -> YamlVal {
        if self.indifferent {
            YamlVal::HashWithIndifferentAccess(self.pairs.clone())
        } else {
            YamlVal::Hash(self.pairs.clone())
        }
    }
}

fn tab_id_yaml(id: &TabId) -> YamlVal {
    match id {
        TabId::Builtin(n) => YamlVal::Int(*n),
        TabId::Tool(n) => YamlVal::Str(format!("context_external_tool_{n}")),
        TabId::NavMenuLink(n) => YamlVal::Str(format!("nav_menu_link_{n}")),
        TabId::MessageHandler(n) => YamlVal::Str(format!("lti/message_handler_{n}")),
    }
}

/// A configured id as Rails compares it with a tab's: an Integer for a
/// built-in tab, else the tool's, handler's or link's exact string.
fn tab_id_of(v: Option<&YamlVal>) -> Option<TabId> {
    match v? {
        YamlVal::Int(n) => Some(TabId::Builtin(*n)),
        YamlVal::Str(s) => [
            ("context_external_tool_", TabId::Tool as fn(i64) -> TabId),
            ("lti/message_handler_", TabId::MessageHandler),
            ("nav_menu_link_", TabId::NavMenuLink),
        ]
        .into_iter()
        .find_map(|(prefix, make)| {
            let n = s.strip_prefix(prefix)?;
            let id: i64 = n.parse().ok()?;
            (id.to_string() == n).then(|| make(id))
        }),
        _ => None,
    }
}

/// `Course#tab_configuration`: `super&.compact&.map(&:with_indifferent_access) || []`.
/// `files_tab_was_hidden != tab_hidden?(TAB_FILES)`: the old value reads the
/// raw column (`h["id"]` misses symbol keys), the new one the indifferent
/// config, and Ruby's `!=` makes `false != nil` true.
fn files_tab_hidden_changed(raw_was: Option<&str>, config: &[TabCfgEntry]) -> Result<bool, Fallback> {
    const TAB_FILES: i64 = 11;
    let truthy = |v: Option<&YamlVal>| !matches!(v, None | Some(YamlVal::Nil) | Some(YamlVal::Bool(false)));
    let was = match raw_was.filter(|s| !s.trim().is_empty()) {
        None => false,
        Some(raw) => match crate::api::raised::yaml(raw)? {
            YamlVal::Array(items) => items.iter().any(|item| match item {
                YamlVal::Hash(p) | YamlVal::HashWithIndifferentAccess(p) => {
                    let get = |k: &str| p.iter().rev().find(|(key, _)| matches!(key, YamlVal::Str(s) if s == k)).map(|(_, v)| v);
                    get("id") == Some(&YamlVal::Int(TAB_FILES)) && truthy(get("hidden"))
                }
                _ => false,
            }),
            _ => false,
        },
    };
    let now = config
        .iter()
        .find(|e| e.id == Some(TabId::Builtin(TAB_FILES)))
        .and_then(|e| e.pairs.iter().find(|(k, _)| matches!(k, YamlVal::Str(s) if s == "hidden")).map(|(_, v)| v.clone()));
    // tab_configuration_was&.any? is nil when the column was unset.
    Ok(now != raw_was.map(|_| YamlVal::Bool(was)))
}

fn parse_tab_config_entries(raw: Option<&str>) -> Result<Vec<TabCfgEntry>, Fallback> {
    let Some(raw) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    let doc = crate::api::raised::yaml(raw)?;
    let items: Vec<YamlVal> = match doc {
        YamlVal::Nil => return Ok(vec![]),
        YamlVal::Array(a) => a,
        // the Array-typed serialized column hands back any other document
        // as its raw text
        _ => {
            return Err(Fallback::raised(
                "NoMethodError",
                "undefined method 'compact' for an instance of String".into(),
            ));
        }
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let pairs = match item {
            YamlVal::Nil => continue,
            YamlVal::Hash(p) | YamlVal::HashWithIndifferentAccess(p) => p,
            other => {
                return Err(Fallback::raised(
                    "NoMethodError",
                    format!("undefined method 'with_indifferent_access' for {}", ruby_class(&other)),
                ));
            }
        };
        // `with_indifferent_access` turns symbol keys into strings; a later
        // duplicate overwrites the earlier key's value in place
        let mut norm: Vec<(YamlVal, YamlVal)> = Vec::with_capacity(pairs.len());
        for (k, v) in pairs {
            let k = match k {
                YamlVal::Symbol(s) => YamlVal::Str(s),
                k => k,
            };
            match norm.iter_mut().find(|(e, _)| *e == k) {
                Some(slot) => slot.1 = v,
                None => norm.push((k, v)),
            }
        }
        let id = tab_id_of(norm.iter().find(|(k, _)| matches!(k, YamlVal::Str(s) if s == "id")).map(|(_, v)| v));
        out.push(TabCfgEntry { id, pairs: norm, indifferent: true });
    }
    Ok(out)
}

fn ruby_class(v: &YamlVal) -> &'static str {
    match v {
        YamlVal::Int(_) => "an instance of Integer",
        YamlVal::Float(_) => "an instance of Float",
        YamlVal::Str(_) | YamlVal::Binary(_) => "an instance of String",
        YamlVal::Symbol(_) => "an instance of Symbol",
        YamlVal::Bool(true) => "true",
        YamlVal::Bool(false) => "false",
        YamlVal::Array(_) => "an instance of Array",
        _ => "an instance of Object",
    }
}

fn parse_tab_config_pairs(raw: Option<&str>) -> Result<Vec<(TabId, bool)>, Fallback> {
    crate::page::context::tab_configuration(raw)
}

/// `Api::V1::Tab#tab_json`.
fn tab_to_json(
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
    m.insert("label".into(), tab.raw_label.clone().unwrap_or_else(|| json!(tab.label)));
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
