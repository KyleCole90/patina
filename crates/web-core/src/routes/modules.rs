//! The part of `routes::modules` other areas use; the rest is in
//! rust/crates/web-modules/src/routes/modules.rs.

pub mod api_items;
pub use api_items::sequence_items_by_asset_id;
pub use api_items::destroy_tag_db;
pub use course_paces::{SavedTag, after_tag_saves};
pub mod api_items_writes;
pub use api_items_writes::asset_table;
pub mod duplicate_content;
pub mod assignment_info;
pub mod course_paces;
pub mod html_fragments;
pub use html_fragments::render_external_tools_menu_items;
pub mod html_views;
pub use html_views::datetime_string_in;
pub mod mastery_paths;
pub use mastery_paths::cgi_unescape_html;
pub use mastery_paths::sequence_mastery_paths;
pub mod module_action;
pub mod overrides_and_rules;
pub mod progression;
pub mod update_item;
pub use update_item::wiki_slug;
pub mod redirect_lock;
pub mod slm;

use std::collections::HashSet;
use axum::http::{HeaderValue, header};
use axum::response::Response;
use canvas_db::feature_flags::ContextRef;
use canvas_db::modules_rows::{self as mdb, ContextModuleRow, CourseRow, ProgressionRow};
use canvas_flags::{Env, Target};
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::{Facts, Settings};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::modules_facts;
use canvas_policy::Policy;
use chrono::NaiveDateTime;
use crate::api::{ApiError, Call, Fallback};
use crate::policy_flags::PolicyFlags;

/// `HostUrl.default_host`: `X-Canvas-Test-Host` in test mode, else `localhost`.
pub fn default_host(ctx: &crate::ctx::Ctx) -> Option<String> {
    Some(ctx.test_host.clone().unwrap_or_else(|| "localhost".to_string()))
}

pub fn wants_json(accept: Option<&str>) -> bool {
    let Some(a) = accept else { return false };
    let first = a.split(',').next().unwrap_or("").trim();
    first.contains("application/json") || first.contains("+json")
}

