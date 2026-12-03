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
        let Some(gid) = GlobalId::parse(&raw_user) else {
            return Err(Fallback("tabs user non-numeric id"));
        };
        if gid.shard() != 0 {
            return Err(Fallback("cross-shard user id"));
        }
        gid.0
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
    if facts.has_nav_menu_links
        && flag_enabled(&call, ContextRef::Account(root_id), "nav_menu_links").await?
    {
        return Err(Fallback("user tabs nav_menu_links"));
    }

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

    let ctx_origin = context_origin(host.as_deref());
    let out: Vec<Value> = tabs
        .iter()
        .enumerate()
        .map(|(i, t)| tab_to_json(t, i + 1, &ctx_origin, &call.origin, "users", target_uid))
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

    let (can_read, tabs) = match compute_course_tabs(&call, &course, true, subject_tabs).await? {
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
        .map(|(i, t)| tab_to_json(t, i + 1, &ctx_origin, &call.origin, "courses", course.id))
        .collect();
    Ok(call.json(Value::Array(out)))
}

/// `tabs_available_json(course, user, session, ["external"])`, as
/// `course_json`'s `tabs`; `None` when the user can't read the course.
pub(super) async fn course_tabs_values(call: &Call, course: &cdb::CourseFull) -> Result<Option<Vec<Value>>, Fallback> {
    let Some((true, tabs)) = compute_course_tabs(call, course, true, false).await? else {
        return Ok(None);
    };
    let ctx_origin = context_origin(call.ctx.test_host.as_deref());
    Ok(Some(
        tabs.iter()
            .enumerate()
            .map(|(i, t)| tab_to_json(t, i + 1, &ctx_origin, &call.origin, "courses", course.id))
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

    let Some((_can_read, tabs)) = compute_course_tabs(&call, &course, false, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let css_class = strip_json(&raw_tab);
    let Some(found_idx) = tabs.iter().position(|t| t.css_class == css_class) else {
        return Err(Fallback("tabs update unknown tab_id"));
    };
    let mut tab = tabs[found_idx].clone();
    let mut tab_pos = found_idx + 1;

    // Build / normalize tab_configuration
    let mut tab_config: Vec<TabCfgEntry> = parse_tab_config_entries(course.tab_configuration.as_deref())?;
    if tab_config.is_empty() || tab_config.len() != tabs.len() {
        tab_config = tabs
            .iter()
            .enumerate()
            .map(|(i, t)| TabCfgEntry {
                id: t.id.clone(),
                hidden: t.hidden.then_some(true),
                position: Some((i + 1) as i64),
            })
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

    let pos = match tab_config.iter().position(|e| e.id == tab.id) {
        Some(p) => p,
        None => {
            let insert_at = tab_pos.saturating_sub(1).min(tab_config.len());
            tab_config.insert(
                insert_at,
                TabCfgEntry {
                    id: tab.id.clone(),
                    hidden: tab.hidden.then_some(true),
                    position: Some(tab_pos as i64),
                },
            );
            insert_at
        }
    };

    if call.params.has("hidden") {
        let hidden = param_to_bool(call.params.value("hidden"))?;
        if hidden {
            tab.hidden = true;
            tab_config[pos].hidden = Some(true);
        } else {
            tab.hidden = false;
            tab_config[pos].hidden = None;
        }
    }

    if let Some(np) = new_pos {
        let entry = tab_config.remove(pos);
        tab_config.insert(np - 1, entry);
        tab_pos = np;
    }

    // Encode `tab_configuration` as Ruby YAML array of hashes
    let yaml_items: Vec<YamlVal> = tab_config
        .iter()
        .map(|e| {
            let mut pairs = Vec::new();
            let id_val = match &e.id {
                TabId::Builtin(n) => YamlVal::Int(*n),
                TabId::Tool(n) => YamlVal::Str(format!("context_external_tool_{n}")),
                TabId::NavMenuLink(n) => YamlVal::Str(format!("nav_menu_link_{n}")),
                TabId::MessageHandler(n) => YamlVal::Str(format!("lti/message_handler_{n}")),
            };
            pairs.push((YamlVal::Str("id".into()), id_val));
            if let Some(h) = e.hidden {
                pairs.push((YamlVal::Str("hidden".into()), YamlVal::Bool(h)));
            }
            if let Some(p) = e.position {
                pairs.push((YamlVal::Str("position".into()), YamlVal::Int(p)));
            }
            YamlVal::Hash(pairs)
        })
        .collect();
    let encoded = yaml::encode(&YamlVal::Array(yaml_items));
    let pool = call.ctx.app.db.default_pool();
    cdb::update_course_tab_configuration(pool, course.id, &encoded, call.ctx.clock.now_naive())
        .await?;

    let ctx_origin = context_origin(host.as_deref());
    Ok(call.json(tab_to_json(&tab, tab_pos, &ctx_origin, &call.origin, "courses", course.id)))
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
    let Some(gid) = GlobalId::parse(&raw_account) else {
        return Err(Fallback("tabs account non-numeric id"));
    };
    if gid.shard() != 0 {
        return Err(Fallback("cross-shard account id"));
    }
    let pool = call.ctx.app.db.default_pool();
    let Some(account) = ndb::account(pool, gid.0).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if account.workflow_state != "active" {
        return Ok(call.error(ApiError::NotFound));
    }
    let site_admin = site_admin_id(pool).await?;
    let root = account.root_account_id.filter(|&r| r != 0).unwrap_or(account.id);
    if root != call.ctx.domain_root_account.id || account.id == site_admin {
        return Err(Fallback("account outside domain root"));
    }
    let chain = cdb::account_chain(pool, account.id).await?;
    let chain_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let conference_lti =
        flag_enabled(&call, ContextRef::Account(site_admin), "conference_selection_lti_placement").await?;
    if ndb::unported_tab_sources_for(pool, "Account", account.id, &chain_ids, conference_lti).await? {
        return Err(Fallback("LTI 2 apps or plugin settings"));
    }
    if cdb::has_nav_menu_links_for_context(pool, "Account", account.id).await? {
        return Err(Fallback("account nav_menu_links"));
    }
    if flag_enabled(&call, ContextRef::Account(account.id), "new_quizzes_native_experience").await? {
        return Err(Fallback("account navigation flag"));
    }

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
    let (mut tools, quiz_tools) = scope_tool_tabs(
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
    if !quiz_tools.is_empty()
        && !(flag_enabled(&call, ContextRef::Account(site_admin), "new_quizzes_account_course_level_item_banks").await?
            && flag_enabled(&call, ContextRef::Account(account.id), "quizzes_next").await?)
    {
        tools.retain(|t| t.lti2 || !quiz_tools.contains(&t.tool_id));
    }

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
        site_admin: false,
        allow_sis_import: account.allow_sis_import,
        new_reports_ui: flag_enabled(&call, ContextRef::Account(account.id), "new_account_reports_ui").await?,
        grading_scheme_updates: flag_enabled(&call, ContextRef::Account(site_admin), "grading_scheme_updates").await?,
        a11y_statistics: stats,
        branding_allowed: is_root || bool_setting(&root_settings, "sub_account_includes", false)?,
        sub_account_apps: flag_enabled(&call, ContextRef::Account(root), "canvas_apps_sub_account_access").await?
            && flag_enabled(&call, ContextRef::Account(root), "lti_registrations_usage_data").await?,
        admin_tools: ["undelete_courses", "view_course_changes", "view_grade_changes", "view_notifications"]
            .iter()
            .any(|p| rights[p]),
        eportfolios_deprecated: root_settings.get("enable_eportfolios").and_then(|v| v.as_bool()) == Some(true)
            && flag_enabled(&call, ContextRef::Account(root), "eportfolio_deprecation_notice").await?,
        tools,
    };
    let can = |r: &str| rights.get(r).copied().unwrap_or(false);
    let tabs = nav::account_tabs(&af, &can);
    let ctx_origin = context_origin(host.as_deref());
    let out: Vec<Value> = tabs
        .iter()
        .enumerate()
        .map(|(i, t)| tab_to_json(t, i + 1, &ctx_origin, &call.origin, "accounts", account.id))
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
    let Some(gid) = GlobalId::parse(&raw_group) else {
        return Err(Fallback("tabs group non-numeric id"));
    };
    if gid.shard() != 0 {
        return Err(Fallback("cross-shard group id"));
    }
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
    if ndb::unported_tab_sources_for(pool, "Group", group_id, &[], false).await? {
        return Err(Fallback("LTI 2 apps or plugin settings"));
    }
    let new_collab = if context_type == "Course" {
        flag_enabled(call, ContextRef::Course(context_id), "new_collaborations").await?
    } else {
        flag_enabled(call, ContextRef::Account(account_id), "new_collaborations").await?
    };

    let b = format!("/groups/{group_id}");
    let mut tabs = vec![
        Tab::link(0, "Home", "home", b.clone()),
        Tab::link(1, "Announcements", "announcements", format!("{b}/announcements")),
        Tab::link(2, "Pages", "pages", format!("{b}/wiki")),
        Tab::link(3, "People", "people", format!("{b}/users")),
        Tab::link(4, "Discussions", "discussions", format!("{b}/discussion_topics")),
        Tab::link(5, "Files", "files", format!("{b}/files")),
    ];
    if new_collab {
        tabs.push(Tab::link(8, "Collaborations", "collaborations", format!("{b}/lti_collaborations")));
    }

    let ctx_origin = context_origin(host);
    Ok(tabs
        .iter()
        .enumerate()
        .map(|(i, t)| tab_to_json(t, i + 1, &ctx_origin, &call.origin, "groups", group_id))
        .collect())
}

// ============================================================================
// Shared course-tab computation (mirrors `Course#tabs_available(..., api: true)`)
// ============================================================================

pub(crate) async fn compute_course_tabs(
    call: &Call,
    course: &cdb::CourseFull,
    allow_k5: bool,
    subject_tabs: bool,
) -> Result<Option<(bool, Vec<Tab>)>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if course.horizon_course || course.homeroom_course {
        return Err(Fallback("horizon or homeroom course tabs"));
    }
    let ctx = ContextRef::Course(course.id);
    let account = ContextRef::Account(course.account_id);
    let root = ContextRef::Account(course.root_account_id);
    for (c, f) in [
        (ctx, "smart_search"),
        (ctx, "new_quizzes_native_experience"),
        (ctx, "canvas_k6_theme"),
        (ctx, "a11y_checker_eap"),
        (root, "ams_root_account_integration"),
        (root, "allow_limited_access_for_students"),
    ] {
        if flag_enabled(call, c, f).await? {
            return Err(Fallback("course navigation flag"));
        }
    }

    // the YouTube Migration tab also needs `has_studio_integration?`
    if flag_enabled(call, ctx, "youtube_migration").await? && cdb::any_studio_tool(pool).await? {
        return Err(Fallback("course navigation flag"));
    }

    let chain = cdb::account_chain(pool, course.account_id).await?;
    let chain_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    if chain.iter().any(|a| Settings::parse(a.settings.as_deref()).truthy("horizon_account")) {
        return Err(Fallback("horizon account"));
    }
    let k5_subject = resolve_inherited_bool(&chain, "enable_as_k5_account", false)?.0;
    if k5_subject && !allow_k5 {
        return Err(Fallback("canvas for elementary tabs"));
    }
    let site_admin = site_admin_id(pool).await?;
    let conference_lti =
        flag_enabled(call, ContextRef::Account(site_admin), "conference_selection_lti_placement").await?;
    if ndb::unported_tab_sources_for(pool, "Course", course.id, &chain_ids, conference_lti).await? {
        return Err(Fallback("LTI 2 apps or plugin settings"));
    }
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
    let (mut tools, quiz_tools) = scope_tool_tabs(
        pool,
        &all_tools,
        "course_navigation",
        &tool_scope,
        flag_enabled(call, root, "lti_registrations_next").await?,
        flag_enabled(call, ctx, "analytics_2").await?,
        false,
        "en",
        granted,
    )
    .await?;
    // `context_tabs` drops quiz LTI tabs unless
    // `new_quizzes_navigation_placements_enabled?`
    if !quiz_tools.is_empty()
        && !(flag_enabled(call, ContextRef::Account(site_admin), "new_quizzes_account_course_level_item_banks").await?
            && flag_enabled(call, ctx, "quizzes_next").await?)
    {
        tools.retain(|t| t.lti2 || !quiz_tools.contains(&t.tool_id));
    }

    // `tabs_available(api: true)` keeps hidden external tools for admins
    let hidden_tools = tools.iter().any(|t| t.hidden);

    let config = parse_tab_config_pairs(course.tab_configuration.as_deref())?;
    let s = Settings::parse(course.settings.as_deref());
    let content = ndb::course_content(pool, course.id).await?;
    let cf = CourseFacts {
        id: course.id,
        config,
        course_paces: s.truthy("enable_course_paces"),
        a11y_checker: flag_enabled(call, account, "a11y_checker_ga1").await?,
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
    if flag_enabled(call, root, "nav_menu_links").await? {
        let rows = canvas_db::courses_self_enroll::course_nav_menu_links(pool, course.id, &chain_ids).await?;
        if rows.iter().filter(|r| r.3).count() > 1 {
            return Err(Fallback("course nav_menu_links without ORDER BY"));
        }
        for (id, label, url, _) in rows {
            let mut t = nav::Tab::link(0, &label, &format!("nav_menu_link_{id}"), url);
            t.id = TabId::NavMenuLink(id);
            t.external = true;
            t.target = Some("_blank".into());
            links.push(t);
        }
    }
    if !links.is_empty() && k5_subject {
        return Err(Fallback("k5 course tabs with nav_menu_links"));
    }
    let tabs = if k5_subject && subject_tabs {
        let groups = cdb::course_has_active_groups(pool, course.id).await?;
        nav::course_subject_tabs(&cf, &can, groups)
    } else if k5_subject {
        if hidden_tools {
            return Err(Fallback("k5 course tabs with hidden external tool"));
        }
        nav::elementary_course_nav_tabs(&cf, &can)
    } else {
        nav::course_tabs_api_with_links(&cf, &can, links)
    };
    Ok(Some((true, tabs)))
}

async fn site_admin_id(pool: &canvas_db::PgPool) -> Result<i64, Fallback> {
    Ok(canvas_db::accounts::special(pool, "site_admin").await?.ok_or(Fallback("no site admin"))?.id)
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
    let site_admin = site_admin_id(pool).await?;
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

#[derive(Clone, Debug)]
struct TabCfgEntry {
    id: TabId,
    hidden: Option<bool>,
    position: Option<i64>,
}

fn parse_tab_config_entries(raw: Option<&str>) -> Result<Vec<TabCfgEntry>, Fallback> {
    let Some(raw) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    let doc = yaml::decode(raw).map_err(|_| Fallback("tab_configuration YAML"))?;
    let Some(arr) = doc.as_array() else {
        return Ok(vec![]);
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let id = match item.get("id") {
            Some(YamlVal::Int(n)) => TabId::Builtin(*n),
            Some(YamlVal::Str(s)) => {
                if let Some(rest) = s.strip_prefix("context_external_tool_") {
                    let tid: i64 = rest.parse().map_err(|_| Fallback("tab_configuration tool id"))?;
                    TabId::Tool(tid)
                } else if let Some(rest) = s.strip_prefix("nav_menu_link_") {
                    TabId::NavMenuLink(rest.parse().map_err(|_| Fallback("tab_configuration nav menu link id"))?)
                } else {
                    return Err(Fallback("tab_configuration non-standard id"));
                }
            }
            _ => return Err(Fallback("tab_configuration missing id")),
        };
        let hidden = item.get("hidden").and_then(|v| v.as_bool());
        let position = item.get("position").and_then(|v| v.as_i64());
        out.push(TabCfgEntry { id, hidden, position });
    }
    Ok(out)
}

fn parse_tab_config_pairs(raw: Option<&str>) -> Result<Vec<(TabId, bool)>, Fallback> {
    Ok(parse_tab_config_entries(raw)?
        .into_iter()
        .map(|e| (e.id, e.hidden == Some(true)))
        .collect())
}

/// `Api::V1::Tab#tab_json`.
fn tab_to_json(
    tab: &Tab,
    position: usize,
    ctx_origin: &str,
    req_origin: &str,
    ctx_plural: &str,
    ctx_id: i64,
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
    m.insert("label".into(), json!(tab.label));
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
