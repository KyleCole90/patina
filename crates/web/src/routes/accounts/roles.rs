//! `RoleOverridesController` API actions (`api_index`, `show`, `add_role`,
//! `update`, `remove_role`, `activate_role`, `manageable_permissions`) and
//! `PermissionsHelpController` (`help`, `groups`).

use std::collections::HashMap;
use std::sync::OnceLock;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::accounts_roles_rows::{self as rdb, RoleOverrideRow, RoleRow};
use canvas_db::accounts_rows::{self as adb, AccountRow};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use canvas_policy::registry::{AccountOnly, BaseRole, PERMISSIONS, PermissionDef};
use canvas_policy::Applies;
use canvas_serializers::{Need, Rows, time};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
use crate::routes::accounts::{
    Outcome, Perm, accept_language, apply_test_mode_default_tz, build_account_json, english,
    english_account, param_to_bool, require_user, resolve_account, ruby_array, status_json,
    strip_json, unauthorized, view,
};

const BASE_TYPES: &[&str] = &[
    "AccountAdmin",
    "AccountMembership",
    "StudentEnrollment",
    "TeacherEnrollment",
    "TaEnrollment",
    "DesignerEnrollment",
    "ObserverEnrollment",
    "NoPermissions",
];

const KNOWN_TYPES: &[&str] = &[
    "AccountAdmin",
    "AccountMembership",
    "StudentEnrollment",
    "TeacherEnrollment",
    "TaEnrollment",
    "DesignerEnrollment",
    "ObserverEnrollment",
    "NoPermissions",
    "StudentViewEnrollment",
    "NilEnrollment",
    "teacher",
    "ta",
    "designer",
    "student",
    "observer",
];

fn de_index_map<'de, D, V>(de: D) -> Result<indexmap::IndexMap<String, V>, D::Error>
where
    D: serde::Deserializer<'de>,
    V: serde::Deserialize<'de>,
{
    struct MapVisitor<V>(std::marker::PhantomData<V>);
    impl<'de, V: serde::Deserialize<'de>> serde::de::Visitor<'de> for MapVisitor<V> {
        type Value = indexmap::IndexMap<String, V>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a JSON object")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut out = indexmap::IndexMap::new();
            while let Some((k, v)) = map.next_entry()? {
                out.insert(k, v);
            }
            Ok(out)
        }
    }
    de.deserialize_map(MapVisitor(std::marker::PhantomData))
}

#[derive(Deserialize)]
pub(crate) struct Metadata {
    #[serde(deserialize_with = "de_index_map")]
    pub permissions: indexmap::IndexMap<String, PermMeta>,
    #[serde(deserialize_with = "de_index_map")]
    pub groups: indexmap::IndexMap<String, GroupMeta>,
    #[serde(deserialize_with = "de_index_map")]
    pub reports: indexmap::IndexMap<String, ReportMeta>,
}

#[derive(Deserialize)]
pub(crate) struct PermMeta {
    pub label: Option<String>,
    pub group: Option<String>,
    pub available_to: Vec<String>,
    pub true_for: Vec<String>,
    #[serde(default)]
    pub details: Option<Vec<Value>>,
    #[serde(default)]
    pub considerations: Option<Vec<Value>>,
    #[serde(default)]
    pub account_details: Option<Vec<Value>>,
    #[serde(default)]
    pub account_considerations: Option<Vec<Value>>,
    #[serde(default)]
    pub course_details: Option<Vec<Value>>,
    #[serde(default)]
    pub course_considerations: Option<Vec<Value>>,
}

#[derive(Deserialize)]
pub(crate) struct GroupMeta {
    pub label: Option<String>,
    pub subtitle: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    pub course_subtitle: Option<String>,
    #[serde(default)]
    pub details: Option<Vec<Value>>,
    #[serde(default)]
    pub considerations: Option<Vec<Value>>,
    #[serde(default)]
    pub account_details: Option<Vec<Value>>,
    #[serde(default)]
    pub account_considerations: Option<Vec<Value>>,
    #[serde(default)]
    pub course_details: Option<Vec<Value>>,
    #[serde(default)]
    pub course_considerations: Option<Vec<Value>>,
}

#[derive(Deserialize)]
pub(crate) struct ReportMeta {
    pub title: String,
    #[serde(deserialize_with = "de_index_map")]
    pub parameters: indexmap::IndexMap<String, ReportParamMeta>,
}

#[derive(Deserialize)]
pub(crate) struct ReportParamMeta {
    pub required: bool,
    pub description: Option<String>,
}

pub(crate) fn metadata() -> &'static Metadata {
    static META: OnceLock<Metadata> = OnceLock::new();
    META.get_or_init(|| {
        serde_json::from_str(include_str!("metadata.json")).expect("valid metadata.json")
    })
}

pub async fn api_index(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| api_index_action(call, account_id, lang)).await
}

pub async fn show(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| show_action(call, account_id, id, lang)).await
}

pub async fn add_role(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| add_role_action(call, account_id, lang)).await
}

pub async fn update(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| update_action(call, account_id, id, lang)).await
}

pub async fn remove_role(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        remove_role_action(call, account_id, id, lang)
    })
    .await
}

pub async fn activate_role(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        activate_role_action(call, account_id, id, lang)
    })
    .await
}

pub async fn manageable_permissions(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        manageable_permissions_action(call, account_id, lang)
    })
    .await
}

pub async fn permissions_help(
    State(app): State<AppState>,
    Path((context_type, permission)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        permissions_help_action(call, context_type, permission, lang)
    })
    .await
}

pub async fn permissions_groups(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| permissions_groups_action(call, lang)).await
}

// ============================================================================
// Role label & `RoleOverride.permission_for` computation
// ============================================================================

pub(crate) fn role_label(role: &RoleRow) -> &str {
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
fn enrollment_label<'a>(career: bool, name: &str, label: &'a str) -> &'a str {
    match (career, name) {
        (true, "StudentEnrollment" | "StudentViewEnrollment") => "Learner",
        (true, "TeacherEnrollment") => "Instructor",
        (true, "TaEnrollment") => "Facilitator",
        _ => label,
    }
}

