//! `AdminsController` (`index`, `create`, `destroy`, `self_roles`) and
//! `AccountsController#remove_account_user`.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::accounts_roles_rows::{self as rdb, AccountUserRow, RoleRow};
use canvas_db::accounts_rows::{self as adb, AccountRow};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, RoleId, UserId};
use canvas_policy::registry::{AccountOnly, PERMISSIONS};
use canvas_policy::{Applies, PermContext};
use canvas_serializers::{Need, Rows};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page};
use crate::page::error_pages::ErrorAt;
use crate::routes::accounts::{
    Outcome, Perm, accept_language, apply_test_mode_default_tz, english, english_account,
    generate_uuid, param_to_bool, require_user, resolve_account, ruby_array, status_json,
    strip_json, unauthorized, view,
};

pub async fn index(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| index_action(call, account_id, lang)).await
}

pub async fn create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| create_action(call, account_id, lang)).await
}

pub async fn destroy(
    State(app): State<AppState>,
    Path((account_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        destroy_action(call, account_id, user_id, lang)
    })
    .await
}

pub async fn self_roles(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        self_roles_action(call, account_id, lang)
    })
    .await
}

pub async fn remove_account_user(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let json_fmt = wants_json(&req, &id);
    api::serve(app, req, move |call| {
        remove_account_user_action(call, account_id, id, lang, json_fmt)
    })
    .await
}

/// `respond_to` picks `format.json` for `.json`, a JSON or JavaScript
/// Accept (jQuery's `ajaxJSON`), and `format.html` otherwise.
fn wants_json(req: &Request, raw_id: &str) -> bool {
    let accept = crate::api::format::negotiated_accept(req.headers()).unwrap_or("");
    raw_id.ends_with(".json") || accept.contains("application/json") || accept.contains("text/javascript")
}

pub async fn post_account_user(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let json_fmt = wants_json(&req, &id);
    api::serve_json(app, req, move |call| async move {
        let method = call.params.get("_method").map(|m| m.to_ascii_lowercase());
        if method.as_deref() == Some("delete") {
            remove_account_user_action(call, account_id, id, lang, json_fmt).await
        } else {
            // config/routes.rb has only `delete "account_users/:id"`
            Err(Fallback::method_override_or_no_route(method.as_deref()))
        }
    })
    .await
}

// ============================================================================
// Helpers: `admin_json` & `AccountUser#is_subset_of?`
// ============================================================================

async fn render_admins_json(
    call: &Call,
    account_id: i64,
    admins: &[AccountUserRow],
    includes: &[String],
) -> Result<Vec<Value>, Fallback> {
    if admins.is_empty() {
        return Ok(vec![]);
    }
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let user_ids: Vec<i64> = admins.iter().map(|a| a.user_id).collect();
    let need = Need {
        users: user_ids,
        viewer: me,
        ..Need::default()
    };
    let mut rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    apply_test_mode_default_tz(call, &mut rows);
    let mut scope = rows.policy_scope(me, call.ctx.domain_root_account.id);
    scope.accounts.push(AccountId(account_id));
    let mut perm = Perm::load(call, &scope).await?;

    perm.ask(|p| {
        let v = view(call, p, &rows);
        admins
            .iter()
            .map(|a| {
                let user_obj = v.user_json_in_account(a.user_id, account_id, includes, &[])?;
                let mut m = Map::new();
                m.insert("id".into(), a.id.into());
                m.insert("role".into(), a.role_name.clone().into());
                m.insert("role_id".into(), a.role_id.into());
                m.insert("user".into(), Value::Object(user_obj));
                m.insert("workflow_state".into(), a.workflow_state.clone().into());
                Ok(Value::Object(m))
            })
            .collect::<Result<Vec<Value>, canvas_serializers::Unported>>()
    })
    .await?
    .map_err(Fallback::from)
}

