//! HTML views and web writes for `CollaborationsController` and `ConferencesController`.

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::PgPool;
use canvas_db::feature_flags::ContextRef;
use canvas_db::groups_collab_store::{self as gdb, CollabHtmlRow, WebConferenceRow};
use canvas_flags::{Env as FlagEnv, Target as FlagTarget};
use serde_json::{Map, Value, json};
use yaml_rust2::{Yaml, YamlLoader};

use crate::AppState;
use crate::api::Fallback;
use crate::page::env_helpers::insert_tutorial_js_env;
use crate::page::nav::{self, Crumb, esc};
use crate::page::{self, CourseShell, GroupShell, Owner, Page, Req, Shell};

const FRAME_ALLOWANCES_JOINED: &str =
    "geolocation; microphone; camera; midi; encrypted-media; autoplay; clipboard-write; display-capture; fullscreen";

pub(crate) async fn account_flag_enabled(
    req: &Req,
    shell: &Shell,
    account_id: i64,
    flag: &str,
) -> Result<bool, Fallback> {
    let fenv = FlagEnv {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let Some(target) = FlagTarget::load(&fenv, ContextRef::Account(account_id)).await? else {
        return Ok(false);
    };
    Ok(fenv.feature_enabled(&target, flag).await?)
}

// ---------------------------------------------------------------------------
// Collaborations HTML (`CollaborationsController#index` & `#lti_index`)
// ---------------------------------------------------------------------------

pub async fn course_collaborations_html(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| course_collaborations_page(req, course_id, headers)).await
}

pub async fn course_lti_collaborations_html(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    let activity = req.extensions().get::<crate::activity::ActivitySlot>().cloned();
    page::serve(app, req, move |req| course_lti_collaborations_page(req, course_id, headers, activity)).await
}

pub async fn course_lti_collaborations_wildcard(
    State(app): State<AppState>,
    Path((course_id, _all)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    let activity = req.extensions().get::<crate::activity::ActivitySlot>().cloned();
    page::serve(app, req, move |req| course_lti_collaborations_page(req, course_id, headers, activity)).await
}

pub async fn group_collaborations_html(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| group_collaborations_page(req, group_id, headers)).await
}

pub async fn group_lti_collaborations_html(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| group_lti_collaborations_page(req, group_id, headers)).await
}

pub async fn group_lti_collaborations_wildcard(
    State(app): State<AppState>,
    Path((group_id, _all)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| group_lti_collaborations_page(req, group_id, headers)).await
}

pub async fn group_conferences_html(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| group_conferences_page(req, group_id, headers)).await
}

pub async fn group_conference_show(
    State(app): State<AppState>,
    Path((group_id, conf_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| group_conference_show_inner(req, group_id, conf_id, headers)).await
}

fn yaml_get_str<'a>(yaml: Option<&'a str>, key: &str) -> Option<String> {
    let raw = yaml?;
    let docs = YamlLoader::load_from_str(raw).ok()?;
    let Yaml::Hash(map) = docs.first()? else {
        return None;
    };
    for (k, v) in map {
        let ks = match k {
            Yaml::String(s) => s.trim_start_matches(':'),
            _ => continue,
        };
        if ks == key {
            return match v {
                Yaml::String(s) => Some(s.clone()),
                Yaml::Boolean(b) => Some(b.to_string()),
                Yaml::Integer(i) => Some(i.to_string()),
                _ => None,
            };
        }
    }
    None
}

pub(super) fn yaml_get_str_pub(yaml: Option<&str>, key: &str) -> Option<String> {
    yaml_get_str(yaml, key)
}

pub(super) fn yaml_get_bool_pub(yaml: Option<&str>, key: &str) -> bool {
    yaml_get_bool(yaml, key)
}

pub(super) fn bbb_user_settings_json_pub(settings_yaml: Option<&str>) -> Value {
    bbb_user_settings_json(settings_yaml)
}

/// `conference_types_json(WebConference.plugin_types)` for enabled BigBlueButton
/// and Wimba plugins (`all_for_tag` order), without `contexts`; only BBB's
/// `record` field is visible, and only when recording is on.
pub(crate) fn plugin_conference_types_json(plugins: &[gdb::PluginSettingRow]) -> Vec<Value> {
    let mut out = Vec::new();
    for (name, label) in [("big_blue_button", "BigBlueButton"), ("wimba", "Wimba")] {
        let Some(p) = plugins.iter().find(|p| p.name == name) else { continue };
        let settings = if name == "big_blue_button" && yaml_get_bool(p.settings.as_deref(), "recording_enabled") {
            json!([{
                "name": "Recording",
                "description": "Enable recording for this conference",
                "type": "boolean",
                "default": false,
                "field": "record",
            }])
        } else {
            json!([])
        };
        out.push(json!({
            "name": label,
            "type": label,
            "settings": settings,
            "free_trial": yaml_get_bool(p.settings.as_deref(), "free_trial"),
            "send_avatar": yaml_get_bool(p.settings.as_deref(), "send_avatar"),
            "lti_settings": null,
            "contexts": null,
        }));
    }
    out
}

fn yaml_get_bool(yaml: Option<&str>, key: &str) -> bool {
    let Some(raw) = yaml else { return false };
    let Ok(docs) = YamlLoader::load_from_str(raw) else {
        return false;
    };
    let Some(Yaml::Hash(map)) = docs.first() else {
        return false;
    };
    for (k, v) in map {
        let ks = match k {
            Yaml::String(s) => s.trim_start_matches(':'),
            _ => continue,
        };
        if ks == key {
            return match v {
                Yaml::Boolean(b) => *b,
                Yaml::String(s) => matches!(s.as_str(), "true" | "1" | "t" | "yes"),
                Yaml::Integer(i) => *i != 0,
                _ => false,
            };
        }
    }
    false
}

pub(crate) struct CollabContextInfo<'a> {
    pub context_type: &'static str,
    pub context_id: i64,
    pub root_account_id: i64,
    pub name: String,
    pub path_prefix: String,
    pub can_read: bool,
    pub tab_enabled: bool,
    pub can_create: bool,
    pub can_manage_groups: bool,
    pub can_manage_content_add: bool,
    pub can_manage_content_edit: bool,
    pub can_manage_content_delete: bool,
    pub can_manage_content: bool,
    pub account_chain: Vec<i64>,
    /// The request's headers (the session cookie a flash redirect keeps).
    pub headers: axum::http::HeaderMap,
    pub public: Option<String>,
    pub wrap_page: Box<dyn FnOnce(Page) -> Page + Send + 'a>,
    /// `reject_student_view_student`, after `require_collaborations_configured`.
    pub student_view: bool,
}

async fn course_collaborations_page(mut req: Req, raw_course: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let cid = match super::before::page_context(&req, super::before::Kind::Course, &raw_course, &headers).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let extra = &[
        "read",
        "create_collaborations",
        "manage_groups_add",
        "manage_groups_manage",
        "manage_groups_delete",
        "manage_course_content_add",
        "manage_course_content_edit",
        "manage_course_content_delete",
        "manage_content",
    ];
    let ctx = CourseShell::load(&req, &shell, cid, extra).await?;
    let pool = req.ctx.app.db.default_pool();
    let chain: Vec<i64> = canvas_db::serializer_rows::accounts_with_chain(pool, &[ctx.course.account_id])
        .await?
        .into_iter()
        .map(|a| a.id)
        .collect();
    let info = CollabContextInfo {
        context_type: "Course",
        context_id: cid,
        root_account_id: ctx.course.root_account_id,
        name: ctx.course.name.clone().unwrap_or_default(),
        path_prefix: format!("/courses/{cid}"),
        can_read: ctx.can("read"),
        tab_enabled: ctx.tab_enabled(nav::TAB_COLLABORATIONS),
        can_create: ctx.can("create_collaborations"),
        can_manage_groups: ctx.can("manage_groups_add")
            || ctx.can("manage_groups_manage")
            || ctx.can("manage_groups_delete"),
        can_manage_content_add: ctx.can("manage_course_content_add"),
        can_manage_content_edit: ctx.can("manage_course_content_edit"),
        can_manage_content_delete: ctx.can("manage_course_content_delete"),
        can_manage_content: ctx.can("manage_content"),
        account_chain: chain,
        headers,
        public: if !ctx.can("read") && canvas_db::page_env_store::course_env(pool, cid).await?
            .is_some_and(|c| c.is_public == Some(true)) {
            ctx.course.name.clone()
        } else {
            None
        },
        wrap_page: Box::new(move |p| ctx.page(p)),
        student_view: shell.fake_student(),
    };
    render_collaborations_index(&req, &shell, info).await
}

fn unconfigured_collaborations(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    path: &str,
) -> Result<Response, Fallback> {
    let default = "Collaborations have not been enabled for this Canvas site";
    let msg = crate::i18n::t(&shell.locale, "collaborations.errors.not_enabled", default, &[]);
    let location = format!("{}{}", req.base_url(), path);
    let key = &req.ctx.app.cookie_key;
    let now = req.ctx.clock.now().timestamp();
    super::before::flash_redirect_with(key, now, headers, &location, "error", &msg, false)
}

