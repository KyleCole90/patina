//! The part of `routes::gated` other areas use; the rest is in
//! rust/crates/web-auth/src/routes/gated.rs.

use axum::response::Response;
use canvas_db::feature_flags::ContextRef;
use canvas_policy::facts::Settings;
use serde_json::json;
use yaml_rust2::Yaml;
use crate::api;
use crate::api::{Call, Fallback};
use crate::policy_flags::enabled;
use crate::routes::auth::session_cookie::SessionHash;

pub fn career_account_ids_from_settings(settings: &Settings) -> Vec<i64> {
    match settings.get("horizon_account_ids") {
        Some(Yaml::Array(arr)) => arr
            .iter()
            .filter_map(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            .collect(),
        _ => Vec::new(),
    }
}

/// HorizonMode#load_canvas_career is installed only on selected HTML
/// actions. An invitation or explicit force_classic bypasses the redirect.
pub async fn career_redirect(
    req: &crate::page::Req,
    headers: &axum::http::HeaderMap,
) -> Result<Option<Response>, Fallback> {
    let Some(me) = req.ctx.user_id() else { return Ok(None) };
    if req.ctx.api || req.params.boolean("force_classic") || req.params.get("invitation").is_some_and(|s| !s.trim().is_empty()) {
        return Ok(None);
    }
    match crate::route_actions::find("GET", &req.path) {
        Some(("assignments", "index" | "show" | "syllabus")
            | ("announcements" | "context_modules" | "discussion_topics" | "outcomes" | "quizzes/quizzes"
                | "rubrics" | "submissions" | "wiki_pages", "index" | "show")
            | ("account_grading_settings" | "authentication_providers" | "brand_configs" | "conversations"
                | "developer_keys" | "files" | "role_overrides" | "sub_accounts" | "terms_api", "index")
            | ("context", "roster") | ("calendars", "show") | ("courses", "settings" | "index")
            | ("gradebooks", "show" | "grade_summary") | ("eportfolios", "user_index")
            | ("account_notifications", "render_past_global_announcements") | ("users", "user_dashboard")
            | ("accounts", "show" | "users" | "sis_import" | "admin_tools" | "settings")
            | ("profile", "show" | "settings" | "communication" | "content_shares" | "qr_mobile_login")) => {}
        _ => return Ok(None),
    }
    let pool = req.ctx.app.db.default_pool();
    let raw = canvas_db::notify_store::account_settings(pool, req.ctx.domain_root_account.id).await?;
    if !raw.as_deref().is_some_and(|v| v.contains("horizon_account_ids")) {
        return Ok(None);
    }
    let mut path = req.path.trim_start_matches('/').split('/');
    let target = match (path.next(), path.next()) {
        (Some("courses"), Some(id)) => id.parse().ok().map(ContextRef::Course),
        (Some("accounts"), Some(id)) => Some(ContextRef::Account(crate::page::account_id_param(req, id).await?)),
        _ => None,
    };
    let experience = career_experience(&req.ctx, headers, me, target).await?;
    if experience.current == "academic" {
        return Ok(None);
    }
    let loc = format!("{}/career{}", req.base_url(), req.fullpath);
    let res = super::auth::login_redirect::halted_before_cache_buster(crate::redirect::found(&loc));
    Ok(Some(res))
}

pub struct CareerExperience {
    pub current: &'static str,
    pub available: Vec<&'static str>,
    pub config: serde_json::Value,
}

/// ExperienceResolver#resolve with an explicit course or account.
/// Account#horizon_account? gates both the app choice and redirects
/// from a Career account context, including redirects to the login page.
pub async fn horizon_account(ctx: &crate::Ctx, id: i64) -> Result<bool, Fallback> {
    let chain = canvas_db::page_env_store::account_chain_settings(ctx.app.db.default_pool(), id).await?;
    Ok(crate::page::env_helpers::account_inherited_bool(&chain, "horizon_account", false)
        && crate::policy_flags::enabled(ctx, canvas_db::feature_flags::ContextRef::Account(id), "horizon_course_setting").await?)
}

pub async fn career_context(
    ctx: &crate::Ctx,
    target: ContextRef,
    me: i64,
    prefers_learner: bool,
    career_at_root: bool,
    config: &serde_json::Value,
) -> Result<&'static str, Fallback> {
    use canvas_policy::ids::{AccountId, CourseId, UserId};
    use canvas_policy::facts::EnrollmentType;
    use canvas_policy::load::{load, Scope};
    let pool = ctx.app.db.default_pool();
    let user = UserId(me);
    let site_admin = crate::site_admin::id(ctx).await?;
    let mut scope = Scope {
        users: vec![user],
        accounts: vec![AccountId(ctx.domain_root_account.id), AccountId(site_admin)],
        ..Default::default()
    };
    let course = match target {
        ContextRef::Course(id) => {
            let Some(c) = canvas_db::nav_tabs::course(pool, id).await? else { return Ok("academic") };
            if !c.horizon_course || !enabled(ctx, ContextRef::Account(c.account_id), "horizon_course_setting").await? {
                return Ok("academic");
            }
            scope.courses.push(CourseId(id));
            Some(CourseId(id))
        }
        ContextRef::Account(id) => {
            if !horizon_account(ctx, id).await? {
                return Ok("academic");
            }
            scope.accounts.push(AccountId(id));
            None
        }
        _ => return Ok("academic"),
    };
    let facts = load(pool, &scope).await?;
    let env = canvas_flags::Env {
        pool,
        registry: &ctx.app.flags,
        domain_root_account_id: Some(ctx.domain_root_account.id),
        site_admin_id: Some(site_admin),
        local: ctx.app.test_mode,
    };
    let provider = crate::policy_flags::PolicyFlags::new(&ctx.app.flags).settle(&env, |flags| {
        let policy = canvas_policy::Policy::new(&facts, flags, ctx.clock.now_naive());
        match target {
            ContextRef::Account(id) => facts.accounts.get(&AccountId(id)).is_some_and(|a| policy.grants(a, Some(user), "read_as_admin")),
            ContextRef::Course(id) => facts.courses.get(&CourseId(id)).is_some_and(|c| policy.grants(c, Some(user), "read_as_admin")),
            _ => false,
        }
    }).await?;
    let learner = course.is_some_and(|id| facts.enrollments.iter().any(|e|
        e.user == user && e.course == id && matches!(e.kind, EnrollmentType::Student | EnrollmentType::StudentView)
            && !matches!(e.workflow_state.as_str(), "deleted" | "rejected")
    ));
    let launch = |k: &str| config[k].as_str().is_some_and(|s| !s.trim().is_empty());
    if launch("learning_provider_launch_url") && provider && (!prefers_learner || !learner) {
        Ok("career_learning_provider")
    } else if career_at_root || (launch("learner_launch_url") && learner && (prefers_learner || !provider)) {
        Ok("career_learner")
    } else {
        Ok("academic")
    }
}

