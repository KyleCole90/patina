//! Routes owned by the `courses` route group (`CoursesController`,
//! `TabsController`, `ContextController`, `SyllabusApiController`,
//! `CourseTagConversionController`), plus what the course routes share:
//! `get_context` on a course and one request's permissions ([`Perm`]).

mod a11y_rules;
mod extra_actions;
pub(crate) mod home_html;
mod html;
mod invitation;
mod misc;
pub(crate) use misc::course_progress_evaluated;
pub(super) mod roster_user;
mod self_enroll;
mod settings;
pub(crate) use settings::course_inherited_bool;
mod settings_html;
mod sub_navigation;
pub(crate) use settings::new_quizzes_selection_update;
pub(crate) use settings::normalize_due_time;
mod show_index;
pub(crate) mod tabs;
mod w16_routes;
mod w16_b2;
mod w16_b2_more;
pub(crate) use w16_b2::offline_web_export_enabled;
mod fuc_tail;
mod horizon;
pub(super) use horizon::validation_errors;
mod notebook;
mod locks;
mod translation;
mod writes;
pub(crate) use self_enroll::generate_code as generate_self_enrollment_code;
pub(crate) use writes::recalculate_course_enrollment_states_of;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::{get, post, put};
use axum::Router;
use canvas_db::courses_rows::{self as cdb, CourseFull};
use canvas_db::serializer_rows::{self as db, EnrollmentFilter, Roster, Visibility};
use canvas_flags::Env;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::{Facts, Settings};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::Policy;
use canvas_serializers::user::UserArgs;
use canvas_serializers::{Need, Rows, Unported, View};
use serde_json::Value;