async fn course_lti_collaborations_page(
    mut req: Req,
    raw_course: String,
    headers: axum::http::HeaderMap,
    activity: Option<crate::activity::ActivitySlot>,
) -> Result<Response, Fallback> {
    let cid = match super::before::page_context(&req, super::before::Kind::Course, &raw_course, &headers).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let extra = &[
        "read",
        "create_collaborations",
        "manage_content",
        "read_as_admin",
        "manage_course_content_add",
        "manage_course_content_edit",
        "manage_course_content_delete",
    ];
    let ctx = CourseShell::load(&req, &shell, cid, extra).await?;
    if !account_flag_enabled(&req, &shell, shell.root.id, "new_collaborations").await?
        && !super::collab_conf::configured_plugin_or_tool(
            req.ctx.app.db.default_pool(), "Course", cid, ctx.course.account_id,
        ).await?
    {
        if let Some(slot) = activity {
            slot.clear();
        }
        return unconfigured_collaborations(&req, &shell, &headers, &format!("/courses/{cid}"));
    }
    if shell.fake_student() {
        return super::pages::reject_student_view_in(&req, &shell, &headers, Box::new(move |p| ctx.page(p)), None).await;
    }
    if !ctx.can("read") {
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts {
                active_tab: Some("collaborations"),
                js_env_from_view: true,
                ..Default::default()
            },
        )
        .await;
    }
    // The nav's tab list hides this tab in cases Rails' `tabs_available` keeps
    // it. `tabs_available` drops it only for a horizon course, or when the
    // course hid it and the viewer can't manage content or read as admin.
    if !ctx.tab_enabled(nav::TAB_COLLABORATIONS_NEW) {
        return disabled_tab(&req, &shell, &headers, "Course", cid);
    }
    let pool = req.ctx.app.db.default_pool();
    let can_create = ctx.can("create_collaborations");
    let can_manage = ctx.can("manage_content");
    let page = render_lti_collaborations_page(
        &req,
        &shell,
        pool,
        format!("/courses/{cid}/lti_collaborations"),
        None,
        can_create,
        can_manage,
        ctx.page(Page::default()),
    )
    .await?;
    page::render(&req, &shell, page).await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn render_lti_collaborations_page(
    req: &Req,
    shell: &Shell,
    pool: &PgPool,
    crumb_href: String,
    parent_context_asset: Option<String>,
    can_create: bool,
    can_manage_content: bool,
    mut base_page: Page,
) -> Result<Page, Fallback> {
    let mut env = Map::new();
    if let Some(parent_asset) = parent_context_asset {
        env.insert(
            "PARENT_CONTEXT".into(),
            json!({ "context_asset_string": parent_asset }),
        );
    }
    env.insert("CREATE_PERMISSION".into(), json!(can_create));
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    insert_tutorial_js_env(&mut env, pool, &fenv, shell, true, can_manage_content).await?;

    let l = shell.locale.as_str();
    base_page.title = Some(crate::i18n::t(l, "collaborations.lti_collaborations", "External Collaborations", &[]));
    base_page.body_classes = vec!["full-width", "padless-content"];
    base_page.js_bundles = vec!["lti_collaborations"];
    base_page.css_bundles = vec!["react_collaborations"];
    base_page.crumbs.push(Crumb::link(crate::i18n::t(l, "crumbs.collaborations", "Collaborations", &[]), crumb_href));
    base_page.active_tab = Some("collaborations".into());
    base_page.env = env;
    base_page.content = String::new();
    Ok(base_page)
}