fn permission_label<'a>(career: bool, name: &str, label: &'a str) -> &'a str {
    if !career {
        return label;
    }
    match name {
        "manage_students" => "Manage learners for the course",
        "add_student_to_course" => "Add Learners to courses",
        "remove_student_from_course" => "Remove Learners from courses",
        "add_teacher_to_course" => "Add Instructors to courses",
        "remove_teacher_from_course" => "Remove Instructors from courses",
        "add_ta_to_course" => "Add Facilitators to courses",
        "remove_ta_from_course" => "Remove Facilitators from courses",
        "view_group_pages" => "View the group pages of all learner groups",
        "view_students_in_need" => "Learners in Need of Attention",
        "view_students_in_need_in_course" => "Intelligent Insights - Learners in Need of Attention - Course Level",
        "generate_observer_pairing_code" => "Users - generate observer pairing codes for learners",
        "proxy_assignment_submission" => "Instructors can submit on behalf of learners",
        "create_collaborations" => "Create learner collaborations",
        _ => label,
    }
}

#[cfg(test)]
mod table_tests {
    #[test]
    fn permissions_cover_registry() {
        let metadata = super::metadata();
        for permission in super::PERMISSIONS {
            assert!(metadata.permissions.contains_key(permission.name), "{}", permission.name);
        }
    }
}

fn base_role_type_label(base: &str) -> Option<&'static str> {
    Some(match base {
        "StudentEnrollment" => "Student",
        "TeacherEnrollment" => "Teacher",
        "TaEnrollment" => "TA",
        "DesignerEnrollment" => "Designer",
        "ObserverEnrollment" => "Observer",
        _ => return None,
    })
}

pub(crate) fn is_manageable_perm(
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

type OverrideMap = HashMap<(i64, i64, String), RoleOverrideRow>;

/// Exact port of `RoleOverride.uncached_permission_for(account, perm, role, account)` + `permission_json`.
pub(crate) fn compute_permission_json(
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

fn format_permission_json(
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
pub(crate) async fn available_roles_json(call: &Call, id: i64) -> Result<Vec<Value>, Fallback> {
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
pub(crate) async fn render_roles_json(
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

/// `RoleOverridesController#require_role`.
async fn find_context_role(
    pool: &canvas_db::PgPool,
    account: &AccountRow,
    raw_id: &str,
) -> Result<Option<RoleRow>, Fallback> {
    let raw = strip_json(raw_id);
    let chain_ids: Vec<i64> = adb::account_chain(pool, account.id)
        .await?
        .into_iter()
        .map(|a| a.id)
        .collect();

    // 1. Try by numeric id (`@context.get_role_by_id`)
    if !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()) {
        if let Ok(rid) = raw.parse::<i64>() {
            if let Some(r) = rdb::find_role_by_id(pool, rid).await? {
                if r.workflow_state != "deleted"
                    && (r.is_built_in()
                        || r.account_id == Some(account.id)
                        || r.account_id.is_some_and(|aid| chain_ids.contains(&aid)))
                {
                    return Ok(Some(r));
                }
            }
        }
    }

    // 2. Try by name (`@context.get_role_by_name`)
    let root_id = account.resolved_root_account_id();
    let built_ins = rdb::built_in_roles(pool, root_id).await?;
    if let Some(b) = built_ins.into_iter().find(|r| r.name == raw) {
        return Ok(Some(b));
    }
    let matches = rdb::find_custom_roles_by_name(pool, &chain_ids, raw).await?;
    let n = chain_ids.len();
    let best = matches.into_iter().min_by_key(|r| {
        let active_rank = if r.workflow_state == "active" { 0 } else { n };
        let pos = r
            .account_id
            .and_then(|aid| chain_ids.iter().position(|&id| id == aid))
            .unwrap_or(n);
        active_rank + pos
    });
    Ok(best)
}

async fn authorize_manage_roles(call: &Call, account: &AccountRow) -> Result<bool, Fallback> {
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    perm.ask(|p| {
        p.grants(
            p.account(AccountId(account.id)),
            Some(UserId(me)),
            "manage_role_overrides",
        )
    })
    .await
}

// ============================================================================
// `GET /api/v1/accounts/:account_id/roles`
// ============================================================================

async fn api_index_action(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    english_account(&call, account.id).await?;
    if !authorize_manage_roles(&call, &account).await? {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let mut states: Vec<String> = ruby_array(&call.params, "state")
        .unwrap_or_default()
        .into_iter()
        .filter(|s| matches!(s.as_str(), "active" | "inactive"))
        .collect();
    if states.is_empty() {
        states.push("active".into());
    }
    let state_refs: Vec<&str> = states.iter().map(String::as_str).collect();

    let mut roles: Vec<RoleRow> = Vec::new();
    if state_refs.contains(&"active") {
        let built_ins = rdb::built_in_roles(pool, account.resolved_root_account_id()).await?;
        roles.extend(built_ins.into_iter().filter(|r| r.is_visible_built_in()));
    }

    let show_inherited = param_to_bool(call.params.value("show_inherited"))?;
    let account_ids = if show_inherited {
        adb::account_chain(pool, account.id)
            .await?
            .into_iter()
            .map(|a| a.id)
            .collect()
    } else {
        vec![account.id]
    };
    let custom = rdb::custom_roles_in_accounts(pool, &account_ids, &state_refs).await?;
    roles.extend(custom);

    let Some(page) = Page::from_params(&call.params, roles.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let slice = page.slice(&roles);
    let body = render_roles_json(&call, &account, slice, None).await?;
    let base = format!("{}/api/v1/accounts/{}/roles", call.origin, account.id);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

// ============================================================================
// `GET /api/v1/accounts/:account_id/roles/:id`
// ============================================================================

async fn show_action(
    call: Call,
    raw_account: String,
    raw_id: String,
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
    let Some(role) = find_context_role(pool, &account, &raw_id).await? else {
        return Ok(status_json(
            &call,
            StatusCode::NOT_FOUND,
            json!({ "message": "role not found" }),
        ));
    };
    if !authorize_manage_roles(&call, &account).await? {
        return Ok(unauthorized(&call));
    }

    let mut list = render_roles_json(&call, &account, &[role], None).await?;
    Ok(call.json(list.pop().unwrap_or(Value::Null)))
}

// ============================================================================
// `POST /api/v1/accounts/:account_id/roles` (`add_role`)
// ============================================================================

async fn add_role_action(call: Call, raw_account: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    english_account(&call, account.id).await?;
    if !authorize_manage_roles(&call, &account).await? {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let label = call.params.get("label").filter(|s| !s.trim().is_empty());
    let name = label.or_else(|| call.params.get("role")).unwrap_or("");
    if name.trim().is_empty() {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "message": "missing required parameter 'role'" }),
        ));
    }

    let root_id = account.resolved_root_account_id();
    let chain_ids: Vec<i64> = adb::account_chain(pool, account.id)
        .await?
        .into_iter()
        .map(|a| a.id)
        .collect();
    let built_ins = rdb::built_in_roles(pool, root_id).await?;
    let active_custom = rdb::custom_roles_in_accounts(pool, &chain_ids, &["active"]).await?;

    let used_names_hit = built_ins.iter().any(|r| r.name == name)
        || active_custom.iter().any(|r| r.name == name);
    if used_names_hit {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "message": format!("role name {name} already in use") }),
        ));
    }

    let base_role_type = call
        .params
        .get("base_role_type")
        .unwrap_or("AccountMembership");

    // Role validations
    let mut errs = Map::new();
    if !BASE_TYPES.contains(&base_role_type) {
        errs.insert(
            "base_role_type".into(),
            json!([{ "attribute": "base_role_type", "type": "is invalid", "message": "is invalid" }]),
        );
    }
    if KNOWN_TYPES.contains(&name) {
        errs.insert(
            "name".into(),
            json!([{ "attribute": "name", "type": "is reserved", "message": "is reserved" }]),
        );
    }
    if built_ins.iter().any(|r| role_label(r) == name)
        || rdb::active_role_with_name_exists(pool, account.id, name, None).await?
    {
        errs.insert(
            "label".into(),
            json!([{ "attribute": "label", "type": "A role with this name already exists", "message": "A role with this name already exists" }]),
        );
    }
    if !errs.is_empty() {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "errors": Value::Object(errs) }),
        ));
    }

    let now = call.ctx.clock.now_naive();
    let mut role = rdb::create_role(pool, name, base_role_type, account.id, root_id, now).await?;

    if let Some(err_msg) = apply_permissions_param(&call, &account, &role).await? {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "message": err_msg }),
        ));
    }
    // Reload updated_at if overrides touched the role
    if let Some(reloaded) = rdb::find_role_by_id(pool, role.id).await? {
        role = reloaded;
    }

    let mut list = render_roles_json(&call, &account, &[role], Some(base_role_type))
        .await
        .map_err(crate::api::Fallback::after_write)?;
    Ok(call.json(list.pop().unwrap_or(Value::Null)))
}

