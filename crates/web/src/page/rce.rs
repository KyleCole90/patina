//! Rich Content Editor (`rce_js_env`, `rce_js_env_base`) and LTI launch tool
//! helpers (`external_tools_display_hashes`, `editor_buttons`) for HTML pages.
//!
//! Ports:
//! - `lib/services/rich_content.rb` (`Services::RichContent.env_for`)
//! - `app/controllers/application_controller.rb` (`rce_js_env_base`, `rce_js_env`,
//!   `external_tools_display_hashes`, `external_tool_display_hash`)
//! - `app/helpers/application_helper.rb` (`editor_buttons`)
//! - `app/models/context_external_tool.rb` (`editor_button_json`, `visible?`,
//!   `visible_with_permission_check?`, `label_for`, `extension_setting`)

use canvas_db::PgPool;
use canvas_db::feature_flags::ContextRef;
use canvas_db::page_env_store::{self as db, AccountSettingRow, ExternalToolRow};
use canvas_flags::Env as FlagEnv;
use canvas_policy::Policy;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope, load as load_facts};
use serde_json::{Map, Value, json};
use yaml_rust2::Yaml;

use super::env::ContextEnv;
use super::env_helpers::{account_inherited_bool, account_inherited_i64_list, course_inherited_bool};
use super::services_jwt::{encode_services_jwt, random_uuid_v4};
use super::{Owner, Req, Shell};
use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;

/// Fixed test-mode secret used by `rust/harness/rails_test_mode.rb` when
/// `X-Canvas-Test-Rcs-Host` is sent (`stub_rcs_config`).
pub const TEST_RCS_SECRET: &[u8; 32] = b"astringthatisactually32byteslong";

/// Context facts needed by `rce_js_env` / `rce_js_env_base`.
#[derive(Clone, Debug)]
pub enum RceContext {
    Course {
        account_id: i64,
        can_upload_files: bool,
        can_edit_files: bool,
        read_as_admin: bool,
        files_tab_enabled: bool,
    },
    Account {
        account_id: i64,
        can_upload_files: bool,
        can_edit_files: bool,
    },
    Group {
        account_id: Option<i64>,
        can_upload_files: bool,
        can_edit_files: bool,
    },
    User,
    None,
}

impl RceContext {
    fn can_upload_files(&self) -> bool {
        match *self {
            RceContext::Course { can_upload_files, .. }
            | RceContext::Account { can_upload_files, .. }
            | RceContext::Group { can_upload_files, .. } => can_upload_files,
            RceContext::User | RceContext::None => false,
        }
    }

    fn can_edit_files(&self) -> bool {
        match *self {
            RceContext::Course { can_edit_files, .. }
            | RceContext::Account { can_edit_files, .. }
            | RceContext::Group { can_edit_files, .. } => can_edit_files,
            RceContext::User | RceContext::None => false,
        }
    }

    fn account_id(&self) -> Option<i64> {
        match *self {
            RceContext::Course { account_id, .. } | RceContext::Account { account_id, .. } => {
                Some(account_id)
            }
            RceContext::Group { account_id, .. } => account_id,
            RceContext::User | RceContext::None => None,
        }
    }
}

/// Inputs to [`rce_js_env_base`] and [`rce_js_env`].
pub struct RceInputs<'a> {
    pub pool: &'a PgPool,
    pub test_mode: bool,
    /// `request.host_with_port` (non-empty when building JWT).
    pub domain: &'a str,
    pub has_user: bool,
    pub context: RceContext,
    /// Optional preloaded account chain (root-first) to avoid an extra query.
    pub account_chain: Option<&'a [AccountSettingRow]>,
}

/// `ApplicationController#rce_js_env_base` / `Services::RichContent.env_for`.
///
/// Emits `RICH_CONTENT_APP_HOST`, optional `JWT`, `RICH_CONTENT_CAN_UPLOAD_FILES`,
/// and `RICH_CONTENT_CAN_EDIT_FILES` in Rails key order.
pub async fn rce_js_env_base(inputs: &RceInputs<'_>) -> Result<Map<String, Value>, Fallback> {
    let app_host = crate::dynamic_settings::find(Some("rich-content-service"))
        .fetch(Some(inputs.pool), inputs.test_mode, "app-host", Some(Some("error".into())))
        .await
        .unwrap_or_else(|_| Some("error".into()));
    let mut map = Map::new();
    map.insert(
        "RICH_CONTENT_APP_HOST".into(),
        app_host.map_or(Value::Null, Value::String),
    );
    if inputs.has_user && !inputs.domain.is_empty() {
        // Keep the Rails key order. Complete the token once the layout
        // knows the user, context and any test host override.
        map.insert("JWT".into(), Value::String("InvalidJwtKey".into()));
    }
    map.insert(
        "RICH_CONTENT_CAN_UPLOAD_FILES".into(),
        json!(inputs.has_user && inputs.context.can_upload_files()),
    );
    map.insert(
        "RICH_CONTENT_CAN_EDIT_FILES".into(),
        json!(inputs.has_user && inputs.context.can_edit_files()),
    );
    Ok(map)
}

/// `ApplicationController#rce_js_env`.
///
/// Merges [`rce_js_env_base`] plus `RICH_CONTENT_FILES_TAB_DISABLED` (for courses)
/// and `RICH_CONTENT_INST_RECORD_TAB_DISABLED` into `env` (overwriting existing keys).
pub async fn insert_rce_js_env(
    env: &mut Map<String, Value>,
    inputs: &RceInputs<'_>,
) -> Result<(), Fallback> {
    let mut rce = rce_js_env_base(inputs).await?;
    if let RceContext::Course {
        read_as_admin,
        files_tab_enabled,
        ..
    } = inputs.context
    {
        rce.insert(
            "RICH_CONTENT_FILES_TAB_DISABLED".into(),
            json!(!read_as_admin && !files_tab_enabled),
        );
    }
    let media_disabled = if let Some(chain) = inputs.account_chain {
        account_inherited_bool(chain, "disable_rce_media_uploads", false)
    } else if let Some(aid) = inputs.context.account_id() {
        let chain = db::account_chain_settings(inputs.pool, aid).await?;
        account_inherited_bool(&chain, "disable_rce_media_uploads", false)
    } else {
        false
    };
    rce.insert("RICH_CONTENT_INST_RECORD_TAB_DISABLED".into(), json!(media_disabled));
    for (k, v) in rce {
        env.insert(k, v);
    }
    Ok(())
}