pub(crate) async fn render_collaborations_index(
    req: &Req,
    shell: &Shell,
    info: CollabContextInfo<'_>,
) -> Result<Response, Fallback> {
    shell.utc_only()?;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();

    let collab_plugins = gdb::enabled_collab_plugins(pool).await?;

    let etherpad_plugin = collab_plugins.iter().find(|p| p.name == "etherpad");
    let google_drive_plugin = collab_plugins.iter().find(|p| p.name == "google_drive");

    // Matching LTI tools with `collaboration` placement (`Lti::ContextToolFinder.all_tools_for(@context, placements: :collaboration)`)
    let lti_collab_tools: Vec<&canvas_db::nav_tabs::NavTool> = shell
        .tools
        .iter()
        .filter(|t| {
            t.placements.iter().any(|p| p == "collaboration")
                && ((t.context_type == info.context_type && t.context_id == info.context_id)
                    || (t.context_type == "Account" && info.account_chain.contains(&t.context_id)))
        })
        .collect();

    let new_collab_root = account_flag_enabled(req, shell, shell.root.id, "new_collaborations").await?;
    if etherpad_plugin.is_none()
        && google_drive_plugin.is_none()
        && lti_collab_tools.is_empty()
        && !new_collab_root
    {
        return unconfigured_collaborations(req, shell, &info.headers, &info.path_prefix);
    }
    if info.student_view {
        return super::pages::reject_student_view_in(req, shell, &info.headers, info.wrap_page, None).await;
    }

    if !info.can_read {
        return super::pages::render_unauthorized_page(
            req, shell, &info.headers,
            Box::new(move |p| Page { js_env_from_view: true, ..(info.wrap_page)(p) }),
            info.public.as_deref(), Some("collaborations"), false,
        ).await;
    }
    if !info.tab_enabled {
        return disabled_tab(req, shell, &info.headers, info.context_type, info.context_id);
    }

    // Load active collaborations in Rails' association order: `ORDER BY title, created_at`
    let all_collabs =
        gdb::list_context_collaborations_html(pool, info.context_type, info.context_id).await?;

    // Check which collaborations the viewer is a collaborator on (user or group member)
    let collab_ids: Vec<i64> = all_collabs.iter().map(|c| c.id).collect();
    let member_collab_ids: HashSet<i64> = gdb::user_member_collab_ids(pool, &collab_ids, me)
        .await?
        .into_iter()
        .collect();

    let visible_collabs: Vec<&CollabHtmlRow> = all_collabs
        .iter()
        .filter(|c| {
            info.can_manage_content_edit
                || info.can_manage_content_delete
                || c.user_id == Some(me)
                || member_collab_ids.contains(&c.id)
        })
        .collect();

    // `user_has_google_drive`: true if logged-in user has an active google_drive user_service with token
    let user_has_google_drive: bool = if google_drive_plugin.is_some() {
        gdb::user_has_google_drive_service(pool, me).await?
    } else {
        false
    };

    // `Collaboration.collaboration_types`: `etherpad` is registered before `google_drive` in default_plugins.rb
    let mut collab_types: Vec<(&'static str, &'static str)> = Vec::new();
    if etherpad_plugin.is_some() {
        collab_types.push(("EtherPad", "etherpad"));
    }
    if google_drive_plugin.is_some() {
        collab_types.push(("Google Docs", "google_docs"));
    }

    let etherpad_domain = etherpad_plugin.and_then(|p| yaml_get_str(p.settings.as_deref(), "domain"));
    let sunsetting_etherpad = etherpad_domain.as_deref() == Some("etherpad.instructure.com/p");
    let etherpad_only = collab_types.len() == 1 && collab_types[0].1 == "etherpad";
    let hide_create_ui = sunsetting_etherpad && etherpad_only;
    let show_create_ui = info.can_create && !hide_create_ui;
    let instui_nav = shell.flag(Owner::Root, "instui_nav");

    let assets = page::assets::get().map_err(Fallback)?;
    let edit_img = assets.path_to_asset("images/edit.png");
    let delete_img = assets.path_to_asset("images/delete.png");

    let full_url = format!("{}{}", shell.base_url, shell.fullpath);
    let oauth_return_url = |ret: &str| {
        let enc: String = form_urlencoded::byte_serialize(ret.as_bytes()).collect();
        format!("{}/oauth?return_to={enc}&service=google_drive", shell.base_url)
    };

    // Build HTML body matching `app/views/collaborations/index.html.erb`
    let l = shell.locale.as_str();
    let mut html = String::with_capacity(4096);
    html.push_str("<a href=\"#\" class=\"external_link\" target=\"_blank\" style=\"display: none;\">&nbsp;</a>\n");
    if instui_nav {
        let h1 = esc(&crate::i18n::t(l, "collaborations.index.titles.collaborations", "Current Collaborations", &[]));
        html.push_str(&format!("<div class=\"page_header_container\">\n  <h1 class=\"collab-page_header\">{h1}</h1>\n  <div class=\"actions_buttons-container\">\n"));
        if show_create_ui {
            let add_lbl = esc(&crate::i18n::t(l, "collaborations.index.links.add_collaboration", "Add Collaboration", &[]));
            html.push_str(&format!("    <a role=\"button\" class=\"Button Button--primary add_collaboration_link\" href=\"#\">\n      <i class=\"icon-add\" aria-hidden=\"true\"></i>\n      {add_lbl}\n    </a>\n"));
        }
        html.push_str("  </div>\n</div>\n");
    } else {
        let h1 = esc(&crate::i18n::t(l, "collaborations.index.titles.current", "Current Collaborations", &[]));
        html.push_str(&format!("<header class=\"collaborations-header clearfix\">\n  <h1>{h1}</h1>\n"));
        if show_create_ui {
            let new_lbl = esc(&crate::i18n::t(l, "collaborations.index.links.new", "Start a new collaboration", &[]));
            html.push_str(&format!("  <a role=\"button\" href=\"#\" class=\"btn add_collaboration_link\">\n    <i class=\"icon-add\" aria-hidden=\"true\"></i>\n    {new_lbl}\n  </a>\n"));
        }
        html.push_str("</header>\n");
    }

    let hidden_style = if visible_collabs.is_empty() { "" } else { "display: none;" };
    html.push_str(&format!("<div id=\"no_collaborations_message\" style=\"{hidden_style}\">\n"));
    if info.can_manage_content_add || info.can_manage_content_edit || info.can_manage_content_delete {
        let desc = crate::i18n::mt(
            l,
            "collaborations.index.description_teacher",
            "**What do we mean by collaborations?** We're talking\n        about web-based tools that students are already familiar with. Students can use\n        online web tools to work collaboratively on tasks like group papers or note-taking.\n        This page gives teachers and students an easy place to keep track of those\n        collaborations, and also to set them up without having to swap emails.",
            &[],
        );
        html.push_str(&format!("  <p> {desc} </p>\n"));
    } else {
        let desc = crate::i18n::mt(
            l,
            "collaborations.index.description_student",
            "**What do we mean by collaborations?**  We're talking about web-based tools for\n        working together on a shared document.\n        You can use online web tools to work collaboratively on tasks like group papers or note-taking.  This page is\n        an easy place to keep track of those collaborations, and also to set them\n        up without having to swap emails.",
            &[],
        );
        html.push_str(&format!("  <p> {desc} </p>\n"));
    }
    if show_create_ui {
        let how_to = esc(&crate::i18n::t(
            l,
            "collaborations.index.how_to_start_a_new_collaboration",
            "To find out more about a particular type of collaboration, click \"Start a New Collaboration\" and then choose that type in the dropdown list.",
            &[],
        ));
        html.push_str(&format!("  <p> {how_to} </p>\n"));
    }
    html.push_str("</div>\n<div id=\"collaborations\">\n");

    let user_url_prefix = format!("{}/users", info.path_prefix);
    let unknown_user = crate::i18n::t(l, "unknown_user", "Unknown User", &[]);
    let edit_title = esc(&crate::i18n::t(l, "collaborations.edit_button.links.edit", "Edit this Collaboration", &[]));
    let edit_alt = esc(&crate::i18n::t_inferred(l, "Edit this Collaboration", &[]));
    let del_title = esc(&crate::i18n::t(l, "collaborations.delete_button.links.delete", "Delete this Collaboration", &[]));
    let del_alt = esc(&crate::i18n::t_inferred(l, "Delete this Collaboration", &[]));
    for c in &visible_collabs {
        let is_gdocs = c.kind.as_deref() == Some("GoogleDocsCollaboration");
        let style_class = match c.kind.as_deref() {
            Some("GoogleDocsCollaboration") => "google_docs",
            Some("EtherpadCollaboration") => "etherpad",
            _ => "",
        };
        let dt_str = crate::i18n::datetime_string_event(l, c.created_at, now);
        let author_name = c
            .user_short_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(c.user_name.as_deref())
            .unwrap_or(&unknown_user);
        let author_href = match c.user_id {
            Some(uid) => format!("{user_url_prefix}/{uid}"),
            None => format!("{user_url_prefix}/"),
        };
        let started_raw = crate::i18n::t(
            l,
            "collaborations.collaboration_footer.started_by",
            "Started by *%{user}*, %{at}",
            &[("user", author_name), ("at", &dt_str)],
        );
        let started = crate::i18n::wrap_html_first(
            &started_raw,
            &format!("<a href=\"{}\" class=\"collaborator_link\">", esc(&author_href)),
            "</a>",
        );
        let footer = format!(
            "<small data-tooltip data-html-tooltip-title=\"{dt}\">\n  {started}\n</small>",
            dt = esc(&dt_str),
        );

        if is_gdocs && !user_has_google_drive {
            let auth_href = oauth_return_url(&full_url);
            let upgrade_desc = esc(&crate::i18n::t(
                l,
                "collaborations.auth_google_drive.google.drive.upgrade.description",
                "To access this collaboration you must authorize Canvas to access your Google Drive account",
                &[],
            ));
            html.push_str(&format!(
                "<div class=\"collaboration {style_class} collaboration_{id}\" data-id=\"{id}\">\n\
                  <h3>{title}</h3>\n\
                  <div style=\"margin-bottom: 5px;\" class=\"description\">\n\
                    <a href=\"{auth_href}\">{upgrade_desc}</a>\n\
                  </div>\n\
                  {footer}\n\
                </div>",
                id = c.id,
                title = esc(&c.title),
                auth_href = esc(&auth_href),
            ));
        } else {
            let mut launch = String::new();
            let mut editable = true;
            if c.kind.as_deref() == Some("ExternalToolCollaboration") {
                let update = yaml_get_str(c.data.as_deref(), "updateUrl");
                editable = update.is_some();
                let mut client_id = None;
                if let Some(uuid) = &c.resource_link_lookup_uuid
                    && let Some(link) = canvas_db::lti_rows::find_resource_link_by_lookup_uuid(pool, info.context_type, info.context_id, uuid).await?
                    && let Some(original) = canvas_db::lti_rows::find_external_tool(pool, link.context_external_tool_id).await?
                {
                    let controls = account_flag_enabled(req, shell, info.root_account_id, "lti_registrations_next").await?;
                    let url = original.url.as_deref().or(original.domain.as_deref()).unwrap_or_default();
                    let tool = super::content_item::tool(pool, info.context_type, info.context_id, controls, url, Some(original.id)).await?;
                    if let Some(key) = tool.and_then(|t| t.developer_key_id) {
                        client_id = Some(canvas_db::default_shard_id(pool).await? * 10_000_000_000_000 + key);
                    }
                }
                let mut params = form_urlencoded::Serializer::new(String::new());
                if let Some(key) = client_id { params.append_pair("client_id", &key.to_string()); }
                params.append_pair("content_item_id", &c.id.to_string()).append_pair("display", "borderless").append_pair("placement", "collaboration");
                if let Some(url) = update { params.append_pair("url", &url); }
                let href = format!("{}{}/external_tools/retrieve?{}", shell.base_url, info.path_prefix, params.finish());
                launch = format!(" data-update-launch-url=\"{}\"", esc(&href));
            }
            let collab_href = format!("{}/collaborations/{}", info.path_prefix, c.id);
            let is_owner = c.user_id == Some(me);
            let can_update = info.can_manage_content_edit || (is_owner && info.can_create);
            let can_delete = info.can_manage_content_delete || (is_owner && info.can_create);
            let links_html = if can_update || can_delete {
                let mut l_html = String::from("<div class=\"links\">\n");
                if can_update && editable {
                    l_html.push_str(&format!(
                        " <a class=\"edit_collaboration_link no-hover\" role=\"button\" href=\"{href}\" title=\"{edit_title}\"><img alt=\"{edit_alt}\" src=\"{img}\" /></a>\n",
                        href = esc(&collab_href),
                        img = esc(&edit_img),
                    ));
                }
                if can_delete {
                    l_html.push_str(&format!(
                        " <a class=\"delete_collaboration_link no-hover\" role=\"button\" href=\"{href}\" title=\"{del_title}\"><img alt=\"{del_alt}\" src=\"{img}\" /></a>\n",
                        href = esc(&collab_href),
                        img = esc(&delete_img),
                    ));
                }
                l_html.push_str("</div>");
                l_html
            } else {
                String::new()
            };
            html.push_str(&format!(
                "<div class=\"collaboration {style_class} collaboration_{id}\" data-id=\"{id}\"{launch}>\n\
                  <div class=\"collaboration-header clearfix\">\n\
                    <h2>\n\
                      <a class=\"title\" href=\"{href}\" target=\"_blank\">{title}</a>\n\
                    </h2>\n\
                    {links_html}\n\
                  </div>\n\
                  <div class=\"description\">{desc}</div>\n\
                  {footer}\n\
                </div>\n",
                id = c.id,
                href = esc(&collab_href),
                title = esc(&c.title),
                desc = esc(c.description.as_deref().unwrap_or("")),
            ));
        }
    }
    html.push_str("</div>\n");

    if show_create_ui {
        let form_action = format!("{}/collaborations", info.path_prefix);
        let csrf_input = if req.ctx.app.test_mode {
            String::new()
        } else {
            let mut pad = [0u8; canvas_core::csrf::TOKEN_LEN];
            let _ = getrandom::fill(&mut pad);
            let csrf = canvas_core::csrf::mask(&req.ctx.csrf.token, pad);
            format!("<input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />", esc(&csrf))
        };
        let new_h2 = esc(&crate::i18n::t(l, "collaborations.forms.titles.new", "Start a New Collaboration", &[]));
        let collab_using = esc(&crate::i18n::t(l, "collaborations.forms.labels.collaboration_type", "Collaborate using", &[]));
        html.push_str(&format!(
            "<form class=\"new_collaboration\" id=\"new_collaboration\" target=\"_blank\" style=\"display: none;\" action=\"{action}\" accept-charset=\"UTF-8\" method=\"post\">\
            <input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />{csrf_input}\n\
            <h2 tabindex=\"-1\">{new_h2}</h2>\n\
            <div class=\"ic-Form-control\">\n\
              <label class=\"ic-Label\" for=\"collaboration_collaboration_type\">{collab_using}</label>\n\
              <select id=\"collaboration_collaboration_type\" name=\"collaboration[collaboration_type]\" class=\"ic-Input labeled-error\">\n",
            action = esc(&form_action),
        ));
        for &(name, kind) in &collab_types {
            // _forms checks both the plugin (in collab_types) and
            // the domain root account's allowed_services.
            if kind == "google_docs" && !crate::page::root_service_enabled(shell.root.allowed_services.as_deref(), "google_drive") {
                continue;
            }
            if kind == "etherpad" && sunsetting_etherpad {
                continue;
            }
            html.push_str(&format!("    <option value=\"{n}\">{n}</option>\n", n = esc(name)));
        }
        for tool in &lti_collab_tools {
            let launch_url = format!(
                "{}{}/external_tools/{}?display=borderless&launch_type=collaboration",
                shell.base_url, info.path_prefix, tool.id
            );
            html.push_str(&format!(
                "    <option value=\"{n}\" data-launch-url=\"{u}\">{n}</option>\n",
                n = esc(&tool.name),
                u = esc(&launch_url),
            ));
        }
        let unauth_class = if user_has_google_drive { "" } else { "unauthorized" };
        let gdocs_desc = crate::i18n::mt(
            l,
            "collaborations.forms.descriptions.google_docs",
            "**Warning:** you (and all your collaborators) will need accounts from the supported web tool in order to participate in any collaborations.\n           Free online web tools are an excellent place for students to work on group projects or papers, take shared notes, etc.\n           Teachers or students can set up group collaborations.",
            &[],
        );
        let etherpad_desc = crate::i18n::mt(
            l,
            "collaborations.forms.descriptions.etherpad",
            "  EtherPad is an open source project that lets you quickly set up shared documents.  It's fast enough that you can see what others are typing as they're typing it. On the other hand, \"pads\" aren't protected by a password so anyone with a link to them can edit them. EtherPad is better suited than Google Docs if you want to support anonymity and/or allowing people without Google accounts to participate.  \n  \n**Warning**: be sure you are familiar with [EtherPad's deletion policy](%{etherpad_deletion_policy_url}) to ensure your work is preserved.",
            &[("etherpad_deletion_policy_url", "http://titanpad.com/ep/pro-help/#deletionpolicy")],
        );
        // The blank line in the translated Markdown keeps two trailing spaces.
        let etherpad_desc = etherpad_desc.replacen("</p>\n<p>", " </p>\n<p>", 1);
        let doc_name_lbl = esc(&crate::i18n::t(l, "collaborations.forms.labels.document_name", "Document name", &[]));
        let is_req_lbl = esc(&crate::i18n::t(l, "collaborations.forms.is_required", "This field is required", &[]));
        let desc_lbl = esc(&crate::i18n::t(l, "collaborations.forms.labels.description", "Description", &[]));
        let cancel_lbl = esc(&crate::i18n::t(l, "buttons.cancel", "Cancel", &[]));
        let start_btn = esc(&crate::i18n::t(l, "collaborations.forms.buttons.start_collaborating", "Start Collaborating", &[]));
        html.push_str(&format!(
            "  </select>\n</div>\n\
            <div class=\"collaboration_type_descriptions\">\n\
              <div id=\"google_docs_description\" style=\"display: none;\" class=\"collaboration_type {unauth_class}\">\n\
                {gdocs_desc}\n\
              </div>\n\
              <div id=\"etherpad_description\" style=\"display: none;\" class=\"collaboration_type\">\n\
                {etherpad_desc}\n\
              </div>\n\
            </div>\n\
            <div class=\"collaborate_data\">\n\
              <div class=\"ic-Form-control\">\n\
                <label class=\"ic-Label\" for=\"collaboration_title\">\n\
                  {doc_name_lbl}\n\
                  <span aria-hidden=\"true\" title=\"{is_req_lbl}\" class=\"required_symbol\"> *</span>\n\
                </label>\n\
                <input class=\"ic-Input labeled-error\" type=\"text\" name=\"collaboration[title]\" id=\"collaboration_title\" />\n\
              </div>\n\
              <div class=\"ic-Form-control\">\n\
                <label class=\"ic-Label\" for=\"collaboration_description\">{desc_lbl}</label>\n\
                <textarea class=\"ic-Input labeled-error\" name=\"collaboration[description]\" id=\"collaboration_description\">\n</textarea>\n\
              </div>\n\
              <div class=\"collaborator_list\"></div>\n\
              <div class=\"collaboration-actions form-actions\">\n\
                <button type=\"button\" class=\"btn cancel_button\">{cancel_lbl}</button>\n\
                <button type=\"submit\" class=\"btn btn-primary\">{start_btn}</button>\n\
              </div>\n\
            </div>\n\
            <div id=\"collaborate_authorize_google_docs\" class=\"collaboration_authorization\" style=\"display: none;\">\n"
        ));
        if !user_has_google_drive {
            let auth_href = oauth_return_url(&format!("{}#add_collaboration", full_url.trim_end_matches('/')));
            let auth_inst = esc(&crate::i18n::t(
                l,
                "instructions.authorize_google_drive",
                "Before you can collaborate on documents, you need to authorize Canvas\n              to access your Google Drive account:",
                &[],
            ));
            let auth_btn = esc(&crate::i18n::t(l, "buttons.authorize_google_drive", "Authorize Google Drive Access", &[]));
            html.push_str(&format!(
                "  {auth_inst}\n\
                  <div class=\"button-container\">\n\
                    <a class=\"btn button-default-action\" href=\"{href}\">{auth_btn}</a>\n\
                    <button type=\"button\" class=\"btn button-secondary cancel_button\">{cancel_lbl}</button>\n\
                  </div>\n",
                href = esc(&auth_href),
            ));
        }
        let del_dialog_msg = esc(&crate::i18n::t(
            l,
            "collaborations.forms.messages.delete_google_doc_as_well",
            "This collaboration is being stored as a Google Doc.  Did you want to delete it just\n  from Canvas, or remove it from Google Docs as well?",
            &[],
        ));
        let del_canvas = crate::i18n::mt(
            l,
            "collaborations.forms.buttons.delete_from_canvas",
            "Just Delete  \nfrom Canvas",
            &[],
        )
        // Rails renders these hard breaks as `<br/>` and keeps the newline
        .replace("<br />", "<br/>\n");
        let del_gdocs = crate::i18n::mt(
            l,
            "collaborations.forms.buttons.delete_from_google_docs",
            "Also Delete From  \nGoogle Docs",
            &[],
        )
        // Rails renders these hard breaks as `<br/>` and keeps the newline
        .replace("<br />", "<br/>\n");
        html.push_str(&format!(
            "</div>\n\
            <iframe class=\"tool_launch\" id=\"lti_new_collaboration_iframe\" allow=\"{FRAME_ALLOWANCES_JOINED}\" data-lti-launch=\"true\"\n  ></iframe>\n\
            </form><div id=\"delete_collaboration_dialog\" style=\"display: none;\">\n\
              {del_dialog_msg}\n\
              <div style=\"margin-top: 15px;\">\n\
              <button type=\"button\" class=\"btn delete_button\">{del_canvas}</button>\n\
              <button type=\"button\" class=\"btn delete_button delete_document_button\">{del_gdocs}</button>\n\
              </div>\n\
            </div>\n"
        ));
    }

    let expl = esc(&crate::i18n::t(
        l,
        "collaborations.index.collaborations.explanation",
        "Free online web tools are an excellent place for students to work on group projects or papers, take shared notes, etc.\nTeachers or students can set up group collaborations.",
        &[],
    ));
    // The view closes the paragraph on its own indented line.
    let right_side = format!("<p>{expl}\n  </p>");

    let collab_types_json: Vec<Value> = collab_types
        .iter()
        .map(|&(name, kind)| json!({ "name": name, "type": kind }))
        .collect();
    let mut env = Map::new();
    env.insert("TITLE_MAX_LEN".into(), json!(255));
    env.insert("CAN_MANAGE_GROUPS".into(), json!(info.can_manage_groups));
    env.insert("collaboration_types".into(), Value::Array(collab_types_json));
    env.insert(
        "POTENTIAL_COLLABORATORS_URL".into(),
        json!(format!("{}/api/v1{}/potential_collaborators", shell.base_url, info.path_prefix)),
    );

    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    insert_tutorial_js_env(&mut env, pool, &fenv, shell, true, info.can_manage_content).await?;

    // log_asset_access(["collaborations", @context], "collaborations", "other")
    let mem_type = match info.context_type {
        "Course" => gdb::user_course_membership_type(pool, info.context_id, me).await?,
        "Group" => {
            if gdb::user_has_group_membership(pool, info.context_id, me).await? {
                Some("GroupMembership".to_string())
            } else {
                None
            }
        }
        _ => None,
    };

    let page_title = crate::i18n::join_title(
        l,
        &[&crate::i18n::t(l, "collaborations.index.page_title", "Collaboration", &[]), &info.name],
    );
    let page = (info.wrap_page)(Page {
        title: Some(page_title),
        js_bundles: vec!["collaborations"],
        env,
        crumbs: vec![Crumb::link(
            crate::i18n::t(l, "crumbs.collaborations", "Collaborations", &[]),
            format!("{}/collaborations", info.path_prefix),
        )],
        active_tab: Some("collaborations".into()),
        instui_topnav: true,
        content: html,
        right_side: Some(right_side),
        ..Page::default()
    });
    let resp = page::render(req, shell, page).await?;
    // logged once no Fallback can follow, so Rails doesn't log it twice
    let _ = gdb::log_asset_access(
        pool,
        me,
        info.context_type,
        info.context_id,
        info.root_account_id,
        &format!("collaborations:{}_{}", info.context_type.to_ascii_lowercase(), info.context_id),
        "collaborations",
        "other",
        Some(&info.name),
        mem_type.as_deref(),
        now,
    )
    .await;
    Ok(resp)
}

