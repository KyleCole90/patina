//! The part of `routes::courses` other areas use; the rest is in
//! rust/crates/web-courses/src/routes/courses.rs.

pub mod home_html;
pub mod misc;
pub use misc::{course_progress_evaluated, save_fixed_syllabus};
pub mod settings;
pub use settings::course_inherited_bool;
pub use settings::new_quizzes_selection_update;
pub use settings::normalize_due_time;
pub mod tabs;
pub mod w16_b2;
pub mod w16_b2_more;
pub use w16_b2::offline_web_export_enabled;
pub use w16_b2::grade_export::publish as publish_final_grades;
pub mod horizon;
pub use horizon::validation_errors;
pub mod writes;

use axum::extract::Request;
use axum::response::Response;
use canvas_db::courses_rows::{self as cdb, CourseFull};
use canvas_db::serializer_rows as db;
use canvas_flags::Env;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Facts;
use canvas_policy::ids::AccountId;
use canvas_policy::Policy;
use canvas_serializers::{Rows, ProjectionError, View};
use crate::api::{ApiError, Call, Fallback, Params};
use crate::policy_flags::PolicyFlags;

pub fn strip_json(s: &str) -> &str {
    s.strip_suffix(".json").unwrap_or(s)
}

/// Full course lookup matching `api_find(Course, ...)` / `api_find(Course.active, ...)`.
pub async fn find_course_full(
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
    if course.workflow_state == "deleted" && !include_deleted && !crate::api::find::includes_deleted_courses(&call.ctx) {
        return Err(Fallback::NOT_FOUND);
    }
    Ok(Ok(course))
}

pub fn accept_language(req: &Request) -> Option<String> {
    req.headers().get("accept-language").and_then(|v| v.to_str().ok()).map(str::to_string)
}

pub fn test_host(req: &Request) -> Option<String> {
    req.headers().get("x-canvas-test-host").and_then(|v| v.to_str().ok()).map(str::to_string)
}

/// The initial `set_locale` pass before `require_user` and context loading.
pub async fn english(call: &Call, _accept_language: Option<&str>) -> Result<(), Fallback> {
    crate::api::locale::english(&call.ctx, crate::api::locale::Context::None).await
}

/// `infer_locale(context: @context)`: a course or account locale wins.
pub async fn english_context(call: &Call, course: &db::Course) -> Result<(), Fallback> {
    let context = crate::api::locale::Context::Course(course.locale.as_deref(), course.account_id);
    crate::api::locale::english(&call.ctx, context).await
}

pub type Outcome = Result<Response, Fallback>;

