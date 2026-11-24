//! `FeatureFlagsController`: index, show, and enabled_features for
//! accounts, courses, and users (`app/controllers/feature_flags_controller.rb`,
//! `lib/api/v1/feature_flag.rb`). The writes are in `writes`.

mod writes;

use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::response::Response;
use canvas_core::id::GlobalId;
use canvas_db::accounts;
use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Definition, Env, EvalError, Kind, Lookup, Resolved, Target};
use canvas_policy::Policy;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope as FactScope, load};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page};
use crate::policy_flags::PolicyFlags;

pub use writes::routes;

#[derive(Clone, Copy)]
enum Scope {
    Account,
    Course,
    User,
}

impl Scope {
    fn segment(self) -> &'static str {
        match self {
            Scope::Account => "accounts",
            Scope::Course => "courses",
            Scope::User => "users",
        }
    }
}

macro_rules! scoped {
    ($name:ident, $scope:expr, $action:ident) => {
        pub async fn $name(
            State(app): State<AppState>,
            Path(params): Path<Vec<(String, String)>>,
            req: Request,
        ) -> Response {
            api::serve(app, req, move |call| $action(call, $scope, params)).await
        }
    };
}

scoped!(account_index, Scope::Account, index);
scoped!(course_index, Scope::Course, index);
scoped!(user_index, Scope::User, index);
scoped!(account_enabled, Scope::Account, enabled_features);
scoped!(course_enabled, Scope::Course, enabled_features);
scoped!(user_enabled, Scope::User, enabled_features);
scoped!(account_show, Scope::Account, show);
scoped!(course_show, Scope::Course, show);
scoped!(user_show, Scope::User, show);

impl From<EvalError> for Fallback {
    fn from(e: EvalError) -> Fallback {
        match e {
            EvalError::Unported(what) => Fallback(what),
            EvalError::Db(e) => {
                tracing::error!("feature flags: {e}");
                Fallback("database error")
            }
        }
    }
}

impl From<canvas_db::Error> for Fallback {
    fn from(e: canvas_db::Error) -> Fallback {
        EvalError::Db(e).into()
    }
}

/// The request after `require_user`, `get_context`, and
/// `authorized_action(@context, @current_user, :read)`.
struct Authorized<'a> {
    env: Env<'a>,
    target: Target,
    user: i64,
    /// `can_read_site_admin?`
    site_admin_reader: bool,
}

type Outcome = Result<Response, Fallback>;

/// The request after `require_user` and `get_context`.
struct Loaded<'a> {
    env: Env<'a>,
    target: Target,
    user: i64,
}

async fn load_context<'a>(
    call: &'a Call,
    scope: Scope,
    params: &[(String, String)],
) -> Result<Result<Loaded<'a>, ApiError>, Fallback> {
    let Some(login) = &call.ctx.login else {
        return Ok(Err(ApiError::Unauthenticated));
    };
    let user = login.user.id;
    let app = &call.ctx.app;
    let pool = app.db.default_pool();
    let site_admin_id = accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let env = Env {
        pool,
        registry: &app.flags,
        site_admin_id,
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: app.test_mode,
    };
    let raw = params.first().map(|(_, v)| v.as_str()).unwrap_or_default();
    let context = match (scope, raw) {
        (Scope::Account, "self") => ContextRef::Account(call.ctx.domain_root_account.id),
        (Scope::Account, "site_admin") => match site_admin_id {
            Some(id) => ContextRef::Account(id),
            None => return Err(Fallback("Account.site_admin creation")),
        },
        (Scope::Account, "default") => {
            match accounts::special(pool, "default").await? {
                Some(a) => ContextRef::Account(a.id),
                None => return Err(Fallback("Account.default creation")),
            }
        }
        (Scope::User, "self") => ContextRef::User(user),
        (scope, raw) => {
            let Some(id) = GlobalId::parse(raw) else {
                return Err(Fallback("api_find with a non-numeric id"));
            };
            if id.shard() != 0 {
                return Err(Fallback("cross-shard id"));
            }
            match scope {
                Scope::Account => ContextRef::Account(id.0),
                Scope::Course => ContextRef::Course(id.0),
                Scope::User => ContextRef::User(id.0),
            }
        }
    };
    let Some(target) = Target::load(&env, context).await? else {
        return Ok(Err(ApiError::NotFound));
    };
    // `Account.active`, `Course.active`, `User.active`
    let deleted = match &target.kind {
        Kind::Account { account, .. } => account.workflow_state == "deleted",
        Kind::Course { course } => course.workflow_state == "deleted",
        Kind::User(_) => canvas_db::users::find(pool, context.id())
            .await?
            .is_none_or(|u| u.workflow_state == "deleted"),
    };
    if deleted {
        if matches!(target.kind, Kind::Course { .. })
            && matches!(login.source, crate::Source::Token(_))
        {
            return Err(Fallback("deleted course with a token"));
        }
        return Ok(Err(ApiError::NotFound));
    }
    Ok(Ok(Loaded { env, target, user }))
}