/// Complete the RCE environment with the symmetric ServicesJwt.for_user
/// and the harness's optional X-Canvas-Test-Rcs-Host credentials.
pub async fn apply_rcs_test_host(
    req: &Req,
    shell: &Shell,
    context: Option<&ContextEnv>,
    env: &mut Map<String, Value>,
) -> Result<(), Fallback> {
    if !env.contains_key("RICH_CONTENT_APP_HOST") {
        return Ok(());
    }
    if let Some(host) = &req.ctx.rcs_host {
        env.insert("RICH_CONTENT_APP_HOST".into(), json!(host));
    }
    if !env.contains_key("JWT") {
        return Ok(());
    }
    let secrets = super::services_jwt::Secrets::load(req.ctx.app.test_mode, req.ctx.rcs_host.is_some());
    let (Some(signing), Some(encryption)) = (secrets.signing.as_deref(), secrets.encryption.as_deref()) else {
        // Services::RichContent rescues CanvasSecurity::InvalidJwtKey.
        return Ok(());
    };
    let encryption = <&[u8; 32]>::try_from(encryption).map_err(|_| Fallback::TEMPLATE_ERROR)?;
    let me = shell.user.id;
    let can_upload_files = env
        .get("RICH_CONTENT_CAN_UPLOAD_FILES")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let use_high_contrast = shell.flag(Owner::User, "high_contrast");

    let ctx_asset = context
        .map(|c| c.asset_string.as_str())
        .or_else(|| env.get("context_asset_string").and_then(Value::as_str));

    let (context_type, context_id, usage_rights_required, can_create_pages) =
        rich_content_context(&req.ctx, shell.root.id, shell.site_admin, me, ctx_asset).await?;

    let now = req.ctx.clock.now().timestamp();
    let mut payload = Map::new();
    payload.insert("sub".into(), json!(shell.global_id(me)));
    payload.insert("user_uuid".into(), json!(shell.user.uuid.as_deref().unwrap_or_default()));
    payload.insert("domain".into(), json!(shell.host));
    if let Some(m) = &shell.masquerade {
        payload.insert("masq_sub".into(), json!(shell.global_id(m.real_user_id)));
    }
    payload.insert("workflows".into(), json!(["rich_content", "ui"]));
    payload.insert(
        "workflow_state".into(),
        json!({
            "usage_rights_required": usage_rights_required,
            "can_upload_files": can_upload_files,
            "can_create_pages": can_create_pages,
            "use_high_contrast": use_high_contrast,
        }),
    );
    if let (Some(ct), Some(cid)) = (context_type, context_id) {
        payload.insert("context_type".into(), json!(ct));
        payload.insert("context_id".into(), json!(cid));
    }
    payload.insert("iss".into(), json!("Canvas"));
    payload.insert("aud".into(), json!(["Instructure"]));
    payload.insert("exp".into(), json!(now + 3600));
    payload.insert("nbf".into(), json!(now - 30));
    payload.insert("iat".into(), json!(now));
    payload.insert("jti".into(), json!(random_uuid_v4()));

    let jwt = encode_services_jwt(
        &Value::Object(payload),
        signing,
        encryption,
        Some(&crate::dynamic_settings::rails_env(req.ctx.app.test_mode)),
    );
    env.insert("JWT".into(), Value::String(jwt));
    Ok(())
}

