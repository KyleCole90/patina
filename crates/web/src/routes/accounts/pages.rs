//! HTML pages for `accounts` supported by `crate::page::AccountShell`:
//! - `GET /accounts/{account_id}` & `/accounts/{account_id}/` (`AccountsController#show`)
//! - `GET /accounts/{account_id}/users` (`AccountsController#users`)
//! - `GET /accounts/{account_id}/permissions` (`RoleOverridesController#index`)
//! - `GET /accounts/{account_id}/sub_accounts` (`SubAccountsController#index`)
//! - `GET /accounts/{account_id}/avatars` (`AccountsController#avatars`)
//! - `GET /accounts/{account_id}/admin_tools` (`AccountsController#admin_tools`)
//! - `GET /accounts/{account_id}/calendar_settings` (`AccountsController#account_calendar_settings`)
//! - `GET /accounts/{account_id}/statistics` (`AccountsController#statistics`)

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::accounts_roles_rows as rdb;
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::Fallback;
use crate::page::error_pages::ErrorAt;
use crate::page::{self, AccountShell, Crumb, Owner, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;
use crate::redirect;

pub async fn show(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        course_user_search_page(req, account_id, headers, false)
    })
    .await
}

pub async fn users(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        course_user_search_page(req, account_id, headers, true)
    })
    .await
}

pub async fn permissions(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        permissions_page(req, account_id, headers)
    })
    .await
}

pub async fn sub_accounts(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| sub_accounts_page(req, account_id, headers)).await
}

pub async fn avatars(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| avatars_page(req, account_id, headers)).await
}

pub async fn statistics(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| statistics_page(req, account_id, headers)).await
}

pub async fn sis_import(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    // `respond_to`: the import page polls `format.json` for the current batch
    if rails_wants_json(&req) {
        let xhr = crate::routes::inbox::is_xhr(&req);
        return crate::api::serve(app, req, move |call| async move {
            let res = sis_import_json(call, account_id).await?;
            Ok(crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res))
        })
        .await;
    }
    page::serve(app, req, move |req| sis_import_page(req, account_id, headers)).await
}

pub async fn theme_editor(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| theme_editor_page(req, account_id, headers)).await
}

pub async fn reports_tab(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| reports_tab_page(req, account_id, headers)).await
}

pub async fn admin_tools(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| admin_tools_page(req, account_id, headers)).await
}

pub async fn account_calendar_settings(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| calendar_settings_page(req, account_id, headers)).await
}