async fn authorize<'a>(
    call: &'a Call,
    scope: Scope,
    params: &[(String, String)],
) -> Result<Result<Authorized<'a>, ApiError>, Fallback> {
    authorize_right(call, scope, params, "read").await
}

async fn authorize_right<'a>(
    call: &'a Call,
    scope: Scope,
    params: &[(String, String)],
    right: &str,
) -> Result<Result<Authorized<'a>, ApiError>, Fallback> {
    let Loaded { env, target, user } = match load_context(call, scope, params).await? {
        Ok(l) => l,
        Err(e) => return Ok(Err(e)),
    };
    let mut accounts: Vec<AccountId> = target.chain.iter().map(|a| AccountId(a.id)).collect();
    accounts.extend(env.site_admin_id.map(AccountId));
    accounts.push(AccountId(call.ctx.domain_root_account.id));
    let mut users = vec![UserId(user)];
    let mut courses = vec![];
    match target.context {
        ContextRef::User(id) => users.push(UserId(id)),
        ContextRef::Course(id) => courses.push(CourseId(id)),
        ContextRef::Account(_) => {}
    }
    let facts = load(env.pool, &FactScope { users, accounts, courses }).await?;
    let now = call.ctx.clock.now_naive();
    let me = Some(UserId(user));
    let granted = PolicyFlags::new(env.registry)
        .settle(&env, |flags| {
            let p = Policy::new(&facts, flags, now);
            match target.context {
                ContextRef::Account(id) => facts.accounts.get(&AccountId(id)).map(|a| p.grants(a, me, right)),
                ContextRef::Course(id) => facts.courses.get(&CourseId(id)).map(|c| p.grants(c, me, right)),
                ContextRef::User(id) => facts.users.get(&UserId(id)).map(|u| p.grants(u, me, right)),
            }
        })
        .await?
        .ok_or(Fallback("context outside the loaded facts"))?;
    if !granted {
        return Ok(Err(ApiError::Unauthorized));
    }
    let site_admin_reader = env.site_admin_reader(Some(user)).await?;
    Ok(Ok(Authorized {
        env,
        target,
        user,
        site_admin_reader,
    }))
}