/// The `rich_content` `JWTWorkflow` state (`config/initializers/jwt_workflow.rb`)
/// that doesn't come from the page's env, for the context named by
/// `ctx_asset`: `(context_type, context_id, usage_rights_required,
/// can_create_pages)`.
pub async fn rich_content_context(
    ctx: &crate::ctx::Ctx,
    root_id: i64,
    site_admin: i64,
    me: i64,
    ctx_asset: Option<&str>,
) -> Result<(Option<&'static str>, Option<String>, bool, bool), Fallback> {
    let pool = ctx.app.db.default_pool();
    Ok(match ctx_asset {
        Some(s) if s.starts_with("course_") => {
            // write-safety: the context the page loaded (asset string, row, group parent)
            let cid: i64 = s["course_".len()..].parse().map_err(|_| Fallback("rcs course_id"))?;
            let course = db::course_env(pool, cid)
                .await?
                // write-safety: the context the page loaded (asset string, row, group parent)
                .ok_or(Fallback::NOT_FOUND)?;
            let chain = db::account_chain_settings(pool, course.account_id).await?;
            let usage_rights = course_inherited_bool(
                course.settings.as_deref(),
                &chain,
                "usage_rights_required",
                false,
            );
            let can_create_pages = if course.wiki_id.is_some() {
                let facts = load_facts(
                    pool,
                    &Scope {
                        users: vec![UserId(me)],
                        accounts: vec![
                            AccountId(root_id),
                            AccountId(site_admin),
                            AccountId(course.account_id),
                        ],
                        courses: vec![CourseId(cid)],
                    },
                )
                .await?;
                let c_row = &facts.courses[&CourseId(cid)];
                let flag_env = FlagEnv {
                    pool,
                    registry: &ctx.app.flags,
                    site_admin_id: Some(site_admin),
                    domain_root_account_id: Some(root_id),
                    local: ctx.app.test_mode,
                };
                let now = ctx.clock.now_naive();
                let (manage_create, student) = PolicyFlags::new(&ctx.app.flags)
                    .settle(&flag_env, |flags| {
                        let p = Policy::new(&facts, flags, now);
                        (
                            p.grants(c_row, Some(UserId(me)), "manage_wiki_create"),
                            p.grants(c_row, Some(UserId(me)), "participate_as_student"),
                        )
                    })
                    .await?;
                let allow_student = course
                    .default_wiki_editing_roles
                    .as_deref()
                    .is_some_and(|r| r.split(',').any(|role| role == "students"));
                manage_create || (student && allow_student)
            } else {
                false
            };
            (Some("Course"), Some(cid.to_string()), usage_rights, can_create_pages)
        }
        Some(s) if s.starts_with("account_") => {
            // write-safety: the context the page loaded (asset string, row, group parent)
            let aid: i64 = s["account_".len()..].parse().map_err(|_| Fallback("rcs account_id"))?;
            let chain = db::account_chain_settings(pool, aid).await?;
            let usage_rights = account_inherited_bool(&chain, "usage_rights_required", false);
            (Some("Account"), Some(aid.to_string()), usage_rights, false)
        }
        Some(s) if s.starts_with("group_") => {
            // write-safety: the context the page loaded (asset string, row, group parent)
            let gid: i64 = s["group_".len()..].parse().map_err(|_| Fallback("rcs group_id"))?;
            let (group_ctx_type, group_ctx_id, wiki_id): (Option<String>, Option<i64>, Option<i64>) =
                db::group_context_wiki(pool, gid)
                    .await?
                    // write-safety: the context the page loaded (asset string, row, group parent)
                    .ok_or(Fallback("rcs group row"))?;
            // `tool_context = context.is_a?(Group) ? context.context : context`
            let mut accounts = vec![AccountId(root_id), AccountId(site_admin)];
            let mut courses = vec![];
            let usage_rights = match (group_ctx_type.as_deref(), group_ctx_id) {
                (Some("Course"), Some(cid)) => {
                    let course = db::course_env(pool, cid)
                        .await?
                        // write-safety: the context the page loaded (asset string, row, group parent)
                        .ok_or(Fallback::NOT_FOUND)?;
                    let chain = db::account_chain_settings(pool, course.account_id).await?;
                    accounts.push(AccountId(course.account_id));
                    courses.push(CourseId(cid));
                    course_inherited_bool(course.settings.as_deref(), &chain, "usage_rights_required", false)
                }
                (Some("Account"), Some(aid)) => {
                    let chain = db::account_chain_settings(pool, aid).await?;
                    accounts.push(AccountId(aid));
                    account_inherited_bool(&chain, "usage_rights_required", false)
                }
                // write-safety: the context the page loaded (asset string, row, group parent)
                _ => return Err(Fallback("rcs group context type")),
            };
            // `context.wiki_id && context.wiki.grants_right?(user, :create_page)`
            let can_create_pages = match wiki_id {
                Some(wid) => {
                    let facts = canvas_policy::wiki_page::load_wiki(
                        pool,
                        &canvas_policy::wiki_page::WikiScope {
                            users: vec![UserId(me)],
                            accounts,
                            courses,
                            groups: vec![gid],
                            wikis: vec![wid],
                            wiki_pages: vec![],
                        },
                    )
                    .await?;
                    let flag_env = FlagEnv {
                        pool,
                        registry: &ctx.app.flags,
                        site_admin_id: Some(site_admin),
                        domain_root_account_id: Some(root_id),
                        local: ctx.app.test_mode,
                    };
                    let now = ctx.clock.now_naive();
                    PolicyFlags::new(&ctx.app.flags)
                        .settle(&flag_env, |flags| {
                            let p = Policy::new(&facts, flags, now);
                            p.grants(p.wiki(wid), Some(UserId(me)), "create_page")
                        })
                        .await?
                }
                None => false,
            };
            (Some("Group"), Some(gid.to_string()), usage_rights, can_create_pages)
        }
        _ => (None, None, false, false),
    })
}

/// Placements whose tools are handled by `page/nav.rs`, `page/rce.rs`, or
/// action-level `external_tools_display_hashes` without altering global chrome.
pub const SUPPORTED_TOOL_PLACEMENTS: &[&str] = &[
    "course_navigation",
    "account_navigation",
    "editor_button",
    "wiki_page_menu",
    "wiki_index_menu",
    "assignment_menu",
    "assignment_index_menu",
    "assignment_group_menu",
    "discussion_topic_menu",
    "discussion_topic_index_menu",
    "quiz_menu",
    "quiz_index_menu",
    "student_context_card",
    "link_selection",
    "homework_submission",
    "assignment_selection",
    "resource_selection",
    "post_grades",
    "module_index_menu",
    "module_group_menu",
    "module_menu",
    "module_menu_modal",
    "module_index_menu_modal",
    "submission_type_selection",
    "migration_selection",
    // read only by the course files page and module items
    "file_menu",
    "file_index_menu",
];

// Like the Rails controller, accumulate launch scopes from all placements
// evaluated during this action. Keep the policy inputs request-local too:
// page-specific helpers may have preloaded only a subset of tool rights.
pub(super) struct DisplayTools {
    app: crate::AppState,
    now: chrono::NaiveDateTime,
    root: i64,
    viewer: Option<UserId>,
    scopes: std::cell::RefCell<Map<String, Value>>,
}

tokio::task_local! {
    pub(super) static DISPLAY_TOOLS: DisplayTools;
}

impl DisplayTools {
    pub(super) fn new(ctx: &crate::ctx::Ctx) -> Self {
        Self {
            app: ctx.app.clone(),
            now: ctx.clock.now_naive(),
            root: ctx.domain_root_account.id,
            viewer: ctx.login.as_ref().map(|l| UserId(l.user.id)),
            scopes: Default::default(),
        }
    }
}