/// `AccountUser.is_subset_of?(user, account, role)`.
pub(crate) fn account_user_is_subset_of(
    p: &Policy<'_>,
    user_id: UserId,
    account_id: AccountId,
    role_id: RoleId,
    enabled_plugins: &[String],
) -> bool {
    let site_admin = p.site_admin();
    let is_site_admin = account_id == site_admin;
    let is_root = p.is_root(account_id);

    // Collect user's active account_users on `account_id`'s chain + site_admin
    let chain = p.chain_with_site_admin(account_id);
    let user_aus: Vec<_> = p
        .facts
        .account_users
        .iter()
        .filter(|au| au.active && au.user == user_id && chain.contains(&au.account))
        .collect();

    for perm in PERMISSIONS {
        match perm.account_only {
            Some(AccountOnly::SiteAdmin) if !is_site_admin => continue,
            Some(AccountOnly::Root) if !is_root => continue,
            _ => {}
        }
        if let Some(allows) = perm.account_allows {
            if !allows(p, account_id) {
                continue;
            }
        }
        if let Some(plugin) = perm.enabled_for_plugin {
            if !enabled_plugins.iter().any(|s| s == plugin) {
                continue;
            }
        }
        let needed = p.enabled_for(PermContext::Account(account_id), perm, role_id, Some(account_id));
        if !needed.self_ && !needed.descendants {
            continue;
        }
        let mut target = Applies::NONE;
        for au in &user_aus {
            let got = p.enabled_for(
                PermContext::Account(account_id),
                perm,
                au.role,
                Some(au.account),
            );
            target.self_ |= got.self_;
            target.descendants |= got.descendants;
        }
        if (needed.self_ && !target.self_) || (needed.descendants && !target.descendants) {
            return false;
        }
    }
    true
}

/// `AdminsController#require_role`.
async fn resolve_admin_role(
    pool: &canvas_db::PgPool,
    account: &AccountRow,
    role_id_param: Option<&str>,
    role_name_param: Option<&str>,
) -> Result<Option<RoleRow>, Fallback> {
    if let Some(rid_str) = role_id_param {
        if !rid_str.is_empty() && rid_str.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(rid) = rid_str.parse::<i64>() {
                if let Some(r) = rdb::find_role_by_id(pool, rid).await? {
                    return Ok(Some(r));
                }
            }
        }
    }
    let root_id = account.resolved_root_account_id();
    let built_ins = rdb::built_in_roles(pool, root_id).await?;
    if let Some(rname) = role_name_param.filter(|s| !s.is_empty()) {
        if let Some(b) = built_ins.iter().find(|r| r.name == rname && r.is_account_role()) {
            return Ok(Some(b.clone()));
        }
        let chain_ids: Vec<i64> = adb::account_chain(pool, account.id)
            .await?
            .into_iter()
            .map(|a| a.id)
            .collect();
        let matches = rdb::find_custom_roles_by_name(pool, &chain_ids, rname).await?;
        let n = chain_ids.len();
        if let Some(best) = matches
            .into_iter()
            .filter(|r| r.is_account_role())
            .min_by_key(|r| {
                let active_rank = if r.workflow_state == "active" { 0 } else { n };
                let pos = r
                    .account_id
                    .and_then(|aid| chain_ids.iter().position(|&id| id == aid))
                    .unwrap_or(n);
                active_rank + pos
            })
        {
            return Ok(Some(best));
        }
    }
    Ok(built_ins.into_iter().find(|r| r.name == "AccountAdmin"))
}

// ============================================================================
// `GET /api/v1/accounts/:account_id/admins`
// ============================================================================

