//! HTML pages for `accounts` supported by `crate::page::AccountShell`:
//! - `GET /accounts/{account_id}/admin_tools` (`AccountsController#admin_tools`)
//! - `GET /accounts/{account_id}/calendar_settings` (`AccountsController#account_calendar_settings`)

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::id::GlobalId;
use canvas_flags::{Env, EvalError, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, AccountShell, Crumb, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

pub async fn admin_tools(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| admin_tools_page(req, account_id)).await
}

pub async fn account_calendar_settings(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| calendar_settings_page(req, account_id)).await
}

fn parse_account_id(raw: &str, shell: &Shell) -> Result<i64, Fallback> {
    if raw == "self" {
        return Ok(shell.root.id);
    }
    let gid = GlobalId::parse(raw).ok_or(Fallback("non-numeric account_id"))?;
    if gid.shard() != 0 {
        return Err(Fallback("cross-shard account_id"));
    }
    Ok(gid.0)
}

async fn admin_tools_page(req: Req, account_raw: String) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let account_id = parse_account_id(&account_raw, &shell)?;
    if account_id == shell.site_admin {
        return Err(Fallback("admin_tools on site_admin"));
    }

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
    let ctx = AccountShell::load(&req, &shell, account_id, EXTRA_RIGHTS).await?;
    if !ctx
        .tabs()
        .iter()
        .any(|t| t.id == page::nav::TabId::Builtin(18))
    {
        return Err(Fallback("not authorized for admin_tools"));
    }

    let pool = req.ctx.app.db.default_pool();
    let acct_row = canvas_db::accounts_rows::find_account(pool, account_id)
        .await?
        .ok_or(Fallback("admin_tools missing account"))?;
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
        .map_err(|_| Fallback("admin_tools flag target"))?;
    let mutation_flag = env_flags
        .feature_enabled(&flag_target, "mutation_audit_log")
        .await
        .map_err(|e| match e {
            EvalError::Unported(what) => Fallback(what),
            EvalError::Db(_) => Fallback("database error"),
        })?;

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
            .map_err(|e| match e {
                EvalError::Unported(what) => Fallback(what),
                EvalError::Db(_) => Fallback("database error"),
            })?;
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
    // site_admin `read_messages` check: if user is a site admin with read_messages, fall back
    // unless `admins_can_view_notifications && view_notifications` already holds.
    let view_messages = admins_can_view_notif && ctx.can("view_notifications");
    if !view_messages && user_is_site_admin {
        return Err(Fallback("site_admin read_messages on admin_tools"));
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

    let title = format!("Admin Tools for {}", ctx.account.name.as_deref().unwrap_or(""));
    let page = ctx.page(Page {
        title: Some(title),
        js_bundles: vec!["account_admin_tools"],
        css_bundles: vec!["account_admin_tools"],
        env,
        crumbs: vec![Crumb::text("Admin tools")],
        active_tab: Some("admin_tools"),
        instui_topnav: true,
        content: "<h1>Admin Tools</h1>\n\n<div id=\"admin-tools-app\">\n</div>".into(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

async fn calendar_settings_page(req: Req, account_raw: String) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let account_id = parse_account_id(&account_raw, &shell)?;
    let ctx =
        AccountShell::load(&req, &shell, account_id, &["manage_account_calendar_visibility"])
            .await?;
    if !ctx.can("manage_account_calendar_visibility") {
        return Err(Fallback("not authorized for account_calendar_settings"));
    }
    // `add_to_visited_tabs("account_calendars")` mutates `users.preferences` on first visit;
    // only serve in Rust when `account_calendars` is already recorded or fall back once.
    let pool = req.ctx.app.db.default_pool();
    let visited = canvas_db::accounts_ext_rows::user_preferences_yaml(pool, shell.user.id)
        .await?
        .and_then(|raw| canvas_core::yaml::decode(&raw).ok())
        .and_then(|v| {
            v.get("visited_tabs")
                .and_then(|t| t.as_array())
                .map(|arr| arr.iter().any(|x| x.as_str() == Some("account_calendars")))
        })
        .unwrap_or(false);
    if !visited {
        return Err(Fallback("first visit to account_calendars tab"));
    }

    let page = ctx.page(Page {
        title: Some("Account Calendars".into()),
        js_bundles: vec!["account_calendar_settings"],
        css_bundles: vec!["account_calendar_settings"],
        crumbs: vec![Crumb::text("Account Calendars")],
        active_tab: Some("account_calendars"),
        content: r#"<div id="account-calendar-settings-container"></div>"#.into(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}