async fn admin_tools_page(mut req: Req, account_raw: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let acct_row = match super::page_account(&req, &shell, &account_raw, &headers).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let account_id = acct_row.id;

    const EXTRA_RIGHTS: &[&str] = &[
        "view_statistics",
        "manage_user_logins",
        "view_grade_changes",
        "manage_grades",
        "view_all_grades",
        "view_course_changes",
        "manage_account_settings",
        "undelete_courses",
        "view_notifications",
        "view_bounced_emails",
        "read_messages",
    ];
    let ctx = AccountShell::load_or_site_admin(&req, &shell, account_id, EXTRA_RIGHTS).await?;
    // `can_see_admin_tools_tab?` is false on Site Admin
    if account_id == shell.site_admin
        || !ctx
        .tabs()
        .iter()
        .any(|t| t.id == page::nav::TabId::Builtin(18))
    {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Account", account_id, None)));
    }

    let pool = req.ctx.app.db.default_pool();
    let root_id = acct_row.resolved_root_account_id();

    let env_flags = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let flag_target = Target::account(&env_flags, account_id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let mutation_flag = env_flags
        .feature_enabled(&flag_target, "mutation_audit_log")
        .await
        .map_err(crate::routes::courses::flag_error)?;

    let authentication_logging = ctx.can("view_statistics") || ctx.can("manage_user_logins");
    let grade_change_logging = ctx.can("view_grade_changes");
    let search_as_subaccount = if acct_row.is_root() {
        !(ctx.can("manage_grades") || ctx.can("view_all_grades"))
    } else {
        let scope = GroupScope {
            users: vec![UserId(shell.user.id)],
            accounts: vec![
                AccountId(root_id),
                AccountId(shell.site_admin),
                AccountId(shell.root.id),
            ],
            ..Default::default()
        };
        let facts = load_groups(pool, &scope).await?;
        let mut pf = PolicyFlags::new(&req.ctx.app.flags);
        let me = UserId(shell.user.id);
        let now = req.ctx.clock.now_naive();
        let has_root_grades = pf
            .settle(&env_flags, |flags| {
                let p = Policy::new(&facts, flags, now);
                let r = p.account(AccountId(root_id));
                p.grants(r, Some(me), "manage_grades") || p.grants(r, Some(me), "view_all_grades")
            })
            .await
            .map_err(crate::routes::courses::flag_error)?;
        !has_root_grades
    };
    let course_logging = ctx.can("view_course_changes");
    let mutation_logging = mutation_flag && ctx.can("manage_account_settings");

    let logging: Value = if authentication_logging
        || grade_change_logging
        || course_logging
        || mutation_logging
    {
        json!({
            "authentication": authentication_logging,
            "grade_change": grade_change_logging,
            "grade_change_search_as_subaccount": search_as_subaccount,
            "course": course_logging,
            "mutation": mutation_logging,
        })
    } else {
        Value::Bool(false)
    };

    let admins_can_view_notif =
        canvas_policy::facts::Settings::parse(acct_row.settings.as_deref())
            .truthy("admins_can_view_notifications");
    let user_is_site_admin = shell
        .facts
        .account_users
        .iter()
        .any(|au| au.active && au.user.0 == shell.user.id && au.account.0 == shell.site_admin);
    // `|| Account.site_admin.grants_right?(@current_user, :read_messages)`,
    // which only a site admin membership can grant
    let mut view_messages = admins_can_view_notif && ctx.can("view_notifications");
    if !view_messages && user_is_site_admin {
        let scope = GroupScope {
            users: vec![UserId(shell.user.id)],
            accounts: vec![AccountId(shell.site_admin)],
            ..Default::default()
        };
        let facts = load_groups(pool, &scope).await?;
        let mut pf = PolicyFlags::new(&req.ctx.app.flags);
        let now = req.ctx.clock.now_naive();
        let me = UserId(shell.user.id);
        view_messages = pf
            .settle(&env_flags, |flags| {
                let p = Policy::new(&facts, flags, now);
                p.grants(p.account(AccountId(shell.site_admin)), Some(me), "read_messages")
            })
            .await
            .map_err(crate::routes::courses::flag_error)?;
    }

    let mut env = Map::new();
    env.insert(
        "PERMISSIONS".into(),
        json!({
            "restore_course": ctx.can("undelete_courses"),
            "restore_user": ctx.can("manage_user_logins"),
            "view_messages": view_messages,
            "logging": logging,
        }),
    );
    env.insert(
        "BOUNCED_EMAILS_ADMIN_TOOL".into(),
        json!(ctx.can("view_bounced_emails")),
    );

    let l = shell.locale.as_str();
    let title = crate::i18n::t(
        l,
        "accounts.admin_tools.page_title",
        "Admin Tools for %{account}",
        &[("account", ctx.account.name.as_deref().unwrap_or(""))],
    );
    let h1 = html_esc(&crate::i18n::t(l, "accounts.admin_tools.admin_tools_title", "Admin Tools", &[]));
    let page = ctx.page(Page {
        title: Some(title),
        js_bundles: vec!["account_admin_tools"],
        css_bundles: vec!["account_admin_tools"],
        env,
        crumbs: vec![Crumb::text(crate::i18n::t_inferred(l, "Admin tools", &[]))],
        active_tab: Some("admin_tools".into()),
        instui_topnav: true,
        content: format!("<h1>{h1}</h1>\n\n<div id=\"admin-tools-app\">\n</div>"),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

async fn calendar_settings_page(mut req: Req, account_raw: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let account_id = match super::page_account_id(&req, &shell, &account_raw, &headers).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let ctx =
        AccountShell::load(&req, &shell, account_id, &["manage_account_calendar_visibility"])
            .await?;
    if !ctx.can("manage_account_calendar_visibility") {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Account", account_id, None)));
    }
    // `add_to_visited_tabs("account_calendars")`: persist in `user_preference_values`
    // and mark `users.preferences[:visited_tabs] = :external` (matching `User#set_preference`).
    let pool = req.ctx.app.db.default_pool();
    let prefs_raw = canvas_db::accounts_ext_rows::user_preferences_yaml(pool, shell.user.id).await?;
    let mut prefs_entries: Vec<(canvas_core::yaml::Value, canvas_core::yaml::Value)> =
        match prefs_raw.as_deref().filter(|s| !s.trim().is_empty()) {
            None => Vec::new(),
            Some(s) => match crate::api::raised::yaml(s)?
            {
                canvas_core::yaml::Value::Nil => Vec::new(),
                canvas_core::yaml::Value::Hash(e)
                | canvas_core::yaml::Value::HashWithIndifferentAccess(e) => e,
                _ => return Err(Fallback("non-hash user preferences")),
            },
        };
    let existing_visited_val = prefs_entries.iter().find_map(|(k, v)| match k {
        canvas_core::yaml::Value::Symbol(s) | canvas_core::yaml::Value::Str(s)
            if s == "visited_tabs" =>
        {
            Some(v.clone())
        }
        _ => None,
    });
    let mut visited_tabs: Vec<String> = match existing_visited_val {
        Some(canvas_core::yaml::Value::Symbol(ref s)) if s == "external" => {
            match canvas_db::users_rows::get_pref_value(pool, shell.user.id, "visited_tabs").await?
            {
                Some(raw) if !raw.trim().is_empty() => match canvas_core::yaml::decode(&raw) {
                    Ok(canvas_core::yaml::Value::Array(arr)) => arr
                        .into_iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect(),
                    _ => return Err(Fallback("non-array visited_tabs pref")),
                },
                _ => Vec::new(),
            }
        }
        Some(canvas_core::yaml::Value::Array(ref arr)) => arr
            .iter()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect(),
        None | Some(canvas_core::yaml::Value::Nil) => Vec::new(),
        _ => return Err(Fallback("non-array visited_tabs pref")),
    };
    if !visited_tabs.iter().any(|t| t == "account_calendars") {
        visited_tabs.push("account_calendars".to_string());
        let arr = canvas_core::yaml::Value::Array(
            visited_tabs
                .iter()
                .cloned()
                .map(canvas_core::yaml::Value::Str)
                .collect(),
        );
        let encoded_val = canvas_core::yaml::encode(&arr);
        canvas_db::users_rows::upsert_pref_value(
            pool,
            shell.user.id,
            "visited_tabs",
            &encoded_val,
        )
        .await?;
        let already_ext = matches!(
            existing_visited_val,
            Some(canvas_core::yaml::Value::Symbol(ref s)) if s == "external"
        );
        if !already_ext {
            if let Some((_, v)) = prefs_entries.iter_mut().find(|(k, _)| {
                matches!(
                    k,
                    canvas_core::yaml::Value::Symbol(s) | canvas_core::yaml::Value::Str(s)
                        if s == "visited_tabs"
                )
            }) {
                *v = canvas_core::yaml::Value::Symbol("external".into());
            } else {
                prefs_entries.push((
                    canvas_core::yaml::Value::Symbol("visited_tabs".into()),
                    canvas_core::yaml::Value::Symbol("external".into()),
                ));
            }
            let new_prefs_yaml =
                canvas_core::yaml::encode(&canvas_core::yaml::Value::Hash(prefs_entries));
            canvas_db::users_rows::update_user_preferences(
                pool,
                shell.user.id,
                &new_prefs_yaml,
                req.ctx.clock.now_naive(),
            )
            .await?;
        }
    }

    let mut env = Map::new();
    env.insert("current_user_visited_tabs".into(), json!(visited_tabs));
    let cal_title = crate::i18n::t_inferred(shell.locale.as_str(), "Account Calendars", &[]);
    let page = ctx.page(Page {
        title: Some(cal_title.clone()),
        js_bundles: vec!["account_calendar_settings"],
        css_bundles: vec!["account_calendar_settings"],
        env,
        crumbs: vec![Crumb::text(cal_title)],
        active_tab: Some("account_calendars".into()),
        content: r#"<div id="account-calendar-settings-container"></div>"#.into(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `AccountsController#show` (HTML) and `AccountsController#users` (HTML, without `?term=`)
/// both render `course_user_search` (`render html: "", layout: true`).
async fn course_user_search_page(
    mut req: Req,
    account_raw: String, headers: axum::http::HeaderMap,
    is_users: bool,
) -> Result<Response, Fallback> {
    if is_users && req.params.has("term") {
        return users_term_json(req, account_raw, headers).await;
    }
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let acct_row = match super::page_account(&req, &shell, &account_raw, &headers).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let account_id = acct_row.id;

    const EXTRA_RIGHTS: &[&str] = &[
        "read",
        "read_course_list",
        "read_roster",
        "create_courses",
        "read_sis",
        "become_user",
        "send_messages",
        "manage_user_logins",
        "manage_groups_add",
        "manage_groups_manage",
        "manage_groups_delete",
        "add_student_to_course",
        "add_teacher_to_course",
        "add_ta_to_course",
        "add_designer_to_course",
        "add_observer_to_course",
        "remove_student_from_course",
        "remove_teacher_from_course",
        "remove_ta_from_course",
        "remove_designer_from_course",
        "remove_observer_from_course",
        "allow_course_admin_actions",
        "manage_dsr_requests",
        "temporary_enrollments_add",
        "temporary_enrollments_edit",
        "temporary_enrollments_delete",
    ];
    let ctx = if account_id == shell.site_admin {
        AccountShell::load_or_site_admin(&req, &shell, account_id, EXTRA_RIGHTS).await?
    } else {
        AccountShell::load_any_root(&req, &shell, account_id, EXTRA_RIGHTS).await?
    };
    if !ctx.can("read") {
        return render_unauthorized_html(&req, &shell, ctx).await;
    }
    let can_read_course_list = ctx.can("read_course_list");
    let can_read_roster = ctx.can("read_roster");
    if !can_read_course_list && !can_read_roster {
        if !is_users {
            // `Account#to_param`
            let param = if account_id == shell.site_admin { "site_admin".to_string() } else { account_id.to_string() };
            // `set_no_cache_headers`: the cache buster runs on every HTML response
            let to = format!("{}/accounts/{param}/settings", req.base_url());
            let mut res = crate::routes::lti::ims_services::with_no_store(redirect::found(&to));
            crate::routes::ensure_web_session_cookie(&req.ctx, &headers, req.ctx.request_context.as_ref(), &mut res).await;
            return Ok(res);
        }
        return render_unauthorized_html(&req, &shell, ctx).await;
    }

    let pool = req.ctx.app.db.default_pool();
    let root_id = acct_row.resolved_root_account_id();
    let root_row = if root_id == account_id {
        acct_row.clone()
    } else {
        canvas_db::accounts_rows::find_account(pool, root_id)
            .await?
            .ok_or(Fallback("course_user_search missing root account"))?
    };

    let env_flags = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let root_target = Target::account(&env_flags, root_id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let eval_flag = |flag: &'static str| {
        let env_flags = &env_flags;
        let root_target = &root_target;
        async move {
            env_flags
                .feature_enabled(root_target, flag)
                .await
                .map_err(crate::routes::courses::flag_error)
        }
    };
    let inst_tags_on = eval_flag("institutional_tags").await?;
    let temp_enr_on = eval_flag("temporary_enrollments").await?;
    let dsr_on = eval_flag("enable_dsr_requests").await?;

    // Check root account rights (`manage_user_logins`, `manage_sis`, institutional_tags rights)
    let root_scope = GroupScope {
        users: vec![UserId(shell.user.id)],
        accounts: vec![
            AccountId(root_id),
            AccountId(shell.site_admin),
            AccountId(shell.root.id),
        ],
        ..Default::default()
    };
    let root_facts = load_groups(pool, &root_scope).await?;
    let mut pf = PolicyFlags::new(&req.ctx.app.flags);
    let me = UserId(shell.user.id);
    let now = req.ctx.clock.now_naive();
    let (
        root_manage_user_logins,
        root_manage_sis,
        root_tags_view,
        root_tags_create,
        root_tags_edit,
    ) = pf
        .settle(&env_flags, |flags| {
            let p = Policy::new(&root_facts, flags, now);
            let r = p.account(AccountId(root_id));
            (
                p.grants(r, Some(me), "manage_user_logins"),
                p.grants(r, Some(me), "manage_sis"),
                p.grants(r, Some(me), "manage_institutional_tags_view"),
                p.grants(r, Some(me), "manage_institutional_tags_create"),
                p.grants(r, Some(me), "manage_institutional_tags_edit"),
            )
        })
        .await
        .map_err(crate::routes::courses::flag_error)?;

    let l = shell.locale.as_str();
    let course_roles = course_roles_json_in(pool, root_id, account_id, &ctx, l).await?;

    let first_auth = canvas_db::accounts_ext_rows::first_active_auth_provider_type(pool, root_id)
        .await?;
    let delegated_auth = first_auth.as_deref().is_some_and(|t| t != "canvas");
    let root_settings = canvas_policy::facts::Settings::parse(root_row.settings.as_deref());
    let custom_login_handle: Value = match root_settings.str("login_handle_name").filter(|s| !s.is_empty()) {
        Some(s) => Value::String(s.to_string()),
        None if delegated_auth => Value::String(crate::i18n::t_inferred(l, "Login ID", &[])),
        None => Value::Null,
    };

    let mut js_perms = Map::new();
    js_perms.insert("can_read_course_list".into(), json!(can_read_course_list));
    js_perms.insert("can_read_roster".into(), json!(can_read_roster));
    let can_create_dsr = if req.ctx.app.flags.exists("enable_dsr_requests") {
        json!(dsr_on && ctx.can("manage_dsr_requests"))
    } else {
        Value::Null
    };
    js_perms.insert("can_create_dsr".into(), can_create_dsr);
    js_perms.insert("can_create_courses".into(), json!(ctx.can("create_courses")));
    js_perms.insert("can_create_users".into(), json!(root_manage_user_logins));
    js_perms.insert("can_read_sis".into(), json!(ctx.can("read_sis")));
    js_perms.insert("can_masquerade".into(), json!(ctx.can("become_user")));
    js_perms.insert("can_message_users".into(), json!(ctx.can("send_messages")));
    js_perms.insert("can_edit_users".into(), json!(ctx.can("manage_user_logins")));
    js_perms.insert(
        "can_manage_groups".into(),
        json!(
            ctx.can("manage_groups_add")
                || ctx.can("manage_groups_manage")
                || ctx.can("manage_groups_delete")
        ),
    );
    js_perms.insert(
        "can_create_enrollments".into(),
        json!(
            ctx.can("add_ta_to_course")
                || ctx.can("add_student_to_course")
                || ctx.can("add_teacher_to_course")
                || ctx.can("add_designer_to_course")
                || ctx.can("add_observer_to_course")
        ),
    );
    js_perms.insert(
        "can_allow_course_admin_actions".into(),
        json!(ctx.can("allow_course_admin_actions")),
    );
    js_perms.insert("can_add_ta".into(), json!(ctx.can("add_ta_to_course")));
    js_perms.insert("can_add_student".into(), json!(ctx.can("add_student_to_course")));
    js_perms.insert("can_add_teacher".into(), json!(ctx.can("add_teacher_to_course")));
    js_perms.insert("can_add_designer".into(), json!(ctx.can("add_designer_to_course")));
    js_perms.insert("can_add_observer".into(), json!(ctx.can("add_observer_to_course")));

    if inst_tags_on {
        js_perms.insert("can_view_institutional_tags".into(), json!(root_tags_view));
        js_perms.insert("can_create_institutional_tags".into(), json!(root_tags_create));
        js_perms.insert("can_edit_institutional_tags".into(), json!(root_tags_edit));
    }
    if temp_enr_on {
        let t_add = ctx.can("temporary_enrollments_add");
        let t_edit = ctx.can("temporary_enrollments_edit");
        let t_del = ctx.can("temporary_enrollments_delete");
        js_perms.insert("can_add_temporary_enrollments".into(), json!(t_add));
        js_perms.insert("can_edit_temporary_enrollments".into(), json!(t_edit));
        js_perms.insert("can_delete_temporary_enrollments".into(), json!(t_del));
        js_perms.insert(
            "can_view_temporary_enrollments".into(),
            json!(t_add || t_edit || t_del),
        );
    }

    let mut env = Map::new();
    env.insert("COURSE_ROLES".into(), Value::Array(course_roles));
    env.insert("ROOT_ACCOUNT_NAME".into(), json!(root_row.name));
    env.insert("ROOT_ACCOUNT_ID".into(), json!(root_row.id));
    env.insert("customized_login_handle_name".into(), custom_login_handle);
    env.insert("delegated_authentication".into(), json!(delegated_auth));
    env.insert(
        "SHOW_SIS_ID_IN_NEW_USER_FORM".into(),
        json!(root_row.allow_sis_import.unwrap_or(false) && root_manage_sis),
    );
    env.insert("PERMISSIONS".into(), Value::Object(js_perms));

    let instui = shell.flag(Owner::Root, "instui_nav");
    let crumbs = if instui {
        vec![Crumb::text(crate::i18n::t_inferred(l, if is_users { "People" } else { "Courses" }, &[]))]
    } else {
        vec![Crumb::link("", "?")]
    };
    let title = ctx.account.name.clone().unwrap_or_default();
    let page = ctx.page(Page {
        title: Some(title),
        js_bundles: vec!["account_course_user_search"],
        css_bundles: vec!["addpeople"],
        env,
        crumbs,
        instui_topnav: instui,
        content: String::new(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `RoleOverridesController#index` (`GET /accounts/:account_id/permissions`).
async fn permissions_page(req: Req, account_raw: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let acct_row = match super::page_account(&req, &shell, &account_raw, &headers).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let account_id = acct_row.id;
    let ctx = AccountShell::load_or_site_admin(&req, &shell, account_id, &["manage_role_overrides"]).await?;
    if !ctx.can("manage_role_overrides") {
        return render_unauthorized_html(&req, &shell, ctx).await;
    }

    let pool = req.ctx.app.db.default_pool();
    let penv = super::roles::build_permissions_page_env(
        &req.ctx,
        &req.base_url(),
        &acct_row,
        shell.site_admin,
        shell.user.id,
    )
    .await?;

    let acct_settings = canvas_policy::facts::Settings::parse(acct_row.settings.as_deref());
    let enable_alerts: Value = match acct_settings.get("enable_alerts") {
        None => Value::Null,
        Some(yaml_rust2::Yaml::Boolean(b)) => Value::Bool(*b),
        Some(_) => Value::Bool(acct_settings.truthy("enable_alerts")),
    };

    let mut env = Map::new();
    env.insert("ACCOUNT_ROLES".into(), Value::Array(penv.account_roles));
    env.insert("COURSE_ROLES".into(), Value::Array(penv.course_roles));
    env.insert("ACCOUNT_PERMISSIONS".into(), Value::Array(penv.account_permissions));
    env.insert("COURSE_PERMISSIONS".into(), Value::Array(penv.course_permissions));
    env.insert("ACCOUNT_ENABLE_ALERTS".into(), enable_alerts);
    env.insert("PERMISSION_GROUPS".into(), Value::Object(penv.permission_groups));

    let title = format!("Manage Permissions for {}", ctx.account.name.as_deref().unwrap_or(""));
    let page = ctx.page(Page {
        title: Some(title),
        js_bundles: vec!["permissions"],
        css_bundles: vec!["permissions"],
        body_classes: vec!["full-width"],
        env,
        crumbs: vec![Crumb::text("Permissions")],
        active_tab: Some("permissions".into()),
        instui_topnav: true,
        content: format!(
            r#"<div id="permissions_root" data-is-site-admin="{}"></div>"#,
            penv.is_site_admin
        ),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `AccountsController#users` with `?term=`: the account's users matching
/// `term` (`users_name_like`), 30 a page (`paginate`), as `{label, id}`.
async fn users_term_json(req: Req, account_raw: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    use crate::api::params::Param;
    let shell = Shell::load(&req).await?;
    let acct = match super::page_account(&req, &shell, &account_raw, &headers).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let ctx = AccountShell::load(&req, &shell, acct.id, &["read_roster"]).await?;
    if !ctx.can("read_roster") {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Account", acct.id, None)));
    }
    // `name.strip.empty?` is `none`
    let term = match req.params.value("term") {
        Some(Param::Str(t)) => t.clone(),
        Some(other) => return Err(Fallback::no_method_on("strip", other)),
        None => String::new(),
    };
    // Folio: `page.to_i`, 30 a page, out of `1..=total_pages` is `InvalidPage`
    let page = match req.params.value("page") {
        None | Some(Param::Null) => 1,
        Some(Param::Str(p) | Param::Num(p)) => crate::api::paginate::ruby_to_i(p),
        Some(other) => return Err(Fallback::no_method_on("to_i", other)),
    };
    const PER_PAGE: i64 = 30;
    let pool = req.ctx.app.db.default_pool();
    let (count, rows) = if term.trim().is_empty() || page < 1 {
        (0, Vec::new())
    } else {
        let pattern = canvas_db::sis_jobs_rows::wildcard_pattern(&term, false, false);
        canvas_db::accounts_ext_rows::users_name_like_page(pool, acct.id, &pattern, PER_PAGE, (page - 1) * PER_PAGE).await?
    };
    let total_pages = ((count + PER_PAGE - 1) / PER_PAGE).max(1);
    if page < 1 || page > total_pages {
        crate::after_write::note_error_at(ErrorAt::new("Account", acct.id, None));
        return Err(Fallback::INVALID_PAGE);
    }
    let body: Vec<Value> = rows.into_iter().map(|(id, name)| json!({ "label": name, "id": id })).collect();
    let mut res = crate::api::json::Encoding::from_headers(&headers).render(axum::http::StatusCode::OK, Value::Array(body));
    // `cancel_cache_buster` and `expires_in 30.minutes`
    res.headers_mut().insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("max-age=1800, private"));
    Ok(res)
}

/// `SubAccountsController#index` (`GET /accounts/:account_id/sub_accounts`).
async fn sub_accounts_page(mut req: Req, account_raw: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    use crate::api::params::Param;
    // `get_context`'s `params.dig(:account, :event)`, before `@context`
    if let Err(e) = super::account_param_dig(&req.params) {
        crate::after_write::note_no_context();
        return Err(e);
    }
    // `@query = (params[:account] && params[:account][:name]) || params[:term]`
    let name = match req.params.value("account") {
        Some(Param::Hash(h)) => h.get("name").filter(|v| !matches!(v, Param::Null)),
        _ => None,
    };
    let query = match name.or_else(|| req.params.value("term").filter(|v| !matches!(v, Param::Null))) {
        None => None,
        Some(Param::Str(q)) => Some(q.clone()),
        Some(_) => return Err(Fallback("sub_accounts#index non-string query")),
    };
    // `respond_to` answers JSON only for a search
    let json_request = req.path.ends_with(".json")
        || (!req.html_format
            && headers.get("accept").and_then(|v| v.to_str().ok()).is_some_and(|a| a.starts_with("application/json")));
    if (!req.html_format || req.path.ends_with(".json")) && !(json_request && query.is_some()) {
        return Err(Fallback("non-HTML format"));
    }
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let account_id = match super::page_account_id(&req, &shell, &account_raw, &headers).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    // a term search accepts `:manage_courses_admin` instead (the course
    // settings page queries sub-accounts)
    let right = if req.params.has("term") { "manage_courses_admin" } else { "manage_account_settings" };
    let ctx = AccountShell::load_or_site_admin(&req, &shell, account_id, &[right]).await?;
    if !ctx.can(right) {
        if query.is_some() {
            // `index` renders the 401, then renders its search again
            return Err(Fallback("sub_accounts#index unauthorized search"));
        }
        return Err(Fallback::unauthorized_at(ErrorAt::new("Account", account_id, None)));
    }
    if let Some(query) = query {
        let pool = req.ctx.app.db.default_pool();
        let pattern = canvas_db::sis_jobs_rows::wildcard_pattern(&query, false, false);
        let mut accounts = canvas_db::accounts_ext_rows::all_accounts_name_like(pool, account_id, &pattern, 100).await?;
        let own = ctx.account.name.clone().unwrap_or_default();
        if super::param_to_bool(req.params.value("include_self"))? && own.to_lowercase().contains(&query.to_lowercase()) {
            accounts.push((account_id, own));
        }
        let mut keyed = Vec::with_capacity(accounts.len());
        for (id, name) in accounts {
            let key = canvas_core::icu_collation::collation_key(&name).ok_or(Fallback("sub_accounts#index collation key"))?;
            keyed.push((key, id, name));
        }
        keyed.sort_by(|a, b| a.0.cmp(&b.0));
        let base = req.base_url();
        if !json_request {
            if let [(_, id, _)] = keyed.as_slice() {
                let res = super::super::modules::redirect_302(&format!("{base}/accounts/{id}"), true)?;
                let host = super::super::modules::default_host(&req.ctx).unwrap_or_default();
                return Ok(page::frame_ancestors(res, &host));
            }
        } else {
            let body: Vec<Value> = keyed
                .into_iter()
                .map(|(_, id, name)| json!({ "label": name, "url": format!("{base}/accounts/{id}"), "id": id }))
                .collect();
            let mut res = crate::api::json::Encoding::from_headers(&headers).render(axum::http::StatusCode::OK, Value::Array(body));
            // `cache_buster` (`set_no_cache_headers`)
            let h = res.headers_mut();
            h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
            h.insert(axum::http::header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
            return Ok(res);
        }
    }
    let l = shell.locale.as_str();
    let title = crate::i18n::t(l, "sub_accounts.index.titles.sub_accounts", "Sub-Accounts", &[]);
    let crumb = crate::i18n::t(l, "sub_accounts.titles.sub_accounts", "Sub-Accounts", &[]);
    let page = ctx.page(Page {
        title: Some(title),
        crumbs: vec![Crumb::text(crumb)],
        active_tab: Some("sub_accounts".into()),
        instui_topnav: true,
        js_env_from_view: true,
        content: r#"<div id="sub_account_mount">"#.into(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

fn html_esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn fmt_avatar_count(n: i64) -> String {
    if n > 99 { "99+".into() } else { n.to_string() }
}

fn fmt_avatar_link_label_in(locale: &str, key: &str, base: &str, count: i64) -> String {
    if count == 0 {
        crate::i18n::t(locale, &format!("accounts.avatars.{key}.zero"), base, &[])
    } else if count > 99 {
        crate::i18n::t(
            locale,
            &format!("accounts.avatars.{key}.other"),
            &format!("{base} %{{count}}"),
            &[("count", "99+")],
        )
    } else {
        crate::i18n::t_count(
            locale,
            &format!("accounts.avatars.{key}"),
            &format!("{base} %{{count}}"),
            &format!("{base} %{{count}}"),
            count,
            &[],
        )
    }
}

/// `AccountsController#avatars` (`GET /accounts/:account_id/avatars`).
async fn avatars_page(mut req: Req, account_raw: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let account_id = match super::page_account_id(&req, &shell, &account_raw, &headers).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let ctx = AccountShell::load_or_site_admin(&req, &shell, account_id, &["allow_course_admin_actions"]).await?;
    if !ctx.can("allow_course_admin_actions") {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Account", account_id, None)));
    }

    let pool = req.ctx.app.db.default_pool();
    let counts = canvas_db::accounts_ext_rows::account_avatar_counts(pool, account_id).await?;
    let avatar_setting = shell.root_settings.str("avatars").unwrap_or("enabled");
    let avatar_state = match req.params.get("avatar_state") {
        Some(s) if !s.is_empty() => s.to_string(),
        _ if avatar_setting == "enabled_pending" => "submitted".to_string(),
        _ => "reported".to_string(),
    };
    let page_num = req
        .params
        .get("page")
        .map_or(1_i64, crate::api::paginate::ruby_to_i);
    if page_num != 1 {
        return Err(Fallback("avatars paginated page > 1"));
    }
    let per_page = req
        .params
        .get("per_page")
        .map_or(10_i64, crate::api::paginate::ruby_to_i)
        .clamp(1, 100);
    let users = canvas_db::accounts_ext_rows::list_account_avatar_users(
        pool,
        account_id,
        &avatar_state,
        per_page + 1,
        0,
    )
    .await?;
    if users.len() as i64 > per_page {
        return Err(Fallback("avatars multi-page will_paginate"));
    }

    let base_url = req.base_url();
    let avatars_service_on = {
        let mut on = false;
        if let Some(raw) = shell.root.allowed_services.as_deref() {
            for item in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                if item == "-avatars" || item == "none" {
                    on = false;
                } else if item == "+avatars" || item == "avatars" {
                    on = true;
                }
            }
        }
        on
    };

    let l = shell.locale.as_str();
    let dir_right = crate::i18n::direction(l, "right");
    let h1 = html_esc(&crate::i18n::t(l, "accounts.avatars.title", "Profile Pictures", &[]));
    let show_lbl = html_esc(&crate::i18n::before_label(
        l,
        &crate::i18n::t(l, "accounts.avatars.labels.show", "Show", &[]),
    ));
    let mut content = String::with_capacity(2048);
    content.push_str(&format!(
        r#"<style>
.views .selected {{
  font-weight: bold;
  font-size: 1.1em;
}}
#avatars {{
  width: 100%;
  border-collapse: collapse;
  margin-top: 10px;
}}
#avatars tr .avatar_state {{
  width: 50px;
}}
#avatars td {{
  border-bottom: 1px dotted #ddd;
  padding: 2px 0;
}}
#avatars td.link_holder {{
  text-align: {dir_right};
}}
</style>

<h1>{h1}</h1>
<div class="views">
  <span style="padding-{dir_right}: 10px; font-weight: bold;">{show_lbl} </span>
"#
    ));
    let sel = |s: &str| if avatar_state == s { "selected" } else { "" };
    content.push_str(&format!(
        r#"  <a href="?avatar_state=submitted" id="submitted_profile"  class="{}">{}</a> |
  <a href="?avatar_state=reported" id="reported_profile"class="{}">{}</a> |
  <a href="?avatar_state=re_reported" id="re_reported_profile" class="{}">{}</a> |
  <a href="?avatar_state=any" id="any_profile" class="{}">{}</a>
</div>
"#,
        sel("submitted"),
        html_esc(&fmt_avatar_link_label_in(l, "submitted_link", "Submitted", counts.submitted)),
        sel("reported"),
        html_esc(&fmt_avatar_link_label_in(l, "reported_link", "Reported", counts.reported)),
        sel("re_reported"),
        html_esc(&fmt_avatar_link_label_in(l, "re_reported_link", "Approved, Re-Reported", counts.re_reported)),
        sel("any"),
        html_esc(&fmt_avatar_link_label_in(l, "all_link", "All", counts.all)),
    ));
    if users.is_empty() {
        let no_pics = html_esc(&crate::i18n::t(
            l,
            "accounts.avatars.no_avatars_message",
            "No Profile Pics to Show",
            &[],
        ));
        content.push_str(&format!("\n  <h2 style=\"padding-top: 20px;\">{no_pics}</h2>\n"));
    }
    let approve_lbl = html_esc(&crate::i18n::t(l, "accounts.avatars.approve_link", "approve", &[]));
    let lock_lbl = html_esc(&crate::i18n::t(l, "accounts.avatars.lock_link", "lock", &[]));
    let unlock_lbl = html_esc(&crate::i18n::t(l, "accounts.avatars.unlock_link", "unlock", &[]));
    let delete_lbl = html_esc(&crate::i18n::t(l, "accounts.avatars.delete_link", "delete", &[]));
    let saving_lbl = html_esc(&crate::i18n::t(l, "accounts.avatars.saving", "Saving...", &[]));
    content.push_str("<table id=\"avatars\">\n");
    for u in &users {
        let st = u.avatar_state.as_deref().unwrap_or("");
        let display_name = u.short_name.as_deref().or(u.name.as_deref()).unwrap_or("");
        let name = u.name.as_deref().unwrap_or("");
        let email = u.email.as_deref().unwrap_or("");
        let approvable = matches!(st, "submitted" | "reported" | "re_reported");
        let is_locked = st == "locked";

        let avatar_html = if avatars_service_on {
            let av_url = if avatar_setting == "disabled" {
                format!("{base_url}/images/messages/avatar-50.png")
            } else if avatar_setting == "enabled"
                || avatar_setting == "sis_only"
                || (avatar_setting == "enabled_pending" && st == "approved")
            {
                match u.avatar_image_url.as_deref() {
                    Some(img) if img.starts_with("http://") || img.starts_with("https://") => {
                        img.to_string()
                    }
                    Some(img) if !img.is_empty() => format!("{base_url}{img}"),
                    _ => format!("{base_url}/images/messages/avatar-50.png"),
                }
            } else {
                format!("{base_url}/images/messages/avatar-50.png")
            };
            format!(
                r#"<span class="fs-exclude avatar " style="background-image: url({})"><span class="screenreader-only">{}</span></span>"#,
                html_esc(&av_url),
                html_esc(display_name)
            )
        } else {
            String::new()
        };

        let icon_html = match st {
            "reported" => format!(
                r#"<span class="screenreader-only">{}</span><i class="icon-warning" aria-hidden="true"></i>"#,
                html_esc(&crate::i18n::t_inferred(l, "Reported", &[]))
            ),
            "re_reported" => format!(
                r#"<span class="screenreader-only">{}</span><i class="icon-warning" aria-hidden="true"></i>"#,
                html_esc(&crate::i18n::t_inferred(l, "Re-Reported", &[]))
            ),
            "locked" => format!(
                r#"<span class="screenreader-only">{}</span><i class="icon-lock" aria-hidden="true"></i>"#,
                html_esc(&crate::i18n::t_inferred(l, "Locked", &[]))
            ),
            "approved" => format!(
                r#"<span class="screenreader-only">{}</span><i class="icon-check" aria-hidden="true"></i>"#,
                html_esc(&crate::i18n::t_inferred(l, "Approved", &[]))
            ),
            _ => String::new(),
        };

        let hide_approve = if approvable { "" } else { "display: none;" };
        let hide_lock = if is_locked { "display: none;" } else { "" };
        let hide_unlock = if is_locked { "" } else { "display: none;" };

        content.push_str(&format!(
            r##"  <tr class="{st}">
    <td style="width: 54px;">
      {avatar_html}
    </td>
    <td class="avatar_state">
      {icon_html}
    </td>
    <td>
      <div class="name"><a href="{base_url}/users/{uid}">{name}</a></div>
      <div class="email">{email}</div>
    </td>
    <td class="link_holder">
      <div class="links">
        <a href="#" class="update_avatar_link approve_avatar_link" data-state="approved" style="{hide_approve}">{approve_lbl}</a>
        <a href="#" class="update_avatar_link lock_avatar_link" data-state="locked" style="{hide_lock}">{lock_lbl}</a>
        <a href="#" class="update_avatar_link unlock_avatar_link" data-state="approved" style="{hide_unlock}">{unlock_lbl}</a>
        <a href="#" class="update_avatar_link reject_avatar_link" data-state="none">{delete_lbl}</a>
        <div style="display: none;">
          <a href="{base_url}/images/users/{uid}" class="user_avatar_url">&nbsp;</a>
        </div>
      </div>
      <div class="progress" style="visibility: hidden;">
        {saving_lbl}
      </div>
    </td>
  </tr>
"##,
            st = html_esc(st),
            uid = u.id,
            name = html_esc(name),
            email = html_esc(email),
        ));
    }
    content.push_str("</table>\n");

    let page_title = crate::i18n::t(l, "accounts.avatars.page_title", "Profile Pictures", &[]);
    let page = ctx.page(Page {
        title: Some(page_title.clone()),
        js_bundles: vec!["manage_avatars"],
        crumbs: vec![Crumb::text(page_title)],
        js_env_from_view: true,
        content,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `AccountsController#statistics` (`accounts/statistics.html.erb`).
async fn statistics_page(mut req: Req, account_raw: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    use canvas_db::accounts_ext_rows as xdb;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let account_id = match super::page_account_id(&req, &shell, &account_raw, &headers).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let ctx = AccountShell::load_or_site_admin(&req, &shell, account_id, &["view_statistics", "read_course_list", "read_roster"])
        .await?;
    if !ctx.can("view_statistics") {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Account", account_id, None)));
    }
    let pool = req.ctx.app.db.default_pool();
    if xdb::account_has_detailed_snapshot(pool, account_id).await? {
        return Err(Fallback("statistics counts_report snapshot"));
    }
    let l = shell.locale.as_str();
    let now = chrono::Utc::now().naive_utc();
    let none_text = html_esc(&crate::i18n::t(l, "accounts.statistics.none_message", "None to show", &[]));
    let none_li = format!("\n    <li>{none_text}</li>\n");
    let h1 = html_esc(&crate::i18n::t(l, "accounts.statistics.page_header_title", "Account Statistics", &[]));
    let mut c = format!("\n<h1>{h1}</h1>\n\n");
    if ctx.can("read_course_list") {
        let is_root = ctx.account.root_account_id.filter(|&r| r != 0).is_none();
        let mut lists = Vec::new();
        for kind in ["created", "started", "ended"] {
            let rows = xdb::account_recent_courses(pool, account_id, is_root, kind, now).await?;
            // ties in the ORDER BY column leave Rails' order to the planner
            let key = |r: &xdb::StatsCourseRow| if kind == "created" { Some(r.created_at) } else { r.start_at };
            if rows.windows(2).any(|w| key(&w[0]) == key(&w[1])) {
                return Err(Fallback("statistics course order ties"));
            }
            if kind == "created" && rows.iter().any(|r| r.teacher_count > 0) {
                return Err(Fallback("statistics created course teacher"));
            }
            lists.push(rows);
        }
        let titles = [
            (
                crate::i18n::t(l, "accounts.statistics.recently_created_courses_title", "Recently Created Courses", &[]),
                "recently_created_item_list",
            ),
            (
                crate::i18n::t(l, "accounts.statistics.recently_started_courses_title", "Recently Started Courses", &[]),
                "recently_started_item_list",
            ),
            (
                crate::i18n::t(l, "accounts.statistics.recently_ended_courses_title", "Recently Ended Courses", &[]),
                "recently_ended_item_list",
            ),
        ];
        for (i, rows) in lists.iter().enumerate() {
            let (title, id) = &titles[i];
            if i > 0 {
                c.push_str("\n\n");
            }
            c.push_str(&format!("<h2>{}</h2>\n<ul id=\"{id}\" class=\"item_list\">\n", html_esc(title)));
            for r in rows {
                let sub = match i {
                    // the erb if/else leaves whitespace around this one
                    0 => {
                        let at = crate::i18n::datetime_string_event(l, r.created_at, now);
                        format!("\n          {}\n        ", crate::i18n::t(l, "accounts.statistics.created_at", "created %{at}", &[("at", &at)]))
                    }
                    1 => {
                        let at = r.start_at.map(|d| crate::i18n::datetime_string_event(l, d, now)).unwrap_or_default();
                        crate::i18n::t(l, "accounts.statistics.started_at", "started %{at}", &[("at", &at)])
                    }
                    _ => {
                        let at = r.conclude_at.map(|d| crate::i18n::datetime_string_event(l, d, now)).unwrap_or_default();
                        crate::i18n::t(l, "accounts.statistics.concluded_at", "concluded %{at}", &[("at", &at)])
                    }
                };
                c.push_str(&format!(
                    "    <li>\n      <a href=\"/courses/{}\" class=\"header\">{}</a>\n      <div class=\"sub_header\">{}</div>\n    </li>\n",
                    r.id,
                    html_esc(r.name.as_deref().unwrap_or("")),
                    html_esc(&sub)
                ));
            }
            if rows.is_empty() {
                c.push_str(&none_li);
            }
            c.push_str("</ul>\n");
        }
    }
    if ctx.can("read_roster") {
        let rows = xdb::account_recent_logins(pool, account_id, now).await?;
        let mut seen = std::collections::HashSet::new();
        if rows.iter().any(|r| !seen.insert(r.id)) || rows.len() > 25 {
            return Err(Fallback("statistics users with several logins"));
        }
        if rows.windows(2).any(|w| w[0].current_login_at == w[1].current_login_at) {
            return Err(Fallback("statistics login order ties"));
        }
        let logins_h = html_esc(&crate::i18n::t(
            l,
            "accounts.statistics.recently_logged_in_users_title",
            "Recently Logged-In Users",
            &[],
        ));
        c.push_str(&format!("\n<h2>{logins_h}</h2>\n<ul id=\"recently_logged_in_item_list\" class=\"item_list\">\n"));
        for r in &rows {
            let at_dt = r.last_login_at.map_or(r.current_login_at, |la| la.max(r.current_login_at));
            let at = crate::i18n::datetime_string_event(l, at_dt, now);
            let sub = crate::i18n::t(l, "accounts.statistics.last_logged_in_at", "last logged in %{at}", &[("at", &at)]);
            c.push_str(&format!(
                "    <li>\n      <a href=\"/users/{}\" class=\"header\">{}</a>\n      <div class=\"sub_header\">{}</div>\n    </li>\n",
                r.id,
                html_esc(r.name.as_deref().unwrap_or("")),
                html_esc(&sub)
            ));
        }
        if rows.is_empty() {
            c.push_str(&none_li);
        }
        c.push_str("</ul>\n");
    }
    c.push_str("<div id=\"over-time-modal\"></div>\n\n<script type=\"text/javascript\" src=\"//www.google.com/jsapi\"></script>\n<script> google.load('visualization', '1', {'packages':['annotatedtimeline']}); </script>\n");
    let name = ctx.account.name.clone().unwrap_or_default();
    let page = ctx.page(Page {
        title: Some(crate::i18n::t(l, "accounts.statistics.page_title", "Statistics for %{account}", &[("account", &name)])),
        crumbs: vec![Crumb::text(crate::i18n::t(l, "accounts.crumb_statistics", "Statistics", &[]))],
        active_tab: Some("statistics".into()),
        instui_topnav: true,
        js_env_from_view: true,
        css_bundles: vec!["statistics"],
        content: c,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `Role.course_role_data_for_account(account, current_user)` for `COURSE_ROLES`;
/// `ctx` must have the `add_*_to_course` and `remove_*_from_course` rights loaded.
pub(crate) async fn course_roles_json(
    pool: &canvas_db::PgPool,
    root_id: i64,
    account_id: i64,
    ctx: &AccountShell,
) -> Result<Vec<Value>, Fallback> {
    course_roles_json_in(pool, root_id, account_id, ctx, "en").await
}

pub(crate) async fn course_roles_json_in(
    pool: &canvas_db::PgPool,
    root_id: i64,
    account_id: i64,
    ctx: &AccountShell,
    locale: &str,
) -> Result<Vec<Value>, Fallback> {
    let built_in = rdb::built_in_roles(pool, root_id).await?;
    let chain = canvas_db::accounts_rows::account_chain(pool, account_id).await?;
    let chain_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let custom_roles = rdb::custom_roles_in_accounts(pool, &chain_ids, &["active"]).await?;

    let role_defs: &[(&str, &str, &str, &str, &str, bool, bool)] = &[
        (
            "StudentEnrollment",
            "roles.student",
            "Student",
            "roles.students",
            "Students",
            ctx.can("add_student_to_course"),
            ctx.can("remove_student_from_course"),
        ),
        (
            "TeacherEnrollment",
            "roles.teacher",
            "Teacher",
            "roles.teachers",
            "Teachers",
            ctx.can("add_teacher_to_course"),
            ctx.can("remove_teacher_from_course"),
        ),
        (
            "TaEnrollment",
            "roles.ta",
            "TA",
            "roles.tas",
            "TAs",
            ctx.can("add_ta_to_course"),
            ctx.can("remove_ta_from_course"),
        ),
        (
            "DesignerEnrollment",
            "roles.designer",
            "Designer",
            "roles.designers",
            "Designers",
            ctx.can("add_designer_to_course"),
            ctx.can("remove_designer_from_course"),
        ),
        (
            "ObserverEnrollment",
            "roles.observer",
            "Observer",
            "roles.observers",
            "Observers",
            ctx.can("add_observer_to_course"),
            ctx.can("remove_observer_from_course"),
        ),
    ];

    let mut course_roles = Vec::new();
    for &(base_name, label_k, label_d, plural_k, plural_d, addable, deleteable) in role_defs {
        let Some(bi) = built_in.iter().find(|r| r.name == base_name) else {
            return Err(Fallback("missing built-in course role"));
        };
        let label = crate::i18n::t(locale, label_k, label_d, &[]);
        let plural = crate::i18n::t(locale, plural_k, plural_d, &[]);
        course_roles.push(json!({
            "base_role_name": base_name,
            "name": base_name,
            "label": label,
            "plural_label": plural,
            "id": bi.id,
            "addable_by_user": addable,
            "deleteable_by_user": deleteable,
        }));
        for cr in custom_roles.iter().filter(|r| r.base_role_type == base_name) {
            course_roles.push(json!({
                "id": cr.id,
                "base_role_name": cr.base_role_type,
                "name": cr.name,
                "label": cr.name,
                "asset_string": format!("role_{}", cr.id),
                "workflow_state": cr.workflow_state,
                "addable_by_user": addable,
                "deleteable_by_user": deleteable,
            }));
        }
    }
    Ok(course_roles)
}

/// `brand_configs#new` (`GET /accounts/:id/theme_editor`), on the bare layout.
/// `Shell::load` keeps any stored brand config (and so any parent's or a
/// session's) on Rails, so the schema is the stock one.
async fn theme_editor_page(req: Req, account_raw: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let account = match super::page_account(&req, &shell, &account_raw, &headers).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let account_id = account.id;
    let ctx = AccountShell::load_or_site_admin(&req, &shell, account_id, &["manage_account_settings"]).await?;
    if !ctx.can("manage_account_settings") {
        return Err(Fallback::unauthorized_at(ErrorAt { page_no_cache: true, ..ErrorAt::new("Account", account_id, None) }));
    }
    let pool = req.ctx.app.db.default_pool();
    let root_id = account.resolved_root_account_id();
    if !super::brand_configs::branding_allowed(pool, &account).await? {
        return super::brand_configs::branding_refused(&req.ctx, &req.base_url(), account_id, &shell.locale);
    }
    let root_settings = if root_id == account_id {
        canvas_policy::facts::Settings::parse(account.settings.as_deref())
    } else {
        // the root `branding_allowed` just read
        let root = canvas_db::accounts_rows::find_account(pool, root_id).await?.ok_or(Fallback::NOT_FOUND)?;
        canvas_policy::facts::Settings::parse(root.settings.as_deref())
    };
    // `default_schema` reads the parent's config
    super::brand_configs::no_parent_config(pool, account_id).await?;
    if shell.k12() {
        return Err(Fallback("theme_editor k12 base config"));
    }
    // `active_brand_config(ignore_parents: true) || BrandConfig.new`
    let session = req.ctx.session.as_ref();
    let session_brand = session.and_then(|s| s.brand_config.clone());
    let high_contrast = shell.flag(page::Owner::User, "high_contrast");
    let active_md5 = match &session_brand {
        _ if high_contrast => None,
        Some(md5) => md5.clone(),
        None => account.brand_config_md5.clone(),
    };
    let active = match &active_md5 {
        Some(md5) => match canvas_db::brand_configs_rows::config_json(pool, md5).await? {
            Some(raw) => Some(super::brand_configs::config_json(&raw)?),
            None => None,
        },
        None => None,
    };
    let fenv = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let root_target = Target::account(&fenv, shell.root.id).await.map_err(crate::api::raised::db_err)?;
    // `Login::LoginBrandConfigFilter` with the new login UI keeps other groups
    if fenv
        .feature_enabled(&root_target, "login_registration_ui_identity")
        .await
        .map_err(crate::routes::courses::flag_error)?
    {
        return Err(Fallback("theme_editor new login UI schema"));
    }
    // `Account#allow_global_includes?`
    let global_includes = root_settings.truthy("global_includes")
        && (root_id == account_id || root_settings.truthy("sub_account_includes"));
    let mut env = Map::new();
    env.insert(
        "brandConfig".into(),
        active.unwrap_or_else(|| {
            json!({
                "md5": null, "variables": {}, "share": false, "name": null, "created_at": null,
                "js_overrides": null, "css_overrides": null, "mobile_js_overrides": null,
                "mobile_css_overrides": null, "parent_md5": null,
            })
        }),
    );
    env.insert("isDefaultConfig".into(), json!(session.is_some_and(|s| s.brand_config_default)));
    env.insert("hasUnsavedChanges".into(), json!(session_brand.is_some()));
    env.insert("variableSchema".into(), theme_editor_schema().clone());
    env.insert("allowGlobalIncludes".into(), json!(global_includes));
    env.insert("account_id".into(), json!(account_id.to_string()));
    let page = Page {
        title: Some(format!("Theme Editor: {}", account.name.as_deref().unwrap_or(""))),
        css_bundles: vec!["common", "theme_editor"],
        js_bundles: vec!["theme_editor"],
        active_tab: Some("brand_configs".into()),
        env,
        bare: true,
        ..Page::default()
    };
    page::render(&req, &shell, ctx.page(page)).await
}

/// `default_schema` for an account with no parent brand config, filtered by
/// `Login::LoginBrandConfigFilter` without the new login UI (en), dumped
/// from Rails' `ENV.variableSchema`.
fn theme_editor_schema() -> &'static Value {
    static SCHEMA: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    SCHEMA.get_or_init(|| serde_json::from_str(include_str!("theme_editor_schema.json")).expect("theme_editor_schema.json"))
}

/// `accounts#reports_tab` (`render layout: false`): the account_reports
/// plugin's reports with their description and parameter partials, dumped
/// from Rails, with the root's terms in each term select. Report
/// history, plugin report settings and institutional tags stay in Rails.
async fn reports_tab_page(req: Req, account_raw: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let account = match super::page_account(&req, &shell, &account_raw, &headers).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let account_id = account.id;
    let ctx = AccountShell::load_or_site_admin(&req, &shell, account_id, &["read_reports"]).await?;
    if !ctx.can("read_reports") {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Account", account_id, None)));
    }
    let pool = req.ctx.app.db.default_pool();
    let root_id = account.resolved_root_account_id();
    if canvas_db::outcomes_rubrics_rows::plugin_settings_by_name(pool, "account_reports").await?.is_some() {
        return Err(Fallback("reports_tab plugin report settings"));
    }
    let terms = canvas_db::accounts_ext_rows::term_select(pool, root_id, req.ctx.clock.now_naive()).await?;
    if terms.default.is_none() {
        // `default_enrollment_term` would create it
        return Err(Fallback("reports_tab without a default term"));
    }
    let history = if canvas_db::accounts_ext_rows::has_account_reports(pool, account_id).await? {
        Some(report_history(&req, &shell, account_id).await?)
    } else {
        None
    };
    let fenv = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let flag = |id: i64, name: &'static str| {
        let fenv = &fenv;
        async move {
            let t = Target::account(fenv, id).await.map_err(crate::api::raised::db_err)?;
            fenv.feature_enabled(&t, name).await.map_err(crate::routes::courses::flag_error)
        }
    };
    if flag(root_id, "institutional_tags").await? {
        return Err(Fallback("reports_tab institutional tags"));
    }
    // `Account#to_param`
    let param = if account_id == shell.site_admin { "site_admin".to_string() } else { account_id.to_string() };
    let alert = if flag(account_id, "new_account_reports_ui").await? {
        format!(
            "  <div class=\"alert alert-info\" style=\"margin-bottom: 1em;\">\n    <i class=\"icon-info\"></i>\n    Our new Reports page adds dynamic report progress and history.\n    <a href=\"/accounts/{param}/reports\">Go to the new Reports page</a>\n  </div>\n",
        )
    } else {
        String::new()
    };
    let mut html = include_str!("reports_tab.html").to_string();
    if let Some(rows) = history {
        html = apply_report_history(html, &rows);
    }
    let html = fill_terms(&html.replace("%%ALERT%%", &alert).replace("%%ACCOUNT%%", &param), &terms);
    // `set_no_cache_headers`: `render layout: false` keeps the cache buster
    let res = crate::routes::lti::ims_services::with_no_store(axum::response::IntoResponse::into_response(
        axum::response::Html(html),
    ));
    Ok(page::frame_ancestors(res, &shell.default_host))
}

/// The captured partials' term selects (`shared/_enrollment_term_select`)
/// with the root's terms.
pub(super) fn fill_terms(html: &str, terms: &canvas_db::accounts_ext_rows::TermSelect) -> String {
    html.replace("    <option value=\"%%TERM%%\" >Default Term</option>\n", &term_options(terms))
}

/// `shared/_enrollment_term_select`'s options after "All Terms", none selected.
fn term_options(terms: &canvas_db::accounts_ext_rows::TermSelect) -> String {
    use crate::redirect::html_escape;
    let option = |indent: &str, (id, name): &(i64, String)| format!("{indent}<option value=\"{id}\" >{}</option>\n", html_escape(name));
    let mut out = terms.default.as_ref().map(|t| option("    ", t)).unwrap_or_default();
    for (label, list) in [("Active Terms", &terms.active), ("Future Terms", &terms.future), ("Past Terms", &terms.past)] {
        if !list.is_empty() {
            out.push_str(&format!("    <optgroup label=\"{label}\">\n"));
            for t in list {
                out.push_str(&option("        ", t));
            }
            out.push_str("    </optgroup>\n");
        }
    }
    out
}

/// One report row's `@last_complete_reports` / `@last_reports` state.
struct ReportHistory {
    report: String,
    /// The "Last Run" cell's inner lines, for a completed report.
    last_run: Option<String>,
    in_progress: bool,
}

const REPORT_ROW_NEVER: &str = "      <td class=\"last-run reports\">\n          Never\n      </td>";

/// The report types `reports_tab.html` lists, in its order.
fn report_tab_types() -> Vec<String> {
    include_str!("reports_tab.html")
        .match_indices("    <tr id=\"")
        .filter_map(|(i, _)| {
            let rest = &include_str!("reports_tab.html")[i + 12..];
            rest.split_once('"').map(|(id, _)| id.to_string())
        })
        .collect()
}

/// The reports_tab "Last Run" cells and running state: `datetime_string`
/// of the last complete report, its `extra_text`, and a download link.
async fn report_history(req: &Req, shell: &Shell, account_id: i64) -> Result<Vec<ReportHistory>, Fallback> {
    use canvas_db::accounts_ext_rows as xdb;
    let pool = req.ctx.app.db.default_pool();
    let types = report_tab_types();
    let complete = xdb::last_complete_reports_for_account(pool, account_id, &types).await?;
    let last = xdb::last_reports_for_account(pool, account_id, &types).await?;
    let tz = crate::routes::calendar::tz::CalTz::resolve(Some(&shell.time_zone))?;
    let now = tz.utc_to_local(req.ctx.clock.now_naive());
    let mut out = Vec::new();
    for t in &types {
        let lc = complete.iter().find(|r| r.report_type.as_deref() == Some(t));
        let lr = last.iter().find(|r| r.report_type.as_deref() == Some(t));
        let in_progress = lr.is_some_and(|r| r.workflow_state == "created" || r.workflow_state == "running");
        let last_run = match lc {
            None => None,
            Some(r) => {
                let mut cell = format!("          {}\n", report_datetime_string(tz.utc_to_local(r.created_at), now));
                if let Some(extra) = report_extra_text(r.parameters.as_deref())? {
                    cell.push_str(&format!("            ({})\n", redirect::html_escape(&extra)));
                }
                if r.workflow_state == "complete" {
                    let att = r.attachment_id.ok_or(Fallback("reports_tab complete report without attachment"))?;
                    cell.push_str(&format!(
                        "            <a aria-label=\"Download Report\" title=\"Download Report\" href=\"/accounts/{}/files/{att}/download?download_frd=1\"><i class='icon-download'></i></a>\n",
                        if r.account_id == shell.site_admin { "site_admin".to_string() } else { r.account_id.to_string() }
                    ));
                }
                Some(cell)
            }
        };
        if last_run.is_some() || in_progress {
            out.push(ReportHistory { report: t.clone(), last_run, in_progress });
        }
    }
    Ok(out)
}

/// `datetime_string(t)`: `Nov 28 at 7:37am`, with the year when it isn't this one.
fn report_datetime_string(t: chrono::NaiveDateTime, now: chrono::NaiveDateTime) -> String {
    use chrono::{Datelike, Timelike};
    let date = if t.year() == now.year() { t.format("%b %-d").to_string() } else { t.format("%b %-d, %Y").to_string() };
    let time = if t.minute() == 0 { t.format("%-l%P").to_string() } else { t.format("%-l:%M%P").to_string() };
    format!("{date} at {}", time.trim())
}

/// `parameters["extra_text"]` of a report's serialized parameters hash.
fn report_extra_text(params: Option<&str>) -> Result<Option<String>, Fallback> {
    use canvas_core::yaml::Value as Y;
    let Some(text) = params else { return Ok(None) };
    let v = crate::api::raised::yaml(text)?;
    let entries = match v {
        Y::Hash(e) | Y::HashWithIndifferentAccess(e) => e,
        Y::Nil => return Ok(None),
        _ => return Err(Fallback("reports_tab report parameters")),
    };
    for (k, val) in entries {
        if matches!(&k, Y::Str(s) | Y::Symbol(s) if s == "extra_text") {
            return match val {
                Y::Str(s) => Ok(Some(s)),
                Y::Nil => Ok(None),
                _ => Err(Fallback("reports_tab non-string extra_text")),
            };
        }
    }
    Ok(None)
}

/// Where the report row starting at `start` ends: the next report row, or
/// the table's end (partials hold their own `</tr>` lines).
fn report_row_end(html: &str, start: usize) -> usize {
    let from = start + 1;
    html[from..]
        .find("\n    <tr id=\"")
        .or_else(|| html[from..].find("\n</table>\n<div id=\"report_desc_mount\">"))
        .map_or(html.len(), |e| from + e)
}

fn apply_report_history(mut html: String, rows: &[ReportHistory]) -> String {
    for h in rows {
        let start_pat = format!("    <tr id=\"{}\" class=\"reports\">", h.report);
        let Some(start) = html.find(&start_pat) else { continue };
        let end = report_row_end(&html, start);
        let mut row = html[start..end].to_string();
        if let Some(cell) = &h.last_run {
            row = row.replacen(REPORT_ROW_NEVER, &format!("      <td class=\"last-run reports\">\n{cell}      </td>"), 1);
        }
        if h.in_progress {
            row = row
                .replace("class=\"running_report_message\" style=\"display: none;\"", "class=\"running_report_message\" style=\"\"")
                .replace(&format!("id=\"configure_{}\" style=\"\"", h.report), &format!("id=\"configure_{}\" style=\"display: none;\"", h.report))
                .replace(&format!("id=\"run_{}\" style=\"\"", h.report), &format!("id=\"run_{}\" style=\"display: none;\"", h.report));
        }
        html.replace_range(start..end, &row);
    }
    html
}

/// A report's `description_partial` and `parameters_partial` output, cut
/// from the captured reports tab (`%%ACCOUNT%%` and `%%TERM%%` left in).
pub(super) fn report_partials(report: &str) -> (Option<&'static str>, Option<&'static str>) {
    let html: &'static str = include_str!("reports_tab.html");
    let start_pat = format!("    <tr id=\"{report}\" class=\"reports\">");
    let Some(start) = html.find(&start_pat) else { return (None, None) };
    let end = report_row_end(html, start);
    let row = &html[start..end];
    let cut = |open: &str, close: &str| -> Option<&'static str> {
        let a = row.find(open)? + open.len();
        let b = row.rfind(close)?;
        (b >= a).then(|| &html[start + a..start + b])
    };
    let desc = cut("class=\"report_description\">\n            ", "\n          </div>\n      </th>");
    let params = cut("<div class=\"report_parameters\">\n                  ", "\n                </div>\n              </form>");
    (desc, params)
}

fn render_inline_md_link(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 32);
    let mut s = raw;
    while let Some(open) = s.find('[') {
        let before = &s[..open];
        out.push_str(&html_esc(before).replace("  \n", "<br/>\n"));
        let rest = &s[open + 1..];
        if let Some(mid) = rest.find("](") {
            let text = &rest[..mid];
            let after_mid = &rest[mid + 2..];
            if let Some(close) = after_mid.find(')') {
                let url = &after_mid[..close];
                out.push_str("<a href=\"");
                out.push_str(&html_esc(url));
                out.push_str("\">");
                out.push_str(&html_esc(text));
                out.push_str("</a>");
                s = &after_mid[close + 1..];
                continue;
            }
        }
        out.push('[');
        s = rest;
    }
    out.push_str(&html_esc(s).replace("  \n", "<br/>\n"));
    out
}

/// `accounts#sis_import` (HTML) for an account with no SIS batches yet.
async fn sis_import_page(mut req: Req, account_raw: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    use canvas_db::accounts_ext_rows as xdb;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let account_id = match super::page_account_id(&req, &shell, &account_raw, &headers).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let ctx = AccountShell::load_or_site_admin(&req, &shell, account_id, &["import_sis", "manage_sis"]).await?;
    if !ctx.can("import_sis") && !ctx.can("manage_sis") {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Account", account_id, None)));
    }
    if !ctx.account.allow_sis_import || ctx.account.root_account_id.is_some_and(|r| r != 0) {
        let res = crate::routes::auth::login_redirect::no_cache(redirect::found(&format!(
            "{}/accounts/{account_id}/settings",
            req.base_url()
        )));
        return Ok(page::frame_ancestors(res, &shell.default_host));
    }
    let pool = req.ctx.app.db.default_pool();
    let (current_batch, batches, is_account_user) = xdb::sis_import_state(pool, account_id, shell.user.id).await?;
    if current_batch.is_some() || batches > 0 {
        return Err(Fallback("sis_import with SIS batches"));
    }
    // `SHOW_SITE_ADMIN_CONFIRMATION` needs site admin `:read` for a non-member
    if !is_account_user {
        return Err(Fallback("sis_import site admin confirmation"));
    }
    let env_flags = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let root_target = Target::account(&env_flags, account_id).await.map_err(crate::api::raised::db_err)?;
    let inst_tags = env_flags.feature_enabled(&root_target, "institutional_tags").await.map_err(crate::routes::courses::flag_error)?;
    let mut env = serde_json::Map::new();
    env.insert("SHOW_SITE_ADMIN_CONFIRMATION".into(), json!(false));
    env.insert("INSTITUTIONAL_TAGS_ENABLED".into(), json!(inst_tags));

    let l = shell.locale.as_str();
    let h1 = html_esc(&crate::i18n::t(l, "accounts.sis_import.title", "SIS Import", &[]));
    let mut c = format!("\n\n<div>\n  <h1>{h1}</h1>\n");
    if ctx.can("import_sis") {
        let try_again = html_esc(&crate::i18n::t(
            l,
            "accounts.sis_import.try_import_again_link",
            "Try import again",
            &[],
        ));
        let instr_md = crate::i18n::t(
            l,
            "accounts.sis_import.select_file_instructions",
            "Select the CSV or zip file that you want imported.  \nFor a description of how to generate these files, [please see this documentation](%{url}).",
            &[("url", "/doc/api/file.sis_csv.html")],
        );
        let instr = render_inline_md_link(&instr_md);
        let link_id = if account_id == shell.site_admin {
            "site_admin".to_string()
        } else {
            account_id.to_string()
        };
        c.push_str(&format!(
            "    <div class=\"sis_messages\" style=\"display: none;\">\n      <div class=\"ui-state-error sis_error_message\" style=\"padding: 0.5em 1em\"></div>\n      <a href=\"/accounts/{link_id}/sis_import\">{try_again}</a>\n    </div>\n\n    <div class=\"form\" style=\"\">\n      <p class=\"instruction\">{instr}</p>\n      <div id=\"attachment_mount\"></div>\n    </div>\n"
        ));
    }
    let started_msg = html_esc(&crate::i18n::t(
        l,
        "accounts.sis_import.import_started_message",
        "The import process has started! This can take a while if there is a lot to import. You can leave the page and come back.",
        &[],
    ));
    let log_title = html_esc(&crate::i18n::t(
        l,
        "accounts.sis_import.import_log_title",
        "Import Progress Log",
        &[],
    ));
    c.push_str(&format!(
        "\n  <div id=\"sis_importer\"></div>\n  <div class=\"progress_bar_holder\" style=\"display: none; margin-top: 10px;\">\n    <div class=\"copy_progress\"></div>\n    <div class=\"progress_message\">{started_msg}</div>\n  </div>\n\n  <div id=\"import_log_holder\" style=\"display: none;\">\n    <h2>{log_title}</h2>\n    <div id=\"import_log\"></div>\n  </div>\n\n\n</div>\n\n"
    ));
    let page_title = crate::i18n::t(l, "accounts.sis_import.page_title", "SIS Import", &[]);
    let page = ctx.page(Page {
        // the erb `provide` block keeps its newline
        title: Some(format!("{page_title}\n")),
        crumbs: vec![Crumb::text(crate::i18n::t(
            l,
            "accounts.sis_import.sis_import_crumb",
            "SIS Import",
            &[],
        ))],
        active_tab: Some("sis_import".into()),
        js_bundles: vec!["sis_import"],
        env,
        content: c,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `accounts#sis_import` as JSON: `render json: @account.current_sis_batch`.
async fn sis_import_json(call: crate::api::Call, account_raw: String) -> Result<Response, Fallback> {
    use canvas_db::sis_jobs_rows as sdb;
    let Some(login) = call.ctx.login.as_ref() else {
        return Err(Fallback::LOGIN_REQUIRED);
    };
    let me = login.user.id;
    // `get_context`: `api_find(Account.active, ...)`
    let account_id = crate::api::find::account_id(&call.ctx, &account_raw)
        .await?
        .ok_or_else(|| Fallback::not_found_at(ErrorAt::default()))?;
    let pool = call.ctx.app.db.default_pool();
    let Some(account) = canvas_db::accounts_rows::find_account(pool, account_id).await? else {
        return Err(Fallback::not_found_at(ErrorAt::default()));
    };
    let scope = GroupScope { users: vec![UserId(me)], accounts: vec![AccountId(account_id)], ..GroupScope::default() };
    let mut perm = crate::routes::accounts::Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            let a = p.account(AccountId(account_id));
            p.grants(a, Some(UserId(me)), "import_sis") || p.grants(a, Some(UserId(me)), "manage_sis")
        })
        .await?;
    if !allowed {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Account", account_id, None)));
    }
    if account.allow_sis_import != Some(true) || account.root_account_id != 0 {
        let mut res = crate::routes::auth::login_redirect::no_cache(redirect::found(&format!(
            "{}/accounts/{account_id}/settings",
            call.origin
        )));
        res.headers_mut().insert(
            "content-security-policy",
            axum::http::HeaderValue::from_static("frame-ancestors 'self' localhost;"),
        );
        return Ok(res);
    }
    let (current, _, _) = canvas_db::accounts_ext_rows::sis_import_state(pool, account_id, me).await?;
    let batch = match current {
        Some(id) => sdb::find_sis_batch(pool, account_id, id).await?,
        None => None,
    };
    let Some(b) = batch else {
        return Ok(call.json(Value::Null));
    };
    let t = |d: Option<chrono::NaiveDateTime>| d.map_or(Value::Null, |d| json!(d.format("%Y-%m-%dT%H:%M:%SZ").to_string()));
    let ser = |raw: Option<&str>| -> Result<Value, Fallback> {
        match raw.filter(|r| !r.trim().is_empty()) {
            None => Ok(Value::Null),
            Some(r) => sis_yaml_json(&crate::api::raised::yaml(r)?),
        }
    };
    let options = match ser(b.options.as_deref())? {
        Value::Null => Map::new(),
        Value::Object(m) => m,
        _ => return Err(Fallback("sis_import json options shape")),
    };
    let opt = |k: &str| options.get(k).cloned().unwrap_or(Value::Null);
    let mut m = Map::new();
    m.insert("id".into(), json!(b.id));
    m.insert("created_at".into(), t(Some(b.created_at)));
    m.insert("started_at".into(), t(b.started_at));
    m.insert("ended_at".into(), t(b.ended_at));
    m.insert("updated_at".into(), t(Some(b.updated_at)));
    m.insert("progress".into(), json!(b.progress));
    m.insert("workflow_state".into(), json!(b.workflow_state));
    m.insert("data".into(), ser(b.data.as_deref())?);
    m.insert("batch_mode".into(), json!(b.batch_mode));
    if b.batch_mode_term_id.is_some() {
        return Err(Fallback("sis_import json batch_mode_term"));
    }
    m.insert("batch_mode_term_id".into(), Value::Null);
    for k in ["multi_term_batch_mode", "override_sis_stickiness", "add_sis_stickiness", "update_sis_id_if_login_claimed", "clear_sis_stickiness"] {
        m.insert(k.into(), opt(k));
    }
    m.insert("diffing_data_set_identifier".into(), json!(b.diffing_data_set_identifier));
    m.insert("diffing_remaster".into(), json!(b.diffing_remaster));
    m.insert("diffed_against_import_id".into(), opt("diffed_against_sis_batch_id"));
    for k in ["diffing_drop_status", "diffing_user_remove_status", "skip_deletes"] {
        m.insert(k.into(), opt(k));
    }
    m.insert("change_threshold".into(), json!(b.change_threshold));
    m.insert("diff_row_count_threshold".into(), opt("diff_row_count_threshold"));
    for (k, raw) in [("processing_errors", &b.processing_errors), ("processing_warnings", &b.processing_warnings)] {
        if let Value::Array(a) = ser(raw.as_deref())? {
            if !a.is_empty() {
                m.insert(k.into(), Value::Array(a));
            }
        }
    }
    if b.diffing_data_set_identifier.is_some() {
        m.insert("diffing_threshold_exceeded".into(), json!(b.diffing_threshold_exceeded));
    }
    Ok(call.json(Value::Object(m)))
}

/// A serialized SIS batch column's Ruby value as JSON.
fn sis_yaml_json(v: &canvas_core::yaml::Value) -> Result<Value, Fallback> {
    // `as_json`, as checked against Rails in canvas-core's psych_diff
    crate::api::raised::yaml_json(v)
}

/// `request.format == :json` as Rails negotiates it: the Accept header counts
/// for an XHR, or when it isn't browser-like (`*/*` in a list).
fn rails_wants_json(req: &Request) -> bool {
    let accept = req.headers().get(axum::http::header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("");
    let browser_like = regex_lite_browser_like(accept);
    let xhr = crate::routes::inbox::is_xhr(req);
    if accept.is_empty() || (!xhr && browser_like) {
        return false;
    }
    crate::routes::inbox::wants_json(req)
}

/// `BROWSER_LIKE_ACCEPTS = /,\s*\*\/\*|\*\/\*\s*,/`
fn regex_lite_browser_like(accept: &str) -> bool {
    accept.match_indices("*/*").any(|(i, _)| {
        accept[..i].trim_end().ends_with(',') || accept[i + 3..].trim_start().starts_with(',')
    })
}

/// `render_unauthorized_action` on an account page: the 401 page keeps the
/// account as `@context` (its ENV, tabs and top_navigation tools).
pub(crate) async fn render_unauthorized_html(req: &Req, shell: &Shell, ctx: AccountShell) -> Result<Response, Fallback> {
    render_unauthorized_html_with_env(req, shell, ctx, Default::default()).await
}

pub(super) async fn render_unauthorized_html_with_env(
    req: &Req,
    shell: &Shell,
    ctx: AccountShell,
    env: serde_json::Map<String, serde_json::Value>,
) -> Result<Response, Fallback> {
    use axum::http::{HeaderValue, StatusCode, header};
    let l = shell.locale.as_str();
    let heading = html_esc(&crate::i18n::t_inferred(l, "Access Denied", &[]));
    let body_msg = html_esc(&crate::i18n::t_inferred(
        l,
        "You don't have access to view this resource.",
        &[],
    ));
    let content = format!(
        "<div id=\"unauthorized_message\" class=\"ic-Error-page\">\n\
      <img class=\"ic-Error-img\" role=\"presentation\" alt=\"\" aria-hidden=\"true\" src=\"/images/401_permissions.svg\">\n\
      <h1>{heading}</h1>\n\
      <p>
{body_msg}
</p>\n\
    </div>"
    );
    let mut page = ctx.page(Page {
            title: Some(format!("  {}\n", crate::i18n::t(l, "shared.unauthorized.titles.unauthorized_action", "Unauthorized", &[]))),
            body_classes: vec!["full-width"],
            content,
            js_env_from_view: env.is_empty(),
            env,
            ..Page::default()
        });
    // the 401 page has no section tabs (no left side) and no crumbs:
    // Rails adds the account crumb only in the actions it denies
    page.tabs = None;
    page.crumbs.clear();
    let mut res = page::render(req, shell, page)
    .await?;
    *res.status_mut() = StatusCode::UNAUTHORIZED;
    res.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}