// ============================================================================
// `PUT /api/v1/accounts/:account_id/roles/:id` (`update`)
// ============================================================================

async fn update_action(
    call: Call,
    raw_account: String,
    raw_id: String,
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
    let Some(mut role) = find_context_role(pool, &account, &raw_id).await? else {
        return Ok(status_json(
            &call,
            StatusCode::NOT_FOUND,
            json!({ "message": "role not found" }),
        ));
    };
    if !authorize_manage_roles(&call, &account).await? {
        return Ok(unauthorized(&call));
    }

    if let Some(new_label) = call.params.get("label").filter(|s| !s.trim().is_empty()) {
        if role_label(&role) != new_label {
            if role.is_built_in() {
                return Ok(status_json(
                    &call,
                    StatusCode::BAD_REQUEST,
                    json!({ "message": "cannot update the 'label' for a built-in role" }),
                ));
            }
            if role.account_id != Some(account.id) {
                return Ok(status_json(
                    &call,
                    StatusCode::BAD_REQUEST,
                    json!({ "message": "cannot update the 'label' for an inherited role" }),
                ));
            }
            let built_ins = rdb::built_in_roles(pool, account.resolved_root_account_id()).await?;
            let mut errs = Map::new();
            if KNOWN_TYPES.contains(&new_label) {
                errs.insert(
                    "name".into(),
                    json!([{ "attribute": "name", "type": "is reserved", "message": "is reserved" }]),
                );
            }
            if built_ins.iter().any(|r| role_label(r) == new_label)
                || rdb::active_role_with_name_exists(pool, account.id, new_label, Some(role.id))
                    .await?
            {
                errs.insert(
                    "label".into(),
                    json!([{ "attribute": "label", "type": "A role with this name already exists", "message": "A role with this name already exists" }]),
                );
            }
            if !errs.is_empty() {
                return Ok(status_json(
                    &call,
                    StatusCode::BAD_REQUEST,
                    json!({ "errors": Value::Object(errs) }),
                ));
            }
            role = rdb::update_role_name(pool, role.id, new_label, call.ctx.clock.now_naive())
                .await?;
        }
    }

    if let Some(err_msg) = apply_permissions_param(&call, &account, &role).await? {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "message": err_msg }),
        ));
    }
    if let Some(reloaded) = rdb::find_role_by_id(pool, role.id).await? {
        role = reloaded;
    }

    let mut list = render_roles_json(&call, &account, &[role], None).await?;
    Ok(call.json(list.pop().unwrap_or(Value::Null)))
}