/// `ApplicationController::JS_ENV_SITE_ADMIN_FEATURES`, in order.
const JS_ENV_SITE_ADMIN_FEATURES: &[&str] = &[
    "account_level_blackout_dates",
    "assignment_edit_placement_not_on_announcements",
    "a11y_checker_ga2_features",
    "block_content_editor_toolbar_reorder",
    "commons_new_quizzes",
    "courses_popout_sisid",
    "create_external_apps_side_tray_overrides",
    "dashboard_graphql_integration",
    "developer_key_user_agent_alert",
    "disallow_threaded_replies_fix_alert",
    "disallow_threaded_replies_manage",
    "discussion_ai_survey_link",
    "discussion_checkpoints",
    "discussion_permalink",
    "enhanced_course_creation_account_fetching",
    "explicit_latex_typesetting",
    "feature_flag_ui_sorting",
    "files_a11y_rewrite",
    "files_a11y_rewrite_toggle",
    "files_a11y_folder_duplicates",
    "horizon_course_setting",
    "instui_for_import_page",
    "instui_header",
    "media_links_use_attachment_id",
    "multiselect_gradebook_filters",
    "new_quizzes_media_type",
    "new_quizzes_navigation_updates",
    "permanent_page_links",
    "rce_a11y_resize",
    "rce_find_replace",
    "render_both_to_do_lists",
    "scheduled_feedback_releases",
    "speedgrader_studio_media_capture",
    "validate_call_to_action",
    "block_content_editor_ai_alt_text",
    "ux_list_concluded_courses_in_bp",
];

/// `ApplicationController::JS_ENV_ROOT_ACCOUNT_FEATURES`, in order.
const JS_ENV_ROOT_ACCOUNT_FEATURES: &[&str] = &[
    "accessibility_automatic_scanning",
    "account_level_mastery_scales",
    "ams_root_account_integration",
    "ams_advanced_content_organization",
    "buttons_and_icons_root_account",
    "canvas_apps_sub_account_access",
    "cookie_consent_necessary",
    "course_pace_allow_bulk_pace_assign",
    "course_pace_download_document",
    "course_pace_draft_state",
    "course_pace_pacing_status_labels",
    "course_pace_pacing_with_mastery_paths",
    "course_pace_time_selection",
    "course_pace_weighted_assignments",
    "course_paces_skip_selected_days",
    "create_course_subaccount_picker",
    "disable_iframe_sandbox_file_show",
    "extended_submission_state",
    "file_verifiers_for_quiz_links",
    "grading_rubrics_pagination",
    "institutional_tags",
    "instui_nav",
    "login_registration_ui_identity",
    "lock_lti_registrations",
    "lti_apps_page_instructors",
    "lti_asset_processor",
    "lti_asset_processor_discussions",
    "lti_deactivate_registrations",
    "lti_link_to_apps_from_developer_keys",
    "lti_registrations_next",
    "lti_registrations_templates",
    "lti_registrations_usage_data",
    "lti_registrations_usage_data_dev",
    "lti_registrations_usage_data_low_usage",
    "lti_registrations_usage_tab",
    "lti_toggle_placements",
    "substitution_variable_display",
    "mobile_offline_mode",
    "modules_requirements_allow_percentage",
    "nav_menu_links",
    "non_scoring_rubrics",
    "pendo_extended",
    "product_tours",
    "rce_asr_captioning_improvements",
    "rce_lite_enabled_speedgrader_comments",
    "rce_transform_loaded_content",
    "react_discussions_post",
    "restrict_student_access",
    "rubric_criterion_range",
    "scheduled_page_publication",
    "send_usage_metrics",
    "send_usage_metrics_after_consent",
    "top_navigation_placement",
    "youtube_migration",
    "educator_dashboard",
    "widget_dashboard",
    "default_discussion_options",
    "course_navigation_and_feature_options_permissions",
];

/// `ApplicationController::JS_ENV_BRAND_ACCOUNT_FEATURES`, in order.
const JS_ENV_BRAND_ACCOUNT_FEATURES: &[&str] = &[
    "discussion_checkpoints",
    "embedded_release_notes",
];

fn is_mobile_ua(ua: &str) -> bool {
    let lower = ua.to_ascii_lowercase();
    lower.contains("ipod") || lower.contains("iphone") || lower.contains("ipad") || lower.contains("android")
}