use super::ported;
use crate::api::{self, ApiError, Call, Fallback, Page, Params};
use crate::policy_flags::PolicyFlags;
use crate::{AppState, Source};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/courses/{id}/settings", ported(get(settings_html::course_settings)))
        // `get "enroll/:self_enrollment_code" => "self_enrollments#new"`
        .route("/enroll/{code}", ported(get(self_enroll::new)))
        // `get "details" => "courses#settings"`
        .route("/courses/{id}/details", ported(get(settings_html::course_settings)))
        // Settings & New Quizzes selection
        .route(
            "/api/v1/courses/{course_id}/settings",
            ported(
                get(settings::api_settings)
                    .put(settings::update_settings)
                    .post(settings::update_settings_post),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/settings.json",
            ported(
                get(settings::api_settings)
                    .put(settings::update_settings)
                    .post(settings::update_settings_post),
            ),
        )
        // Courses list, user courses, show, update, destroy, create, batch_update
        .route("/api/v1/courses", ported(get(show_index::api_index)))
        .route("/api/v1/courses.json", ported(get(show_index::api_index)))
        .route(
            "/api/v1/users/{user_id}/courses",
            ported(get(show_index::api_user_index)),
        )
        .route(
            "/api/v1/users/{user_id}/courses.json",
            ported(get(show_index::api_user_index)),
        )
        .route(
            "/api/v1/courses/{id}",
            ported(
                get(show_index::api_show)
                    .put(writes::api_update)
                    .delete(writes::api_destroy),
            ),
        )
        .route(
            "/api/v1/accounts/{account_id}/courses/{id}",
            ported(get(show_index::api_account_show)),
        )
        .route(
            "/api/v1/accounts/{account_id}/courses",
            ported(post(writes::api_create).put(writes::api_batch_update)),
        )
        .route(
            "/api/v1/accounts/{account_id}/courses.json",
            ported(post(writes::api_create).put(writes::api_batch_update)),
        )
        .route(
            "/api/v1/courses/{course_id}/reset_content",
            ported(post(writes::api_reset_content)),
        )
        .route(
            "/api/v1/courses/{course_id}/reset_content.json",
            ported(post(writes::api_reset_content)),
        )
        // Users / Students / Roster API
        .route("/api/v1/courses/{course_id}/users", ported(get(users)))
        .route("/api/v1/courses/{course_id}/users.json", ported(get(users)))
        .route("/api/v1/courses/{course_id}/search_users", ported(get(users)))
        .route("/api/v1/courses/{course_id}/search_users.json", ported(get(users)))
        .route(
            "/api/v1/courses/{course_id}/users/{id}",
            ported(get(misc::single_user)),
        )
        .route("/api/v1/courses/{course_id}/students", ported(get(misc::students)))
        .route("/api/v1/courses/{course_id}/students.json", ported(get(misc::students)))
        .route(
            "/api/v1/courses/{course_id}/recent_students",
            ported(get(misc::recent_students)),
        )
        .route(
            "/api/v1/courses/{course_id}/recent_students.json",
            ported(get(misc::recent_students)),
        )
        .route(
            "/api/v1/courses/{course_id}/student_view_student",
            ported(get(misc::student_view_student)),
        )
        .route(
            "/api/v1/courses/{course_id}/student_view_student.json",
            ported(get(misc::student_view_student)),
        )
        .route(
            "/api/v1/courses/{course_id}/content_share_users",
            ported(get(misc::content_share_users)),
        )
        .route(
            "/api/v1/courses/{course_id}/content_share_users.json",
            ported(get(misc::content_share_users)),
        )
        // Tabs API
        .route("/api/v1/users/{user_id}/tabs", ported(get(tabs::user_tabs)))
        .route("/api/v1/users/{user_id}/tabs.json", ported(get(tabs::user_tabs)))
        .route("/api/v1/courses/{course_id}/tabs", ported(get(tabs::course_tabs)))
        .route("/api/v1/courses/{course_id}/tabs.json", ported(get(tabs::course_tabs)))
        .route(
            "/api/v1/courses/{course_id}/tabs/{tab_id}",
            ported(put(tabs::update_course_tab)),
        )
        .route("/api/v1/accounts/{account_id}/tabs", ported(get(tabs::account_tabs)))
        .route("/api/v1/accounts/{account_id}/tabs.json", ported(get(tabs::account_tabs)))
        .route("/api/v1/groups/{group_id}/tabs", ported(get(tabs::group_tabs)))
        .route("/api/v1/groups/{group_id}/tabs.json", ported(get(tabs::group_tabs)))
        // Misc Course APIs
        .route("/api/v1/courses/{course_id}/ping", ported(post(misc::ping)))
        .route("/api/v1/courses/{course_id}/permissions", ported(get(misc::permissions)))
        .route("/api/v1/courses/{course_id}/permissions.json", ported(get(misc::permissions)))
        .route(
            "/api/v1/courses/{course_id}/link_validation",
            ported(get(misc::link_validation).post(misc::start_link_validation)),
        )
        .route(
            "/api/v1/courses/{course_id}/link_validation.json",
            ported(get(misc::link_validation).post(misc::start_link_validation)),
        )
        .route(
            "/api/v1/courses/{course_id}/activity_stream",
            ported(get(misc::activity_stream)),
        )
        .route(
            "/api/v1/courses/{course_id}/activity_stream.json",
            ported(get(misc::activity_stream)),
        )
        .route("/api/v1/courses/{course_id}/todo", ported(get(misc::todo_items)))
        .route("/api/v1/courses/{course_id}/todo.json", ported(get(misc::todo_items)))
        .route(
            "/api/v1/courses/{course_id}/effective_due_dates",
            ported(get(misc::effective_due_dates)),
        )
        .route(
            "/api/v1/courses/{course_id}/effective_due_dates.json",
            ported(get(misc::effective_due_dates)),
        )
        .route(
            "/api/v1/courses/{course_id}/users/{user_id}/progress",
            ported(get(misc::user_progress)),
        )
        .route(
            "/api/v1/courses/{course_id}/users/{user_id}/progress.json",
            ported(get(misc::user_progress)),
        )
        .route(
            "/api/v1/courses/{course_id}/bulk_user_progress",
            ported(get(misc::bulk_user_progress)),
        )
        .route(
            "/api/v1/courses/{course_id}/bulk_user_progress.json",
            ported(get(misc::bulk_user_progress)),
        )
        .route(
            "/api/v1/courses/{course_id}/preview_html",
            ported(post(misc::preview_html)),
        )
        .route(
            "/api/v1/courses/{course_id}/preview_html.json",
            ported(post(misc::preview_html)),
        )
        .route(
            "/api/v1/courses/{course_id}/restore/{version_id}",
            ported(post(misc::restore_version)),
        )
        // Tag conversion API
        .route(
            "/api/v1/courses/{course_id}/convert_tag_overrides/status",
            ported(get(misc::conversion_job_status)),
        )
        .route(
            "/api/v1/courses/{course_id}/convert_tag_overrides",
            ported(put(misc::convert_tag_overrides)),
        )
        // Syllabus accessibility scan API
        .route(
            "/api/v1/courses/{course_id}/syllabus/accessibility/scan",
            ported(post(misc::syllabus_accessibility_scan)),
        )
        .route(
            "/api/v1/courses/{course_id}/syllabus/accessibility/queue_scan",
            ported(post(misc::syllabus_accessibility_queue_scan)),
        )
        // HTML pages (`courses#show`, `courses#index`, `context#roster`, `courses#link_validator`,
        // `courses#confirm_action`, `context#prior_users`, `context#roster_user_services`)
        .route("/courses", ported(get(home_html::courses_index).post(writes::web_create)))
        .route(
            "/courses/{id}",
            ported(
                get(home_html::course_show)
                    .post(writes::web_update)
                    .put(writes::web_update)
                    .patch(writes::web_update)
                    .delete(writes::web_destroy),
            ),
        )
        .route("/courses/{id}/", ported(get(home_html::course_show)))
        .route(
            "/courses/{course_id}/update_nav",
            ported(post(writes::update_nav)),
        )
        .route("/courses/{course_id}/users", ported(get(html::course_roster)))
        .route("/courses/{course_id}/users/", ported(get(html::course_roster)))
        .route("/courses/{course_id}/users/prior", ported(get(home_html::prior_users)))
        .route(
            "/courses/{course_id}/user_services",
            ported(get(home_html::course_user_services)),
        )
        .route(
            "/courses/{course_id}/confirm_action",
            ported(get(home_html::confirm_action)),
        )
        .route(
            "/courses/{course_id}/link_validator",
            ported(get(html::link_validator)),
        )
        .route("/courses/{course_id}/students", ported(get(misc::students)))
        // Additional web/context actions (`courses#statistics`, `courses#copy`/`copy_course`,
        // `context#roster_user`, `unenroll`/`conclude`/`unconclude_user`, `enroll_users`,
        // `student_view`/`leave`/`reset_test_student`, `enrollment_invitation`, group roster)
        .route(
            "/courses/{course_id}/statistics",
            ported(get(extra_actions::course_statistics)),
        )
        .route(
            "/courses/{course_id}/statistics.json",
            ported(get(extra_actions::course_statistics_json)),
        )
        .route(
            "/courses/{course_id}/copy",
            ported(
                get(extra_actions::course_copy_get).post(extra_actions::course_copy_post),
            ),
        )
        .route(
            "/courses/{course_id}/users/{id}",
            ported(get(extra_actions::roster_user)),
        )
        .route(
            "/courses/{course_id}/unenroll/{id}",
            ported(
                axum::routing::delete(extra_actions::unenroll_user)
                    .post(extra_actions::unenroll_user_post),
            ),
        )
        .route(
            "/courses/{course_id}/conclude_user/{id}",
            ported(
                axum::routing::delete(extra_actions::conclude_user)
                    .post(extra_actions::conclude_user_post),
            ),
        )
        .route(
            "/courses/{course_id}/unconclude_user/{id}",
            ported(post(extra_actions::unconclude_user)),
        )
        .route(
            "/courses/{course_id}/enroll_users",
            ported(post(extra_actions::enroll_users)),
        )
        .route(
            "/api/v1/courses/{id}/dismiss_migration_limitation_message",
            ported(post(w16_routes::dismiss_migration_limitation_msg)),
        )
        .route(
            "/courses/{course_id}/student_view",
            ported(
                get(extra_actions::student_view)
                    .post(extra_actions::student_view)
                    .delete(extra_actions::leave_student_view),
            ),
        )
        .route(
            "/courses/{course_id}/student_view/{redirect_to_referer}",
            ported(
                get(extra_actions::student_view_with_redirect)
                    .post(extra_actions::student_view_with_redirect),
            ),
        )
        .route(
            "/courses/{course_id}/self_enrollment/{self_enrollment}",
            ported(get(w16_routes::self_enrollment)),
        )
        .route(
            "/courses/{course_id}/self_unenrollment/{self_unenrollment}",
            ported(post(w16_routes::self_unenrollment)),
        )
        .route(
            "/courses/{course_id}/re_send_invitations",
            ported(post(w16_routes::re_send_invitations)),
        )
        .route("/courses/{course_id}/details/sis_publish", ported(get(w16_b2::sis_publish_status).post(w16_b2::publish_to_sis)))
        .route("/courses/{course_id}/limit_user_grading/{id}", ported(post(w16_b2::limit_user)))
        .route("/courses/{course_id}/offline_web_exports", ported(get(w16_b2::offline_web_exports)))
        .route("/courses/{course_id}/notebook", ported(get(notebook::index)))
        .route("/courses/{course_id}/youtube_migration", ported(get(w16_b2::youtube_migration_page_handler)))
        .route("/api/v1/courses/{course_id}/youtube_migration/scan", ported(get(w16_b2::youtube_migration_scan).post(fuc_tail::start_youtube_migration_scan)))
        .route("/api/v1/courses/{course_id}/youtube_migration/conversion_status", ported(get(w16_b2::youtube_migration_conversion_status)))
        .route("/api/v1/courses/{course_id}/youtube_migration/scan/{scan_id}", ported(put(fuc_tail::update_youtube_migration_scan)))
        .route("/api/v1/courses/{course_id}/youtube_migration/convert", ported(post(fuc_tail::start_youtube_migration_convert)))
        .route("/courses/{course_id}/locks", ported(get(fuc_tail::locks)))
        .route(
            "/courses/{course_id}/start_offline_web_export",
            ported(get(fuc_tail::start_offline_web_export).post(fuc_tail::start_offline_web_export)),
        )
        .route("/courses/{course_id}/translate", ported(post(translation::translate)))
        .route("/courses/{course_id}/translate/feedback", ported(post(translation::translation_feedback)))
        .route("/courses/{course_id}/translate/paragraph", ported(post(translation::translate_paragraph)))
        .route("/courses/{course_id}/canvas_career_conversion", ported(post(horizon::convert_course)))
        .route("/courses/{course_id}/canvas_career_reversion", ported(post(horizon::revert_course)))
        .route("/courses/{course_id}/observer_pairing_codes.csv", ported(get(w16_b2_more::observer_pairing_codes_csv)))
        .route("/courses/{course_id}/unconclude", ported(post(w16_b2_more::unconclude)))
        .route("/courses/{course_id}/link_enrollment", ported(post(w16_b2_more::link_enrollment)))
        .route("/courses/{course_id}/move_enrollment/{id}", ported(post(w16_b2_more::move_enrollment)))
        .route("/courses/{course_id}/reset", ported(post(writes::web_reset_content)))
        .route(
            "/courses/{course_id}/test_student",
            ported(
                axum::routing::delete(extra_actions::reset_test_student)
                    .post(extra_actions::post_reset_test_student),
            ),
        )
        .route(
            "/courses/{course_id}/enrollment_invitation",
            ported(post(extra_actions::enrollment_invitation)),
        )
        .route(
            "/groups/{group_id}/users",
            ported(get(extra_actions::group_roster)),
        )
        .route(
            "/groups/{group_id}/user_services",
            ported(get(extra_actions::group_user_services)),
        )
}