/// `RoleOverridesController#set_permissions_for`. Returns `Ok(Some(err_msg))` on `BadPermissionSettingError`.
async fn apply_permissions_param(
    call: &Call,
    account: &AccountRow,
    role: &RoleRow,
) -> Result<Option<String>, Fallback> {
    let Some(Param::Hash(perms_param)) = call.params.value("permissions") else {
        return Ok(None);
    };
    if perms_param.is_empty() {
        return Ok(None);
    }

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id), AccountId(account.resolved_root_account_id())],
        ..Default::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    let plugins = rdb::enabled_plugins(pool).await?;

    let base_filter = if role.is_course_role() {
        BaseRole::parse(&role.base_role_type)
    } else {
        None
    };

    let manageable: Vec<&'static PermissionDef> = perm
        .ask(|p| {
            PERMISSIONS
                .iter()
                .filter(|pd| is_manageable_perm(p, AccountId(account.id), pd, base_filter, &plugins))
                .collect()
        })
        .await?;

    let existing_overrides = rdb::load_role_overrides(pool, &[account.id], &[role.id]).await?;
    let existing_enabled: HashMap<String, bool> = existing_overrides
        .into_iter()
        .map(|o| (o.permission, o.enabled))
        .collect();

    struct TargetPerm {
        name: &'static str,
        disable_locking: bool,
        currently: Option<bool>,
    }
    let mut grouped: HashMap<&str, Vec<TargetPerm>> = HashMap::new();
    for pd in manageable {
        grouped.entry(pd.name).or_default().push(TargetPerm {
            name: pd.name,
            disable_locking: pd.group.is_some(),
            currently: None,
        });
        if let Some(g) = pd.group {
            grouped.entry(g).or_default().push(TargetPerm {
                name: pd.name,
                disable_locking: false,
                currently: existing_enabled.get(pd.name).copied(),
            });
        }
    }

    // Validate all entries BEFORE mutating DB (transactional semantics for BadPermissionSettingError)
    struct Op {
        name: &'static str,
        override_val: Option<bool>,
        locked: Option<bool>,
        applies_to_self: Option<bool>,
        applies_to_descendants: Option<bool>,
    }
    let mut ops = Vec::new();
    for (key, val) in perms_param {
        let Param::Hash(updates) = val else {
            continue;
        };
        if param_to_bool(updates.get("readonly"))? {
            continue;
        }
        let Some(targets) = grouped.get(key.as_str()) else {
            continue;
        };
        if targets.is_empty() {
            continue;
        }

        let locked = if let Some(lv) = updates.get("locked") {
            if targets.iter().any(|t| t.disable_locking) {
                return Ok(Some(
                    "Cannot change locked status on granular permission".into(),
                ));
            }
            Some(param_to_bool(Some(lv))?)
        } else {
            None
        };

        let explicit_val = param_to_bool(updates.get("explicit"))?;
        let override_val = if updates.contains_key("enabled") && explicit_val {
            Some(param_to_bool(updates.get("enabled"))?)
        } else {
            None
        };

        let applies_to_self = updates
            .get("applies_to_self")
            .map(|v| param_to_bool(Some(v)))
            .transpose()?;
        let applies_to_descendants = updates
            .get("applies_to_descendants")
            .map(|v| param_to_bool(Some(v)))
            .transpose()?;

        if applies_to_self == Some(false) && applies_to_descendants == Some(false) {
            return Ok(Some("Permission must be enabled for someone".into()));
        }

        for t in targets {
            let perm_override = if explicit_val && override_val.is_none() {
                t.currently
            } else {
                override_val
            };
            ops.push(Op {
                name: t.name,
                override_val: perm_override,
                locked,
                applies_to_self,
                applies_to_descendants,
            });
        }
    }

    let now = call.ctx.clock.now_naive();
    let root_id = account.resolved_root_account_id();
    for op in ops {
        rdb::manage_role_override(
            pool,
            account.id,
            root_id,
            role.id,
            op.name,
            op.override_val,
            op.locked,
            op.applies_to_self,
            op.applies_to_descendants,
            now,
        )
        .await?;
    }
    Ok(None)
}

// ============================================================================
// `DELETE /api/v1/accounts/:account_id/roles/:id` (`remove_role`)
// ============================================================================

async fn remove_role_action(
    call: Call,
    raw_account: String,
    raw_id: String,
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
    let Some(role) = find_context_role(pool, &account, &raw_id).await? else {
        return Ok(status_json(
            &call,
            StatusCode::NOT_FOUND,
            json!({ "message": "role not found" }),
        ));
    };
    if !authorize_manage_roles(&call, &account).await? {
        return Ok(unauthorized(&call));
    }

    if role.workflow_state == "inactive" {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "message": "Cannot deactivate an already inactive role" }),
        ));
    }
    if role.is_built_in() {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "message": "Cannot remove a built-in role" }),
        ));
    }
    if role.account_id != Some(account.id) {
        return Ok(call.error(ApiError::NotFound));
    }

    let updated =
        rdb::update_role_state(pool, role.id, "inactive", call.ctx.clock.now_naive()).await?;
    let mut list = render_roles_json(&call, &account, &[updated], None)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    Ok(call.json(list.pop().unwrap_or(Value::Null)))
}

// ============================================================================
// `POST /api/v1/accounts/:account_id/roles/:id/activate` (`activate_role`)
// ============================================================================

async fn activate_role_action(
    call: Call,
    raw_account: String,
    raw_id: String,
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
    let Some(role) = find_context_role(pool, &account, &raw_id).await? else {
        return Ok(status_json(
            &call,
            StatusCode::NOT_FOUND,
            json!({ "message": "role not found" }),
        ));
    };
    if !authorize_manage_roles(&call, &account).await? {
        return Ok(unauthorized(&call));
    }

    if rdb::active_role_with_name_exists(pool, account.id, &role.name, None).await? {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "message": "An active role already exists with that name" }),
        ));
    }
    if role.workflow_state != "inactive" {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "message": "Role not found" }),
        ));
    }

    let updated =
        rdb::update_role_state(pool, role.id, "active", call.ctx.clock.now_naive()).await?;
    let mut list = render_roles_json(&call, &account, &[updated], None)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    Ok(call.json(list.pop().unwrap_or(Value::Null)))
}

// ============================================================================
// `GET /api/v1/accounts/:account_id/roles/permissions` (`manageable_permissions`)
// ============================================================================