// ---------------------------------------------------------------------------
// Conferences HTML (`ConferencesController#index` web_index & `#show`)
// ---------------------------------------------------------------------------

pub async fn course_conferences_html(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| course_conferences_page(req, course_id, headers)).await
}

pub async fn course_conference_show(
    State(app): State<AppState>,
    Path((course_id, conf_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| course_conference_show_inner(req, course_id, conf_id, headers)).await
}

async fn course_conference_show_inner(
    mut req: Req,
    raw_course: String,
    raw_conf: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let cid = match super::before::page_context(&req, super::before::Kind::Course, &raw_course, &headers).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    if let Some(res) = super::before::conferences_require_config(&req, &headers, &shell.locale, "Course", cid).await? {
        return Ok(res);
    }
    let pool = req.ctx.app.db.default_pool();
    let extra = &[
        "read",
        "create_conferences",
        "manage_course_content_add",
        "manage_course_content_edit",
        "manage_course_content_delete",
    ];
    let ctx = CourseShell::load(&req, &shell, cid, extra).await?;
    if shell.fake_student() {
        return super::pages::reject_student_view_in(&req, &shell, &headers, Box::new(move |p| ctx.page(p)), Some("conferences")).await;
    }
    let conf = match super::before::find_id(&raw_conf)? {
        Some(id) => gdb::find_course_conference_owner(pool, cid, id).await?,
        None => None,
    };
    // `show` has no `respond_to`: a JSON request gets the JSON 404 and 401
    let at = crate::page::error_pages::ErrorAt::new("Course", cid, Some("conferences"));
    let Some((id, _owner)) = conf else {
        if !req.html_format {
            return Err(Fallback::not_found_at(at));
        }
        return super::before::context_not_found(&req, &shell, &headers, |p| ctx.page(p), Some("conferences")).await;
    };
    let is_participant = gdb::is_conference_participant(pool, id, shell.user.id).await?;
    let can_read = (is_participant && ctx.can("read"))
        || (ctx.can("create_conferences")
            && (ctx.can("manage_course_content_add")
                || ctx.can("manage_course_content_edit")
                || ctx.can("manage_course_content_delete")));
    if !can_read {
        if !req.html_format {
            return Err(Fallback::unauthorized_at(at));
        }
        if page::error_pages::is_xhr(&headers) {
            use axum::response::IntoResponse;
            return Ok(crate::routes::auth::login_redirect::no_cache(
                (axum::http::StatusCode::UNAUTHORIZED, "Unauthorized").into_response(),
            ));
        }
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts { active_tab: Some("conferences"), js_env_from_view: true, ..Default::default() },
        )
        .await;
    }
    // a Page Error from the archive lookup keeps the controller's tab
    crate::after_write::note_error_at(page::error_pages::ErrorAt { ctx: Some(("Course", cid)), tab: Some("conferences"), ..Default::default() });
    show_response(&req, &headers, "Course", cid, id).await
}