fn merge_scopes(env: &mut Map<String, Value>, scopes: Map<String, Value>) {
    if !scopes.is_empty()
        && let Value::Object(values) = env.entry("LTI_TOOL_SCOPES").or_insert_with(|| json!({}))
    {
        values.extend(scopes);
    }
}

pub(super) fn insert_display_scopes(env: &mut Map<String, Value>) {
    let _ = DISPLAY_TOOLS.try_with(|d| merge_scopes(env, d.scopes.borrow().clone()));
}

fn policy_inputs() -> Result<(crate::AppState, chrono::NaiveDateTime, i64, Option<UserId>), Fallback> {
    DISPLAY_TOOLS.try_with(|d| (d.app.clone(), d.now, d.root, d.viewer))
        .map_err(|_| Fallback("display tool outside a page request"))
}

async fn display_flag(pool: &PgPool, context: ContextRef, name: &str) -> Result<bool, Fallback> {
    let (app, now, root, _) = policy_inputs()?;
    let env = FlagEnv {
        pool,
        registry: &app.flags,
        site_admin_id: Some(crate::site_admin::id_at(&app, now).await?),
        domain_root_account_id: Some(root),
        local: app.test_mode,
    };
    let t = canvas_flags::Target::existing(&env, context).await?;
    Ok(env.feature_enabled(&t, name).await?)
}

async fn display_right(pool: &PgPool, context: ToolContext, right: &str) -> Result<bool, Fallback> {
    let (app, now, root, viewer) = policy_inputs()?;
    let site = crate::site_admin::id_at(&app, now).await?;
    let mut scope = Scope {
        users: viewer.into_iter().collect(),
        accounts: vec![AccountId(root), AccountId(site)],
        courses: vec![],
    };
    match context {
        ToolContext::Course(id) => scope.courses.push(CourseId(id)),
        ToolContext::Account(id) => scope.accounts.push(AccountId(id)),
        ToolContext::Group(_) => return Ok(false), // external_tools_display_hashes excludes groups
    }
    let facts = load_facts(pool, &scope).await?;
    let env = FlagEnv {
        pool, registry: &app.flags, site_admin_id: Some(site),
        domain_root_account_id: Some(root), local: app.test_mode,
    };
    Ok(PolicyFlags::new(&app.flags).settle(&env, |flags| {
        let policy = Policy::new(&facts, flags, now);
        match context {
            ToolContext::Course(id) => facts.courses.get(&CourseId(id)).is_some_and(|c| policy.grants(c, viewer, right)),
            ToolContext::Account(id) => facts.accounts.get(&AccountId(id)).is_some_and(|a| policy.grants(a, viewer, right)),
            ToolContext::Group(_) => false,
        }
    }).await?)
}

/// Context descriptor for LTI tool queries (`external_tools_display_hashes`, `editor_buttons`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolContext {
    Course(i64),
    Account(i64),
    Group(i64),
}

impl ToolContext {
    fn db_type(self) -> &'static str {
        match self {
            ToolContext::Course(_) => "Course",
            ToolContext::Account(_) => "Account",
            ToolContext::Group(_) => "Group",
        }
    }

    fn url_segment(self) -> &'static str {
        match self {
            ToolContext::Course(_) => "courses",
            ToolContext::Account(_) => "accounts",
            ToolContext::Group(_) => "groups",
        }
    }

    fn id(self) -> i64 {
        match self {
            ToolContext::Course(id) | ToolContext::Account(id) | ToolContext::Group(id) => id,
        }
    }
}

/// `ApplicationController#external_tools_display_hashes(type, context, custom_settings)`.
///
/// `can_right` evaluates `context.grants_right?(current_user, right)` for rights
/// checked by visibility (`participate_as_student`, `read_as_admin`) and any
/// tool `required_permissions`. Returning `None` for an unloaded permission falls back.
pub async fn external_tools_display_hashes(
    pool: &PgPool,
    base_url: &str,
    placement: &str,
    context: ToolContext,
    account_chain_ids: &[i64],
    custom_settings: &[&str],
    can_right: impl Fn(&str) -> Option<bool>,
) -> Result<Vec<Value>, Fallback> {
    display_hashes(pool, base_url, placement, context, account_chain_ids, custom_settings, can_right, None).await
}

/// [`external_tools_display_hashes`], with the context root account's
/// `lti_registrations_next` when the caller knows it (see
/// `filter_by_unavailable_context_controls` below).
#[allow(clippy::too_many_arguments)]
pub async fn external_tools_display_hashes_lti_next(
    pool: &PgPool,
    base_url: &str,
    placement: &str,
    context: ToolContext,
    account_chain_ids: &[i64],
    custom_settings: &[&str],
    can_right: impl Fn(&str) -> Option<bool>,
    lti_registrations_next: bool,
) -> Result<Vec<Value>, Fallback> {
    display_hashes_inner(
        pool,
        base_url,
        placement,
        context,
        account_chain_ids,
        custom_settings,
        Some(can_right),
        None,
        Some(lti_registrations_next),
    )
    .await
}

/// [`external_tools_display_hashes`], with the admin analytics tool's
/// `feature_flag_enabled?` when the caller knows it.
#[allow(clippy::too_many_arguments)]
pub async fn display_hashes(
    pool: &PgPool,
    base_url: &str,
    placement: &str,
    context: ToolContext,
    account_chain_ids: &[i64],
    custom_settings: &[&str],
    can_right: impl Fn(&str) -> Option<bool>,
    admin_analytics: Option<bool>,
) -> Result<Vec<Value>, Fallback> {
    display_hashes_inner(pool, base_url, placement, context, account_chain_ids, custom_settings, Some(can_right), admin_analytics, None)
        .await
}

pub(crate) async fn module_menu_hashes(
    pool: &PgPool,
    base_url: &str,
    placement: &str,
    course_id: i64,
    account_ids: &[i64],
    lti_registrations_next: bool,
) -> Result<Vec<Value>, Fallback> {
    // ContextModulesController#load_menu_tools uses ContextToolFinder
    // with only_visible: false. It filters deployments, then groups by
    // placement, without the per-placement display predicate.
    display_hashes_inner(
        pool, base_url, placement, ToolContext::Course(course_id), account_ids,
        &[], None::<fn(&str) -> Option<bool>>, None, Some(lti_registrations_next),
    ).await
}