pub(crate) fn strip_json(s: &str) -> &str {
    s.strip_suffix(".json").unwrap_or(s)
}

/// Full course lookup matching `api_find(Course, ...)` / `api_find(Course.active, ...)`.
pub(crate) async fn find_course_full(
    call: &Call,
    raw: &str,
    include_deleted: bool,
) -> Result<Result<CourseFull, Response>, Fallback> {
    let Some(id) = crate::api::find::course_id(call, raw).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(course) = cdb::course_by_id(pool, id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    if course.workflow_state == "deleted" && !include_deleted {
        crate::api::find::deleted_course(&call.ctx)?;
        return Err(Fallback::NOT_FOUND);
    }
    Ok(Ok(course))
}

async fn users(State(app): State<AppState>, Path(course): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| async move {
        let locale = crate::api::locale::course_locale_for(&call, &course).await?;
        let wins = locale.is_some();
        let res = crate::api::locale::localized(users_action(call, course, lang, wins).await?, locale.as_deref()).await?;
        if !wins {
            return Ok(res);
        }
        // `User#pronouns` translates the three built-in pronouns
        let (parts, body) = res.into_parts();
        let bytes = axum::body::to_bytes(body, usize::MAX).await.map_err(Fallback::after_write)?;
        let mut text = String::from_utf8_lossy(&bytes).into_owned();
        let l = locale.as_deref().unwrap_or("en");
        for p in ["She/Her", "He/Him", "They/Them"] {
            let from = format!("\"pronouns\":\"{p}\"");
            if text.contains(&from) {
                // a name holding this text serializes its quotes escaped, so only the key matches
                let to = crate::api::json::escape_html_entities(&Value::from(crate::i18n::t_inferred(l, p, &[])).to_string());
                text = text.replace(&from, &format!("\"pronouns\":{to}"));
            }
        }
        let (mut parts, body) = (parts, axum::body::Body::from(text));
        parts.headers.remove(axum::http::header::CONTENT_LENGTH);
        Ok(Response::from_parts(parts, body))
    })
    .await
}

pub(crate) fn accept_language(req: &Request) -> Option<String> {
    req.headers().get("accept-language").and_then(|v| v.to_str().ok()).map(str::to_string)
}

pub(crate) fn test_host(req: &Request) -> Option<String> {
    req.headers().get("x-canvas-test-host").and_then(|v| v.to_str().ok()).map(str::to_string)
}

/// Matches `rust/harness/rails_test_mode.rb`: in test mode,
/// `Account.time_zone_attribute_defaults[:default_time_zone] = "UTC"`.
pub(crate) fn apply_test_mode_default_tz(call: &Call, rows: &mut Rows) {
    if call.ctx.app.test_mode {
        for a in rows.account_details.values_mut() {
            if a.root_account_id == 0 && a.default_time_zone.is_none() {
                a.default_time_zone = Some("UTC".into());
            }
        }
    }
}

/// `set_locale`, which runs before `require_user`: the port answers only
/// where Rails would pick English. Saves `browser_locale` as Rails does.
pub(crate) async fn english(call: &Call, _accept_language: Option<&str>) -> Result<(), Fallback> {
    crate::api::locale::english(&call.ctx, crate::api::locale::Context::None).await
}

