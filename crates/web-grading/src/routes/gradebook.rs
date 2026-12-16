//! Route group `gradebook`:
//! - `gradebooks` (all actions except SpeedGrader)
//! - `gradebook_settings`
//! - `custom_gradebook_columns_api`
//! - `custom_gradebook_column_data_api`
//! - `gradebook_filters_api`
//! - `gradebook_uploads`
//! - `gradebook_csvs`
//! - `gradebook_history_api`
//! - `late_policy`

pub use canvas_web_core::routes::gradebook::*;
mod bulk_writes;
mod custom_columns;
mod data_endpoints;
mod apply_score;
pub use apply_score::{GradingScope, apply_score, can_edit_rubric, grading_scope};
mod export;
mod final_overrides;
pub use final_overrides::update_overrides;
pub use export::generate_csv;
mod grade_summary;
mod history_api;
pub(crate) mod pages;
mod submissions_zip;
mod rubrics;
mod settings_and_filters;
mod update_submission;
mod uploads;

use axum::Router;
use axum::response::Response;
use axum::routing::{get, post, put};
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::feature_flags::ContextRef;
use canvas_db::gradebook_rows as db;
use canvas_db::gradebook_rows::{CourseRow, EnrollmentVisibilityFilter};
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::Policy;
use canvas_policy::facts::Facts;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope, load};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{ApiError, Call, Fallback, Param};
use crate::policy_flags::PolicyFlags;
use crate::routes::ported;

pub type Outcome = Result<Response, Fallback>;