pub async fn career_config_raw(pool: &canvas_db::PgPool, test_mode: bool) -> Option<String> {
    crate::dynamic_settings::find(None)
        .tree("private")
        .get_failsafe(Some(pool), test_mode, "canvas_career.yml")
        .await
}

/// `CanvasCareer::Config`'s parsed YAML, for callers that index it.
pub async fn career_config_yaml(pool: &canvas_db::PgPool, test_mode: bool) -> Yaml {
    let raw = career_config_raw(pool, test_mode).await.unwrap_or_default();
    yaml_rust2::YamlLoader::load_from_str(&raw)
        .ok()
        .and_then(|mut v| v.pop())
        .unwrap_or(Yaml::Hash(Default::default()))
}

pub async fn career_config(ctx: &crate::Ctx) -> Result<serde_json::Value, Fallback> {
    let raw = career_config_raw(ctx.app.db.default_pool(), ctx.app.test_mode).await;
    match raw {
        Some(raw) => api::raised::yaml_json_utc(&api::raised::yaml(&raw)?),
        None => Ok(json!({})),
    }
}

/// ApplicationController#show_career_switch? tests available roles,
/// independent of the preferred app, launch URLs and current context.
pub async fn show_career_switch(ctx: &crate::Ctx, me: i64, settings: &Settings) -> Result<bool, Fallback> {
    let (_, _, provider, learner) = career_associations(ctx, me, settings, false).await?;
    Ok(provider || learner)
}