/// `infer_locale(context: @context)`: a course or account locale wins.
pub(crate) async fn english_context(call: &Call, course: &db::Course) -> Result<(), Fallback> {
    let context = crate::api::locale::Context::Course(course.locale.as_deref(), course.account_id);
    crate::api::locale::english(&call.ctx, context).await
}

pub(crate) type Outcome = Result<Response, Fallback>;

/// Resolves `final_grades_override` for loaded courses that set
/// `allow_final_grade_override`, so serializers can apply `allow_final_grade_override?`.
pub(crate) async fn load_final_grades_override(
    call: &Call,
    rows: &mut canvas_serializers::Rows,
) -> Result<(), Fallback> {
    let cids: Vec<i64> = rows
        .courses
        .iter()
        .filter(|(_, c)| c.settings.truthy("allow_final_grade_override"))
        .map(|(&cid, _)| cid)
        .collect();
    if cids.is_empty() {
        return Ok(());
    }
    let pool = call.ctx.app.db.default_pool();
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let fenv = canvas_flags::Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    for cid in cids {
        let target =
            canvas_flags::Target::load(&fenv, canvas_db::feature_flags::ContextRef::Course(cid)).await?;
        let on = match target {
            Some(t) => fenv.feature_enabled(&t, "final_grades_override").await?,
            None => false,
        };
        rows.final_grades_override.insert(cid, on);
    }
    Ok(())
}

/// Resolves per-account feature flags that `course_json` inspects for
/// `accessibility_course_statistic` and `syllabus_versions`.
pub(crate) async fn load_course_json_flags(
    call: &Call,
    rows: &mut canvas_serializers::Rows,
    includes: &[String],
) -> Result<(), Fallback> {
    let want_a11y = includes.iter().any(|i| i == "accessibility_course_statistic");
    let want_sv = includes.iter().any(|i| i == "syllabus_versions");
    if !want_a11y && !want_sv {
        return Ok(());
    }
    let acct_ids: Vec<i64> = rows
        .courses
        .values()
        .map(|c| c.row.account_id)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    if acct_ids.is_empty() {
        return Ok(());
    }
    let pool = call.ctx.app.db.default_pool();
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let fenv = canvas_flags::Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let (sa_stats, sa_ga2) = if want_a11y {
        let sa_target = canvas_flags::Target::load(
            &fenv,
            canvas_db::feature_flags::ContextRef::Account(site_admin),
        )
        .await?;
        match sa_target {
            Some(t) => (
                fenv.feature_enabled(&t, "a11y_checker_account_statistics")
                    .await?,
                fenv.feature_enabled(&t, "a11y_checker_ga2_features").await?,
            ),
            None => (false, false),
        }
    } else {
        (false, false)
    };
    for aid in acct_ids {
        let target = canvas_flags::Target::load(
            &fenv,
            canvas_db::feature_flags::ContextRef::Account(aid),
        )
        .await?;
        if want_a11y {
            let on = if !sa_stats {
                false
            } else if sa_ga2 {
                true
            } else {
                match &target {
                    Some(t) => fenv.feature_enabled(t, "a11y_checker").await?,
                    None => false,
                }
            };
            rows.a11y_checker_stats_enabled.insert(aid, on);
        }
        if want_sv {
            let on = match &target {
                Some(t) => fenv.feature_enabled(t, "syllabus_versioning").await?,
                None => false,
            };
            rows.syllabus_versioning_enabled.insert(aid, on);
        }
    }
    Ok(())
}

/// A flag lookup that raised: a failed statement is Rails' 500 (and its
/// `ErrorReport`); a flag the port can't decide yet goes to Rails.
pub(crate) fn flag_error(e: canvas_flags::EvalError) -> Fallback {
    match e {
        canvas_flags::EvalError::Unported(what) => Fallback(what),
        canvas_flags::EvalError::Db(e) => Fallback::after_write(e),
    }
}

/// `get_context`'s `api_find(Course.active, params[:course_id])` for a page:
/// the course's id, or the `RecordNotFound` 404 page.
pub(crate) async fn page_course_id(
    req: &crate::page::Req,
    raw: &str,
    headers: &axum::http::HeaderMap,
    active_tab: Option<&'static str>,
) -> Result<Result<i64, Response>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    if let Some(id) = crate::api::find::course_id_in(&req.ctx, raw).await?
        && cdb::course_by_id(pool, id).await?.is_some_and(|c| c.workflow_state != "deleted")
    {
        return Ok(Ok(id));
    }
    crate::page::error_pages::not_found_page(req, headers, active_tab).await.map(Err)
}

impl From<Unported> for Fallback {
    fn from(Unported(why): Unported) -> Fallback {
        Fallback(why)
    }
}

/// `get_context` for `params[:course_id]`: `Ok(Err(response))` is the 404.
pub(crate) async fn find_course(call: &Call, raw: &str) -> Result<Result<db::Course, Response>, Fallback> {
    let Some(id) = crate::api::find::course_id(call, raw).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(course) = db::courses(pool, &[id]).await?.pop() else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    if course.workflow_state == "deleted" {
        crate::api::find::deleted_course(&call.ctx)?;
        return Ok(Err(call.error(ApiError::NotFound)));
    }
    Ok(Ok(course))
}

/// `require_user`, the `before_action` every course and section action
/// runs before it looks up the context: `Ok(Some(_))` is its 401.
pub(crate) fn require_user(call: &Call) -> Result<Option<Response>, Fallback> {
    match &call.ctx.login {
        None => Ok(Some(call.error(ApiError::Unauthenticated))),
        Some(l) if l.pseudonym.is_none() => Err(Fallback::LOGIN_REQUIRED),
        Some(_) => Ok(None),
    }
}

/// An API action's answer on its non-`/api` `.json` route:
/// `render_json_unauthorized` adds `WWW-Authenticate` only
/// `if api_request?`, and `RecordNotFound` renders the HTML 404 page
/// (without head scripts/js_env, handled by `page::error_pages::rescue`).
pub(crate) fn non_api_json(out: Outcome) -> Outcome {
    match out {
        Ok(res) if res.status() == axum::http::StatusCode::NOT_FOUND => Err(Fallback::NOT_FOUND),
        Ok(mut res) => {
            res.headers_mut().remove(axum::http::header::WWW_AUTHENTICATE);
            Ok(res)
        }
        err => err,
    }
}

