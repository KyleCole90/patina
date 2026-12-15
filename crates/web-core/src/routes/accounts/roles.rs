//! The part of `routes::accounts::roles` other areas use; the rest is in
//! rust/crates/web-accounts/src/routes/accounts/roles.rs.

use std::collections::HashMap;
use canvas_db::accounts_roles_rows::{self as rdb, RoleOverrideRow, RoleRow};
use canvas_db::accounts_rows::{self as adb, AccountRow};
use canvas_policy::Policy;
use canvas_policy::ids::AccountId;
use canvas_policy::registry::{AccountOnly, BaseRole, PERMISSIONS, PermissionDef};
use canvas_policy::Applies;
use canvas_serializers::{Need, Rows, time};
use serde_json::{Map, Value};
use crate::api::{Call, Fallback};
use crate::routes::accounts::{Perm, apply_test_mode_default_tz, build_account_json, view};

// ============================================================================
// Role label & `RoleOverride.permission_for` computation
// ============================================================================

pub fn role_label(role: &RoleRow) -> &str {
    if role.is_built_in() {
        match role.name.as_str() {
            "AccountAdmin" => "Account Admin",
            "StudentEnrollment" => "Student",
            "TeacherEnrollment" => "Teacher",
            "TaEnrollment" => "TA",
            "DesignerEnrollment" => "Designer",
            "ObserverEnrollment" => "Observer",
            other => other,
        }
    } else {
        &role.name
    }
}

/// CanvasCareer::Constants::Overrides, applied only for an account
/// context. Custom role names and the underlying role ids never change.
pub fn enrollment_label<'a>(career: bool, name: &str, label: &'a str) -> &'a str {
    match (career, name) {
        (true, "StudentEnrollment" | "StudentViewEnrollment") => "Learner",
        (true, "TeacherEnrollment") => "Instructor",
        (true, "TaEnrollment") => "Facilitator",
        _ => label,
    }
}

pub fn base_role_type_label(base: &str) -> Option<&'static str> {
    Some(match base {
        "StudentEnrollment" => "Student",
        "TeacherEnrollment" => "Teacher",
        "TaEnrollment" => "TA",
        "DesignerEnrollment" => "Designer",
        "ObserverEnrollment" => "Observer",
        _ => return None,
    })
}

pub fn is_manageable_perm(
    p: &Policy<'_>,
    account_id: AccountId,
    perm: &'static PermissionDef,
    base_role_filter: Option<BaseRole>,
    enabled_plugins: &[String],
) -> bool {
    let is_site_admin = account_id == p.site_admin();
    let is_root = p.is_root(account_id);
    match perm.account_only {
        Some(AccountOnly::SiteAdmin) if !is_site_admin => return false,
        Some(AccountOnly::Root) if !is_root => return false,
        _ => {}
    }
    if let Some(br) = base_role_filter {
        if !perm.available_to.contains(br) {
            return false;
        }
    }
    if let Some(allows) = perm.account_allows {
        if !allows(p, account_id) {
            return false;
        }
    }
    if let Some(plugin) = perm.enabled_for_plugin {
        if !enabled_plugins.iter().any(|s| s == plugin) {
            return false;
        }
    }
    true
}

pub type OverrideMap = HashMap<(i64, i64, String), RoleOverrideRow>;