async fn manageable_permissions_action(
    call: Call,
    raw_account: String,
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
    if !authorize_manage_roles(&call, &account).await? {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id), AccountId(account.resolved_root_account_id())],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let is_horizon = perm.ask(|p| p.horizon_account(AccountId(account.id))).await?;
    let plugins = rdb::enabled_plugins(pool).await?;
    let manageable: Vec<&'static PermissionDef> = perm
        .ask(|p| {
            PERMISSIONS
                .iter()
                .filter(|pd| is_manageable_perm(p, AccountId(account.id), pd, None, &plugins))
                .collect()
        })
        .await?;

    let meta = metadata();
    let search = call
        .params
        .get("search_term")
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_lowercase());

    let mut out = Vec::new();
    for pd in manageable {
        let pm = &meta.permissions[pd.name];
        let label = permission_label(is_horizon, pd.name, pm.label.as_deref().unwrap_or(""));
        let group_label = pm
            .group
            .as_deref()
            .and_then(|g| meta.groups.get(g))
            .and_then(|gm| gm.label.as_deref());

        if let Some(ref needle) = search {
            let matches = pd.name.contains(needle.as_str())
                || label.to_lowercase().contains(needle.as_str())
                || pm
                    .group
                    .as_deref()
                    .is_some_and(|g| g.to_lowercase().contains(needle.as_str()))
                || group_label.is_some_and(|gl| gl.to_lowercase().contains(needle.as_str()));
            if !matches {
                continue;
            }
        }

        let mut obj = Map::new();
        obj.insert("key".into(), pd.name.into());
        obj.insert("label".into(), label.into());
        obj.insert("available_to".into(), json!(pm.available_to));
        obj.insert("true_for".into(), json!(pm.true_for));
        if let Some(ref g) = pm.group {
            obj.insert("group".into(), g.clone().into());
            obj.insert(
                "group_label".into(),
                group_label.map_or(Value::Null, |s| s.into()),
            );
        }
        out.push(Value::Object(obj));
    }

    Ok(call.json(Value::Array(out)))
}

// ============================================================================
// `GET /api/v1/permissions/:context_type/:permission/help` & `/groups`
// ============================================================================

async fn permissions_help_action(
    call: Call,
    context_type: String,
    raw_permission: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let perm_name = strip_json(&raw_permission);
    let meta = metadata();
    let is_course = context_type.eq_ignore_ascii_case("course");

    let (details, considerations) = if let Some(pm) = meta.permissions.get(perm_name) {
        if is_course {
            (
                pm.course_details.as_ref().or(pm.details.as_ref()),
                pm.course_considerations
                    .as_ref()
                    .or(pm.considerations.as_ref()),
            )
        } else {
            (
                pm.account_details.as_ref().or(pm.details.as_ref()),
                pm.account_considerations
                    .as_ref()
                    .or(pm.considerations.as_ref()),
            )
        }
    } else if let Some(gm) = meta.groups.get(perm_name) {
        if is_course {
            (
                gm.course_details.as_ref().or(gm.details.as_ref()),
                gm.course_considerations
                    .as_ref()
                    .or(gm.considerations.as_ref()),
            )
        } else {
            (
                gm.account_details.as_ref().or(gm.details.as_ref()),
                gm.account_considerations
                    .as_ref()
                    .or(gm.considerations.as_ref()),
            )
        }
    } else {
        return Ok(call.error(ApiError::NotFound));
    };

    Ok(call.json(json!({
        "details": details.cloned().unwrap_or_default(),
        "considerations": considerations.cloned().unwrap_or_default()
    })))
}

async fn permissions_groups_action(call: Call, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let meta = metadata();
    let mut out = Map::new();
    for (k, gm) in &meta.groups {
        out.insert(
            k.clone(),
            json!({
                "label": gm.label,
                "subtitle": gm.subtitle
            }),
        );
    }
    Ok(call.json(Value::Object(out)))
}

const ADMIN_TOOL_PERMS: &[&str] = &[
    "undelete_courses",
    "view_course_changes",
    "view_grade_changes",
    "view_notifications",
];

const ENROLLMENT_TYPE_NAMES: &[&str] = &[
    "StudentEnrollment",
    "TeacherEnrollment",
    "TaEnrollment",
    "DesignerEnrollment",
    "ObserverEnrollment",
];

/// Data needed to build `ENV` for `RoleOverridesController#index` (`GET /accounts/:id/permissions`).
pub(crate) struct PermissionsPageEnv {
    pub account_roles: Vec<Value>,
    pub course_roles: Vec<Value>,
    pub account_permissions: Vec<Value>,
    pub course_permissions: Vec<Value>,
    pub permission_groups: Map<String, Value>,
    pub is_site_admin: bool,
}