pub(crate) struct ConfContextInfo<'a> {
    pub context_type: &'static str,
    pub context_id: i64,
    pub parent_course_id: Option<i64>,
    pub root_account_id: i64,
    pub name: String,
    pub course_code: Option<String>,
    pub path_prefix: String,
    pub can_read: bool,
    pub tab_enabled: bool,
    pub can_create: bool,
    pub can_manage_calendar: bool,
    pub can_manage_content_add: bool,
    pub can_manage_content_edit: bool,
    pub can_manage_content_delete: bool,
    pub can_manage_content: bool,
    pub show_conference_alternatives: bool,
    pub headers: axum::http::HeaderMap,
    /// `reject_student_view_student` (after `require_config`): the request headers.
    pub student_view: Option<axum::http::HeaderMap>,
    pub public: Option<String>,
    pub wrap_page: Box<dyn FnOnce(Page) -> Page + Send + 'a>,
}

async fn course_conferences_page(mut req: Req, raw_course: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let cid = match super::before::page_context(&req, super::before::Kind::Course, &raw_course, &headers).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    if let Some(res) = super::before::conferences_require_config(&req, &headers, &shell.locale, "Course", cid).await? {
        return Ok(res);
    }
    let extra = &[
        "read",
        "create_conferences",
        "manage_calendar",
        "manage_course_content_add",
        "manage_course_content_edit",
        "manage_course_content_delete",
        "manage_content",
    ];
    let ctx = CourseShell::load(&req, &shell, cid, extra).await?;
    let pool = req.ctx.app.db.default_pool();
    let course_row = gdb::find_course(pool, cid)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let show_alt = yaml_get_bool(course_row.settings.as_deref(), "show_conference_alternatives");
    let sv_headers = shell.fake_student().then(|| headers.clone());
    let info = ConfContextInfo {
        context_type: "Course",
        context_id: cid,
        parent_course_id: None,
        root_account_id: ctx.course.root_account_id,
        name: ctx.course.name.clone().unwrap_or_default(),
        course_code: ctx.course.course_code.clone(),
        path_prefix: format!("/courses/{cid}"),
        can_read: ctx.can("read"),
        tab_enabled: ctx.tab_enabled(nav::TAB_CONFERENCES),
        can_create: ctx.can("create_conferences"),
        can_manage_calendar: ctx.can("manage_calendar"),
        can_manage_content_add: ctx.can("manage_course_content_add"),
        can_manage_content_edit: ctx.can("manage_course_content_edit"),
        can_manage_content_delete: ctx.can("manage_course_content_delete"),
        can_manage_content: ctx.can("manage_content"),
        show_conference_alternatives: show_alt,
        headers,
        public: if !ctx.can("read") && canvas_db::page_env_store::course_env(pool, cid).await?
            .is_some_and(|c| c.is_public == Some(true)) {
            ctx.course.name.clone()
        } else {
            None
        },
        wrap_page: Box::new(move |p| ctx.page(p)),
        student_view: sv_headers,
    };
    render_conferences_index(&req, &shell, info).await
}

async fn group_collaborations_page(mut req: Req, raw_group: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let gid = match super::before::page_context(&req, super::before::Kind::Group, &raw_group, &headers).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let extra = &[
        "read",
        "create_collaborations",
        "manage_course_content_add",
        "manage_course_content_edit",
        "manage_course_content_delete",
    ];
    let ctx = GroupShell::load(&req, &shell, gid, extra).await?;
    let pool = req.ctx.app.db.default_pool();
    let chain: Vec<i64> = canvas_db::serializer_rows::accounts_with_chain(pool, &[ctx.account_id])
        .await?
        .into_iter()
        .map(|a| a.id)
        .collect();
    let info = CollabContextInfo {
        context_type: "Group",
        context_id: gid,
        root_account_id: ctx.group.root_account_id,
        name: ctx.group.name.clone().unwrap_or_default(),
        path_prefix: format!("/groups/{gid}"),
        can_read: ctx.can("read"),
        tab_enabled: ctx.tab_enabled(nav::GROUP_TAB_COLLABORATIONS),
        can_create: ctx.can("create_collaborations"),
        can_manage_groups: false,
        can_manage_content_add: ctx.can("manage_course_content_add"),
        can_manage_content_edit: ctx.can("manage_course_content_edit"),
        can_manage_content_delete: ctx.can("manage_course_content_delete"),
        can_manage_content: false,
        account_chain: chain,
        headers: headers.clone(),
        public: ctx.group.is_public.unwrap_or(false).then(|| ctx.group.name.clone().unwrap_or_default()),
        wrap_page: Box::new(move |p| ctx.page(p)),
        student_view: shell.fake_student(),
    };
    render_collaborations_index(&req, &shell, info).await
}

async fn group_lti_collaborations_page(mut req: Req, raw_group: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let gid = match super::before::page_context(&req, super::before::Kind::Group, &raw_group, &headers).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let extra = &["read", "create_collaborations"];
    let ctx = GroupShell::load(&req, &shell, gid, extra).await?;
    if !account_flag_enabled(&req, &shell, shell.root.id, "new_collaborations").await?
        && !super::collab_conf::configured_plugin_or_tool(
            req.ctx.app.db.default_pool(), "Group", gid, ctx.account_id,
        ).await?
    {
        return unconfigured_collaborations(&req, &shell, &headers, &format!("/groups/{gid}"));
    }
    if shell.fake_student() {
        return super::pages::reject_student_view_in(&req, &shell, &headers, Box::new(move |p| ctx.page(p)), None).await;
    }
    if !ctx.can("read") {
        let public = ctx.group.is_public.unwrap_or(false).then(|| ctx.group.name.clone().unwrap_or_default());
        return super::pages::render_unauthorized_page(
            &req,
            &shell,
            &headers,
            Box::new(move |p| ctx.page(p)),
            public.as_deref(),
            Some("collaborations"),
            false,
        )
        .await;
    }
    if !ctx.tab_enabled(nav::GROUP_TAB_COLLABORATIONS_NEW) {
        return disabled_tab(&req, &shell, &headers, "Group", gid);
    }
    let pool = req.ctx.app.db.default_pool();
    let can_create = ctx.can("create_collaborations");
    let parent_asset = Some(format!(
        "{}_{}",
        ctx.group.context_type.to_ascii_lowercase(),
        ctx.group.context_id
    ));
    let page = render_lti_collaborations_page(
        &req,
        &shell,
        pool,
        format!("/groups/{gid}/lti_collaborations"),
        parent_asset,
        can_create,
        false,
        ctx.page(Page::default()),
    )
    .await?;
    page::render(&req, &shell, page).await
}

async fn group_conferences_page(mut req: Req, raw_group: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let gid = match super::before::page_context(&req, super::before::Kind::Group, &raw_group, &headers).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    if let Some(res) = super::before::conferences_require_config(&req, &headers, &shell.locale, "Group", gid).await? {
        return Ok(res);
    }
    let extra = &[
        "read",
        "create_conferences",
        "manage_calendar",
        "manage_course_content_add",
        "manage_course_content_edit",
        "manage_course_content_delete",
    ];
    let ctx = GroupShell::load(&req, &shell, gid, extra).await?;
    let pool = req.ctx.app.db.default_pool();
    let show_alt = if let Some(pc) = &ctx.parent_course {
        let course_row = gdb::find_course(pool, pc.id).await?;
        course_row
            .as_ref()
            .is_some_and(|r| yaml_get_bool(r.settings.as_deref(), "show_conference_alternatives"))
    } else if let Some(pa) = &ctx.parent_account {
        let acc = canvas_db::accounts::layout(pool, pa.id).await?;
        acc.as_ref()
            .is_some_and(|r| yaml_get_bool(r.settings.as_deref(), "show_conference_alternatives"))
    } else {
        false
    };
    let sv_headers = shell.fake_student().then(|| headers.clone());
    let info = ConfContextInfo {
        context_type: "Group",
        context_id: gid,
        parent_course_id: ctx.parent_course.as_ref().map(|c| c.id),
        root_account_id: ctx.group.root_account_id,
        name: ctx.group.name.clone().unwrap_or_default(),
        course_code: None,
        path_prefix: format!("/groups/{gid}"),
        can_read: ctx.can("read"),
        tab_enabled: ctx.tab_enabled(nav::GROUP_TAB_CONFERENCES),
        can_create: ctx.can("create_conferences"),
        can_manage_calendar: ctx.can("manage_calendar"),
        can_manage_content_add: ctx.can("manage_course_content_add"),
        can_manage_content_edit: ctx.can("manage_course_content_edit"),
        can_manage_content_delete: ctx.can("manage_course_content_delete"),
        can_manage_content: false,
        show_conference_alternatives: show_alt,
        headers,
        public: ctx.group.is_public.unwrap_or(false).then(|| ctx.group.name.clone().unwrap_or_default()),
        wrap_page: Box::new(move |p| ctx.page(p)),
        student_view: sv_headers,
    };
    render_conferences_index(&req, &shell, info).await
}