async fn index_action(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    english_account(&call, account.id).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_manage = perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(account.id)),
                Some(UserId(me)),
                "manage_account_memberships",
            )
        })
        .await?;
    if !can_manage {
        return Ok(unauthorized(&call));
    }

    let include_deleted = param_to_bool(call.params.value("include_deleted"))?;

    let filter_user_ids: Option<Vec<i64>> = if call.params.has("user_id") {
        let raw_uids = ruby_array(&call.params, "user_id").unwrap_or_default();
        let mut parsed_ids = Vec::with_capacity(raw_uids.len());
        // `api_find_all(User, ...)` drops ids it can't find
        let root = call.ctx.domain_root_account.id;
        for raw in &raw_uids {
            parsed_ids.extend(crate::api::find::user_id(pool, root, Some(me), raw).await?);
        }
        let existing = rdb::find_existing_user_ids(pool, &parsed_ids).await?;
        if existing.is_empty() {
            None
        } else {
            Some(existing)
        }
    } else {
        None
    };

    let search_term = call.params.get("search_term").filter(|s| !s.trim().is_empty());
    if let Some(st) = search_term {
        if st.chars().count() < 2 {
            return Ok(status_json(
                &call,
                StatusCode::BAD_REQUEST,
                json!({
                    "errors": [{
                        "field": "search_term",
                        "code": "invalid",
                        "message": "2 or more characters is required"
                    }]
                }),
            ));
        }
    }

    let all_admins = rdb::list_account_users(
        pool,
        account.id,
        include_deleted,
        filter_user_ids.as_deref(),
        search_term,
    )
    .await?;

    let Some(page) = Page::from_params(&call.params, all_admins.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let slice = page.slice(&all_admins);
    let includes = ruby_array(&call.params, "include").unwrap_or_default();
    let body = render_admins_json(&call, account.id, slice, &includes).await?;
    let base = format!("{}/api/v1/accounts/{}/admins", call.origin, account.id);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

// ============================================================================
// `GET /api/v1/accounts/:account_id/admins/self`
// ============================================================================

async fn self_roles_action(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    english_account(&call, account.id).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_read = perm
        .ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "read"))
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let mine = rdb::list_account_users(pool, account.id, false, Some(&[me]), None).await?;
    let Some(page) = Page::from_params(&call.params, mine.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let slice = page.slice(&mine);
    let body = render_admins_json(&call, account.id, slice, &[]).await?;
    let base = format!("{}/api/v1/accounts/{}/admins/self", call.origin, account.id);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

// ============================================================================
// `POST /api/v1/accounts/:account_id/admins`
// ============================================================================

async fn create_action(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    english_account(&call, account.id).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let root_id = account.resolved_root_account_id();

    let Some(raw_uid) = call.params.get("user_id") else {
        return Ok(call.error(ApiError::NotFound));
    };
    let (target_uid, target_wf) = match resolve_target_user(&call, root_id, raw_uid).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };

    // Implicit SisPseudonym lookup checks the home account first and
    // then any active login (Pseudonym#works_for_account? returns true).
    if !rdb::user_has_any_active_pseudonym(pool, target_uid).await? {
        return Ok(call.error(ApiError::NotFound));
    }

    let Some(role) = resolve_admin_role(
        pool,
        &account,
        call.params.get("role_id"),
        call.params.get("role"),
    )
    .await?
    else {
        return Err(Fallback::nil_method("id"));
    };

    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id), AccountId(root_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_manage = perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(account.id)),
                Some(UserId(me)),
                "manage_account_memberships",
            )
        })
        .await?;
    if !can_manage {
        return Ok(unauthorized(&call));
    }
    // a role no scoped user holds isn't in the facts yet (the row exists, so this loads it)
    canvas_policy::load::load_roles(pool, &mut perm.facts, &[RoleId(role.id)]).await?;
    let plugins = rdb::enabled_plugins(pool).await?;
    let allowed = perm
        .ask(|p| {
            account_user_is_subset_of(
                p,
                UserId(me),
                AccountId(account.id),
                RoleId(role.id),
                &plugins,
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    // Validate role (`AccountUser#valid_role?`)
    let chain_ids: Vec<i64> = adb::account_chain(pool, account.id)
        .await?
        .into_iter()
        .map(|a| a.id)
        .collect();
    if !role.is_built_in() {
        let mut errs = Map::new();
        let mut role_errs = Vec::new();
        if !role.is_account_role() {
            role_errs.push(json!({
                "attribute": "role_id",
                "type": "is not a valid account role",
                "message": "is not a valid account role"
            }));
        }
        let valid_for_acct = role.account_id == Some(account.id)
            || role.account_id.is_some_and(|aid| chain_ids.contains(&aid));
        if !valid_for_acct {
            role_errs.push(json!({
                "attribute": "role_id",
                "type": "is not an available role for this account",
                "message": "is not an available role for this account"
            }));
        }
        if !role_errs.is_empty() {
            errs.insert("role_id".into(), Value::Array(role_errs));
            return Ok(status_json(&call, StatusCode::BAD_REQUEST, Value::Object(errs)));
        }
    }

    // Check if broadcast notifications would fire
    let send_confirmation = if call.params.has("send_confirmation")
        && !matches!(call.params.value("send_confirmation"), Some(crate::api::Param::Null))
    {
        param_to_bool(call.params.value("send_confirmation"))?
    } else {
        true
    };
    // `admin.save` runs only for a new or reactivated row
    let existing = rdb::find_account_user(pool, account.id, target_uid, role.id).await?;
    let notices = match &existing {
        Some(au) if au.workflow_state == "active" => None,
        _ => Some(
            super::admin_notices::plan(
                &call,
                &mut perm,
                account.id,
                account.name.as_deref().unwrap_or_default(),
                root_id,
                (role.id, &role.name),
                target_uid,
                existing.is_none(),
                send_confirmation,
            )
            .await?,
        ),
    };

    let now = call.ctx.clock.now_naive();
    let (au_id, root_changed) = rdb::create_or_reactivate_account_user(
        pool,
        account.id,
        target_uid,
        role.id,
        root_id,
        &chain_ids,
        &target_wf,
        now,
    )
    .await?;

    super::super::users::merge::refresh_root_ids(&call, target_uid, root_changed).await.map_err(Fallback::after_write)?;
    if let Some(notices) = notices {
        notices.write(pool, au_id, now).await?;
    }

    let row = AccountUserRow {
        id: au_id,
        account_id: account.id,
        user_id: target_uid,
        role_id: role.id,
        role_name: role.name,
        workflow_state: "active".into(),
        root_account_id: root_id,
    };
    let mut rendered = render_admins_json(&call, account.id, &[row], &[]).await.map_err(Fallback::after_write)?;
    Ok(call.json(rendered.pop().unwrap_or(Value::Null)))
}

// ============================================================================
// `DELETE /api/v1/accounts/:account_id/admins/:user_id`
// ============================================================================

async fn destroy_action(
    call: Call,
    raw_account: String,
    raw_user_id: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    english_account(&call, account.id).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let root_id = account.resolved_root_account_id();

    let clean_uid = strip_json(&raw_user_id);
    let (target_uid, _) = match resolve_target_user(&call, root_id, clean_uid).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };

    let Some(role) = resolve_admin_role(
        pool,
        &account,
        call.params.get("role_id"),
        call.params.get("role"),
    )
    .await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };

    let Some(mut admin) = rdb::find_account_user(pool, account.id, target_uid, role.id).await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };

    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id), AccountId(root_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_manage = perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(account.id)),
                Some(UserId(me)),
                "manage_account_memberships",
            )
        })
        .await?;
    if !can_manage {
        return Ok(unauthorized(&call));
    }
    // a role no scoped user holds isn't in the facts yet (the row exists, so this loads it)
    canvas_policy::load::load_roles(pool, &mut perm.facts, &[RoleId(admin.role_id)]).await?;
    let plugins = rdb::enabled_plugins(pool).await?;
    let allowed = perm
        .ask(|p| {
            account_user_is_subset_of(
                p,
                UserId(me),
                AccountId(account.id),
                RoleId(admin.role_id),
                &plugins,
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let was_deleted = admin.workflow_state == "deleted";
    let now = call.ctx.clock.now_naive();
    let audit_uuid = generate_uuid();
    rdb::soft_delete_account_user(
        pool,
        admin.id,
        admin.user_id,
        admin.root_account_id,
        me,
        was_deleted,
        &audit_uuid,
        now,
    )
    .await?;
    admin.workflow_state = "deleted".into();

    let mut rendered = render_admins_json(&call, account.id, &[admin], &[]).await.map_err(Fallback::after_write)?;
    Ok(call.json(rendered.pop().unwrap_or(Value::Null)))
}

// ============================================================================
// `DELETE /accounts/:account_id/account_users/:id` (web JSON)
// ============================================================================

async fn remove_account_user_action(
    call: Call,
    raw_account: String,
    raw_id: String,
    lang: Option<String>,
    json_fmt: bool,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    english_account(&call, account.id).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let root_id = account.resolved_root_account_id();

    let clean_id = strip_json(&raw_id);
    // `@context.account_users.find(params[:id])`
    let not_found = || Fallback::not_found_at(ErrorAt::new("Account", account.id, None));
    let Some(id) = crate::api::find::find_id(clean_id)? else {
        return Err(not_found());
    };
    let Some(admin) = rdb::find_account_user_by_id(pool, account.id, id).await? else {
        return Err(not_found());
    };

    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id), AccountId(root_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_manage = perm
        .ask(|p| {
            p.grants(
                p.account(AccountId(account.id)),
                Some(UserId(me)),
                "manage_account_memberships",
            )
        })
        .await?;
    if !can_manage {
        return Ok(unauthorized(&call));
    }
    canvas_policy::load::load_roles(pool, &mut perm.facts, &[RoleId(admin.role_id)]).await?;
    let plugins = rdb::enabled_plugins(pool).await?;
    let allowed = perm
        .ask(|p| {
            account_user_is_subset_of(
                p,
                UserId(me),
                AccountId(account.id),
                RoleId(admin.role_id),
                &plugins,
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    // `admin.destroy`, then `redirect_to account_settings_url(anchor: "tab-users")`
    // or `render json: admin` (Canvas' `as_json` includes the root)
    let now = call.ctx.clock.now_naive();
    rdb::soft_delete_account_user(
        pool,
        admin.id,
        admin.user_id,
        admin.root_account_id,
        me,
        admin.workflow_state == "deleted",
        &generate_uuid(),
        now,
    )
    .await?;
    if !json_fmt {
        return Ok(crate::redirect::found(&format!("{}/accounts/{}/settings#tab-users", call.origin, account.id)));
    }
    let row = canvas_db::accounts_ext_rows::account_user_record(pool, admin.id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let t = |d: chrono::NaiveDateTime| d.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    Ok(call.json(json!({ "account_user": {
        "id": row.id,
        "account_id": row.account_id,
        "user_id": row.user_id,
        "created_at": t(row.created_at),
        "updated_at": t(row.updated_at),
        "role_id": row.role_id,
        "workflow_state": row.workflow_state,
        "sis_batch_id": row.sis_batch_id,
        "root_account_id": row.root_account_id,
    } })))
}

async fn resolve_target_user(
    call: &Call,
    root_account_id: i64,
    raw: &str,
) -> Result<Result<(i64, String), Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    if raw == "self" {
        let Some(u) = rdb::find_user_by_id(pool, me).await? else {
            return Ok(Err(call.error(ApiError::NotFound)));
        };
        return Ok(Ok(u));
    }
    if let Some(crate::api::find::SisKey::Column(key, sis_id)) = crate::api::find::sis_key(raw)?
        && key == "sis_user_id"
    {
        let scope = GroupScope {
            users: vec![UserId(me)],
            accounts: vec![AccountId(root_account_id)],
            ..Default::default()
        };
        let mut perm = Perm::load(call, &scope).await?;
        let can_sis = perm
            .ask(|p| {
                let r = p.account(AccountId(root_account_id));
                p.grants(r, Some(UserId(me)), "read_sis")
                    || p.grants(r, Some(UserId(me)), "manage_sis")
            })
            .await?;
        if !can_sis {
            return Ok(Err(call.error(ApiError::NotFound)));
        }
        let Some(u) = rdb::find_user_by_sis(pool, root_account_id, &sis_id).await? else {
            return Ok(Err(call.error(ApiError::NotFound)));
        };
        return Ok(Ok(u));
    }
    let Some(id) = crate::api::find::user_id(pool, root_account_id, Some(me), raw).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    let Some(u) = rdb::find_user_by_id(pool, id).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    Ok(Ok(u))
}

// ============================================================================
// `POST /accounts/:account_id/account_users` (`accounts#add_account_user`)
// ============================================================================

pub async fn web_add_account_user(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let (parts, body) = req.into_parts();
    api::serve_json(app, Request::from_parts(parts.clone(), body), move |call| {
        web_add_account_user_action(call, account_id, lang, parts)
    }).await
}

/// Adds the `UserList` v1 users as admins with `role_id` (or `AccountAdmin`).
async fn web_add_account_user_action(
    call: Call, raw_account: String, lang: Option<String>, parts: axum::http::request::Parts,
) -> Outcome {
    use crate::page::error_pages;
    let xhr = error_pages::is_xhr(&parts.headers);
    // `cache_buster`, for what the action renders
    let cache_buster = |res| crate::routes::auth::login_redirect::cache_buster(xhr, res);
    english(&call, lang.as_deref()).await?;
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    english_account(&call, account.id).await?;
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let root_id = account.resolved_root_account_id();

    crate::after_write::note_error_at(crate::page::error_pages::ErrorAt::new("Account", account.id, None));
    let role = match call.params.get("role_id") {
        Some(raw) => {
            let found = match raw.parse::<i64>() {
                Ok(rid) if raw.bytes().all(|b| b.is_ascii_digit()) => rdb::find_role_by_id(pool, rid).await?,
                _ => None,
            };
            found.ok_or(Fallback::NOT_FOUND)?
        }
        None => rdb::built_in_roles(pool, root_id)
            .await?
            .into_iter()
            .find(|r| r.name == "AccountAdmin")
            .ok_or_else(|| Fallback::nil_method("id"))?,
    };

    let site_admin_id = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let mut accounts = vec![AccountId(account.id), AccountId(root_id)];
    if let Some(sa) = site_admin_id {
        accounts.push(AccountId(sa));
    }
    let scope = GroupScope { users: vec![UserId(me)], accounts, ..Default::default() };
    let mut perm = Perm::load(&call, &scope).await?;
    let trusted_sa = perm
        .ask(|p| {
            site_admin_id.is_some_and(|sa| {
                sa != root_id && p.pseudonyms_of(UserId(me)).any(|ps| ps.active && ps.account == AccountId(sa))
            })
        })
        .await?;
    let mut searchable = vec![root_id];
    if let Some(sa) = site_admin_id.filter(|_| trusted_sa) {
        searchable.push(sa);
    }
    use crate::routes::users::user_list_v1::{self, Mode};
    let preferred = crate::routes::users::profile_api_user_list_preferred(&call, root_id, me).await?;
    let mode = if preferred { Mode::Preferred } else { Mode::Closed };
    let unretired = perm.feature_enabled_account(root_id, "allow_unconfirmed_users_in_user_list").await?;
    let list = user_list_v1::resolve_in(pool, root_id, &searchable, mode, unretired, call.params.value("user_list")).await?;
    if list.addresses.is_empty() {
        return Ok(cache_buster(call.json(json!([]))));
    }

    canvas_policy::load::load_roles(pool, &mut perm.facts, &[RoleId(role.id)]).await?;
    let chain_ids: Vec<i64> = adb::account_chain(pool, account.id).await?.into_iter().map(|a| a.id).collect();
    let plugins = rdb::enabled_plugins(pool).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "manage_account_memberships")
                && account_user_is_subset_of(p, UserId(me), AccountId(account.id), RoleId(role.id), &plugins)
        })
        .await?;
    // UserList#users materializes every address before checking access
    // to any AccountUser. None of the memberships are saved on denial.
    // UserList#users queries the existing users as a set, then appends
    // newly created users in address order.
    let existing: Vec<_> = list.addresses.iter().filter_map(|t| t.user_id).collect();
    let mut ids = canvas_db::enrollments_store::users_existing(pool, &existing).await?;
    for target in list.addresses.iter().filter(|t| t.user_id.is_none()) {
        let (name, sortable) = user_list_user_names(target).map_err(Fallback::after_write)?;
        let uid = canvas_db::users_rows::create_user_list_user(
            pool, root_id, &name, &sortable, &generate_uuid(),
            &canvas_db::submissions_grading::generate_uuid_v4(),
            &target.address, &crate::routes::auth::crypto::canvas_slug(None, 25),
            call.ctx.clock.now_naive(),
        ).await.map_err(Fallback::after_write)?;
        ids.push(uid);
    }
    // UserList can already have written new users. Render either denial
    // locally, even if one of the error page helpers cannot load its shell.
    let invalid = !role.is_built_in()
        && (!role.is_account_role() || !role.account_id.is_some_and(|aid| chain_ids.contains(&aid)));
    if !allowed || invalid {
        if !allowed && json_accept(&parts.headers) {
            return Ok(error_pages::json_unauthorized(call.enc, true, false));
        }
        let mut req = crate::page::Req::from_parts(call.ctx, &parts);
        req.params = call.params;
        let at = error_pages::ErrorAt::new("Account", account.id, None);
        return if allowed {
            error_pages::render_unprocessable_at(&mut req, &parts.headers, at).await.map_err(Fallback::after_write)
        } else {
            error_pages::render_unauthorized(req, &parts.headers, at).await.map_err(Fallback::after_write)
        };
    }
    let mut enrollments = Vec::new();
    for target_uid in ids {
        let user = canvas_db::users_rows::find_user(pool, target_uid)
            .await.map_err(Fallback::after_write)?
            .ok_or(crate::api::Fallback::AFTER_WRITE)?;
        // `admin.save!` and its notices run only for a new or reactivated row
        let existing = rdb::find_account_user(pool, account.id, target_uid, role.id).await.map_err(Fallback::after_write)?;
        let notices = match &existing {
            Some(au) if au.workflow_state == "active" => None,
            _ => {
                let planned = super::admin_notices::plan(
                    &call,
                    &mut perm,
                    account.id,
                    account.name.as_deref().unwrap_or_default(),
                    root_id,
                    (role.id, &role.name),
                    target_uid,
                    existing.is_none(),
                    true,
                )
                .await;
                // a user `UserList#users` just created is already saved
                Some(planned.map_err(Fallback::after_write)?)
            }
        };
        let now = call.ctx.clock.now_naive();
        let (au_id, root_changed) = rdb::create_or_reactivate_account_user(
            pool,
            account.id,
            target_uid,
            role.id,
            root_id,
            &chain_ids,
            &user.workflow_state,
            now,
        )
        .await.map_err(Fallback::after_write)?;
        super::super::users::merge::refresh_root_ids(&call, target_uid, root_changed).await.map_err(Fallback::after_write)?;
        if let Some(notices) = notices {
            notices.write(pool, au_id, now).await.map_err(Fallback::after_write)?;
        }
        let membership_type = if role.name == "AccountAdmin" || role.name.is_empty() { "Account Admin".to_string() } else { role.name.clone() };
        let email = canvas_db::users::email(pool, target_uid).await.map_err(Fallback::after_write)?;
        enrollments.push(json!({"enrollment":{
            "id":au_id, "name":user.name, "role_id":role.id, "membership_type":membership_type,
            "workflow_state":"active", "user_id":target_uid, "type":"admin", "email":email,
        }}));
    }
    Ok(cache_buster(call.json(Value::Array(enrollments))))
}

/// User.new(name: a[:name] || a[:address]) uses User#last_name_first.
pub(crate) fn user_list_user_names(a: &crate::routes::users::user_list_v1::Resolved) -> Result<(String, String), Fallback> {
    let name = a.name.clone().unwrap_or_else(|| a.address.clone());
    let sortable = canvas_serializers::user::last_name_first(Some(&name), None, false);
    Ok((name, sortable))
}

/// A negotiated `Accept` (an XHR's, or a non-browser one) whose list
/// starts with JSON: `respond_to` picks `format.json`.
fn json_accept(headers: &axum::http::HeaderMap) -> bool {
    crate::api::format::negotiated_accept(headers)
        .is_some_and(|a| a.split(',').next().is_some_and(|t| t.trim().starts_with("application/json")))
}
