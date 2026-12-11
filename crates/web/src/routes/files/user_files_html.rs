//! `GET /files` (`files#index` -> `react_files` with `@context = @current_user`):
//! the user's own files plus every pertinent course.
//!
//! `get_all_pertinent_contexts` joins courses through enrollments, and
//! `current_groups` reads groups, both with no `ORDER BY`: Rust issues the
//! same SQL, so both servers read the heap's order.

use axum::extract::{Request, State};
use axum::response::Response;
use canvas_db::files_store as fdb;
use canvas_flags::Env;
use canvas_policy::Policy;
use canvas_policy::files_facts::{FilesScope, load_files};
use canvas_policy::ids::UserId;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, CourseShell, Owner, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

pub(super) async fn user_files_html(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, user_files_page).await
}

pub(super) async fn user_files_by_id(
    State(app): State<AppState>,
    axum::extract::Path(user_id): axum::extract::Path<String>,
    req: Request,
) -> Response {
    other_user_files(app, req, user_id).await
}

pub(super) async fn user_files_by_id_path(
    State(app): State<AppState>,
    axum::extract::Path((user_id, _full_path)): axum::extract::Path<(String, String)>,
    req: Request,
) -> Response {
    other_user_files(app, req, user_id).await
}

/// `/users/:id/files...`: the viewer's own files page; for anyone else,
/// `authorized_action(@context, @current_user, [:read_files, *GRANULAR_FILE_PERMISSIONS])`
/// refuses (the login page, or the unauthorized page in that user's
/// context). A granted other user goes to Rails.
async fn other_user_files(app: AppState, req: Request, user_id: String) -> Response {
    let headers = req.headers().clone();
    let cookie = headers.get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok()).map(str::to_string);
    page::serve(app, req, move |mut r| async move {
        use crate::routes::auth::login_redirect;
        let me = r.ctx.login.as_ref().map(|l| l.user.id);
        if user_id == "self" && me.is_some() || me.is_some() && user_id.parse::<i64>().ok() == me {
            return user_files_page(r).await;
        }
        let uid = super::parse_numeric_id(&user_id)?;
        let pool = r.ctx.app.db.default_pool();
        let Some(user) = canvas_db::users::profile(pool, uid).await? else {
            // `require_context`'s `User.find` raises RecordNotFound
            return Err(Fallback::NOT_FOUND);
        };
        let Some(me) = me else {
            return login_redirect::unauthorized_to_login(&r, cookie.as_deref()).map(login_redirect::no_cache);
        };
        r.ctx.localized = true;
        let shell = Shell::load(&r).await?;
        let mut scope = FilesScope::default();
        scope.users.extend([UserId(me), UserId(uid)]);
        let facts = load_files(pool, &scope).await?;
        let now = r.ctx.clock.now_naive();
        let fenv = Env {
            pool,
            registry: &r.ctx.app.flags,
            site_admin_id: Some(shell.site_admin),
            domain_root_account_id: Some(shell.root.id),
            local: r.ctx.app.test_mode,
        };
        let granted = PolicyFlags::new(&r.ctx.app.flags)
            .settle(&fenv, |f| {
                let p = Policy::new(&facts, f, now);
                p.file_context_grants_any(
                    canvas_policy::files_facts::FileContext::User(UserId(uid)),
                    Some(UserId(me)),
                    &["read_files", "manage_files_add", "manage_files_edit", "manage_files_delete"],
                )
            })
            .await?;
        if granted {
            return Err(Fallback("users#files other user"));
        }
        crate::routes::groups_collab::pages::render_unauthorized_in_user(&r, &shell, &headers, uid, user.short_name(), Some("files")).await
    })
    .await
}

/// `Folder.root_folders(context)` and its `read_contents` right.
async fn root_folder(req: &Req, shell: &Shell, kind: &str, id: i64, root_account_id: i64) -> Result<(i64, bool), Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let now = req.ctx.clock.now_naive();
    let folder = fdb::get_or_create_root_folder(pool, kind, id, root_account_id, now).await?;
    let mut scope = FilesScope::default();
    scope.users.push(UserId(shell.user.id));
    scope.folders.push(folder.id);
    match kind {
        "Course" => scope.courses.push(canvas_policy::ids::CourseId(id)),
        "Group" => scope.groups.push(id),
        _ => scope.users.push(UserId(id)),
    }
    let facts = load_files(pool, &scope).await?;
    let fenv = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let me = UserId(shell.user.id);
    let fid = folder.id;
    let can = PolicyFlags::new(&req.ctx.app.flags)
        .settle(&fenv, |f| {
            let p = Policy::new(&facts, f, now);
            p.grants(&p.facts.files.folders[&fid], Some(me), "read_contents")
        })
        .await?;
    Ok((folder.id, can))
}