/// `render_unauthorized_action` (always sets `set_no_cache_headers` for both 401 and 403).
pub(crate) fn unauthorized(call: &Call) -> Response {
    if call.ctx.login.is_some() {
        call.error(ApiError::Unauthorized)
    } else {
        let mut res = call.error(ApiError::Unauthenticated);
        let h = res.headers_mut();
        h.insert(axum::http::header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
        h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
        res
    }
}

/// `@domain_root_account.manually_created_courses_account` for root
/// `root_id`, found or made ([`crate::routes::dashboard::page_views::find_or_create_mcc_account`]).
pub(crate) async fn manually_created_courses_account(
    pool: &canvas_db::PgPool,
    root_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<i64, Fallback> {
    let raw = canvas_db::accounts::layout(pool, root_id).await?.and_then(|a| a.settings);
    let from_settings = Settings::parse(raw.as_deref()).int("manually_created_courses_account_id");
    crate::routes::dashboard::page_views::find_or_create_mcc_account(pool, root_id, raw.as_deref(), from_settings, now).await
}

/// A web form's `render_unauthorized_action`: JSON as
/// [`crate::routes::files::web_refuse`], HTML `shared/unauthorized` at `at`
/// (the login page with nobody logged in).
pub(crate) fn web_refuse_at(call: &Call, wants_json: bool, at: crate::page::error_pages::ErrorAt) -> Result<Response, Fallback> {
    if wants_json {
        return crate::routes::files::web_refuse(call, true, Default::default());
    }
    Err(Fallback::unauthorized_at(at))
}

/// A web form's `require_user` with nobody logged in: JSON as
/// [`crate::routes::files::web_refuse`], HTML `redirect_to_login`.
pub(crate) fn web_require_user(call: &Call, wants_json: bool) -> Result<Response, Fallback> {
    if wants_json {
        return crate::routes::files::web_refuse(call, true, Default::default());
    }
    Err(Fallback::LOGIN_REQUIRED)
}

/// One request's policy facts, with flags loaded as the rules ask for them.
pub(crate) struct Perm<'a> {
    pub facts: Facts,
    flags: PolicyFlags<'a>,
    env: Env<'a>,
    now: chrono::NaiveDateTime,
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

    /// Runs `ask` over a `Policy` until every flag it read is loaded.
    pub async fn ask<T>(&mut self, mut ask: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        Ok(self.flags.settle(&self.env, |features| ask(&Policy::new(facts, features, now))).await?)
    }
}

/// `View` over `rows` for the current user.
pub(crate) fn view<'v>(call: &'v Call, p: &'v Policy<'v>, rows: &'v Rows) -> View<'v> {
    View {
        p,
        rows,
        viewer: call.ctx.login.as_ref().map(|l| l.user.id),
        domain_root: call.ctx.domain_root_account.id,
        origin: &call.origin,
    }
}

/// `Array(params[name])`: a `name[]` list, else the scalar as one item.
pub(crate) fn ruby_array(params: &Params, name: &str) -> Option<Vec<String>> {
    let list = params.list(name);
    if !list.is_empty() {
        return Some(list.into_iter().map(str::to_string).collect());
    }
    params.get(name).map(|v| vec![v.to_string()])
}

/// `UserSearch.validate_enrollment_types`; `Err(bad)` is its 400.
pub(crate) fn parse_enrollment_types(raw: &[String]) -> Result<Vec<String>, String> {
    raw.iter()
        .map(|t| {
            let mut camel: String = t
                .split('_')
                .map(|w| {
                    let mut c = w.chars();
                    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
                })
                .collect();
            if !camel.ends_with("Enrollment") {
                camel.push_str("Enrollment");
            }
            const READABLE: &[&str] = &[
                "TeacherEnrollment",
                "TaEnrollment",
                "DesignerEnrollment",
                "StudentEnrollment",
                "StudentViewEnrollment",
                "ObserverEnrollment",
            ];
            if READABLE.contains(&camel.as_str()) {
                Ok(camel)
            } else {
                Err(t.clone())
            }
        })
        .collect()
}

/// Rights `users` asks of the course, answered in one pass.
struct Rights {
    allowed: bool,
    read_roster: bool,
    admin: bool,
    read_as_admin: bool,
    manage_tags: bool,
    any_manage_tags: bool,
    view_user_logins: bool,
    read_email_addresses: bool,
    read_or_manage_sis: bool,
}

fn split_csv_or_array(params: &Params, name: &str) -> Option<Vec<String>> {
    if !params.list(name).is_empty() {
        return Some(params.list(name).into_iter().map(str::to_string).collect());
    }
    params.get(name).filter(|s| !s.is_empty()).map(|s| {
        s.split(',').map(str::to_string).collect()
    })
}

/// `wins`: the course locale wins `infer_locale`, and the roster JSON has no
/// translated text (`api::locale`).
async fn users_action(call: Call, raw: String, lang: Option<String>, wins: bool) -> Outcome {
    let params = &call.params;
    if !wins {
        english(&call, lang.as_deref()).await?;
    }
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if !wins {
        english_context(&call, &course).await?;
    }
    // `best_unicode_collation_key` sorts in the course locale's collation
    let collation = match course.locale.as_deref() {
        Some(l) if wins => crate::api::locale::collation(l),
        _ => "und-u-kn-true",
    };
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let rights = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let can = |r: &str| p.grants(c, me.map(UserId), r);
            Rights {
                allowed: can("read_roster") || can("view_all_grades") || can("manage_grades"),
                read_roster: can("read_roster"),
                admin: [
                    "read_as_admin",
                    "view_all_grades",
                    "manage_grades",
                    "manage_students",
                    "allow_course_admin_actions",
                ]
                .iter()
                .any(|r| can(r)),
                read_as_admin: can("read_as_admin"),
                manage_tags: can("manage_tags_manage"),
                any_manage_tags: can("manage_tags_add")
                    || can("manage_tags_manage")
                    || can("manage_tags_delete"),
                view_user_logins: can("view_user_logins"),
                read_email_addresses: can("read_email_addresses"),
                read_or_manage_sis: can("read_sis") || can("manage_sis"),
            }
        })
        .await?;
    if !rights.allowed {
        return Ok(unauthorized(&call));
    }

    // `log_api_asset_access(["roster", @context], "roster", "other")` on token requests (page <= 1).
    // Written only once no Fallback can follow, so Rails doesn't log it twice.
    let token = call.ctx.login.as_ref().is_some_and(|l| matches!(l.source, Source::Token(_)));
    let log_roster = token && params.get("page").is_none_or(|p| api::paginate::ruby_to_i(p) <= 1);

    // Validate `search_term` (matches `UserSearch.for_user_in_context` + `SearchTermHelper`)
    let raw_search = params.get("search_term").filter(|t| !t.is_empty());
    let (search_empty_result, search_pattern, search_id) = match raw_search {
        None => (false, None, None),
        Some(term) if term.trim().is_empty() => (true, None, None),
        Some(term) if term.chars().count() < 2 => {
            if log_roster {
                log_roster_access(&call, &course).await?;
            }
            return Ok(call.error(ApiError::Json(
                axum::http::StatusCode::BAD_REQUEST,
                serde_json::json!({
                    "errors": [{
                        "field": "search_term",
                        "code": "invalid",
                        "message": "2 or more characters is required"
                    }]
                }),
            )));
        }
        Some(term) => {
            let lower = term.to_lowercase();
            let escaped = lower
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            let pat = format!("%{escaped}%");
            let parsed_id = if term.bytes().all(|b| b.is_ascii_digit()) {
                term.parse::<i64>().ok().filter(|&n| n >= 0)
            } else {
                None
            };
            (false, Some(pat), parsed_id)
        }
    };

    let include_inactive = rights.read_as_admin && params.boolean("include_inactive");
    let states = ruby_array(params, "enrollment_state");

    // `roles_scope`: `enrollment_role_id` or `enrollment_role` takes precedence over `enrollment_type`
    let raw_role_ids = ruby_array(params, "enrollment_role_id").filter(|l| !l.is_empty());
    let raw_roles = ruby_array(params, "enrollment_role").filter(|l| !l.is_empty());
    let raw_types = ruby_array(params, "enrollment_type");
    let (role_ids, types): (Option<Vec<i64>>, Option<Vec<String>>) = if let Some(rids) = raw_role_ids {
        let numeric: Vec<i64> = rids
            .iter()
            .filter_map(|s| s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse::<i64>().ok()).flatten())
            .collect();
        let existing = cdb::existing_role_ids(pool, &numeric).await?;
        (Some(existing), None)
    } else if let Some(rnames) = raw_roles {
        let chain = cdb::account_chain(pool, course.account_id).await?;
        let chain_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
        let mut resolved = Vec::new();
        for name in &rnames {
            let Some(rid) = cdb::course_role_id_by_name(pool, course.root_account_id, &chain_ids, name).await? else {
                return Err(Fallback::raised("NoMethodError", "undefined method 'id' for nil".into()));
            };
            resolved.push(rid);
        }
        (Some(resolved), None)
    } else {
        let t = match raw_types.as_deref().filter(|t| !t.is_empty()) {
            Some(t) => match parse_enrollment_types(t) {
                Ok(v) => Some(v),
                Err(bad) => {
                    if log_roster {
                        log_roster_access(&call, &course).await?;
                    }
                    return Ok(call.error(ApiError::Json(
                        axum::http::StatusCode::BAD_REQUEST,
                        serde_json::json!({
                            "status": "bad_request",
                            "message": format!("Invalid enrollment type: {bad}")
                        }),
                    )));
                }
            },
            None => None,
        };
        (None, t)
    };

    // `where(course_section_id: section_ids)`: an id `where` can't cast matches no row
    let section_ids: Option<Vec<i64>> = ruby_array(params, "section_ids")
        .filter(|l| !l.is_empty())
        .map(|l| l.iter().filter_map(|s| api::find::where_id(s)).collect());

    let diff_tag_ids: Option<Vec<i64>> = match ruby_array(params, "differentiation_tag_id").filter(|l| !l.is_empty()) {
        Some(l) if rights.any_manage_tags => {
            let chain = cdb::account_chain(pool, course.account_id).await?;
            let allowed = settings::resolve_inherited_bool(
                &chain,
                "allow_assign_to_differentiation_tags",
                false,
            )?
            .0;
            if allowed {
                // `Group...where(id: differentiation_tag_ids)`
                Some(l.iter().filter_map(|s| api::find::where_id(s)).collect())
            } else {
                None
            }
        }
        _ => None,
    };

    // `section_visibilities_for` and `enrollment_visibility_level_for`
    let mut vis = match me {
        Some(me) => db::visibilities(pool, course.id, me).await?,
        None => vec![],
    };
    vis.retain(|(_, _, _, _, temporary, state)| !temporary || state.as_deref() == Some("active"));
    let limited_to_sections = !vis.is_empty() && vis.iter().all(|v| v.1);
    let sections = || vis.iter().map(|v| v.0).collect::<Vec<_>>();
    let visibility = if !rights.read_roster && !rights.admin {
        Visibility::Restricted(vis.iter().filter_map(|v| v.3).chain(me).collect())
    } else if limited_to_sections {
        if rights.admin { Visibility::Sections(sections()) } else { Visibility::SectionsLimited(sections()) }
    } else if rights.admin {
        Visibility::Full
    } else {
        Visibility::Limited
    };
    let roster = if states.is_some() {
        Roster::All
    } else if include_inactive && matches!(visibility, Visibility::Full | Visibility::Sections(_)) {
        Roster::AllCurrent
    } else {
        Roster::Current
    };

    let user_ids: Option<Vec<i64>> = match split_csv_or_array(params, "user_ids").filter(|l| !l.is_empty()) {
        // `users.where(id: user_ids)`
        Some(l) => Some(l.iter().filter_map(|s| api::find::where_id(s)).collect()),
        None => None,
    };
    let user_uuids: Option<Vec<String>> = split_csv_or_array(params, "user_uuids").filter(|l| !l.is_empty());

    let sort_param = params.get("sort").unwrap_or("username");
    // Rails `CoursesController#users` slices `:sort` but never `:order`, so ordering is always ASC.
    let desc = false;

    // Backcompat `limit` param: `params[:per_page] ||= params[:limit]`
    // `Folio::InvalidPage` on a non-numeric or non-positive page: a 404
    // through `rescue_responses`, not a `RecordNotFound`
    let Some(mut page) = Page::from_params(params, 0) else {
        return Ok(call.error(ApiError::Status(axum::http::StatusCode::NOT_FOUND)));
    };
    if params.get("per_page").is_none() {
        if let Some(lim_str) = params.get("limit") {
            let n = api::paginate::ruby_to_i(lim_str);
            if n > 0 {
                page.per_page = n.min(100);
            }
        }
    }

    // `params[:user_id]` shifts `page.current` to the page containing that user
    if let Some(uid_str) = params.get("user_id").filter(|s| !s.is_empty()) {
        if let Ok(target_uid) = uid_str.parse::<i64>() {
            let pos_q = cdb::RosterSearchQuery {
                course_id: course.id,
                root_account_id: course.root_account_id,
                roster,
                visibility: &visibility,
                states: states.as_deref(),
                types: types.as_deref(),
                role_ids: role_ids.as_deref(),
                section_ids: section_ids.as_deref(),
                diff_tag_ids: diff_tag_ids.as_deref(),
                user_ids: None,
                user_uuids: None,
                search_pattern: search_pattern.as_deref(),
                search_id,
                search_login: rights.view_user_logins,
                search_sis: rights.read_or_manage_sis,
                search_email: rights.read_email_addresses,
                sort: sort_param,
                desc,
                limit: 1,
                offset: 0,
                collation,
            };
            if let Some(pos) = cdb::roster_user_position(pool, &pos_q, target_uid).await? {
                let p = ((pos + page.per_page - 1) / page.per_page).max(1);
                page.current = i128::from(p);
            }
        }
    }

    // a page past i64 rows is past the end: Postgres' largest OFFSET reads none
    let offset = i64::try_from((page.current - 1) * i128::from(page.per_page)).unwrap_or(i64::MAX);
    let mut ids = if search_empty_result {
        vec![]
    } else {
        cdb::roster_search_page(
            pool,
            &cdb::RosterSearchQuery {
                course_id: course.id,
                root_account_id: course.root_account_id,
                roster,
                visibility: &visibility,
                states: states.as_deref(),
                types: types.as_deref(),
                role_ids: role_ids.as_deref(),
                section_ids: section_ids.as_deref(),
                diff_tag_ids: diff_tag_ids.as_deref(),
                user_ids: user_ids.as_deref(),
                user_uuids: user_uuids.as_deref(),
                search_pattern: search_pattern.as_deref(),
                search_id,
                search_login: rights.view_user_logins,
                search_sis: rights.read_or_manage_sis,
                search_email: rights.read_email_addresses,
                sort: sort_param,
                desc,
                limit: page.per_page,
                offset,
                collation,
            },
        )
        .await?
    };
    let has_next = ids.len() as i64 == page.per_page;
    let link = links(&call, &format!("/api/v1/courses/{raw}/users"), &page, has_next);

    let mut includes = ruby_array(params, "include").unwrap_or_default();
    includes.extend(["sis_user_id".to_string(), "email".to_string()]);
    let include_group_ids = includes.iter().any(|i| i == "group_ids");
    includes.retain(|i| i != "group_ids");
    let has = |name: &str| includes.iter().any(|i| i == name);

    if !has("test_student") && !raw_types.as_deref().unwrap_or_default().iter().any(|t| t == "student_view") {
        let prefs = db::users(pool, &ids).await?;
        let fake: Vec<i64> = prefs
            .iter()
            .filter(|u| Settings::parse(u.preferences.as_deref()).truthy("fake_student"))
            .map(|u| u.id)
            .collect();
        ids.retain(|id| !fake.contains(id));
    }
    let enrollments = if has("enrollments") {
        let filter = match (&states, include_inactive) {
            (Some(s), _) => EnrollmentFilter::States(s),
            (None, true) => EnrollmentFilter::AllActiveOrPending,
            (None, false) => EnrollmentFilter::ActiveOrPending,
        };
        Some(db::course_enrollments_for_users(pool, course.id, &ids, filter, types.as_deref()).await?)
    } else {
        None
    };
    let confirmed = match enrollments {
        None => db::confirmed_user_ids(pool, course.id, &ids).await?,
        Some(_) => vec![],
    };
    let settings = Settings::parse(course.settings.as_deref());
    let hide_sections = if settings.truthy("hide_sections_on_course_users_page") {
        if let Some(uid) = me {
            let active_secs = cdb::course_active_sections(pool, course.id).await?;
            if active_secs.len() > 1 {
                let viewer_active = db::course_enrollments_for_users(
                    pool,
                    course.id,
                    &[uid],
                    EnrollmentFilter::States(&["active".to_string()]),
                    None,
                )
                .await?;
                !viewer_active.is_empty() && viewer_active.iter().all(|e| e.kind == "StudentEnrollment")
            } else {
                false
            }
        } else {
            false
        }
    } else {
        false
    };
    let groups = if include_group_ids { db::course_group_memberships(pool, course.id, &ids).await? } else { vec![] };
    let tagged = if rights.manage_tags { db::users_with_differentiation_tags(pool, course.id, &ids).await? } else { vec![] };

    let need = Need {
        course: Some(course.id),
        users: ids.clone(),
        enrollments: enrollments.iter().flatten().map(|e| e.id).collect(),
        observed: has("observed_users"),
        current_period_scores: has("current_grading_period_scores"),
        ..Need::default()
    };
    let mut rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    load_final_grades_override(&call, &mut rows).await?;
    let mut perm = Perm::load(&call, &rows.policy_scope(me, call.ctx.domain_root_account.id)).await?;
    // `roster_user_custom_links`: the course's `student_context_card` tools
    if has("custom_links") && rows.admin_analytics_tool {
        let rights: Vec<(&str, bool)> = perm
            .ask(|p| {
                let c = &p.facts.courses[&CourseId(course.id)];
                ["participate_as_student", "read_as_admin"].map(|r| (r, p.grants(c, me.map(UserId), r))).to_vec()
            })
            .await?;
        let chain: Vec<i64> = cdb::account_chain(pool, course.account_id).await?.iter().map(|a| a.id).collect();
        let analytics_2 = self::settings::flag_enabled(&call, canvas_db::feature_flags::ContextRef::Course(course.id), "analytics_2").await?;
        let placements = crate::page::rce::display_hashes(
            pool,
            &call.origin,
            "student_context_card",
            crate::page::rce::ToolContext::Course(course.id),
            &chain,
            &[],
            |r| rights.iter().find(|(n, _)| *n == r).map(|(_, g)| *g),
            Some(analytics_2),
        )
        .await?;
        let students = canvas_db::courses_self_enroll::users_who_have_been_students(pool, course.id, &ids).await?;
        rows.roster_custom_links = Some((placements, students.into_iter().collect()));
    }
    let no_avatar_fallback = call.params.boolean("no_avatar_fallback");
    let fallback_avatar_url = format!("{}/images/messages/avatar-50.png", call.origin);
    let body = perm
        .ask(|p| {
            let v = view(&call, p, &rows);
            ids.iter()
                .map(|&id| {
                    let mine: Option<Vec<i64>> = enrollments
                        .as_ref()
                        .map(|list| list.iter().filter(|e| e.user_id == id).map(|e| e.id).collect());
                    let unconfirmed = match &mine {
                        Some(list) => list.iter().all(|e| {
                            matches!(rows.enrollments[e].workflow_state.as_str(), "invited" | "creation_pending" | "rejected")
                        }),
                        None => !confirmed.contains(&id),
                    };
                    let mut excludes: Vec<String> =
                        if unconfirmed { vec!["pseudonym".into(), "personal_info".into()] } else { vec![] };
                    if hide_sections {
                        excludes.push("course_section_id".into());
                    }
                    let mut json = v.user_json(&UserArgs {
                        user: id,
                        includes: &includes,
                        course: Some(course.id),
                        enrollments: mine.as_deref(),
                        excludes: &excludes,
                    })?;
                    if no_avatar_fallback
                        && json.get("avatar_url").and_then(Value::as_str) == Some(fallback_avatar_url.as_str())
                    {
                        json.insert("avatar_url".into(), Value::Null);
                    }
                    if include_group_ids {
                        let g: Vec<Value> = groups.iter().filter(|(u, _)| *u == id).map(|(_, g)| (*g).into()).collect();
                        json.insert("group_ids".into(), g.into());
                    }
                    if rights.manage_tags {
                        json.insert("has_non_collaborative_groups".into(), tagged.contains(&id).into());
                    }
                    Ok(Value::Object(json))
                })
                .collect::<Result<Vec<_>, Unported>>()
        })
        .await??;
    if log_roster {
        log_roster_access(&call, &course).await?;
    }
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

