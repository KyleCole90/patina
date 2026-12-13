//! Actions that stop at a check that is off by default: Ada chat, study
//! tools, Canvas Career's user experiences, and the site admin's plugin
//! settings. Each answers the global `require_user` and its refusal here;
//! past it, the action goes to Rails.

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::response::Response;
use axum::routing::{get, post};
use canvas_db::feature_flags::ContextRef;
use canvas_policy::facts::Settings;
use serde_json::json;
use yaml_rust2::Yaml;

use super::ported;
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::policy_flags::enabled;
use crate::routes::auth::session_cookie::SessionHash;
use crate::routes::courses::{english, english_context, find_course};
use crate::routes::sis_jobs::require_user;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/ada_chat_popup", ported(get(ada_chat_popup)))
        .route("/api/v1/courses/{course_id}/study_assist", ported(post(study_assist)))
        .route("/api/v1/career/enabled", ported(get(career_enabled)))
        .route("/api/v1/career/experience_summary", ported(get(career_experience_summary)))
        .route("/api/v1/career/switch_experience", ported(post(career_switch_experience)))
        .route("/career/switch_experience", ported(post(career_switch_experience)))
        .route("/api/v1/career/switch_role", ported(post(career_switch_role)))
        .route(
            "/api/v1/career/user_experiences",
            ported(post(create_user_experience).delete(destroy_user_experience)),
        )
        .route(
            "/api/v1/plugins/{id}",
            ported(
                get(crate::routes::registration::plugins::api_show)
                    .put(crate::routes::registration::plugins::api_update),
            ),
        )
        .route("/plugins", ported(get(crate::routes::registration::plugins::index)))
}

/// `AdaChatPopupController#show`: `not_found` unless the root account has
/// `ada_chatbot`, else `show.html.erb` without a layout, never framed. A
/// JSON request finds no template there.
async fn ada_chat_popup(State(app): State<AppState>, req: Request) -> Response {
    let headers = req.headers().clone();
    let xhr = crate::page::error_pages::is_xhr(&headers);
    crate::page::serve(app, req, move |mut r| async move {
        if r.ctx.login.as_ref().is_none_or(|l| l.pseudonym.is_none()) {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        let root = ContextRef::Account(r.ctx.domain_root_account.id);
        if !enabled(&r.ctx, root, "ada_chatbot").await? {
            return Err(Fallback::NOT_FOUND);
        }
        let mut res = if r.html_format {
            axum::response::IntoResponse::into_response(axum::response::Html(include_str!(
                "../../templates/gated/ada_chat_popup.html"
            )))
        } else {
            // `render layout: false` only has an HTML template. Rails
            // rescues MissingTemplate at :info, without an ErrorReport.
            r.ctx.localized = true;
            crate::page::error_pages::render_missing_template_at(&mut r, &headers, Default::default()).await?
        };
        let success = res.status().is_success();
        let h = res.headers_mut();
        h.insert("x-frame-options", axum::http::HeaderValue::from_static("DENY"));
        // `after_action :cache_buster`, which skips an XHR
        if !xhr && success {
            h.insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
            h.insert(header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
        }
        if success {
            super::misc::ensure_web_session_cookie(&r.ctx, &headers, r.ctx.request_context.as_ref(), &mut res).await;
        }
        Ok(res)
    })
    .await
}

/// `StudyAssistController#create` up to `require_study_assist_enabled`.
async fn study_assist(State(app): State<AppState>, Path(raw): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| async move {
        if let Some(res) = require_user(&call)? {
            return Ok(res);
        }
        english(&call, None).await?;
        let course = match find_course(&call, &raw).await? {
            Ok(c) => c,
            Err(res) => return Ok(res),
        };
        english_context(&call, &course).await?;
        if enabled(&call.ctx, ContextRef::Course(course.id), "study_assist").await? {
            // `require_student_access`, then `require_cedar_enabled`:
            // `CedarClient.enabled?` is false
            let e = match crate::routes::polls_ai::Env::new(&call).await? {
                Ok(e) => e,
                Err(err) => return Ok(call.error(err)),
            };
            if !e.course_grants(course.id, &["participate_as_student"]).await?[0] {
                return Ok(call.error(ApiError::Unauthorized));
            }
            let body = json!({ "error": "Study tools are temporarily unavailable." });
            return Ok(call.error(ApiError::Json(StatusCode::SERVICE_UNAVAILABLE, body)));
        }
        let body = json!({ "error": "Study tools aren't enabled for this course." });
        Ok(call.error(ApiError::Json(StatusCode::NOT_FOUND, body)))
    })
    .await
}

/// `CareerExperienceController#enabled`.
async fn career_enabled(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| async move {
        if let Some(res) = require_user(&call)? {
            return Ok(res);
        }
        let enabled = career_affiliated(&call).await?;
        Ok(call.json(json!({ "enabled": enabled })))
    })
    .await
}

