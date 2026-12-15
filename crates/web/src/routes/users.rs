//! Route group `users` (`rust/docs/route-groups.md`):
//! `users` (non-dashboard actions), `profile`, `custom_data`,
//! `notification_preferences`, `page_views`, `user_observees`,
//! `observer_alerts_api`, `observer_alert_thresholds_api`,
//! `observer_pairing_codes_api`, `comm_messages_api`, `messages`.
//!
//! Routes owned by other groups (e.g. `dashboard`'s `/`, `/dashboard*`,
//! `dashboard_positions`, `course_nicknames`, `favorites`, `activity_stream`,
//! `missing_submissions`, `todo`, `history`, `files`'s `/api/v1/users/{user_id}/files`,
//! `profile.rs`'s `/profile/communication`) are intentionally not re-registered here.

pub(crate) mod confirmations;
mod create;
pub(crate) mod custom_data;
mod extra_actions;
pub(crate) mod merge;
pub(crate) mod model_json;
mod notifications;
mod observers;
mod pages;
pub(crate) mod pg_error;
pub(crate) mod prefs;
pub(crate) mod profile_api;
pub(crate) mod profile_settings;
pub(crate) use profile_settings::{other_profile_form, own_profile_main, readable_enrollment_type};
pub(crate) use extra_actions::{become_user_redirect, become_user_redirect_at};
mod profile_update;
pub(crate) mod show_page;
pub(crate) use show_page::password_policy_json;
pub(crate) mod user_list;
pub(crate) mod user_list_v1;
pub(crate) mod recaptcha;
pub(crate) mod user_save;
pub(crate) use profile_api::user_list_v1_preferred as profile_api_user_list_preferred;
mod diigo;
mod w16_routes;
mod w16_b2;
mod fuc_tail;
mod fuc_tail3;

use axum::Router;
use axum::response::Response;
use axum::routing::{delete, get, post, put};
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::users_rows as db;
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Facts;
use canvas_policy::ids::AccountId;
use chrono::NaiveDateTime;
use serde_json::{Map, Value};

use super::ported;
use crate::AppState;
use crate::api::{ApiError, Call, Fallback, Param, Params};
use crate::policy_flags::PolicyFlags;