#[allow(clippy::too_many_arguments)]
async fn display_hashes_inner(
    pool: &PgPool,
    base_url: &str,
    placement: &str,
    context: ToolContext,
    account_chain_ids: &[i64],
    custom_settings: &[&str],
    can_right: Option<impl Fn(&str) -> Option<bool>>,
    admin_analytics: Option<bool>,
    lti_registrations_next: Option<bool>,
) -> Result<Vec<Value>, Fallback> {
    if matches!(context, ToolContext::Group(_)) {
        return Ok(vec![]);
    }
    let mut tools = db::active_tools_with_placement(
        pool,
        context.db_type(),
        context.id(),
        account_chain_ids,
        placement,
    )
    .await?;
    let mut keyed = Vec::with_capacity(tools.len());
    for tool in tools.drain(..) {
        let key = canvas_core::icu_collation::collation_key(&tool.name).ok_or(Fallback::TEMPLATE_ERROR)?;
        keyed.push((key, tool));
    }
    keyed.sort_by(|(a, t), (b, u)| a.cmp(b).then(t.id.cmp(&u.id)));
    let available = if lti_registrations_next != Some(false) && keyed.iter().any(|(_, t)| t.lti_version != "1.1") {
        let (leaf, course) = match context {
            ToolContext::Course(c) => (canvas_db::nav_tabs::course_account_id(pool, c).await?.ok_or(Fallback::NOT_FOUND)?, Some(c)),
            ToolContext::Account(a) => (a, None),
            ToolContext::Group(_) => unreachable!("groups return early"),
        };
        let chain: Vec<_> = db::account_chain_settings(pool, leaf).await?.iter().map(|a| a.id).collect();
        let next = match lti_registrations_next {
            Some(v) => v,
            None => display_flag(pool, ContextRef::Account(*chain.first().unwrap_or(&leaf)), "lti_registrations_next").await?,
        };
        if next { Some(super::context::control_deployments(pool, &chain, course).await?) } else { None }
    } else {
        None
    };
    let mut out = Vec::with_capacity(keyed.len());
    for (_, tool) in &keyed {
        if tool.lti_version != "1.1" && available.as_ref().is_some_and(|ids| !ids.contains(&tool.id)) {
            continue;
        }
        let s = Settings::parse(tool.settings.as_deref());
        if let Some(can_right) = &can_right {
            if tool.tool_id.as_deref() == Some("admin-analytics") {
                let enabled = match (admin_analytics, context) {
                    (Some(flag), _) => flag,
                    (_, ToolContext::Course(c)) => display_flag(pool, ContextRef::Course(c), "analytics_2").await?,
                    (_, ToolContext::Account(a)) => display_flag(pool, ContextRef::Account(a), "admin_analytics").await?,
                    (_, ToolContext::Group(_)) => false,
                };
                if !enabled {
                    continue;
                }
            }
            let vis = ext_setting_str(&s, placement, "visibility");
            let mut granted = std::collections::HashMap::new();
            let required = ext_setting_str(&s, placement, "required_permissions").unwrap_or_default();
            let required = required.trim_end_matches(',').split_terminator(',');
            let visibility: &[&str] = match vis.as_deref() {
                Some("members") => &["read_as_admin", "participate_as_student"],
                Some("admins") => &["read_as_admin"],
                _ => &[],
            };
            for right in visibility.iter().copied().chain(required.clone()) {
                let value = match can_right(right) {
                    Some(v) => v,
                    None => display_right(pool, context, right).await?,
                };
                granted.insert(right, value);
            }
            if !tool_visible(vis.as_deref(), &|p| granted[p]) || !required.clone().all(|p| granted[p]) {
                continue;
            }
        }
        if has_postmessage_scope(pool, tool.developer_key_id).await? {
            let target = (tool.lti_version == "1.3").then(|| ext_setting_str(&s, placement, "target_link_uri")).flatten();
            let url = target.or_else(|| ext_setting_str(&s, placement, "url")).or_else(|| tool.url.clone());
            if let Some(url) = url {
                let origin = crate::routes::lti::origin_from_url(&url).ok_or(Fallback::TEMPLATE_ERROR)?;
                // Standalone module fragments have no page ENV to update.
                let _ = DISPLAY_TOOLS.try_with(|d| d.scopes.borrow_mut().insert(origin, json!([PAGE_CONTENT_SHOW])));
            }
        }
        let mut h = Map::new();
        h.insert("id".into(), json!(tool.id));
        h.insert("title".into(), Value::String(label_for(tool, &s, placement)));
        h.insert(
            "base_url".into(),
            Value::String(format!(
                "{}/{}/{}/external_tools/{}?launch_type={}",
                base_url,
                context.url_segment(),
                context.id(),
                tool.id,
                placement
            )),
        );
        if let Some(tid) = tool.tool_id.as_deref().filter(|t| !t.is_empty()) {
            h.insert("tool_id".into(), Value::String(tid.to_string()));
        }
        // Standard extension settings (always emitted even when null, after .compact)
        let mut ext_keys: Vec<&str> = vec!["icon_url", "canvas_icon_class"];
        for &k in custom_settings {
            if !ext_keys.contains(&k) {
                ext_keys.push(k);
            }
        }
        for key in ext_keys {
            let val = ext_setting_value(tool, &s, placement, key)?;
            h.insert(key.into(), val);
        }
        if custom_settings.contains(&"base_title") {
            h.insert("base_title".into(), Value::String(default_label(tool, &s, "en")));
        }
        if custom_settings.contains(&"external_url") {
            h.insert(
                "external_url".into(),
                tool.url.as_deref().map_or(Value::Null, |u| Value::String(u.to_string())),
            );
        }
        if placement == "submission_type_selection" {
            if let Some(p) = placement_hash(&s, placement) {
                if let Some(desc) = hash_lookup(p, "description") {
                    let v = yaml_to_json(desc);
                    if !matches!(&v, Value::Null) && !matches!(&v, Value::String(st) if st.trim().is_empty()) {
                        h.insert("description".into(), v);
                    }
                }
                if let Some(req_sel) = hash_lookup(p, "require_resource_selection") {
                    let v = yaml_to_json(req_sel);
                    if !v.is_null() {
                        h.insert("require_resource_selection".into(), v);
                    }
                }
            }
        }
        if let Some(launch_method) = ext_setting_yaml(&s, placement, "launch_method") {
            let v = yaml_to_json(launch_method);
            if !matches!(&v, Value::Null | Value::Bool(false)) {
                h.insert("launch_method".into(), v);
            }
        }
        out.push(Value::Object(h));
    }
    Ok(out)
}