/// Build `ACCOUNT_ROLES`, `COURSE_ROLES`, `ACCOUNT_PERMISSIONS`, `COURSE_PERMISSIONS`,
/// and `PERMISSION_GROUPS` for `GET /accounts/:account_id/permissions`.
pub(crate) async fn build_permissions_page_env(
    ctx: &crate::ctx::Ctx,
    origin: &str,
    account: &AccountRow,
    site_admin_id: i64,
    me: i64,
) -> Result<PermissionsPageEnv, Fallback> {
    let pool = ctx.app.db.default_pool();
    let root_id = account.resolved_root_account_id();

    let built_in = rdb::built_in_roles(pool, root_id).await?;
    let chain_rows = adb::account_chain(pool, account.id).await?;
    let chain_ids: Vec<i64> = chain_rows.iter().map(|a| a.id).collect();
    let custom = rdb::custom_roles_in_accounts(pool, &chain_ids, &["active"]).await?;

    let mut account_roles_rows: Vec<RoleRow> = Vec::new();
    let mut course_roles_rows: Vec<RoleRow> = Vec::new();
    // Match `Account#available_account_roles` and `Account#available_course_roles`:
    // active custom roles first (by account chain position, then id), then built-in roles
    // in `Role.built_in_course_roles` order (`Student`, `Teacher`, `TA`, `Designer`, `Observer`).
    let mut custom_sorted = custom;
    custom_sorted.sort_by_key(|r| {
        let pos = r
            .account_id
            .and_then(|aid| chain_ids.iter().position(|&c| c == aid))
            .unwrap_or(usize::MAX);
        (pos, r.id)
    });
    for r in custom_sorted {
        if r.workflow_state != "active" {
            continue;
        }
        if r.is_account_role() {
            account_roles_rows.push(r);
        } else if ENROLLMENT_TYPE_NAMES.contains(&r.base_role_type.as_str()) {
            course_roles_rows.push(r);
        }
    }
    if let Some(admin_bi) = built_in.iter().find(|r| r.name == "AccountAdmin") {
        account_roles_rows.push(admin_bi.clone());
    }
    for &bi_name in ENROLLMENT_TYPE_NAMES {
        if let Some(bi) = built_in.iter().find(|r| r.name == bi_name) {
            course_roles_rows.push(bi.clone());
        }
    }

    let all_roles: Vec<&RoleRow> = account_roles_rows
        .iter()
        .chain(course_roles_rows.iter())
        .collect();
    let role_acct_ids: Vec<i64> = all_roles.iter().filter_map(|r| r.account_id).collect();
    let need = Need {
        account_json: role_acct_ids,
        viewer: Some(me),
        ..Need::default()
    };
    let mut rows = Rows::load(pool, &need, ctx.domain_root_account.id).await?;
    if ctx.app.test_mode {
        for a in rows.account_details.values_mut() {
            if a.root_account_id == 0 && a.default_time_zone.is_none() {
                a.default_time_zone = Some("UTC".into());
            }
        }
    }

    let mut scope = rows.policy_scope(Some(me), ctx.domain_root_account.id);
    scope.accounts.extend([
        AccountId(account.id),
        AccountId(root_id),
        AccountId(site_admin_id),
        AccountId(ctx.domain_root_account.id),
    ]);
    let facts = canvas_policy::enrollment_facts::load_groups(pool, &scope).await?;
    let fenv = canvas_flags::Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: Some(site_admin_id),
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let mut pflags = crate::policy_flags::PolicyFlags::new(&ctx.app.flags);
    let now = ctx.clock.now_naive();

    let (is_horizon, is_site_admin, policy_chain_ids) = pflags
        .settle(&fenv, |f| {
            let p = Policy::new(&facts, f, now);
            (
                p.horizon_account(AccountId(account.id)),
                p.grants(p.account(AccountId(site_admin_id)), Some(UserId(me)), "manage_role_overrides"),
                p.chain_with_site_admin(AccountId(account.id))
                    .into_iter()
                    .map(|a| a.0)
                    .collect::<Vec<_>>(),
            )
        })
        .await
        .map_err(crate::routes::courses::flag_error)?;

    let role_ids: Vec<i64> = all_roles.iter().map(|r| r.id).collect();
    let override_rows = rdb::load_role_overrides(pool, &policy_chain_ids, &role_ids).await?;
    let mut overrides: OverrideMap = HashMap::with_capacity(override_rows.len());
    for o in override_rows {
        overrides.insert((o.context_id, o.role_id, o.permission.clone()), o);
    }
    let plugins = rdb::enabled_plugins(pool).await?;

    let meta = metadata();
    let (account_roles, course_roles, account_permissions, course_permissions) = pflags
        .settle(&fenv, |f| {
            let p = Policy::new(&facts, f, now);
            let v = canvas_serializers::View {
                p: &p,
                rows: &rows,
                viewer: Some(me),
                domain_root: ctx.domain_root_account.id,
                origin,
            };
            let acct_id = AccountId(account.id);
            let is_root = account.is_root();

            let render_batch = |batch: &[RoleRow]| -> Result<Vec<Value>, Fallback> {
                batch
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
                            if !is_manageable_perm(&p, acct_id, pdef, None, &plugins) {
                                continue;
                            }
                            if pdef.name == "manage_developer_keys" && !is_root {
                                continue;
                            }
                            if let Some(pjson) = compute_permission_json(&p, acct_id, pdef, role, &overrides) {
                                perms_map.insert(pdef.name.into(), pjson);
                            }
                        }
                        m.insert("permissions".into(), Value::Object(perms_map));
                        m.insert("is_account_role".into(), role.is_account_role().into());
                        if let Some(aid) = role.account_id {
                            let aj = build_account_json(&v, aid, &[], false, 0)?;
                            m.insert("account".into(), Value::Object(aj));
                        }
                        Ok(Value::Object(m))
                    })
                    .collect()
            };

            let acc_r = render_batch(&account_roles_rows)?;
            let crs_r = render_batch(&course_roles_rows)?;

            // Build `account_permissions(@context)` and `course_permissions(@context)`
            let mut acc_sa: Vec<Value> = Vec::new();
            let mut acc_ac: Vec<Value> = Vec::new();
            let mut acc_at: Vec<Value> = Vec::new();
            let mut acc_co: Vec<Value> = Vec::new();

            let mut crs_sa: Vec<Value> = Vec::new();
            let mut crs_ac: Vec<Value> = Vec::new();
            let mut crs_co: Vec<Value> = Vec::new();

            for pdef in PERMISSIONS {
                if !is_manageable_perm(&p, acct_id, pdef, None, &plugins) {
                    continue;
                }
                let pm = &meta.permissions[pdef.name];
                let label = permission_label(is_horizon, pdef.name, pm.label.as_deref().unwrap_or(""));
                let make_entry = || {
                    let mut h = Map::new();
                    h.insert("label".into(), label.into());
                    h.insert("permission_name".into(), pdef.name.into());
                    if let Some(ref g) = pm.group {
                        h.insert("granular_permission_group".into(), g.clone().into());
                    }
                    Value::Object(h)
                };

                // account_permissions
                if is_root || pdef.name != "manage_developer_keys" {
                    let entry = make_entry();
                    match pdef.account_only {
                        Some(AccountOnly::SiteAdmin) => acc_sa.push(entry),
                        Some(_) if ADMIN_TOOL_PERMS.contains(&pdef.name) => acc_at.push(entry),
                        Some(_) => acc_ac.push(entry),
                        None => acc_co.push(entry),
                    }
                }

                // course_permissions
                let is_course_perm = pm
                    .available_to
                    .iter()
                    .any(|r| ENROLLMENT_TYPE_NAMES.contains(&r.as_str()));
                if is_course_perm {
                    let entry = make_entry();
                    match pdef.account_only {
                        Some(AccountOnly::SiteAdmin) => crs_sa.push(entry),
                        Some(_) => crs_ac.push(entry),
                        None => crs_co.push(entry),
                    }
                }
            }

            let sort_group = |v: &mut Vec<Value>| {
                v.sort_by(|a, b| {
                    let la = a.get("label").and_then(Value::as_str).unwrap_or("");
                    let lb = b.get("label").and_then(Value::as_str).unwrap_or("");
                    la.cmp(lb)
                });
            };
            for v in [&mut acc_sa, &mut acc_ac, &mut acc_at, &mut acc_co, &mut crs_sa, &mut crs_ac, &mut crs_co] {
                sort_group(v);
            }

            let mut acc_groups = Vec::new();
            if !acc_sa.is_empty() {
                acc_groups.push(json!({ "group_name": "Site Admin Permissions", "group_permissions": acc_sa, "context_type": "Siteadmin" }));
            }
            if !acc_ac.is_empty() {
                acc_groups.push(json!({ "group_name": "Account Permissions", "group_permissions": acc_ac, "context_type": "Account" }));
            }
            if !acc_at.is_empty() {
                acc_groups.push(json!({ "group_name": "Admin Tools", "group_permissions": acc_at }));
            }
            if !acc_co.is_empty() {
                acc_groups.push(json!({ "group_name": "Course & Account Permissions", "group_permissions": acc_co, "context_type": "Course" }));
            }

            let mut crs_groups = Vec::new();
            if !crs_sa.is_empty() {
                crs_groups.push(json!({ "group_name": "Site Admin Permissions", "group_permissions": crs_sa, "context_type": "Siteadmin" }));
            }
            if !crs_ac.is_empty() {
                crs_groups.push(json!({ "group_name": "Account Permissions", "group_permissions": crs_ac, "context_type": "Account" }));
            }
            if !crs_co.is_empty() {
                crs_groups.push(json!({ "group_name": "Course & Account Permissions", "group_permissions": crs_co, "context_type": "Course" }));
            }

            Ok::<_, Fallback>((acc_r, crs_r, acc_groups, crs_groups))
        })
        .await
        .map_err(crate::routes::courses::flag_error)??;

    let mut permission_groups = Map::new();
    for (k, gm) in &meta.groups {
        let mut g = Map::new();
        let label = match (is_horizon, k.as_str()) {
            (true, "manage_course_student_enrollments") => Some("Users - Learners"),
            (true, "manage_course_teacher_enrollments") => Some("Users - Instructors"),
            (true, "manage_course_ta_enrollments") => Some("Users - Facilitators"),
            _ => gm.label.as_deref(),
        };
        g.insert("label".into(), json!(label));
        g.insert("subtitle".into(), gm.subtitle.clone().map_or(Value::Null, Value::String));
        if let Some(ref cs) = gm.course_subtitle {
            g.insert("course_subtitle".into(), Value::String(cs.clone()));
        }
        permission_groups.insert(k.clone(), Value::Object(g));
    }

    Ok(PermissionsPageEnv {
        account_roles,
        course_roles,
        account_permissions,
        course_permissions,
        permission_groups,
        is_site_admin,
    })
}