/// Resolves per-account feature flags that `course_json` inspects for
/// `accessibility_course_statistic` and `syllabus_versions`.
pub async fn load_course_json_flags(
    call: &Call,
    rows: &mut canvas_serializers::Rows,
    includes: &[String],
) -> Result<(), Fallback> {
    // EnrollmentTerm#name localizes only the built-in default term.
    let locale = crate::api::locale::current();
    if locale != "en" && includes.iter().any(|i| i == "term") {
        for term in rows.terms.values_mut() {
            if term.name.as_deref() == Some("Default Term") {
                term.name = Some(crate::i18n::t(locale, "account.default_term_name", "Default Term", &[]));
            }
        }
    }
    let want_a11y = includes.iter().any(|i| i == "accessibility_course_statistic");
    if includes.iter().any(|i| i == "syllabus_body") {
        crate::user_content::prerender_syllabi(call, rows, call.ctx.login.as_ref().map(|l| l.user.id)).await;
    }
    let want_sv = includes.iter().any(|i| i == "syllabus_versions");
    if want_sv {
        let viewer = call.ctx.login.as_ref().map(|l| l.user.id);
        for (&id, versions) in &rows.syllabus_versions {
            let c = crate::user_content::Content {
                ctx_type: "Course",
                ctx_id: id,
                media_ctx: Some(("courses", id)),
                location: None,
                viewer,
                is_public: false,
            };
            for version in versions {
                if let Some(raw) = &version.syllabus_body {
                    let key = format!("course_syllabus_{id}_version_{}", version.number);
                    crate::user_content::prerender(call, rows.has_brand_overrides, &mut rows.user_content, &key, raw, &c).await;
                }
            }
        }
    }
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

/// Share the feature flags route's error conversion. A failed SQL
/// statement and a Rust-only row decoding error have different outcomes.
pub fn flag_error(e: canvas_flags::EvalError) -> Fallback {
    e.into()
}

/// `get_context`'s `api_find(Course.active, params[:course_id])` for a page:
/// the course's id, or the `RecordNotFound` 404 page.
pub async fn page_course_id(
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

impl From<ProjectionError> for Fallback {
    fn from(error: ProjectionError) -> Self {
        match error {
            ProjectionError::SigningKey => Self::raised("RuntimeError", crate::security_yml::assignment_key_error().into()),
            ProjectionError::NilMethod(method) => Self::nil_method(method),
            ProjectionError::RecordNotFound => Self::NOT_FOUND,
            ProjectionError::PreviewRoute(kind) => {
                let prefix = crate::routes::files::ruby_underscore(&kind);
                Self::raised("NoMethodError", format!(
                    "undefined method '{prefix}_file_file_preview_url' for an instance of FilesController",
                ))
            }
            ProjectionError::InvalidYaml(error) => crate::api::raised::yaml_err(*error),
            ProjectionError::UnknownBlueprintClass(name) => {
                Self::raised("NameError", format!("uninitialized constant {name}"))
            }
            ProjectionError::SerializedColumn { name, expected, raw } => {
                use crate::api::raised;
                let value = match raw.as_deref().map(raised::yaml).transpose() {
                    Err(error) => return error,
                    Ok(Some(val)) => match raised::yaml_json_utc(&val) {
                        Ok(value) => value,
                        Err(error) => return error,
                    },
                    Ok(None) => serde_json::Value::Null,
                };
                raised::serialization_type_mismatch(name, expected, value)
            }
            ProjectionError::ModuleYaml(e) => crate::api::raised::stored_yaml(*e),
            ProjectionError::RenderError => Self::RAISED,
            ProjectionError::DatabaseError => Self::AFTER_WRITE,
            // A caller missed a preload or didn't settle its lock. Record the
            // invariant failure locally. Retrying the request could repeat a write.
            ProjectionError::Missing(_) | ProjectionError::AttachmentLock(_)
            | ProjectionError::AssignmentLock(_) | ProjectionError::DiscussionLock { .. } => {
                Self::after_write(error)
            }
        }
    }
}

/// `get_context` for `params[:course_id]`: `Ok(Err(response))` is the 404.
pub async fn find_course(call: &Call, raw: &str) -> Result<Result<db::Course, Response>, Fallback> {
    let Some(id) = crate::api::find::course_id(call, raw).await? else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(course) = db::courses(pool, &[id]).await?.pop() else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    if course.workflow_state == "deleted" && !crate::api::find::includes_deleted_courses(&call.ctx) {
        return Ok(Err(call.error(ApiError::NotFound)));
    }
    Ok(Ok(course))
}

/// `require_user`, the `before_action` every course and section action
/// runs before it looks up the context: `Ok(Some(_))` is its 401.
pub fn require_user(call: &Call) -> Result<Option<Response>, Fallback> {
    match &call.ctx.login {
        None => Ok(Some(crate::session_sync::Filters::Halted.mark(call.error(ApiError::Unauthenticated)))),
        Some(l) if l.pseudonym.is_none() => Err(Fallback::LOGIN_REQUIRED),
        Some(_) => Ok(None),
    }
}

/// An API action's answer on its non-`/api` `.json` route:
/// `render_json_unauthorized` adds `WWW-Authenticate` only
/// `if api_request?`, and `RecordNotFound` renders the HTML 404 page
/// (without head scripts/js_env, handled by `page::error_pages::rescue`).
pub fn non_api_json(out: Outcome) -> Outcome {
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
pub fn unauthorized(call: &Call) -> Response {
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

/// One request's policy facts, with flags loaded as the rules ask for them.
pub struct Perm<'a> {
    pub facts: Facts,
    pub flags: PolicyFlags<'a>,
    pub env: Env<'a>,
    pub now: chrono::NaiveDateTime,
}

impl<'a> Perm<'a> {
    pub async fn load(call: &'a Call, scope: &GroupScope) -> Result<Perm<'a>, Fallback> {
        Self::load_for_context(&call.ctx, scope).await
    }

    pub async fn load_for_context(ctx: &'a crate::ctx::Ctx, scope: &GroupScope) -> Result<Perm<'a>, Fallback> {
        let app = &ctx.app;
        let pool = app.db.default_pool();
        let site_admin = crate::site_admin::id(ctx).await?;
        let mut scope = scope.clone();
        scope.accounts.extend([AccountId(site_admin), AccountId(ctx.domain_root_account.id)]);
        Ok(Perm {
            facts: load_groups(pool, &scope).await?,
            flags: PolicyFlags::new(&app.flags),
            env: Env {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(ctx.domain_root_account.id),
                local: app.test_mode,
            },
            now: ctx.clock.now_naive(),
        })
    }

    /// Runs `ask` over a `Policy` until every flag it read is loaded.
    pub async fn ask<T>(&mut self, mut ask: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        Ok(self.flags.settle(&self.env, |features| ask(&Policy::new(facts, features, now))).await?)
    }
}

/// `View` over `rows` for the current user.
pub fn view<'v>(call: &'v Call, p: &'v Policy<'v>, rows: &'v Rows) -> View<'v> {
    View {
        p,
        rows,
        viewer: call.ctx.login.as_ref().map(|l| l.user.id),
        domain_root: call.ctx.domain_root_account.id,
        origin: &call.origin,
    }
}

/// `Array(params[name])`: a `name[]` list, else the scalar as one item.
pub fn ruby_array(params: &Params, name: &str) -> Option<Vec<String>> {
    let list = params.list(name);
    if !list.is_empty() {
        return Some(list.into_iter().map(str::to_string).collect());
    }
    params.get(name).map(|v| vec![v.to_string()])
}

/// Optional fields outside the core serializer, shared by the account
/// course list, user course list, and course show.
pub async fn course_extras(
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
    let columns: Vec<_> = includes.iter().map(String::as_str)
        .filter(|key| canvas_serializers::course::extra_column(key)).collect();
    if !columns.is_empty() {
        use crate::api::raised::{yaml, yaml_json_utc};
        let attrs = canvas_db::serializer_course_rows::included_attributes(pool, page_course_ids, &columns).await?;
        for (cid, key, raw) in attrs {
            let value: serde_json::Value = serde_json::from_str(&raw).expect("PostgreSQL jsonb");
            let value = match (key.as_str(), value.as_str()) {
                ("settings" | "tab_configuration", Some(raw)) if !raw.is_empty() => yaml_json_utc(&yaml(raw)?)?,
                ("settings", _) => json!({}),
                ("tab_configuration", _) => json!([]),
                ("stuck_sis_fields", raw) => json!(raw.unwrap_or_default().split(',').filter(|s| !s.is_empty()).collect::<Vec<_>>()),
                ("updated_at" | "archived_at" | "deleted_at", Some(t)) => {
                    canvas_serializers::time(chrono::NaiveDateTime::parse_from_str(t, "%Y-%m-%dT%H:%M:%S%.f").ok())
                }
                _ => value,
            };
            rows.course_attributes.entry(cid).or_default().insert(key, value);
        }
    }
    let mut extras = std::collections::HashMap::new();
    let favorites = if has("favorites") && !page_course_ids.is_empty() {
        let me = subject.ok_or_else(|| Fallback::nil_method("favorites"))?;
        Some(canvas_db::courses_rows::user_favorite_course_ids(pool, me).await?)
    } else { None };
    for &cid in page_course_ids {
        let mut extra = serde_json::Map::new();
        for (include, prefix) in [("course_image", "image"), ("banner_image", "banner_image")] {
            if has(include) && let Some(course) = rows.courses.get(&cid) {
                let origin = format!("http://{}", call.ctx.test_host.as_deref().unwrap_or("localhost"));
                let url = crate::routes::dashboard::resolve_course_image_setting(
                    pool, cid, &course.settings, &origin, &format!("{prefix}_id"), &format!("{prefix}_url"),
                ).await?;
                rows.course_images.insert((cid, prefix), url);
            }
        }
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