pub async fn career_associations(
    ctx: &crate::Ctx, me: i64, settings: &Settings, career_at_root: bool,
) -> Result<(bool, bool, bool, bool), Fallback> {
    let pool = ctx.app.db.default_pool();
    let root_id = ctx.domain_root_account.id;
    let career_ids = career_account_ids_from_settings(settings);
    Ok(if career_ids.is_empty() {
        (true, false, false, false)
    } else {
        let data = canvas_db::users_rows::career_resolver_data(pool, me, root_id).await?;
        let has_career_au = !data.account_user_account_ids.is_empty()
            && (data.account_user_account_ids.iter().any(|id| career_ids.contains(id))
                || data.account_chains.iter().any(|(_, chain)| chain.iter().any(|id| career_ids.contains(id))));
        let has_academic_au = !data.account_user_account_ids.is_empty()
            && data.account_chains.iter().any(|(_, chain)| !chain.iter().any(|id| career_ids.contains(id)));
        let has_career_assoc = career_at_root
            || data.enrollment_horizon_flags.contains(&true)
            || has_career_au
            || data.has_active_experience;
        let has_academic_assoc = !career_at_root
            && (data.enrollment_horizon_flags.contains(&false) || has_academic_au);
        let lp_role = data
            .career_enrollment_roles
            .iter()
            .any(|t| matches!(t.as_str(), "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"))
            || has_career_au;
        let learner_role = data
            .career_enrollment_roles
            .iter()
            .any(|t| matches!(t.as_str(), "StudentEnrollment" | "StudentViewEnrollment" | "ObserverEnrollment"))
            || data.has_active_experience;
        (has_academic_assoc, has_career_assoc, lp_role, learner_role)
    })
}

pub async fn career_experience(
    ctx: &crate::Ctx, headers: &axum::http::HeaderMap, me: i64, target: Option<ContextRef>,
) -> Result<CareerExperience, Fallback> {
    let pool = ctx.app.db.default_pool();
    let root_id = ctx.domain_root_account.id;
    let text = canvas_db::notify_store::account_settings(pool, root_id).await?;
    let root_settings = Settings::parse(text.as_deref());
    let horizon_flag = enabled(ctx, ContextRef::Account(root_id), "horizon_course_setting").await?;
    let career_at_root = horizon_flag
        && match root_settings.get("horizon_account") {
            Some(Yaml::Hash(h)) => h.get(&Yaml::String("value".into())).or_else(|| h.get(&Yaml::String(":value".into()))).and_then(|v| v.as_bool()).unwrap_or(false),
            Some(Yaml::Boolean(b)) => *b,
            _ => false,
        };

    let sess = SessionHash::from_headers_with_expiry(
        &ctx.app.cookie_key,
        headers,
        ctx.clock.now().timestamp(),
        ctx.session_expire_after,
    );
    let prefers_career = sess.get_str("career_experience_preference").as_deref() == Some("career");
    let prefers_academic = !prefers_career;
    let prefers_learner = sess.get_str("canvas_career_role_preference").as_deref() == Some("learner");
    let prefers_lp = !prefers_learner;

    let (has_academic, has_career, has_lp_roles, has_learner_roles) =
        career_associations(ctx, me, &root_settings, career_at_root).await?;

    let config = career_config(ctx).await?;
    let launch = |k: &str| config[k].as_str().is_some_and(|s| !s.trim().is_empty());
    let resolve_academic = has_academic && (prefers_academic || !has_career);
    let resolve_lp = launch("learning_provider_launch_url")
        && has_career
        && (prefers_career || !has_academic)
        && has_lp_roles
        && (prefers_lp || !has_learner_roles);
    let resolve_learner = launch("learner_launch_url")
        && has_career
        && (prefers_career || !has_academic)
        && has_learner_roles
        && (prefers_learner || !has_lp_roles);

    let current = if let Some(target) = target {
        career_context(ctx, target, me, prefers_learner, career_at_root, &config).await?
    } else if resolve_academic {
        "academic"
    } else if resolve_lp {
        "career_learning_provider"
    } else if resolve_learner {
        "career_learner"
    } else if career_at_root {
        "career_learner"
    } else {
        "academic"
    };

    let mut available = Vec::new();
    if has_academic {
        available.push("academic");
    }
    if has_lp_roles {
        available.push("career_learning_provider");
    }
    if has_learner_roles {
        available.push("career_learner");
    }

    Ok(CareerExperience { current, available, config })
}

/// Contextless `CanvasCareer::ExperienceResolver`, also used by
/// `HorizonMode#load_canvas_career` on the user's ePortfolio list.
pub async fn career_apps(
    call: &Call,
    me: i64,
    headers: &axum::http::HeaderMap,
) -> Result<(&'static str, Vec<&'static str>), Fallback> {
    let summary = career_experience(&call.ctx, headers, me, None).await?;
    Ok((summary.current, summary.available))
}