// Additions to `rust/crates/web/src/routes/accounts/roles.rs`:
// - `check_account_permission`: `GET /api/v1/accounts/{account_id}/permissions/{permission}`
// - `web_create`: `POST /accounts/{account_id}/{permissions,role_overrides}`
// - `web_add_role`: `POST /accounts/{account_id}/{permissions,role_overrides}/add_role`
// - `web_remove_role`: `DELETE /accounts/{account_id}/{permissions,role_overrides}/remove_role`

pub async fn check_account_permission(
    State(app): State<AppState>,
    Path((account_id, permission)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        check_account_permission_action(call, account_id, permission, lang)
    })
    .await
}

async fn check_account_permission_action(
    call: Call,
    raw_account: String,
    raw_permission: String,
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
    let perm_name = strip_json(&raw_permission);
    if perm_name != "manage_catalog" {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "message": "Permission not found" }),
        ));
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let granted = perm
        .ask(|p| p.grants(p.account(AccountId(account.id)), Some(UserId(me)), "manage_catalog"))
        .await?;
    Ok(call.json(json!({
        "permission": perm_name,
        "granted": granted,
    })))
}

fn permissions_redirect_url(call: &Call, account_id: i64) -> String {
    match call.params.get("account_roles").filter(|s| !s.is_empty()) {
        Some(v) => format!("{}/accounts/{account_id}/permissions?account_roles={v}", call.origin),
        None => format!("{}/accounts/{account_id}/permissions", call.origin),
    }
}

fn web_wants_json(req: &Request) -> bool {
    if req.uri().path().ends_with(".json") {
        return true;
    }
    req.headers()
        .get(axum::http::header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("application/json") && !a.contains("text/html"))
}

pub async fn web_create(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let json_req = web_wants_json(&req);
    api::serve_json(app, req, move |call| {
        web_create_action(call, account_id, lang, json_req)
    })
    .await
}

