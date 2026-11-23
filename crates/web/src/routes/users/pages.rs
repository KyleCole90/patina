//! HTML pages for the `users` route group built on `crate::page`:
//! - `GET /profile/content_shares` (`profile#content_shares`)
//! - `GET /users/{user_id}/admin_merge` (`users#admin_merge`)
//! (Plus `GET /profile/communication` already in `routes/profile.rs`.)

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::users_rows as db;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::EnrollmentType;
use canvas_policy::ids::{AccountId, UserId};
use canvas_policy::Policy;
use serde_json::{Map, Value, json};

use super::parse_local_id;
use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, AccountShell, Crumb, Page, Req, Shell, nav};
use crate::policy_flags::PolicyFlags;

pub async fn content_shares(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, content_shares_page).await
}

pub async fn admin_merge(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |r| admin_merge_page(r, user_id)).await
}

async fn content_shares_page(req: Req) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    if shell.fake_student() {
        return Err(Fallback("student view user"));
    }
    // `User#can_view_content_shares?`: `non_student_enrollment? || account_membership?`
    let uid = UserId(shell.user.id);
    let has_non_student = shell.facts.enrollments.iter().any(|e| {
        e.user == uid
            && matches!(e.workflow_state.as_str(), "active" | "completed" | "invited" | "creation_pending")
            && matches!(
                e.kind,
                EnrollmentType::Teacher | EnrollmentType::Ta | EnrollmentType::Designer
            )
    });
    let has_account_membership = shell
        .facts
        .account_users
        .iter()
        .any(|au| au.active && au.user == uid);
    if !has_non_student && !has_account_membership {
        return Err(Fallback("content_shares 404 for student-only user"));
    }

    let mut env = Map::new();
    env.insert("COMMON_CARTRIDGE_VIEWER_URL".into(), Value::Null);
    let short_name = shell.user.short_name().to_string();
    let page = Page {
        title: Some("Shared Content".into()),
        css_bundles: vec!["content_shares"],
        js_bundles: vec!["content_shares"],
        env,
        crumbs: vec![
            Crumb::link(short_name, format!("/about/{}", shell.user.id)),
            Crumb::link("Shared Content", "/profile/content_shares"),
        ],
        tabs: Some(nav::profile_tabs(&shell)),
        active_tab: Some("content_shares"),
        context_asset: Some(format!("user_{}", shell.user.id)),
        context_in_env: true,
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

async fn admin_merge_page(req: Req, user_id_raw: String) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let target_id = parse_local_id(&user_id_raw)?;
    let pool = req.ctx.app.db.default_pool();
    if db::find_user(pool, target_id).await?.is_none() {
        return Err(Fallback("admin_merge user not found"));
    }

    let me = shell.user.id;
    let root_id = shell.root.id;
    let assoc = db::user_associated_accounts(pool, me).await?;
    let mut acc_ids: Vec<i64> = assoc.iter().map(|(id, _)| *id).collect();
    if !acc_ids.contains(&root_id) {
        acc_ids.push(root_id);
    }

    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        accounts: acc_ids
            .iter()
            .copied()
            .chain([shell.site_admin, root_id])
            .map(AccountId)
            .collect(),
        ..GroupScope::default()
    };
    let facts = load_groups(pool, &scope).await?;
    let mut flags = PolicyFlags::new(&req.ctx.app.flags);
    let fenv = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(root_id),
        local: req.ctx.app.test_mode,
    };
    let now = req.ctx.clock.now_naive();
    let (can_merge, allowed_accounts) = flags
        .settle(&fenv, |f| {
            let p = Policy::new(&facts, f, now);
            let ok = p.grants(&p.facts.users[&UserId(target_id)], Some(UserId(me)), "merge");
            let accs: Vec<i64> = acc_ids
                .iter()
                .copied()
                .filter(|&aid| {
                    let a = p.account(AccountId(aid));
                    p.grants(a, Some(UserId(me)), "manage_user_logins")
                        || p.grants(a, Some(UserId(me)), "read_roster")
                })
                .collect();
            (ok, accs)
        })
        .await?;
    if !can_merge {
        return Err(Fallback("admin_merge unauthorized"));
    }

    let mut options: Vec<(i64, String)> = Vec::new();
    for aid in allowed_accounts {
        let name = if aid == root_id {
            shell.root.name.clone().unwrap_or_default()
        } else {
            assoc
                .iter()
                .find(|(id, _)| *id == aid)
                .and_then(|(_, n)| n.clone())
                .unwrap_or_default()
        };
        options.push((aid, name));
    }
    options.sort_by(|a, b| a.1.cmp(&b.1));
    options.dedup_by_key(|(id, _)| *id);

    let acc_shell = AccountShell::load(&req, &shell, root_id, &[]).await?;
    let mut env = Map::new();
    env.insert(
        "ADMIN_MERGE_ACCOUNT_OPTIONS".into(),
        Value::Array(
            options
                .into_iter()
                .map(|(id, name)| json!({ "id": id, "name": name }))
                .collect(),
        ),
    );
    let page = acc_shell.page(Page {
        title: Some("Merge Users".into()),
        crumbs: vec![
            Crumb::link(
                shell.root.name.clone().unwrap_or_default(),
                format!("{}/accounts/{root_id}", req.base_url()),
            ),
            Crumb::text("Merge Users"),
        ],
        instui_topnav: true,
        env,
        content: "<div id=\"admin_merge_mount_point\"></div>".into(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}