pub async fn find_course(
    call: &Call,
    raw: &str,
) -> Result<Result<CourseRow, Response>, Fallback> {
    // `get_context`'s `api_find(Course.active, params[:course_id])`
    let Some(id) = crate::api::find::course_id(call, raw.strip_suffix(".json").unwrap_or(raw)).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(course) = mdb::find_course(pool, id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    if course.workflow_state == "deleted" && !crate::api::find::includes_deleted_courses(&call.ctx) {
        return Err(Fallback::NOT_FOUND);
    }
    Ok(Ok(course))
}

pub fn unauthorized(call: &Call) -> Response {
    let mut res = call.error(if call.ctx.login.is_some() {
        ApiError::Unauthorized
    } else {
        ApiError::Unauthenticated
    });
    let h = res.headers_mut();
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

pub fn web_unauthorized(call: &Call, json_format: bool) -> Result<Response, Fallback> {
    if !json_format {
        return Err(Fallback::UNAUTHORIZED);
    }
    let mut res = unauthorized(call);
    res.headers_mut().remove(header::WWW_AUTHENTICATE);
    Ok(res)
}

pub fn redirect_302(loc: &str, web_headers: bool) -> Result<Response, Fallback> {
    if HeaderValue::from_str(loc).is_err() {
        return Err(Fallback::raised(
            "ArgumentError",
            "header value contains invalid bytes".into(),
        ));
    }
    let mut res = crate::redirect::found(loc);
    let h = res.headers_mut();
    if web_headers {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    } else {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    Ok(res)
}

/// Checks `ContextModuleProgression#outdated?` without mutating DB.
pub fn progression_is_outdated(
    prog: &ProgressionRow,
    cm: &ContextModuleRow,
    now: NaiveDateTime,
) -> bool {
    if prog.current == Some(true) {
        if let Some(ev) = prog.evaluated_at {
            if ev < cm.updated_at {
                return true;
            }
            match cm.unlock_at {
                None => return false,
                Some(u) if u > now.into() => return false,
                Some(u) => return u > ev.into(),
            }
        }
    }
    true
}

/// Policy evaluator with base + group + coursework + modules facts.
pub struct ModPerm<'a> {
    pub facts: Facts,
    pub flags: PolicyFlags<'a>,
    pub env: Env<'a>,
    pub now: NaiveDateTime,
}

impl<'a> ModPerm<'a> {
    pub async fn load(
        call: &'a Call,
        scope: GroupScope,
        cw: Option<&CourseworkScope>,
        module_ids: &[i64],
        tag_ids: &[i64],
    ) -> Result<ModPerm<'a>, Fallback> {
        Self::load_ctx(&call.ctx, scope, cw, module_ids, tag_ids).await
    }

    /// [`ModPerm::load`] for handlers that hold a [`crate::ctx::Ctx`] but no `Call` (pages).
    pub async fn load_ctx(
        ctx: &'a crate::ctx::Ctx,
        scope: GroupScope,
        cw: Option<&CourseworkScope>,
        module_ids: &[i64],
        tag_ids: &[i64],
    ) -> Result<ModPerm<'a>, Fallback> {
        Self::load_env(&ctx.app, &ctx.clock, ctx.domain_root_account.id, scope, cw, module_ids, tag_ids).await
    }

    /// [`ModPerm::load`] from the app, clock and domain root account alone (no request
    /// `Ctx`: LTI service calls).
    pub async fn load_env(
        app: &'a crate::AppState,
        clock: &crate::ctx::Clock,
        domain_root_account_id: i64,
        mut scope: GroupScope,
        cw: Option<&CourseworkScope>,
        module_ids: &[i64],
        tag_ids: &[i64],
    ) -> Result<ModPerm<'a>, Fallback> {
        let pool = app.db.default_pool();
        let site_admin = crate::site_admin::id_at(app, clock.now_naive()).await?;
        scope
            .accounts
            .extend([AccountId(site_admin), AccountId(domain_root_account_id)]);
        let mut facts = load_groups(pool, &scope).await?;
        if let Some(cw_scope) = cw {
            coursework_facts::load(pool, &mut facts, cw_scope).await?;
        }
        modules_facts::load_into(pool, &mut facts, module_ids, tag_ids).await?;
        Ok(ModPerm {
            facts,
            flags: PolicyFlags::new(&app.flags),
            env: Env {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(domain_root_account_id),
                local: app.test_mode,
            },
            now: clock.now_naive(),
        })
    }

    /// Module item lock_explanation is formatted in the request's Time.zone.
    pub async fn project<T>(&mut self, call: &Call, mut render: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let zone = crate::time_parse::request_zone(&call.ctx).await?;
        self.ask(|p| canvas_serializers::locked_for::in_zone(crate::time_parse::to_local(&zone), || render(p))).await
    }

    pub async fn ask<T>(&mut self, mut ask: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        Ok(self
            .flags
            .settle(&self.env, |features| ask(&Policy::new(facts, features, now)))
            .await?)
    }

    pub async fn account_feature_enabled(
        &self,
        account_id: i64,
        flag: &str,
    ) -> Result<bool, Fallback> {
        let Some(t) = Target::load(&self.env, ContextRef::Account(account_id)).await? else {
            return Ok(false);
        };
        Ok(self.env.feature_enabled(&t, flag).await?)
    }

    pub async fn course_feature_enabled(
        &self,
        course_id: i64,
        flag: &str,
    ) -> Result<bool, Fallback> {
        let Some(t) = Target::load(&self.env, ContextRef::Course(course_id)).await? else {
            return Ok(false);
        };
        Ok(self.env.feature_enabled(&t, flag).await?)
    }
}

/// `DifferentiableAssignment.teacher_or_public_user?(user, course)` without `is_teacher`.
pub async fn teacher_or_public_user(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    uid: i64,
) -> Result<bool, Fallback> {
    if !mdb::course_includes_user(pool, course.id, uid).await? {
        return Ok(true);
    }
    let cid = CourseId(course.id);
    let me = Some(UserId(uid));
    Ok(perm
        .ask(|p| {
            let c = &p.facts.courses[&cid];
            [
                "read_as_admin",
                "manage_grades",
                "manage_assignments_add",
                "manage_assignments_edit",
                "manage_assignments_delete",
                "manage_course_content_add",
                "manage_course_content_edit",
                "manage_course_content_delete",
            ]
            .iter()
            .any(|r| p.grants(c, me, r))
        })
        .await?)
}