pub fn routes() -> Router<AppState> {
    Router::new()
        // ---- Colors, settings, preferences ----
        .route("/api/v1/users/{id}/colors", ported(get(prefs::get_custom_colors)))
        .route("/api/v1/users/{id}/colors/", ported(get(prefs::get_custom_colors)))
        .route(
            "/api/v1/users/{id}/colors/{asset_string}",
            ported(get(prefs::get_custom_color).put(prefs::set_custom_color)),
        )
        .route(
            "/api/v1/users/{id}/settings",
            ported(get(prefs::get_settings).put(prefs::put_settings).post(prefs::post_settings)),
        )
        .route(
            "/api/v1/users/{id}/text_editor_preference",
            ported(put(prefs::set_text_editor_preference)),
        )
        .route(
            "/api/v1/users/{id}/files_ui_version_preference",
            ported(put(prefs::set_files_ui_version_preference)),
        )
        .route(
            "/api/v1/users/{id}/new_user_tutorial_statuses",
            ported(get(prefs::get_new_user_tutorial_statuses)),
        )
        .route(
            "/api/v1/users/{id}/new_user_tutorial_statuses/{page_name}",
            ported(put(prefs::set_new_user_tutorial_status)),
        )
        // ---- Core User & Profile APIs ----
        .route(
            "/api/v1/accounts/{account_id}/users",
            ported(
                get(profile_api::account_users_index)
                    .post(extra_actions::api_account_users_create),
            ),
        )
        .route(
            "/api/v1/accounts/{account_id}/self_registration",
            ported(post(extra_actions::api_self_registration_create)),
        )
        .route(
            "/api/v1/users/{id}/merge_into/{destination_user_id}",
            ported(put(extra_actions::merge_into)),
        )
        .route(
            "/api/v1/users/{id}/merge_into/accounts/{destination_account_id}/users/{destination_user_id}",
            ported(put(extra_actions::merge_into_account)),
        )
        .route(
            "/api/v1/users/{id}/split",
            ported(post(extra_actions::split_user)),
        )
        .route("/api/v1/users/{id}/split/", ported(post(extra_actions::split_user)))
        // users#edit: `resources :users` routes it, the controller has no such action
        .route("/users/{id}/edit", ported(get(action_not_found)))
        .route("/accounts/{account_id}/users/{id}/edit", ported(get(action_not_found)))
        .route("/api/v1/users/mobile_sessions", ported(delete(profile_api::expire_mobile_sessions)))
        .route(
            "/api/v1/users/{id}/mobile_sessions",
            ported(delete(profile_api::expire_mobile_sessions_for_user)),
        )
        .route(
            "/api/v1/users/self/pandata_events_token",
            ported(post(profile_api::pandata_events_token)),
        )
        .route(
            "/api/v1/users/{id}",
            ported(
                get(profile_api::api_show)
                    .put(profile_api::api_update)
                    .post(profile_api::post_api_update)
                    .delete(fuc_tail::destroy),
            ),
        )
        .route("/api/v1/users/{id}/sessions", ported(delete(profile_api::terminate_sessions)))
        .route("/api/v1/users/{user_id}/profile", ported(get(profile_api::user_profile)))
        .route("/api/v1/users/{user_id}/profile.json", ported(get(profile_api::user_profile)))
        .route("/api/v1/users/{user_id}/avatars", ported(get(profile_api::profile_pics)))
        .route("/api/v1/users/{user_id}/avatars.json", ported(get(profile_api::profile_pics)))
        .route(
            "/images/users/{user_id}",
            ported(
                get(profile_api::avatar_image)
                    .put(profile_api::update_avatar_image)
                    .post(profile_api::post_avatar_image),
            ),
        )
        .route("/images/users/{user_id}/report", ported(post(profile_api::report_avatar_image)))
        .route("/services", ported(get(profile_api::services)))
        .route("/users/{user_id}/manageable_courses", ported(get(profile_api::manageable_courses)))
        .route("/users/{user_id}/manageable_courses.json", ported(get(profile_api::manageable_courses)))
        .route("/users/{user_id}/user_for_merge", ported(get(profile_api::user_for_merge)))
        .route("/grades_for_student", ported(get(profile_api::grades_for_student)))
        // ---- Custom Data, Comm Messages, Page Views, Messages HTML ----
        .route(
            "/api/v1/users/{user_id}/custom_data",
            ported(
                get(custom_data::get_root)
                    .put(custom_data::set_root)
                    .delete(custom_data::delete_root),
            ),
        )
        .route(
            "/api/v1/users/{user_id}/custom_data/{*scope}",
            ported(
                get(custom_data::get_scoped)
                    .put(custom_data::set_scoped)
                    .delete(custom_data::delete_scoped),
            ),
        )
        .route("/api/v1/comm_messages", ported(get(custom_data::comm_messages_index)))
        .route("/api/v1/users/{user_id}/page_views", ported(get(custom_data::page_views_index)))
        .route(
            "/users/{user_id}/messages/{message_id}/html_message",
            ported(get(custom_data::html_message)),
        )
        // ---- Observees, Observer Alerts, Thresholds, Pairing Codes ----
        .route(
            "/api/v1/users/{user_id}/observees",
            ported(get(observers::observees_index).post(observers::observees_create)),
        )
        .route(
            "/api/v1/users/{user_id}/observees/{observee_id}",
            ported(
                get(observers::observees_show)
                    .put(observers::observees_update)
                    .delete(observers::observees_destroy),
            ),
        )
        .route("/api/v1/users/{user_id}/observers", ported(get(observers::observers_index)))
        .route(
            "/api/v1/users/{user_id}/observers/{observer_id}",
            ported(get(observers::observers_show)),
        )
        .route(
            "/api/v1/users/{user_id}/observer_alerts/unread_count",
            ported(get(observers::alerts_count)),
        )
        .route(
            "/api/v1/users/{user_id}/observer_alerts/{student_id}",
            ported(get(observers::alerts_by_student)),
        )
        .route(
            "/api/v1/users/{user_id}/observer_alerts/{observer_alert_id}/{workflow_state}",
            ported(put(observers::alerts_update)),
        )
        .route(
            "/api/v1/users/{user_id}/observer_alert_thresholds",
            ported(get(observers::thresholds_index).post(observers::thresholds_create)),
        )
        .route(
            "/api/v1/users/{user_id}/observer_alert_thresholds/{observer_alert_threshold_id}",
            ported(
                get(observers::thresholds_show)
                    .put(observers::thresholds_update)
                    .delete(observers::thresholds_destroy),
            ),
        )
        .route(
            "/api/v1/users/{user_id}/observer_pairing_codes",
            ported(post(observers::pairing_codes_create)),
        )
        // ---- Notification Preferences ----
        .route(
            "/api/v1/users/{user_id}/communication_channels/{communication_channel_id}/notification_preferences",
            ported(get(notifications::index_by_id)),
        )
        .route(
            "/api/v1/users/{user_id}/communication_channels/{type}/{address}/notification_preferences",
            ported(get(notifications::index_by_address)),
        )
        .route(
            "/api/v1/users/{user_id}/communication_channels/{communication_channel_id}/notification_preference_categories",
            ported(get(notifications::category_index_by_id)),
        )
        .route(
            "/api/v1/users/{user_id}/communication_channels/{communication_channel_id}/notification_preferences/{notification}",
            ported(get(notifications::show_by_id)),
        )
        .route(
            "/api/v1/users/{user_id}/communication_channels/{type}/{address}/notification_preferences/{notification}",
            ported(get(notifications::show_by_address)),
        )
        .route(
            "/api/v1/users/self/communication_channels/{communication_channel_id}/notification_preferences",
            ported(get(notifications::index_self_by_id).put(notifications::update_all_by_id)),
        )
        .route(
            "/api/v1/users/self/communication_channels/{type}/{address}/notification_preferences",
            ported(get(notifications::index_self_by_address).put(notifications::update_all_by_address)),
        )
        .route(
            "/api/v1/users/self/communication_channels/{communication_channel_id}/notification_preferences/{notification}",
            ported(get(notifications::show_self_by_id).put(notifications::update_by_id)),
        )
        .route(
            "/api/v1/users/self/communication_channels/{type}/{address}/notification_preferences/{notification}",
            ported(get(notifications::show_self_by_address).put(notifications::update_by_address)),
        )
        .route(
            "/api/v1/users/self/communication_channels/{communication_channel_id}/notification_preference_categories/{category}",
            ported(put(notifications::update_by_category_id)),
        )
        // ---- HTML Pages & Web Actions ----
        .route("/profile/content_shares", ported(get(pages::content_shares)))
        .route("/users/{user_id}/admin_merge", ported(get(pages::admin_merge)))
        .route("/confirmations/{user_id}/re_send", ported(post(confirmations::re_send)))
        .route("/confirmations/{user_id}/re_send/{id}", ported(post(confirmations::re_send_id)))
        .route("/grades", ported(get(pages::grades)))
        .route("/users/{user_id}/grades", ported(get(pages::user_grades)))
        .route(
            "/users/{user_id}/messages",
            ported(get(pages::user_messages).post(custom_data::create_message)),
        )
        .route("/users/{user_id}/messages/{message_id}", ported(get(pages::user_message)))
        .route("/register", ported(get(w16_routes::users_new)))
        .route("/register_from_website", ported(get(w16_routes::users_new)))
        .route(
            "/profile",
            ported(
                get(profile_settings::profile_show_self)
                    .put(profile_update::profile_update)
                    .patch(profile_update::profile_update)
                    .post(profile_update::profile_method_override),
            ),
        )
        .route("/profile/settings", ported(get(profile_settings::settings)))
        .route("/profile/observees", ported(get(w16_routes::profile_observees)))
        .route("/profile/profile_pictures", ported(get(profile_api::profile_pics_web)))
        .route("/profile/qr_mobile_login", ported(get(w16_routes::profile_qr_mobile_login)))
        .route(
            "/profile/toggle_disable_inbox",
            ported(post(w16_routes::profile_toggle_disable_inbox)),
        )
        .route(
            "/profile/update_profile",
            ported(put(fuc_tail3::update_profile).post(fuc_tail3::update_profile)),
        )
        .route("/profile/{segment}", ported(get(profile_no_route)))
        .route("/about/{id}", ported(get(profile_settings::profile_show_about)))
        .route("/search/bookmarks", ported(get(w16_routes::bookmark_search)))
        .route(
            "/users/toggle_hide_dashcard_color_overlays",
            ported(post(w16_routes::toggle_hide_dashcard_color_overlays)),
        )
        .route("/users", ported(post(extra_actions::web_users_create)))
        .route("/users/new", ported(get(w16_routes::users_new)))
        .route(
            "/accounts/{account_id}/users",
            ported(post(extra_actions::web_account_users_create)),
        )
        .route("/accounts/{account_id}/users/new", ported(get(w16_routes::account_users_new)))
        .route("/api/v1/users/{id}/clear_cache", ported(post(fuc_tail::clear_cache)))
        .route("/oauth", ported(get(fuc_tail::oauth)))
        .route("/oauth_success", ported(get(fuc_tail::oauth_success)))
        .route("/api/v1/users/{id}/graded_submissions", ported(get(w16_b2::user_graded_submissions)))
        .route("/dashboard/account_notifications/{id}", ported(delete(w16_b2::close_notification)))
        .route("/profile/user_services", ported(post(w16_b2::create_user_service)))
        .route("/profile/user_services/{id}", ported(delete(w16_b2::delete_user_service)))
        .route("/profile/communication_update", ported(put(w16_b2::communication_update)))
        .route("/users/{user_id}/admin_split", ported(get(w16_b2::admin_split)))
        .route(
            "/users/{id}",
            ported(
                get(show_page::show)
                    .put(profile_api::api_update)
                    .patch(profile_api::api_update),
            ),
        )
        .route("/accounts/{account_id}/users/{id}", ported(get(show_page::show_in_account).put(account_update_user_web).patch(account_update_user_web)))
        .route(
            "/users/{user_id}/masquerade",
            ported(
                get(extra_actions::masquerade_get).post(extra_actions::masquerade_post),
            ),
        )
        .route(
            "/users/{user_id}/teacher_activity/course/{course_id}",
            ported(get(pages::teacher_activity_course)),
        )
        .route(
            "/users/{user_id}/teacher_activity/student/{student_id}",
            ported(get(pages::teacher_activity_student)),
        )
        .route(
            "/users/{user_id}/media_download",
            ported(get(extra_actions::media_download)),
        )
        .route(
            "/courses/{course_id}/media_download",
            ported(get(w16_routes::course_media_download)),
        )
        .route(
            "/courses/{course_id}/media_download.mp4",
            ported(get(w16_routes::course_media_download)),
        )
        .route(
            "/groups/{group_id}/media_download",
            ported(get(w16_routes::group_media_download)),
        )
        .route(
            "/accounts/{account_id}/media_download",
            ported(get(w16_routes::account_media_download)),
        )
        .route(
            "/courses/{course_id}/invite_users",
            ported(post(extra_actions::invite_users)),
        )
        .route(
            "/courses/{course_id}/user_lists",
            ported(post(profile_api::course_user_lists_create)),
        )
        .route(
            "/courses/{course_id}/user_lists.json",
            ported(post(profile_api::course_user_lists_create)),
        )
        .route(
            "/accounts/{account_id}/user_lists",
            ported(post(profile_api::account_user_lists_create)),
        )
        .route(
            "/accounts/{account_id}/user_lists.json",
            ported(post(profile_api::account_user_lists_create)),
        )
}