/// Exact port of `RoleOverride.uncached_permission_for(account, perm, role, account)` + `permission_json`.
pub fn compute_permission_json(
    p: &Policy<'_>,
    account_id: AccountId,
    perm: &'static PermissionDef,
    role: &RoleRow,
    overrides: &OverrideMap,
) -> Option<Value> {
    let site_admin = p.site_admin();
    let base_role = BaseRole::parse(&role.base_role_type).unwrap_or(BaseRole::NoPermissions);
    let custom_site_admin_role = account_id != site_admin
        && role.account_id == Some(site_admin.0)
        && !role.is_built_in()
        && role.workflow_state != "deleted"
        && p.facts.custom_site_admin_roles.contains(&role.name);

    let account_allows = perm.account_allows.is_none_or(|f| f(p, account_id));
    if !account_allows {
        return None;
    }

    let mut enabled = if perm.true_for.contains(base_role) || custom_site_admin_role {
        Applies::BOTH
    } else {
        Applies::NONE
    };
    let mut locked = !perm.available_to.contains(base_role);
    let mut readonly = locked;
    let mut explicit = false;
    let mut prior_default = Applies::NONE;

    let account_only_blocked = match perm.account_only {
        Some(AccountOnly::Root) => !p.is_root(account_id),
        Some(AccountOnly::SiteAdmin) => account_id != site_admin,
        _ => false,
    };
    if account_only_blocked {
        enabled = Applies::NONE;
        return Some(format_permission_json(
            enabled,
            locked,
            readonly,
            explicit,
            prior_default,
            perm.group,
        ));
    }
    if locked {
        return Some(format_permission_json(
            enabled,
            locked,
            readonly,
            explicit,
            prior_default,
            perm.group,
        ));
    }

    // Walk overrides from most general (site admin, root) down to `account_id`
    let own_chain = p.chain(account_id);
    let include_site_admin = account_id == site_admin;
    let mut last_override = false;
    let mut hit_role_context = false;

    for acct in p.chain_with_site_admin(account_id).into_iter().rev() {
        last_override = acct == account_id;
        let row = (own_chain.contains(&acct) || include_site_admin)
            .then(|| overrides.get(&(acct.0, role.id, perm.name.to_string())))
            .flatten();

        locked = row.is_some_and(|r| r.locked);
        prior_default = enabled;

        match row {
            None => {
                if last_override {
                    if !enabled.self_ && enabled.descendants {
                        enabled = Applies::BOTH;
                    } else if enabled.self_ && !enabled.descendants {
                        enabled = Applies::NONE;
                    }
                }
            }
            Some(r) => {
                if last_override {
                    explicit = true;
                }
                let val = if r.enabled {
                    Applies {
                        self_: r.applies_to_self,
                        descendants: r.applies_to_descendants,
                    }
                } else {
                    Applies::NONE
                };
                if hit_role_context {
                    if !enabled.self_ && !enabled.descendants {
                        enabled = val;
                    }
                } else {
                    enabled = val;
                }
            }
        }
        hit_role_context |= acct == account_id;
        if locked || ((enabled.self_ || enabled.descendants) && hit_role_context) {
            break;
        }
    }

    if !last_override {
        prior_default = enabled;
        if locked {
            readonly = true;
        }
    }

    Some(format_permission_json(
        enabled,
        locked,
        readonly,
        explicit,
        prior_default,
        perm.group,
    ))
}

pub fn format_permission_json(
    enabled: Applies,
    locked: bool,
    readonly: bool,
    explicit: bool,
    prior_default: Applies,
    group: Option<&'static str>,
) -> Value {
    let is_enabled = enabled.self_ || enabled.descendants;
    let mut m = Map::new();
    m.insert("enabled".into(), is_enabled.into());
    m.insert("locked".into(), locked.into());
    m.insert("readonly".into(), readonly.into());
    m.insert("explicit".into(), explicit.into());
    if explicit {
        m.insert(
            "prior_default".into(),
            (prior_default.self_ || prior_default.descendants).into(),
        );
    }
    if let Some(g) = group {
        m.insert("group".into(), g.into());
    }
    if is_enabled {
        m.insert("applies_to_self".into(), enabled.self_.into());
        m.insert("applies_to_descendants".into(), enabled.descendants.into());
    }
    Value::Object(m)
}

/// Account#available_roles, in account then course order. This includes
/// custom roles inherited from parent accounts.
pub async fn available_roles_json(call: &Call, id: i64) -> Result<Vec<Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let account = adb::find_account(pool, id).await?.ok_or(Fallback::NOT_FOUND)?;
    let chain = adb::account_chain(pool, id).await?;
    let ids: Vec<_> = chain.into_iter().map(|a| a.id).collect();
    let mut roles = rdb::custom_roles_in_accounts(pool, &ids, &["active"]).await?;
    let builtins = rdb::built_in_roles(pool, account.resolved_root_account_id()).await?;
    roles.extend(
        builtins
            .into_iter()
            .filter(|r| r.name == "AccountAdmin" || r.is_course_role()),
    );
    roles.sort_by_key(|role| {
        let level = if role.is_course_role() && !role.is_built_in() {
            ids.iter().position(|id| Some(*id) == role.account_id)
        } else {
            None
        };
        (!role.is_account_role(), role.is_built_in(), level)
    });
    render_roles_json(call, &account, &roles, None).await
}