/// `Account#service_enabled?(:account_survey_notifications)` (not in defaults).
fn survey_notifications_enabled(allowed_services: Option<&str>) -> bool {
    let Some(raw) = allowed_services else {
        return false;
    };
    let parts: Vec<&str> = raw.split(',').collect();
    if parts.is_empty() {
        return false;
    }
    let mut enabled = false;
    for part in parts {
        if let Some(rest) = part.strip_prefix('-') {
            if rest == "account_survey_notifications" {
                enabled = false;
            }
        } else {
            let name = part.strip_prefix('+').unwrap_or(part);
            if name == "account_survey_notifications" {
                enabled = true;
            }
        }
    }
    enabled
}

pub async fn environment(State(app): State<AppState>, req: Request) -> Response {
    let mobile_ua = req
        .headers()
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(is_mobile_ua);
    api::serve(app, req, move |call| environment_inner(call, mobile_ua)).await
}

async fn environment_inner(call: Call, mobile_ua: bool) -> Outcome {
    let mobile = mobile_ua || call.params.get("mobile").is_some();
    if !mobile && call.ctx.login.is_none() {
        return Ok(call.error(ApiError::Unauthenticated));
    }
    let app = &call.ctx.app;
    let pool = app.db.default_pool();
    let Some(site_admin) = accounts::special(pool, "site_admin").await? else {
        return Err(Fallback("Account.site_admin creation"));
    };
    let root_id = call.ctx.domain_root_account.id;
    let env = Env {
        pool,
        registry: &app.flags,
        site_admin_id: Some(site_admin.id),
        domain_root_account_id: Some(root_id),
        local: app.test_mode,
    };
    let site_admin_target = Target::load(&env, ContextRef::Account(site_admin.id))
        .await?
        .ok_or(Fallback("Account.site_admin creation"))?;
    let root_target = Target::load(&env, ContextRef::Account(root_id))
        .await?
        .ok_or(Fallback("root account missing"))?;
    let root_layout = accounts::layout(pool, root_id).await?;
    let survey_enabled = survey_notifications_enabled(
        root_layout.as_ref().and_then(|l| l.allowed_services.as_deref()),
    );

    // If a user is logged in, `brand_config_account` may resolve to a sub-account of
    // `domain_root_account`. Only fall back if any sub-account of `root_id` overrides
    // one of `JS_ENV_BRAND_ACCOUNT_FEATURES`.
    if call.ctx.login.is_some()
        && canvas_db::feature_flag_writes::any_subaccount_flag(
            pool,
            root_id,
            JS_ENV_BRAND_ACCOUNT_FEATURES,
        )
        .await?
    {
        return Err(Fallback("brand account below the root"));
    }

    let mut out = Map::new();
    for &f in JS_ENV_SITE_ADMIN_FEATURES {
        out.insert(f.to_string(), json!(env.feature_enabled(&site_admin_target, f).await?));
    }
    for &f in JS_ENV_ROOT_ACCOUNT_FEATURES {
        out.insert(f.to_string(), json!(env.feature_enabled(&root_target, f).await?));
    }
    out.insert("account_survey_notifications".into(), json!(survey_enabled));
    for &f in JS_ENV_BRAND_ACCOUNT_FEATURES {
        out.insert(f.to_string(), json!(env.feature_enabled(&root_target, f).await?));
    }
    Ok(call.json(Value::Object(out)))
}

/// `Feature.applicable_features(context, type:)`.
fn applicable<'r>(a: &Authorized<'r>, kind: Option<&str>) -> Vec<&'r Definition> {
    a.env
        .registry
        .all()
        .iter()
        .filter(|d| a.target.applicable(d.applies_to) && kind.is_none_or(|k| d.kind == k))
        .collect()
}