pub(crate) type Outcome = Result<Response, Fallback>;

/// `require_user`: returns `Ok(Ok(user_id))` when authenticated with a pseudonym,
/// `Ok(Err(401))` when anonymous, or `Err(Fallback)` when pseudonym is absent.
pub(crate) async fn require_user(call: &Call) -> Result<Result<i64, Response>, Fallback> {
    match &call.ctx.login {
        Some(login) if login.pseudonym.is_some() => Ok(Ok(login.user.id)),
        _ => Err(Fallback::LOGIN_REQUIRED),
    }
}

/// Non-API web routes (outside `/api/v1/`) only accept session auth in Rails;
/// unauthenticated or Bearer-only requests fall back to Rails for exact redirect/401 formatting.
pub(crate) async fn require_session_user(call: &Call) -> Result<i64, Fallback> {
    let Some(login) = &call.ctx.login else {
        return Err(Fallback::LOGIN_REQUIRED);
    };
    // a web route's login is the session's ([`crate::ctx::Ctx::user_id`]);
    // under /api/ `load_pseudonym_from_access_token` took the token's
    if login.pseudonym.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    Ok(login.user.id)
}

/// A web JSON request that fails require_user doesn't write a new
/// session, so RequestContext has no log_session_id to send.
async fn require_web_json_user(call: &Call) -> Result<i64, Fallback> {
    if call.ctx.login.is_none() && call.ctx.session_cookie.is_none()
        && let Some(rc) = &call.ctx.request_context
    {
        rc.forget_session_id();
    }
    require_session_user(call).await
}