/// `CanvasCareer::UserExperiencesController#create`, behind
/// `require_feature_flag`'s `not_found` (a `RoutingError`) for an
/// institution with no career accounts: the user's experience under the
/// domain root, created or undestroyed.
async fn create_user_experience(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |call| async move {
        let me = match career_user(&call).await? {
            Ok(me) => me,
            Err(res) => return Ok(res),
        };
        use canvas_db::users_rows as db;
        let root = call.ctx.domain_root_account.id;
        let pool = call.ctx.app.db.default_pool();
        let now = call.ctx.clock.now_naive();
        // `first_or_initialize`, then `undestroy` or `save!`
        match db::career_experience_first(pool, me, root).await? {
            None => db::career_experience_create(pool, me, root, now).await?,
            Some((id, state)) if state == "deleted" => {
                // `undestroy`'s `save!` runs the uniqueness validation over
                // active rows; the API rescues `RecordInvalid` with a 422
                if db::career_experience_active(pool, me, root).await?.is_some() {
                    api::locale::english(&call.ctx, api::locale::Context::None).await?;
                    return Ok(api::error::record_invalid(&call, &[("user_id", "has already been taken", "taken")]));
                }
                db::career_experience_set_state(pool, id, "active", now).await?;
            }
            Some(_) => {}
        }
        Ok(call.error(ApiError::Json(StatusCode::CREATED, json!({ "workflow_state": "active" }))))
    })
    .await
}

/// `CanvasCareer::UserExperiencesController#destroy`: the active experience
/// soft-deleted, else a 404 of its own.
async fn destroy_user_experience(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |call| async move {
        let me = match career_user(&call).await? {
            Ok(me) => me,
            Err(res) => return Ok(res),
        };
        use canvas_db::users_rows as db;
        let pool = call.ctx.app.db.default_pool();
        let Some(id) = db::career_experience_active(pool, me, call.ctx.domain_root_account.id).await? else {
            return Ok(call.error(ApiError::Json(
                StatusCode::NOT_FOUND,
                json!({ "error": "user experience not found" }),
            )));
        };
        db::career_experience_set_state(pool, id, "deleted", call.ctx.clock.now_naive()).await?;
        Ok(call.json(json!({ "workflow_state": "deleted" })))
    })
    .await
}

/// The global `require_user`, then `require_feature_flag`: the user's id,
/// or the response either refusal renders.
async fn career_user(call: &Call) -> Result<Result<i64, Response>, Fallback> {
    if let Some(res) = require_user(call)? {
        return Ok(Err(res));
    }
    if !career_affiliated(call).await? {
        return Ok(Err(call.error(ApiError::Status(StatusCode::NOT_FOUND))));
    }
    let me = call.ctx.login.as_ref().map(|l| l.user.id).ok_or(Fallback::LOGIN_REQUIRED)?;
    Ok(Ok(me))
}