async fn user_files_page(mut req: Req) -> Result<Response, Fallback> {
    use crate::page::env_helpers::{course_inherited_bool, insert_tutorial_js_env};
    req.ctx.localized = true;
    if req.params.has("only_contexts") {
        return Err(Fallback("files#index only_contexts"));
    }
    let shell = Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    // Rails lists a course with two matching enrollments once, where it first appears
    let mut course_ids = fdb::pertinent_course_ids(pool, me).await?;
    let mut seen = std::collections::HashSet::new();
    course_ids.retain(|id| seen.insert(*id));
    let files_v2 = shell.flag(Owner::SiteAdmin, "files_a11y_rewrite")
        && (!shell.flag(Owner::SiteAdmin, "files_a11y_rewrite_toggle")
            || shell.prefs.get("files_ui_version").and_then(|v| v.as_str()) != Some("v1"));
    let root_id = shell.root.id;
    let chain = canvas_db::page_env_store::account_chain_settings(pool, root_id).await?;
    let root_chain: Vec<i64> = chain.iter().map(|a| a.id).collect();

    // the user: tools come from `@domain_root_account`
    let user_tools = |placement: &'static str, custom: &'static [&'static str]| {
        crate::page::rce::external_tools_display_hashes(
            pool,
            &shell.base_url,
            placement,
            crate::page::rce::ToolContext::Account(root_id),
            &root_chain,
            custom,
            |_| None,
        )
    };
    // `@domain_root_account.usage_rights_required?`
    let user_urr = crate::page::env_helpers::account_inherited_bool(&chain, "usage_rights_required", false);
    let mut contexts = Vec::new();
    let (ufolder, uright) = if files_v2 {
        let (f, r) = root_folder(&req, &shell, "User", me, 0).await?;
        (json!(f.to_string()), json!(r))
    } else {
        (Value::Null, Value::Null)
    };
    let l = shell.locale.as_str();
    contexts.push(json!({
        "asset_string": format!("user_{me}"),
        "name": crate::i18n::t(l, "files.my_files", "My Files", &[]),
        "usage_rights_required": user_urr,
        "permissions": {"manage_files_add": true, "manage_files_edit": true, "manage_files_delete": true},
        "file_menu_tools": user_tools("file_menu", &["accept_media_types"]).await?,
        "file_index_menu_tools": user_tools("file_index_menu", &[]).await?,
        "root_folder_id": ufolder,
        "root_folder_right": uright,
    }));
    for cid in course_ids {
        let extra = &["manage_files_add", "manage_files_edit", "manage_files_delete"];
        let ctx = CourseShell::load(&req, &shell, cid, extra).await?;
        let course_env = canvas_db::page_env_store::course_env(pool, cid).await?.ok_or(Fallback::NOT_FOUND)?;
        let account_chain = canvas_db::page_env_store::account_chain_settings(pool, ctx.course.account_id).await?;
        let urr = course_inherited_bool(course_env.settings.as_deref(), &account_chain, "usage_rights_required", false);
        let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();
        let can_right = |r: &str| ctx.try_can(r);
        let tc = crate::page::rce::ToolContext::Course(cid);
        let fm = crate::page::rce::external_tools_display_hashes(pool, &shell.base_url, "file_menu", tc, &account_ids, &["accept_media_types"], can_right).await?;
        let fim = crate::page::rce::external_tools_display_hashes(pool, &shell.base_url, "file_index_menu", tc, &account_ids, &[], can_right).await?;
        let (cf, cr) = if files_v2 {
            let (f, r) = root_folder(&req, &shell, "Course", cid, ctx.course.root_account_id).await?;
            (json!(f.to_string()), json!(r))
        } else {
            (Value::Null, Value::Null)
        };
        contexts.push(json!({
            "asset_string": format!("course_{cid}"),
            "name": ctx.course.name,
            "usage_rights_required": urr,
            "permissions": {
                "manage_files_add": ctx.can("manage_files_add"),
                "manage_files_edit": ctx.can("manage_files_edit"),
                "manage_files_delete": ctx.can("manage_files_delete"),
            },
            "file_menu_tools": fm,
            "file_index_menu_tools": fim,
            "root_folder_id": cf,
            "root_folder_right": cr,
        }));
    }
    // `current_groups`, then `filter_visible_groups_for_user`: a course's
    // group shows while one of the user's currentish enrollments there is
    // neither inactive nor completed, and is an admin's or the course is available
    let mut groups = canvas_db::files_groups_rows::current_groups(pool, me).await?;
    if groups.iter().any(|g| g.context_type == "Course") {
        let ens = fdb::currentish_enrollments(pool, me, req.ctx.clock.now_naive()).await?;
        if ens.iter().any(|e| !e.state_current) {
            return Err(Fallback("files#index stale enrollment state"));
        }
        groups.retain(|g| {
            g.context_type != "Course"
                || ens.iter().any(|e| {
                    e.course_id == g.context_id
                        && !matches!(e.state.as_deref(), Some("inactive" | "completed"))
                        && (matches!(e.enrollment_type.as_str(), "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment")
                            || e.course_available)
                })
        });
    }
    if !groups.is_empty() {
        let mut scope = FilesScope::default();
        scope.users.push(UserId(me));
        scope.groups.extend(groups.iter().map(|g| g.id));
        let facts = load_files(pool, &scope).await?;
        let fenv = Env {
            pool,
            registry: &req.ctx.app.flags,
            site_admin_id: Some(shell.site_admin),
            domain_root_account_id: Some(shell.root.id),
            local: req.ctx.app.test_mode,
        };
        let now = req.ctx.clock.now_naive();
        let ids: Vec<i64> = groups.iter().map(|g| g.id).collect();
        let perms: Vec<[bool; 3]> = PolicyFlags::new(&req.ctx.app.flags)
            .settle(&fenv, |f| {
                let p = Policy::new(&facts, f, now);
                let can = |gid: i64, r: &str| {
                    p.file_context_grants(
                        canvas_policy::files_facts::FileContext::Group(gid),
                        Some(UserId(me)),
                        r,
                    )
                };
                ids.iter()
                    .map(|&g| {
                        [
                            can(g, "manage_files_add"),
                            can(g, "manage_files_edit"),
                            can(g, "manage_files_delete"),
                        ]
                    })
                    .collect()
            })
            .await?;
        for (g, [add, edit, delete]) in groups.iter().zip(perms) {
            // `tool_context.usage_rights_required?` for the group's course or account
            let urr = match g.context_type.as_str() {
                "Course" => {
                    let env = canvas_db::page_env_store::course_env(pool, g.context_id)
                        .await?
                        .ok_or(Fallback::NOT_FOUND)?;
                    let chain =
                        canvas_db::page_env_store::account_chain_settings(pool, env.account_id)
                            .await?;
                    course_inherited_bool(
                        env.settings.as_deref(),
                        &chain,
                        "usage_rights_required",
                        false,
                    )
                }
                "Account" => {
                    let chain =
                        canvas_db::page_env_store::account_chain_settings(pool, g.context_id)
                            .await?;
                    crate::page::env_helpers::account_inherited_bool(
                        &chain,
                        "usage_rights_required",
                        false,
                    )
                }
                _ => return Err(Fallback("files#index group context")),
            };
            let (gf, gr) = if files_v2 {
                let (f, r) =
                    root_folder(&req, &shell, "Group", g.id, g.root_account_id.unwrap_or(0))
                        .await?;
                (json!(f.to_string()), json!(r))
            } else {
                (Value::Null, Value::Null)
            };
            contexts.push(json!({
                "asset_string": format!("group_{}", g.id),
                "name": g.name,
                "usage_rights_required": urr,
                "permissions": {"manage_files_add": add, "manage_files_edit": edit, "manage_files_delete": delete},
                "file_menu_tools": [],
                "file_index_menu_tools": [],
                "root_folder_id": gf,
                "root_folder_right": gr,
            }));
        }
    }
    if files_v2 {
        contexts.retain(|c| c["root_folder_right"] == Value::Bool(true));
    }
    let mut env = Map::new();
    // `get_context` makes the current user the context
    env.insert(
        "current_context".into(),
        json!({
            "id": me.to_string(),
            "name": shell.user.name.clone(),
            "type": "User",
            "url": format!("{}/about/{me}", shell.base_url),
        }),
    );
    env.insert("FILES_CONTEXTS".into(), Value::Array(contexts));
    // `@context` is the user: `CONTEXT_TIMEZONE` is `User#time_zone`, when set
    if let Some(z) = shell.user.time_zone.as_deref().and_then(crate::time_parse::known_zone) {
        crate::page::layout::preflight_zone(&z.iana)?;
        env.insert("CONTEXT_TIMEZONE".into(), json!(z.iana));
    }
    env.insert("COURSE_ID".into(), json!(me.to_string()));
    let fenv = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    insert_tutorial_js_env(&mut env, pool, &fenv, &shell, false, false).await?;
    let page = Page {
        title: Some(crate::i18n::t(l, "files.files_page_title", "Files", &[])),
        js_bundles: vec![if files_v2 { "files_v2" } else { "files" }],
        css_bundles: vec!["react_files"],
        env,
        body_classes: vec!["full-width", "padless-content"],
        active_tab: Some("files".into()),
        // the user context's crumb (`add_crumb(@context.short_name, user_url)` -> `/about/:id`)
        crumbs: vec![crate::page::Crumb::link(
            shell.user.short_name().to_string(),
            format!("{}/about/{me}", shell.base_url),
        )],
        context_asset: Some(format!("user_{me}")),
        context_in_env: true,
        // course flags a User context never enables
        extra_features: vec![("canvas_k6_theme", json!(false)), ("lti_asset_processor_course", json!(false))],
        ..Page::default()
    };
    // the layout can still fall back: log once it rendered
    let res = page::render(&req, &shell, page).await?;
    let now = req.ctx.clock.now_naive();
    // `log_asset_access(["files", @context], "files", "other")` for the user context
    canvas_db::groups_collab_store::log_asset_access(
        pool,
        me,
        "User",
        me,
        // `infer_root_account_id`: a user asset in a user context is 0
        0,
        &format!("files:user_{me}"),
        "files",
        "other",
        None,
        // Rails logs no membership here (gate 1: null on a new row)
        None,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    Ok(res)
}