/// Rack::MethodOverride: a POST is a PUT when `_method` (form body) or
/// `X-HTTP-Method-Override` says so; Rails has no POST route otherwise.
pub(crate) fn post_is_put(call: &Call, header: Option<&str>) -> bool {
    call.params
        .get("_method")
        .or(header)
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("put"))
}

pub(crate) fn method_override_header(req: &axum::extract::Request) -> Option<String> {
    req.headers()
        .get("x-http-method-override")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

/// EnrollmentState#recalculate_access for a new or changed state.
fn restricted_access(course: &canvas_db::enrollments_store::CourseRow, state: &str, kind: &str) -> bool {
    if !matches!(kind, "StudentEnrollment" | "ObserverEnrollment") {
        return false;
    }
    let settings = canvas_policy::facts::Settings::parse(course.settings.as_deref());
    match state {
        "pending_invited" | "pending_active" => settings.truthy("restrict_student_future_view"),
        "completed" => settings.truthy("restrict_student_past_view"),
        _ => false,
    }
}

/// The after_commit hook on new root UserAccountAssociation rows.
pub(crate) async fn sync_new_roots(call: &Call, uid: i64, gained: usize) -> Result<(), Fallback> {
    sync_new_roots_at(call.ctx.app.db.default_pool(), call.ctx.clock.now_naive(), uid, gained).await
}

/// [`sync_new_roots`] outside a request.
pub(crate) async fn sync_new_roots_at(pool: &canvas_db::PgPool, now: chrono::NaiveDateTime, uid: i64, gained: usize) -> Result<(), Fallback> {
    if gained > 0 && canvas_db::settings::get(pool, "sync_root_account_ids_on_user_records")
        .await.map_err(Fallback::after_write)?.is_none_or(|v| v == "true")
    {
        for _ in 0..gained {
            merge::enqueue_at(pool, now, merge::root_ids_job(uid), 5).await.map_err(Fallback::after_write)?;
        }
    }
    Ok(())
}

fn unknown_user_attribute(key: &str) -> Fallback {
    Fallback::raised(
        "ActiveModel::UnknownAttributeError",
        format!("unknown attribute '{key}' for User. caused by undefined method '{key}=' for an instance of User"),
    )
}

pub(crate) fn unauthorized(call: &Call) -> Response {
    call.error(if call.ctx.login.is_some() {
        ApiError::Unauthorized
    } else {
        ApiError::Unauthenticated
    })
}

/// `api_find(User, raw)`'s id ([`NO_ROW`] for `RecordNotFound`, so the
/// caller's lookup misses): SIS and `uuid:` ids are looked up, `self` is the
/// current user.
pub(crate) async fn api_find_user(ctx: &crate::ctx::Ctx, raw: &str) -> Result<i64, Fallback> {
    let pool = ctx.app.db.default_pool();
    let me = ctx.login.as_ref().map(|l| l.user.id);
    Ok(crate::api::find::user_id(pool, ctx.domain_root_account.id, me, raw).await?.unwrap_or(NO_ROW))
}

/// `Model.find(raw)`'s id ([`crate::api::find::find_id`]), [`NO_ROW`] for
/// `RecordNotFound`.
pub(crate) fn find_id(raw: &str) -> Result<i64, Fallback> {
    Ok(crate::api::find::find_id(raw)?.unwrap_or(NO_ROW))
}

/// `where(id: raw)`'s id ([`crate::api::find::where_id`]), [`NO_ROW`] when no
/// row can match.
pub(crate) fn where_id(raw: &str) -> i64 {
    crate::api::find::where_id(raw).unwrap_or(NO_ROW)
}

/// `api_find(Course, raw)`'s id, [`NO_ROW`] for `RecordNotFound`.
pub(crate) async fn api_find_course(ctx: &crate::ctx::Ctx, raw: &str) -> Result<i64, Fallback> {
    Ok(crate::api::find::course_id_in(ctx, raw).await?.unwrap_or(NO_ROW))
}

/// `api_find(Account, raw)`'s id (`self`, `site_admin`, `default` too),
/// [`NO_ROW`] for `RecordNotFound`.
pub(crate) async fn api_find_account(ctx: &crate::ctx::Ctx, raw: &str) -> Result<i64, Fallback> {
    Ok(crate::api::find::account_id(ctx, raw).await?.unwrap_or(NO_ROW))
}

use crate::api::find::NO_ROW;

/// `Array(params[name])`: `name[]` list, else scalar as one item.
pub(crate) fn ruby_array(params: &Params, name: &str) -> Vec<String> {
    let list = params.list(name);
    if !list.is_empty() {
        return list.into_iter().map(str::to_string).collect();
    }
    params.get(name).map(|v| vec![v.to_string()]).unwrap_or_default()
}

/// `Canvas::Plugin.value_to_boolean` for a typed [`Param`].
pub(crate) fn param_to_bool(p: &Param) -> bool {
    match p {
        Param::Bool(b) => *b,
        Param::Null | Param::List(_) | Param::Hash(_) => false,
        Param::Str(s) | Param::Num(s) => {
            matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "t" | "1" | "yes" | "y" | "on")
        }
    }
}