/// `ExperienceResolver.career_affiliated_institution?`:
/// `root_account.settings[:horizon_account_ids].present?`.
async fn career_affiliated(call: &Call) -> Result<bool, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let text = canvas_db::notify_store::account_settings(pool, call.ctx.domain_root_account.id).await?;
    Ok(match Settings::parse(text.as_deref()).get("horizon_account_ids") {
        None | Some(Yaml::Boolean(false)) => false,
        Some(Yaml::String(s)) => !s.trim().is_empty(),
        Some(Yaml::Array(a)) => !a.is_empty(),
        Some(Yaml::Hash(h)) => !h.is_empty(),
        Some(_) => true,
    })
}

fn career_account_ids_from_settings(settings: &Settings) -> Vec<i64> {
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
pub(crate) async fn career_redirect(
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
    let mut res = super::auth::login_redirect::halted_before_cache_buster(crate::redirect::found(&loc));
    super::misc::ensure_web_session_cookie(&req.ctx, headers, req.ctx.request_context.as_ref(), &mut res).await;
    Ok(Some(res))
}

pub(super) struct CareerExperience {
    pub current: &'static str,
    pub available: Vec<&'static str>,
    pub config: serde_json::Value,
}

/// ExperienceResolver#resolve with an explicit course or account.
/// Account#horizon_account? gates both the app choice and redirects
/// from a Career account context, including redirects to the login page.
pub(super) async fn horizon_account(ctx: &crate::Ctx, id: i64) -> Result<bool, Fallback> {
    let chain = canvas_db::page_env_store::account_chain_settings(ctx.app.db.default_pool(), id).await?;
    Ok(crate::page::env_helpers::account_inherited_bool(&chain, "horizon_account", false)
        && crate::policy_flags::enabled(ctx, canvas_db::feature_flags::ContextRef::Account(id), "horizon_course_setting").await?)
}

async fn career_context(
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

/// `GET /api/v1/career/experience_summary` (`CareerExperienceController#experience_summary`).
async fn career_experience_summary(State(app): State<AppState>, req: Request) -> Response {
    let headers = req.headers().clone();
    api::serve(app, req, move |call| async move {
        if let Some(res) = require_user(&call)? {
            return Ok(res);
        }
        let me = call.ctx.user_id().ok_or(Fallback::LOGIN_REQUIRED)?;
        let summary = career_experience(&call.ctx, &headers, me, None).await?;
        Ok(call.json(json!({
            "current_app": summary.current,
            "available_apps": summary.available,
        })))
    })
    .await
}

async fn career_config_raw(pool: &canvas_db::PgPool, test_mode: bool) -> Option<String> {
    crate::dynamic_settings::find(None)
        .tree("private")
        .get_failsafe(Some(pool), test_mode, "canvas_career.yml")
        .await
}

/// `CanvasCareer::Config`'s parsed YAML, for callers that index it.
pub(super) async fn career_config_yaml(pool: &canvas_db::PgPool, test_mode: bool) -> Yaml {
    let raw = career_config_raw(pool, test_mode).await.unwrap_or_default();
    yaml_rust2::YamlLoader::load_from_str(&raw)
        .ok()
        .and_then(|mut v| v.pop())
        .unwrap_or(Yaml::Hash(Default::default()))
}

pub(super) async fn career_config(ctx: &crate::Ctx) -> Result<serde_json::Value, Fallback> {
    let raw = career_config_raw(ctx.app.db.default_pool(), ctx.app.test_mode).await;
    match raw {
        Some(raw) => api::raised::yaml_json_utc(&api::raised::yaml(&raw)?),
        None => Ok(json!({})),
    }
}

/// ApplicationController#show_career_switch? tests available roles,
/// independent of the preferred app, launch URLs and current context.
pub(crate) async fn show_career_switch(ctx: &crate::Ctx, me: i64, settings: &Settings) -> Result<bool, Fallback> {
    let (_, _, provider, learner) = career_associations(ctx, me, settings, false).await?;
    Ok(provider || learner)
}

async fn career_associations(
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

pub(super) async fn career_experience(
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
pub(super) async fn career_apps(
    call: &Call,
    me: i64,
    headers: &axum::http::HeaderMap,
) -> Result<(&'static str, Vec<&'static str>), Fallback> {
    let summary = career_experience(&call.ctx, headers, me, None).await?;
    Ok((summary.current, summary.available))
}

/// `POST /api/v1/career/switch_experience` and `POST /career/switch_experience`.
async fn career_switch_experience(State(app): State<AppState>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = req.uri().path().starts_with("/api/") || crate::routes::inbox::wants_json(&req);
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| async move {
        if call.ctx.api {
            if let Some(res) = require_user(&call)? {
                return Ok(res);
            }
        } else if call.ctx.login.as_ref().is_none_or(|l| l.pseudonym.is_none()) {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        let exp = call.params.get("experience").unwrap_or("");
        if !matches!(exp, "academic" | "career") {
            let res = call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "error": "invalid_experience" })));
            return Ok(if call.ctx.api { res } else { crate::routes::auth::login_redirect::cache_buster(xhr, res) });
        }
        let pool = call.ctx.app.db.default_pool();
        let key = &call.ctx.app.cookie_key;
        let now_ts = call.ctx.clock.now().timestamp();
        let mut sess = if call.ctx.session_cookie.is_some() {
            SessionHash::from_headers_with_expiry(key, &headers, now_ts, call.ctx.session_expire_after)
        } else {
            SessionHash::from_ctx(&call.ctx)
        };
        if call.ctx.session_cookie.is_none()
            && let Some(l) = &call.ctx.login
            && matches!(l.source, crate::auth::Source::Session)
        {
            let base = crate::session_sync::global_base(pool).await?;
            let gid = base + l.real.as_ref().map_or(l.user.id, |r| r.user.id);
            sess.set_i64("user_id", gid);
        }
        sess.set_str("career_experience_preference", exp);
        let mut res = if wants_json {
            call.json(json!({ "experience": exp }))
        } else {
            let loc = if exp == "career" {
                format!("{}/career", call.origin)
            } else {
                format!("{}/", call.origin)
            };
            crate::redirect::found(&loc)
        };
        if !call.ctx.api {
            res = crate::routes::auth::login_redirect::cache_buster(xhr, res);
        }
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
        Ok(res)
    })
    .await
}