/// `ApplicationHelper#editor_buttons` + `ContextExternalTool.editor_button_json`.
///
/// Builds the `INST.editorButtons` array for a Course or Account context.
/// Note: `INST` is NOT run through `StringifyIds`, so `id` remains an integer.
pub async fn editor_buttons(
    pool: &PgPool,
    base_url: &str,
    shard: i64,
    context: ToolContext,
    account_chain: &[AccountSettingRow],
    group: Option<i64>,
    can_right: impl Fn(&str) -> bool,
    deployments: Option<&[i64]>,
) -> Result<Vec<Value>, Fallback> {
    let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();
    let mut tools = db::active_tools_with_placement(
        pool,
        context.db_type(),
        context.id(),
        &account_ids,
        "editor_button",
    )
    .await?;
    if let Some(id) = group {
        // ToolFinderUtils.contexts_to_search recurses from the group to
        // its parent. The union is ordered by id across all contexts.
        tools.extend(db::active_tools_with_placement(pool, "Group", id, &[], "editor_button").await?);
        tools.sort_by_key(|t| t.id);
    }
    // `filter_by_unavailable_context_controls` under `lti_registrations_next`
    if let Some(d) = deployments {
        tools.retain(|t| t.lti_version == "1.1" || d.contains(&t.id));
    }
    if tools.is_empty() {
        return Ok(vec![]);
    }
    let on_by_default_raw =
        canvas_db::settings::get(pool, "rce_always_on_developer_key_ids").await?.unwrap_or_default();
    let on_by_default_ids: Vec<i64> = on_by_default_raw
        .split(',')
        .filter(|s| !s.trim().is_empty())
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    let favorite_ids = account_inherited_i64_list(account_chain, "rce_favorite_tool_ids");
    let mut out = Vec::with_capacity(tools.len());
    for tool in &tools {
        let s = Settings::parse(tool.settings.as_deref());
        let vis = ext_setting_str(&s, "editor_button", "visibility");
        if !tool_visible(vis.as_deref(), &can_right) {
            continue;
        }
        let canvas_icon_class = ext_setting_str(&s, "editor_button", "canvas_icon_class");
        let mut icon_url = ext_setting_str(&s, "editor_button", "icon_url");
        if icon_url.as_deref().is_none_or(str::is_empty)
            && canvas_icon_class.as_deref().is_none_or(str::is_empty)
        {
            let encoded_name: String =
                form_urlencoded::byte_serialize(tool.name.as_bytes()).collect();
            icon_url = Some(format!("{base_url}/lti/tool_default_icon?name={encoded_name}"));
        }
        let desc = match tool.description.as_deref() {
            None | Some("") => String::new(),
            Some(d) if is_plain_paragraph(d) => format!("<p>{d}</p>\n"),
            Some(_) => return Err(Fallback("editor_button markdown description")),
        };
        let global_tool_id = shard * 10_000_000_000_000 + tool.id;
        let favorite = match &favorite_ids {
            Some(ids) => ids.contains(&global_tool_id),
            None => tool.is_rce_favorite,
        };
        let on_by_default = tool
            .developer_key_id
            .is_some_and(|dk| on_by_default_ids.contains(&(shard * 10_000_000_000_000 + dk)));
        let url = ext_setting_str(&s, "editor_button", "url").or_else(|| tool.url.clone());
        let width = ext_setting_i64(&s, "editor_button", "selection_width").unwrap_or(800);
        let height = ext_setting_i64(&s, "editor_button", "selection_height").unwrap_or(400);
        let use_tray = ext_setting_bool(&s, "editor_button", "use_tray");
        let mut h = Map::new();
        h.insert("name".into(), Value::String(label_for(tool, &s, "editor_button")));
        h.insert("id".into(), json!(tool.id));
        h.insert("favorite".into(), json!(favorite));
        h.insert("url".into(), url.map_or(Value::Null, Value::String));
        h.insert("icon_url".into(), icon_url.map_or(Value::Null, Value::String));
        h.insert(
            "canvas_icon_class".into(),
            canvas_icon_class.map_or(Value::Null, Value::String),
        );
        h.insert("width".into(), json!(width));
        h.insert("height".into(), json!(height));
        h.insert("use_tray".into(), json!(use_tray));
        h.insert("on_by_default".into(), json!(on_by_default));
        h.insert("description".into(), Value::String(desc));
        out.push(Value::Object(h));
    }
    Ok(out)
}

#[derive(Default)]
pub(super) struct TopNavigation {
    tools: Vec<Value>,
    scopes: Map<String, Value>,
}

impl TopNavigation {
    pub(super) fn insert(self, env: &mut Map<String, Value>) {
        merge_scopes(env, self.scopes);
        env.entry("top_navigation_tools").or_insert(Value::Array(self.tools));
    }
}