async fn web_create_action(
    call: Call,
    raw_account: String,
    lang: Option<String>,
    json_req: bool,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if call.ctx.login.is_none() {
        return Ok(if json_req {
            call.error(ApiError::Unauthenticated)
        } else {
            crate::redirect::found(&format!("{}/login", call.origin))
        });
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    english_account(&call, account.id).await?;
    if !authorize_manage_roles(&call, &account).await? {
        return Ok(if json_req {
            unauthorized(&call)
        } else {
            // `authorized_action` on HTML renders 401 Access Denied
            let mut res = axum::response::IntoResponse::into_response((
                StatusCode::UNAUTHORIZED,
                [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
                "<h1>Access Denied</h1>",
            ));
            res.headers_mut().insert(
                axum::http::header::CACHE_CONTROL,
                axum::http::HeaderValue::from_static("no-store"),
            );
            res
        });
    }

    let pool = call.ctx.app.db.default_pool();
    let root_id = account.resolved_root_account_id();
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .map(|a| a.id);
    let is_account_roles =
        call.params.get("account_roles").is_some_and(|s| !s.is_empty()) || site_admin_id == Some(account.id);
    let chain_ids: Vec<i64> = adb::account_chain(pool, account.id)
        .await?
        .into_iter()
        .map(|a| a.id)
        .collect();
    let mut roles: Vec<RoleRow> = rdb::built_in_roles(pool, root_id)
        .await?
        .into_iter()
        .filter(|r| r.is_account_role() == is_account_roles)
        .collect();
    let custom = rdb::custom_roles_in_accounts(pool, &chain_ids, &["active", "inactive"]).await?;
    roles.extend(custom.into_iter().filter(|r| r.is_account_role() == is_account_roles));

    if let Some(Param::Hash(perms_param)) = call.params.value("permissions") {
        let now = call.ctx.clock.now_naive();
        for pdef in PERMISSIONS {
            let Some(Param::Hash(role_map)) = perms_param.get(pdef.name) else {
                continue;
            };
            for role in &roles {
                let rid_s = role.id.to_string();
                let Some(Param::Hash(settings)) = role_map.get(&rid_s) else {
                    continue;
                };
                let override_val = match settings.get("override").and_then(Param::text) {
                    Some("checked") => Some(true),
                    Some("unchecked") => Some(false),
                    _ => None,
                };
                let locked = settings
                    .get("locked")
                    .and_then(Param::text)
                    .map(|v| v == "true");
                rdb::manage_role_override(
                    pool,
                    account.id,
                    root_id,
                    role.id,
                    pdef.name,
                    override_val,
                    locked,
                    None,
                    None,
                    now,
                )
                .await?;
            }
        }
    }

    Ok(crate::redirect::found(&permissions_redirect_url(&call, account.id)))
}

pub async fn web_add_role(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let json_req = web_wants_json(&req);
    api::serve_json(app, req, move |call| {
        web_add_role_action(call, account_id, lang, json_req)
    })
    .await
}

async fn web_add_role_action(
    call: Call,
    raw_account: String,
    lang: Option<String>,
    json_req: bool,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if call.ctx.login.is_none() {
        return Ok(if json_req {
            call.error(ApiError::Unauthenticated)
        } else {
            crate::redirect::found(&format!("{}/login", call.origin))
        });
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    english_account(&call, account.id).await?;
    if !authorize_manage_roles(&call, &account).await? {
        return Ok(if json_req {
            unauthorized(&call)
        } else {
            let mut res = axum::response::IntoResponse::into_response((
                StatusCode::UNAUTHORIZED,
                [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
                "<h1>Access Denied</h1>",
            ));
            res.headers_mut().insert(
                axum::http::header::CACHE_CONTROL,
                axum::http::HeaderValue::from_static("no-store"),
            );
            res
        });
    }

    let pool = call.ctx.app.db.default_pool();
    let name = call.params.get("role_type").unwrap_or("").trim();
    let base_role_type = call
        .params
        .get("base_role_type")
        .filter(|s| !s.is_empty())
        .unwrap_or("AccountMembership");
    let root_id = account.resolved_root_account_id();
    let built_ins = rdb::built_in_roles(pool, root_id).await?;
    let valid = !name.is_empty()
        && BASE_TYPES.contains(&base_role_type)
        && !KNOWN_TYPES.contains(&name)
        && !built_ins.iter().any(|r| role_label(r) == name)
        && !rdb::active_role_with_name_exists(pool, account.id, name, None).await?;
    if valid {
        let now = call.ctx.clock.now_naive();
        let _ = rdb::create_role(pool, name, base_role_type, account.id, root_id, now).await?;
    }
    Ok(crate::redirect::found(&permissions_redirect_url(&call, account.id)))
}

pub async fn web_remove_role(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let json_req = web_wants_json(&req);
    api::serve(app, req, move |call| {
        web_remove_role_action(call, account_id, lang, json_req)
    })
    .await
}

async fn web_remove_role_action(
    call: Call,
    raw_account: String,
    lang: Option<String>,
    json_req: bool,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if call.ctx.login.is_none() {
        return Ok(if json_req {
            call.error(ApiError::Unauthenticated)
        } else {
            crate::redirect::found(&format!("{}/login", call.origin))
        });
    }
    let account = match resolve_account(&call, &raw_account).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    english_account(&call, account.id).await?;
    let pool = call.ctx.app.db.default_pool();
    let raw_id = call.params.get("id").unwrap_or("");
    let Some(role) = find_context_role(pool, &account, raw_id).await? else {
        return Ok(if json_req {
            status_json(&call, StatusCode::NOT_FOUND, json!({ "message": "role not found" }))
        } else {
            crate::redirect::found(&permissions_redirect_url(&call, account.id))
        });
    };
    if !authorize_manage_roles(&call, &account).await? {
        return Ok(if json_req {
            unauthorized(&call)
        } else {
            let mut res = axum::response::IntoResponse::into_response((
                StatusCode::UNAUTHORIZED,
                [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
                "<h1>Access Denied</h1>",
            ));
            res.headers_mut().insert(
                axum::http::header::CACHE_CONTROL,
                axum::http::HeaderValue::from_static("no-store"),
            );
            res
        });
    }
    if role.workflow_state == "inactive" {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "message": "Cannot deactivate an already inactive role" }),
        ));
    }
    if role.is_built_in() {
        return Ok(status_json(
            &call,
            StatusCode::BAD_REQUEST,
            json!({ "message": "Cannot remove a built-in role" }),
        ));
    }
    if role.account_id != Some(account.id) {
        return Ok(call.error(ApiError::NotFound));
    }
    let updated = rdb::update_role_state(pool, role.id, "inactive", call.ctx.clock.now_naive()).await?;
    if json_req {
        let mut list = render_roles_json(&call, &account, &[updated], None)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        Ok(call.json(list.pop().unwrap_or(Value::Null)))
    } else {
        Ok(crate::redirect::found(&permissions_redirect_url(&call, account.id)))
    }
}