/// `POST /api/v1/career/switch_role`.
async fn career_switch_role(State(app): State<AppState>, req: Request) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = req.uri().path().starts_with("/api/") || crate::routes::inbox::wants_json(&req);
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| async move {
        if let Some(res) = require_user(&call)? {
            return Ok(res);
        }
        let role = call.params.get("role").unwrap_or("");
        if !matches!(role, "learner" | "learning_provider") {
            return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "error": "invalid_role" }))));
        }
        let pool = call.ctx.app.db.default_pool();
        let key = &call.ctx.app.cookie_key;
        let now_ts = call.ctx.clock.now().timestamp();
        let mut sess = if call.ctx.session_cookie.is_some() {
            SessionHash::from_headers_with_expiry(key, &headers, now_ts, call.ctx.session_expire_after)
        } else {
            SessionHash::from_ctx(&call.ctx)
        };
        if call.ctx.session_cookie.is_none()
            && let Some(l) = &call.ctx.login
            && matches!(l.source, crate::auth::Source::Session)
        {
            let base = crate::session_sync::global_base(pool).await?;
            let gid = base + l.real.as_ref().map_or(l.user.id, |r| r.user.id);
            sess.set_i64("user_id", gid);
        }
        sess.set_str("canvas_career_role_preference", role);
        let mut res = if wants_json {
            call.json(json!({ "role": role }))
        } else {
            let loc = crate::redirect::back_or(&headers, &call.origin, format!("{}/", call.origin))
                .unwrap_or_else(|| format!("{}/", call.origin));
            crate::redirect::found(&loc)
        };
        if !call.ctx.api {
            res = crate::routes::auth::login_redirect::cache_buster(xhr, res);
        }
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
        Ok(res)
    })
    .await
}