/// `add_lti_tool_scopes_to_js_env`: intersect the key's *exact* scopes
/// with TokenScopes::LTI_POSTMESSAGE_SCOPES before exposing an origin.
async fn has_postmessage_scope(pool: &PgPool, key: Option<i64>) -> Result<bool, Fallback> {
    let Some(key) = key else { return Ok(false) };
    let Some(raw) = canvas_db::lti13_launch::developer_key_scopes(pool, key).await? else { return Ok(false) };
    let scopes = crate::api::raised::yaml(&raw)?;
    Ok(scopes.as_array().is_some_and(|v| v.iter().any(|s| s.as_str() == Some(PAGE_CONTENT_SHOW))))
}

async fn postmessage_origin(
    pool: &PgPool,
    tool: &canvas_db::nav_tabs::NavTool,
    settings: &super::context::ToolSettings<'_>,
) -> Result<Option<String>, Fallback> {
    if !has_postmessage_scope(pool, tool.developer_key_id).await? {
        return Ok(None);
    }
    let target = if tool.lti_version == "1.3" { settings.str("target_link_uri")? } else { None };
    let url = match target.or(settings.str("url")?) {
        Some(url) => url.to_owned(),
        None => {
            let mut tools = canvas_db::lti_rows::find_external_tools_by_ids(pool, &[tool.id]).await?;
            let Some(url) = tools.pop().and_then(|t| t.url) else { return Ok(None) };
            url
        }
    };
    crate::routes::lti::origin_from_url(&url).map(Some).ok_or(Fallback::TEMPLATE_ERROR)
}

const PAGE_CONTENT_SHOW: &str = "https://canvas.instructure.com/lti/page_content/show";

/// `external_tools_display_hashes(:top_navigation)` for a Course or Account
/// context (`ENV.top_navigation_tools`): tools sorted by name, then id.
pub(super) async fn top_navigation_tools(
    pool: &PgPool,
    shell: &Shell,
    context: ToolContext,
    account_chain: &[AccountSettingRow],
    gate: &super::context::ToolGate,
    granted: impl Fn(&str) -> bool,
) -> Result<TopNavigation, Fallback> {
    let favorites = account_inherited_i64_list(account_chain, "top_nav_favorite_tool_ids").unwrap_or_default();
    let mut tools = vec![];
    for tool in &shell.tools {
        let in_scope = (tool.context_type == context.db_type() && tool.context_id == context.id())
            || (tool.context_type == "Account" && account_chain.iter().any(|a| a.id == tool.context_id));
        if !in_scope || !gate.allows(tool) || !tool.placements.iter().any(|p| p == "top_navigation") {
            continue;
        }
        let settings = super::context::ToolSettings::new(tool, "top_navigation");
        if !tool_visible(settings.str("visibility")?, &granted)
            || settings.str("required_permissions")?.is_some_and(|p| !p.split(',').all(&granted))
        {
            continue;
        }
        let key = canvas_core::icu_collation::collation_key(&tool.name)
            .ok_or(Fallback("top_navigation tool name collation"))?;
        tools.push((key, tool, settings));
    }
    // `Lti::ContextToolFinder.all_tools_for` sorts by name, then id.
    tools.sort_by(|(a, t, _), (b, u, _)| a.cmp(b).then(t.id.cmp(&u.id)));
    let mut out = TopNavigation::default();
    for (_, tool, settings) in tools {
        let mut h = Map::new();
        h.insert("id".into(), json!(tool.id));
        h.insert("title".into(), json!(settings.label(&shell.locale)?));
        h.insert("base_url".into(), json!(format!(
            "{}/{}/{}/external_tools/{}?launch_type=top_navigation",
            shell.base_url, context.url_segment(), context.id(), tool.id,
        )));
        if let Some(t) = tool.tool_id.as_deref().filter(|t| !t.trim().is_empty()) {
            h.insert("tool_id".into(), json!(t));
        }
        for key in ["icon_url", "canvas_icon_class"] {
            h.insert(key.into(), settings.get(key).map_or(Value::Null, yaml_to_json));
        }
        h.insert("pinned".into(), json!(favorites.contains(&shell.global_id(tool.id))));
        if let Some(v) = settings.get("allow_fullscreen").map(yaml_to_json)
            && match &v {
                Value::Null | Value::Bool(false) => false,
                Value::String(s) => !s.trim().is_empty(),
                Value::Array(a) => !a.is_empty(),
                Value::Object(o) => !o.is_empty(),
                _ => true,
            }
        {
            h.insert("allow_fullscreen".into(), v);
        }
        if let Some(v) = settings.get("launch_method") {
            h.insert("launch_method".into(), yaml_to_json(v));
        }
        if let Some(origin) = postmessage_origin(pool, tool, &settings).await? {
            out.scopes.insert(origin, json!([PAGE_CONTENT_SHOW]));
        }
        out.tools.push(Value::Object(h));
    }
    Ok(out)
}

/// Text Redcarpet renders as one bare `<p>` that Sanitize leaves as is:
/// starts with a letter, then only letters, digits, spaces, commas, periods.
fn is_plain_paragraph(d: &str) -> bool {
    d.starts_with(|c: char| c.is_ascii_alphabetic())
        && !d.ends_with(' ')
        && d.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | ',' | '.'))
}

/// `ContextExternalTool.visible?(visibility, user, context)`.
fn tool_visible(visibility: Option<&str>, can_right: &impl Fn(&str) -> bool) -> bool {
    match visibility {
        Some("members") => can_right("participate_as_student") || can_right("read_as_admin"),
        Some("admins") => can_right("read_as_admin"),
        _ => true,
    }
}

fn placement_hash<'a>(s: &'a Settings, placement: &str) -> Option<&'a yaml_rust2::yaml::Hash> {
    match s.get(placement) {
        Some(Yaml::Hash(h)) => Some(h),
        _ => None,
    }
}

fn hash_lookup<'a>(h: &'a yaml_rust2::yaml::Hash, key: &str) -> Option<&'a Yaml> {
    h.get(&Yaml::String(key.to_string()))
        .or_else(|| h.get(&Yaml::String(format!(":{key}"))))
        .filter(|v| !v.is_null())
}