/// Build `role_json(@context, role, @current_user, session)` for a batch of roles.
pub async fn render_roles_json(
    call: &Call,
    account: &AccountRow,
    roles: &[RoleRow],
    add_base_label_for_base: Option<&str>,
) -> Result<Vec<Value>, Fallback> {
    if roles.is_empty() {
        return Ok(vec![]);
    }
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);

    // Load account_json rows for custom roles' accounts
    let role_acct_ids: Vec<i64> = roles.iter().filter_map(|r| r.account_id).collect();
    let need = Need {
        account_json: role_acct_ids,
        viewer: me,
        ..Need::default()
    };
    let mut rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    apply_test_mode_default_tz(call, &mut rows);

    let mut scope = rows.policy_scope(me, call.ctx.domain_root_account.id);
    scope.accounts.push(AccountId(account.id));
    scope.accounts.push(AccountId(account.resolved_root_account_id()));
    let mut perm = Perm::load(call, &scope).await?;

    let is_horizon = perm
        .ask(|p| p.horizon_account(AccountId(account.id)))
        .await?;

    let chain_ids: Vec<i64> = perm
        .ask(|p| p.chain_with_site_admin(AccountId(account.id)).into_iter().map(|a| a.0).collect())
        .await?;
    let role_ids: Vec<i64> = roles.iter().map(|r| r.id).collect();
    let override_rows = rdb::load_role_overrides(pool, &chain_ids, &role_ids).await?;
    let mut overrides: OverrideMap = HashMap::with_capacity(override_rows.len());
    for o in override_rows {
        overrides.insert((o.context_id, o.role_id, o.permission.clone()), o);
    }
    let plugins = rdb::enabled_plugins(pool).await?;

    perm.ask(|p| {
        let v = view(call, p, &rows);
        let acct_id = AccountId(account.id);
        let is_root = account.is_root();
        roles
            .iter()
            .map(|role| {
                let mut m = Map::new();
                m.insert("id".into(), role.id.into());
                m.insert("role".into(), role.name.clone().into());
                m.insert("label".into(), enrollment_label(is_horizon && role.is_built_in(), &role.name, role_label(role)).into());
                m.insert("last_updated_at".into(), time(Some(role.updated_at)));
                let brt = if role.is_built_in() && role.is_account_role() {
                    "AccountMembership"
                } else {
                    role.base_role_type.as_str()
                };
                m.insert("base_role_type".into(), brt.into());
                m.insert("workflow_state".into(), role.workflow_state.clone().into());
                m.insert("created_at".into(), time(Some(role.created_at)));

                let mut perms_map = Map::new();
                for pdef in PERMISSIONS {
                    if !is_manageable_perm(p, acct_id, pdef, None, &plugins) {
                        continue;
                    }
                    if pdef.name == "manage_developer_keys" && !is_root {
                        continue;
                    }
                    if let Some(pjson) = compute_permission_json(p, acct_id, pdef, role, &overrides)
                    {
                        perms_map.insert(pdef.name.into(), pjson);
                    }
                }
                m.insert("permissions".into(), Value::Object(perms_map));
                m.insert("is_account_role".into(), role.is_account_role().into());
                if let Some(aid) = role.account_id {
                    let aj = build_account_json(&v, aid, &[], false, 0)?;
                    m.insert("account".into(), Value::Object(aj));
                }
                if let Some(base) = add_base_label_for_base {
                    if let Some(lbl) = base_role_type_label(base) {
                        m.insert("base_role_type_label".into(), enrollment_label(is_horizon, base, lbl).into());
                    }
                }
                Ok(Value::Object(m))
            })
            .collect::<Result<Vec<Value>, Fallback>>()
    })
    .await?
}