pub(crate) fn fmt_time(t: NaiveDateTime) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub(crate) fn opt_time(t: Option<NaiveDateTime>) -> Value {
    t.map_or(Value::Null, |dt| Value::String(fmt_time(dt)))
}

/// One request's policy facts, with flags loaded lazily via `PolicyFlags`.
pub(crate) struct Perm<'a> {
    pub facts: Facts,
    flags: PolicyFlags<'a>,
    pub env: Env<'a>,
    pub now: NaiveDateTime,
}

impl<'a> Perm<'a> {
    pub async fn load(call: &'a Call, scope: &GroupScope) -> Result<Perm<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        let site_admin = crate::site_admin::id(&call.ctx).await?;
        let mut scope = scope.clone();
        scope.accounts.extend([AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)]);
        Ok(Perm {
            facts: load_groups(pool, &scope).await?,
            flags: PolicyFlags::new(&app.flags),
            env: Env {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(call.ctx.domain_root_account.id),
                local: app.test_mode,
            },
            now: call.ctx.clock.now_naive(),
        })
    }

    pub async fn ask<T>(&mut self, mut ask: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        Ok(self
            .flags
            .settle(&self.env, |features| ask(&Policy::new(facts, features, now)))
            .await?)
    }

    pub async fn user_feature_enabled(&self, user_id: i64, flag: &str) -> Result<bool, Fallback> {
        let Some(target) = Target::load(&self.env, canvas_db::feature_flags::ContextRef::User(user_id)).await? else {
            return Ok(false);
        };
        Ok(self.env.feature_enabled(&target, flag).await?)
    }
}