async fn group_conference_show_inner(
    req: Req,
    raw_group: String,
    raw_conf: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let gid = match super::before::page_context(&req, super::before::Kind::Group, &raw_group, &headers).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let shell = Shell::load(&req).await?;
    if let Some(res) = super::before::conferences_require_config(&req, &headers, &shell.locale, "Group", gid).await? {
        return Ok(res);
    }
    let pool = req.ctx.app.db.default_pool();
    let extra = &[
        "read",
        "create_conferences",
        "manage_course_content_add",
        "manage_course_content_edit",
        "manage_course_content_delete",
    ];
    let ctx = GroupShell::load(&req, &shell, gid, extra).await?;
    if shell.fake_student() {
        return super::pages::reject_student_view_in(&req, &shell, &headers, Box::new(move |p| ctx.page(p)), Some("conferences")).await;
    }
    let conf = match super::before::find_id(&raw_conf)? {
        Some(id) => gdb::find_group_conference_owner(pool, gid, id).await?,
        None => None,
    };
    // `show` has no `respond_to`: a JSON request gets the JSON 404 and 401
    let at = crate::page::error_pages::ErrorAt::new("Group", gid, Some("conferences"));
    let Some((id, _owner)) = conf else {
        if !req.html_format {
            return Err(Fallback::not_found_at(at));
        }
        return super::before::context_not_found(&req, &shell, &headers, |p| ctx.page(p), Some("conferences")).await;
    };
    let is_participant = gdb::is_conference_participant(pool, id, shell.user.id).await?;
    let can_read = (is_participant && ctx.can("read"))
        || (ctx.can("create_conferences")
            && (ctx.can("manage_course_content_add")
                || ctx.can("manage_course_content_edit")
                || ctx.can("manage_course_content_delete")));
    if !can_read {
        if !req.html_format {
            return Err(Fallback::unauthorized_at(at));
        }
        if page::error_pages::is_xhr(&headers) {
            use axum::response::IntoResponse;
            return Ok(crate::routes::auth::login_redirect::no_cache(
                (axum::http::StatusCode::UNAUTHORIZED, "Unauthorized").into_response(),
            ));
        }
        let public = ctx.group.is_public.unwrap_or(false).then(|| ctx.group.name.clone().unwrap_or_default());
        return super::pages::render_unauthorized_page(
            &req,
            &shell,
            &headers,
            Box::new(move |p| Page { js_env_from_view: true, ..ctx.page(p) }),
            public.as_deref(),
            Some("conferences"),
            false,
        )
        .await;
    }
    // a Page Error from the archive lookup keeps the controller's tab
    crate::after_write::note_error_at(page::error_pages::ErrorAt { ctx: Some(("Group", gid)), tab: Some("conferences"), ..Default::default() });
    show_response(&req, &headers, "Group", gid, id).await
}

fn bbb_user_settings_json(settings_yaml: Option<&str>) -> Value {
    let mut m = Map::new();
    let keys = [
        "record",
        "scheduled_date",
        "create_time",
        "share_webcam",
        "share_microphone",
        "send_public_chat",
        "send_private_chat",
        "enable_waiting_room",
        "share_other_webcams",
    ];
    let parsed_map = settings_yaml
        .and_then(|s| YamlLoader::load_from_str(s).ok())
        .and_then(|mut docs| docs.pop());
    for k in keys {
        let mut val = Value::Null;
        if let Some(Yaml::Hash(ref h)) = parsed_map {
            for (yk, yv) in h {
                if let Yaml::String(s) = yk {
                    if s.trim_start_matches(':') == k {
                        val = match yv {
                            Yaml::Boolean(b) => Value::Bool(*b),
                            Yaml::Integer(i) => json!(*i),
                            Yaml::String(st) => Value::String(st.clone()),
                            Yaml::Null => Value::Null,
                            // a TimeWithZone (`scheduled_date` a calendar event set) renders its UTC time
                            Yaml::Hash(t) => t
                                .iter()
                                .find(|(tk, _)| matches!(tk, Yaml::String(n) if n == "utc"))
                                .and_then(|(_, tv)| match tv {
                                    Yaml::String(u) => chrono::NaiveDateTime::parse_from_str(u, "%Y-%m-%d %H:%M:%S%.f Z").ok(),
                                    _ => None,
                                })
                                .map_or(Value::Null, |t| Value::String(t.format("%Y-%m-%dT%H:%M:%SZ").to_string())),
                            _ => Value::Null,
                        };
                    }
                }
            }
        }
        m.insert(k.into(), val);
    }
    Value::Object(m)
}

/// A failed HTML create renders the index template without running
/// `web_index` or recording an index visit.
pub(super) async fn conference_create_failed(
    mut req: Req,
    kind: super::conf_extra::CtxKind,
    id: i64,
) -> Result<Response, Fallback> {
    use super::conf_extra::CtxKind;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let index = |name: Option<&str>| {
        conference_index_page(&shell, name.unwrap_or_default(), &kind.path(id), true, false, Map::new())
    };
    let mut page = match kind {
        CtxKind::Course => {
            let ctx = CourseShell::load(&req, &shell, id, &[]).await?;
            let page = index(ctx.course.name.as_deref());
            ctx.page(page)
        }
        CtxKind::Group => {
            let ctx = GroupShell::load(&req, &shell, id, &[]).await?;
            let page = index(ctx.group.name.as_deref());
            ctx.page(page)
        }
    };
    let message = crate::i18n::t(&shell.locale, "conferences.create.errors.create_failed", "Conference creation failed", &[]);
    page.js_env_from_view = true;
    page.flash_now.push(("error", message));
    page::render(&req, &shell, page).await
}

fn conference_index_page(
    shell: &Shell,
    name: &str,
    path: &str,
    can_create: bool,
    render_alternatives: bool,
    env: Map<String, Value>,
) -> Page {
    let l = shell.locale.as_str();
    // Build HTML body matching `app/views/conferences/index.html.erb`
    let instui_nav = shell.flag(Owner::Root, "instui_nav");
    let sr_h1 = esc(&crate::i18n::t(l, "conferences.index.conference_header", "Conferences", &[]));
    let conf_h1 = esc(&crate::i18n::t(l, "conferences.index.conferences", "Conferences", &[]));
    let add_conf = esc(&crate::i18n::t(l, "conferences.index.add_conference", "Add Conference", &[]));
    let new_conf = esc(&crate::i18n::t(l, "conferences.index.new_conference", "New Conference", &[]));
    let new_confs_aria = esc(&crate::i18n::t_inferred(l, "New Conferences", &[]));
    let new_confs = esc(&crate::i18n::t(l, "conferences.index.new_conferences", "New Conferences", &[]));
    let concl_confs_aria = esc(&crate::i18n::t_inferred(l, "Concluded Conferences", &[]));
    let concl_confs = esc(&crate::i18n::t(l, "conferences.index.concluded_conferences", "Concluded Conferences", &[]));
    let mut html = String::with_capacity(2048);
    html.push_str(&format!(
        "<h1 class=\"screenreader-only\">{sr_h1}</h1>\n\
         <div id=\"big-blue-button-message-container\"></div>\n\
         <div id=\"conference-alternatives-container\"></div>\n\
         <div id=\"react-conference-modal-container\"></div>\n"
    ));
    if !render_alternatives && can_create {
        if instui_nav {
            html.push_str(&format!(
                "<div class=\"page_header_container\">\n\
                   <h1 class=\"page_header\">{conf_h1}</h1>\n\
                   <div class=\"actions_buttons-container\">\n\
                     <button type=\"button\" id=\"new-conference\" title=\"Create Conference\" class=\"btn btn-primary new-conference-btn\">\n\
                       <i class=\"icon-plus\" role=\"presentation\"></i>\n\
                       {add_conf}\n\
                     </button>\n\
                   </div>\n\
                 </div>\n"
            ));
        } else {
            html.push_str(&format!(
                "<div class=\"ic-Action-header ic-Action-header--before-item-groups\">\n\
                   <div class=\"ic-Action-header__Secondary\">\n\
                     <button type=\"button\" class=\"btn btn-primary new-conference-btn\" title=\"{new_conf}\" aria-label=\"{new_conf}\">\n\
                       <i class=\"icon-plus\"></i>\n\
                       {add_conf}\n\
                     </button>\n\
                   </div>\n\
                 </div>\n"
            ));
        }
    }
    html.push_str("<div class=\"item-group-container item-box\">\n");
    if !render_alternatives {
        html.push_str(&format!(
            "  <div class=\"item-group-condensed\">\n\
                 <div class=\"ig-header\">\n\
                   <h2 class=\"ig-header-title\">\n\
                     <a class=\"element_toggler accessible-toggler\" href=\"#\" aria-label= \"{new_confs_aria}\" aria-controls=\"new-conference-list\" aria-expanded=\"true\">\n\
                       <i class=\"icon-mini-arrow-down auto_rotate\"></i>\n\
                       {new_confs}\n\
                     </a>\n\
                   </h2>\n\
                 </div>\n\
                 <div class=\"item-group-expandable\" id=\"new-conference-list\"></div>\n\
               </div>\n"
        ));
    }
    html.push_str(&format!(
        "  <div class=\"item-group-condensed\">\n\
             <div class=\"ig-header\">\n\
               <h2 class=\"ig-header-title\">\n\
                 <a class=\"element_toggler accessible-toggler\" href=\"#\" aria-label= \"{concl_confs_aria}\" aria-controls=\"concluded-conference-list\" aria-expanded=\"true\">\n\
                   <i class=\"icon-mini-arrow-down auto_rotate\"></i>\n\
                   {concl_confs}\n\
                 </a>\n\
               </h2>\n\
             </div>\n\
             <div class=\"item-group-expandable\" id=\"concluded-conference-list\"></div>\n\
           </div>\n\
         </div>\n\
         <div id=\"add_conference_form\"></div>\n"
    ));

    let conf_page_title = crate::i18n::join_title(
        l,
        &[&crate::i18n::t(l, "conferences.index.page_title", "Web Conferences", &[]), name],
    );
    Page {
        title: Some(conf_page_title),
        js_bundles: vec!["conferences"],
        css_bundles: vec!["conferences"],
        env,
        crumbs: vec![Crumb::link(
            crate::i18n::t(l, "crumbs.conferences", "Conferences", &[]),
            format!("{}/conferences", path),
        )],
        active_tab: Some("conferences".into()),
        instui_topnav: true,
        content: html,
        ..Page::default()
    }
}