async fn log_roster_access(call: &Call, course: &db::Course) -> Result<(), Fallback> {
    let Some(uid) = call.ctx.login.as_ref().map(|l| l.user.id) else {
        return Ok(());
    };
    let pool = call.ctx.app.db.default_pool();
    let membership_type = cdb::first_course_enrollment_type(pool, course.id, uid).await?;
    let cname = cdb::course_by_id(pool, course.id).await?.and_then(|c| c.name);
    let _ = cdb::log_course_asset_access(
        pool,
        uid,
        course.id,
        course.root_account_id,
        &format!("roster:course_{}", course.id),
        "roster",
        "other",
        membership_type.as_deref(),
        cname.as_deref(),
        call.ctx.clock.now_naive(),
    )
    .await;
    Ok(())
}

/// The `Link` header for an ordinal page with no total (`total_entries:
/// nil`): folio knows the last page only once there is no next one.
pub(crate) fn links(call: &Call, path: &str, page: &Page, has_next: bool) -> String {
    let next = has_next.then(|| page.current + 1);
    links_with(call, path, page, next, next.is_none().then_some(page.current))
}

/// `Api.paginate` with the total counted: `last` is the last page (at least
/// 1), and `next` only before it.
pub(crate) fn links_total(call: &Call, path: &str, page: &Page, total: i64) -> String {
    let pages = i128::from(total.max(1) + page.per_page - 1) / i128::from(page.per_page);
    links_with(call, path, page, (page.current < pages).then(|| page.current + 1), Some(pages))
}