/// Evaluates `DifferentiableAssignment.teacher_or_public_user?(user, course)` and returns
/// `None` if no DA filtering applies, or `Some(user_ids)` to filter by.
pub async fn da_filter_user_ids(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    user_id: Option<i64>,
    is_teacher_hint: bool,
) -> Result<Option<Vec<i64>>, Fallback> {
    if is_teacher_hint {
        return Ok(None);
    }
    let Some(uid) = user_id else {
        return Ok(None);
    };
    if teacher_or_public_user(pool, perm, course, uid).await? {
        return Ok(None);
    }
    let is_observer = mdb::course_user_has_been_observer(pool, course.id, uid).await?;
    if !is_observer {
        return Ok(Some(vec![uid]));
    }
    let observed = mdb::observed_student_ids(pool, course.id, uid).await?;
    if observed.is_empty() {
        return Ok(None);
    }
    let mut ids = vec![uid];
    ids.extend(observed);
    Ok(Some(ids))
}

/// Returns modules visible to `user_id` (`Course#modules_visible_to(user)`).
pub async fn modules_visible_to(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    user_id: Option<i64>,
) -> Result<Vec<ContextModuleRow>, Fallback> {
    let cid = CourseId(course.id);
    let me = user_id.map(UserId);
    let (view_unpub, read_as_admin) = perm
        .ask(|p| {
            let c = &p.facts.courses[&cid];
            (
                p.grants(c, me, "view_unpublished_items"),
                p.grants(c, me, "read_as_admin"),
            )
        })
        .await?;

    let mut mods = mdb::course_modules(pool, course.id, view_unpub).await?;

    // Differentiated assignment module filtering
    if let Some(da_users) = da_filter_user_ids(pool, perm, course, user_id, false).await? {
        let active_ov_mods = mdb::active_module_override_ids_for_course(pool, course.id).await?;
        if !active_ov_mods.is_empty() {
            let vis = mdb::visible_module_ids_for_students(pool, course.id, &da_users).await?;
            mods.retain(|m| vis.contains(&m.id));
        }
    }

    // `modules_student_module_selection` filter
    if !read_as_admin
        && perm
            .account_feature_enabled(course.account_id, "modules_student_module_selection")
            .await?
    {
        let settings = Settings::parse(course.settings.as_deref());
        if let Some(show_id) = settings.word("show_student_only_module_id") {
            if !show_id.is_empty() && show_id != "0" {
                if let Ok(target_id) = show_id.parse::<i64>() {
                    mods.retain(|m| m.id == target_id);
                } else {
                    mods.clear();
                }
            }
        }
    }

    Ok(mods)
}

/// Returns visible module items (`Course#module_items_visible_to(user)`).
pub async fn module_items_visible_to(
    pool: &canvas_db::PgPool,
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
    user_id: Option<i64>,
) -> Result<Vec<mdb::ContentTagRow>, Fallback> {
    let cid = CourseId(course.id);
    let me = user_id.map(UserId);
    let view_unpub = perm
        .ask(|p| p.grants(&p.facts.courses[&cid], me, "view_unpublished_items"))
        .await?;
    let mut tags = mdb::course_context_module_tags(pool, course.id, view_unpub).await?;
    if let Some(da_users) = da_filter_user_ids(pool, perm, course, user_id, view_unpub).await? {
        progression::filter_tags_for_da(pool, course.id, &da_users, &mut tags, true).await?;
    }
    Ok(tags)
}

pub use crate::security_yml::assignment_key as jwt_encryption_key;

/// `ConditionalRelease::Service.enabled_in_context?(course)` -> `course.conditional_release?`
/// (`add_setting :conditional_release, default: false, boolean: true, inherited: true`).
pub async fn course_conditional_release_enabled(
    perm: &mut ModPerm<'_>,
    course: &CourseRow,
) -> Result<bool, Fallback> {
    let acc_id = AccountId(course.account_id);
    let (acc_val, locked) = perm
        .ask(|p| p.inherited_setting(acc_id, "conditional_release", false))
        .await?;
    if locked {
        return Ok(acc_val);
    }
    let cs = Settings::parse(course.settings.as_deref());
    Ok(match cs.get("conditional_release") {
        None => acc_val,
        Some(_) => cs.truthy("conditional_release"),
    })
}

pub fn course_has_course_paces_setting(course: &CourseRow) -> bool {
    Settings::parse(course.settings.as_deref()).truthy("enable_course_paces")
}

pub fn unique_i64(ids: impl IntoIterator<Item = i64>) -> Vec<i64> {
    let mut seen = HashSet::new();
    ids.into_iter().filter(|x| seen.insert(*x)).collect()
}