fn ext_setting_yaml<'a>(s: &'a Settings, placement: &str, key: &str) -> Option<&'a Yaml> {
    placement_hash(s, placement)
        .and_then(|h| hash_lookup(h, key))
        .or_else(|| s.get(key).filter(|v| !v.is_null()))
}

fn ext_setting_str(s: &Settings, placement: &str, key: &str) -> Option<String> {
    match ext_setting_yaml(s, placement, key)? {
        Yaml::String(v) => Some(v.clone()),
        Yaml::Integer(i) => Some(i.to_string()),
        _ => None,
    }
}

fn ext_setting_i64(s: &Settings, placement: &str, key: &str) -> Option<i64> {
    match ext_setting_yaml(s, placement, key)? {
        Yaml::Integer(i) => Some(*i),
        Yaml::String(v) => v.trim().parse().ok(),
        _ => None,
    }
}

fn ext_setting_bool(s: &Settings, placement: &str, key: &str) -> bool {
    match ext_setting_yaml(s, placement, key) {
        Some(Yaml::Boolean(b)) => *b,
        Some(Yaml::String(v)) => matches!(
            v.to_ascii_lowercase().as_str(),
            "yes" | "y" | "true" | "t" | "on" | "1"
        ),
        Some(Yaml::Integer(i)) => *i != 0,
        _ => false,
    }
}

fn ext_setting_value(
    tool: &ExternalToolRow,
    s: &Settings,
    placement: &str,
    key: &str,
) -> Result<Value, Fallback> {
    if let Some(y) = ext_setting_yaml(s, placement, key) {
        return Ok(yaml_to_json(y));
    }
    match key {
        "enabled" => Ok(json!(true)),
        "url" | "target_link_uri" => {
            Ok(tool.url.as_deref().map_or(Value::Null, |u| Value::String(u.to_string())))
        }
        "selection_width" => Ok(json!(800)),
        "selection_height" => Ok(json!(400)),
        _ => Ok(Value::Null),
    }
}

fn yaml_to_json(y: &Yaml) -> Value {
    match y {
        Yaml::Null => Value::Null,
        Yaml::Boolean(b) => json!(b),
        Yaml::Integer(i) => json!(i),
        Yaml::Real(r) => r
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        Yaml::String(s) => Value::String(s.clone()),
        Yaml::Array(a) => Value::Array(a.iter().map(yaml_to_json).collect()),
        Yaml::Hash(h) => {
            let mut m = Map::new();
            for (k, v) in h {
                let ks = match k {
                    Yaml::String(s) => s.strip_prefix(':').unwrap_or(s).to_string(),
                    Yaml::Integer(i) => i.to_string(),
                    _ => continue,
                };
                m.insert(ks, yaml_to_json(v));
            }
            Value::Object(m)
        }
        _ => Value::Null,
    }
}

pub(crate) fn label_for(tool: &ExternalToolRow, s: &Settings, placement: &str) -> String {
    label_for_lang(tool, s, placement, "en")
}

/// `ContextExternalTool#label_for(placement, lang)`: the `lang` label, then
/// its base language's, then the placement's `text`, then the defaults.
pub(crate) fn label_for_lang(tool: &ExternalToolRow, s: &Settings, placement: &str, lang: &str) -> String {
    if let Some(p) = placement_hash(s, placement) {
        if let Some(Yaml::Hash(labels)) = hash_lookup(p, "labels") {
            if let Some(l) = lang_label(labels, lang) {
                return l;
            }
        }
        if let Some(Yaml::String(text)) = hash_lookup(p, "text") {
            if !text.is_empty() {
                return text.clone();
            }
        }
    }
    default_label(tool, s, lang)
}

/// `labels[lang] || labels[lang.split("-").first]`.
fn lang_label(labels: &yaml_rust2::yaml::Hash, lang: &str) -> Option<String> {
    let base = lang.split('-').next().unwrap_or(lang);
    [lang, base].into_iter().find_map(|l| match hash_lookup(labels, l) {
        Some(Yaml::String(v)) if !v.is_empty() => Some(v.clone()),
        _ => None,
    })
}

fn default_label(tool: &ExternalToolRow, s: &Settings, lang: &str) -> String {
    if let Some(Yaml::Hash(labels)) = s.get("labels") {
        if let Some(l) = lang_label(labels, lang) {
            return l;
        }
    }
    if let Some(Yaml::String(text)) = s.get("text") {
        if !text.is_empty() {
            return text.clone();
        }
    }
    if !tool.name.is_empty() {
        tool.name.clone()
    } else {
        "External Tool".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_for_falls_back_through_placement_and_tool_name() {
        let tool = ExternalToolRow {
            id: 7,
            context_type: Some("Course".into()),
            context_id: Some(1),
            name: "My Tool".into(),
            url: Some("http://example.com".into()),
            description: None,
            settings: Some("---\nwiki_page_menu:\n  text: Page Menu\n".into()),
            workflow_state: "public".into(),
            tool_id: None,
            developer_key_id: None,
            is_rce_favorite: false,
            lti_version: "1.1".into(),
        };
        let s = Settings::parse(tool.settings.as_deref());
        assert_eq!(label_for(&tool, &s, "wiki_page_menu"), "Page Menu");
        assert_eq!(label_for(&tool, &s, "wiki_index_menu"), "My Tool");
    }

    #[test]
    fn visibility_rules_match_rails() {
        let teacher = |r: &str| r == "read_as_admin";
        let student = |r: &str| r == "participate_as_student";
        assert!(tool_visible(Some("admins"), &teacher));
        assert!(!tool_visible(Some("admins"), &student));
        assert!(tool_visible(Some("members"), &student));
        assert!(tool_visible(Some("public"), &student));
        assert!(tool_visible(None, &student));
    }
}