pub(crate) async fn render_conferences_index(
    req: &Req,
    shell: &Shell,
    info: ConfContextInfo<'_>,
) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();

    // `WebConference.conference_types(@context)`: the plugin types, then a
    // type per conference_selection tool
    let lti_types = super::before::lti_conference_types_json(&req.ctx, info.context_type, info.context_id, &shell.locale).await?;

    let plugins = gdb::enabled_conference_plugins(pool, &req.ctx.app.encryption_keys).await?;
    let wimba = plugins.iter().find(|p| p.name == "wimba");
    let bbb = plugins.iter().find(|p| p.name == "big_blue_button");
    let mut enabled_types: Vec<String> = Vec::new();
    // Order matches `Canvas::Plugin.all_for_tag(:web_conferencing)` (sorted by id: big_blue_button before wimba)
    if bbb.is_some() {
        enabled_types.push("BigBlueButton".to_string());
    }
    if wimba.is_some() {
        enabled_types.push("Wimba".to_string());
    }
    if !lti_types.is_empty() {
        enabled_types.push("LtiConference".to_string());
    }
    if let Some(headers) = &info.student_view {
        return super::pages::reject_student_view_in(req, shell, headers, info.wrap_page, Some("conferences")).await;
    }

    if !info.can_read {
        return super::pages::render_unauthorized_page(
            req, shell, &info.headers,
            Box::new(move |p| Page { js_env_from_view: true, ..(info.wrap_page)(p) }),
            info.public.as_deref(), Some("conferences"), false,
        ).await;
    }
    if !info.tab_enabled {
        return disabled_tab(req, shell, &info.headers, info.context_type, info.context_id);
    }

    let can_manage_any = info.can_manage_content_add
        || info.can_manage_content_edit
        || info.can_manage_content_delete;
    let participant_filter = if can_manage_any { None } else { Some(me) };
    let conferences = gdb::list_context_conferences(
        pool,
        info.context_type,
        info.context_id,
        &enabled_types,
        participant_filter,
    )
    .await?;

    let conf_ids: Vec<i64> = conferences.iter().map(|c| c.id).collect();
    let participants = gdb::list_conference_participants(pool, &conf_ids).await?;
    let mut users_map: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut invitees_map: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut attendees_map: HashMap<i64, Vec<i64>> = HashMap::new();
    for p in participants {
        users_map.entry(p.web_conference_id).or_default().push(p.user_id);
    }
    // `invitee_ids` / `attendee_ids`: each association's own join
    for &id in &conf_ids {
        invitees_map.insert(id, gdb::conference_user_ids(pool, id, Some("invitee"), false).await?);
        attendees_map.insert(id, gdb::conference_user_ids(pool, id, Some("attendee"), false).await?);
    }

    // `preload_recordings`, then each conference's `as_json`: its recordings,
    // then `active?` where the policy reads it (`finished?` once started,
    // `resume` for a long-running one of the viewer's), which may save
    let recorded: Vec<super::bbb::Recorded> = conferences
        .iter()
        .filter(|c| c.kind.as_deref() == Some("BigBlueButtonConference") && yaml_get_bool(c.settings.as_deref(), "record"))
        .filter_map(|c| Some(super::bbb::Recorded { id: c.id, key: c.conference_key.as_deref()?, settings: c.settings.as_deref() }))
        .collect();
    let loaded = if recorded.is_empty() {
        HashMap::new()
    } else {
        super::bbb::Bbb::load(&req.ctx).await?.preload_recordings(pool, req.ctx.app.test_mode, &recorded).await?
    };
    let mut recordings: HashMap<i64, Vec<Value>> = HashMap::new();
    let mut status: HashMap<i64, bool> = HashMap::new();
    for c in &conferences {
        recordings.insert(c.id, super::bbb::live_recordings(loaded.get(&c.id).map_or(&[][..], Vec::as_slice))?);
        let in_users = users_map.get(&c.id).is_some_and(|u| u.contains(&me));
        let reads = c.started_at.is_some() || (c.duration.is_none() && in_users && info.can_read);
        if reads && super::conf_extra::active_by_dates(now, c.start_at, c.end_at, c.ended_at).is_none() {
            status.insert(c.id, super::conf_extra::active_for_policy(&req.ctx, c).await?);
        }
    }

    let cal_conf_ids: HashSet<i64> = gdb::active_calendar_conference_ids(pool, &conf_ids)
        .await?
        .into_iter()
        .collect();

    let serialize_ui_conf = |c: &WebConferenceRow| -> Value {
        let u = users_map.get(&c.id).cloned().unwrap_or_default();
        let inv = invitees_map.get(&c.id).cloned().unwrap_or_default();
        let att = attendees_map.get(&c.id).cloned().unwrap_or_default();
        let in_users = u.contains(&me);
        let is_owner = c.user_id == me;
        let long_running = c.duration.is_none();
        let active = super::conf_extra::active_by_dates(now, c.start_at, c.end_at, c.ended_at)
            .or_else(|| status.get(&c.id).copied())
            .unwrap_or(false);
        let finished = c.started_at.is_some() && !active;

        let p_read = (in_users && info.can_read)
            || (info.can_create && can_manage_any);
        let p_join = p_read;
        let p_resume = in_users && info.can_read && long_running && active;
        let p_create = info.can_create;
        let p_initiate = (is_owner && info.can_create)
            || (info.can_manage_content_add && info.can_create);
        let p_close = (is_owner && info.can_create)
            || (info.can_manage_content_delete && info.can_create);
        let p_delete = info.can_manage_content_delete && info.can_create;
        let p_manage_recordings = info.can_manage_content_edit && info.can_create;
        let p_update = !finished && info.can_manage_content_edit && info.can_create;

        let has_advanced = if matches!(c.conference_type.as_deref(), Some("Wimba" | "AdobeConnect")) { 1 } else { 0 };
        let user_settings = if c.conference_type.as_deref() == Some("BigBlueButton") {
            bbb_user_settings_json(c.settings.as_deref())
        } else {
            json!({})
        };
        let context_code = format!("{}_{}", c.context_type.to_ascii_lowercase(), c.context_id);
        let url = format!("{}/conferences/{}", info.path_prefix, c.id);

        json!({
            "id": c.id,
            "title": c.title,
            "description": c.description,
            "conference_type": c.conference_type,
            "duration": c.duration,
            "started_at": canvas_serializers::time(c.started_at),
            "ended_at": canvas_serializers::time(c.ended_at),
            "user_ids": u,
            "context_id": c.context_id,
            "context_type": c.context_type,
            "context_code": context_code,
            "start_at": canvas_serializers::time(c.start_at),
            "end_at": canvas_serializers::time(c.end_at),
            "has_advanced_settings": has_advanced,
            "invitees_ids": inv,
            "attendees_ids": att,
            "has_calendar_event": if cal_conf_ids.contains(&c.id) { 1 } else { 0 },
            "long_running": if long_running { 1 } else { 0 },
            "user_settings": user_settings,
            "recordings": recordings.get(&c.id).cloned().unwrap_or_default(),
            "permissions": {
                "read": p_read,
                "join": p_join,
                "resume": p_resume,
                "create": p_create,
                "initiate": p_initiate,
                "close": p_close,
                "delete": p_delete,
                "manage_recordings": p_manage_recordings,
                "update": p_update,
            },
            "url": url,
            "join_url": null,
        })
    };

    let mut current_conferences = Vec::new();
    let mut concluded_conferences = Vec::new();
    for c in &conferences {
        let j = serialize_ui_conf(c);
        if c.ended_at.is_none() {
            current_conferences.push(j);
        } else {
            concluded_conferences.push(j);
        }
    }

    let bbb_recording_enabled = bbb
        .map(|p| yaml_get_bool(p.settings.as_deref(), "recording_enabled"))
        .unwrap_or(false);

    let l = shell.locale.as_str();
    let mut all_replace_with_alt = true;
    let mut conference_type_details = Vec::new();
    if let Some(p) = bbb {
        let replace_alt = yaml_get_bool(p.settings.as_deref(), "replace_with_alternatives");
        if !replace_alt {
            all_replace_with_alt = false;
        }
        let mut settings_fields = Vec::new();
        if bbb_recording_enabled {
            settings_fields.push(json!({
                "name": crate::i18n::t(l, "big_blue_button_conference.recording_setting", "Recording", &[]),
                "description": crate::i18n::t(l, "big_blue_button_conference.recording_setting_enabled_description", "Enable recording for this conference", &[]),
                "type": "boolean",
                "default": false,
                "field": "record",
            }));
        }
        conference_type_details.push(json!({
            "name": "BigBlueButton",
            "type": "BigBlueButton",
            "settings": settings_fields,
            "free_trial": yaml_get_bool(p.settings.as_deref(), "free_trial"),
            "send_avatar": yaml_get_bool(p.settings.as_deref(), "send_avatar"),
            "lti_settings": null,
            "contexts": null,
        }));
    }
    if let Some(p) = wimba {
        let replace_alt = yaml_get_bool(p.settings.as_deref(), "replace_with_alternatives");
        if !replace_alt {
            all_replace_with_alt = false;
        }
        conference_type_details.push(json!({
            "name": "Wimba",
            "type": "Wimba",
            "settings": [],
            "free_trial": yaml_get_bool(p.settings.as_deref(), "free_trial"),
            "send_avatar": yaml_get_bool(p.settings.as_deref(), "send_avatar"),
            "lti_settings": null,
            "contexts": null,
        }));
    }

    if !lti_types.is_empty() {
        // an LTI type has no `replace_with_alternatives`
        all_replace_with_alt = false;
        conference_type_details.extend(lti_types);
    }
    let render_alternatives = all_replace_with_alt || info.show_conference_alternatives;

    // `default_conference_json`: built unsaved `WebConference` (`has_advanced_settings: 0`, `user_settings: {}`)
    let default_context_code = format!("{}_{}", info.context_type.to_ascii_lowercase(), info.context_id);
    let default_conf_title = crate::i18n::t(
        l,
        "default_conference_title",
        "%{course_name} Conference",
        &[("course_name", &info.name)],
    );
    let default_conference = json!({
        "id": null,
        "title": default_conf_title,
        "description": null,
        "conference_type": null,
        "duration": 60.0,
        "started_at": null,
        "ended_at": null,
        "user_ids": [],
        "context_id": info.context_id,
        "context_type": info.context_type,
        "context_code": default_context_code,
        "start_at": null,
        "end_at": null,
        "has_advanced_settings": 0,
        "invitees_ids": [],
        "attendees_ids": [],
        "has_calendar_event": 0,
        "long_running": 0,
        "user_settings": {},
        "recordings": [],
        "permissions": {
            "read": info.can_create && can_manage_any,
            "join": info.can_create && can_manage_any,
            "resume": false,
            "create": info.can_create,
            "initiate": info.can_manage_content_add && info.can_create,
            "close": info.can_manage_content_delete && info.can_create,
            "delete": info.can_manage_content_delete && info.can_create,
            "manage_recordings": info.can_manage_content_edit && info.can_create,
            "update": info.can_manage_content_edit && info.can_create,
        },
        "url": format!("{}/conferences", info.path_prefix),
        "join_url": null,
    });

    // Users, groups, sections, maps
    let (users_json, groups_json, sections_json, group_user_ids_map, section_user_ids_map) =
        if info.context_type == "Course" {
            let users = gdb::conference_course_users(pool, info.context_id, me).await?;
            let sections = gdb::conference_course_sections(pool, info.context_id).await?;
            let groups = gdb::conference_course_groups(pool, info.context_id).await?;

            let mut sec_map = Map::new();
            for s in &sections {
                let uids = gdb::conference_section_user_ids(pool, info.context_id, s.id).await?;
                sec_map.insert(
                    s.id.to_string(),
                    Value::Array(uids.into_iter().map(|id| json!(id.to_string())).collect()),
                );
            }

            let mut grp_map = Map::new();
            let suffix = info
                .course_code
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&info.name);
            let mut grps_arr = Vec::with_capacity(groups.len());
            for g in &groups {
                let gname = g.name.as_deref().unwrap_or("");
                let full_name = format!("{gname}: {suffix}");
                grps_arr.push(json!({ "id": g.id, "name": full_name }));
                let uids =
                    gdb::conference_course_group_user_ids(pool, g.id, info.context_id).await?;
                grp_map.insert(
                    g.id.to_string(),
                    Value::Array(uids.into_iter().map(|id| json!(id.to_string())).collect()),
                );
            }

            let u_arr: Vec<Value> = users
                .into_iter()
                .map(|u| json!({ "id": u.id, "name": u.sortable_name }))
                .collect();
            let s_arr: Vec<Value> = sections
                .into_iter()
                .map(|s| json!({ "id": s.id, "name": s.name }))
                .collect();
            (
                Value::Array(u_arr),
                Value::Array(grps_arr),
                Value::Array(s_arr),
                Value::Object(grp_map),
                Value::Object(sec_map),
            )
        } else {
            // Group context
            let users = gdb::conference_group_users(pool, info.context_id, info.parent_course_id, me).await?;
            let u_arr: Vec<Value> = users
                .into_iter()
                .map(|u| json!({ "id": u.id, "name": u.sortable_name }))
                .collect();
            (
                Value::Array(u_arr),
                Value::Null,
                Value::Null,
                Value::Null,
                Value::Null,
            )
        };

    let mut env = Map::new();
    env.insert("current_conferences".into(), Value::Array(current_conferences));
    env.insert("concluded_conferences".into(), Value::Array(concluded_conferences));
    env.insert("default_conference".into(), default_conference);
    env.insert("conference_type_details".into(), Value::Array(conference_type_details));
    env.insert("users".into(), users_json);
    env.insert("groups".into(), groups_json);
    env.insert("sections".into(), sections_json);
    env.insert("group_user_ids_map".into(), group_user_ids_map);
    env.insert("section_user_ids_map".into(), section_user_ids_map);
    env.insert("can_create_conferences".into(), json!(info.can_create));
    env.insert("can_manage_calendar".into(), json!(info.can_manage_calendar));
    env.insert("render_alternatives".into(), json!(render_alternatives));
    env.insert("bbb_recording_enabled".into(), json!(bbb_recording_enabled));
    env.insert("context_name".into(), json!(info.name));

    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    insert_tutorial_js_env(&mut env, pool, &fenv, shell, true, info.can_manage_content).await?;

    // log_asset_access(["conferences", @context], "conferences", "other")
    let mem_type = match info.context_type {
        "Course" => gdb::user_course_membership_type(pool, info.context_id, me).await?,
        "Group" => {
            if gdb::user_has_group_membership(pool, info.context_id, me).await? {
                Some("GroupMembership".to_string())
            } else {
                None
            }
        }
        _ => None,
    };

    let page = (info.wrap_page)(conference_index_page(
        shell, &info.name, &info.path_prefix, info.can_create, render_alternatives, env,
    ));
    let resp = page::render(req, shell, page).await?;
    // logged once no Fallback can follow, so Rails doesn't log it twice
    let _ = gdb::log_asset_access(
        pool,
        me,
        info.context_type,
        info.context_id,
        info.root_account_id,
        &format!("conferences:{}_{}", info.context_type.to_ascii_lowercase(), info.context_id),
        "conferences",
        "other",
        Some(&info.name),
        mem_type.as_deref(),
        now,
    )
    .await;
    Ok(resp)
}