/// `ApplicationController#check_limited_access_for_students`:
/// returns `Ok(Some(403))` if access is blocked, `Ok(None)` if allowed.
pub(crate) async fn check_limited_access_for_students(
    call: &Call,
    user_id: i64,
) -> Result<Option<Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let root_id = call.ctx.domain_root_account.id;
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let env = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: Some(root_id),
        local: call.ctx.app.test_mode,
    };
    let target = Target::account(&env, root_id).await?;
    if !env.feature_enabled(&target, "allow_limited_access_for_students").await? {
        return Ok(None);
    }
    let account_ids = db::student_course_account_ids(pool, user_id).await?;
    if account_ids.is_empty() {
        return Ok(None);
    }
    let scope = GroupScope {
        accounts: account_ids.iter().copied().map(AccountId).collect(),
        ..GroupScope::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    let limited = perm
        .ask(|p| {
            account_ids
                .iter()
                .any(|&aid| p.inherited_setting(AccountId(aid), "enable_limited_access_for_students", false).0)
        })
        .await?;
    if limited {
        Ok(Some(unauthorized(call)))
    } else {
        Ok(None)
    }
}

/// Decode `users.preferences` YAML into mutable `(Yaml, Yaml)` pairs.
pub(crate) fn decode_prefs_hash(raw: Option<&str>) -> Result<Vec<(Yaml, Yaml)>, Fallback> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    match crate::api::raised::yaml(s)? {
        Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => Ok(entries),
        _ => Ok(vec![]),
    }
}

pub(crate) fn pref_hash_get<'a>(entries: &'a [(Yaml, Yaml)], key: &str) -> Option<&'a Yaml> {
    entries.iter().find_map(|(k, v)| match k {
        Yaml::Symbol(s) | Yaml::Str(s) if s == key => Some(v),
        _ => None,
    })
}

pub(crate) fn pref_hash_set(entries: &mut Vec<(Yaml, Yaml)>, key: &str, value: Yaml) {
    if let Some((_, v)) = entries
        .iter_mut()
        .find(|(k, _)| matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == key))
    {
        *v = value;
    } else {
        entries.push((Yaml::Symbol(key.to_string()), value));
    }
}

pub(crate) fn yaml_truthy(val: Option<&Yaml>) -> bool {
    !matches!(val, None | Some(Yaml::Nil) | Some(Yaml::Bool(false)))
}

/// Read an external-or-inline user preference YAML value (`User#get_preference(key)`).
pub(crate) async fn get_user_pref(
    pool: &canvas_db::PgPool,
    user_id: i64,
    prefs: &[(Yaml, Yaml)],
    key: &str,
) -> Result<Option<Yaml>, Fallback> {
    match pref_hash_get(prefs, key) {
        None | Some(Yaml::Nil) => Ok(None),
        Some(Yaml::Symbol(s)) if s == "external" => {
            let Some(raw) = db::get_pref_value(pool, user_id, key).await? else {
                return Ok(None);
            };
            if raw.trim().is_empty() {
                return Ok(None);
            }
            let parsed = crate::api::raised::yaml(&raw)?;
            if parsed == Yaml::Nil {
                Ok(None)
            } else {
                Ok(Some(parsed))
            }
        }
        Some(other) => Ok(Some(other.clone())),
    }
}

/// Write a `UserPreferenceValue`-backed preference (`User#set_preference(key, value)`).
pub(crate) async fn set_user_pref(
    pool: &canvas_db::PgPool,
    user_id: i64,
    prefs: &mut Vec<(Yaml, Yaml)>,
    key: &str,
    value: Yaml,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let is_present = match &value {
        Yaml::Nil => false,
        Yaml::Str(s) => !s.trim().is_empty(),
        Yaml::Hash(h) | Yaml::HashWithIndifferentAccess(h) => !h.is_empty(),
        Yaml::Array(a) => !a.is_empty(),
        _ => true,
    };
    if is_present {
        let encoded = yaml::encode(&value);
        db::upsert_pref_value(pool, user_id, key, &encoded).await?;
        let already_ext = matches!(pref_hash_get(prefs, key), Some(Yaml::Symbol(s)) if s == "external");
        if !already_ext {
            pref_hash_set(prefs, key, Yaml::Symbol("external".into()));
            let prefs_yaml = yaml::encode(&Yaml::Hash(prefs.clone()));
            db::update_user_preferences(pool, user_id, &prefs_yaml, now).await?;
        }
    } else {
        pref_hash_set(prefs, key, value);
        let prefs_yaml = yaml::encode(&Yaml::Hash(prefs.clone()));
        db::update_user_preferences(pool, user_id, &prefs_yaml, now).await?;
    }
    Ok(())
}

/// Convert a YAML hash into a JSON object.
pub(crate) fn yaml_hash_to_json(val: &Yaml) -> Result<Map<String, Value>, Fallback> {
    let Some(entries) = val.as_hash() else {
        return Ok(Map::new());
    };
    let mut map = Map::new();
    for (k, v) in entries {
        let ks = crate::api::raised::yaml_key(k)?;
        let jv = crate::api::raised::yaml_as_json(v)?;
        map.insert(ks, jv);
    }
    Ok(map)
}