pub fn routes() -> Router<AppState> {
    Router::new()
        // Custom gradebook columns API (904 + 14 + 8 + 2 + 7 = 935 reqs)
        .route(
            "/api/v1/courses/{course_id}/custom_gradebook_columns",
            ported(get(custom_columns::index).post(custom_columns::create)),
        )
        .route(
            "/api/v1/courses/{course_id}/custom_gradebook_columns.json",
            ported(get(custom_columns::index).post(custom_columns::create)),
        )
        .route(
            "/api/v1/courses/{course_id}/custom_gradebook_columns/reorder",
            ported(post(custom_columns::reorder)),
        )
        .route(
            "/api/v1/courses/{course_id}/custom_gradebook_columns/reorder.json",
            ported(post(custom_columns::reorder)),
        )
        .route(
            "/api/v1/courses/{course_id}/custom_gradebook_columns/{id}",
            ported(
                put(custom_columns::update)
                    .delete(custom_columns::destroy)
                    .post(custom_columns::column_method_override),
            ),
        )
        // Custom gradebook column data API (20 + 20 + 5 = 45 reqs)
        .route(
            "/api/v1/courses/{course_id}/custom_gradebook_columns/{id}/data",
            ported(get(custom_columns::data_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/custom_gradebook_columns/{id}/data.json",
            ported(get(custom_columns::data_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/custom_gradebook_columns/{id}/data/{user_id}",
            ported(
                put(custom_columns::data_update)
                    .post(custom_columns::data_update_method_override),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/custom_gradebook_column_data",
            ported(
                put(custom_columns::data_bulk_update)
                    .post(custom_columns::data_bulk_update_method_override),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/custom_gradebook_column_data.json",
            ported(
                put(custom_columns::data_bulk_update)
                    .post(custom_columns::data_bulk_update_method_override),
            ),
        )
        // Gradebook settings API (332 + 188 POST _method=put reqs)
        .route(
            "/api/v1/courses/{course_id}/gradebook_settings",
            ported(
                put(settings_and_filters::update_settings)
                    .post(settings_and_filters::update_settings_method_override),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/gradebook_settings.json",
            ported(
                put(settings_and_filters::update_settings)
                    .post(settings_and_filters::update_settings_method_override),
            ),
        )
        // Gradebook filters API (106 + 15 + 3 + 2 + 2 = 128 reqs)
        .route(
            "/api/v1/courses/{course_id}/gradebook_filters",
            ported(get(settings_and_filters::filters_index).post(settings_and_filters::filters_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/gradebook_filters.json",
            ported(get(settings_and_filters::filters_index).post(settings_and_filters::filters_create)),
        )
        .route(
            "/api/v1/courses/{course_id}/gradebook_filters/{id}",
            ported(
                get(settings_and_filters::filters_show)
                    .put(settings_and_filters::filters_update)
                    .delete(settings_and_filters::filters_destroy)
                    .post(settings_and_filters::filters_method_override),
            ),
        )
        // Late policy API (44 + 6 = 50 reqs)
        .route(
            "/api/v1/courses/{id}/late_policy",
            ported(
                get(settings_and_filters::late_policy_show)
                    .post(settings_and_filters::late_policy_create)
                    .patch(settings_and_filters::late_policy_update),
            ),
        )
        .route(
            "/api/v1/courses/{id}/late_policy.json",
            ported(
                get(settings_and_filters::late_policy_show)
                    .post(settings_and_filters::late_policy_create)
                    .patch(settings_and_filters::late_policy_update),
            ),
        )
        // Gradebook preferences / redirect endpoints (797 + 28 + 9 = 834 reqs)
        .route(
            "/courses/{course_id}/gradebook/change_gradebook_version",
            ported(get(settings_and_filters::change_gradebook_version)),
        )
        .route(
            "/courses/{course_id}/gradebook/save_gradebook_column_order",
            ported(post(settings_and_filters::save_gradebook_column_order)),
        )
        .route(
            "/courses/{course_id}/gradebook/change_gradebook_column_size",
            ported(post(settings_and_filters::change_gradebook_column_size)),
        )
        .route(
            "/courses/{course_id}/gradebook/update_submission",
            ported(post(update_submission::update_submission)),
        )
        .route(
            "/courses/{course_id}/gradebook/update_submission.json",
            ported(post(update_submission::update_submission_json)),
        )
        .route(
            "/courses/{course_id}/save_assignment_order",
            ported(post(settings_and_filters::save_assignment_order)),
        )
        // Gradebook JSON data endpoints (846 + 145 + 96 + 28 + 6 = 1,121 reqs)
        .route(
            "/courses/{course_id}/grading_rubrics",
            ported(get(rubrics::grading_rubrics)),
        )
        .route(
            "/courses/{course_id}/gradebook/user_ids",
            ported(get(data_endpoints::user_ids)),
        )
        .route(
            "/courses/{course_id}/gradebook/grading_period_assignments",
            ported(get(data_endpoints::grading_period_assignments)),
        )
        .route(
            "/courses/{course_id}/gradebook/final_grade_overrides",
            ported(get(data_endpoints::final_grade_overrides)),
        )
        .route(
            "/courses/{course_id}/gradebook_upload/data",
            ported(get(data_endpoints::gradebook_upload_data)),
        )
        .route(
            "/courses/{course_id}/gradebook_csv",
            ported(post(data_endpoints::gradebook_csv_create)),
        )
        // HTML pages (993 + 17 + 102 + 30 + 6 = 1,148 reqs)
        .route(
            "/courses/{course_id}/gradebook",
            ported(get(pages::gradebook_show)),
        )
        .route(
            "/courses/{course_id}/gradebook/",
            ported(get(pages::gradebook_show)),
        )
        .route(
            "/courses/{course_id}/gradebook/history",
            ported(get(pages::gradebook_history_page)),
        )
        .route(
            "/courses/{course_id}/gradebook/submissions_upload/{assignment_id}",
            ported(get(pages::show_submissions_upload).post(submissions_zip::submissions_zip_upload)),
        )
        .route(
            "/courses/{course_id}/grades",
            ported(get(grade_summary::grade_summary_index)),
        )
        .route(
            "/courses/{course_id}/grades/",
            ported(get(grade_summary::grade_summary_index)),
        )
        .route(
            "/courses/{course_id}/grades/{user_id}",
            ported(get(grade_summary::grade_summary_show)),
        )
        .route(
            "/courses/{course_id}/gradebook_uploads/new",
            ported(get(pages::gradebook_uploads_new)),
        )
        .route(
            "/courses/{course_id}/gradebook_uploads",
            ported(get(pages::gradebook_uploads_new).post(uploads::create)),
        )
        .route(
            "/courses/{course_id}/gradebook_uploads/{id}",
            ported(get(uploads::show_by_id)),
        )
        .route(
            "/courses/{course_id}/gradebook_upload",
            ported(get(uploads::show).post(uploads::create)),
        )
        .route(
            "/courses/{course_id}/gradebook_upload/new",
            ported(get(pages::gradebook_uploads_new)),
        )
        .route(
            "/api/v1/courses/{course_id}/update_final_grade_overrides",
            ported(put(bulk_writes::update_final_grade_overrides)),
        )
        .route(
            "/api/v1/courses/{course_id}/apply_score_to_ungraded_submissions",
            ported(put(bulk_writes::apply_score_to_ungraded_submissions)),
        )
        // Gradebook history API (7 + 2 + 1 + 1 = 11 reqs)
        .route(
            "/api/v1/courses/{course_id}/gradebook_history/days",
            ported(get(history_api::days)),
        )
        .route(
            "/api/v1/courses/{course_id}/gradebook_history/days.json",
            ported(get(history_api::days)),
        )
        .route(
            "/api/v1/courses/{course_id}/gradebook_history/feed",
            ported(get(history_api::feed)),
        )
        .route(
            "/api/v1/courses/{course_id}/gradebook_history/feed.json",
            ported(get(history_api::feed)),
        )
        .route(
            "/api/v1/courses/{course_id}/gradebook_history/{date}",
            ported(get(history_api::day_details)),
        )
        .route(
            "/api/v1/courses/{course_id}/gradebook_history/{date}/graders/{grader_id}/assignments/{assignment_id}/submissions",
            ported(get(history_api::submissions)),
        )
        .route(
            "/api/v1/courses/{course_id}/gradebook_history/{date}/graders/{grader_id}/assignments/{assignment_id}/submissions.json",
            ported(get(history_api::submissions)),
        )
}

pub(crate) fn effective_post_override(call: &Call, header_override: Option<String>) -> Option<String> {
    call.params
        .get("_method")
        .map(|s| s.trim().to_ascii_lowercase())
        .or(header_override)
}

pub(crate) fn strip_json_ext(raw: &str) -> &str {
    raw.strip_suffix(".json").unwrap_or(raw)
}

pub(crate) fn parse_id(raw: &str) -> Option<i64> {
    let clean = strip_json_ext(raw);
    let id = clean.parse::<i64>().ok()?;
    if id > 0 { Some(id) } else { None }
}

pub(crate) fn param_to_bool(v: &Param) -> bool {
    match v {
        Param::Bool(b) => *b,
        Param::Num(s) => s.trim().parse::<f64>().is_ok_and(|f| f != 0.0),
        Param::Str(s) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "t" | "yes" | "y" | "on"
        ),
        _ => false,
    }
}

pub(crate) fn str_to_bool(s: Option<&str>) -> bool {
    let Some(s) = s else { return false };
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "t" | "yes" | "y" | "on"
    )
}

pub(crate) fn unauthorized(call: &Call) -> Response {
    if call.ctx.login.is_none() {
        call.error(ApiError::Unauthenticated)
    } else {
        call.error(ApiError::Unauthorized)
    }
}

/// `render_json_unauthorized` (no `set_no_cache_headers`, unlike
/// `render_unauthorized_action`).
pub(crate) fn render_json_unauthorized(call: &Call) -> Response {
    crate::routes::grading_config::context::render_json_unauthorized(call)
}

pub(crate) fn not_found(call: &Call) -> Response {
    call.error(ApiError::NotFound)
}

/// Canvas ActiveRecord validation error envelope:
/// `{"errors": {"attr": [{"attribute": "attr", "message": "...", "type": "..."}]}}`
pub(crate) fn ar_errors(entries: &[(&str, &str, &str)]) -> Value {
    let mut map: Map<String, Value> = Map::new();
    for &(attr, msg, typ) in entries {
        let item = json!({
            "attribute": attr,
            "message": msg,
            "type": typ,
        });
        map.entry(attr.to_string())
            .and_modify(|v| {
                if let Some(arr) = v.as_array_mut() {
                    arr.push(item.clone());
                }
            })
            .or_insert_with(|| Value::Array(vec![item]));
    }
    json!({ "errors": Value::Object(map) })
}

/// Resolves `@context` for a course route (`before_action :require_context`).
/// Returns `Ok(Ok(CourseRow))`, `Ok(Err(Response))` for 404, or `Err(Fallback)` for unsupported cases.
pub(crate) async fn load_course(
    call: &Call,
    raw_course_id: &str,
) -> Result<Result<CourseRow, Response>, Fallback> {
    if call.ctx.login.is_none() && !call.ctx.api {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let pool = call.ctx.app.db.default_pool();
    let Some(id) = crate::api::find::course_id(call, strip_json_ext(raw_course_id)).await? else {
        return Ok(Err(not_found(call)));
    };
    let row = db::find_course_by_id(pool, id).await?;
    match row {
        Some(c) if c.workflow_state != "deleted" => Ok(Ok(c)),
        _ => Ok(Err(not_found(call))),
    }
}

pub(crate) struct Perms<'a> {
    facts: Facts,
    fenv: FlagEnv<'a>,
    pf: PolicyFlags<'a>,
    now: chrono::NaiveDateTime,
    pub site_admin: i64,
}

impl<'a> Perms<'a> {
    pub async fn load(call: &'a Call, course: &CourseRow) -> Result<Self, Fallback> {
        Self::for_user(
            &call.ctx.app, course, call.ctx.login.as_ref().map(|l| l.user.id),
            call.ctx.domain_root_account.id, call.ctx.clock.now_naive(),
        ).await
    }

    async fn for_user(
        app: &'a AppState, course: &CourseRow, user: Option<i64>, root: i64, now: chrono::NaiveDateTime,
    ) -> Result<Self, Fallback> {
        let pool = app.db.default_pool();
        let site_admin = canvas_db::accounts::special(pool, "site_admin")
            .await?
            .ok_or_else(|| Fallback::nil_method("id"))?
            .id;
        let users = user.into_iter().map(UserId).collect();
        let facts = load(
            pool,
            &Scope {
                users,
                accounts: vec![
                    AccountId(course.account_id),
                    AccountId(course.root_account_id),
                    AccountId(site_admin),
                ],
                courses: vec![CourseId(course.id)],
            },
        )
        .await?;
        let fenv = FlagEnv {
            pool,
            registry: &app.flags,
            site_admin_id: Some(site_admin),
            domain_root_account_id: Some(root),
            local: app.test_mode,
        };
        let pf = PolicyFlags::new(&app.flags);
        Ok(Self {
            facts,
            fenv,
            pf,
            now,
            site_admin,
        })
    }

    pub async fn grants_course(
        &mut self,
        course_id: i64,
        user_id: Option<i64>,
        right: &str,
    ) -> Result<bool, Fallback> {
        let Some(c) = self.facts.courses.get(&CourseId(course_id)) else {
            return Ok(false);
        };
        let u = user_id.map(UserId);
        let now = self.now;
        let facts = &self.facts;
        self.pf
            .settle(&self.fenv, |f| Policy::new(facts, f, now).grants(c, u, right))
            .await
            .map_err(crate::api::raised::db_err)
    }

    pub async fn grants_course_any(
        &mut self,
        course_id: i64,
        user_id: Option<i64>,
        rights: &[&str],
    ) -> Result<bool, Fallback> {
        for r in rights {
            if self.grants_course(course_id, user_id, r).await? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub async fn site_admin_flag(&self, flag: &str) -> Result<bool, Fallback> {
        self.account_flag(self.site_admin, flag).await
    }

    pub async fn account_flag(&self, account_id: i64, flag: &str) -> Result<bool, Fallback> {
        let t = Target::account(&self.fenv, account_id)
            .await
            .map_err(crate::api::raised::db_err)?;
        self.fenv
            .feature_enabled(&t, flag)
            .await
            .map_err(crate::api::raised::db_err)
    }

    #[allow(dead_code)]
    pub async fn course_flag(&self, course_id: i64, flag: &str) -> Result<bool, Fallback> {
        let Some(t) = Target::load(&self.fenv, ContextRef::Course(course_id))
            .await
            .map_err(crate::api::raised::db_err)?
        else {
            return Ok(false);
        };
        self.fenv
            .feature_enabled(&t, flag)
            .await
            .map_err(crate::api::raised::db_err)
    }

    pub async fn visibility_filter(
        &mut self,
        pool: &canvas_db::PgPool,
        course_id: i64,
        user_id: i64,
    ) -> Result<EnrollmentVisibilityFilter, Fallback> {
        let vis = db::user_course_visibilities(pool, course_id, user_id).await?;
        let has_read_roster = self
            .grants_course(course_id, Some(user_id), "read_roster")
            .await?;
        let has_admin = self
            .grants_course_any(
                course_id,
                Some(user_id),
                &[
                    "read_as_admin",
                    "view_all_grades",
                    "manage_grades",
                    "manage_students",
                    "allow_course_admin_actions",
                ],
            )
            .await?;
        Ok(EnrollmentVisibilityFilter::from_rights(
            user_id,
            &vis,
            has_read_roster,
            has_admin,
        ))
    }
}

/// Checks if a course is concluded (`Course#completed?`).
pub(crate) fn course_is_completed(course: &CourseRow, now: chrono::NaiveDateTime) -> bool {
    if course.workflow_state == "completed" {
        return true;
    }
    if let Some(conclude) = course.conclude_at {
        return conclude < now;
    }
    if let Some(term_end) = course.term_end_at {
        return term_end < now;
    }
    false
}

/// `User#set_preference(key, [sub_key], value)` writing to `user_preference_values`
/// and marking `users.preferences[key] = :external`.
pub(crate) async fn set_user_preference(
    pool: &canvas_db::PgPool,
    user_id: i64,
    key: &str,
    sub_key: &PrefSubKey,
    value: Option<&Yaml>,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let sk_db = sub_key.db_str();
    let has_sub_key = !matches!(sub_key, PrefSubKey::None);
    let is_present = match value {
        None | Some(Yaml::Nil) => false,
        Some(Yaml::Str(s)) => !s.trim().is_empty(),
        Some(Yaml::Array(a)) => !a.is_empty(),
        Some(Yaml::Hash(h)) | Some(Yaml::HashWithIndifferentAccess(h)) => !h.is_empty(),
        Some(Yaml::Bool(b)) => *b,
        _ => true,
    };

    let prefs_raw = db::user_preferences(pool, user_id).await?;
    let mut root_entries = match prefs_raw.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(raw) => match crate::api::raised::yaml(raw)? {
            Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => entries,
            Yaml::Nil => vec![],
            _ => {
                return Err(Fallback::raised(
                    "ActiveRecord::SerializationTypeMismatch",
                    "Attribute was supposed to be a Hash".into(),
                ));
            }
        },
        None => vec![],
    };

    let new_inline_val = if is_present || has_sub_key {
        match value {
            None | Some(Yaml::Nil) => {
                db::delete_user_pref_value(pool, user_id, key, sk_db.as_deref()).await?;
            }
            Some(v) => {
                let encoded = yaml::encode(v);
                db::upsert_user_pref_value(pool, user_id, key, sk_db.as_deref(), &encoded).await?;
            }
        }
        Yaml::Symbol("external".into())
    } else {
        value.cloned().unwrap_or(Yaml::Nil)
    };

    let mut changed = false;
    if let Some((_, existing)) = root_entries
        .iter_mut()
        .find(|(k, _)| matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == key))
    {
        if *existing != new_inline_val {
            *existing = new_inline_val;
            changed = true;
        }
    } else {
        root_entries.push((Yaml::Symbol(key.to_string()), new_inline_val));
        changed = true;
    }

    if changed {
        let encoded = yaml::encode(&Yaml::Hash(root_entries));
        db::update_user_preferences(pool, user_id, &encoded, now).await?;
    }
    Ok(())
}