fn disabled_tab(
    req: &Req,
    shell: &Shell,
    headers: &axum::http::HeaderMap,
    context: &str,
    id: i64,
) -> Result<Response, Fallback> {
    if context == "Course" {
        return crate::routes::discussions::pages::redirect_course_tab_disabled(req, headers, &shell.base_url, id);
    }
    let msg = crate::i18n::t(
        &shell.locale, "application.notices.page_disabled_for_group", "That page has been disabled for this group", &[],
    );
    super::before::flash_redirect_with(
        &req.ctx.app.cookie_key, req.ctx.clock.now().timestamp(), headers,
        &format!("{}/groups/{id}", shell.base_url), "notice", &msg, false,
    )
}

/// `external_url_for(:archive, user, params[:url_id])`: only Wimba lists
/// archives, and only once the conference is active or finished.
async fn wimba_archive_urls(req: &Req, context: &str, context_id: i64, id: i64) -> Result<Vec<Map<String, Value>>, Fallback> {
    use super::wimba::{Wimba, WimbaUser, conference_uuid, wimba_id};
    let pool = req.ctx.app.db.default_pool();
    let Some(row) = canvas_db::calendar_rows::web_conferences_by_ids(pool, &[id]).await?.pop() else { return Ok(vec![]) };
    if row.kind.as_deref() != Some("WimbaConference") || row.context_type != context || row.context_id != context_id {
        return Ok(vec![]);
    }
    // `restricted_to: conf.active? || conf.finished?`, on the object that then lists
    let wimba = Wimba::load(&req.ctx).await?;
    let active = super::conf_extra::active_with(&req.ctx, &row, Some(&wimba)).await?;
    if !active && row.started_at.is_none() {
        return Ok(vec![]);
    }
    let me = req.ctx.login.as_ref().ok_or(Fallback::LOGIN_REQUIRED)?.user.id;
    let profile = canvas_db::users::profile(pool, me).await?.ok_or(Fallback::NOT_FOUND)?;
    let user = WimbaUser::load(pool, &profile).await?;
    let room = wimba_id(&conference_uuid(pool, id).await?);
    // `None`: every archive; `Some(None)`: a non-string `url_id`, which matches none
    let url_id = req.params.value("url_id").map(|v| v.text());
    wimba.archive_urls(pool, req.ctx.app.test_mode, &room, url_id, &user).await
}

/// `ConferencesController#show` checks read permission before resolving
/// external URLs. Only Wimba registers an archive URL provider.
async fn show_response(
    req: &Req,
    headers: &axum::http::HeaderMap,
    context: &str,
    context_id: i64,
    id: i64,
) -> Result<Response, Fallback> {
    let xhr = page::error_pages::is_xhr(headers);
    if let Some(key) = req.params.value("external_url") {
        let Some(key) = key.text() else {
            return Err(Fallback::no_method_on("to_sym", key));
        };
        let urls = if key == "archive" { wimba_archive_urls(req, context, context_id, id).await? } else { vec![] };
        if xhr {
            return Ok(crate::api::Encoding::default().render(axum::http::StatusCode::OK, json!(urls)));
        }
        if let [only] = urls.as_slice() {
            let Some(url) = only.get("url").and_then(Value::as_str) else {
                return Err(Fallback::raised("ActionController::ActionControllerError", "Cannot redirect to nil!".into()));
            };
            return Ok(crate::redirect::found(url));
        }
    }
    let loc = format!("{}/courses/{context_id}/conferences#conference_{id}", req.base_url());
    Ok(crate::routes::auth::login_redirect::cache_buster(xhr, crate::redirect::found(&loc)))
}