/// `GET /profile/:segment` for a name `config/routes.rb` has no route for
/// (as `/profile/null`): the router's 404 page. Rails' own `/profile/*` GETs
/// that Rust doesn't serve go to Rails.
async fn profile_no_route(
    axum::extract::State(app): axum::extract::State<AppState>,
    axum::extract::Path(segment): axum::extract::Path<String>,
    req: axum::extract::Request,
) -> Response {
    const RAILS_GETS: &[&str] = &[
        "communication", "settings", "content_shares", "observees", "profile_pictures",
        "qr_mobile_login", "pseudonyms", "tokens", "update_profile", "communication_update",
        "toggle_disable_inbox", "user_services",
    ];
    let name = segment.split('.').next().unwrap_or("");
    let html = req
        .headers()
        .get(axum::http::header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("text/html") || a.contains("*/*"));
    if !html || segment.contains('.') || RAILS_GETS.contains(&name) {
        return crate::proxy::forward(axum::extract::State(app), req).await;
    }
    super::chrome::routing_not_found_route(axum::extract::State(app), req).await
}

async fn account_update_user_web(
    axum::extract::State(app): axum::extract::State<AppState>,
    axum::extract::Path((_account_id, id)): axum::extract::Path<(String, String)>,
    req: axum::extract::Request,
) -> Response {
    profile_api::api_update(axum::extract::State(app), axum::extract::Path(id), req).await
}

/// `reject_student_view_student` on an HTML page: the 401 page with
/// `@unauthorized_message` and no `@context`.
pub(crate) async fn reject_student_view_page(
    req: &crate::page::Req,
    shell: &crate::page::Shell,
    headers: &axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let msg = crate::i18n::t(
        shell.locale.as_str(),
        "application.errors.student_view_unauthorized",
        "You cannot access this functionality in student view.",
        &[],
    );
    let res = crate::routes::groups_collab::pages::render_unauthorized_message(req, shell, headers, &msg).await?;
    Ok(crate::routes::auth::login_redirect::halted_before_cache_buster(res))
}

/// `require_password_session` refusing a session that logged in with a
/// remember-me token: `flash[:warning]`, `store_location`, `302 /login`.
pub(crate) fn password_session_redirect(
    req: &crate::page::Req,
    headers: &axum::http::HeaderMap,
    locale: &str,
) -> Result<Response, Fallback> {
    use crate::routes::auth::session_cookie::SessionHash;
    let key = &req.ctx.app.cookie_key;
    let now = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(key, headers, now, req.ctx.session_expire_after);
    let origin = req.base_url();
    // `store_location`: a GET stores its own fullpath
    let return_to = crate::routes::auth::session_cookie::clean_return_to(&req.fullpath, &origin);
    let msg = crate::i18n::t(
        locale,
        "application.warnings.please_log_in",
        "For security purposes, please enter your password to continue",
        &[],
    );
    set_return_to(&mut sess, return_to);
    sess.flash_keep_set("warning", &msg);
    let mut res = crate::redirect::found(&format!("{origin}/login"));
    res.headers_mut().append(axum::http::header::SET_COOKIE, sess.to_set_cookie(key, now));
    res.extensions_mut().insert(crate::page::FlashSwept);
    Ok(crate::routes::auth::login_redirect::halted_before_cache_buster(res))
}

/// `session[:return_to] = clean_return_to(uri)`: nil when it cleans to nothing.
fn set_return_to(sess: &mut crate::routes::auth::session_cookie::SessionHash, url: Option<String>) {
    use crate::routes::auth::session_cookie::SessionVal;
    match url {
        Some(u) => sess.set_str("return_to", &u),
        None => sess.set("return_to", SessionVal::Nil),
    }
}

/// Same `require_password_session` redirect for `Call`-based handlers.
/// `uri` is what `store_location` reads: the fullpath of a GET, else the
/// `Referer`.
pub(crate) fn password_session_redirect_call(
    call: &Call,
    headers: &axum::http::HeaderMap,
    uri: Option<&str>,
    locale: &str,
) -> Result<Response, Fallback> {
    use crate::routes::auth::session_cookie::SessionHash;
    let key = &call.ctx.app.cookie_key;
    let now = call.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(key, headers, now, call.ctx.session_expire_after);
    let origin = &call.origin;
    let return_to = uri.and_then(|u| crate::routes::auth::session_cookie::clean_return_to(u, origin));
    let msg = crate::i18n::t(
        locale,
        "application.warnings.please_log_in",
        "For security purposes, please enter your password to continue",
        &[],
    );
    set_return_to(&mut sess, return_to);
    sess.flash_keep_set("warning", &msg);
    let mut res = crate::redirect::found(&format!("{origin}/login"));
    res.headers_mut().append(axum::http::header::SET_COOKIE, sess.to_set_cookie(key, now));
    res.extensions_mut().insert(crate::page::FlashSwept);
    Ok(crate::routes::auth::login_redirect::halted_before_cache_buster(res))
}