async fn index(call: Call, scope: Scope, params: Vec<(String, String)>) -> Outcome {
    let a = match authorize(&call, scope, &params).await? {
        Ok(a) => a,
        Err(e) => return Ok(call.error(e)),
    };
    let features = applicable(&a, call.params.get("type"));
    let Some(page) = Page::from_params(&call.params, features.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let hide_inherited = call.params.boolean("hide_inherited_enabled");
    let opts = Lookup {
        override_hidden: a.site_admin_reader,
        hide_shadowed: !a.site_admin_reader,
        ..Lookup::default()
    };
    let mut out = Vec::new();
    for def in page.slice(&features) {
        let Some(flag) = a.env.lookup(&a.target, &def.feature, opts).await? else {
            continue;
        };
        if hide_inherited && flag.enabled() && flag.locked(a.target.context) {
            continue;
        }
        let mut json = def.feature_json();
        json["feature_flag"] = flag_json(&a, def, &flag).await?;
        out.push(json);
    }
    // polymorphic_url([:api_v1, @context, :features]); site admin's to_param is "site_admin"
    let param = match a.target.is_site_admin() {
        true => "site_admin".to_string(),
        false => a.target.context.id().to_string(),
    };
    let base = format!("{}/api/v1/{}/{param}/features", call.origin, scope.segment());
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

async fn enabled_features(call: Call, scope: Scope, params: Vec<(String, String)>) -> Outcome {
    let a = match authorize(&call, scope, &params).await? {
        Ok(a) => a,
        Err(e) => return Ok(call.error(e)),
    };
    let mut names = Vec::new();
    for def in applicable(&a, None) {
        let flag = a.env.lookup(&a.target, &def.feature, Lookup::default()).await?;
        if flag.is_some_and(|f| f.enabled()) {
            names.push(Value::String(def.feature.clone()));
        }
    }
    Ok(call.json(Value::Array(names)))
}

async fn show(call: Call, scope: Scope, params: Vec<(String, String)>) -> Outcome {
    let a = match authorize(&call, scope, &params).await? {
        Ok(a) => a,
        Err(e) => return Ok(call.error(e)),
    };
    let feature = params.get(1).map(|(_, v)| v.as_str()).unwrap_or_default();
    if !a.env.registry.exists(feature) {
        return Ok(call.error(ApiError::NotFound));
    }
    let opts = Lookup {
        override_hidden: a.site_admin_reader,
        hide_shadowed: !a.site_admin_reader,
        ..Lookup::default()
    };
    let (Some(def), Some(flag)) = (
        a.env.registry.get(feature),
        a.env.lookup(&a.target, feature, opts).await?,
    ) else {
        return Ok(call.error(ApiError::NotFound));
    };
    Ok(call.json(flag_json(&a, def, &flag).await?))
}

/// `feature_flag_json(flag, context, current_user, session)`.
async fn flag_json(a: &Authorized<'_>, def: &Definition, flag: &Resolved) -> Result<Value, Fallback> {
    let ctx = a.target.context;
    let mut h = Map::new();
    match flag {
        Resolved::Default(_) => {
            h.insert("feature".into(), json!(def.feature));
            h.insert("state".into(), json!(flag.state()));
        }
        _ => {
            let fc = flag.context().ok_or(Fallback("flag on an unknown context type"))?;
            h.insert("feature".into(), json!(def.feature));
            h.insert("context_id".into(), json!(fc.id()));
            h.insert("context_type".into(), json!(fc.type_name()));
            h.insert("state".into(), json!(flag.state()));
            h.insert("locking_account_id".into(), Value::Null);
        }
    }
    let transitions = a
        .env
        .transitions(def, Some(a.user), &a.target, flag.state())
        .await?;
    h.insert("transitions".into(), Value::Object(transitions));
    h.insert("locked".into(), json!(flag.locked(ctx)));
    if a.site_admin_reader {
        let hidden = flag.hidden()
            || (!flag.default()
                && flag.context() == Some(ctx)
                && a.env.unhides_feature(def, ctx).await?);
        h.insert("hidden".into(), json!(hidden));
    }
    let inherited = Lookup {
        inherited_only: true,
        ..Lookup::default()
    };
    let parent = a.env.lookup(&a.target, &def.feature, inherited).await?;
    h.insert(
        "parent_state".into(),
        parent.map_or(Value::Null, |p| json!(p.state())),
    );
    Ok(Value::Object(h))
}