fn links_with(call: &Call, path: &str, page: &Page, next: Option<i128>, last: Option<i128>) -> String {
    let mut base = format!("{}{path}?", call.origin);
    let query = call.params.to_query(&["page", "per_page", "access_token", "api_key"]);
    if !query.is_empty() {
        base.push_str(&query);
        base.push('&');
    }
    let rels = [
        ("next", next),
        ("last", last),
        ("prev", (page.current > 1).then(|| page.current - 1)),
        ("current", Some(page.current)),
        ("first", Some(1)),
    ];
    let mut kept = Vec::new();
    let mut size = 0;
    for (rel, n) in rels {
        let Some(n) = n else { continue };
        let link = format!("{base}page={n}&per_page={}", page.per_page);
        if size + link.len() > 6 * 1024 {
            break;
        }
        size += link.len();
        kept.push((rel, link));
    }
    ["current", "next", "prev", "first", "last"]
        .iter()
        .filter_map(|r| kept.iter().find(|(k, _)| k == r))
        .map(|(r, l)| format!("<{l}>; rel=\"{r}\""))
        .collect::<Vec<_>>()
        .join(",")
}

/// Optional fields outside the core serializer, shared by the account
/// course list, user course list, and course show.
pub(crate) async fn course_extras(
    call: &Call,
    rows: &mut Rows,
    includes: &[String],
    page_course_ids: &[i64],
    subject: Option<i64>,
) -> Result<std::collections::HashMap<i64, serde_json::Map<String, serde_json::Value>>, Fallback> {
    use serde_json::json;
    let pool = call.ctx.app.db.default_pool();
    let has = |name: &str| includes.iter().any(|i| i == name);
    if has("html_url") {
        rows.context_origin = Some(format!("http://{}", call.ctx.test_host.as_deref().unwrap_or("localhost")));
    }
    let mut extras = std::collections::HashMap::new();
    let favorites = if has("favorites") && let Some(me) = subject {
        Some(canvas_db::courses_rows::user_favorite_course_ids(pool, me).await?)
    } else { None };
    for &cid in page_course_ids {
        let mut extra = serde_json::Map::new();
        if let Some(ids) = &favorites {
            extra.insert("is_favorite".into(), json!(ids.contains(&cid)));
        }
        if has("post_manually") {
            extra.insert("post_manually".into(), json!(canvas_db::gradebook_rows::course_post_manually(pool, cid).await?));
        }
        if has("passback_status") {
            let status = canvas_db::accounts_rows::course_passback_status(pool, cid).await?.map(|st| json!({
                "id": st.id, "course_id": st.course_id, "course_section_id": st.course_section_id,
                "status": st.status, "message": st.message, "grades_posted_at": canvas_serializers::time(st.grades_posted_at),
            }));
            extra.insert("passback_status".into(), json!(status));
        }
        extras.insert(cid, extra);
    }
    Ok(extras)
}