/// `require_registered_user` refusing an unregistered user on a web route:
/// the JSON 401 (the HTML `shared/registration_incomplete` page isn't ported).
pub(crate) fn registration_incomplete(call: &Call, json_format: bool, xhr: bool) -> Result<Response, Fallback> {
    if !json_format {
        return Err(Fallback::REGISTRATION_INCOMPLETE);
    }
    let res = call.error(ApiError::Json(
        axum::http::StatusCode::UNAUTHORIZED,
        serde_json::json!({ "status": "unauthorized", "message": "You need to confirm your email address before you can view this page" }),
    ));
    Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res))
}

/// `AbstractController::ActionNotFound`: the routing 404 page, raised inside
/// the controller's dispatch, so no session cookie is written.
async fn action_not_found(state: axum::extract::State<crate::AppState>, req: axum::extract::Request) -> axum::response::Response {
    let slot = req.extensions().get::<crate::session_sync::UserIdSlot>().cloned();
    let rc = req.extensions().get::<crate::request_context::RequestContext>().cloned();
    let mut res = crate::routes::chrome::routing_not_found_route(state, req).await;
    if res.extensions().get::<crate::proxy::Proxied>().is_none() {
        res.headers_mut().remove(axum::http::header::SET_COOKIE);
        if let Some(s) = slot {
            s.clear();
        }
        if let Some(r) = rc {
            r.forget_session_id();
        }
    }
    res
}

/// `EmailAddressValidator.valid?` asks Mail 2.9 for an address with a
/// domain that renders back to exactly the supplied string. That excludes
/// display names and comments. Mail accepts UTF-8, consecutive dots and
/// quoted segments in either part, but no trailing dot in the domain.
pub(crate) fn email_address_valid(value: &str) -> bool {
    use std::sync::LazyLock;
    use regex::Regex;

    static ADDR: LazyLock<Regex> = LazyLock::new(|| {
        let atom = r"[a-zA-Z0-9!#$%&'*+/=?^_`{|}~\x80-\x{10ffff}-]";
        let space = r"(?:[ \t]|\r\n[ \t])";
        let quoted = r#"(?:[^\x00\t\n\r "\\]|\\[\x00-\x7f])"#;
        let word = format!(r#"(?:{atom}|"(?:{space}*{quoted})+{space}*")"#);
        // A whole quoted local part, unlike a quoted segment, may be empty.
        let local = format!(r#"(?:[.]*{word}(?:{word}|[.])*|"(?:{space}|{quoted})*")"#);
        let literal = r"\[(?:[^\x00\n\r\[\]\\]|\\[\x00-\x7f]|\r\n[ \t])*\]";
        let domain = format!(r"(?:(?:{word}|[.])*{word}|{literal}|{atom}+(?:{space}*[.]{space}*{atom}+)*)");
        Regex::new(&format!(r"\A{local}@{domain}\z")).expect("Mail address grammar")
    });
    // Mail decodes encoded words when returning the local part or domain.
    static ENCODED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)=\?[^?\s]+\?[bq]\?[^?]*\?=").expect("MIME encoded word")
    });
    ADDR.is_match(value) && !ENCODED.is_match(value)
}

/// Mail keeps a quoted local part and a bracketed domain literal intact;
/// `email_address_valid` already models that round trip.
pub(crate) fn mail_address_valid(value: &str) -> bool {
    email_address_valid(value)
}

#[cfg(test)]
mod email_tests {
    use super::email_address_valid;

    #[test]
    fn mail_round_trips_quoted_and_international_addresses() {
        for ok in ["\"a b\"@c", "\"x@y\"@abc", "a@[1.2.3.4]", "é@b.c", "你好@例子.测试"] {
            assert!(super::mail_address_valid(ok), "{ok}");
        }
        for bad in ["a(x)@b", "a@b(x)", "a\\b@c", "a@b\\c", "Name <a@b>"] {
            assert!(!super::mail_address_valid(bad), "{bad}");
        }
    }

    #[test]
    fn round_trips_through_mail_address() {
        for ok in ["a@b", "a..@b", ".a@.b", "a@b..c", "x+y/z@ex-ample.com", "{a}@b.c",
                   "é@b.c", "a@例子.测试", "a@[1.2.3.4]", "a@[IPv6:::1]", r#""a b"@c"#,
                   r#""a@b"@c"#, r#"""@c"#, r#"a."b"@c"#, "a@x. y"] {
            assert!(email_address_valid(ok), "{ok}");
        }
        for bad in ["a", "", "@b.c", "a@", "a@b.", "a@b@c", "a b@c.d", " a@b.c", "<a@b.c>",
                    "a@b.c,", "...@a", "a(x)@b", "a. b@c", "a@[::1", "a@[]x", r#"a@"""#,
                    "=?UTF-8?Q?sam?=@x"] {
            assert!(!email_address_valid(bad), "{bad}");
        }
    }
}
